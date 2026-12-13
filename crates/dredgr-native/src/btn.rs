//! BroadcasTheNet, whose protocol Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/BroadcastheNet/*.cs` speaks (read as data, the custom-code rule); the
//! answer's shape from the recorded answer in Sonarr 3's test files; no public API documentation
//! could be read without an account. Checked against Prowlarr in the mock: goldens
//! `native/btn.json` and `btn-clock.json` (`cargo xt compare native btn`), replayed by
//! `compare_native::replay`.
//!
//! - No login: every search is a JSON-RPC 2.0 call, `POST <base URL>` with an indented JSON body
//!   `{"jsonrpc": "2.0", "method": "getTorrents", "params": [<key>, {<filter>}, <count>,
//!   <offset>], "id": "<8 hex digits>"}`; the filter's `category`, `name`, `search`, `tvdb`,
//!   `imdb`, `tvrage` as a TV search needs them.
//! - Answer: `{"result": {"torrents": {"<id>": {..}}, "results": ".."}}`, numbers as texts; an
//!   `error` or no `result` fails the search; "Call Limit Exceeded" anywhere in it is the site's
//!   150 calls an hour.
//! - Rows: one release per torrent, in the object's order; the resolution as the category; files
//!   at the torrent's `DownloadURL` (the passkey in it), fetched as linked. A torrent Prowlarr
//!   cannot convert (a value of the wrong kind, a key no whole number, not an object) is left
//!   out (`rows-left-out`).

use std::fmt;
use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::date::{Clock, Timestamp};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases, tags};
use dredgr_engine::search::{Method, Query, Request, Response, SearchError, SearchType, Step};
use serde::de::{Deserializer, IgnoredAny, MapAccess, Visitor};

use crate::lenient::{Lenient, parse_int32};
use crate::strict::{Each, Row, Wrong};

use crate::{Rows, Session, Setting, Spec, Steps, Tracker, TrackerRun};

const SETTINGS: &[Setting] =
    &[Setting::password("apiKey", "API Key", "The API key of your BroadcasTheNet account", true)];

pub const SPEC: Spec = Spec {
    id: "btn",
    name: "BroadcasTheNet",
    implementation: "BroadcastheNet",
    description: "BroadcasTheNet (BTN) is an invite-only torrent tracker focused on TV shows",
    links: &["https://api.broadcasthe.net/"],
    legacy: &["http://api.broadcasthe.net/"],
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &["native-force-save", "native-add-empty", "rows-left-out", "btn-negative-count", "btn-relative-link"],
    pages: true,
    query_limit: Some(150),
    ..Spec::DEFAULT
};

/// The tracker's own limit between requests (Prowlarr's `RateLimit`).
pub const SPACING: Duration = Duration::from_secs(5);

/// Releases asked for when the search names no limit, and the most the caps offer.
const LIMITS: (u32, u32) = (100, 1000);

/// The tracker's categories: a torrent's `Resolution`, each with its standard category.
const CATEGORIES: &[(&str, u32)] =
    &[("SD", 5030), ("720p", 5040), ("1080p", 5040), ("1080i", 5040), ("2160p", 5045), ("Portable Device", 5030)];

/// Times a search is asked when the site answers 5xx (observed `e500`, `e503`, `c-503`: the
/// JSON-RPC call is asked three times, where the transport asks a POST once).
const ASKS_5XX: u32 = 3;

#[derive(Debug)]
pub struct Btn {
    pub(crate) base: String,
    key: String,
    pub(crate) caps: Caps,
}

impl Btn {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> Btn {
        let mappings = CATEGORIES
            .iter()
            .map(|&(tracker, standard)| Mapping {
                tracker: tracker.to_string(),
                standard,
                custom: Some(custom_id(tracker)),
                desc: Some(tracker.to_string()),
                default: false,
            })
            .collect();
        let caps = Caps {
            limits: Some(LIMITS),
            search: Mode { params: vec!["q"] },
            tv: Mode { params: vec!["q", "season", "ep", "imdbid", "tvdbid", "rid"] },
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        // The key as given, spaces too (observed `key-spaces`).
        Btn { base, key: get("apiKey").to_string(), caps }
    }

    /// The filters of a search's calls, one each (a season's two), or none when the site is not
    /// asked (observed `modes-*`).
    pub fn filters(&self, q: &Query) -> Vec<Filter> {
        if self.caps.answers_empty(q) {
            return Vec::new();
        }
        let term = q.q.as_deref().unwrap_or("").trim();
        let mut f = Filter { search: (!term.is_empty()).then(|| term.replace(' ', "%")), ..Filter::default() };
        match q.kind {
            SearchType::Search => return vec![f],
            SearchType::Tv => {}
            SearchType::Movie | SearchType::Music | SearchType::Book => return Vec::new(),
        }
        // One id: TVDb's, else IMDb's (`tt` and seven digits), else TVRage's (`tv-ids`).
        let id =
            |v: &Option<String>| v.as_deref().map(str::trim).and_then(|v| v.parse::<i32>().ok()).filter(|&n| n > 0);
        let has_id = if let Some(tvdb) = id(&q.tvdbid) {
            f.tvdb = Some(tvdb.to_string());
            true
        } else if let Some(imdb) = crate::term::imdb(q) {
            f.imdb = Some(imdb);
            true
        } else if let Some(rage) = id(&q.rid) {
            f.tvrage = Some(rage.to_string());
            true
        } else {
            false
        };
        let season = q.season.as_deref().and_then(|s| s.trim().parse::<i32>().ok());
        let ep = q.ep.as_deref().filter(|e| !e.trim().is_empty());
        match (season, ep) {
            // A season: its packs, then its episodes (`tv-season`).
            (Some(s), None) if s > 0 => {
                let packs = Filter { category: Some("Season"), name: Some(format!("Season {s}%")), ..f.clone() };
                vec![packs, Filter { category: Some("Episode"), name: Some(format!("S{s:02}E%")), ..f }]
            }
            (Some(s), Some(e)) if daily(s, e).is_some() => {
                let (m, d) = daily(s, e).expect("checked");
                vec![Filter { category: Some("Episode"), name: Some(format!("{s:04}.{m:02}.{d:02}%")), ..f }]
            }
            (Some(s), Some(e)) if s > 0 && e.trim().parse::<i32>().is_ok_and(|e| e > 0) => {
                let e: i32 = e.trim().parse().expect("checked");
                let name = if e < 100 { format!("S{s:02}E%{e:02}%") } else { format!("S{s:02}E{e:02}%") };
                vec![Filter { category: Some("Episode"), name: Some(name), ..f }]
            }
            // An absolute episode number with an id is not searched (`tv-abs-id`).
            _ if has_id && term.parse::<i32>().is_ok() => Vec::new(),
            _ => vec![f],
        }
    }

    /// The call's body, as Prowlarr's JSON-RPC writer indents it, with `id` its id.
    pub fn body(&self, filter: &Filter, q: &Query, id: &str) -> String {
        let count = q.limit.filter(|&l| l > 0).unwrap_or(LIMITS.0);
        let offset = q.offset.unwrap_or(0);
        let mut out = String::with_capacity(256);
        out.push_str("{\n  \"jsonrpc\": \"2.0\",\n  \"method\": \"getTorrents\",\n  \"params\": [\n    ");
        push_json_string(&mut out, &self.key);
        out.push_str(",\n    ");
        let fields: Vec<(&str, &str)> = [
            ("category", filter.category),
            ("name", filter.name.as_deref()),
            ("search", filter.search.as_deref()),
            ("tvdb", filter.tvdb.as_deref()),
            ("imdb", filter.imdb.as_deref()),
            ("tvrage", filter.tvrage.as_deref()),
        ]
        .into_iter()
        .filter_map(|(k, v)| v.map(|v| (k, v)))
        .collect();
        if fields.is_empty() {
            out.push_str("{}");
        } else {
            out.push_str("{\n");
            for (n, (k, v)) in fields.iter().enumerate() {
                out.push_str("      \"");
                out.push_str(k);
                out.push_str("\": ");
                push_json_string(&mut out, v);
                out.push_str(if n + 1 < fields.len() { ",\n" } else { "\n" });
            }
            out.push_str("    }");
        }
        out.push_str(&format!(",\n    {count},\n    {offset}\n  ],\n  \"id\": \"{id}\"\n}}"));
        out
    }
}

// Files at the torrent's link, the passkey in it (observed: no header).
impl Tracker for Btn {
    caps_and_base!();
    fn search<'a>(&'a self, session: &'a mut Session, query: &'a Query, _: Clock<'a>) -> TrackerRun<'a> {
        let calls = self.filters(query).iter().map(|f| self.body(f, query, &call_id())).collect();
        let run = SearchRun {
            t: self,
            calls,
            next: 0,
            state: State::Ask,
            releases: Releases::default(),
            error: None,
            categories: query.categories.clone(),
            asked: 0,
            retried_401: false,
            seen: Vec::new(),
            rows: Rows::default(),
        };
        TrackerRun::no_login(run, session)
    }
}

/// A daily show's month and day: the season a year of four digits and the episode `MM/dd`, a
/// date that exists (Prowlarr's `ParseExact("yyyy MM/dd")`, observed `tv-daily`, `tv-daily-bad`).
pub(crate) fn daily(season: i32, ep: &str) -> Option<(u32, u32)> {
    let (m, d) = ep.split_once('/')?;
    let two =
        |t: &str| (t.len() == 2 && t.bytes().all(|b| b.is_ascii_digit())).then(|| t.parse::<u32>().ok()).flatten();
    let (m, d) = (two(m)?, two(d)?);
    let leap = season % 4 == 0 && (season % 100 != 0 || season % 400 == 0);
    let days = [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    ((1000..=9999).contains(&season) && (1..=12).contains(&m) && d >= 1 && d <= days[m as usize - 1]).then_some((m, d))
}

/// A call's id: eight hex digits, new for each call as Prowlarr's (a GUID's first eight).
fn call_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u8(0);
    format!("{:08x}", h.finish() as u32)
}

/// A JSON string as Prowlarr's writer escapes it: `"` and `\`, control characters (`\n`, `\t`
/// and the like by name, the rest as `\u00XX`), U+0085, U+2028 and U+2029; other characters
/// as they are.
pub(crate) fn push_json_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 || matches!(c, '\u{85}' | '\u{2028}' | '\u{2029}') => {
                out.push_str(&format!("\\u{:04x}", c as u32))
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// A call's filter: the fields Prowlarr's `BroadcastheNetTorrentQuery` sends, in its order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    pub category: Option<&'static str>,
    pub name: Option<String>,
    pub search: Option<String>,
    pub tvdb: Option<String>,
    pub imdb: Option<String>,
    pub tvrage: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ask,
    Wait,
    Done,
}

/// A BroadcasTheNet search in progress: its calls one after another, their releases together.
pub struct SearchRun<'a> {
    t: &'a Btn,
    calls: Vec<String>,
    next: usize,
    state: State,
    releases: Releases,
    error: Option<SearchError>,
    categories: Vec<u32>,
    /// Times the current call was asked.
    asked: u32,
    retried_401: bool,
    /// The torrents already taken: a season's two calls answer some of them twice, and Prowlarr
    /// keeps the first (observed `tv-season`, `tv-season-paged`).
    seen: Vec<i32>,
    /// The torrents of every call, read or left out.
    rows: Rows,
}

impl Steps for SearchRun<'_> {
    fn step(&mut self, _: &mut Session) -> Step {
        if self.state == State::Ask && self.next >= self.calls.len() {
            self.state = State::Done;
        }
        match self.state {
            State::Ask => {
                self.state = State::Wait;
                self.asked += 1;
                Step::Request(Request {
                    method: Method::Post,
                    url: self.t.base.clone(),
                    headers: vec![("Content-Type".into(), "application/json".into())],
                    body: Some(self.calls[self.next].clone()),
                })
            }
            State::Done => Step::Done(match self.error.take() {
                Some(e) => Err(e),
                None => std::mem::take(&mut self.rows).end(std::mem::take(&mut self.releases)),
            }),
            State::Wait => panic!("BroadcasTheNet: stepped while an answer is owed"),
        }
    }

    fn feed(&mut self, _: &mut Session, resp: Response) {
        assert_eq!(self.state, State::Wait, "BroadcasTheNet: an answer nobody asked for");
        self.state = State::Ask;
        let failed = match resp.status {
            200 => read(
                &self.t.caps.map,
                &resp,
                &self.categories,
                &self.t.base,
                &mut self.seen,
                &mut self.releases,
                &mut self.rows,
            )
            .err(),
            // The key turned away: asked once more, as Prowlarr does (observed `e401`).
            401 if !self.retried_401 => {
                self.retried_401 = true;
                return;
            }
            500..=599 if self.asked < ASKS_5XX => return,
            s => Some(SearchError::Status(s)),
        };
        match failed {
            Some(e) => {
                self.error = Some(e);
                self.state = State::Done;
            }
            None => {
                self.next += 1;
                self.asked = 0;
            }
        }
    }

    fn failed(&self) -> bool {
        self.error.is_some()
    }
}

/// The answer's releases added to `out`, in the site's order (observed `rows`); its torrents
/// counted in `rows`.
fn read(
    map: &CategoryMap,
    resp: &Response,
    requested: &[u32],
    base: &str,
    seen: &mut Vec<i32>,
    out: &mut Releases,
    rows: &mut Rows,
) -> Result<(), SearchError> {
    let ct = resp.header("content-type").unwrap_or("");
    // Only HTML is refused by its type (observed `html`; `charset`, `text-plain` read).
    if ct.contains("text/html") {
        return Err(SearchError::Response("the site answered with HTML: it is likely blocked or down".into()));
    }
    let body = &resp.body[..];
    if contains_ignore_case(body, b"call limit exceeded") {
        return Err(SearchError::RequestLimit(200));
    }
    if body == b"Query execution was interrupted" {
        return Err(SearchError::Response("the API answered with an internal error".into()));
    }
    let answer: Answer =
        serde_json::from_slice(body).map_err(|e| SearchError::Response(format!("not the API's JSON: {e}")))?;
    if answer.error {
        return Err(SearchError::Response("the API answered with an error".into()));
    }
    let Some(result) = answer.result else {
        return Err(SearchError::Response("the API answered with no result".into()));
    };
    // None when the site counts none or sends none (observed `results-zero`, `results-null`,
    // `torrents-null`).
    if result.results == 0 {
        return Ok(());
    }
    let scheme = if base.starts_with("https:") { "https" } else { "http" };
    let mut categories = Vec::new();
    for t in result.torrents {
        if let Some(Some((release, peers))) = rows.count(torrent(map, t, requested, scheme, seen, &mut categories))? {
            out.push_with_peers(&release, peers);
        }
    }
    Ok(())
}

/// A torrent's release and peers; none when a filter drops it or it was taken already. A torrent
/// with a value of the wrong kind, or under a key no whole number, fails ([`SearchError::Row`]).
fn torrent(
    map: &CategoryMap,
    t: Result<Torrent, String>,
    requested: &[u32],
    scheme: &str,
    seen: &mut Vec<i32>,
    categories: &mut Vec<u32>,
) -> Result<Option<(Release, Option<u64>)>, SearchError> {
    let t = &t.map_err(SearchError::Row)?;
    let origin =
        t.origin.as_deref().ok_or_else(|| SearchError::Row("a torrent without its origin".into()))?.to_uppercase();
    let container = t.container.as_deref().ok_or_else(|| SearchError::Row("a torrent without its container".into()))?;
    let release_name =
        t.release_name.as_deref().ok_or_else(|| SearchError::Row("a torrent without its release name".into()))?;
    let category = t.category.as_deref().ok_or_else(|| SearchError::Row("a torrent without its category".into()))?;
    let link =
        t.download_url.as_deref().ok_or_else(|| SearchError::Row("a torrent without its download link".into()))?;
    let download = download_link(link, scheme)?;
    let title = title(release_name, container);
    categories.clear();
    if let Some(r) = t.resolution.as_deref() {
        map.add_release_categories(r, categories, 0);
    }
    if categories.is_empty() {
        categories.push(5000);
    }
    // Dropped (observed `release-blank`, `modes-cats`): no title, or none of the
    // categories asked for.
    if title.trim().is_empty()
        || !dredgr_engine::categories::wanted(categories, requested)
        || seen.contains(&t.torrent_id)
    {
        return Ok(None);
    }
    seen.push(t.torrent_id);
    let mut flags = 0;
    if origin == "INTERNAL" {
        flags |= tags::INTERNAL;
    }
    if origin == "SCENE" {
        flags |= tags::SCENE;
    }
    let positive = |n: Option<i64>| n.filter(|&n| n > 0).map(|n| n as u64);
    let imdb =
        t.imdb.as_deref().filter(|i| !i.trim().is_empty()).and_then(parse_int32).and_then(|n| positive(Some(n.into())));
    // A negative count is read as none of them (EXPLAINED `btn-negative-count`); the peers
    // are the sum as the site gives it.
    let count = |n: Option<i32>| n.map(|n| u64::try_from(n).unwrap_or(0));
    let peers = t.seeders.zip(t.leechers).map(|(s, l)| u64::try_from(i64::from(s) + i64::from(l)).unwrap_or(0));
    let release = Release {
        title,
        guid: Some(format!("BTN-{}", t.torrent_id)),
        details: Some(format!("{scheme}://broadcasthe.net/torrents.php?id={}&torrentid={}", t.group_id, t.torrent_id)),
        download: Some(download),
        infohash: t.info_hash.clone(),
        categories: categories.to_vec(),
        size: Some(t.size),
        grabs: count(t.snatched),
        seeders: count(t.seeders),
        published: Timestamp(t.time),
        download_volume_factor: Some(0.0),
        upload_volume_factor: Some(1.0),
        minimum_ratio: Some(1.0),
        minimum_seed_time: Some(if category.to_uppercase() == "SEASON" { 432_000 } else { 86_400 }),
        imdb,
        tvdb: positive(t.tvdb.map(i64::from)),
        tvrage: positive(t.tvrage.map(i64::from)),
        tags: flags,
        ..Release::default()
    };
    Ok(Some((release, peers)))
}

/// The torrent's link with the request's scheme in place of `http:` or `https:` (Prowlarr's
/// `^https?:`, case kept); one that is not absolute fails the torrent, which is left out, where
/// Prowlarr's API fails the search with a 500 (EXPLAINED `btn-relative-link`).
fn download_link(link: &str, scheme: &str) -> Result<String, SearchError> {
    let rest = link.strip_prefix("https:").or_else(|| link.strip_prefix("http:"));
    let link = match rest {
        Some(rest) => format!("{scheme}:{rest}"),
        None => link.to_string(),
    };
    let absolute = link.split_once(':').is_some_and(|(s, _)| {
        s.len() > 1
            && s.starts_with(|c: char| c.is_ascii_alphabetic())
            && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
    });
    if absolute { Ok(link) } else { Err(SearchError::Row(format!("the download link {link:?} is not absolute"))) }
}

/// The release's title: its name without backslashes; in an `M2TS` or `ISO` container
/// `H.264`/`H264` read `AVC` and `H.265`/`H265` read `HEVC`, as whole words (observed `rows`).
fn title(name: &str, container: &str) -> String {
    let name = name.replace('\\', "");
    if !matches!(container.to_uppercase().as_str(), "M2TS" | "ISO") {
        return name;
    }
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    let mut out = String::with_capacity(name.len());
    let mut rest = name.as_str();
    while let Some(i) = rest.find('H') {
        let before = rest[..i].chars().last().or_else(|| out.chars().last());
        out.push_str(&rest[..i]);
        let tail = &rest[i + 1..];
        let digits = tail.strip_prefix('.').unwrap_or(tail);
        let codec = match digits.get(..3) {
            Some("264") => Some("AVC"),
            Some("265") => Some("HEVC"),
            _ => None,
        };
        let end = i + 1 + (tail.len() - digits.len()) + 3;
        match codec {
            Some(c) if !word(before) && !word(rest[end..].chars().next()) => {
                out.push_str(c);
                rest = &rest[end..];
            }
            _ => {
                out.push('H');
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out
}

fn contains_ignore_case(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w.eq_ignore_ascii_case(needle))
}

/// The JSON-RPC answer: whether `error` is set (not null), and `result`.
struct Answer {
    error: bool,
    result: Option<ResultBody>,
}

struct ResultBody {
    results: i32,
    torrents: Vec<Result<Torrent, String>>,
}

/// A torrent's fields as Prowlarr's reader holds them.
#[derive(Default)]
struct Torrent {
    torrent_id: i32,
    group_id: i32,
    snatched: Option<i32>,
    seeders: Option<i32>,
    leechers: Option<i32>,
    size: i64,
    time: i64,
    tvdb: Option<i32>,
    tvrage: Option<i32>,
    category: Option<String>,
    container: Option<String>,
    resolution: Option<String>,
    origin: Option<String>,
    release_name: Option<String>,
    imdb: Option<String>,
    info_hash: Option<String>,
    download_url: Option<String>,
}

impl<'de> serde::Deserialize<'de> for Answer {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Answer;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a JSON-RPC answer")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Answer, A::Error> {
                let mut answer = Answer { error: false, result: None };
                while let Some(k) = a.next_key::<std::borrow::Cow<'de, str>>()? {
                    match k.to_ascii_lowercase().as_str() {
                        "error" => answer.error = !matches!(a.next_value::<Lenient>()?, Lenient::None),
                        "result" => answer.result = a.next_value::<Option<ResultBody>>()?,
                        _ => {
                            a.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(answer)
            }
        }
        d.deserialize_map(V)
    }
}

impl<'de> serde::Deserialize<'de> for ResultBody {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = ResultBody;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("the result object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<ResultBody, A::Error> {
                let mut r = ResultBody { results: 0, torrents: Vec::new() };
                while let Some(k) = a.next_key::<std::borrow::Cow<'de, str>>()? {
                    match k.to_ascii_lowercase().as_str() {
                        "results" => r.results = a.next_value::<Lenient>()?.int32("results")?.unwrap_or(0),
                        "torrents" => r.torrents = a.next_value::<Option<Torrents>>()?.map_or_else(Vec::new, |t| t.0),
                        _ => {
                            a.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(r)
            }
        }
        d.deserialize_map(V)
    }
}

/// The torrents' object in its order, each key a whole number; a key given twice keeps its first
/// place with its last value (observed `key-twice`; a list fails, `torrents-list`). A torrent
/// not an object, of a value of the wrong kind or under a key no whole number is left out.
struct Torrents(Vec<Result<Torrent, String>>);

impl<'de> serde::Deserialize<'de> for Torrents {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Torrents;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("the torrents' object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Torrents, A::Error> {
                let mut keys: Vec<Option<i32>> = Vec::new();
                let mut out: Vec<Result<Torrent, String>> = Vec::new();
                while let Some(k) = a.next_key::<std::borrow::Cow<'de, str>>()? {
                    let Each(t) = a.next_value::<Each<Torrent>>()?;
                    let key = parse_int32(&k);
                    let t = if key.is_some() { t } else { Err(format!("a torrent's key {k:?} is not a whole number")) };
                    match keys.iter().position(|&x| key.is_some() && x == key) {
                        Some(i) => out[i] = t,
                        None => {
                            keys.push(key);
                            out.push(t);
                        }
                    }
                }
                Ok(Torrents(out))
            }
        }
        d.deserialize_map(V)
    }
}

impl Row for Torrent {
    const WHAT: &'static str = "a torrent";
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A, w: &mut Wrong) -> Result<(), A::Error> {
        let (t, v) = (self, a.next_value::<Lenient>()?);
        // Every field Prowlarr's reader converts, the unused ones too: a value it cannot convert
        // leaves the torrent out (Prowlarr fails the search).
        match k {
            "torrentid" => t.torrent_id = w.take(v.int32(k)).unwrap_or(0),
            "groupid" => t.group_id = w.take(v.int32(k)).unwrap_or(0),
            "seriesid" => w.take(v.int32(k).map(drop)),
            "snatched" => t.snatched = w.take(v.int32(k)),
            "seeders" => t.seeders = w.take(v.int32(k)),
            "leechers" => t.leechers = w.take(v.int32(k)),
            "size" => t.size = w.take(v.int64(k)).unwrap_or(0),
            "time" => t.time = w.take(v.int64(k)).unwrap_or(0),
            "tvdbid" => t.tvdb = w.take(v.int32(k)),
            "tvrageid" => t.tvrage = w.take(v.int32(k)),
            "category" => t.category = w.take(v.text(k)),
            "container" => t.container = w.take(v.text(k)),
            "resolution" => t.resolution = w.take(v.text(k)),
            "origin" => t.origin = w.take(v.text(k)),
            "releasename" => t.release_name = w.take(v.text(k)),
            "imdbid" => t.imdb = w.take(v.text(k)),
            "infohash" => t.info_hash = w.take(v.text(k)),
            "downloadurl" => t.download_url = w.take(v.text(k)),
            "groupname" | "series" | "seriesbanner" | "seriesposter" | "youtubetrailer" | "source" | "codec" => {
                w.take(v.text(k).map(drop))
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_titles(body: &str) -> Result<Vec<String>, SearchError> {
        let t = Btn::new("https://api.test/".into(), |_| "k");
        let resp = Response {
            status: 200,
            headers: vec![("content-type".into(), "application/json".into())],
            body: body.as_bytes().to_vec(),
        };
        let mut out = Releases::default();
        let mut rows = Rows::default();
        read(&t.caps.map, &resp, &[], &t.base, &mut Vec::new(), &mut out, &mut rows)?;
        rows.end(out).map(|o| o.releases.iter().map(|r| r.title().to_string()).collect())
    }

    #[test]
    fn a_torrent_that_is_no_object_is_left_out() {
        let good = r#""9":{"TorrentID":"9","GroupID":"9","Category":"Episode","Seeders":"2","Leechers":"3","Container":"MKV","Resolution":"720p","Origin":"Scene","ReleaseName":"R9","Size":"10","Time":"100","DownloadURL":"https://x.test/d?id=9"}"#;
        for odd in ["null", "5", "-5", "1.5", "true", r#""text""#, "[1]"] {
            let body = format!(r#"{{"result":{{"results":"2","torrents":{{"1":{odd},{good}}}}}}}"#);
            assert_eq!(read_titles(&body).ok(), Some(vec!["R9".to_string()]), "{odd}");
        }
    }

    #[test]
    fn a_result_object_broken_inside_fails_the_answer() {
        assert!(read_titles(r#"{"result":{"results":"1",}}"#).is_err());
    }

    #[test]
    fn daily_dates_need_two_digit_month_and_day() {
        let rows = [
            (2026, "1/05", None),
            (2026, "01/5", None),
            (2026, "13/01", None),
            (2026, "02/29", None),
            (2024, "02/29", Some((2, 29))),
            (999, "01/01", None),
        ];
        for (season, ep, want) in rows {
            assert_eq!(daily(season, ep), want, "{season} {ep}");
        }
    }

    #[test]
    fn control_characters_are_written_as_unicode_escapes() {
        let mut out = String::new();
        push_json_string(&mut out, "\u{1}\u{85}\u{2028}\u{2029}");
        assert_eq!(out, r#""\u0001\u0085\u2028\u2029""#);
    }
}
