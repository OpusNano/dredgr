//! TorrentPotato, the JSON protocol CouchPotato's torrent providers spoke, whose client
//! Prowlarr 2.7.0.5723's `Indexers/Definitions/TorrentPotato/*.cs` is (read as data, the
//! custom-code rule). No site of its own: the indexer's address is the provider's API URL (a
//! self-hosted bridge or a tracker's endpoint). Checked against Prowlarr in the mock: goldens
//! `native/torrentpotato.json` and `torrentpotato-clock.json` (`cargo xt compare native
//! torrentpotato`), replayed by `compare_native::replay`.
//!
//! - Search: `GET <API URL>?passkey=<key>&user=<name>[&imdbid=tt..]&search=<term>`, `Accept:
//!   application/json`; the term cleaned, a space when there is none (an RSS check). Basic and
//!   movie searches only (the caps: `q`; `q`, `imdbid`); TV, music and book searches ask
//!   nothing. One page. Any answer but 200 fails.
//! - Answer: `{"results": [..], "total_results": n, "error": ".."}` read as Newtonsoft reads it
//!   into Prowlarr's classes; an `error` fails the search with its text; no `results` is no
//!   releases. Each result a Movies release: `release_name` HTML-decoded the title,
//!   `download_url` the link (a magnet's info hash or the link itself makes the GUID),
//!   `details_url` the details page, `size` in MB (10^6 bytes), `imdb_id`, `publish_date`,
//!   `seeders`, peers the seeders and `leechers`. Newest first.

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping};
use dredgr_engine::date::{Clock, Timestamp};
use dredgr_engine::definition::Privacy;
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};
use serde::de::{IgnoredAny, MapAccess};

use crate::newton::{Fields, Item, ListOf, Newton, Unused, read_unused};
use crate::{Rows, Setting, SettingKind, Spec, term};

const SETTINGS: &[Setting] = &[
    Setting {
        name: "user",
        label: "Username",
        kind: SettingKind::Text,
        help: "Indexer Username",
        required: true,
        default: "",
    },
    Setting {
        name: "passkey",
        label: "Passkey",
        kind: SettingKind::Password,
        help: "Indexer Passkey",
        required: true,
        default: "",
    },
];

pub const SPEC: Spec = Spec {
    id: "torrentpotato",
    name: "TorrentPotato",
    implementation: "TorrentPotato",
    description: "A JSON based torrent provider previously developed for CouchPotato",
    language: "en-US",
    // No site of its own: the provider's API URL is the indexer's address.
    links: &[],
    legacy: &[],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-5xx-asked-again",
        "rows-left-out",
        "dicmusic-out-of-range",
        "torrentpotato-relative-link",
        "torrentpotato-401-once",
    ],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Least time between two requests: Prowlarr's default (TorrentPotato sets none of its own).
pub const SPACING: Duration = Duration::from_secs(2);

/// What the caps offer (the API takes no page size).
const PAGE: u32 = 100;

const MOVIES: u32 = 2000;

/// .NET's `DateTime` range in Unix seconds: 0001-01-01 to 9999-12-31 23:59:59.
const EARLIEST: i64 = -62_135_596_800;

#[derive(Debug)]
pub struct TorrentPotato {
    /// The API URL as the user gave it (trimmed).
    pub(crate) base: String,
    user: String,
    passkey: String,
    pub(crate) caps: Caps,
}

impl TorrentPotato {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> Result<TorrentPotato, String> {
        let user = get("user").to_string();
        let passkey = get("passkey").to_string();
        if user.trim().is_empty() || passkey.trim().is_empty() {
            return Err("TorrentPotato: give the user and the passkey".into());
        }
        let mappings =
            vec![Mapping { tracker: "1".to_string(), standard: MOVIES, custom: None, desc: None, default: false }];
        let caps = Caps {
            limits: Some((PAGE, PAGE)),
            search: Mode { params: vec!["q"] },
            movie: Mode { params: vec!["q", "imdbid"] },
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        Ok(TorrentPotato { base, user, passkey, caps })
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        vec![self.passkey.as_str()]
    }

    /// The search's address; none when the API is not asked (a mode or parameter the caps lack).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) || self.caps.mode(q.kind).params.is_empty() {
            return None;
        }
        // The term as the app sent it, trimmed only (observed `q-special`, `q-tab`, `spaces`).
        let words = q.q.as_deref().unwrap_or("").trim();
        let mut url = self.base.clone();
        let mut pair = |key: &str, value: &str| {
            url.push(if url.contains('?') { '&' } else { '?' });
            url.push_str(key);
            url.push('=');
            url.push_str(&crate::shazbat::escaped(value));
        };
        pair("passkey", &self.passkey);
        pair("user", &self.user);
        if q.kind == SearchType::Movie
            && let Some(imdb) = term::imdb(q)
        {
            pair("imdbid", &imdb);
        }
        pair("search", if words.is_empty() { " " } else { words });
        Some(url)
    }

    pub(crate) fn search<'a>(&'a self, query: &Query, clock: Clock<'a>) -> SearchRun<'a> {
        let url = self.search_url(query);
        let state = if url.is_some() { State::Ask } else { State::Done };
        SearchRun { url: url.unwrap_or_default(), state, result: None, categories: query.categories.clone(), clock }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ask,
    Wait,
    Done,
}

pub struct SearchRun<'a> {
    url: String,
    state: State,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
    clock: Clock<'a>,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::Ask => {
                self.state = State::Wait;
                Step::Request(Request {
                    method: Method::Get,
                    url: self.url.clone(),
                    headers: vec![("Accept".into(), "application/json".into())],
                    body: None,
                })
            }
            State::Done => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::Wait => panic!("TorrentPotato: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert_eq!(self.state, State::Wait, "TorrentPotato: an answer nobody asked for");
        self.state = State::Done;
        self.result = Some(match resp.status {
            200 => read(&resp.body, resp.header("content-type").unwrap_or(""), &self.clock, &self.categories),
            s => Err(SearchError::Status(s)),
        });
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// The answer's results, newest first.
fn read(body: &[u8], content_type: &str, clock: &Clock<'_>, requested: &[u32]) -> Result<Outcome, SearchError> {
    let not_read = |why: &str| SearchError::Response(format!("TorrentPotato's answer cannot be read: {why}"));
    // No body is no answer: no releases (Newtonsoft's null; observed `empty-body`).
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(Outcome::default());
    }
    let answer: Item<Answer> = crate::strict::from_slice_newtonsoft(body, content_type)
        .map_err(|e| SearchError::Response(format!("TorrentPotato's answer is not JSON as expected: {e}")))?;
    let answer = match answer {
        Item::Is(a) => a,
        Item::Null => return Ok(Outcome::default()),
        Item::Other => return Err(not_read("it is not an object")),
    };
    if let Some(e) = answer.unused {
        return Err(not_read(&e));
    }
    if let Some(error) = answer.error.text("error").map_err(|e| not_read(&e))? {
        return Err(SearchError::Response(format!("TorrentPotato's API answered an error: {error}")));
    }
    let results = match answer.results {
        ListOf::Items(r) => r,
        ListOf::Null => return Ok(Outcome::default()),
        ListOf::Other => return Err(not_read("`results` is not a list")),
    };
    let mut tally = Rows::default();
    let mut found: Vec<(Release, u64, Timestamp)> = Vec::with_capacity(results.len());
    for r in results {
        let Some(release) = tally.count(release(r, clock))? else { continue };
        if let Some(release) = release
            && dredgr_engine::categories::wanted(&release.0.categories, requested)
        {
            found.push(release);
        }
    }
    // Newest first by the date as given, one without a date last (Prowlarr sorts before it
    // dates it now; observed `date-null`): a stable sort as .NET's `OrderByDescending`.
    found.sort_by_key(|r| std::cmp::Reverse(r.2));
    let mut releases = Releases::default();
    releases.reserve(found.len(), 160);
    for (r, peers, _) in &found {
        releases.push_with_peers(r, Some(*peers));
    }
    // A GUID twice (one link): the first, the newer, kept (observed `shapes`).
    releases.dedup_by_guid();
    tally.end(releases)
}

/// A result as a release with its peers; none for one without a title, an
/// error for one Prowlarr cannot read.
fn release(r: Item<Result_>, clock: &Clock<'_>) -> Result<Option<(Release, u64, Timestamp)>, SearchError> {
    let r = match r {
        Item::Is(r) => r,
        // A null result fails Prowlarr's search (`result-null`): left out as one it cannot read.
        Item::Null => return Err(SearchError::Row("a result is null".into())),
        Item::Other => return Err(SearchError::Row("a result is not an object".into())),
    };
    let row = |e: String| SearchError::Row(e);
    if let Some(e) = r.unused {
        return Err(row(e));
    }
    let name = r.release_name.text("release_name").map_err(row)?;
    let link = r.download_url.text("download_url").map_err(row)?;
    let details = r.details_url.text("details_url").map_err(row)?;
    let imdb = r.imdb_id.text("imdb_id").map_err(row)?;
    let size = r.size.int64("size").map_err(row)?;
    let seeders = r.seeders.int32("seeders").map_err(row)?;
    let leechers = r.leechers.int32("leechers").map_err(row)?;
    // The date as given; none, or an empty text, the earliest (`DateTime.MinValue`) for the
    // order and now for the release (Prowlarr's release without a date; observed `date-null`,
    // `date-empty`).
    let given = match r.publish_date {
        Newton::Null => None,
        Newton::Text(t) if t.is_empty() => None,
        Newton::Text(t) => Some(date(&t, clock).ok_or_else(|| row(format!("`publish_date` {t:?} is no date")))?),
        other => return Err(row(other.wrong("publish_date", "a date"))),
    };
    let published = given.unwrap_or(clock.now);
    // No link fails Prowlarr's search (`link-missing`, `link-null`); one that is not absolute
    // fails it with a server error (`link-relative`, `link-number`): the row left out
    // (EXPLAINED rows-left-out, torrentpotato-relative-link). An empty one is kept, as
    // Prowlarr keeps it (`link-empty`): a release without a link.
    let Some(link) = link else { return Err(row("no `download_url`".into())) };
    if !link.is_empty() && !link.starts_with("magnet:") && !is_absolute(&link) {
        return Err(row(format!("`download_url` {link:?} is not an absolute link")));
    }
    let title = dredgr_engine::filter::html_decode(name.as_deref().unwrap_or(""));
    if title.trim().is_empty() {
        return Ok(None);
    }
    let guid = match magnet_hash(&link) {
        Some(hash) => format!("potato-{hash}"),
        None => format!("potato-{link}"),
    };
    let magnet = link.starts_with("magnet:").then(|| link.clone());
    let release = Release {
        guid: Some(guid),
        download: (!link.is_empty() && !link.starts_with("magnet:")).then(|| link.clone()),
        magnet,
        details,
        categories: vec![MOVIES],
        size: Some(size.wrapping_mul(1_000_000)),
        seeders: Some(u64::try_from(seeders).unwrap_or(0)),
        leechers: Some(u64::try_from(leechers).unwrap_or(0)),
        imdb: imdb.as_deref().and_then(crate::torrentday::imdb_id),
        published,
        title,
        ..Release::default()
    };
    // The peers the sum, past 32 bits too; counts below 0 as 0 (EXPLAINED
    // dicmusic-out-of-range).
    let peers = u64::try_from(i64::from(seeders) + i64::from(leechers)).unwrap_or(0);
    Ok(Some((release, peers, given.unwrap_or(Timestamp(EARLIEST)))))
}

/// An absolute http or https link.
fn is_absolute(link: &str) -> bool {
    let lower = link.get(..8).unwrap_or(link).to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// `publish_date` as Newtonsoft reads a date into Prowlarr's `DateTime`, then to universal time:
/// a date without an offset is UTC (observed `rows`: `2022-01-05 10:00:00` is 10:00 UTC with
/// Prowlarr's zone at +01:00), an offset honoured, .NET's other forms (`01/05/2022 10:00:00`
/// month first, RFC 1123, a date alone) and Microsoft's `/Date(ms)/`.
fn date(text: &str, clock: &Clock<'_>) -> Option<Timestamp> {
    if let Some(inner) = text.strip_prefix("/Date(").and_then(|t| t.strip_suffix(")/")) {
        let digits = inner.find(|c: char| c != '-' && !c.is_ascii_digit()).map_or(inner, |i| &inner[..i]);
        return digits.parse::<i64>().ok().map(|ms| Timestamp(ms.div_euclid(1000))).filter(|t| t.0 >= EARLIEST);
    }
    let utc = Clock { now: clock.now, zone: &dredgr_engine::date::UTC };
    term::date(text, &utc)
}

/// The info hash of a magnet link as Prowlarr's GUID takes it: `magnet:?xt=urn:btih:` and the
/// lower-case hex digits after it.
fn magnet_hash(link: &str) -> Option<&str> {
    let rest = link.strip_prefix("magnet:?xt=urn:btih:")?;
    let end = rest.bytes().position(|b| !matches!(b, b'a'..=b'f' | b'0'..=b'9')).unwrap_or(rest.len());
    (end > 0).then(|| &rest[..end])
}

/// The answer as Prowlarr's `TorrentPotatoResponse` holds it.
#[derive(Default)]
struct Answer {
    results: ListOf<Result_>,
    error: Newton,
    /// The first failure of the properties it only converts (`total_results`).
    unused: Option<String>,
}

impl Fields for Answer {
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A) -> Result<(), A::Error> {
        match k {
            "results" => self.results = a.next_value()?,
            "error" => self.error = a.next_value()?,
            "total_results" => {
                if let Some(e) = read_unused(a, "total_results", Unused::Int32)? {
                    self.unused.get_or_insert(e);
                }
            }
            _ => {
                a.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

/// A result as Prowlarr's `Result` holds it: the properties used, and the first failure of
/// those it only converts.
#[derive(Default)]
struct Result_ {
    release_name: Newton,
    details_url: Newton,
    download_url: Newton,
    imdb_id: Newton,
    size: Newton,
    leechers: Newton,
    seeders: Newton,
    publish_date: Newton,
    unused: Option<String>,
}

impl Fields for Result_ {
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A) -> Result<(), A::Error> {
        let slot = match k {
            "release_name" => &mut self.release_name,
            "details_url" => &mut self.details_url,
            "download_url" => &mut self.download_url,
            "imdb_id" => &mut self.imdb_id,
            "size" => &mut self.size,
            "leechers" => &mut self.leechers,
            "seeders" => &mut self.seeders,
            "publish_date" => &mut self.publish_date,
            _ => {
                let kind = match k {
                    "torrent_id" | "type" => Some(Unused::Text),
                    "freeleech" => Some(Unused::Bool),
                    _ => None,
                };
                match kind {
                    Some(kind) => {
                        if let Some(e) = read_unused(a, k, kind)? {
                            self.unused.get_or_insert(e);
                        }
                    }
                    None => {
                        a.next_value::<IgnoredAny>()?;
                    }
                }
                return Ok(());
            }
        };
        *slot = a.next_value()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Native;

    const API: &str = "https://potato.test/api/potato";

    fn tp() -> TorrentPotato {
        TorrentPotato::new(API.into(), |n| match n {
            "user" => "me",
            "passkey" => "pk-fake",
            _ => "",
        })
        .expect("valid")
    }

    fn q(kind: SearchType, text: Option<&str>, imdb: Option<&str>) -> Query {
        Query { kind, q: text.map(Into::into), imdbid: imdb.map(Into::into), ..Query::default() }
    }

    /// Basic and movie searches ask the API URL with the key, the user and the term (a space
    /// when none), a movie search its IMDb id; TV, music and book searches ask nothing.
    #[test]
    fn searches_are_prowlarrs() {
        let t = tp();
        assert_eq!(
            t.search_url(&q(SearchType::Search, None, None)).as_deref(),
            Some("https://potato.test/api/potato?passkey=pk-fake&user=me&search=%20")
        );
        assert_eq!(
            t.search_url(&q(SearchType::Movie, Some("Dune"), Some("tt15239678"))).as_deref(),
            Some("https://potato.test/api/potato?passkey=pk-fake&user=me&imdbid=tt15239678&search=Dune")
        );
        let odd =
            TorrentPotato::new(
                format!("{API}?format=json"),
                |n| if n == "user" { "me & you+1/é" } else { "pk=fake?&#1" },
            )
            .expect("valid");
        assert_eq!(
            odd.search_url(&q(SearchType::Search, Some(" a'b\t(c) "), None)).as_deref(),
            Some(
                "https://potato.test/api/potato?format=json&passkey=pk%3Dfake%3F%26%231&user=me%20%26%20you%2B1%2F%C3%A9&search=a%27b%09%28c%29"
            )
        );
        for kind in [SearchType::Tv, SearchType::Music, SearchType::Book] {
            assert_eq!(t.search_url(&q(kind, Some("Dune"), None)), None, "{kind:?}");
        }
    }

    /// User and passkey both required; the passkey a secret.
    #[test]
    fn settings_are_required() {
        let made = |s: &[(&str, &str)]| {
            Native::new(
                "torrentpotato",
                API,
                &s.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>(),
            )
        };
        assert!(made(&[("user", "me")]).is_err());
        assert!(made(&[("passkey", "pk")]).is_err());
        assert!(made(&[("user", "me"), ("passkey", "pk")]).is_ok_and(|n| n.spec().name == "TorrentPotato"));
        assert_eq!(tp().secrets(), ["pk-fake"]);
    }

    /// Dates as Prowlarr reads them (golden `native/torrentpotato.json`, `date-*`): UTC unless an
    /// offset says otherwise.
    #[test]
    fn dates_are_prowlarrs() {
        let clock = Clock { now: Timestamp(1_800_000_000), zone: &dredgr_engine::date::FixedZone(3600) };
        let want = Some(Timestamp(1_641_376_800));
        for t in [
            "2022-01-05 10:00:00",
            "2022-01-05T10:00:00.123Z",
            "/Date(1641376800000)/",
            "01/05/2022 10:00:00",
            "Wed, 05 Jan 2022 10:00:00 GMT",
            "2022-01-05T11:00:00+01:00",
        ] {
            assert_eq!(date(t, &clock), want, "{t}");
        }
        assert_eq!(date("2022-01-05", &clock), Some(Timestamp(1_641_340_800)));
        assert_eq!(date("yesterday", &clock), None);
    }

    /// The GUID of a magnet's lower-case hex hash, otherwise of the link.
    #[test]
    fn guids_are_prowlarrs() {
        assert_eq!(magnet_hash("magnet:?xt=urn:btih:abc123&dn=x"), Some("abc123"));
        assert_eq!(magnet_hash("magnet:?xt=urn:btih:ABC"), None);
        assert_eq!(magnet_hash("https://x.test/f.torrent"), None);
    }
}
