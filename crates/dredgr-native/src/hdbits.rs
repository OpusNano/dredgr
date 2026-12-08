//! HDBits, whose protocol Prowlarr 2.7.0.5723's `Indexers/Definitions/HDBits/*.cs`
//! speaks (read as data, the custom-code rule); no API documentation could be read without an
//! account. Checked against Prowlarr in the mock: goldens `native/hdbits.json` and
//! `hdbits-clock.json` (`cargo xt compare native hdbits`), replayed by `compare_native::replay`.
//!
//! - No login: every search is `POST <base>api/torrents`, a JSON body indented as Prowlarr's
//!   writer does with the user name and passkey, the term or one id (IMDb for a film, TVDb with
//!   season and episode for a show), the site's categories, the settings' codecs, mediums and
//!   origins, `limit` 100 and `page`.
//! - Answer: `{"status": 0, "data": [torrents]}`; another status fails the search with the site's
//!   `message`; 403 is the site's query limit (an hour).
//! - Rows: one release per torrent in the site's order; the title the file name without
//!   `.torrent` (unless switched off, for XXX and full discs the name); the factors from
//!   freeleech, category, medium and origin; files at `download.php?id=&passkey=`, fetched as
//!   linked. A torrent Prowlarr cannot convert (a value of the wrong kind, its own or in its
//!   `imdb` or `tvdb`; not an object) is left out (`rows-left-out`).

use std::fmt;
use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::date::{Clock, Timestamp};
use dredgr_engine::definition::Privacy;
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases, tags};
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};
use serde::de::{self, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};

use crate::btn::push_json_string;
use crate::lenient::{Lenient, parse_int32};
use crate::strict::{Each, Kind, Nested, Row, Wrong, key};
use crate::{Rows, Setting, SettingKind, Spec, multi_values, push_pair, term};

const CODECS: &[(&str, &str)] = &[("1", "H.264"), ("2", "MPEG-2"), ("3", "VC-1"), ("4", "XviD"), ("5", "HEVC")];
const MEDIUMS: &[(&str, &str)] =
    &[("1", "Blu-ray/HD DVD"), ("3", "Encode"), ("4", "Capture"), ("5", "Remux"), ("6", "WEB-DL")];
const ORIGINS: &[(&str, &str)] = &[("0", "Undefined"), ("1", "Internal")];

const SETTINGS: &[Setting] = &[
    Setting {
        name: "username",
        label: "Username",
        kind: SettingKind::Text,
        help: "The user name of your HDBits account",
        required: true,
        default: "",
    },
    Setting {
        name: "apiKey",
        label: "Passkey",
        kind: SettingKind::Password,
        help: "The passkey of your HDBits account (its profile page)",
        required: true,
        default: "",
    },
    Setting {
        name: "codecs",
        label: "Codecs",
        kind: SettingKind::MultiSelect(CODECS),
        help: "Only releases of these codecs; none chosen: all",
        required: false,
        default: "",
    },
    Setting {
        name: "mediums",
        label: "Mediums",
        kind: SettingKind::MultiSelect(MEDIUMS),
        help: "Only releases of these mediums; none chosen: all",
        required: false,
        default: "",
    },
    Setting {
        name: "origins",
        label: "Origins",
        kind: SettingKind::MultiSelect(ORIGINS),
        help: "Only releases of these origins; none chosen: all",
        required: false,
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
        name: "useFilenames",
        label: "Use Filenames",
        kind: SettingKind::Checkbox,
        help: "Name releases by their torrent's file name (not for XXX and full discs)",
        required: false,
        default: "true",
    },
];

pub const SPEC: Spec = Spec {
    id: "hdbits",
    name: "HDBits",
    implementation: "HDBits",
    description: "Best HD Tracker",
    language: "en-US",
    links: &["https://hdbits.org/"],
    legacy: &["https://hdbits.org"],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &["native-force-save", "native-add-empty", "rows-left-out", "hdbits-negative-count"],
    pages: true,
    lengths: &[],
    query_limit: None,
};

/// Least time between two requests: Prowlarr's default (HDBits sets none of its own).
pub const SPACING: Duration = Duration::from_secs(2);

/// Releases asked for, and what the caps offer: the site's page.
const PAGE: u32 = 100;

/// The site's categories (`type_category`), each with its standard category and name.
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("1", 2000, "Movie"),
    ("2", 5000, "TV"),
    ("3", 5080, "Documentary"),
    ("4", 3000, "Music"),
    ("5", 5060, "Sport"),
    ("6", 3000, "Audio Track"),
    ("7", 6000, "XXX"),
    ("8", 8000, "Misc/Demo"),
];

/// Times a search is asked when the site answers 5xx (observed `e500`, `e503`, `c-503`).
const ASKS_5XX: u32 = 3;

/// The date Prowlarr gives a torrent without `added` (.NET's least date, 0001-01-01).
const NO_DATE: i64 = -62_135_596_800;

#[derive(Debug)]
pub struct HdBits {
    pub(crate) base: String,
    username: String,
    passkey: String,
    codecs: Vec<i64>,
    mediums: Vec<i64>,
    origins: Vec<i64>,
    freeleech_only: bool,
    use_filenames: bool,
    pub(crate) caps: Caps,
}

impl HdBits {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> HdBits {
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
            tv: Mode { params: vec!["q", "season", "ep", "tvdbid"] },
            movie: Mode { params: vec!["q", "imdbid"] },
            map: CategoryMap { mappings },
            tags: vec![
                ("internal", "Uploader is an internal release group"),
                ("exclusive", "An exclusive release that must not be uploaded anywhere else"),
            ],
            ..Caps::default()
        };
        // Values checked by `Native::new` (options of the setting).
        let list = |name: &str| multi_values(get(name)).filter_map(|v| v.parse().ok()).collect();
        HdBits {
            base,
            // As given, spaces too (observed `creds-spaces`).
            username: get("username").to_string(),
            passkey: get("apiKey").to_string(),
            codecs: list("codecs"),
            mediums: list("mediums"),
            origins: list("origins"),
            freeleech_only: get("freeleechOnly") == "true",
            use_filenames: get("useFilenames") != "false",
            caps,
        }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        vec![self.passkey.as_str()]
    }

    /// The search's body as Prowlarr's writer indents it, or none when the site is not asked
    /// (observed `modes-*`, `cats-*`: music and book, an id or category the caps lack).
    pub fn body(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        let blank = q.q.as_deref().is_none_or(|t| t.trim().is_empty());
        let words = || term::sanitized(q.q.as_deref().unwrap_or(""));
        let mut search: Option<String> = None;
        let mut imdb: Option<u64> = None;
        let mut tvdb: Option<Value> = None;
        match q.kind {
            // The term cleaned and trimmed (`spaces`, `q-special`).
            SearchType::Search => search = (!blank).then(|| words().trim().to_string()),
            // The IMDb id, else the term with every run of non-word characters a space
            // (`movie-q`, `movie-imdb-q`).
            SearchType::Movie => {
                imdb = q.imdbid.as_deref().and_then(term::imdb_number);
                if imdb.is_none() && !blank {
                    search = Some(term::non_words(&words()));
                }
            }
            SearchType::Tv => {
                let id = q.tvdbid.as_deref().map(str::trim).and_then(|v| v.parse::<i32>().ok()).filter(|&n| n > 0);
                match id {
                    // The term and its episode (`tv-season-ep`, `tv-daily`, `tv-season0`).
                    None if !blank => {
                        search =
                            Some(format!("{} {}", words(), crate::avistaz::episode_term(q, false)).trim().to_string())
                    }
                    None => {}
                    Some(id) => {
                        let season = q.season.as_deref().and_then(|s| s.trim().parse::<i32>().ok());
                        let ep = q.ep.as_deref().filter(|e| !e.is_empty());
                        // A daily show's date as the term (`tv-tvdb-daily`); else the season and
                        // episode as given (`tv-tvdb-ep-text`, `tv-tvdb-daily-bad`).
                        match season.zip(ep).and_then(|(s, e)| crate::btn::daily(s, e).map(|(m, d)| (s, m, d))) {
                            Some((y, m, d)) => {
                                search = Some(format!("{y:04}-{m:02}-{d:02}"));
                                tvdb = Some(Value::Obj(vec![("id", Value::Int(id.into()))]));
                            }
                            None => {
                                let mut o = vec![("id", Value::Int(id.into()))];
                                if let Some(s) = season {
                                    o.push(("season", Value::Int(s.into())));
                                }
                                if let Some(e) = ep {
                                    o.push(("episode", Value::Str(e.to_string())));
                                }
                                tvdb = Some(Value::Obj(o));
                            }
                        }
                    }
                }
            }
            SearchType::Music | SearchType::Book => return None,
        }
        let mut fields: Vec<(&str, Value)> =
            vec![("username", Value::Str(self.username.clone())), ("passkey", Value::Str(self.passkey.clone()))];
        if let Some(s) = search {
            fields.push(("search", Value::Str(s)));
        }
        if !q.categories.is_empty() {
            let mapped =
                self.caps.map.tracker_categories(&q.categories).iter().filter_map(|c| c.parse().ok()).collect();
            fields.push(("category", Value::Ints(mapped)));
        }
        for (name, list) in [("codec", &self.codecs), ("medium", &self.mediums), ("origin", &self.origins)] {
            if !list.is_empty() {
                fields.push((name, Value::Ints(list.clone())));
            }
        }
        if let Some(id) = imdb {
            fields.push(("imdb", Value::Obj(vec![("id", Value::Int(id as i64))])));
        }
        if let Some(t) = tvdb {
            fields.push(("tvdb", t));
        }
        fields.push(("limit", Value::Int(PAGE.into())));
        // The page the offset falls in (`paging`: 40 of 20 is page 2, 100 of 5000 page 0).
        if let (Some(limit), Some(offset)) = (q.limit.filter(|&l| l > 0), q.offset.filter(|&o| o > 0)) {
            fields.push(("page", Value::Int((offset / limit).into())));
        }
        let mut out = String::with_capacity(160);
        Value::Obj(fields).write(&mut out, 0);
        Some(out)
    }

    pub(crate) fn search<'a>(&'a self, query: &Query, clock: Clock<'a>) -> SearchRun<'a> {
        let body = self.body(query);
        SearchRun {
            t: self,
            clock,
            state: if body.is_some() { State::Ask } else { State::Done },
            body,
            result: None,
            categories: query.categories.clone(),
            asked: 0,
            asked_401: false,
        }
    }

    /// A torrent's file: the passkey in its link.
    fn download(&self, id: &str) -> String {
        let mut url = format!("{}download.php?", self.base);
        push_pair(&mut url, "id", id);
        push_pair(&mut url, "passkey", &self.passkey);
        url
    }
}

/// A value of the request's body.
enum Value {
    Str(String),
    Int(i64),
    Ints(Vec<i64>),
    Obj(Vec<(&'static str, Value)>),
}

impl Value {
    /// As Newtonsoft's indented writer: two spaces a level, a list's numbers one a line.
    fn write(&self, out: &mut String, level: usize) {
        let pad = |out: &mut String, n: usize| out.extend(std::iter::repeat_n("  ", n));
        match self {
            Value::Str(s) => push_json_string(out, s),
            Value::Int(n) => out.push_str(&n.to_string()),
            Value::Ints(list) => {
                out.push('[');
                for (i, n) in list.iter().enumerate() {
                    out.push_str(if i == 0 { "\n" } else { ",\n" });
                    pad(out, level + 1);
                    out.push_str(&n.to_string());
                }
                out.push('\n');
                pad(out, level);
                out.push(']');
            }
            Value::Obj(fields) => {
                out.push('{');
                for (i, (k, v)) in fields.iter().enumerate() {
                    out.push_str(if i == 0 { "\n" } else { ",\n" });
                    pad(out, level + 1);
                    out.push('"');
                    out.push_str(k);
                    out.push_str("\": ");
                    v.write(out, level + 1);
                }
                out.push('\n');
                pad(out, level);
                out.push('}');
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ask,
    Wait,
    Done,
}

/// An HDBits search in progress: one request, asked again on a 401 and a 5xx.
pub struct SearchRun<'a> {
    t: &'a HdBits,
    clock: Clock<'a>,
    body: Option<String>,
    state: State,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
    asked: u32,
    asked_401: bool,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::Ask => {
                self.state = State::Wait;
                self.asked += 1;
                let headers = vec![
                    ("Accept".into(), "application/json".into()),
                    ("Content-Type".into(), "application/json".into()),
                ];
                Step::Request(Request {
                    method: Method::Post,
                    url: format!("{}api/torrents", self.t.base),
                    headers,
                    body: self.body.clone(),
                })
            }
            State::Done => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::Wait => panic!("HDBits: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert_eq!(self.state, State::Wait, "HDBits: an answer nobody asked for");
        self.state = State::Done;
        self.result = Some(match resp.status {
            200 => read(self.t, &resp, &self.clock, &self.categories),
            // Asked once more, as Prowlarr does (observed `e401`).
            401 if !self.asked_401 => {
                self.asked_401 = true;
                self.state = State::Ask;
                return;
            }
            500..=599 if self.asked < ASKS_5XX => {
                self.state = State::Ask;
                return;
            }
            // The site's query limit: an hour, whatever `Retry-After` says (`c-403-after`).
            403 => Err(SearchError::RequestLimit(403)),
            s => Err(SearchError::Status(s)),
        });
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// The answer's releases, in the site's order (observed `rows`).
fn read(t: &HdBits, resp: &Response, clock: &Clock<'_>, requested: &[u32]) -> Result<Outcome, SearchError> {
    // Only HTML is refused by its type (observed `html`; `charset`, `text-plain` read).
    if resp.header("content-type").unwrap_or("").to_ascii_lowercase().contains("text/html") {
        return Err(SearchError::Response("the site answered with HTML: it is likely blocked or down".into()));
    }
    let answer: Answer =
        serde_json::from_slice(&resp.body).map_err(|e| SearchError::Response(format!("not the API's JSON: {e}")))?;
    match answer.status {
        Some(0) => {}
        Some(code) => {
            let name = STATUS_NAMES.get(code as usize).map_or_else(|| code.to_string(), |n| (*n).to_string());
            return Err(SearchError::Response(format!(
                "HDBits API request returned status code {name}: {}",
                answer.message.unwrap_or_default()
            )));
        }
        None => return Err(SearchError::Response("the API's answer has no status".into())),
    }
    let Some(torrents) = answer.data else {
        return Err(SearchError::Response("the API's answer has no list of torrents".into()));
    };
    let mut out = Releases::default();
    let mut categories = Vec::new();
    let mut rows = Rows::default();
    for r in torrents {
        if let Some(Some((release, peers))) = rows.count(torrent(t, r, clock, requested, &mut categories))? {
            out.push_with_peers(&release, peers);
        }
    }
    rows.end(out)
}

/// A torrent's release and peers; none when a filter drops it.
fn torrent(
    t: &HdBits,
    r: Result<Torrent, String>,
    clock: &Clock<'_>,
    requested: &[u32],
    categories: &mut Vec<u32>,
) -> Result<Option<(Release, Option<u64>)>, SearchError> {
    // A torrent with a value of the wrong kind is left out, counted before the freeleech filter.
    let r = &r.map_err(SearchError::Row)?;
    if t.freeleech_only && r.freeleech.as_deref() != Some("yes") {
        return Ok(None);
    }
    let id = r.id.as_deref().ok_or_else(|| SearchError::Row("a torrent without its id".into()))?;
    let published = match r.added.as_deref() {
        None => Timestamp(NO_DATE),
        Some(a) => {
            term::date(a, clock).ok_or_else(|| SearchError::Row(format!("a torrent's date {a:?} is not a date")))?
        }
    };
    let title = title(r, t.use_filenames);
    categories.clear();
    t.caps.map.add_release_categories(&r.category.to_string(), categories, 0);
    // Dropped (observed `rows`, `title-none`, `cats-a`): no title, a category the site's
    // map lacks, none of the categories asked for.
    let Some(title) = title.filter(|t| !t.trim().is_empty()) else { return Ok(None) };
    if !dredgr_engine::categories::wanted(categories, requested) {
        return Ok(None);
    }
    let mut flags = 0;
    if r.origin == 1 {
        flags |= tags::INTERNAL;
    }
    if r.exclusive == 1 {
        flags |= tags::EXCLUSIVE;
    }
    let freeleech = r.freeleech.as_deref() == Some("yes");
    // XXX is neutral; full discs, remuxes, captures, internal encodes, TV and documentaries
    // half (observed `rows`).
    let download_factor = if freeleech || r.category == 7 {
        0.0
    } else if matches!(r.medium, 1 | 4 | 5) || r.origin == 1 || matches!(r.category, 2 | 3) {
        0.5
    } else {
        1.0
    };
    let positive = |n: Option<i32>| n.filter(|&n| n > 0).map(|n| n as u64);
    let release = Release {
        title: title.to_string(),
        guid: Some(format!("HDBits-{id}")),
        details: Some(format!("{}details.php?id={}", t.base, encoded(id))),
        download: Some(t.download(id)),
        infohash: r.hash.clone(),
        categories: categories.to_vec(),
        size: Some(r.size),
        files: Some(r.files.into()),
        grabs: Some(r.completed.into()),
        // A negative count is written 0 (EXPLAINED `hdbits-negative-count`); the peers are the
        // sum as the site gives it.
        seeders: Some(u64::try_from(r.seeders).unwrap_or(0)),
        published,
        download_volume_factor: Some(download_factor),
        upload_volume_factor: Some(if r.category == 7 { 0.0 } else { 1.0 }),
        year: r.imdb.as_ref().and_then(|i| i.year).filter(|&y| y > 0).map(|y| y as u32),
        imdb: positive(r.imdb.as_ref().map(|i| i.id)),
        tvdb: positive(r.tvdb.as_ref().and_then(|v| v.id)),
        tags: flags,
        ..Release::default()
    };
    Ok(Some((release, Some(u64::try_from(i64::from(r.seeders) + i64::from(r.leechers)).unwrap_or(0)))))
}

/// A text as a link's query value.
fn encoded(text: &str) -> String {
    let mut out = String::new();
    dredgr_engine::filter::push_url_encoded(text, &mut out);
    out
}

/// The release's title: the file name without every `.torrent` (any case), unless file names
/// are switched off, it is XXX or a full disc, or there is no file name; else the name
/// (observed `rows`, `filenames-off`, `filename-blank`, `medium-text`).
fn title(r: &Torrent, use_filenames: bool) -> Option<String> {
    match r.filename.as_deref() {
        Some(f) if r.category != 7 && r.medium != 1 && use_filenames && !f.trim().is_empty() => {
            Some(without_torrent(f))
        }
        _ => r.name.clone(),
    }
}

fn without_torrent(name: &str) -> String {
    const NEEDLE: &[u8] = b".torrent";
    let bytes = name.as_bytes();
    let mut out = String::with_capacity(name.len());
    let mut i = 0;
    let mut kept = 0;
    while i + NEEDLE.len() <= bytes.len() {
        if bytes[i..i + NEEDLE.len()].eq_ignore_ascii_case(NEEDLE) {
            out.push_str(&name[kept..i]);
            i += NEEDLE.len();
            kept = i;
        } else {
            i += 1;
        }
    }
    out.push_str(&name[kept..]);
    out
}

/// Prowlarr's names of the API's status codes, by number.
const STATUS_NAMES: &[&str] = &[
    "Success",
    "Failure",
    "SslRequired",
    "JsonMalformed",
    "AuthDataMissing",
    "AuthFailed",
    "MissingRequiredParameters",
    "InvalidParameter",
    "ImdbImportFail",
    "ImdbTvNotAllowed",
];

/// The answer: its status (a number, a text of one or a name: observed `status-text`,
/// `status-name`; none for null or missing), message and torrents (none unless a list).
struct Answer {
    status: Option<i64>,
    message: Option<String>,
    data: Option<Vec<Result<Torrent, String>>>,
}

/// A torrent's fields as Prowlarr's class holds them; a missing number is 0.
#[derive(Default)]
struct Torrent {
    id: Option<String>,
    hash: Option<String>,
    leechers: i32,
    seeders: i32,
    name: Option<String>,
    completed: u32,
    size: i64,
    added: Option<String>,
    files: u32,
    filename: Option<String>,
    freeleech: Option<String>,
    category: i32,
    medium: i32,
    origin: i32,
    exclusive: i32,
    imdb: Option<Imdb>,
    tvdb: Option<Tvdb>,
}

#[derive(Default)]
struct Imdb {
    id: i32,
    year: Option<i32>,
}

#[derive(Default)]
struct Tvdb {
    id: Option<i32>,
}

/// The status as Prowlarr's enum reads it: a whole number, or a name of it in any case.
fn status_of<E: de::Error>(v: Lenient) -> Result<Option<i64>, E> {
    match v {
        Lenient::Text(t) if parse_int32(&t).is_none() => STATUS_NAMES
            .iter()
            .position(|n| n.eq_ignore_ascii_case(t.trim()))
            .map(|n| Some(n as i64))
            .ok_or_else(|| E::custom(format!("status {t:?} is not one the API has"))),
        v => v.int32("status").map(|n| n.map(i64::from)),
    }
}

impl<'de> serde::Deserialize<'de> for Answer {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Answer;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("the API's answer")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Answer, A::Error> {
                let mut answer = Answer { status: None, message: None, data: None };
                while let Some(k) = key(&mut a)? {
                    match k.as_str() {
                        "status" => answer.status = status_of(a.next_value::<Lenient>()?)?,
                        "message" => answer.message = a.next_value::<Lenient>()?.text("message")?,
                        "data" => answer.data = a.next_value::<Data>()?.0,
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

/// `data`: a list of torrents, or none for anything else (observed `data-object`, `data-null`;
/// an element not an object is a torrent left out, `data-not-objects`).
struct Data(Option<Vec<Result<Torrent, String>>>);

impl<'de> serde::Deserialize<'de> for Data {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Data;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a list of torrents")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Data, A::Error> {
                let mut out = Vec::new();
                while let Some(Each(t)) = a.next_element::<Each<Torrent>>()? {
                    out.push(t);
                }
                Ok(Data(Some(out)))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Data, A::Error> {
                while a.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(Data(None))
            }
            fn visit_unit<E>(self) -> Result<Data, E> {
                Ok(Data(None))
            }
            fn visit_none<E>(self) -> Result<Data, E> {
                Ok(Data(None))
            }
            fn visit_bool<E>(self, _: bool) -> Result<Data, E> {
                Ok(Data(None))
            }
            fn visit_i64<E>(self, _: i64) -> Result<Data, E> {
                Ok(Data(None))
            }
            fn visit_u64<E>(self, _: u64) -> Result<Data, E> {
                Ok(Data(None))
            }
            fn visit_f64<E>(self, _: f64) -> Result<Data, E> {
                Ok(Data(None))
            }
            fn visit_str<E>(self, _: &str) -> Result<Data, E> {
                Ok(Data(None))
            }
        }
        d.deserialize_any(V)
    }
}

impl Row for Torrent {
    const WHAT: &'static str = "a torrent";
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A, w: &mut Wrong) -> Result<(), A::Error> {
        let t = self;
        // Every field Prowlarr's class converts, the unused ones too: a value it cannot convert
        // leaves the torrent out (Prowlarr fails the search); a number it holds cannot be null.
        let int32 = |v: Lenient| v.present::<Kind>(k)?.int32(k).map(|n| n.unwrap_or(0));
        let uint32 = |v: Lenient| v.present::<Kind>(k)?.uint32(k).map(|n| n.unwrap_or(0));
        let int64 = |v: Lenient| v.present::<Kind>(k)?.int64(k).map(|n| n.unwrap_or(0));
        match k {
            "imdb" => t.imdb = w.take(a.next_value::<Nested<Imdb>>()?.0),
            "tvdb" => t.tvdb = w.take(a.next_value::<Nested<Tvdb>>()?.0),
            // A date is text; a number or `true` fails (`added-number`).
            "added" => {
                t.added = w.take(match a.next_value::<Lenient>()?.present::<Kind>(k) {
                    Ok(Lenient::Text(s)) => Ok(Some(s)),
                    Ok(_) => Err(Kind("`added` is not a date".into())),
                    Err(e) => Err(e),
                });
            }
            "id" => {
                t.id = w.take(
                    a.next_value::<Lenient>()?
                        .present::<Kind>(k)
                        .and_then(|v| v.text(k))
                        .map(|v| Some(v.unwrap_or_default())),
                )
            }
            "hash" => t.hash = w.take(a.next_value::<Lenient>()?.text(k)),
            "name" => t.name = w.take(a.next_value::<Lenient>()?.text(k)),
            "filename" => t.filename = w.take(a.next_value::<Lenient>()?.text(k)),
            "freeleech" => t.freeleech = w.take(a.next_value::<Lenient>()?.text(k)),
            "leechers" => t.leechers = w.take(int32(a.next_value()?)),
            "seeders" => t.seeders = w.take(int32(a.next_value()?)),
            "type_category" => t.category = w.take(int32(a.next_value()?)),
            "type_codec" => w.take(int32(a.next_value()?).map(drop)),
            "type_medium" => t.medium = w.take(int32(a.next_value()?)),
            "type_origin" => t.origin = w.take(int32(a.next_value()?)),
            "type_exclusive" => t.exclusive = w.take(int32(a.next_value()?)),
            "times_completed" => t.completed = w.take(uint32(a.next_value()?)),
            "numfiles" => t.files = w.take(uint32(a.next_value()?)),
            "comments" => w.take(uint32(a.next_value()?).map(drop)),
            "size" => t.size = w.take(int64(a.next_value()?)),
            "utadded" => w.take(int64(a.next_value()?).map(drop)),
            _ => {
                a.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

impl Row for Imdb {
    const WHAT: &'static str = "a torrent's IMDb object";
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A, w: &mut Wrong) -> Result<(), A::Error> {
        match k {
            // Not nullable (`imdb-id-null`), a number (`imdb-id-text`).
            "id" => {
                self.id = w.take(
                    a.next_value::<Lenient>()?.present::<Kind>(k).and_then(|v| v.int32(k)).map(|n| n.unwrap_or(0)),
                )
            }
            "year" => self.year = w.take(a.next_value::<Lenient>()?.int32(k)),
            "englishtitle" | "originaltitle" => w.take(a.next_value::<Lenient>()?.text(k).map(drop)),
            // A list of texts or null (`imdb-genres-text`).
            "genres" => w.take(a.next_value::<Genres>()?.0),
            // A number, or a text of one (assumed as Newtonsoft converts it).
            "rating" => match a.next_value::<Lenient>()? {
                Lenient::None | Lenient::Int(_) => {}
                Lenient::Text(t) if t.is_empty() || t.trim().parse::<f64>().is_ok() => {}
                _ => w.take::<()>(Err(Kind("`rating` is not a number".into()))),
            },
            _ => {
                a.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

impl Row for Tvdb {
    const WHAT: &'static str = "a torrent's TVDb object";
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A, w: &mut Wrong) -> Result<(), A::Error> {
        match k {
            "id" => self.id = w.take(a.next_value::<Lenient>()?.int32(k)),
            "season" => w.take(a.next_value::<Lenient>()?.int32(k).map(drop)),
            "episode" => w.take(a.next_value::<Lenient>()?.text(k).map(drop)),
            _ => {
                a.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

/// IMDb's `genres`: a list of texts or null; anything else (a list holding a list or an object
/// too) is a value of the wrong kind, kept so the torrent is left out and the list reads on.
struct Genres(Result<(), Kind>);

impl<'de> serde::Deserialize<'de> for Genres {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Genres;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a list of texts")
            }
            fn visit_unit<E>(self) -> Result<Genres, E> {
                Ok(Genres(Ok(())))
            }
            fn visit_none<E>(self) -> Result<Genres, E> {
                Ok(Genres(Ok(())))
            }
            fn visit_bool<E>(self, _: bool) -> Result<Genres, E> {
                Ok(not_list())
            }
            fn visit_i64<E>(self, _: i64) -> Result<Genres, E> {
                Ok(not_list())
            }
            fn visit_u64<E>(self, _: u64) -> Result<Genres, E> {
                Ok(not_list())
            }
            fn visit_f64<E>(self, _: f64) -> Result<Genres, E> {
                Ok(not_list())
            }
            fn visit_str<E>(self, _: &str) -> Result<Genres, E> {
                Ok(not_list())
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Genres, A::Error> {
                while a.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(not_list())
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Genres, A::Error> {
                let mut w = Wrong::default();
                while let Some(g) = a.next_element::<Lenient>()? {
                    w.take(g.text("genres").map(drop));
                }
                Ok(Genres(w.end(())))
            }
        }
        fn not_list() -> Genres {
            Genres(Err(Kind("`genres` is not a list".into())))
        }
        d.deserialize_any(V)
    }
}

#[cfg(test)]
mod tests {
    use dredgr_engine::search::Unread;

    use super::*;

    fn hdbits(extra: &[(&str, &str)]) -> HdBits {
        let mut s: Vec<(&str, &str)> = vec![("username", "u"), ("apiKey", "pk")];
        s.extend_from_slice(extra);
        HdBits::new("https://hd.test/".into(), |n| s.iter().find(|(k, _)| *k == n).map_or("", |(_, v)| *v))
    }

    fn q(kind: SearchType, text: &str) -> Query {
        Query { kind, q: Some(text.into()), ..Query::default() }
    }

    /// The parts of the body after the credentials, as compact JSON (observed `modes-*`,
    /// `cats-*`, `paging`).
    fn sent(t: &HdBits, q: &Query) -> Option<String> {
        let body: serde_json::Value = serde_json::from_str(&t.body(q)?).expect("JSON");
        let mut o = body.as_object().expect("object").clone();
        assert_eq!((o.remove("username"), o.remove("passkey")), (Some("u".into()), Some("pk".into())));
        Some(serde_json::Value::Object(o).to_string())
    }

    #[test]
    fn the_body_is_prowlarrs() {
        let t = hdbits(&[]);
        let s = |v: &str| Some(v.to_string());
        let cases: &[(Query, Option<&str>)] = &[
            (q(SearchType::Search, "  lead  and   trail  "), Some(r#"{"limit":100,"search":"lead  and   trail"}"#)),
            (
                q(SearchType::Search, "Café & co +1 \"quoted\" a’b–c 100%"),
                Some(r#"{"limit":100,"search":"Café  co +1 quoted a'b-c 100%"}"#),
            ),
            (
                q(SearchType::Movie, "Café & co +1 \"quoted\" a’b–c 100% x_y"),
                Some(r#"{"limit":100,"search":"Café co 1 quoted a b c 100 x_y"}"#),
            ),
            (
                Query { imdbid: s("tt0111161"), ..q(SearchType::Movie, "Some Film") },
                Some(r#"{"imdb":{"id":111161},"limit":100}"#),
            ),
            (
                Query { season: s("1"), ep: s("2"), ..q(SearchType::Tv, "Some Show") },
                Some(r#"{"limit":100,"search":"Some Show S01E02"}"#),
            ),
            (Query { season: s("0"), ..q(SearchType::Tv, "Some Show") }, Some(r#"{"limit":100,"search":"Some Show"}"#)),
            (
                Query { tvdbid: s("71998"), season: s("1"), ..q(SearchType::Tv, "x") },
                Some(r#"{"limit":100,"tvdb":{"id":71998,"season":1}}"#),
            ),
            (
                Query { tvdbid: s("71998"), season: s("2024"), ep: s("11/05"), ..q(SearchType::Tv, "") },
                Some(r#"{"limit":100,"search":"2024-11-05","tvdb":{"id":71998}}"#),
            ),
            (
                Query { tvdbid: s("71998"), season: s("2024"), ep: s("13/45"), ..q(SearchType::Tv, "") },
                Some(r#"{"limit":100,"tvdb":{"episode":"13/45","id":71998,"season":2024}}"#),
            ),
            (
                Query { tvdbid: s("0"), season: s("1"), ..q(SearchType::Tv, "Some Show") },
                Some(r#"{"limit":100,"search":"Some Show S01"}"#),
            ),
            (
                Query { categories: vec![5000], ..q(SearchType::Search, "") },
                Some(r#"{"category":[2,3,5],"limit":100}"#),
            ),
            (
                Query { categories: vec![2000, 5040, 8000], ..q(SearchType::Search, "") },
                Some(r#"{"category":[1,8],"limit":100}"#),
            ),
            (
                Query { limit: Some(20), offset: Some(40), ..q(SearchType::Search, "x") },
                Some(r#"{"limit":100,"page":2,"search":"x"}"#),
            ),
            (Query { offset: Some(50), ..q(SearchType::Search, "x") }, Some(r#"{"limit":100,"search":"x"}"#)),
            (
                Query { limit: Some(5000), offset: Some(100), ..q(SearchType::Search, "x") },
                Some(r#"{"limit":100,"page":0,"search":"x"}"#),
            ),
            (q(SearchType::Music, "x"), None),
            (q(SearchType::Book, "x"), None),
            (Query { imdbid: s("tt0320037"), ..q(SearchType::Tv, "x") }, None),
            (Query { categories: vec![7000], ..q(SearchType::Search, "") }, None),
        ];
        for (query, want) in cases {
            assert_eq!(sent(&t, query).as_deref(), *want, "{query:?}");
        }
    }

    /// The writer's indentation and order (observed `filters` `keyword`).
    #[test]
    fn the_body_is_indented_as_prowlarrs() {
        let t = hdbits(&[("codecs", "1,5"), ("mediums", "3"), ("origins", "0,1"), ("username", "  dredgr\"user  ")]);
        let t = HdBits { username: "  dredgr\"user  ".into(), ..t };
        let body = t.body(&Query { categories: vec![2000], ..q(SearchType::Search, "x") }).expect("asked");
        assert_eq!(
            body,
            "{\n  \"username\": \"  dredgr\\\"user  \",\n  \"passkey\": \"pk\",\n  \"search\": \"x\",\n  \"category\": [\n    1\n  ],\n  \"codec\": [\n    1,\n    5\n  ],\n  \"medium\": [\n    3\n  ],\n  \"origin\": [\n    0,\n    1\n  ],\n  \"limit\": 100\n}"
        );
        let tv = hdbits(&[])
            .body(&Query {
                tvdbid: Some("71998".into()),
                season: Some("1".into()),
                ep: Some("2".into()),
                ..q(SearchType::Tv, "")
            })
            .expect("asked");
        assert!(tv.contains("  \"tvdb\": {\n    \"id\": 71998,\n    \"season\": 1,\n    \"episode\": \"2\"\n  },\n  \"limit\": 100\n}"), "{tv}");
    }

    fn json(ct: &str, body: &str) -> Response {
        Response { status: 200, headers: vec![("content-type".into(), ct.into())], body: body.as_bytes().to_vec() }
    }

    fn torrent(id: u32, extra: &str) -> String {
        format!(
            r#"{{"id":{id},"hash":"ab","leechers":4,"seeders":25,"name":"N{id}","times_completed":140,"size":10,"utadded":1,"added":"2026-11-20T19:34:56+0000","comments":3,"numfiles":2,"filename":"F{id}.torrent","freeleech":"no","type_category":1,"type_codec":1,"type_medium":3,"type_origin":0,"type_exclusive":0,"imdb":{{"id":111161,"year":2019,"genres":["Drama"],"rating":9.3}},"tvdb":null{extra}}}"#
        )
    }

    fn read_page(t: &HdBits, body: &str, requested: &[u32]) -> Result<Vec<(String, u16)>, SearchError> {
        let zone = dredgr_engine::date::FixedZone(3600);
        let clock = Clock { now: Timestamp(0), zone: &zone };
        read(t, &json("application/json", body), &clock, requested)
            .map(|r| r.releases.iter().map(|r| (r.title().to_string(), r.tags)).collect())
    }

    fn page(torrents: &[String]) -> String {
        format!(r#"{{"status":0,"data":[{}]}}"#, torrents.join(","))
    }

    /// Rows and their conversions (observed, `rows` and the variant groups).
    #[test]
    fn rows_are_read_as_prowlarr_reads_them() {
        let t = hdbits(&[]);
        let zone = dredgr_engine::date::FixedZone(3600);
        let clock = Clock { now: Timestamp(0), zone: &zone };
        let titles =
            |body: &str| read_page(&t, body, &[]).expect("read").into_iter().map(|(n, _)| n).collect::<Vec<_>>();
        assert_eq!(
            titles(&page(&[torrent(3, ""), torrent(1, r#","type_category":7"#), torrent(2, r#","type_medium":1"#)])),
            ["F3", "N1", "N2"]
        );
        assert_eq!(
            titles(&page(&[
                torrent(3, r#","filename":"a.TORRENT.b.torrent""#),
                torrent(4, r#","filename":"  ""#),
                torrent(5, r#","type_category":9"#),
                torrent(6, r#","name":null,"filename":null"#)
            ])),
            ["a.b", "N4"]
        );
        assert_eq!(
            read_page(&t, &page(&[torrent(1, r#","type_origin":1,"type_exclusive":1"#)]), &[]).expect("read")[0].1,
            tags::INTERNAL | tags::EXCLUSIVE
        );
        assert_eq!(titles(&page(&[torrent(1, ""), torrent(2, r#","type_category":2"#)])), ["F1", "F2"]);
        assert_eq!(
            read_page(&t, &page(&[torrent(1, ""), torrent(2, r#","type_category":2"#)]), &[5000]).expect("read").len(),
            1
        );
        let off = hdbits(&[("useFilenames", "false")]);
        assert_eq!(read_page(&off, &page(&[torrent(1, "")]), &[]).expect("read")[0].0, "N1");
        let free = hdbits(&[("freeleechOnly", "true")]);
        assert_eq!(
            read_page(
                &free,
                &page(&[torrent(1, ""), torrent(2, r#","freeleech":"yes""#), torrent(3, r#","freeleech":"Yes""#)]),
                &[]
            )
            .expect("read")
            .len(),
            1
        );
        for ok in [
            r#","id":"2203""#,
            r#","hash":12"#,
            r#","seeders":"30""#,
            r#","seeders":-3"#,
            r#","seeders":2.5"#,
            r#","times_completed":"40""#,
            r#","size":"1234""#,
            r#","size":5.5"#,
            r#","added":"2026-11-10 12:34:56""#,
            r#","numfiles":"3""#,
            r#","filename":42"#,
            r#","freeleech":true"#,
            r#","type_category":"2""#,
            r#","imdb":null"#,
            r#","imdb":{"id":1,"year":"2019"}"#,
            r#","tvdb":{"id":71998,"season":"1","episode":2}"#,
            r#","extra":{"a":[1]}"#,
        ] {
            assert!(read_page(&t, &page(&[torrent(1, ok)]), &[]).is_ok(), "{ok}");
        }
        for bad in [
            r#","id":null"#,
            r#","seeders":"many""#,
            r#","seeders":null"#,
            r#","leechers":3000000000"#,
            r#","times_completed":-1"#,
            r#","size":"500 MB""#,
            r#","size":null"#,
            r#","added":null"#,
            r#","added":"yesterday""#,
            r#","added":1762770000"#,
            r#","utadded":"soon""#,
            r#","comments":-1"#,
            r#","type_category":null"#,
            r#","imdb":{"id":"tt0111161"}"#,
            r#","imdb":{"id":null}"#,
            r#","imdb":{"id":1,"genres":"Drama"}"#,
            r#","imdb":"tt0111161""#,
            r#","tvdb":{"id":"x"}"#,
        ] {
            assert!(read_page(&t, &page(&[torrent(1, bad)]), &[]).is_err(), "{bad}");
            // A wrong kind leaves out only its torrent (Prowlarr fails the answer).
            let kept =
                read(&t, &json("application/json", &page(&[torrent(1, bad), torrent(2, "")])), &clock, &[]).expect(bad);
            assert_eq!((kept.releases.len(), kept.unread.map(|u| u.rows)), (1, Some(1)), "{bad}");
        }
        // A torrent not an object is left out alone; broken JSON still fails the answer.
        let kinds = read(
            &t,
            &json("application/json", &page(&["null".into(), torrent(2, ""), "7".into(), "[]".into()])),
            &clock,
            &[],
        )
        .expect("read");
        assert_eq!(
            (kinds.releases.len(), kinds.unread),
            (1, Some(Unread { rows: 3, first: "row 0: a torrent is not an object, null".into() }))
        );
        assert!(read_page(&t, &page(&[torrent(1, r#","imdb":{"id":1"#), torrent(2, "")]), &[]).is_err());
        let no_id = page(&[torrent(1, "")]).replace(r#""id":1,"#, "");
        assert!(read_page(&t, &no_id, &[]).is_err());
    }

    /// Answers (observed, the failing groups).
    #[test]
    fn answers_are_told_apart() {
        let t = hdbits(&[]);
        let few = page(&[torrent(1, "")]);
        let data = &few[few.find("\"data\"").expect("data")..few.len() - 1];
        for ok in [
            few.clone(),
            format!(r#"{{"status":"0",{data}}}"#),
            format!(r#"{{"status":"Success",{data}}}"#),
            format!(r#"{{"Status":0,"DATA":{}}}"#, &data[7..]),
            format!(r#"{{"status":0,"message":"x",{data}}}"#),
            r#"{"status":0,"data":[]}"#.into(),
        ] {
            assert!(read_page(&t, &ok, &[]).is_ok(), "{ok}");
        }
        for bad in [
            r#"{"status":1,"message":"Failure"}"#.to_string(),
            format!(r#"{{"status":99,{data}}}"#),
            format!(r#"{{"status":null,{data}}}"#),
            format!("{{{data}}}"),
            r#"{"status":0,"data":null}"#.into(),
            r#"{"status":0}"#.into(),
            r#"{"status":0,"data":{"id":1}}"#.into(),
            r#"{"status":0,"data":[1,2]}"#.into(),
            r#"{"status": 0, "data": ["#.into(),
            "[]".into(),
        ] {
            assert!(read_page(&t, &bad, &[]).is_err(), "{bad}");
        }
        let Err(SearchError::Response(m)) =
            read_page(&t, r#"{"status":5,"message":"Invalid authentication credentials"}"#, &[])
        else {
            panic!("refused")
        };
        assert_eq!(m, "HDBits API request returned status code AuthFailed: Invalid authentication credentials");
        let zone = dredgr_engine::date::FixedZone(0);
        let clock = Clock { now: Timestamp(0), zone: &zone };
        assert!(read(&t, &json("text/html; charset=utf-8", &few), &clock, &[]).is_err());
        assert!(read(&t, &json("text/plain", &few), &clock, &[]).is_ok());
    }

    /// Dates: an offset honoured, none read in local time (observed `added-*`).
    #[test]
    fn dates_are_prowlarrs() {
        let t = hdbits(&[]);
        let zone = dredgr_engine::date::FixedZone(3600);
        let clock = Clock { now: Timestamp(0), zone: &zone };
        let at = |added: &str| {
            read(&t, &json("application/json", &page(&[torrent(1, &format!(r#","added":"{added}""#))])), &clock, &[])
                .expect("read")
                .releases
                .iter()
                .next()
                .map(|r| r.published.0)
        };
        assert_eq!(at("2026-11-10T12:34:56+0000"), Some(1_794_314_096));
        assert_eq!(at("2026-11-10T12:34:56Z"), Some(1_794_314_096));
        assert_eq!(at("2026-11-10T12:34:56"), Some(1_794_314_096 - 3600));
        assert_eq!(at("2026-11-10T12:34:56+05:30"), Some(1_794_314_096 - 19_800));
    }

    #[test]
    fn failures_ask_again_as_prowlarr() {
        let t = hdbits(&[]);
        let zone = dredgr_engine::date::FixedZone(0);
        let clock = Clock { now: Timestamp(0), zone: &zone };
        let asks = |status: u16| {
            let mut n = 0;
            let r = crate::run_blocking(
                super::super::NativeRun(super::super::Inner::HdBits(
                    t.search(&q(SearchType::Search, "x"), clock),
                    &mut dredgr_engine::login::Session::default(),
                )),
                |req| {
                    assert_eq!((req.method, req.url.as_str()), (Method::Post, "https://hd.test/api/torrents"));
                    n += 1;
                    Response { status, headers: Vec::new(), body: Vec::new() }
                },
            );
            (n, r.err())
        };
        assert_eq!(asks(401), (2, Some(SearchError::Status(401))));
        assert_eq!(asks(503), (3, Some(SearchError::Status(503))));
        assert_eq!(asks(403), (1, Some(SearchError::RequestLimit(403))));
        assert_eq!(asks(404), (1, Some(SearchError::Status(404))));
    }

    #[test]
    fn links_carry_the_passkey() {
        let t = hdbits(&[]);
        assert_eq!(t.download("2203"), "https://hd.test/download.php?id=2203&passkey=pk");
        assert_eq!(without_torrent("x.Torrent"), "x");
    }
}
