//! PassThePopcorn, whose protocol Prowlarr 2.7.0.5723's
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
//!   indexer": a refused search). A film or torrent that cannot be read, a value of a kind the
//!   API does not send too, is left out (`rows-left-out`; a film's: all of its torrents); the
//!   answer's own fields or `Movies` of another kind fail it.
//! - Rows: one release per torrent, the film's category, year, IMDb id, tags and cover; the
//!   freeleech kind as factors; golden and approved as flags.

use std::fmt::Write as _;
use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::date::Clock;
use dredgr_engine::definition::Privacy;
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases, tags};
use dredgr_engine::search::{Grabbed, Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};
use serde::de::MapAccess;
use serde_json::Value;

use crate::shape::{self, Field, List, Obj, Object, next, skip};
use crate::{Rows, Setting, SettingKind, Spec, push_pair, term};

const SETTINGS: &[Setting] = &[
    Setting {
        name: "apiUser",
        label: "API User",
        kind: SettingKind::Text,
        help: "The API user of your PassThePopcorn account",
        required: true,
        default: "",
    },
    Setting {
        name: "apiKey",
        label: "API Key",
        kind: SettingKind::Password,
        help: "The API key of your PassThePopcorn account",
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
    Setting {
        name: "goldenPopcornOnly",
        label: "Golden Popcorn only",
        kind: SettingKind::Checkbox,
        help: "Search Golden Popcorn releases only (the site's highest quality rules)",
        required: false,
        default: "false",
    },
];

pub const SPEC: Spec = Spec {
    id: "ptp",
    name: "PassThePopcorn",
    implementation: "PassThePopcorn",
    description: "PassThePopcorn (PTP) is a Private site for MOVIES / TV",
    language: "en-US",
    links: &["https://passthepopcorn.me/"],
    legacy: &[],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &["native-force-save", "native-add-empty", "rows-left-out", "ptp-json-charset"],
    pages: true,
    lengths: &[],
    query_limit: Some(150),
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
            movie: Mode { params: vec!["q", "imdbid"] },
            map: CategoryMap { mappings },
            tags: vec![
                ("freeleech", "Download doesn't count toward ratio"),
                ("golden", "Release follows Golden Popcorn quality rules"),
                ("approved", "Release approved by PTP staff"),
            ],
            ..Caps::default()
        };
        Ptp {
            base,
            user: get("apiUser").to_string(),
            key: get("apiKey").to_string(),
            freeleech: get("freeleechOnly") == "true",
            golden: get("goldenPopcornOnly") == "true",
            caps,
        }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        vec![self.user.as_str(), self.key.as_str()]
    }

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
            SearchType::Tv => {
                term::imdb(q).unwrap_or_else(|| format!("{} {}", words(), q.episode_string().unwrap_or_default()))
            }
            SearchType::Search => words(),
        };
        let term = term.trim();
        let mut url = format!("{}{SEARCH_PATH}?", self.base);
        for (k, v) in [
            ("action", "advanced"),
            ("json", "noredirect"),
            ("grouping", "0"),
            ("order_by", "time"),
            ("order_way", "desc"),
        ] {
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
        SearchRun {
            t: self,
            clock,
            state: if url.is_some() { State::Ask } else { State::Done },
            url,
            result: None,
            categories: query.categories.clone(),
            asked_again: false,
        }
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
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
    asked_again: bool,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::Ask => {
                self.state = State::Wait;
                Step::Request(Request {
                    method: Method::Get,
                    url: self.url.clone().expect("a search with a URL"),
                    headers: self.t.headers(true),
                    body: None,
                })
            }
            State::Done => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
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
            429 if String::from_utf8_lossy(&resp.body).contains("We are not a TV indexer") => {
                Err(SearchError::Response("Invalid indexer request: We are not a TV indexer".into()))
            }
            429 => Err(SearchError::RequestLimit(429)),
            s => Err(SearchError::Status(s)),
        });
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// Redirects a grab follows (Prowlarr's: the fifth ends it).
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
                Step::Request(Request {
                    method: Method::Get,
                    url: self.url.clone(),
                    headers: self.t.headers(false),
                    body: None,
                })
            }
            State::Done => Step::Done(match self.result.take() {
                Some(Ok(g)) => Ok(Outcome { releases: Releases::default(), grabbed: Some(g), unread: None }),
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
                let Some(location) =
                    resp.header("location").map(str::trim).filter(|l| !l.is_empty()).map(str::to_string)
                else {
                    self.result = Some(Err(SearchError::Status(resp.status)));
                    return;
                };
                if location.len() > 7 && location[..7].eq_ignore_ascii_case("magnet:") {
                    self.result = Some(Ok(Grabbed::Magnet(location)));
                } else if self.hops >= MAX_GRAB_REDIRECTS {
                    self.result = Some(Err(SearchError::Redirects(format!(
                        "the site redirected the grab more than {MAX_GRAB_REDIRECTS} times"
                    ))));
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
/// another kind anywhere fails the search, observed: `year-number`, `scene-null`,
/// `total-number`, `tags-text`): texts may be null, the torrent's id and flags may not (a missing
/// flag is false). The id may be a text holding the number (Prowlarr 3.1, `id-string`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Int,
    Bool,
}

const PAGE_FIELDS: &[(&str, Kind)] = &[("TotalResults", Kind::Text), ("Page", Kind::Text)];
/// A film's fields but `Tags` (a list of texts, checked after them) and `Torrents`.
const FILM_FIELDS: &[(&str, Kind)] = &[
    ("GroupId", Kind::Text),
    ("CategoryId", Kind::Text),
    ("Title", Kind::Text),
    ("Year", Kind::Text),
    ("Cover", Kind::Text),
    ("ImdbId", Kind::Text),
];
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

const TOTAL: usize = 0;
const GROUP: usize = 0;
const CATEGORY: usize = 1;
const YEAR: usize = 3;
const COVER: usize = 4;
const IMDB: usize = 5;
const ID: usize = 0;
const SCENE: usize = 6;
const SIZE: usize = 7;
const UPLOAD: usize = 8;
const SNATCHED: usize = 10;
const SEEDERS: usize = 11;
const LEECHERS: usize = 12;
const NAME: usize = 13;
const CHECKED: usize = 14;
const GOLDEN: usize = 15;
const FREELEECH: usize = 16;

/// The answer as read (`crate::shape`): each named field in its list's place, the rest skipped.
#[derive(Default)]
struct Page<'a> {
    f: [Option<Field<'a>>; PAGE_FIELDS.len()],
    movies: Option<List<Obj<Film<'a>>>>,
}

#[derive(Default)]
struct Film<'a> {
    f: [Option<Field<'a>>; FILM_FIELDS.len()],
    tags: Option<List<Field<'a>>>,
    torrents: Option<List<Obj<Torrent<'a>>>>,
}

#[derive(Default)]
struct Torrent<'a> {
    f: [Option<Field<'a>>; TORRENT_FIELDS.len()],
}

impl<'de> Object<'de> for Page<'de> {
    fn field<A: MapAccess<'de>>(&mut self, key: &str, a: &mut A) -> Result<(), A::Error> {
        match key {
            "TotalResults" => self.f[0] = Some(next(a)?),
            "Page" => self.f[1] = Some(next(a)?),
            "Movies" => self.movies = Some(next(a)?),
            _ => skip(a)?,
        }
        Ok(())
    }
}

/// A film's field's place in [`FILM_FIELDS`].
fn film_slot(key: &str) -> Option<usize> {
    Some(match key {
        "GroupId" => 0,
        "CategoryId" => 1,
        "Title" => 2,
        "Year" => 3,
        "Cover" => 4,
        "ImdbId" => 5,
        _ => return None,
    })
}

/// A torrent's field's place in [`TORRENT_FIELDS`].
fn torrent_slot(key: &str) -> Option<usize> {
    Some(match key {
        "Id" => 0,
        "Quality" => 1,
        "Source" => 2,
        "Container" => 3,
        "Codec" => 4,
        "Resolution" => 5,
        "Scene" => 6,
        "Size" => 7,
        "UploadTime" => 8,
        "RemasterTitle" => 9,
        "Snatched" => 10,
        "Seeders" => 11,
        "Leechers" => 12,
        "ReleaseName" => 13,
        "Checked" => 14,
        "GoldenPopcorn" => 15,
        "FreeleechType" => 16,
        _ => return None,
    })
}

impl<'de> Object<'de> for Film<'de> {
    fn field<A: MapAccess<'de>>(&mut self, key: &str, a: &mut A) -> Result<(), A::Error> {
        match (key, film_slot(key)) {
            (_, Some(i)) => self.f[i] = Some(next(a)?),
            ("Tags", _) => self.tags = Some(next(a)?),
            ("Torrents", _) => self.torrents = Some(next(a)?),
            _ => skip(a)?,
        }
        Ok(())
    }
}

impl<'de> Object<'de> for Torrent<'de> {
    fn field<A: MapAccess<'de>>(&mut self, key: &str, a: &mut A) -> Result<(), A::Error> {
        match torrent_slot(key) {
            Some(i) => self.f[i] = Some(next(a)?),
            None => skip(a)?,
        }
        Ok(())
    }
}

fn bad(name: &str, v: &Value) -> String {
    format!("`{name}` is not what the API sends: {v}")
}

/// Every field present in `values` is of its kind in `fields`, checked in the list's order.
fn check(values: &[Option<Field<'_>>], fields: &[(&str, Kind)]) -> Result<(), String> {
    for (v, &(name, kind)) in values.iter().zip(fields) {
        let Some(v) = v else { continue };
        let ok = match (kind, v) {
            (Kind::Text, Field::Null | Field::Text(_)) => true,
            (Kind::Int, Field::Int(n)) => i32::try_from(*n).is_ok(),
            (Kind::Int, Field::Text(t)) => t.parse::<i32>().is_ok(),
            (Kind::Bool, Field::Bool(_)) => true,
            _ => false,
        };
        if !ok {
            return Err(bad(name, &v.to_value()));
        }
    }
    Ok(())
}

/// The answer's own shape: its fields of their kind, `Movies` a list. Anything else fails the
/// answer (Prowlarr's too).
fn check_page(page: &Page<'_>) -> Result<(), SearchError> {
    check(&page.f, PAGE_FIELDS).map_err(SearchError::Response)?;
    match &page.movies {
        Some(List::Other(v)) => Err(SearchError::Response(format!("`Movies` is not a list: {v}"))),
        _ => Ok(()),
    }
}

/// A film's own shape: its fields of their kind, `Tags` texts, `Torrents` a list. A film that
/// fails is left out with all of its torrents (Prowlarr fails the answer).
fn check_film(f: &Film<'_>) -> Result<(), String> {
    check(&f.f, FILM_FIELDS)?;
    match &f.tags {
        None | Some(List::Null) => {}
        Some(List::Items(tags)) if tags.iter().all(|t| matches!(t, Field::Text(_) | Field::Null)) => {}
        Some(List::Items(tags)) => return Err(bad("Tags", &Value::Array(tags.iter().map(Field::to_value).collect()))),
        Some(List::Other(v)) => return Err(bad("Tags", v)),
    }
    match &f.torrents {
        Some(List::Other(v)) => Err(format!("`Torrents` is not a list: {v}")),
        _ => Ok(()),
    }
}

/// A text field (its kind checked before): none when absent or null.
fn text<'v>(values: &'v [Option<Field<'_>>], i: usize) -> Option<&'v str> {
    values[i].as_ref().and_then(Field::as_str)
}

/// A whole number written as text, as .NET's `int.Parse` and `long.Parse` read it (spaces around
/// and a sign allowed; none, empty or anything else fails the torrent (Prowlarr: the search),
/// observed `seeders-null`, `snatched-empty`, `size-text`, `year-null`, `year-empty`, `imdb-tt`).
fn parse_int(values: &[Option<Field<'_>>], fields: &[(&str, Kind)], i: usize) -> Result<i64, SearchError> {
    let name = fields[i].0;
    let t = text(values, i).ok_or_else(|| SearchError::Row(format!("`{name}` is missing")))?;
    let t = t.trim();
    t.strip_prefix('+')
        .unwrap_or(t)
        .parse::<i64>()
        .map_err(|_| SearchError::Row(format!("`{name}` is not a whole number: {t:?}")))
}

/// The upload time, which the site gives in UTC without a zone (`2026-11-10 12:34:56`, or with a
/// `T`): Prowlarr reads it with ` +0000` appended, so a time that has its own zone, none or
/// one that is not a date fails the torrent (Prowlarr: the search; observed `upload-zone`,
/// `upload-null`, `upload-garbage`).
fn upload_time(t: Option<&str>, clock: &Clock<'_>) -> Result<dredgr_engine::date::Timestamp, SearchError> {
    let t = t.unwrap_or("");
    if let Some(ts) = fixed_utc(t) {
        return Ok(ts);
    }
    let zoned =
        t.ends_with(['Z', 'z']) || t.rfind(['+']).is_some() || t.get(10..).is_some_and(|rest| rest.contains('-'));
    (!zoned)
        .then(|| term::date(&format!("{t} +0000"), clock))
        .flatten()
        .ok_or_else(|| SearchError::Row(format!("the upload time {t:?} cannot be read")))
}

/// `YYYY-MM-DD HH:MM:SS` (or with a `T`) read as UTC; none for any other text or a date or time
/// out of range, which [`upload_time`] then reads with the loose parser (same result for every
/// text this accepts).
fn fixed_utc(t: &str) -> Option<dredgr_engine::date::Timestamp> {
    let b: &[u8; 19] = t.as_bytes().try_into().ok()?;
    let num = |r: std::ops::Range<usize>| {
        b[r].iter().try_fold(0u32, |n, &c| c.is_ascii_digit().then(|| n * 10 + u32::from(c - b'0')))
    };
    if b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b' ' | b'T' | b't') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let (year, month, day) = (i64::from(num(0..4)?), num(5..7)?, num(8..10)?);
    let (h, m, s) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if year < 1 || !(1..=12).contains(&month) || day < 1 || h > 23 || m > 59 || s > 59 {
        return None;
    }
    let days = dredgr_engine::date::days_from_civil(year, month, day);
    if dredgr_engine::date::civil_from_days(days) != (year, month, day) {
        return None;
    }
    Some(dredgr_engine::date::Timestamp(days * 86_400 + i64::from(h * 3600 + m * 60 + s)))
}

/// Write a text in place of the one in `slot`, keeping its buffer.
fn write(slot: &mut Option<String>, f: impl FnOnce(&mut String)) {
    let s = slot.get_or_insert_default();
    s.clear();
    f(s);
}

/// `k.to_uppercase() == upper`, without making the upper-case copy when `k` is ASCII.
fn eq_upper(k: &str, upper: &str) -> bool {
    if k.is_ascii() { k.eq_ignore_ascii_case(upper) } else { k.to_uppercase() == upper }
}

/// Room for a release's titles, links, tags and cover.
const TEXT_BYTES_PER_RELEASE: usize = 320;

/// The answer's releases, in the site's order (Prowlarr keeps it, observed `rows`).
fn read(
    map: &CategoryMap,
    resp: &Response,
    clock: &Clock<'_>,
    requested: &[u32],
    freeleech_only: bool,
    base: &str,
) -> Result<Outcome, SearchError> {
    let ct = resp.header("content-type").unwrap_or("");
    if ct.split(';').next().is_none_or(|m| !m.trim().eq_ignore_ascii_case("application/json")) {
        return Err(SearchError::Response(format!("the site answered {ct:?}, not JSON")));
    }
    let page = shape::from_slice::<Obj<Page>>(&resp.body)
        .map_err(|e| SearchError::Response(format!("not the API's JSON: {e}")))?;
    let Obj::Is(page) = page else { return Err(SearchError::Response("the answer is not an object".into())) };
    check_page(&page)?;
    // No releases when the site counts none or sends no films (observed `total-zero`,
    // `total-null`, `movies-null`).
    let films = match &page.movies {
        Some(List::Items(f)) if text(&page.f, TOTAL).is_some_and(|t| !t.trim().is_empty() && t != "0") => f,
        _ => return Ok(Outcome::default()),
    };
    let mut releases = Releases::default();
    let torrents = films.iter().map(|f| match f {
        Obj::Is(Film { torrents: Some(List::Items(t)), .. }) => t.len(),
        _ => 0,
    });
    releases.reserve(torrents.sum(), TEXT_BYTES_PER_RELEASE);
    let mut r = Release { minimum_ratio: Some(1.0), minimum_seed_time: Some(345_600), ..Release::default() };
    let mut tally = Rows::default();
    for film in films {
        let f = match film {
            Obj::Is(f) => f,
            Obj::Other(v) => {
                tally.count::<()>(Err(SearchError::Row(format!("a film that is not an object: {v}"))))?;
                continue;
            }
        };
        if let Err(why) = check_film(f) {
            let n = match &f.torrents {
                Some(List::Items(ts)) => ts.len().max(1),
                _ => 1,
            };
            for _ in 0..n {
                tally.count::<()>(Err(SearchError::Row(why.clone())))?;
            }
            continue;
        }
        let Some(List::Items(torrents)) = &f.torrents else {
            tally.count::<()>(Err(SearchError::Row("a film without its torrents".into())))?;
            continue;
        };
        r.categories.clear();
        if let Some(c) = text(&f.f, CATEGORY) {
            map.add_release_categories(c, &mut r.categories, 0);
        }
        // The film's tags joined, empty ones too, none when that leaves nothing.
        let genre = r.genre.get_or_insert_default();
        genre.clear();
        if let Some(List::Items(tags)) = &f.tags {
            for (i, tag) in tags.iter().filter_map(Field::as_str).enumerate() {
                if i > 0 {
                    genre.push_str(", ");
                }
                genre.push_str(tag);
            }
        }
        if genre.is_empty() {
            r.genre = None;
        }
        match text(&f.f, COVER).filter(|c| c.starts_with("http://") || c.starts_with("https://")) {
            Some(c) => write(&mut r.poster, |p| p.push_str(c)),
            None => r.poster = None,
        }
        for t in torrents {
            let t = match t {
                Obj::Is(t) => &t.f,
                Obj::Other(v) => {
                    tally.count::<()>(Err(SearchError::Row(format!("a torrent that is not an object: {v}"))))?;
                    continue;
                }
            };
            let read = (|| -> Result<Option<Option<u64>>, SearchError> {
                // A value of a kind the API does not send leaves out the torrent (Prowlarr
                // fails the search), even one the freeleech filter would drop.
                check(t, TORRENT_FIELDS).map_err(SearchError::Row)?;
                // Read as Prowlarr reads it: the freeleech filter first, then each value in turn
                // (a value that cannot be read fails the torrent; Prowlarr: the search).
                let (dvf, uvf) = match text(t, FREELEECH) {
                    Some(k) if eq_upper(k, "FREELEECH") => (0.0, 1.0),
                    Some(k) if eq_upper(k, "NEUTRAL LEECH") => (0.0, 0.0),
                    Some(k) if eq_upper(k, "HALF LEECH") => (0.5, 1.0),
                    _ => (1.0, 1.0),
                };
                if freeleech_only && dvf != 0.0 {
                    return Ok(None);
                }
                let id = match &t[ID] {
                    Some(Field::Int(n)) => Some(*n),
                    Some(Field::Text(n)) => n.parse::<i64>().ok(),
                    _ => None,
                };
                let Some(id) = id else { return Err(SearchError::Row("a torrent without its id".into())) };
                let flag = |i: usize| matches!(t[i], Some(Field::Bool(true)));
                let year = parse_int(&f.f, FILM_FIELDS, YEAR)?;
                let group = text(&f.f, GROUP).ok_or_else(|| SearchError::Row("a film without its group id".into()))?;
                let size = parse_int(t, TORRENT_FIELDS, SIZE)?;
                let grabs = parse_int(t, TORRENT_FIELDS, SNATCHED)?;
                let seeders = parse_int(t, TORRENT_FIELDS, SEEDERS)?;
                let leechers = parse_int(t, TORRENT_FIELDS, LEECHERS)?;
                let published = upload_time(text(t, UPLOAD), clock)?;
                let imdb = match text(&f.f, IMDB).map(str::trim).filter(|i| !i.is_empty()) {
                    Some(i) => Some(
                        i.strip_prefix('+')
                            .unwrap_or(i)
                            .parse::<i64>()
                            .map_err(|_| SearchError::Row(format!("`ImdbId` is not a whole number: {i:?}")))?,
                    ),
                    None => None,
                };
                // Dropped (observed `release-null`, `release-blank`, `rows`): a torrent without a
                // title, or of a film whose category is none of the tracker's.
                let title = text(t, NAME).unwrap_or("");
                if title.trim().is_empty() || !dredgr_engine::categories::wanted(&r.categories, requested) {
                    return Ok(None);
                }
                let mut tags = 0;
                for (on, bit) in
                    [(flag(GOLDEN), tags::GOLDEN), (flag(CHECKED), tags::APPROVED), (flag(SCENE), tags::SCENE)]
                {
                    if on {
                        tags |= bit;
                    }
                }
                let count = |n: i64| u64::try_from(n).ok();
                r.title.clear();
                r.title.push_str(title);
                write(&mut r.guid, |g| {
                    let _ = write!(g, "PassThePopcorn-{id}");
                });
                write(&mut r.details, |d| {
                    let _ = write!(d, "{base}torrents.php?id={group}&torrentid={id}");
                });
                write(&mut r.download, |d| {
                    let _ = write!(d, "{base}torrents.php?action=download&id={id}");
                });
                r.size = Some(size);
                r.grabs = count(grabs);
                r.seeders = count(seeders);
                r.leechers = count(leechers);
                r.published = published;
                r.download_volume_factor = Some(dvf);
                r.upload_volume_factor = Some(uvf);
                r.imdb = imdb.and_then(|n| u64::try_from(n).ok()).filter(|&n| n > 0);
                r.year = u32::try_from(year).ok();
                r.tags = tags;
                Ok(Some(count(leechers.saturating_add(seeders))))
            })();
            if let Some(Some(peers)) = tally.count(read)? {
                releases.push_with_peers(&r, peers);
            }
        }
    }
    tally.end(releases)
}

#[cfg(test)]
mod tests {
    use dredgr_engine::date::{Clock, Timestamp, UTC};
    use dredgr_engine::search::Unread;

    use super::*;

    fn ptp(freeleech: bool, golden: bool) -> Ptp {
        Ptp::new("http://x/".into(), move |k| match k {
            "freeleechOnly" => {
                if freeleech {
                    "true"
                } else {
                    "false"
                }
            }
            "goldenPopcornOnly" => {
                if golden {
                    "true"
                } else {
                    "false"
                }
            }
            _ => "v",
        })
    }

    fn json(status: u16, ct: &str, body: &str) -> Response {
        Response { status, headers: vec![("content-type".into(), ct.into())], body: body.as_bytes().to_vec() }
    }

    fn torrent(id: u32, extra: &str) -> String {
        format!(
            r#"{{"Id":{id},"Scene":false,"Size":"10","UploadTime":"2026-11-10 12:34:56","Snatched":"1","Seeders":"2","Leechers":"3","ReleaseName":"R{id}","Checked":false,"GoldenPopcorn":false{extra}}}"#
        )
    }

    fn page(torrents: &[String], film_extra: &str) -> String {
        format!(
            r#"{{"TotalResults":"{}","Movies":[{{"GroupId":"9","CategoryId":"1","Year":"2006","ImdbId":"0468492","Tags":["a","b"],"Cover":"https://c/x.jpg"{film_extra},"Torrents":[{}]}}]}}"#,
            torrents.len(),
            torrents.join(",")
        )
    }

    fn read_page(t: &Ptp, resp: &Response, requested: &[u32]) -> Result<Vec<(String, u16)>, SearchError> {
        let clock = Clock { now: Timestamp(0), zone: &UTC };
        read(&t.caps.map, resp, &clock, requested, t.freeleech, &t.base)
            .map(|r| r.releases.iter().map(|r| (r.title().to_string(), r.tags)).collect())
    }

    /// The query (observed, `native/ptp.json` `modes-*`, `paging`): the fixed parameters, the
    /// trimmed term or IMDb id, `freetorrent`, `scene=2`, categories only without a term, the
    /// page from offset and limit; music, book and ids the caps lack ask nothing.
    #[test]
    fn the_query_is_prowlarrs() {
        let t = ptp(true, true);
        let url = |q: Query| {
            t.search_url(&q).map(|u| {
                u.trim_start_matches(
                    "http://x/torrents.php?action=advanced&json=noredirect&grouping=0&order_by=time&order_way=desc&",
                )
                .to_string()
            })
        };
        let q = |kind: SearchType, text: &str| Query { kind, q: Some(text.into()), ..Query::default() };
        assert_eq!(
            url(q(SearchType::Search, "  lead  and  ")).as_deref(),
            Some("searchstr=lead++and&freetorrent=1&scene=2")
        );
        assert_eq!(
            url(Query { imdbid: Some("468492".into()), ..q(SearchType::Movie, "ignored") }).as_deref(),
            Some("searchstr=tt0468492&freetorrent=1&scene=2")
        );
        assert_eq!(
            url(Query { season: Some("1".into()), ep: Some("2".into()), ..q(SearchType::Tv, "Some Show") }).as_deref(),
            Some("searchstr=Some+Show+S01E02&freetorrent=1&scene=2")
        );
        assert_eq!(
            url(Query { categories: vec![100_003, 100_001], ..Query::default() }).as_deref(),
            Some("searchstr=&freetorrent=1&scene=2&filter_cat[1]=1&filter_cat[3]=1")
        );
        assert_eq!(
            url(Query { categories: vec![100_001], ..q(SearchType::Search, "x") }).as_deref(),
            Some("searchstr=x&freetorrent=1&scene=2")
        );
        assert_eq!(
            url(Query { limit: Some(30), offset: Some(45), ..q(SearchType::Search, "x") }).as_deref(),
            Some("searchstr=x&freetorrent=1&scene=2&page=2")
        );
        assert_eq!(
            url(Query { offset: Some(50), ..q(SearchType::Search, "x") }).as_deref(),
            Some("searchstr=x&freetorrent=1&scene=2")
        );
        for none in [
            q(SearchType::Music, "x"),
            q(SearchType::Book, "x"),
            Query { tmdbid: Some("1".into()), ..q(SearchType::Movie, "") },
            Query { imdbid: Some("tt1".into()), ..q(SearchType::Tv, "") },
            Query { categories: vec![2040], ..Query::default() },
        ] {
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
        let got = ok(&page(
            &[
                torrent(2, r#","GoldenPopcorn":true,"Scene":true"#),
                torrent(1, r#","ReleaseName":" ""#),
                torrent(3, r#","Checked":true"#),
            ],
            "",
        ))
        .expect("read");
        assert_eq!(got, [("R2".to_string(), tags::GOLDEN | tags::SCENE), ("R3".to_string(), tags::APPROVED)]);
        let fl = read_page(
            &ptp(true, false),
            &json(
                200,
                "application/json",
                &page(&[torrent(1, r#","Size":"bad""#), torrent(2, r#","FreeleechType":"neutral leech""#)], ""),
            ),
            &[],
        )
        .expect("a torrent left out is not read");
        assert_eq!(fl.len(), 1);
        for bad in [
            page(&[torrent(1, r#","Seeders":null"#)], ""),
            page(&[torrent(1, r#","UploadTime":"2026-11-10T12:34:56Z""#)], ""),
            page(&[torrent(1, "")], r#","Year":2006"#),
            page(&[torrent(1, r#","Scene":null"#)], ""),
            page(&[torrent(1, "")], r#","ImdbId":"tt1""#),
            page(&[torrent(1, "")], r#","GroupId":null"#),
        ] {
            assert!(ok(&bad).is_err(), "{bad}");
        }
        assert_eq!(
            ok(&page(&[torrent(1, "")], r#","CategoryId":"9""#)).expect("read"),
            [],
            "a category the tracker lacks"
        );
        assert_eq!(ok(r#"{"TotalResults":"0","Movies":[{"Torrents":null}]}"#).expect("none counted"), []);
        assert_eq!(ok(r#"{"TotalResults":null,"Movies":[]}"#).expect("none"), []);
        assert!(ok(r#"{"TotalResults":4,"Movies":[]}"#).is_err());
        // Any JSON media type (EXPLAINED ptp-json-charset); anything else fails.
        assert_eq!(
            read_page(&t, &json(200, "application/json; charset=utf-8", &page(&[torrent(1, "")], "")), &[])
                .expect("read")
                .len(),
            1
        );
        assert!(read_page(&t, &json(200, "text/html", "<html>"), &[]).is_err());
    }

    /// The typed read (`crate::shape`) says what the `Value` reader said: the field named
    /// with the value as JSON, the first in the lists' order; a key given twice counts by its
    /// last value; an answer that is not JSON fails with serde_json's own error.
    #[test]
    fn shape_errors_name_the_value() {
        let t = ptp(false, false);
        let err = |body: &str| match read_page(&t, &json(200, "application/json", body), &[]) {
            Err(SearchError::Response(m)) => m,
            other => panic!("{other:?}"),
        };
        assert_eq!(err(r#"{"Page":1,"TotalResults":2}"#), "`TotalResults` is not what the API sends: 2");
        assert_eq!(
            err(r#"{"TotalResults":"1","Movies":{"b":1,"a":[2.5]}}"#),
            r#"`Movies` is not a list: {"a":[2.5],"b":1}"#
        );
        // A film's or torrent's: left out, here the answer's only one.
        let row = |body: &str| match read_page(&t, &json(200, "application/json", body), &[]) {
            Err(SearchError::Row(m)) => m,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            row(r#"{"TotalResults":"1","Movies":[{"Tags":["a",null,7]}]}"#),
            r#"`Tags` is not what the API sends: ["a",null,7]"#
        );
        assert_eq!(
            row(r#"{"TotalResults":"1","Movies":[{"Tags":"a","Year":1}]}"#),
            "`Year` is not what the API sends: 1"
        );
        assert_eq!(
            row(r#"{"TotalResults":"1","Movies":[{"Torrents":{"Id":1}}]}"#),
            r#"`Torrents` is not a list: {"Id":1}"#
        );
        assert_eq!(
            row(r#"{"TotalResults":"1","Movies":[{"Torrents":[{"Id":2147483648}]}]}"#),
            "`Id` is not what the API sends: 2147483648"
        );
        assert_eq!(
            row(r#"{"TotalResults":"1","Movies":[{"Torrents":[{"Id":1,"Scene":"no"}]}]}"#),
            r#"`Scene` is not what the API sends: "no""#
        );
        assert_eq!(
            row(r#"{"TotalResults":"1","Movies":[{"Torrents":[[1]]}]}"#),
            "a torrent that is not an object: [1]"
        );
        assert_eq!(row(r#"{"TotalResults":"1","Movies":[null]}"#), "a film that is not an object: null");
        assert_eq!(err("[]"), "the answer is not an object");
        let value_error = |body: &[u8]| {
            format!("not the API's JSON: {}", serde_json::from_slice::<Value>(body).expect_err("not JSON"))
        };
        for body in [r#"{"TotalResults":"1",}"#, "{\"TotalResults\":\"\u{1}\"}", r#"{"a":"\ud800"}"#, r#"{"a":1} {}"#] {
            assert_eq!(err(body), value_error(body.as_bytes()), "{body}");
        }
        let twice = page(&[torrent(1, r#","Id":"x","Id":4"#)], r#","Year":2006,"Year":"2007""#);
        let got = read(
            &t.caps.map,
            &json(200, "application/json", &twice),
            &Clock { now: Timestamp(0), zone: &UTC },
            &[],
            false,
            &t.base,
        )
        .expect("the last values count");
        assert_eq!(
            (got.releases.iter().next().map(|r| (r.guid().map(str::to_string), r.year))),
            Some((Some("PassThePopcorn-4".to_string()), Some(2007)))
        );
        let bad_utf8 = [br#"{"TotalResults":"1","x":""#.as_slice(), b"\xff\"}"].concat();
        let want = value_error(&bad_utf8);
        let resp =
            Response { status: 200, headers: vec![("content-type".into(), "application/json".into())], body: bad_utf8 };
        assert!(matches!(read_page(&t, &resp, &[]), Err(SearchError::Response(m)) if m == want));
    }

    /// Each field is read into its list's place, and the places named in the reader are the
    /// fields it means.
    #[test]
    fn slot_names_match_the_lists() {
        for (i, (name, _)) in FILM_FIELDS.iter().enumerate() {
            assert_eq!(film_slot(name), Some(i), "{name}");
        }
        for (i, (name, _)) in TORRENT_FIELDS.iter().enumerate() {
            assert_eq!(torrent_slot(name), Some(i), "{name}");
        }
        assert_eq!(PAGE_FIELDS[TOTAL].0, "TotalResults");
        let film = [(GROUP, "GroupId"), (CATEGORY, "CategoryId"), (YEAR, "Year"), (COVER, "Cover"), (IMDB, "ImdbId")];
        assert!(film.iter().all(|&(i, n)| FILM_FIELDS[i].0 == n));
        let torrent = [
            (ID, "Id"),
            (SCENE, "Scene"),
            (SIZE, "Size"),
            (UPLOAD, "UploadTime"),
            (SNATCHED, "Snatched"),
            (SEEDERS, "Seeders"),
            (LEECHERS, "Leechers"),
            (NAME, "ReleaseName"),
            (CHECKED, "Checked"),
            (GOLDEN, "GoldenPopcorn"),
            (FREELEECH, "FreeleechType"),
        ];
        assert!(torrent.iter().all(|&(i, n)| TORRENT_FIELDS[i].0 == n));
        assert_eq!((film_slot("Tags"), film_slot("Torrents"), torrent_slot("id")), (None, None, None));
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
            let got = crate::run_blocking(
                crate::NativeRun(crate::Inner::Ptp(t.search(&q, clock), &mut dredgr_engine::login::Session::default())),
                |r| {
                    asked += 1;
                    assert_eq!(
                        r.headers[1..],
                        [("ApiUser".to_string(), "v".to_string()), ("ApiKey".to_string(), "v".to_string())]
                    );
                    answers.next().expect("an answer")
                },
            );
            (got.map(|o| o.releases.len()), asked)
        };
        let unauthorized = || json(401, "application/json", "{}");
        assert!(matches!(run(vec![unauthorized(), unauthorized()]), (Err(SearchError::Status(401)), 2)));
        assert!(matches!(
            run(vec![unauthorized(), json(200, "application/json", &page(&[torrent(1, "")], ""))]),
            (Ok(1), 2)
        ));
        assert!(matches!(run(vec![json(403, "text/html", "")]), (Err(SearchError::RequestLimit(403)), 1)));
        assert!(matches!(run(vec![json(429, "text/html", "slow down")]), (Err(SearchError::RequestLimit(429)), 1)));
        assert!(matches!(
            run(vec![json(429, "text/html", "We are not a TV indexer.")]),
            (Err(SearchError::Response(_)), 1)
        ));
    }

    /// A torrent that cannot be read is left out, a film without its torrents as one; an answer
    /// of only such torrents fails with the first one's error.
    /// The direct reader of the fixed form gives the loose parser's answer for every text it
    /// takes, and leaves every other text to it.
    #[test]
    fn the_fixed_upload_time_reads_as_the_loose_one() {
        let clock = Clock { now: Timestamp(1_800_000_000), zone: &UTC };
        let mut texts = Vec::new();
        for year in [1, 1900, 1970, 2000, 2023, 2024, 2100, 9999] {
            for month in 0..=13 {
                for day in [0, 1, 15, 28, 29, 30, 31, 32] {
                    texts.push(format!("{year:04}-{month:02}-{day:02} 23:59:59"));
                }
            }
        }
        for (h, m, s) in [(0, 0, 0), (12, 34, 56), (23, 59, 59), (24, 0, 0), (0, 60, 0), (0, 0, 60), (99, 99, 99)] {
            texts.push(format!("2026-11-10 {h:02}:{m:02}:{s:02}"));
            texts.push(format!("2026-11-10T{h:02}:{m:02}:{s:02}"));
        }
        texts.extend(
            [
                "0000-01-01 00:00:00",
                "2026-11-10t01:02:03",
                "2026/11/10 01:02:03",
                "2026-11-10 1:02:03Z",
                "+026-11-10 01:02:03",
            ]
            .map(String::from),
        );
        let mut taken = 0;
        for t in &texts {
            let loose = term::date(&format!("{t} +0000"), &clock);
            if let Some(fixed) = fixed_utc(t) {
                taken += 1;
                assert_eq!(Some(fixed), loose, "{t}");
            }
            assert_eq!(upload_time(Some(t), &clock).ok(), loose, "{t}");
        }
        assert!(taken > 300, "{taken}");
    }

    #[test]
    fn a_torrent_that_cannot_be_read_is_left_out() {
        let t = ptp(false, false);
        let clock = Clock { now: Timestamp(0), zone: &UTC };
        let film = |torrents: &str| {
            format!(
                r#"{{"GroupId":"9","CategoryId":"1","Year":"2006","ImdbId":"0468492","Tags":[],"Torrents":{torrents}}}"#
            )
        };
        let answer = |films: &[String]| {
            read(
                &t.caps.map,
                &json(200, "application/json", &format!(r#"{{"TotalResults":"9","Movies":[{}]}}"#, films.join(","))),
                &clock,
                &[],
                false,
                &t.base,
            )
        };
        let got = answer(&[
            film("null"),
            film(&format!("[{},{}]", torrent(1, r#","UploadTime":"yesterday""#), torrent(2, ""))),
        ])
        .expect("read");
        assert_eq!(got.releases.iter().map(|r| r.title().to_string()).collect::<Vec<_>>(), ["R2"]);
        assert_eq!(got.unread, Some(Unread { rows: 2, first: "row 0: a film without its torrents".into() }));
        assert!(
            matches!(answer(&[film(&format!("[{}]", torrent(1, r#","UploadTime":"yesterday""#)))]), Err(SearchError::Row(m)) if m.contains("yesterday"))
        );
        // A value of the wrong kind: a torrent's leaves out that torrent, even one the
        // freeleech filter would drop; a film's, all of its torrents. The others are kept.
        let wrong = film(&format!(
            "[{},{},{}]",
            torrent(1, r#","Seeders":7"#),
            torrent(2, r#","Size":{"a":1}"#),
            torrent(3, "")
        ));
        let got = answer(&[
            wrong,
            film(&format!("[{},{}]", torrent(4, ""), torrent(5, ""))).replace(r#""Year":"2006""#, r#""Year":2006"#),
            film(&format!("[{}]", torrent(6, ""))),
        ])
        .expect("read");
        assert_eq!(got.releases.iter().map(|r| r.title().to_string()).collect::<Vec<_>>(), ["R3", "R6"]);
        assert_eq!(got.unread, Some(Unread { rows: 4, first: "row 0: `Seeders` is not what the API sends: 7".into() }));
        let free = ptp(true, false);
        let only_free = read(
            &free.caps.map,
            &json(
                200,
                "application/json",
                &page(&[torrent(1, r#","Seeders":7"#), torrent(2, r#","FreeleechType":"Freeleech""#)], ""),
            ),
            &clock,
            &[],
            true,
            &free.base,
        )
        .expect("read");
        assert_eq!((only_free.releases.len(), only_free.unread.map(|u| u.rows)), (1, Some(1)));
    }
}
