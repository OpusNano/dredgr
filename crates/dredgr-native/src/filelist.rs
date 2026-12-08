//! FileList, whose protocol Prowlarr 2.7.0.5723's `Indexers/Definitions/FileList/*.cs`
//! speaks (read as data, the custom-code rule); no API documentation could be read without an
//! account. Checked against Prowlarr in the mock: goldens `native/filelist.json` and
//! `filelist-clock.json` (`cargo xt compare native filelist`), replayed by
//! `compare_native::replay`.
//!
//! - No login: every search is `GET <base>api.php?action=..` with the user name and the passkey
//!   as HTTP Basic credentials: `search-torrents` with `type=imdb` or `type=name` and `query`, a
//!   show's `season` and `episode`; `latest-torrents` without a term or id; the site's
//!   categories and `freeleech=1` when set.
//! - Answer: a JSON list of torrents, read strictly (System.Text.Json); `{"error": ..}` fails
//!   the search with the site's message.
//! - Rows: in the site's order; releases whose title lacks the term's words are dropped
//!   ([`term::Words`]); categories by the site's name of them; dates in the site's zone
//!   (`+03:00`); files at `download.php?id=<id>&passkey=<passkey>`, fetched as linked.

use std::fmt;
use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::date::{Clock, EuZone, Timestamp};
use dredgr_engine::definition::Privacy;
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases, tags};
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};
use serde::de::{Deserializer, IgnoredAny, MapAccess, Visitor};

use crate::strict::{List, Row, Strict, Wrong, key};
use crate::{Rows, Setting, SettingKind, Spec, push_pair, term};

const SETTINGS: &[Setting] = &[
    Setting {
        name: "username",
        label: "Username",
        kind: SettingKind::Text,
        help: "The user name of your FileList account",
        required: true,
        default: "",
    },
    Setting {
        name: "passkey",
        label: "Passkey",
        kind: SettingKind::Password,
        help: "The passkey of your FileList account (its profile page)",
        required: true,
        default: "",
    },
    Setting {
        name: "freeleechOnly",
        label: "Freeleech Only",
        kind: SettingKind::Checkbox,
        help: "Search freeleech releases only",
        required: false,
        default: "false",
    },
];

pub const SPEC: Spec = Spec {
    id: "filelist",
    name: "FileList.io",
    implementation: "FileList",
    description: "FileList (FL) is a ROMANIAN Private Torrent Tracker for 0DAY / GENERAL",
    language: "en-US",
    links: &["https://filelist.io/", "https://thefl.org/"],
    legacy: &[
        "https://filelist.io",
        "https://filelist.ro/",
        "http://filelist.ro/",
        "http://flro.org/",
        "https://flro.org/",
    ],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-force-save",
        "native-add-empty",
        "rows-left-out",
        "filelist-negative-values",
        "filelist-big-counts",
    ],
    pages: false,
    lengths: &[],
    query_limit: Some(150),
};

/// Least time between two requests: Prowlarr's default (FileList sets none of its own).
pub const SPACING: Duration = Duration::from_secs(2);

const PAGE: u32 = 100;

/// The site's categories: its id, the standard category and the name its rows give, in
/// Prowlarr's order (`RO Dubbed` twice: movies and TV).
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("24", 5070, "Anime"),
    ("11", 3000, "Music"),
    ("29", 7000, "Books"),
    ("30", 8000, "Courses"),
    ("15", 5000, "Cartoons"),
    ("18", 8000, "Various"),
    ("16", 7000, "Docs"),
    ("25", 2060, "Movies 3D"),
    ("6", 2045, "Movies 4K"),
    ("26", 2050, "Movies 4K Blu-Ray"),
    ("20", 2050, "Movies Blu-Ray"),
    ("2", 2070, "Movies DVD"),
    ("3", 2010, "Movies DVD-RO"),
    ("4", 2040, "Movies HD"),
    ("19", 2010, "Movies HD-RO"),
    ("1", 2030, "Movies SD"),
    ("5", 3040, "FLAC"),
    ("10", 1000, "Games Console"),
    ("9", 4050, "Games PC"),
    ("31", 5020, "K-Drama"),
    ("17", 4000, "Linux"),
    ("22", 4040, "Mobile"),
    ("8", 4000, "Apps"),
    ("28", 2010, "RO Dubbed"),
    ("28", 5020, "RO Dubbed"),
    ("27", 5045, "TV-Series 4K"),
    ("21", 5040, "TV-Series HD"),
    ("23", 5030, "TV-Series SD"),
    ("13", 5060, "Sport"),
    ("12", 3020, "Videoclips"),
    ("7", 6000, "XXX"),
];

/// The torrent's seed time Prowlarr states (48 hours).
const SEED_TIME: u64 = 172_800;

#[derive(Debug)]
pub struct FileList {
    pub(crate) base: String,
    user: String,
    passkey: String,
    freeleech_only: bool,
    pub(crate) caps: Caps,
}

impl FileList {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> FileList {
        let mappings = CATEGORIES
            .iter()
            .map(|&(tracker, standard, desc)| Mapping {
                tracker: tracker.to_string(),
                standard,
                custom: Some(custom_id(tracker)),
                desc: Some(desc.to_string()),
                default: false,
            })
            .collect();
        let caps = Caps {
            limits: Some((PAGE, PAGE)),
            search: Mode { params: vec!["q"] },
            tv: Mode { params: vec!["q", "season", "ep", "imdbid"] },
            movie: Mode { params: vec!["q", "imdbid"] },
            music: Mode { params: vec!["q"] },
            book: Mode { params: vec!["q"] },
            map: CategoryMap { mappings },
            tags: vec![
                ("internal", "Uploader is an internal release group"),
                ("freeleech", "Download doesn't count toward ratio"),
            ],
            ..Caps::default()
        };
        FileList {
            base,
            user: get("username").to_string(),
            passkey: get("passkey").to_string(),
            freeleech_only: get("freeleechOnly") == "true",
            caps,
        }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        vec![self.user.as_str(), self.passkey.as_str()]
    }

    fn authorization(&self) -> String {
        let pair = format!("{}:{}", self.user.trim(), self.passkey.trim());
        format!("Basic {}", dredgr_engine::filter::base64_encode(pair.as_bytes()))
    }

    /// The search's address, or none when the site is not asked (an id or category the caps
    /// lack; a daily show searched by its IMDb id).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        let words = || term::sanitized(q.q.as_deref().unwrap_or("")).trim().to_string();
        let mut params: Vec<(&str, String)> = Vec::new();
        match q.kind {
            SearchType::Tv => {
                let imdb = term::imdb(q);
                let has_term = q.q.as_deref().is_some_and(|t| !t.trim().is_empty());
                if imdb.is_some() || has_term {
                    params.push(("action", "search-torrents".into()));
                    let mut query = words();
                    let season = q.season.as_deref().and_then(|s| s.trim().parse::<i32>().ok());
                    let ep = q.ep.as_deref().filter(|e| !e.trim().is_empty());
                    match season.zip(ep).and_then(|(s, e)| crate::btn::daily(s, e).map(|(m, d)| (s, m, d))) {
                        Some((y, m, d)) => {
                            if imdb.is_some() {
                                return None;
                            }
                            query = format!("{query} {y:04}.{m:02}.{d:02}").trim().to_string();
                        }
                        None => {
                            if let Some(s) = q.season.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                                params.push(("season", s.to_string()));
                            }
                            if let Some(e) = ep {
                                params.push(("episode", e.to_string()));
                            }
                        }
                    }
                    match imdb {
                        Some(id) => {
                            params.push(("type", "imdb".into()));
                            params.push(("query", id));
                        }
                        None => {
                            params.push(("type", "name".into()));
                            params.push(("query", query));
                        }
                    }
                }
            }
            SearchType::Movie if term::imdb(q).is_some() => {
                params.push(("action", "search-torrents".into()));
                params.push(("type", "imdb".into()));
                params.push(("query", term::imdb(q).unwrap_or_default()));
            }
            _ => {
                if q.q.as_deref().is_some_and(|t| !t.trim().is_empty()) {
                    params.push(("action", "search-torrents".into()));
                    params.push(("type", "name".into()));
                    params.push(("query", words()));
                }
            }
        }
        if params.is_empty() {
            params.push(("action", "latest-torrents".into()));
        }
        if !q.categories.is_empty() {
            params.push(("category", self.caps.map.tracker_categories(&q.categories).join(",")));
        }
        if self.freeleech_only {
            params.push(("freeleech", "1".into()));
        }
        let mut url = format!("{}api.php?", self.base);
        for (k, v) in &params {
            push_pair(&mut url, k, v);
        }
        Some(url)
    }

    /// A torrent's file: the passkey in the link, trimmed and escaped.
    fn download(&self, id: u32) -> String {
        let mut url = format!("{}download.php?id={id}", self.base);
        push_pair(&mut url, "passkey", self.passkey.trim());
        url
    }

    pub(crate) fn search<'a>(&'a self, query: &Query) -> SearchRun<'a> {
        let url = self.search_url(query);
        SearchRun {
            t: self,
            state: if url.is_some() { State::Ask } else { State::Done },
            url,
            result: None,
            categories: query.categories.clone(),
            words: term::Words::of(query),
            asked_401: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ask,
    Wait,
    Done,
}

/// A FileList search in progress: one request, asked again on a 401 (observed `e401`, `c-401`);
/// a 5xx is asked three times by the transport, as any search's GET (`e500`, `e503`).
pub struct SearchRun<'a> {
    t: &'a FileList,
    url: Option<String>,
    state: State,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
    words: Option<term::Words>,
    asked_401: bool,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::Ask => {
                self.state = State::Wait;
                let headers = vec![
                    ("Accept".into(), "application/json".into()),
                    ("Authorization".into(), self.t.authorization()),
                ];
                Step::Request(Request {
                    method: Method::Get,
                    url: self.url.clone().unwrap_or_default(),
                    headers,
                    body: None,
                })
            }
            State::Done => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::Wait => panic!("FileList: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert_eq!(self.state, State::Wait, "FileList: an answer nobody asked for");
        self.state = State::Done;
        self.result = Some(match resp.status {
            200 => read(self.t, &resp, &self.categories, self.words.as_ref()),
            401 if !self.asked_401 => {
                self.asked_401 = true;
                self.state = State::Ask;
                return;
            }
            s => Err(SearchError::Status(s)),
        });
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// The answer's releases, in the site's order.
fn read(t: &FileList, resp: &Response, requested: &[u32], words: Option<&term::Words>) -> Result<Outcome, SearchError> {
    if resp.body.starts_with(b"{\"error\"")
        && let Ok(Failure(Some(message))) = serde_json::from_slice::<Failure>(&resp.body)
    {
        return Err(SearchError::Response(format!("Unexpected response from indexer request: {message}")));
    }
    let content_type = resp.header("content-type").unwrap_or("");
    if !content_type.contains("application/json") {
        return Err(SearchError::Response(format!(
            "Unexpected response header {content_type} from indexer request, expected application/json"
        )));
    }
    let torrents = serde_json::from_slice::<List<Torrent>>(&resp.body)
        .map_err(|e| SearchError::Response(format!("not the API's JSON: {e}")))?
        .0;
    let mut releases = Releases::default();
    releases.reserve(torrents.len(), 256);
    let mut categories = Vec::new();
    let mut rows = Rows::default();
    for r in torrents {
        let release = rows.count(torrent(t, r, requested, words, &mut categories))?;
        if let Some(Some((release, peers))) = release {
            releases.push_with_peers(&release, peers);
        }
    }
    rows.end(releases)
}

/// A torrent's release and peers; none when a filter drops it.
fn torrent(
    t: &FileList,
    r: Result<Torrent, String>,
    requested: &[u32],
    words: Option<&term::Words>,
    categories: &mut Vec<u32>,
) -> Result<Option<(Release, Option<u64>)>, SearchError> {
    // A torrent with a value of the wrong kind is left out, counted before the freeleech filter.
    let r = r.map_err(SearchError::Row)?;
    if t.freeleech_only && !r.freeleech {
        return Ok(None);
    }
    let uploaded = r.uploaded.as_deref().ok_or_else(|| SearchError::Row("a torrent without its date".into()))?;
    let published =
        site_date(uploaded).ok_or_else(|| SearchError::Row(format!("a torrent's date {uploaded:?} is not a date")))?;
    let description = r.description.ok_or_else(|| SearchError::Row("a torrent without its description".into()))?;
    categories.clear();
    if let Some(c) = &r.category {
        t.caps.map.desc_categories_repeated(c, categories);
    }
    let Some(title) = r.name.filter(|n| !n.trim().is_empty()) else { return Ok(None) };
    if categories.is_empty()
        || !dredgr_engine::categories::wanted(categories, requested)
        || words.is_some_and(|w| !w.kept(&title))
    {
        return Ok(None);
    }
    // Each name between commas, trimmed, empty ones dropped (`rows`, `small-commas`).
    let genres: Vec<&str> = description.split(',').map(str::trim).filter(|g| !g.is_empty()).collect();
    let release = Release {
        title,
        guid: Some(format!("FileList-{}", r.id)),
        details: Some(format!("{}details.php?id={}", t.base, r.id)),
        download: Some(t.download(r.id)),
        categories: categories.to_vec(),
        size: Some(r.size),
        // The site's counts as given, also above 2^31 (EXPLAINED `filelist-big-counts`:
        // Prowlarr writes them negative); a negative count of seeders 0 (EXPLAINED
        // `filelist-negative-values`).
        files: Some(u64::from(r.files)),
        grabs: Some(u64::from(r.grabs)),
        seeders: Some(u64::try_from(r.seeders).unwrap_or(0)),
        published,
        download_volume_factor: Some(if r.freeleech { 0.0 } else { 1.0 }),
        upload_volume_factor: Some(if r.doubleup { 2.0 } else { 1.0 }),
        minimum_ratio: Some(1.0),
        minimum_seed_time: Some(SEED_TIME),
        imdb: r.imdb.as_deref().and_then(imdb_id),
        description: (!description.is_empty()).then_some(description.clone()),
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        tags: if r.internal { tags::INTERNAL } else { 0 },
        ..Release::default()
    };
    Ok(Some((release, Some(u64::try_from(i64::from(r.seeders) + i64::from(r.leechers)).unwrap_or(0)))))
}

/// The site's date: Romanian wall-clock time, read in Bucharest's zone with its summer time.
/// Prowlarr adds a fixed offset that it changes by hand in its releases around the switches
/// (`+0300` in 2.7.0.5723, `+0200` from 2026-11-01), so its dates are an hour off whenever its
/// offset and the season disagree (EXPLAINED `filelist-summer-time`). A text with a zone of its
/// own fails, as in Prowlarr (`upload-z`, `upload-offset`).
fn site_date(text: &str) -> Option<Timestamp> {
    if text.bytes().any(|b| matches!(b, b'Z' | b'z' | b'+'))
        || text.trim_end().rsplit(' ').next().is_some_and(|w| w.starts_with('-'))
    {
        return None;
    }
    let clock = Clock { now: Timestamp(0), zone: &BUCHAREST };
    term::date(text, &clock)
}

/// The site's zone: EET, EEST in summer.
const BUCHAREST: EuZone = EuZone(7200);

/// An IMDb id as Prowlarr reads FileList's (observed `rows`, `imdb-*`): longer than two
/// characters, leading `t`s dropped (not `T`), then .NET's `int.TryParse` (white space around it
/// and a sign allowed, 32 bits); 0 is none. A negative number is none (EXPLAINED
/// `filelist-negative-values`: Prowlarr writes `-0000005`).
fn imdb_id(text: &str) -> Option<u64> {
    if text.encode_utf16().count() <= 2 {
        return None;
    }
    let digits =
        text.trim_start_matches('t').trim_matches(|c: char| matches!(c, '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' '));
    let n: i32 = digits.parse().ok()?;
    u64::try_from(n).ok().filter(|&n| n > 0)
}

/// `{"error": ".."}`: the site's message, if a text.
struct Failure(Option<String>);

impl<'de> serde::Deserialize<'de> for Failure {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Failure;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("the site's error")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Failure, A::Error> {
                let mut message = None;
                while let Some(k) = key(&mut a)? {
                    if k == "error" {
                        message = a.next_value::<Strict>()?.text(&k)?;
                    } else {
                        a.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(Failure(message))
            }
        }
        d.deserialize_map(V)
    }
}

/// A torrent's fields as Prowlarr's class holds them; a missing value is the type's default.
#[derive(Default)]
struct Torrent {
    id: u32,
    name: Option<String>,
    size: i64,
    leechers: i32,
    seeders: i32,
    grabs: u32,
    files: u32,
    imdb: Option<String>,
    internal: bool,
    freeleech: bool,
    doubleup: bool,
    uploaded: Option<String>,
    category: Option<String>,
    description: Option<String>,
}

impl Row for Torrent {
    const WHAT: &'static str = "a torrent";
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A, w: &mut Wrong) -> Result<(), A::Error> {
        let t = self;
        match k {
            "id" => t.id = w.take(a.next_value::<Strict>()?.uint32(k)),
            "name" => t.name = w.take(a.next_value::<Strict>()?.text(k)),
            "size" => t.size = w.take(a.next_value::<Strict>()?.int64(k)),
            "leechers" => t.leechers = w.take(a.next_value::<Strict>()?.int32(k)),
            "seeders" => t.seeders = w.take(a.next_value::<Strict>()?.int32(k)),
            "times_completed" => t.grabs = w.take(a.next_value::<Strict>()?.uint32(k)),
            "files" => t.files = w.take(a.next_value::<Strict>()?.uint32(k)),
            "imdb" => t.imdb = w.take(a.next_value::<Strict>()?.text(k)),
            "internal" => t.internal = w.take(a.next_value::<Strict>()?.boolean(k)),
            "freeleech" => t.freeleech = w.take(a.next_value::<Strict>()?.boolean(k)),
            "doubleup" => t.doubleup = w.take(a.next_value::<Strict>()?.boolean(k)),
            "upload_date" => t.uploaded = w.take(a.next_value::<Strict>()?.text(k)),
            "category" => t.category = w.take(a.next_value::<Strict>()?.text(k)),
            "small_description" => t.description = w.take(a.next_value::<Strict>()?.text(k)),
            _ => {
                a.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use dredgr_engine::search::Unread;

    use super::*;

    const KEY: &str = "dredgr-passkey-fake-0000-0001";

    fn fl(extra: &[(&str, &str)]) -> FileList {
        let mut s: Vec<(&str, &str)> = vec![("username", "dredgruser"), ("passkey", KEY)];
        s.extend_from_slice(extra);
        FileList::new("https://fl.test/".into(), |n| s.iter().rev().find(|(k, _)| *k == n).map_or("", |(_, v)| *v))
    }

    fn q(kind: SearchType, text: &str) -> Query {
        Query { kind, q: Some(text.into()), ..Query::default() }
    }

    /// The query string after `api.php?` (observed `modes-*`, `cats-*`, `freeleech`).
    #[test]
    fn the_search_is_prowlarrs() {
        let t = fl(&[]);
        let s = |v: &str| Some(v.to_string());
        let cases: &[(Query, Option<&str>)] = &[
            (q(SearchType::Search, ""), Some("action=latest-torrents")),
            (
                q(SearchType::Search, "  lead  and   trail  "),
                Some("action=search-torrents&type=name&query=lead++and+++trail"),
            ),
            (
                q(SearchType::Search, "Café & co +1 \"quoted\" a’b–c 100%"),
                Some("action=search-torrents&type=name&query=Caf%C3%A9++co+%2B1+quoted+a%27b-c+100%25"),
            ),
            (
                q(SearchType::Movie, "Some Film: The Return (2019)"),
                Some("action=search-torrents&type=name&query=Some+Film+The+Return+(2019)"),
            ),
            (
                Query { imdbid: s("111161"), ..q(SearchType::Movie, "Some Film") },
                Some("action=search-torrents&type=imdb&query=tt0111161"),
            ),
            (Query { tmdbid: s("278"), ..q(SearchType::Movie, "Some Film") }, None),
            (q(SearchType::Music, ""), Some("action=latest-torrents")),
            (q(SearchType::Book, "Some Book"), Some("action=search-torrents&type=name&query=Some+Book")),
            (
                Query { season: s("1"), ep: s("2"), ..q(SearchType::Tv, "Some Show") },
                Some("action=search-torrents&season=1&episode=2&type=name&query=Some+Show"),
            ),
            (
                Query { ep: s("2"), ..q(SearchType::Tv, "Some Show") },
                Some("action=search-torrents&episode=2&type=name&query=Some+Show"),
            ),
            (
                Query { season: s("0"), ..q(SearchType::Tv, "Some Show") },
                Some("action=search-torrents&season=0&type=name&query=Some+Show"),
            ),
            (
                Query { season: s("2024"), ep: s("11/05"), ..q(SearchType::Tv, "Some Show") },
                Some("action=search-torrents&type=name&query=Some+Show+2024.11.05"),
            ),
            (
                Query { season: s("2024"), ep: s("13/45"), ..q(SearchType::Tv, "Some Show") },
                Some("action=search-torrents&season=2024&episode=13%2F45&type=name&query=Some+Show"),
            ),
            (Query { season: s("2024"), ep: s("11/05"), ..q(SearchType::Tv, "") }, Some("action=latest-torrents")),
            (Query { season: s("3"), ep: s("4"), ..q(SearchType::Tv, "") }, Some("action=latest-torrents")),
            (
                Query { imdbid: s("tt0320037"), season: s("1"), ep: s("2"), ..q(SearchType::Tv, "") },
                Some("action=search-torrents&season=1&episode=2&type=imdb&query=tt0320037"),
            ),
            (Query { imdbid: s("tt0320037"), season: s("2024"), ep: s("11/05"), ..q(SearchType::Tv, "") }, None),
            (Query { tvdbid: s("71998"), ..q(SearchType::Tv, "x") }, None),
            (
                Query { categories: vec![2000], ..q(SearchType::Search, "") },
                Some("action=latest-torrents&category=25%2C6%2C26%2C20%2C2%2C3%2C4%2C19%2C1%2C28"),
            ),
            (
                Query { categories: vec![5040, 2040, 2010], ..q(SearchType::Search, "") },
                Some("action=latest-torrents&category=3%2C4%2C19%2C28%2C21"),
            ),
            (
                Query { categories: vec![100_028], ..q(SearchType::Search, "") },
                Some("action=latest-torrents&category=28"),
            ),
            (Query { categories: vec![3030], ..q(SearchType::Search, "") }, None),
        ];
        for (query, want) in cases {
            let got = t
                .search_url(query)
                .map(|u| u.strip_prefix("https://fl.test/api.php?").expect("the API's path").to_string());
            assert_eq!(got.as_deref(), *want, "{query:?}");
        }
        let free = fl(&[("freeleechOnly", "true")]);
        assert_eq!(
            free.search_url(&Query { categories: vec![2000], ..q(SearchType::Search, "film") }).as_deref(),
            Some(
                "https://fl.test/api.php?action=search-torrents&type=name&query=film&category=25%2C6%2C26%2C20%2C2%2C3%2C4%2C19%2C1%2C28&freeleech=1"
            )
        );
    }

    /// Basic credentials of the trimmed user name and passkey, UTF-8 (observed `creds-spaces`,
    /// `creds-wide`); the passkey in the file's link, trimmed and escaped.
    #[test]
    fn credentials_are_basic_and_in_the_link() {
        assert_eq!(fl(&[]).authorization(), "Basic ZHJlZGdydXNlcjpkcmVkZ3ItcGFzc2tleS1mYWtlLTAwMDAtMDAwMQ==");
        assert_eq!(
            fl(&[("username", " dredgruser "), ("passkey", &format!(" {KEY} "))]).authorization(),
            fl(&[]).authorization()
        );
        assert_eq!(
            fl(&[("username", "dredgrusér"), ("passkey", "dredgr-passkey-fake-é&=+ 1")]).authorization(),
            "Basic ZHJlZGdydXPDqXI6ZHJlZGdyLXBhc3NrZXktZmFrZS3DqSY9KyAx"
        );
        assert_eq!(
            fl(&[("passkey", &format!(" {KEY} "))]).download(7),
            format!("https://fl.test/download.php?id=7&passkey={KEY}")
        );
        assert_eq!(fl(&[("passkey", "a&b c")]).download(7), "https://fl.test/download.php?id=7&passkey=a%26b+c");
    }

    fn json(ct: &str, body: &str) -> Response {
        Response { status: 200, headers: vec![("content-type".into(), ct.into())], body: body.as_bytes().to_vec() }
    }

    fn torrent(id: u32, extra: &str) -> String {
        format!(
            r#"{{"id":{id},"name":"Some Film {id}","imdb":"tt0111161","freeleech":0,"doubleup":0,"upload_date":"2026-11-10 12:34:56","download_link":"x","size":10,"internal":0,"moderated":1,"category":"Movies HD","seeders":25,"leechers":4,"times_completed":140,"comments":3,"files":12,"small_description":"Drama, Thriller"{extra}}}"#
        )
    }

    fn read_page(t: &FileList, body: &str, words: Option<&term::Words>) -> Result<Vec<Release>, SearchError> {
        read(t, &json("application/json", body), &[], words).map(|r| r.releases.iter().map(|r| r.to_owned()).collect())
    }

    /// Rows and their conversions (observed `rows` and the variant groups).
    #[test]
    fn rows_are_read_as_prowlarr_reads_them() {
        let t = fl(&[]);
        let page = |rows: &[String]| format!("[{}]", rows.join(","));
        let titles =
            |body: &str| read_page(&t, body, None).expect("read").into_iter().map(|r| r.title).collect::<Vec<_>>();
        // The site's order; no title or a category the site's map lacks dropped.
        assert_eq!(
            titles(&page(&[
                torrent(3, ""),
                torrent(5, r#","upload_date":"2026-11-12 00:00:00""#),
                torrent(4, r#","category":"Filme HD""#),
                torrent(6, r#","name":"  ""#),
                torrent(7, r#","category":" Movies HD ""#)
            ])),
            ["Some Film 3", "Some Film 5"]
        );
        let one = |extra: &str| read_page(&t, &page(&[torrent(1, extra)]), None).expect("read").remove(0);
        let r = one("");
        assert_eq!(
            (r.guid.as_deref(), r.details.as_deref(), r.download.as_deref()),
            (
                Some("FileList-1"),
                Some("https://fl.test/details.php?id=1"),
                Some(format!("https://fl.test/download.php?id=1&passkey={KEY}").as_str())
            )
        );
        assert_eq!(
            (r.categories.as_slice(), r.imdb, r.files, r.grabs, r.genre.as_deref(), r.description.as_deref()),
            (
                &[2040, 100_004][..],
                Some(111_161),
                Some(12),
                Some(140),
                Some("Drama, Thriller"),
                Some("Drama, Thriller")
            )
        );
        // November: two hours ahead of UTC (EET).
        assert_eq!(r.published.0, 1_794_314_096 - 2 * 3600);
        assert_eq!(
            (r.minimum_ratio, r.minimum_seed_time, r.download_volume_factor, r.upload_volume_factor),
            (Some(1.0), Some(SEED_TIME), Some(1.0), Some(1.0))
        );
        assert_eq!(one(r#","category":"RO Dubbed""#).categories, [2010, 100_028, 5020, 100_028]);
        assert_eq!(one(r#","category":"movies hd""#).categories, [2040, 100_004]);
        let flags = one(r#","freeleech":true,"doubleup":1,"internal":1"#);
        assert_eq!(
            (flags.download_volume_factor, flags.upload_volume_factor, flags.tags),
            (Some(0.0), Some(2.0), tags::INTERNAL)
        );
        assert_eq!(
            (
                one(r#","small_description":" a ,, b ,""#).genre.as_deref(),
                one(r#","small_description":",,""#).genre,
                one(r#","small_description":"""#).description
            ),
            (Some("a, b"), None, None)
        );
        for (imdb, want) in [
            ("\"0111161\"", Some(111_161)),
            ("\"t1234\"", Some(1234)),
            ("\"123\"", Some(123)),
            ("\"TT0111161\"", None),
            ("\"tt\"", None),
            ("\"t1\"", None),
            ("\"tt-5\"", None),
            ("\"tt99999999999\"", None),
            ("\" tt0111161\"", None),
            ("\"tt 0111161 \"", Some(111_161)),
            ("\"tt0000000\"", None),
            ("\"tt0111161x\"", None),
            ("null", None),
        ] {
            assert_eq!(one(&format!(r#","imdb":{imdb}"#)).imdb, want, "{imdb}");
        }
        let big = one(
            r#","id":4000000000,"times_completed":3000000000,"files":3000000000,"seeders":-3,"leechers":2147483640"#,
        );
        assert_eq!(
            (big.guid.as_deref(), big.grabs, big.files, big.seeders, big.size),
            (Some("FileList-4000000000"), Some(3_000_000_000), Some(3_000_000_000), Some(0), Some(10))
        );
        assert_eq!(one(r#","size":-5"#).size, Some(-5));
        let missing = one("").title.clone();
        assert_eq!(missing, "Some Film 1");
        // Bucharest's wall clock: EET (+2), EEST (+3) from 03:00 on the last Sunday of March to
        // 04:00 on the last Sunday of October (01:00 UTC both).
        let wall = |y, m, d, h: i64| dredgr_engine::date::days_from_civil(y, m, d) * 86_400 + h * 3600;
        for (date, want) in [
            ("2026-11-10T12:34:56", 1_794_314_096 - 7200),
            ("2026-11-10", 1_794_268_800 - 7200),
            ("2026-07-10 12:34:56", 1_783_686_896 - 10_800),
            ("2026-03-29 02:00:00", wall(2026, 3, 29, 2) - 7200),
            ("2026-03-29 04:00:00", wall(2026, 3, 29, 4) - 10_800),
            ("2026-10-25 02:00:00", wall(2026, 10, 25, 2) - 10_800),
            ("2026-10-25 04:00:00", wall(2026, 10, 25, 4) - 7200),
            ("2027-03-28 04:00:00", wall(2027, 3, 28, 4) - 10_800),
            ("2027-03-27 12:00:00", wall(2027, 3, 27, 12) - 7200),
        ] {
            assert_eq!(one(&format!(r#","upload_date":"{date}""#)).published.0, want, "{date}");
        }
        for ok in
            [r#","download_link":null"#, r#","moderated":"x""#, r#","extra":{"a":[1]}"#, r#","NAME":"Some Film 1""#]
        {
            assert!(read_page(&t, &page(&[torrent(1, ok)]), None).is_ok(), "{ok}");
        }
        for bad in [
            r#","id":"three""#,
            r#","id":-1"#,
            r#","id":null"#,
            r#","id":3.5"#,
            r#","name":42"#,
            r#","imdb":111161"#,
            r#","freeleech":"1""#,
            r#","freeleech":null"#,
            r#","freeleech":2"#,
            r#","doubleup":"true""#,
            r#","internal":null"#,
            r#","upload_date":null"#,
            r#","upload_date":"yesterday""#,
            r#","upload_date":"2026-11-10T12:34:56Z""#,
            r#","upload_date":"2026-11-10 12:34:56 +01:00""#,
            r#","upload_date":1762770000"#,
            r#","category":4"#,
            r#","small_description":null"#,
            r#","small_description":5"#,
            r#","size":"1 GB""#,
            r#","size":5.5"#,
            r#","size":null"#,
            r#","seeders":"thirty""#,
            r#","seeders":null"#,
            r#","leechers":3000000000"#,
            r#","times_completed":-1"#,
            r#","times_completed":null"#,
            r#","files":-1"#,
            r#","files":null"#,
        ] {
            assert!(read_page(&t, &page(&[torrent(1, bad)]), None).is_err(), "{bad}");
            // A wrong kind leaves out only its torrent (Prowlarr fails the answer).
            let kept =
                read(&t, &json("application/json", &page(&[torrent(1, bad), torrent(2, "")])), &[], None).expect(bad);
            assert_eq!((kept.releases.len(), kept.unread.map(|u| u.rows)), (1, Some(1)), "{bad}");
        }
        // Missing: a date or a description fails (`upload-missing`, `small-missing`).
        for field in ["upload_date", "small_description"] {
            let mut row: serde_json::Value = serde_json::from_str(&torrent(1, "")).expect("JSON");
            row.as_object_mut().expect("object").remove(field);
            assert!(read_page(&t, &format!("[{row}]"), None).is_err(), "{field}");
        }
    }

    /// Freeleech only drops the rest (observed `freeleech`).
    #[test]
    fn freeleech_only_drops_the_rest() {
        let rows =
            format!("[{},{},{}]", torrent(1, ""), torrent(2, r#","freeleech":1"#), torrent(3, r#","freeleech":true"#));
        assert_eq!(read_page(&fl(&[("freeleechOnly", "true")]), &rows, None).expect("read").len(), 2);
        assert_eq!(read_page(&fl(&[]), &rows, None).expect("read").len(), 3);
    }

    /// Answers (observed, the failing groups).
    #[test]
    fn answers_are_told_apart() {
        let t = fl(&[]);
        let few = format!("[{}]", torrent(1, ""));
        assert!(read_page(&t, "[]", None).is_ok());
        for bad in [
            r#"{"error":"Invalid passkey"}"#,
            r#"{ "error": "Invalid passkey" }"#,
            r#"{"Error":"x"}"#,
            r#"{"error":5}"#,
            r#"{"error":null}"#,
            r#"{"id":1}"#,
            "",
            "null",
            "[1,2]",
            "[{\"id\": 1, ",
            &format!("\u{feff}{few}"),
        ] {
            assert!(read_page(&t, bad, None).is_err(), "{bad}");
        }
        let Err(SearchError::Response(m)) = read_page(&t, r#"{"error":"Too many","code":429}"#, None) else {
            panic!("refused")
        };
        assert_eq!(m, "Unexpected response from indexer request: Too many");
        let Err(SearchError::Response(m)) = read(&t, &json("text/plain", r#"{"error":"Invalid passkey"}"#), &[], None)
        else {
            panic!("refused")
        };
        assert_eq!(m, "Unexpected response from indexer request: Invalid passkey");
        for (ct, ok) in [
            ("text/html; charset=utf-8", false),
            ("text/plain", false),
            ("Application/JSON", false),
            ("", false),
            ("application/json; charset=utf-8", true),
            ("application/json-patch+json", true),
        ] {
            assert_eq!(read(&t, &json(ct, &few), &[], None).is_ok(), ok, "{ct}");
        }
    }

    #[test]
    fn failures_ask_again_as_prowlarr() {
        let t = fl(&[]);
        let asks = |status: u16| {
            let mut n = 0;
            let r = crate::run_blocking(
                super::super::NativeRun(super::super::Inner::FileList(
                    t.search(&q(SearchType::Search, "x")),
                    &mut dredgr_engine::login::Session::default(),
                )),
                |req| {
                    assert_eq!(
                        (req.method, req.url.as_str()),
                        (Method::Get, "https://fl.test/api.php?action=search-torrents&type=name&query=x")
                    );
                    assert!(req.headers.iter().any(|(k, v)| k == "Authorization" && v.starts_with("Basic ")));
                    n += 1;
                    Response { status, headers: Vec::new(), body: Vec::new() }
                },
            );
            (n, r.err())
        };
        assert_eq!(asks(401), (2, Some(SearchError::Status(401))));
        assert_eq!(asks(503), (1, Some(SearchError::Status(503))));
        assert_eq!(asks(400), (1, Some(SearchError::Status(400))));
        assert_eq!(asks(429), (1, Some(SearchError::Status(429))));
    }

    /// A torrent that cannot be read is left out and the others kept; one dropped by a filter
    /// counts as read; an answer of only such torrents fails with the first one's error.
    #[test]
    fn a_torrent_that_cannot_be_read_is_left_out() {
        let t = fl(&[]);
        let answer = |rows: &[String]| read(&t, &json("application/json", &format!("[{}]", rows.join(","))), &[], None);
        let got = answer(&[
            torrent(1, ""),
            torrent(2, r#","upload_date":"yesterday""#),
            torrent(3, ""),
            torrent(4, r#","small_description":null"#),
        ])
        .expect("read");
        assert_eq!(
            got.releases.iter().map(|r| r.title().to_string()).collect::<Vec<_>>(),
            ["Some Film 1", "Some Film 3"]
        );
        assert_eq!(
            got.unread,
            Some(Unread { rows: 2, first: "row 1: a torrent's date \"yesterday\" is not a date".into() })
        );
        assert!(
            matches!(answer(&[torrent(2, r#","upload_date":"yesterday""#), torrent(4, r#","small_description":null"#)]), Err(SearchError::Row(m)) if m == "a torrent's date \"yesterday\" is not a date")
        );
        let dropped = answer(&[torrent(2, r#","upload_date":"yesterday""#), torrent(5, r#","category":"Filme HD""#)])
            .expect("one read");
        assert_eq!((dropped.releases.len(), dropped.unread.map(|u| u.rows)), (0, Some(1)));
        assert_eq!(answer(&[torrent(1, "")]).expect("read").unread, None);
        // A torrent not an object, or of a value of the wrong kind.
        let kinds =
            answer(&["null".into(), torrent(2, ""), "7".into(), torrent(4, r#","seeders":"nine""#)]).expect("read");
        assert_eq!(kinds.unread, Some(Unread { rows: 3, first: "row 0: a torrent is not an object, null".into() }));
    }
}
