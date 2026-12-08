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
use dredgr_engine::date::Timestamp;
use dredgr_engine::definition::Privacy;
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases, tags};
use dredgr_engine::search::{Method, Query, Request, Response, SearchError, SearchType, Step};
use serde::de::{Deserializer, IgnoredAny, MapAccess, Visitor};

use crate::lenient::{Lenient, parse_int32};
use crate::strict::{Each, Row, Wrong};

use crate::{Rows, Setting, SettingKind, Spec};

const SETTINGS: &[Setting] = &[Setting {
    name: "apiKey",
    label: "API Key",
    kind: SettingKind::Password,
    help: "The API key of your BroadcasTheNet account",
    required: true,
    default: "",
}];

pub const SPEC: Spec = Spec {
    id: "btn",
    name: "BroadcasTheNet",
    implementation: "BroadcastheNet",
    description: "BroadcasTheNet (BTN) is an invite-only torrent tracker focused on TV shows",
    language: "en-US",
    links: &["https://api.broadcasthe.net/"],
    legacy: &["http://api.broadcasthe.net/"],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &["native-force-save", "native-add-empty", "rows-left-out", "btn-negative-count", "btn-relative-link"],
    pages: true,
    lengths: &[],
    query_limit: Some(150),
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

    pub(crate) fn secrets(&self) -> Vec<&str> {
        vec![self.key.as_str()]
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

    pub(crate) fn search<'a>(&'a self, query: &Query) -> SearchRun<'a> {
        let calls = self.filters(query).iter().map(|f| self.body(f, query, &call_id())).collect();
        SearchRun {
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
        }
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

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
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

    pub fn feed(&mut self, resp: Response) {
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

    pub fn failed(&self) -> bool {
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
    use dredgr_engine::search::Unread;

    use super::*;

    fn btn() -> Btn {
        Btn::new("https://api.test/".into(), |_| "k")
    }

    fn q(kind: SearchType, text: &str) -> Query {
        Query { kind, q: Some(text.into()), ..Query::default() }
    }

    /// The filters (observed `modes-*`): the term trimmed, spaces as `%`; one id, TVDb's first;
    /// a season's packs then episodes; a daily show's date; an episode's name; an absolute number
    /// with an id asks nothing; movie, music and book searches ask nothing.
    #[test]
    fn the_filters_are_prowlarrs() {
        let t = btn();
        let names = |q: Query| {
            t.filters(&q)
                .into_iter()
                .map(|f| (f.category, f.name, f.search, f.tvdb, f.imdb, f.tvrage))
                .collect::<Vec<_>>()
        };
        let s = |v: &str| Some(v.to_string());
        assert_eq!(names(q(SearchType::Search, "  lead  and ")), [(None, None, s("lead%%and"), None, None, None)]);
        assert_eq!(
            names(Query { season: s("1"), ..q(SearchType::Tv, "Some Show") }),
            [
                (Some("Season"), s("Season 1%"), s("Some%Show"), None, None, None),
                (Some("Episode"), s("S01E%"), s("Some%Show"), None, None, None)
            ]
        );
        assert_eq!(
            names(Query { season: s("3"), ep: s("100"), ..q(SearchType::Tv, "") }),
            [(Some("Episode"), s("S03E100%"), None, None, None, None)]
        );
        assert_eq!(
            names(Query { season: s("12"), ep: s("7"), ..q(SearchType::Tv, "") }),
            [(Some("Episode"), s("S12E%07%"), None, None, None, None)]
        );
        assert_eq!(
            names(Query { season: s("2024"), ep: s("11/05"), ..q(SearchType::Tv, "x") }),
            [(Some("Episode"), s("2024.11.05%"), s("x"), None, None, None)]
        );
        assert_eq!(
            names(Query { season: s("2024"), ep: s("13/45"), ..q(SearchType::Tv, "x") }),
            [(None, None, s("x"), None, None, None)]
        );
        assert_eq!(
            names(Query { season: s("1"), ep: s("E2"), ..q(SearchType::Tv, "x") }),
            [(None, None, s("x"), None, None, None)]
        );
        assert_eq!(
            names(Query { tvdbid: s("71998"), imdbid: s("tt0320037"), rid: s("4055"), ..q(SearchType::Tv, "") }),
            [(None, None, None, s("71998"), None, None)]
        );
        assert_eq!(
            names(Query { imdbid: s("320037"), ..q(SearchType::Tv, "") }),
            [(None, None, None, None, s("tt0320037"), None)]
        );
        assert_eq!(
            names(Query { tvdbid: s("0"), rid: s("4055"), ..q(SearchType::Tv, "x") }),
            [(None, None, s("x"), None, None, s("4055"))]
        );
        assert!(names(Query { tvdbid: s("71998"), ..q(SearchType::Tv, "12") }).is_empty());
        assert_eq!(names(q(SearchType::Tv, "12")).len(), 1);
        for none in [
            q(SearchType::Movie, "x"),
            q(SearchType::Music, "x"),
            q(SearchType::Book, "x"),
            Query { categories: vec![2000], ..Query::default() },
        ] {
            assert!(names(none.clone()).is_empty(), "{none:?}");
        }
    }

    /// The body as Prowlarr's writer indents it (observed, `modes-a` `q-special`, `paging`).
    #[test]
    fn the_body_is_prowlarrs() {
        let t = Btn::new("https://api.test/".into(), |_| "  key\"  ");
        let f = Filter {
            category: Some("Episode"),
            name: Some("S01E%02%".into()),
            search: Some("Café%\"x\"\u{2028}\t".into()),
            ..Filter::default()
        };
        let body = t.body(&f, &Query { limit: Some(20), offset: Some(40), ..Query::default() }, "0ba718c4");
        assert_eq!(
            body,
            "{\n  \"jsonrpc\": \"2.0\",\n  \"method\": \"getTorrents\",\n  \"params\": [\n    \"  key\\\"  \",\n    {\n      \"category\": \"Episode\",\n      \"name\": \"S01E%02%\",\n      \"search\": \"Café%\\\"x\\\"\\u2028\\t\"\n    },\n    20,\n    40\n  ],\n  \"id\": \"0ba718c4\"\n}"
        );
        let empty = t.body(&Filter::default(), &Query { limit: Some(0), ..Query::default() }, "x");
        assert!(empty.contains("\"  key\\\"  \",\n    {},\n    100,\n    0\n  ]"), "{empty}");
        let ids: std::collections::HashSet<String> = (0..20).map(|_| call_id()).collect();
        assert!(ids.len() > 15 && ids.iter().all(|i| i.len() == 8 && i.bytes().all(|b| b.is_ascii_hexdigit())));
    }

    #[test]
    fn titles_rename_codecs_in_disc_containers() {
        assert_eq!(title(r"Back\slash.S01\x264", "MKV"), "Backslash.S01x264");
        assert_eq!(title("Show.S01.1080p.BluRay.AVC.H.264.REMUX", "ISO"), "Show.S01.1080p.BluRay.AVC.AVC.REMUX");
        assert_eq!(title("Show S01E01 H264 H.265 xH264 H2640 h.264", "m2ts"), "Show S01E01 AVC HEVC xH264 H2640 h.264");
        assert_eq!(title("Show.H.264", "MKV"), "Show.H.264");
        assert_eq!(title("Some.UHD.BluRay.H.265-GRP", "M2TS"), "Some.UHD.BluRay.HEVC-GRP");
    }

    fn json(ct: &str, body: &str) -> Response {
        Response { status: 200, headers: vec![("content-type".into(), ct.into())], body: body.as_bytes().to_vec() }
    }

    fn torrent(id: u32, extra: &str) -> String {
        format!(
            r#""{id}":{{"TorrentID":"{id}","GroupID":"9","Category":"Episode","Seeders":"2","Leechers":"3","Container":"MKV","Resolution":"720p","Origin":"Scene","ReleaseName":"R{id}","Size":"10","Time":"100","DownloadURL":"https://x.test/d?id={id}"{extra}}}"#
        )
    }

    fn read_page(body: &str, requested: &[u32]) -> Result<Vec<String>, SearchError> {
        let t = btn();
        let mut out = Releases::default();
        let mut rows = Rows::default();
        read(&t.caps.map, &json("application/json", body), requested, &t.base, &mut Vec::new(), &mut out, &mut rows)?;
        rows.end(out).map(|o| o.releases.iter().map(|r| r.title().to_string()).collect())
    }

    /// Answers and rows (observed, the failing and variant groups).
    #[test]
    fn answers_are_read_as_prowlarr_reads_them() {
        let t = btn();
        let page = |torrents: &[String], results: &str| {
            format!(r#"{{"id":"x","result":{{"torrents":{{{}}},"results":{results}}}}}"#, torrents.join(","))
        };
        assert_eq!(
            read_page(&page(&[torrent(3, ""), torrent(1, r#","ReleaseName":"  ""#), torrent(2, "")], r#""9""#), &[])
                .expect("read"),
            ["R3", "R2"]
        );
        assert_eq!(
            read_page(&page(&[torrent(3, ""), torrent(2, ""), torrent(3, r#","ReleaseName":"again""#)], r#""9""#), &[])
                .expect("read"),
            ["again", "R2"]
        );
        assert_eq!(read_page(&page(&[torrent(3, "")], r#""0""#), &[]).expect("none counted"), Vec::<String>::new());
        assert_eq!(read_page(&page(&[torrent(3, "")], "null"), &[]).expect("none counted"), Vec::<String>::new());
        assert_eq!(
            read_page(&page(&[torrent(3, r#","Resolution":"SD""#), torrent(4, "")], "3"), &[5030]).expect("read"),
            ["R3"]
        );
        assert_eq!(
            read_page(r#"{"result":{"torrents":null,"results":"5"}}"#, &[]).expect("none"),
            Vec::<String>::new()
        );
        for ok in [
            r#","Seeders":"""#,
            r#","Seeders":null"#,
            r#","Size":null"#,
            r#","GroupID":"""#,
            r#","Time":1.5"#,
            r#","InfoHash":12"#,
            r#","TvdbID":"""#,
        ] {
            assert!(read_page(&page(&[torrent(1, ok)], "1"), &[]).is_ok(), "{ok}");
        }
        for bad in [
            r#","TorrentID":"x1""#,
            r#","Size":"5.5""#,
            r#","Snatched":"many""#,
            r#","TvdbID":"abc""#,
            r#","Origin":null"#,
            r#","Container":null"#,
            r#","Category":null"#,
            r#","ReleaseName":null"#,
            r#","DownloadURL":null"#,
            r#","DownloadURL":"d?id=1""#,
            r#","Series":{}"#,
        ] {
            assert!(read_page(&page(&[torrent(1, bad)], "1"), &[]).is_err(), "{bad}");
            // A wrong kind leaves out only its torrent (Prowlarr fails the answer).
            let (mut out, mut rows) = (Releases::default(), Rows::default());
            read(
                &t.caps.map,
                &json("application/json", &page(&[torrent(1, bad), torrent(2, "")], "2")),
                &[],
                &t.base,
                &mut Vec::new(),
                &mut out,
                &mut rows,
            )
            .expect(bad);
            let kept = rows.end(out).expect(bad);
            assert_eq!((kept.releases.len(), kept.unread.map(|u| u.rows)), (1, Some(1)), "{bad}");
        }
        // Torrents not objects or under a key no whole number are left out alone.
        let (mut out, mut rows) = (Releases::default(), Rows::default());
        let odd = format!(
            r#"{{"result":{{"torrents":{{"1":null,{},"3":7,"abc":{{}},"4":[]}},"results":"5"}}}}"#,
            torrent(2, "")
        );
        read(&t.caps.map, &json("application/json", &odd), &[], &t.base, &mut Vec::new(), &mut out, &mut rows)
            .expect("read");
        let kept = rows.end(out).expect("one read");
        assert_eq!(
            (kept.releases.len(), kept.unread),
            (1, Some(Unread { rows: 4, first: "row 0: a torrent is not an object, null".into() }))
        );
        for bad in [
            r#"{"result":{"torrents":[],"results":"0"}}"#,
            r#"{"result":null}"#,
            r#"{"id":"x"}"#,
            r#"{"result":{"results":"1"},"error":{"code":1}}"#,
            r#"{"result": {"#,
            r#"{"result":{"torrents":{"abc":{}},"results":"1"}}"#,
        ] {
            assert!(read_page(bad, &[]).is_err(), "{bad}");
        }
        assert!(matches!(
            read_page(r#"{"error":{"message":"Call Limit Exceeded"}}"#, &[]),
            Err(SearchError::RequestLimit(_))
        ));
        assert!(
            read(
                &t.caps.map,
                &json("text/html; charset=utf-8", "{}"),
                &[],
                &t.base,
                &mut Vec::new(),
                &mut Releases::default(),
                &mut Rows::default()
            )
            .is_err()
        );
        assert!(
            read(
                &t.caps.map,
                &json("text/plain", &page(&[torrent(1, "")], "1")),
                &[],
                &t.base,
                &mut Vec::new(),
                &mut Releases::default(),
                &mut Rows::default()
            )
            .is_ok()
        );
    }

    #[test]
    fn links_take_the_requests_scheme() {
        assert_eq!(
            download_link("https://broadcasthe.net/t?id=1", "http").expect("absolute"),
            "http://broadcasthe.net/t?id=1"
        );
        assert_eq!(
            download_link("http://broadcasthe.net/t?id=1", "https").expect("absolute"),
            "https://broadcasthe.net/t?id=1"
        );
        assert_eq!(download_link("HTTPS://b.test/t", "http").expect("absolute"), "HTTPS://b.test/t");
        assert!(download_link("/t?id=1", "http").is_err());
    }

    #[test]
    fn dailies_are_dates() {
        assert_eq!(daily(2024, "02/29"), Some((2, 29)));
        assert_eq!(daily(2023, "02/29"), None);
        assert_eq!(daily(2024, "2/09"), None);
        assert_eq!(daily(24, "02/09"), None);
    }

    /// A torrent that cannot be read is left out over every call of a search: the search fails
    /// only when none of its calls had a torrent that could be read.
    #[test]
    fn a_torrent_that_cannot_be_read_is_left_out_over_the_calls() {
        let t = btn();
        let page = |torrents: &[String]| {
            json(
                "application/json",
                &format!(
                    r#"{{"id":"x","result":{{"torrents":{{{}}},"results":"{}"}}}}"#,
                    torrents.join(","),
                    torrents.len()
                ),
            )
        };
        let bad = torrent(1, r#","Origin":null"#);
        let (mut out, mut rows) = (Releases::default(), Rows::default());
        read(&t.caps.map, &page(std::slice::from_ref(&bad)), &[], &t.base, &mut Vec::new(), &mut out, &mut rows)
            .expect("left out");
        read(
            &t.caps.map,
            &page(&[torrent(2, ""), torrent(3, r#","DownloadURL":"d?id=3""#)]),
            &[],
            &t.base,
            &mut Vec::new(),
            &mut out,
            &mut rows,
        )
        .expect("read");
        let got = rows.end(out).expect("one read");
        assert_eq!(got.releases.iter().map(|r| r.title().to_string()).collect::<Vec<_>>(), ["R2"]);
        assert_eq!(got.unread, Some(Unread { rows: 2, first: "row 0: a torrent without its origin".into() }));
        assert_eq!(
            read_page(&format!(r#"{{"result":{{"torrents":{{{bad}}},"results":"1"}}}}"#), &[]).err(),
            Some(SearchError::Row("a torrent without its origin".into()))
        );
    }
}
