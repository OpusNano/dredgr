//! SceneHD, an HD scene tracker, whose protocol Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/SceneHD.cs` speaks (read as data, the custom-code rule); no page of the
//! site could be read without an account. Checked against Prowlarr in the mock: goldens
//! `native/scenehd.json` and `scenehd-clock.json` (`cargo xt compare native scenehd`), replayed
//! by `compare_native::replay`.
//!
//! - No login: every search carries the user's passkey (a setting of 32 characters) in its query;
//!   files are fetched at the link alone (the passkey in it).
//! - Search: `GET <base>browse.php?api=&passkey=<key>&search=[<imdb> ]<term>[&cat=<id>,..]`: the
//!   term trimmed and cleaned, a show's with its episode, the IMDb id for movies; books asked
//!   too (with the term alone); one page, no paging, no term filter. Redirects followed; any
//!   answer but 429 and 5xx read.
//! - Answer ([`read`]): a JSON list of torrents, each field converted as Newtonsoft's `Value<T>`
//!   converts it ([`text`], [`whole`]); the date `yyyy-MM-dd HH:mm:ss` in the server's zone.
//! - Differences: the site's refusal text inside a list of torrents is read as the list
//!   (EXPLAINED `scenehd-refused`); counts below 0 and sums beyond 32 bits
//!   (`scenehd-out-of-range`); a name that looks like an ISO date kept as sent
//!   (`scenehd-texts-as-sent`: Newtonsoft's date handling rewrites it); the passkey a secret
//!   (`scenehd-passkey-secret`: Prowlarr's schema shows it); rows Prowlarr fails on are left out
//!   (`rows-left-out`).

use std::borrow::Cow;
use std::fmt::Write as _;
use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::date::{Clock, DateFormat};
use dredgr_engine::definition::Privacy;
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};
use serde::de::MapAccess;
use serde_json::Value;

use crate::iptorrents::MAX_REDIRECTS;
use crate::lenient::parse_int64;
use crate::shape::{self, Field, List, Obj, Object, next, skip};
use crate::{Rows, Setting, SettingKind, Spec, push_pair, term};

const SETTINGS: &[Setting] = &[Setting {
    name: "passkey",
    label: "Passkey",
    kind: SettingKind::Password,
    help: "Site Passkey",
    required: true,
    default: "",
}];

pub const SPEC: Spec = Spec {
    id: "scenehd",
    name: "SceneHD",
    implementation: "SceneHD",
    description: "SceneHD is Private site for HD TV / MOVIES",
    language: "en-US",
    links: &["https://scenehd.org/"],
    legacy: &[],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-force-save",
        "native-add-empty",
        "rows-left-out",
        "scenehd-refused",
        "scenehd-out-of-range",
        "scenehd-texts-as-sent",
        "scenehd-passkey-secret",
    ],
    pages: false,
    lengths: &[("passkey", &[32])],
    query_limit: None,
};

/// Prowlarr's spacing between requests to the site (its default).
pub const SPACING: Duration = Duration::from_secs(2);

/// The site's categories in Prowlarr's order: id, standard category, the site's name.
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("2", 2045, "Movie/2160"),
    ("1", 2040, "Movie/1080"),
    ("4", 2040, "Movie/720"),
    ("8", 2050, "Movie/BD5/9"),
    ("6", 5045, "TV/2160"),
    ("5", 5040, "TV/1080"),
    ("7", 5040, "TV/720"),
    ("22", 2050, "Bluray/Complete"),
    ("10", 6000, "XXX"),
    ("16", 2020, "Subpacks"),
    ("13", 3020, "MVID"),
    ("9", 8000, "Other"),
];

/// The text the site answers a search with when it does not know the passkey.
const PASSKEY_UNKNOWN: &str = "User not found or passkey not set";

#[derive(Debug)]
pub struct SceneHd {
    pub(crate) base: String,
    passkey: String,
    pub(crate) caps: Caps,
}

impl SceneHd {
    /// The passkey required, of 32 characters (Prowlarr's validator: checked by the [`Spec`]).
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> SceneHd {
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
            search: Mode { params: vec!["q"] },
            tv: Mode { params: vec!["q", "season", "ep"] },
            movie: Mode { params: vec!["q", "imdbid"] },
            music: Mode { params: vec!["q"] },
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        SceneHd { base, passkey: get("passkey").to_string(), caps }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        vec![self.passkey.as_str()]
    }

    /// The search's address; none when the site is not asked (a mode or id the caps lack, a
    /// category the site does not have).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        // The term trimmed, then cleaned (`spaces`; `q-special` keeps the space before a
        // character cleaned away); a show's with its episode, trimmed (`tv-season-only`).
        let words = term::sanitized(q.q.as_deref().unwrap_or("").trim());
        let term = match q.kind {
            SearchType::Tv => format!("{} {}", words, crate::avistaz::episode_term(q, false)).trim().to_string(),
            _ => words,
        };
        let imdb = if q.kind == SearchType::Movie { term::imdb(q) } else { None };
        let search: Vec<&str> =
            [imdb.as_deref(), Some(term.as_str())].into_iter().flatten().filter(|s| !s.trim().is_empty()).collect();
        let mut query = String::new();
        push_pair(&mut query, "api", "");
        push_pair(&mut query, "passkey", &self.passkey);
        push_pair(&mut query, "search", &search.join(" "));
        let cats = self.caps.map.tracker_categories(&q.categories);
        if !cats.is_empty() {
            push_pair(&mut query, "cat", &cats.join(","));
        }
        Some(format!("{}/browse.php?{query}", self.base.trim_end_matches('/')))
    }

    fn details(&self, id: i64) -> String {
        format!("{}details.php?id={id}", self.base)
    }

    /// The passkey as written, escaped as .NET's `Uri` escapes a link (observed `passkey-odd`,
    /// `passkey-padded`): white space at the end dropped, characters a URI cannot hold as `%XX`
    /// of their UTF-8, the rest kept (a passkey is 32 hex digits, which no escaping changes).
    fn download(&self, id: i64) -> String {
        let mut url = format!("{}download.php?id={id}&passkey=", self.base);
        push_uri_escaped(&mut url, self.passkey.trim_end());
        url
    }

    pub(crate) fn search<'a>(&'a self, query: &Query, clock: Clock<'a>) -> SearchRun<'a> {
        let url = self.search_url(query);
        SearchRun {
            t: self,
            clock,
            state: if url.is_some() { State::Ask } else { State::Done },
            url,
            hops: 0,
            result: None,
            categories: query.categories.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ask,
    Wait,
    Done,
}

/// A SceneHD search in progress: one request, its redirects followed (`redirect-page`; to a
/// login page, not JSON: `redirect-login`); a 5xx asked three times by the transport, as any
/// search's GET (`e500`, `e503`).
pub struct SearchRun<'a> {
    t: &'a SceneHd,
    clock: Clock<'a>,
    url: Option<String>,
    state: State,
    hops: u32,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::Ask => {
                self.state = State::Wait;
                let headers = vec![("Accept".into(), "application/json".into())];
                Step::Request(Request {
                    method: Method::Get,
                    url: self.url.clone().unwrap_or_default(),
                    headers,
                    body: None,
                })
            }
            State::Done => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::Wait => panic!("SceneHD: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert_eq!(self.state, State::Wait, "SceneHD: an answer nobody asked for");
        self.state = State::Done;
        if let (300..=399, Some(location)) =
            (resp.status, resp.header("location").map(str::trim).filter(|l| !l.is_empty()))
            && self.hops < MAX_REDIRECTS
        {
            self.hops += 1;
            self.url = Some(dredgr_engine::release::resolve_url(self.url.as_deref().unwrap_or(""), location));
            self.state = State::Ask;
            return;
        }
        self.result = Some(match resp.status {
            // Any other answer is read, 4xx too (`e401`, `e403-json`; HTML fails).
            429 | 500..=599 => Err(SearchError::Status(resp.status)),
            _ => read(self.t, &resp, &self.clock, &self.categories),
        });
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// The answer's releases, in the site's order: the site's refusal of the passkey fails; the body
/// read as UTF-8 and as JSON as Newtonsoft's `JArray.Parse` reads it ([`relaxed`]: comments and
/// single quotes taken); a list of objects; anything else fails.
///
/// [`relaxed`]: crate::torrentday::relaxed
fn read(t: &SceneHd, resp: &Response, clock: &Clock<'_>, requested: &[u32]) -> Result<Outcome, SearchError> {
    let body = String::from_utf8_lossy(&resp.body);
    let text = crate::torrentday::relaxed(&body);
    let doc = shape::from_slice::<List<Obj<Row>>>(text.as_bytes());
    // The refusal as Prowlarr finds it, anywhere in the answer, unless the answer is a list of
    // torrents (EXPLAINED `scenehd-refused`: a name may hold the words).
    if !matches!(doc, Ok(List::Items(_))) && body.contains(PASSKEY_UNKNOWN) {
        return Err(SearchError::Response("The passkey is invalid. Check the indexer configuration.".into()));
    }
    let rows = match doc.map_err(|e| SearchError::Response(format!("not the site's JSON: {e}")))? {
        List::Items(rows) => rows,
        List::Other(other) => return Err(SearchError::Response(format!("not a list of torrents: {}", kind(&other)))),
        List::Null => return Err(SearchError::Response("not a list of torrents: null".into())),
    };
    let mut releases = Releases::default();
    releases.reserve(rows.len(), 256);
    let mut tally = Rows::default();
    for row in &rows {
        if let Some(Some((release, peers))) = tally.count(torrent(t, row, clock, requested))? {
            releases.push_with_peers(&release, peers);
        }
    }
    tally.end(releases)
}

/// The fields of a torrent Prowlarr converts, each key's last value as a `JObject` keeps it.
#[derive(Default)]
struct Row<'a> {
    name: Option<Field<'a>>,
    id: Option<Field<'a>>,
    added: Option<Field<'a>>,
    free: Option<Field<'a>>,
    category: Option<Field<'a>>,
    size: Option<Field<'a>>,
    grabs: Option<Field<'a>>,
    files: Option<Field<'a>>,
    seeders: Option<Field<'a>>,
    leechers: Option<Field<'a>>,
    imdb: Option<Field<'a>>,
}

impl<'de> Object<'de> for Row<'de> {
    fn field<A: MapAccess<'de>>(&mut self, key: &str, a: &mut A) -> Result<(), A::Error> {
        let slot = match key {
            "name" => &mut self.name,
            "id" => &mut self.id,
            "added" => &mut self.added,
            "is_freeleech" => &mut self.free,
            "category" => &mut self.category,
            "size" => &mut self.size,
            "times_completed" => &mut self.grabs,
            "numfiles" => &mut self.files,
            "seeders" => &mut self.seeders,
            "leechers" => &mut self.leechers,
            "imdbid" => &mut self.imdb,
            _ => return skip(a),
        };
        *slot = Some(next(a)?);
        Ok(())
    }
}

/// The date format of `added`, read in the server's zone as Prowlarr's `DateTime.ParseExact`.
fn date_format() -> &'static DateFormat {
    static F: std::sync::OnceLock<DateFormat> = std::sync::OnceLock::new();
    F.get_or_init(|| DateFormat::new("yyyy-MM-dd HH:mm:ss").expect("SceneHD's date format compiles"))
}

/// A torrent's release and peers; none when a filter drops it.
fn torrent(
    t: &SceneHd,
    row: &Obj<Row>,
    clock: &Clock<'_>,
    requested: &[u32],
) -> Result<Option<(Release, Option<u64>)>, SearchError> {
    let row = match row {
        Obj::Is(row) => row,
        Obj::Other(v) => return Err(SearchError::Row(format!("a torrent that is {}", kind(v)))),
    };
    // In Prowlarr's order, each failing as its conversion does (there the search; here the
    // torrent).
    let title = text(row.name.as_ref(), "name")?;
    let id = whole(row.id.as_ref(), "id", |_| true)?;
    let added =
        text(row.added.as_ref(), "added")?.ok_or_else(|| SearchError::Row("a torrent without `added`".into()))?;
    let published =
        date_format().parse(&added, clock).map_err(|_| SearchError::Row(format!("`added` {added:?} is not a date")))?;
    let free = int(row.free.as_ref(), "is_freeleech")? == 1;
    let categories = t.caps.map.release_categories(text(row.category.as_ref(), "category")?.as_deref().unwrap_or(""));
    let size = whole(row.size.as_ref(), "size", |_| true)?;
    let grabs = int(row.grabs.as_ref(), "times_completed")?;
    let files = int(row.files.as_ref(), "numfiles")?;
    let seeders = int(row.seeders.as_ref(), "seeders")?;
    let leechers = int(row.leechers.as_ref(), "leechers")?;
    let imdb = match text(row.imdb.as_ref(), "imdbid")? {
        Some(i) => {
            crate::nebulance::imdb_id(&i).ok_or_else(|| SearchError::Row(format!("`imdbid` {i:?} is not a number")))?
        }
        None => None,
    };
    let Some(title) = title.filter(|n| !n.trim().is_empty()) else { return Ok(None) };
    if categories.is_empty() || !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    let details = t.details(id);
    let release = Release {
        title: title.into_owned(),
        guid: Some(details.clone()),
        details: Some(details),
        download: Some(t.download(id)),
        categories,
        size: Some(size),
        // A count below 0 is 0 (EXPLAINED `scenehd-out-of-range`: Prowlarr writes it).
        files: Some(u64::try_from(files).unwrap_or(0)),
        grabs: Some(u64::try_from(grabs).unwrap_or(0)),
        seeders: Some(u64::try_from(seeders).unwrap_or(0)),
        published,
        imdb,
        download_volume_factor: Some(if free { 0.0 } else { 1.0 }),
        upload_volume_factor: Some(1.0),
        minimum_ratio: Some(1.0),
        minimum_seed_time: Some(0),
        ..Release::default()
    };
    // The sum without .NET's 32-bit overflow (EXPLAINED `scenehd-out-of-range`); below 0 is 0.
    Ok(Some((release, Some(u64::try_from(i64::from(seeders) + i64::from(leechers)).unwrap_or(0)))))
}

/// What a JSON value is, for messages.
pub(crate) fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a text",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

/// Text added to a link as .NET's `Uri` escapes it: characters a URI cannot hold as `%XX` of
/// their UTF-8, the rest kept (SceneHD's passkey, TorrentSyndikat's API key; the caller drops
/// white space at the link's end, as `Uri` does).
pub(crate) fn push_uri_escaped(url: &mut String, text: &str) {
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=%".contains(&b) {
            url.push(char::from(b));
        } else {
            let _ = write!(url, "%{b:02X}");
        }
    }
}

/// A number as .NET writes it (`2019`, `1.5`; `11.0` is `11`).
pub(crate) fn number_text(n: &serde_json::Number) -> String {
    match n.as_f64() {
        Some(f) if n.is_f64() && f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", f as i64),
        _ => n.to_string(),
    }
}

/// `Value<string>`: a text as it is, a number as .NET writes it, a boolean `True` or `False`;
/// missing or null is none; a list or an object fails.
pub(crate) fn text<'a>(v: Option<&'a Field>, field: &str) -> Result<Option<Cow<'a, str>>, SearchError> {
    match v {
        None | Some(Field::Null) => Ok(None),
        Some(Field::Text(s)) => Ok(Some(Cow::Borrowed(s))),
        Some(Field::Int(n)) => Ok(Some(Cow::Owned(n.to_string()))),
        Some(Field::Bool(b)) => Ok(Some(Cow::Borrowed(if *b { "True" } else { "False" }))),
        Some(Field::Other(v)) => match &**v {
            Value::Number(n) => Ok(Some(Cow::Owned(number_text(n)))),
            other => Err(SearchError::Row(format!("`{field}` is {}, not a text", kind(other)))),
        },
    }
}

/// `Value<long>` and `Value<int>` (`Convert.ChangeType`): missing is 0; a number (a fraction
/// rounded half to even), a text as `long.Parse` reads it (spaces around, a sign), `true` 1 and
/// `false` 0; null, an empty text, any other text, a list or an object fail, as does a number
/// out of range.
pub(crate) fn whole(v: Option<&Field>, field: &str, range: fn(i64) -> bool) -> Result<i64, SearchError> {
    let bad = |why: &str| SearchError::Row(format!("`{field}` {why}"));
    let n = match v {
        None => Some(0),
        Some(Field::Null) => return Err(bad("is null")),
        Some(Field::Bool(b)) => Some(i64::from(*b)),
        Some(Field::Int(n)) => Some(*n),
        Some(Field::Text(s)) => parse_int64(s),
        Some(Field::Other(v)) => match &**v {
            Value::Number(n) => n
                .as_f64()
                .filter(|_| n.is_f64())
                .map(f64::round_ties_even)
                .filter(|r| r.abs() < 9.2e18)
                .map(|r| r as i64),
            other => return Err(bad(&format!("is {}", kind(other)))),
        },
    };
    n.filter(|&n| range(n)).ok_or_else(|| bad("is not a whole number in range"))
}

fn int(v: Option<&Field>, field: &str) -> Result<i32, SearchError> {
    whole(v, field, |n| i32::try_from(n).is_ok()).map(|n| n as i32)
}

#[cfg(test)]
mod tests {
    use dredgr_engine::date::{Clock, FixedZone, Timestamp};
    use dredgr_engine::release::Release;
    use dredgr_engine::search::{Query, Response, SearchError, SearchType};
    use serde_json::Value;

    use super::{SceneHd, read};

    const BASE: &str = "https://scenehd.org/";
    const KEY: &str = "dredgr-fake-scenehd-key-00000001";
    const LOCAL: FixedZone = FixedZone(3600);

    fn shd(key: &str) -> SceneHd {
        SceneHd::new(BASE.into(), |n| if n == "passkey" { key } else { "" })
    }

    fn q(kind: SearchType, text: &str, imdb: &str, categories: Vec<u32>) -> Query {
        let some = |v: &str| (!v.is_empty()).then(|| v.to_string());
        Query { kind, q: some(text), imdbid: some(imdb), categories, ..Query::default() }
    }

    /// The requests as Prowlarr's (golden `native/scenehd.json`, `modes-*`, `cats-*`,
    /// `passkey-*`): the passkey, the IMDb id (movies only) before the term trimmed and cleaned,
    /// a show's episode, the site's categories in the caps' order; books asked too; an id the
    /// caps lack, or a category the site does not have, not asked.
    #[test]
    fn requests_are_prowlarrs() {
        let t = shd(KEY);
        let at = |rest: &str| Some(format!("{BASE}browse.php?api=&passkey={KEY}&search={rest}"));
        assert_eq!(t.search_url(&q(SearchType::Search, "", "", vec![])), at(""));
        assert_eq!(t.search_url(&q(SearchType::Search, "  lead  and   trail  ", "", vec![])), at("lead++and+++trail"));
        assert_eq!(
            t.search_url(&q(SearchType::Search, "Café & co +1 \"quoted\" a’b–c 100% (x) [y] ;=", "", vec![])),
            at("Caf%C3%A9++co+%2B1+quoted+a%27b-c+100%25+(x)+%5By%5D+")
        );
        assert_eq!(t.search_url(&q(SearchType::Movie, "Some Film", "tt0111161", vec![])), at("tt0111161+Some+Film"));
        assert_eq!(t.search_url(&q(SearchType::Movie, "", "111161", vec![])), at("tt0111161"));
        assert_eq!(t.search_url(&q(SearchType::Book, "Some Book: Part 2", "", vec![])), at("Some+Book+Part+2"));
        let mut tv = q(SearchType::Tv, "Some Show", "", vec![]);
        tv.season = Some("1".into());
        tv.ep = Some("2".into());
        assert_eq!(t.search_url(&tv), at("Some+Show+S01E02"));
        tv.q = None;
        assert_eq!(t.search_url(&tv), at("S01E02"));
        assert_eq!(t.search_url(&q(SearchType::Search, "", "", vec![2000])), at("&cat=2%2C1%2C4%2C8%2C22%2C16"));
        assert_eq!(t.search_url(&q(SearchType::Search, "", "", vec![5040, 2050, 2045])), at("&cat=2%2C8%2C5%2C7%2C22"));
        assert_eq!(t.search_url(&q(SearchType::Search, "", "", vec![100_001])), at("&cat=1"));
        for query in [q(SearchType::Search, "x", "", vec![7000]), q(SearchType::Tv, "Some Show", "tt0320037", vec![])] {
            assert_eq!(t.search_url(&query), None, "{query:?}");
        }
        let odd = shd("dredgr-fake-scenehd key+000/0=1&");
        assert_eq!(
            odd.search_url(&q(SearchType::Search, "", "", vec![])),
            Some(format!("{BASE}browse.php?api=&passkey=dredgr-fake-scenehd+key%2B000%2F0%3D1%26&search="))
        );
        assert_eq!(
            odd.download(4203),
            format!("{BASE}download.php?id=4203&passkey=dredgr-fake-scenehd%20key+000/0=1&")
        );
        assert_eq!(
            shd(" dredgr-fake-scenehd-key-000001 ").download(4203),
            format!("{BASE}download.php?id=4203&passkey=%20dredgr-fake-scenehd-key-000001")
        );
    }

    fn answer(status: u16, body: &str) -> Response {
        Response {
            status,
            headers: vec![("content-type".into(), "application/json".into())],
            body: body.as_bytes().to_vec(),
        }
    }

    fn rows(body: &str) -> Result<Vec<Release>, SearchError> {
        let clock = Clock { now: Timestamp(1_795_000_000), zone: &LOCAL };
        read(&shd(KEY), &answer(200, body), &clock, &[]).map(|r| r.releases.iter().map(|r| r.to_owned()).collect())
    }

    const ROW: &str = r#"{"id": "4203", "name": "Some Film 2019", "added": "2026-11-10 12:34:56", "is_freeleech": "0", "category": "1", "size": "1024", "times_completed": "140", "numfiles": "12", "seeders": "25", "leechers": "4", "imdbid": "tt0111161"}"#;

    fn with(change: &str) -> String {
        let mut v: serde_json::Map<String, Value> = serde_json::from_str(ROW).expect("row");
        let c: serde_json::Map<String, Value> = serde_json::from_str(change).expect("change");
        for (k, x) in c {
            if x == Value::String("<gone>".into()) {
                v.remove(&k);
            } else {
                v.insert(k, x);
            }
        }
        format!("[{}]", Value::Object(v))
    }

    /// Rows (observed `rows` and the variant groups): `Value<T>`'s conversions, a missing number
    /// 0, the date in the server's zone.
    #[test]
    fn rows_are_read_as_observed() {
        let r = rows(&format!("[{ROW}]")).expect("read");
        let x = &r[0];
        assert_eq!(
            (x.title.as_str(), x.guid.as_deref(), x.download.as_deref()),
            (
                "Some Film 2019",
                Some("https://scenehd.org/details.php?id=4203"),
                Some("https://scenehd.org/download.php?id=4203&passkey=dredgr-fake-scenehd-key-00000001")
            )
        );
        assert_eq!(
            (x.categories.as_slice(), x.size, x.files, x.grabs, x.seeders, x.imdb),
            (&[2040, 100_001][..], Some(1024), Some(12), Some(140), Some(25), Some(111_161))
        );
        // 12:34:56 at UTC+1.
        assert_eq!(
            (x.download_volume_factor, x.minimum_ratio, x.minimum_seed_time, x.published),
            (Some(1.0), Some(1.0), Some(0), Timestamp(1_794_310_496))
        );
        let one = |change: &str| rows(&with(change)).map(|r| r.into_iter().next());
        assert_eq!(one(r#"{"name": 1.50}"#).expect("read").map(|r| r.title), Some("1.5".into()));
        assert_eq!(one(r#"{"name": true}"#).expect("read").map(|r| r.title), Some("True".into()));
        assert_eq!(
            one(r#"{"name": "2026-11-10T12:34:56"}"#).expect("read").map(|r| r.title),
            Some("2026-11-10T12:34:56".into())
        );
        for gone in [
            r#"{"name": null}"#,
            r#"{"name": "<gone>"}"#,
            r#"{"name": " "}"#,
            r#"{"category": null}"#,
            r#"{"category": "999"}"#,
            r#"{"category": " 1 "}"#,
        ] {
            assert_eq!(one(gone).expect("read").map(|r| r.title), None, "{gone}");
        }
        assert_eq!(
            one(r#"{"id": "<gone>", "size": "<gone>", "numfiles": true}"#)
                .expect("read")
                .map(|r| (r.guid, r.size, r.files)),
            Some((Some("https://scenehd.org/details.php?id=0".into()), Some(0), Some(1)))
        );
        assert_eq!(
            one(r#"{"id": 4203.5, "category": 1.0, "size": 1024.5}"#).expect("read").map(|r| (
                r.guid,
                r.size,
                r.categories
            )),
            Some((Some("https://scenehd.org/details.php?id=4204".into()), Some(1024), vec![2040, 100_001]))
        );
        for (change, factor) in [
            (r#"{"is_freeleech": "1"}"#, 0.0),
            (r#"{"is_freeleech": true}"#, 0.0),
            (r#"{"is_freeleech": 0.5}"#, 1.0),
            (r#"{"is_freeleech": "2"}"#, 1.0),
            (r#"{"is_freeleech": "<gone>"}"#, 1.0),
        ] {
            assert_eq!(one(change).expect("read").and_then(|r| r.download_volume_factor), Some(factor), "{change}");
        }
        for (change, imdb) in [
            (r#"{"imdbid": 111161}"#, Some(111_161)),
            (r#"{"imdbid": "tt0"}"#, None),
            (r#"{"imdbid": "TT0111161"}"#, None),
            (r#"{"imdbid": "tt123456789"}"#, None),
            (r#"{"imdbid": null}"#, None),
        ] {
            assert_eq!(one(change).expect("read").and_then(|r| r.imdb), imdb, "{change}");
        }
        // Below 0 is 0 (EXPLAINED `scenehd-out-of-range`).
        assert_eq!(
            one(r#"{"seeders": "-3", "times_completed": -3}"#).expect("read").map(|r| (r.seeders, r.grabs)),
            Some((Some(0), Some(0)))
        );
        for fails in [
            r#"{"id": "abc"}"#,
            r#"{"id": null}"#,
            r#"{"id": ""}"#,
            r#"{"added": "<gone>"}"#,
            r#"{"added": "2026-11-10T12:34:56"}"#,
            r#"{"added": " 2026-11-10 12:34:56 "}"#,
            r#"{"added": "2026-11-10 2:34:56"}"#,
            r#"{"added": "2026-02-30 12:34:56"}"#,
            r#"{"added": 1794313296}"#,
            r#"{"is_freeleech": "yes"}"#,
            r#"{"category": [1]}"#,
            r#"{"size": "8 GB"}"#,
            r#"{"times_completed": "3000000000"}"#,
            r#"{"seeders": ""}"#,
            r#"{"imdbid": {"id": 1}}"#,
        ] {
            assert!(one(fails).is_err(), "{fails}");
        }
    }

    /// Answers (observed `object*`, `list-*`, `null`, `comment`, `single-quotes`, `bom`,
    /// `trailing`, `e401`), and the refusal (`refused*`, EXPLAINED `scenehd-refused`).
    #[test]
    fn answers_and_the_refusal() {
        assert_eq!(rows("[]").map(|r| r.len()), Ok(0));
        assert_eq!(rows(&format!("/* x */[{ROW}]")).map(|r| r.len()), Ok(1));
        for fails in
            ["", "null", "\"x\"", "{}", "{\"error\": \"x\"}", "[1]", "[null]", "[[1]]", "\u{feff}[]", "[] x", "[][]"]
        {
            assert!(rows(fails).is_err(), "{fails:?}");
        }
        let refused = Err(SearchError::Response("The passkey is invalid. Check the indexer configuration.".into()));
        assert_eq!(rows("User not found or passkey not set").map(|r| r.len()), refused);
        assert_eq!(rows("{\"error\": \"User not found or passkey not set\"}").map(|r| r.len()), refused);
        assert_eq!(rows(&with(r#"{"name": "Film User not found or passkey not set"}"#)).map(|r| r.len()), Ok(1));
        let clock = Clock { now: Timestamp(0), zone: &LOCAL };
        assert_eq!(read(&shd(KEY), &answer(401, &format!("[{ROW}]")), &clock, &[]).map(|o| o.releases.len()), Ok(1));
    }
}
