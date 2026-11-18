//! PassThePopcorn (NT-c1), whose protocol Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/PassThePopcorn/*.cs` speaks (read as data, the custom-code rule); no
//! public API documentation could be read without an account. Checked against Prowlarr in the
//! mock: golden `native/ptp.json` (`cargo xt compare native ptp`), replayed by
//! `compare_native::replay`.
//!
//! - No login: every request, files too, carries the headers `ApiUser` and `ApiKey`.
//! - Search: `GET torrents.php?action=advanced&json=noredirect&grouping=0&order_by=time&
//!   order_way=desc&searchstr=..[&freetorrent=1][&scene=2][&filter_cat[n]=1][&page=n]`, asking
//!   for JSON; the categories only in an RSS search; the page from the offset and limit.
//! - Answer: `{"TotalResults": "..", "Movies": [films]}`, each film with its `Torrents`; numbers
//!   are texts. 403 is the site's query limit, 429 its request limit (with "We are not a TV
//!   indexer": a refused search).
//! - Rows: one release per torrent, the film's category, year, IMDb id, tags and cover; the
//!   freeleech kind as factors; golden and approved as flags.

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::date::Clock;
use dredgr_engine::definition::Privacy;
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases, tags};
use dredgr_engine::search::{Grabbed, Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};
use serde_json::Value;

use crate::{Setting, SettingKind, Spec, push_pair, term};

const SETTINGS: &[Setting] = &[
    Setting { name: "apiUser", label: "API User", kind: SettingKind::Text, help: "The API user of your PassThePopcorn account", required: true, default: "" },
    Setting { name: "apiKey", label: "API Key", kind: SettingKind::Password, help: "The API key of your PassThePopcorn account", required: true, default: "" },
    Setting { name: "freeleechOnly", label: "Freeleech Only", kind: SettingKind::Checkbox, help: "Search freeleech releases only", required: false, default: "false" },
    Setting { name: "goldenPopcornOnly", label: "Golden Popcorn only", kind: SettingKind::Checkbox, help: "Search Golden Popcorn releases only (the site's highest quality rules)", required: false, default: "false" },
];

pub const SPEC: Spec = Spec {
    id: "ptp",
    name: "PassThePopcorn",
    implementation: "PassThePopcorn",
    description: "PassThePopcorn (PTP) is a Private site for MOVIES / TV",
    language: "en-US",
    links: &["https://passthepopcorn.me/"],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "2.7.0.5723",
    declared: &["native-force-save", "native-add-empty", "ptp-json-charset"],
    pages: true,
    lengths: &[],
};

/// The tracker's own limit between requests (Prowlarr's `RateLimit`).
pub const SPACING: Duration = Duration::from_secs(4);

/// Releases a page (Prowlarr's `PageSize`, its caps' limits).
const PAGE: u32 = 50;

const SEARCH_PATH: &str = "torrents.php";

/// The tracker's categories: each a film's `CategoryId`, all movies, each with a name.
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("1", 2000, "Feature Film"),
    ("2", 2000, "Short Film"),
    ("3", 2000, "Miniseries"),
    ("4", 2000, "Stand-up Comedy"),
    ("5", 2000, "Live Performance"),
    ("6", 2000, "Movie Collection"),
];

#[derive(Debug)]
pub struct Ptp {
    pub(crate) base: String,
    user: String,
    key: String,
    freeleech: bool,
    golden: bool,
    pub(crate) caps: Caps,
}

impl Ptp {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> Ptp {
        let mappings = CATEGORIES.iter().map(|&(tracker, standard, desc)| Mapping { tracker: tracker.to_string(), standard, custom: Some(custom_id(tracker)), desc: Some(desc.to_string()), default: false }).collect();
        let caps = Caps {
            limits: Some((PAGE, PAGE)),
            search: Mode { params: vec!["q"] },
            movie: Mode { params: vec!["q", "imdbid"] },
            map: CategoryMap { mappings },
            tags: vec![("freeleech", "Download doesn't count toward ratio"), ("golden", "Release follows Golden Popcorn quality rules"), ("approved", "Release approved by PTP staff")],
            ..Caps::default()
        };
        Ptp { base, user: get("apiUser").to_string(), key: get("apiKey").to_string(), freeleech: get("freeleechOnly") == "true", golden: get("goldenPopcornOnly") == "true", caps }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        vec![self.user.as_str(), self.key.as_str()]
    }

    /// The headers every request carries.
    fn headers(&self, json: bool) -> Vec<(String, String)> {
        let mut h = Vec::with_capacity(3);
        if json {
            h.push(("Accept".into(), "application/json".into()));
        }
        h.push(("ApiUser".into(), self.user.clone()));
        h.push(("ApiKey".into(), self.key.clone()));
        h
    }

    /// The search's URL, or none when the site is not asked.
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        // The IMDb id, else the term (a TV search's with its episode, `Some Show S01E02`),
        // trimmed (observed `modes-a`, `modes-b`); music and book searches ask nothing.
        let words = || term::sanitized(q.q.as_deref().unwrap_or(""));
        let term = match q.kind {
            SearchType::Book | SearchType::Music => return None,
            SearchType::Movie => term::imdb(q).unwrap_or_else(words),
            SearchType::Tv => term::imdb(q).unwrap_or_else(|| format!("{} {}", words(), q.episode_string().unwrap_or_default())),
            SearchType::Search => words(),
        };
        let term = term.trim();
        let mut url = format!("{}{SEARCH_PATH}?", self.base);
        for (k, v) in [("action", "advanced"), ("json", "noredirect"), ("grouping", "0"), ("order_by", "time"), ("order_way", "desc")] {
            push_pair(&mut url, k, v);
        }
        push_pair(&mut url, "searchstr", term);
        if self.freeleech {
            push_pair(&mut url, "freetorrent", "1");
        }
        if self.golden {
            push_pair(&mut url, "scene", "2");
        }
        // The categories only in an RSS search (no term, no id; observed `modes-cats`).
        if term.is_empty() {
            for c in self.caps.map.tracker_categories(&q.categories) {
                push_pair(&mut url, &format!("filter_cat[{c}]"), "1");
            }
        }
        if let (Some(limit), Some(offset)) = (q.limit.filter(|&l| l > 0), q.offset.filter(|&o| o > 0)) {
            push_pair(&mut url, "page", &(offset / limit + 1).to_string());
        }
        Some(url)
    }

    pub(crate) fn search<'a>(&'a self, query: &Query, clock: Clock<'a>) -> SearchRun<'a> {
        let url = self.search_url(query);
        SearchRun { t: self, clock, state: if url.is_some() { State::Ask } else { State::Done }, url, result: None, categories: query.categories.clone(), asked_again: false }
    }

    pub(crate) fn grab(&self, link: &str) -> GrabRun<'_> {
        GrabRun { t: self, url: link.to_string(), hops: 0, state: State::Ask, result: None }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ask,
    Wait,
    Done,
}

/// A PassThePopcorn search in progress: one request.
pub struct SearchRun<'a> {
    t: &'a Ptp,
    clock: Clock<'a>,
    url: Option<String>,
    state: State,
    result: Option<Result<Releases, SearchError>>,
    categories: Vec<u32>,
    /// A 401 was asked once more.
    asked_again: bool,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::Ask => {
                self.state = State::Wait;
                Step::Request(Request { method: Method::Get, url: self.url.clone().expect("a search with a URL"), headers: self.t.headers(true), body: None })
            }
            State::Done => Step::Done(self.result.take().unwrap_or_else(|| Ok(Releases::default())).map(|releases| Outcome { releases, grabbed: None })),
            State::Wait => panic!("PassThePopcorn: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert_eq!(self.state, State::Wait, "PassThePopcorn: an answer nobody asked for");
        self.state = State::Done;
        self.result = Some(match resp.status {
            200 => read(&self.t.caps.map, &resp, &self.clock, &self.categories, self.t.freeleech, &self.t.base),
            // The key turned away: asked once more, as Prowlarr does (it logs in again, which
            // for this tracker is nothing; observed `e401`, `key-revoked`).
            401 if !self.asked_again => {
                self.asked_again = true;
                self.state = State::Ask;
                return;
            }
            // The site's query limit and request limit (Prowlarr's `RequestLimitReachedException`:
            // an hour, observed `c-403`, `c-429-after`, `c-429-bare`).
            403 => Err(SearchError::RequestLimit(403)),
            429 if String::from_utf8_lossy(&resp.body).contains("We are not a TV indexer") => Err(SearchError::Response("Invalid indexer request: We are not a TV indexer".into())),
            429 => Err(SearchError::RequestLimit(429)),
            s => Err(SearchError::Status(s)),
        });
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// Redirects a grab follows (Prowlarr's: the fifth ends it, D-205 (2)).
const MAX_GRAB_REDIRECTS: u32 = 4;

/// A grab of a file, which needs the key's headers.
pub struct GrabRun<'a> {
    t: &'a Ptp,
    url: String,
    hops: u32,
    state: State,
    result: Option<Result<Grabbed, SearchError>>,
}

impl GrabRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::Ask => {
                self.state = State::Wait;
                Step::Request(Request { method: Method::Get, url: self.url.clone(), headers: self.t.headers(false), body: None })
            }
            State::Done => Step::Done(match self.result.take() {
                Some(Ok(g)) => Ok(Outcome { releases: Releases::default(), grabbed: Some(g) }),
                Some(Err(e)) => Err(e),
                None => Err(SearchError::Response("the grab ended without a file".into())),
            }),
            State::Wait => panic!("PassThePopcorn: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert_eq!(self.state, State::Wait, "PassThePopcorn: an answer nobody asked for");
        self.state = State::Done;
        match resp.status {
            300..=399 => {
                let Some(location) = resp.header("location").map(str::trim).filter(|l| !l.is_empty()).map(str::to_string) else {
                    self.result = Some(Err(SearchError::Status(resp.status)));
                    return;
                };
                if location.len() > 7 && location[..7].eq_ignore_ascii_case("magnet:") {
                    self.result = Some(Ok(Grabbed::Magnet(location)));
                } else if self.hops >= MAX_GRAB_REDIRECTS {
                    self.result = Some(Err(SearchError::Redirects(format!("the site redirected the grab more than {MAX_GRAB_REDIRECTS} times"))));
                } else {
                    self.hops += 1;
                    self.url = dredgr_engine::release::resolve_url(&self.url, &location);
                    self.state = State::Ask;
                }
            }
            200..=299 => self.result = Some(Ok(Grabbed::File(resp))),
            s => self.result = Some(Err(SearchError::Status(s))),
        }
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// The JSON kind each field of the answer must have, as Prowlarr's reader holds it (a value of
/// another kind anywhere fails the search, observed: `year-number`, `id-string`, `scene-null`,
/// `total-number`, `tags-text`): texts may be null, the torrent's id and flags may not (a missing
/// flag is false).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Int,
    Bool,
    Texts,
}

const PAGE_FIELDS: &[(&str, Kind)] = &[("TotalResults", Kind::Text), ("Page", Kind::Text)];
const FILM_FIELDS: &[(&str, Kind)] = &[("GroupId", Kind::Text), ("CategoryId", Kind::Text), ("Title", Kind::Text), ("Year", Kind::Text), ("Cover", Kind::Text), ("ImdbId", Kind::Text), ("Tags", Kind::Texts)];
const TORRENT_FIELDS: &[(&str, Kind)] = &[
    ("Id", Kind::Int),
    ("Quality", Kind::Text),
    ("Source", Kind::Text),
    ("Container", Kind::Text),
    ("Codec", Kind::Text),
    ("Resolution", Kind::Text),
    ("Scene", Kind::Bool),
    ("Size", Kind::Text),
    ("UploadTime", Kind::Text),
    ("RemasterTitle", Kind::Text),
    ("Snatched", Kind::Text),
    ("Seeders", Kind::Text),
    ("Leechers", Kind::Text),
    ("ReleaseName", Kind::Text),
    ("Checked", Kind::Bool),
    ("GoldenPopcorn", Kind::Bool),
    ("FreeleechType", Kind::Text),
];

/// Every field of `o` named in `fields` is of its kind.
fn check(o: &serde_json::Map<String, Value>, fields: &[(&str, Kind)]) -> Result<(), SearchError> {
    for &(name, kind) in fields {
        let Some(v) = o.get(name) else { continue };
        let ok = match (kind, v) {
            (Kind::Text | Kind::Texts, Value::Null) => true,
            (Kind::Text, Value::String(_)) => true,
            (Kind::Int, Value::Number(n)) => n.as_i64().is_some_and(|n| i32::try_from(n).is_ok()),
            (Kind::Bool, Value::Bool(_)) => true,
            (Kind::Texts, Value::Array(a)) => a.iter().all(|t| t.is_string() || t.is_null()),
            _ => false,
        };
        if !ok {
            return Err(SearchError::Response(format!("`{name}` is not what the API sends: {v}")));
        }
    }
    Ok(())
}

/// The answer's shape: every film and torrent an object, every field of its kind.
fn check_page(page: &serde_json::Map<String, Value>) -> Result<(), SearchError> {
    check(page, PAGE_FIELDS)?;
    let films = match page.get("Movies") {
        None | Some(Value::Null) => return Ok(()),
        Some(Value::Array(f)) => f,
        Some(v) => return Err(SearchError::Response(format!("`Movies` is not a list: {v}"))),
    };
    for film in films {
        let f = film.as_object().ok_or_else(|| SearchError::Response(format!("a film that is not an object: {film}")))?;
        check(f, FILM_FIELDS)?;
        match f.get("Torrents") {
            None | Some(Value::Null) => {}
            Some(Value::Array(ts)) => {
                for t in ts {
                    check(t.as_object().ok_or_else(|| SearchError::Response(format!("a torrent that is not an object: {t}")))?, TORRENT_FIELDS)?;
                }
            }
            Some(v) => return Err(SearchError::Response(format!("`Torrents` is not a list: {v}"))),
        }
    }
    Ok(())
}

/// A text field (its kind checked before): none when absent or null.
fn text<'v>(o: &'v serde_json::Map<String, Value>, name: &str) -> Option<&'v str> {
    o.get(name).and_then(Value::as_str)
}

/// A whole number written as text, as .NET's `int.Parse` and `long.Parse` read it (spaces around
/// and a sign allowed; none, empty or anything else fails the search, observed `seeders-null`,
/// `snatched-empty`, `size-text`, `year-null`, `year-empty`, `imdb-tt`).
fn parse_int(o: &serde_json::Map<String, Value>, name: &str) -> Result<i64, SearchError> {
    let t = text(o, name).ok_or_else(|| SearchError::Row(format!("`{name}` is missing")))?;
    let t = t.trim();
    t.strip_prefix('+').unwrap_or(t).parse::<i64>().map_err(|_| SearchError::Row(format!("`{name}` is not a whole number: {t:?}")))
}

/// The upload time, which the site gives in UTC without a zone (`2026-11-10 12:34:56`, or with a
/// `T`): Prowlarr reads it with ` +0000` appended, so a time that has its own zone, none or
/// one that is not a date fails the search (observed `upload-zone`, `upload-null`,
/// `upload-garbage`).
fn upload_time(o: &serde_json::Map<String, Value>, clock: &Clock<'_>) -> Result<dredgr_engine::date::Timestamp, SearchError> {
    let t = text(o, "UploadTime").unwrap_or("");
    let zoned = t.ends_with(['Z', 'z']) || t.rfind(['+']).is_some() || t.get(10..).is_some_and(|rest| rest.contains('-'));
    (!zoned).then(|| term::date(&format!("{t} +0000"), clock)).flatten().ok_or_else(|| SearchError::Row(format!("the upload time {t:?} cannot be read")))
}

/// The answer's releases, in the site's order (Prowlarr keeps it, observed `rows`).
fn read(map: &CategoryMap, resp: &Response, clock: &Clock<'_>, requested: &[u32], freeleech_only: bool, base: &str) -> Result<Releases, SearchError> {
    let ct = resp.header("content-type").unwrap_or("");
    if ct.split(';').next().is_none_or(|m| !m.trim().eq_ignore_ascii_case("application/json")) {
        return Err(SearchError::Response(format!("the site answered {ct:?}, not JSON")));
    }
    let page: Value = serde_json::from_slice(&resp.body).map_err(|e| SearchError::Response(format!("not the API's JSON: {e}")))?;
    let page = page.as_object().ok_or_else(|| SearchError::Response("the answer is not an object".into()))?;
    check_page(page)?;
    // No releases when the site counts none or sends no films (observed `total-zero`,
    // `total-null`, `movies-null`).
    let films = match page.get("Movies").and_then(Value::as_array) {
        Some(f) if text(page, "TotalResults").is_some_and(|t| !t.trim().is_empty() && t != "0") => f,
        _ => return Ok(Releases::default()),
    };
    let mut releases = Releases::default();
    releases.reserve(films.len() * 2, 256);
    for film in films {
        let f = film.as_object().expect("checked");
        let torrents = f.get("Torrents").and_then(Value::as_array).ok_or_else(|| SearchError::Row("a film without its torrents".into()))?;
        let mut categories = Vec::new();
        if let Some(c) = text(f, "CategoryId") {
            map.add_release_categories(c, &mut categories, 0);
        }
        for t in torrents {
            let t = t.as_object().expect("checked");
            // Read as Prowlarr reads it: the freeleech filter first, then each value in turn
            // (a value that cannot be read fails the search).
            let kind = text(t, "FreeleechType").map(str::to_uppercase);
            let (dvf, uvf) = match kind.as_deref() {
                Some("FREELEECH") => (0.0, 1.0),
                Some("NEUTRAL LEECH") => (0.0, 0.0),
                Some("HALF LEECH") => (0.5, 1.0),
                _ => (1.0, 1.0),
            };
            if freeleech_only && dvf != 0.0 {
                continue;
            }
            let id = t.get("Id").and_then(Value::as_i64).ok_or_else(|| SearchError::Row("a torrent without its id".into()))?;
            let flag = |name: &str| t.get(name).and_then(Value::as_bool).unwrap_or(false);
            let year = parse_int(f, "Year")?;
            let group = text(f, "GroupId").ok_or_else(|| SearchError::Row("a film without its group id".into()))?;
            let size = parse_int(t, "Size")?;
            let grabs = parse_int(t, "Snatched")?;
            let seeders = parse_int(t, "Seeders")?;
            let leechers = parse_int(t, "Leechers")?;
            let published = upload_time(t, clock)?;
            let imdb = match text(f, "ImdbId").map(str::trim).filter(|i| !i.is_empty()) {
                Some(i) => Some(i.strip_prefix('+').unwrap_or(i).parse::<i64>().map_err(|_| SearchError::Row(format!("`ImdbId` is not a whole number: {i:?}")))?),
                None => None,
            };
            let genre = f.get("Tags").and_then(Value::as_array).map(|tags| tags.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")).filter(|g| !g.is_empty());
            let poster = text(f, "Cover").filter(|c| c.starts_with("http://") || c.starts_with("https://"));
            // Dropped (observed `release-null`, `release-blank`, `rows`): a torrent without a
            // title, or of a film whose category is none of the tracker's.
            let title = text(t, "ReleaseName").unwrap_or("");
            if title.trim().is_empty() || !dredgr_engine::categories::wanted(&categories, requested) {
                continue;
            }
            let mut tags = 0;
            for (on, bit) in [(flag("GoldenPopcorn"), tags::GOLDEN), (flag("Checked"), tags::APPROVED), (flag("Scene"), tags::SCENE)] {
                if on {
                    tags |= bit;
                }
            }
            let count = |n: i64| u64::try_from(n).ok();
            let release = Release {
                title: title.to_string(),
                guid: Some(format!("PassThePopcorn-{id}")),
                details: Some(format!("{base}torrents.php?id={group}&torrentid={id}")),
                download: Some(format!("{base}torrents.php?action=download&id={id}")),
                categories: categories.clone(),
                size: Some(size),
                grabs: count(grabs),
                seeders: count(seeders),
                leechers: count(leechers),
                published,
                download_volume_factor: Some(dvf),
                upload_volume_factor: Some(uvf),
                minimum_ratio: Some(1.0),
                minimum_seed_time: Some(345_600),
                imdb: imdb.and_then(|n| u64::try_from(n).ok()).filter(|&n| n > 0),
                year: u32::try_from(year).ok(),
                genre: genre.clone(),
                poster: poster.map(str::to_string),
                tags,
                ..Release::default()
            };
            releases.push_with_peers(&release, count(leechers.saturating_add(seeders)));
        }
    }
    Ok(releases)
}

#[cfg(test)]
mod tests {
    use dredgr_engine::date::{Clock, Timestamp, UTC};

    use super::*;

    fn ptp(freeleech: bool, golden: bool) -> Ptp {
        Ptp::new("http://x/".into(), move |k| match k {
            "freeleechOnly" => if freeleech { "true" } else { "false" },
            "goldenPopcornOnly" => if golden { "true" } else { "false" },
            _ => "v",
        })
    }

    fn json(status: u16, ct: &str, body: &str) -> Response {
        Response { status, headers: vec![("content-type".into(), ct.into())], body: body.as_bytes().to_vec() }
    }

    fn torrent(id: u32, extra: &str) -> String {
        format!(r#"{{"Id":{id},"Scene":false,"Size":"10","UploadTime":"2026-11-10 12:34:56","Snatched":"1","Seeders":"2","Leechers":"3","ReleaseName":"R{id}","Checked":false,"GoldenPopcorn":false{extra}}}"#)
    }

    fn page(torrents: &[String], film_extra: &str) -> String {
        format!(r#"{{"TotalResults":"{}","Movies":[{{"GroupId":"9","CategoryId":"1","Year":"2006","ImdbId":"0468492","Tags":["a","b"],"Cover":"https://c/x.jpg"{film_extra},"Torrents":[{}]}}]}}"#, torrents.len(), torrents.join(","))
    }

    fn read_page(t: &Ptp, resp: &Response, requested: &[u32]) -> Result<Vec<(String, u16)>, SearchError> {
        let clock = Clock { now: Timestamp(0), zone: &UTC };
        read(&t.caps.map, resp, &clock, requested, t.freeleech, &t.base).map(|r| r.iter().map(|r| (r.title().to_string(), r.tags)).collect())
    }

    /// The query (observed, `native/ptp.json` `modes-*`, `paging`): the fixed parameters, the
    /// trimmed term or IMDb id, `freetorrent`, `scene=2`, categories only without a term, the
    /// page from offset and limit; music, book and ids the caps lack ask nothing.
    #[test]
    fn the_query_is_prowlarrs() {
        let t = ptp(true, true);
        let url = |q: Query| t.search_url(&q).map(|u| u.trim_start_matches("http://x/torrents.php?action=advanced&json=noredirect&grouping=0&order_by=time&order_way=desc&").to_string());
        let q = |kind: SearchType, text: &str| Query { kind, q: Some(text.into()), ..Query::default() };
        assert_eq!(url(q(SearchType::Search, "  lead  and  ")).as_deref(), Some("searchstr=lead++and&freetorrent=1&scene=2"));
        assert_eq!(url(Query { imdbid: Some("468492".into()), ..q(SearchType::Movie, "ignored") }).as_deref(), Some("searchstr=tt0468492&freetorrent=1&scene=2"));
        assert_eq!(url(Query { season: Some("1".into()), ep: Some("2".into()), ..q(SearchType::Tv, "Some Show") }).as_deref(), Some("searchstr=Some+Show+S01E02&freetorrent=1&scene=2"));
        assert_eq!(url(Query { categories: vec![100_003, 100_001], ..Query::default() }).as_deref(), Some("searchstr=&freetorrent=1&scene=2&filter_cat[1]=1&filter_cat[3]=1"));
        assert_eq!(url(Query { categories: vec![100_001], ..q(SearchType::Search, "x") }).as_deref(), Some("searchstr=x&freetorrent=1&scene=2"));
        assert_eq!(url(Query { limit: Some(30), offset: Some(45), ..q(SearchType::Search, "x") }).as_deref(), Some("searchstr=x&freetorrent=1&scene=2&page=2"));
        assert_eq!(url(Query { offset: Some(50), ..q(SearchType::Search, "x") }).as_deref(), Some("searchstr=x&freetorrent=1&scene=2"));
        for none in [q(SearchType::Music, "x"), q(SearchType::Book, "x"), Query { tmdbid: Some("1".into()), ..q(SearchType::Movie, "") }, Query { imdbid: Some("tt1".into()), ..q(SearchType::Tv, "") }, Query { categories: vec![2040], ..Query::default() }] {
            assert_eq!(url(none.clone()), None, "{none:?}");
        }
    }

    /// Rows (observed, `rows`, the variant groups): the site's order; freeleech only keeps
    /// factor 0; flags as tags; no title drops a torrent; a value of the wrong JSON kind
    /// anywhere, or a number or date that cannot be read in a torrent kept, fails the search.
    #[test]
    fn rows_are_read_as_prowlarr_reads_them() {
        let t = ptp(false, false);
        let ok = |body: &str| read_page(&t, &json(200, "application/json", body), &[]);
        let got = ok(&page(&[torrent(2, r#","GoldenPopcorn":true,"Scene":true"#), torrent(1, r#","ReleaseName":" ""#), torrent(3, r#","Checked":true"#)], "")).expect("read");
        assert_eq!(got, [("R2".to_string(), tags::GOLDEN | tags::SCENE), ("R3".to_string(), tags::APPROVED)]);
        let fl = read_page(&ptp(true, false), &json(200, "application/json", &page(&[torrent(1, r#","Size":"bad""#), torrent(2, r#","FreeleechType":"neutral leech""#)], "")), &[]).expect("a torrent left out is not read");
        assert_eq!(fl.len(), 1);
        for bad in [page(&[torrent(1, r#","Seeders":null"#)], ""), page(&[torrent(1, r#","UploadTime":"2026-11-10T12:34:56Z""#)], ""), page(&[torrent(1, "")], r#","Year":2006"#), page(&[torrent(1, r#","Scene":null"#)], ""), page(&[torrent(1, "")], r#","ImdbId":"tt1""#), page(&[torrent(1, "")], r#","GroupId":null"#)] {
            assert!(ok(&bad).is_err(), "{bad}");
        }
        assert_eq!(ok(&page(&[torrent(1, "")], r#","CategoryId":"9""#)).expect("read"), [], "a category the tracker lacks");
        assert_eq!(ok(r#"{"TotalResults":"0","Movies":[{"Torrents":null}]}"#).expect("none counted"), []);
        assert_eq!(ok(r#"{"TotalResults":null,"Movies":[]}"#).expect("none"), []);
        assert!(ok(r#"{"TotalResults":4,"Movies":[]}"#).is_err());
        // Any JSON media type (EXPLAINED ptp-json-charset); anything else fails.
        assert_eq!(read_page(&t, &json(200, "application/json; charset=utf-8", &page(&[torrent(1, "")], "")), &[]).expect("read").len(), 1);
        assert!(read_page(&t, &json(200, "text/html", "<html>"), &[]).is_err());
    }

    /// Answers (observed, `e*`, `c-*`): 401 asked once more, then failed; 403 and 429 the site's
    /// limit (an hour); a 429 saying it is not a TV indexer an ordinary failure.
    #[test]
    fn failures_are_told_apart() {
        let t = ptp(false, false);
        let clock = Clock { now: Timestamp(0), zone: &UTC };
        let q = Query { q: Some("x".into()), ..Query::default() };
        let run = |answers: Vec<Response>| {
            let mut answers = answers.into_iter();
            let mut asked = 0;
            let got = crate::run_blocking(crate::NativeRun(crate::Inner::Ptp(t.search(&q, clock), &mut dredgr_engine::login::Session::default())), |r| {
                asked += 1;
                assert_eq!(r.headers[1..], [("ApiUser".to_string(), "v".to_string()), ("ApiKey".to_string(), "v".to_string())]);
                answers.next().expect("an answer")
            });
            (got.map(|o| o.releases.len()), asked)
        };
        let unauthorized = || json(401, "application/json", "{}");
        assert!(matches!(run(vec![unauthorized(), unauthorized()]), (Err(SearchError::Status(401)), 2)));
        assert!(matches!(run(vec![unauthorized(), json(200, "application/json", &page(&[torrent(1, "")], ""))]), (Ok(1), 2)));
        assert!(matches!(run(vec![json(403, "text/html", "")]), (Err(SearchError::RequestLimit(403)), 1)));
        assert!(matches!(run(vec![json(429, "text/html", "slow down")]), (Err(SearchError::RequestLimit(429)), 1)));
        assert!(matches!(run(vec![json(429, "text/html", "We are not a TV indexer.")]), (Err(SearchError::Response(_)), 1)));
    }
}
