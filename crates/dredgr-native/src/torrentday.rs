//! TorrentDay, whose protocol Prowlarr 2.7.0.5723's `Indexers/Definitions/TorrentDay.cs`
//! speaks (read as data, the custom-code rule); no page of the site could be read without an
//! account. Checked against Prowlarr in the mock: goldens `native/torrentday.json` and
//! `torrentday-clock.json` (`cargo xt compare native torrentday`), replayed by
//! `compare_native::replay`.
//!
//! - No login: every request carries the user's browser cookie (a setting).
//! - Search: `GET <base>t.json?<cat>;<cat>..[;free];q=[<imdb>+]<term>`: the site's categories
//!   (all of them when none is asked), the IMDb id before the term.
//! - Answer: a JSON list of torrents, read as Newtonsoft's `dynamic` reads it (the conversions
//!   below, on each field as [`shape`] reads it); rows in the site's order, no term
//!   filter, no paging.
//! - Files at `download.php/<t>/<t>.torrent`, fetched with the cookie (IPTorrents' grab).

use std::borrow::Cow;
use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::date::Timestamp;
use dredgr_engine::definition::Privacy;
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};
use serde::de::MapAccess;
use serde_json::Value;

use crate::iptorrents::{GrabRun, MAX_REDIRECTS, cookie_header};
use crate::lenient::parse_int64;
use crate::shape::{self, Field, List, Obj, Object, next, skip};
use crate::{Rows, Setting, SettingKind, Spec, term};

const SETTINGS: &[Setting] = &[
    Setting {
        name: "cookie",
        label: "Cookie",
        kind: SettingKind::Password,
        help: "The site's cookie, as your browser sends it (uid=..; pass=..)",
        required: true,
        default: "",
    },
    Setting {
        name: "freeLeechOnly",
        label: "FreeLeech Only",
        kind: SettingKind::Checkbox,
        help: "Search freeleech torrents only",
        required: false,
        default: "false",
    },
];

pub const SPEC: Spec = Spec {
    id: "torrentday",
    name: "TorrentDay",
    implementation: "TorrentDay",
    description: "TorrentDay (TD) is a Private site for TV / MOVIES / GENERAL",
    language: "en-US",
    links: &[
        "https://tday.love/",
        "https://torrentday.cool/",
        "https://secure.torrentday.com/",
        "https://classic.torrentday.com/",
        "https://www.torrentday.com/",
        "https://www.torrentday.me/",
        "https://torrentday.it/",
        "https://td.findnemo.net/",
        "https://td.getcrazy.me/",
        "https://td.venom.global/",
        "https://td.workisboring.net/",
        "https://tday.findnemo.net/",
        "https://tday.getcrazy.me/",
        "https://tday.venom.global/",
        "https://tday.workisboring.net/",
    ],
    legacy: &[],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &["native-force-save", "native-add-empty", "rows-left-out", "torrentday-out-of-range"],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Least time between two requests: Prowlarr's default (TorrentDay sets none of its own).
pub const SPACING: Duration = Duration::from_secs(2);

/// What the caps offer.
const PAGE: u32 = 100;

/// The site's categories: its id, the standard category and its name, in Prowlarr's order.
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("25", 2030, "Movies/480p"),
    ("96", 2045, "Movie/4K"),
    ("11", 2050, "Movies/Bluray"),
    ("5", 2050, "Movies/Bluray-Full"),
    ("103", 2030, "Movies/Cam"),
    ("3", 2070, "Movies/DVD-R"),
    ("21", 2030, "Movies/MP4"),
    ("22", 2010, "Movies/Non-English"),
    ("13", 2000, "Movies/Packs"),
    ("44", 2030, "Movies/SD/x264"),
    ("48", 2000, "Movies/x265"),
    ("1", 2030, "Movies/XviD"),
    ("24", 5030, "TV/480p"),
    ("104", 5045, "TV/4K"),
    ("32", 5040, "TV/Bluray"),
    ("31", 5030, "TV/DVD-R"),
    ("33", 5030, "TV/DVD-Rip"),
    ("46", 5030, "TV/Mobile"),
    ("82", 5020, "TV/Non-English"),
    ("14", 5000, "TV/Packs"),
    ("26", 5030, "TV/SD/x264"),
    ("7", 5040, "TV/x264"),
    ("34", 5090, "TV/x265"),
    ("2", 5030, "TV/XviD"),
    ("10", 1010, "Nintendo"),
    ("4", 4050, "PC/Games"),
    ("18", 1080, "PS"),
    ("8", 1020, "PSP"),
    ("9", 1040, "Xbox"),
    ("17", 3010, "Music/Audio"),
    ("27", 3000, "Music/Flac"),
    ("23", 3060, "Music/Non-English"),
    ("41", 3000, "Music/Packs"),
    ("16", 3020, "Music/Video"),
    ("29", 5070, "Anime"),
    ("42", 3030, "Audio Books"),
    ("20", 7000, "Books"),
    ("102", 7060, "Books/Non-English"),
    ("30", 5080, "Documentary"),
    ("95", 5080, "Educational"),
    ("47", 8000, "Fonts"),
    ("43", 4030, "Mac"),
    ("45", 3050, "Podcast"),
    ("28", 4000, "Softwa/Packs"),
    ("12", 4000, "Software"),
    ("19", 6000, "XXX/0Day"),
    ("6", 6000, "XXX/Movies"),
    ("15", 6050, "XXX/Packs"),
];

/// The torrent's minimum ratio and seed time Prowlarr states (72 hours).
const SEED_TIME: u64 = 259_200;

/// What every search asks to be answered with (Prowlarr's, observed `modes-*`).
const ACCEPT: &str = "application/rss+xml, text/rss+xml, application/xml, text/xml";

#[derive(Debug)]
pub struct TorrentDay {
    pub(crate) base: String,
    cookie: String,
    freeleech_only: bool,
    pub(crate) caps: Caps,
}

impl TorrentDay {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> TorrentDay {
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
            ..Caps::default()
        };
        TorrentDay { base, cookie: get("cookie").to_string(), freeleech_only: get("freeLeechOnly") == "true", caps }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        vec![self.cookie.as_str()]
    }

    /// The search's address, or none when the site is not asked (an id or category the caps
    /// lack).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        let (term, imdb) = match q.kind {
            // The term cleaned and its episode (`tv-q-special`, `tv-season`: no `*`).
            SearchType::Tv => (
                format!("{} {}", term::sanitized(q.q.as_deref().unwrap_or("")), crate::avistaz::episode_term(q, false))
                    .trim()
                    .to_string(),
                term::imdb(q),
            ),
            // The term as given, trimmed (`movie-q-special`, `spaces`).
            SearchType::Movie => (q.q.as_deref().unwrap_or("").trim().to_string(), term::imdb(q)),
            _ => (q.q.as_deref().unwrap_or("").trim().to_string(), None),
        };
        // The site's categories in the caps' order, every one when none is asked (`cats-*`).
        let cats: Vec<&str> =
            if q.categories.is_empty() { CATEGORIES.iter().map(|c| c.0).collect() } else { Vec::new() };
        let asked = self.caps.map.tracker_categories(&q.categories);
        let mut url = format!("{}t.json?", self.base);
        for c in cats.iter().copied().chain(asked.iter().map(String::as_str)) {
            url.push_str(c);
            url.push(';');
        }
        if self.freeleech_only {
            url.push_str("free;");
        }
        // The IMDb id and `+` before the term (`movie-imdb`: `q=tt0111161+`).
        url.push_str("q=");
        if let Some(id) = imdb {
            url.push_str(&id);
            url.push('+');
        }
        dredgr_engine::filter::push_url_encoded(&term, &mut url);
        Some(url)
    }

    fn details(&self, t: i64) -> String {
        format!("{}details.php?id={t}", self.base)
    }

    fn download(&self, t: i64) -> String {
        format!("{}download.php/{t}/{t}.torrent", self.base)
    }

    pub(crate) fn search<'a>(&'a self, query: &Query) -> SearchRun<'a> {
        let url = self.search_url(query);
        SearchRun {
            t: self,
            state: if url.is_some() { State::Ask } else { State::Done },
            url,
            hops: 0,
            asked_401: false,
            result: None,
            categories: query.categories.clone(),
        }
    }

    /// A torrent's file, fetched with the cookie (observed `rows`, `cookie-spaces`).
    pub(crate) fn grab(&self, link: &str) -> GrabRun<'_> {
        GrabRun::with_cookie(&self.cookie, link)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ask,
    Wait,
    Done,
}

/// A TorrentDay search in progress: one request, its redirects followed with the cookie
/// (`redirect-page`, `redirect-301`; a stale cookie's `login.php` is then a page that is not
/// JSON: `redirect-login`, `test-fails`); asked again once on a 401, whose second answer is read
/// (`e401`); a 5xx asked three times by the transport, as any search's GET (`e500`, `e503`).
pub struct SearchRun<'a> {
    t: &'a TorrentDay,
    url: Option<String>,
    state: State,
    hops: u32,
    asked_401: bool,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::Ask => {
                self.state = State::Wait;
                let headers = vec![("Accept".into(), ACCEPT.into()), ("Cookie".into(), cookie_header(&self.t.cookie))];
                Step::Request(Request {
                    method: Method::Get,
                    url: self.url.clone().unwrap_or_default(),
                    headers,
                    body: None,
                })
            }
            State::Done => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::Wait => panic!("TorrentDay: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert_eq!(self.state, State::Wait, "TorrentDay: an answer nobody asked for");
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
            401 if !self.asked_401 => {
                self.asked_401 = true;
                self.state = State::Ask;
                return;
            }
            // Any other answer is read, 4xx too (`e403-json`, `e404-json`; HTML fails).
            429 | 500..=599 => Err(SearchError::Status(resp.status)),
            _ => read(self.t, &resp, &self.categories),
        });
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// The answer's releases, in the site's order: the body read as UTF-8 whatever its charset
/// (`latin1`) and as JSON as Newtonsoft reads it ([`relaxed`]: comments and single quotes taken,
/// a byte-order mark or anything after the value not, `bom`, `trailing`, `two-lists`); a list of
/// objects, or an empty object (`object-empty`); anything else fails (`null`, `empty-body`,
/// `string`, `object`, `list-numbers`). Read through [`shape`] into the fields Prowlarr converts.
fn read(t: &TorrentDay, resp: &Response, requested: &[u32]) -> Result<Outcome, SearchError> {
    let body = String::from_utf8_lossy(&resp.body);
    let text = relaxed(&body);
    let doc = shape::from_slice::<List<Obj<Row>>>(text.as_bytes())
        .map_err(|e| SearchError::Response(format!("not the site's JSON: {e}")))?;
    let rows = match doc {
        List::Items(rows) => rows,
        List::Other(o) if o.as_object().is_some_and(|o| o.is_empty()) => Vec::new(),
        List::Other(other) => return Err(SearchError::Response(format!("not a list of torrents: {}", kind(&other)))),
        List::Null => return Err(SearchError::Response("not a list of torrents: null".into())),
    };
    let mut releases = Releases::default();
    releases.reserve(rows.len(), 256);
    let mut tally = Rows::default();
    for row in &rows {
        if let Some(Some((release, peers))) = tally.count(torrent(t, row, requested))? {
            releases.push_with_peers(&release, peers);
        }
    }
    tally.end(releases)
}

/// The fields of a torrent Prowlarr converts, each key's last value.
#[derive(Default)]
struct Row<'a> {
    name: Option<Field<'a>>,
    t: Option<Field<'a>>,
    seeders: Option<Field<'a>>,
    imdb: Option<Field<'a>>,
    factor: Option<Field<'a>>,
    ctime: Option<Field<'a>>,
    c: Option<Field<'a>>,
    size: Option<Field<'a>>,
    files: Option<Field<'a>>,
    completed: Option<Field<'a>>,
    leechers: Option<Field<'a>>,
}

impl<'de> Object<'de> for Row<'de> {
    fn field<A: MapAccess<'de>>(&mut self, key: &str, a: &mut A) -> Result<(), A::Error> {
        let slot = match key {
            "name" => &mut self.name,
            "t" => &mut self.t,
            "seeders" => &mut self.seeders,
            "imdb-id" => &mut self.imdb,
            "download-multiplier" => &mut self.factor,
            "ctime" => &mut self.ctime,
            "c" => &mut self.c,
            "size" => &mut self.size,
            "files" => &mut self.files,
            "completed" => &mut self.completed,
            "leechers" => &mut self.leechers,
            _ => return skip(a),
        };
        *slot = Some(next(a)?);
        Ok(())
    }
}

/// A torrent's release and peers; none when a filter drops it.
fn torrent(t: &TorrentDay, row: &Obj<Row>, requested: &[u32]) -> Result<Option<(Release, Option<u64>)>, SearchError> {
    let row = match row {
        Obj::Is(row) => row,
        Obj::Other(v) => return Err(SearchError::Row(format!("a torrent that is {}", kind(v)))),
    };
    // In Prowlarr's order, each failing as its conversion does (there the search; here the
    // torrent).
    let title = text(row.name.as_ref(), "name")?;
    let id = long(row.t.as_ref(), "t")?;
    let seeders = int(row.seeders.as_ref(), "seeders")?;
    let imdb = text(row.imdb.as_ref(), "imdb-id")?;
    let factor = factor(row.factor.as_ref())?;
    let published = date(long(row.ctime.as_ref(), "ctime")?)?;
    let categories = match &row.c {
        None => return Err(SearchError::Row("a torrent without `c`".into())),
        Some(c) => t.caps.map.release_categories(&token_text(c)),
    };
    let size = long(row.size.as_ref(), "size")?;
    let files = int(row.files.as_ref(), "files")?;
    let grabs = int(row.completed.as_ref(), "completed")?;
    let leechers = int(row.leechers.as_ref(), "leechers")?;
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
        // As the site gives it, below 0 too (Prowlarr's `-1`, `size-neg`).
        size: Some(size),
        // A count below 0 is 0 (EXPLAINED `torrentday-out-of-range`: Prowlarr writes it).
        files: Some(u64::try_from(files).unwrap_or(0)),
        grabs: Some(u64::try_from(grabs).unwrap_or(0)),
        seeders: Some(u64::try_from(seeders).unwrap_or(0)),
        published,
        imdb: imdb.as_deref().and_then(imdb_id),
        download_volume_factor: Some(factor),
        upload_volume_factor: Some(1.0),
        minimum_ratio: Some(1.0),
        minimum_seed_time: Some(SEED_TIME),
        ..Release::default()
    };
    // The sum without .NET's 32-bit overflow (EXPLAINED `torrentday-out-of-range`,
    // `peers-sum`); below 0 is 0.
    Ok(Some((release, Some(u64::try_from(i64::from(seeders) + i64::from(leechers)).unwrap_or(0)))))
}

/// What a JSON value is, for messages.
fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a text",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

/// A number as .NET writes it (`2019`, `1.5`; `11.0` is `11`).
fn number_text(n: &serde_json::Number) -> String {
    match n.as_f64() {
        Some(f) if n.is_f64() && f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", f as i64),
        _ => n.to_string(),
    }
}

/// `(string)row.x` (observed `name-*`, `imdb-number`): a text as it is, a number as .NET writes
/// it, a boolean `True` or `False`; missing or null is none; a list or object fails.
fn text<'a>(v: Option<&'a Field>, field: &str) -> Result<Option<Cow<'a, str>>, SearchError> {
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

/// `row.c.ToString()` (observed `cat-*`): a text as it is, a number as .NET writes it (`11.0` is
/// `11`), null empty; a list or an object its JSON, which names no category.
fn token_text<'a>(v: &'a Field) -> Cow<'a, str> {
    match v {
        Field::Null => Cow::Borrowed(""),
        Field::Text(s) => Cow::Borrowed(s),
        Field::Int(n) => Cow::Owned(n.to_string()),
        Field::Bool(b) => Cow::Borrowed(if *b { "True" } else { "False" }),
        Field::Other(v) => match &**v {
            Value::Number(n) => Cow::Owned(number_text(n)),
            other => Cow::Owned(other.to_string()),
        },
    }
}

/// A whole number as `(long)` or `(int)` converts a value (`Convert.ToInt64`, observed `t-*`,
/// `size-*`, `seeders-*`, `completed-bool`): a number (a fraction rounded half to even), a text
/// as `long.Parse` reads it (spaces around, a sign), `true` 1 and `false` 0; missing, null, an
/// empty text, any other text, a list or an object fail, as does a number out of range.
fn whole(v: Option<&Field>, field: &str, range: fn(i64) -> bool) -> Result<i64, SearchError> {
    let bad = |why: &str| SearchError::Row(format!("`{field}` {why}"));
    let n = match v {
        None => return Err(bad("is missing")),
        Some(Field::Null) => return Err(bad("is null")),
        Some(Field::Bool(b)) => Some(i64::from(*b)),
        Some(Field::Int(n)) => Some(*n),
        Some(Field::Text(s)) => parse_int64(s),
        Some(Field::Other(v)) => match &**v {
            // A float, or a whole number above `i64::MAX` (out of range).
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

fn long(v: Option<&Field>, field: &str) -> Result<i64, SearchError> {
    whole(v, field, |_| true)
}

fn int(v: Option<&Field>, field: &str) -> Result<i32, SearchError> {
    whole(v, field, |n| i32::try_from(n).is_ok()).map(|n| n as i32)
}

/// `(double?)row["download-multiplier"] ?? 1` (observed `factor-*`): missing or null is 1; a
/// number as it is, below 0 and above 1 too; a text as `double.Parse` reads it (`"0.5"`; empty or
/// a word fails); `true` 1, `false` 0.
fn factor(v: Option<&Field>) -> Result<f64, SearchError> {
    let bad = || SearchError::Row("`download-multiplier` is not a number".into());
    match v {
        None | Some(Field::Null) => Ok(1.0),
        Some(Field::Int(n)) => Ok(*n as f64),
        Some(Field::Bool(b)) => Ok(if *b { 1.0 } else { 0.0 }),
        Some(Field::Text(s)) => {
            let t = s.trim_matches(|c: char| matches!(c, ' ' | '\t'..='\r'));
            t.parse::<f64>()
                .ok()
                .filter(|f| {
                    f.is_finite()
                        && t.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'+' | b'e' | b'E'))
                })
                .ok_or_else(bad)
        }
        Some(Field::Other(v)) => v.as_f64().ok_or_else(bad),
    }
}

/// `ctime` as Prowlarr reads it, seconds since 1970 in UTC; one outside .NET's dates (years 1 to
/// 9999) fails the torrent (Prowlarr: the search; `ctime-ms`).
fn date(secs: i64) -> Result<Timestamp, SearchError> {
    if (-62_135_596_800..=253_402_300_799).contains(&secs) {
        Ok(Timestamp(secs))
    } else {
        Err(SearchError::Row(format!("`ctime` {secs} is no date")))
    }
}

/// An IMDb id as Prowlarr reads TorrentDay's (observed `rows`, `imdb-*`): `tt` (lower case
/// only) and digits, or digits alone, within 32 bits and above 0; anything else is none
/// (`TT0111161`, `tt0111161x`, `tt-5`, a link, eleven digits).
pub(crate) fn imdb_id(text: &str) -> Option<u64> {
    let digits = text.strip_prefix("tt").unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<i32>().ok().and_then(|n| u64::try_from(n).ok()).filter(|&n| n > 0)
}

/// JSON as Newtonsoft's reader takes it, made plain for serde (observed `comment`,
/// `single-quotes`): comments (`/* .. */`, `// ..`) outside texts are white space; a text in
/// single quotes is a text. Unchanged when the body has neither.
pub(crate) fn relaxed(text: &str) -> Cow<'_, str> {
    if !text.contains(['\'', '/']) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                out.push('"');
                while let Some(c) = chars.next() {
                    out.push(c);
                    match c {
                        '\\' => {
                            if let Some(e) = chars.next() {
                                out.push(e);
                            }
                        }
                        '"' => break,
                        _ => {}
                    }
                }
            }
            '\'' => {
                out.push('"');
                while let Some(c) = chars.next() {
                    match c {
                        '\\' => match chars.next() {
                            Some('\'') => out.push('\''),
                            Some(e) => {
                                out.push('\\');
                                out.push(e);
                            }
                            None => {}
                        },
                        '"' => out.push_str("\\\""),
                        '\'' => {
                            out.push('"');
                            break;
                        }
                        c => out.push(c),
                    }
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
                out.push(' ');
            }
            '/' if chars.peek() == Some(&'/') => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
                out.push('\n');
            }
            c => out.push(c),
        }
    }
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn td(settings: &[(&str, &str)]) -> TorrentDay {
        let mut all = vec![("cookie", "uid=1; pass=p")];
        all.extend_from_slice(settings);
        TorrentDay::new("https://td.example/".into(), |k| all.iter().find(|(n, _)| *n == k).map_or("", |(_, v)| v))
    }

    fn q(kind: SearchType, term: Option<&str>) -> Query {
        Query { kind, q: term.map(str::to_string), ..Query::default() }
    }

    const ALL: &str = "25;96;11;5;103;3;21;22;13;44;48;1;24;104;32;31;33;46;82;14;26;7;34;2;10;4;18;8;9;17;27;23;41;16;29;42;20;102;30;95;47;43;45;28;12;19;6;15;";

    /// The searches Prowlarr sent (golden `native/torrentday.json`, `modes-*`, `cats-*`,
    /// `freeleech`).
    #[test]
    fn searches_are_prowlarrs() {
        let t = td(&[]);
        let url = |q: &Query| {
            t.search_url(q).map(|u| u.trim_start_matches("https://td.example/t.json?").replacen(ALL, "ALL;", 1))
        };
        assert_eq!(url(&q(SearchType::Search, None)).as_deref(), Some("ALL;q="));
        assert_eq!(
            url(&q(SearchType::Search, Some("  lead  and   trail  "))).as_deref(),
            Some("ALL;q=lead++and+++trail")
        );
        assert_eq!(
            url(&q(SearchType::Movie, Some("Some Film: The Return (2019)"))).as_deref(),
            Some("ALL;q=Some+Film%3A+The+Return+(2019)")
        );
        assert_eq!(
            url(&q(SearchType::Tv, Some("Café & co: +1 \"quoted\""))).as_deref(),
            Some("ALL;q=Caf%C3%A9++co+%2B1+quoted")
        );
        let imdb = Query { imdbid: Some("111161".into()), ..q(SearchType::Movie, None) };
        assert_eq!(url(&imdb).as_deref(), Some("ALL;q=tt0111161+"));
        let tv = Query {
            imdbid: Some("tt0320037".into()),
            season: Some("1".into()),
            ep: Some("2".into()),
            ..q(SearchType::Tv, None)
        };
        assert_eq!(url(&tv).as_deref(), Some("ALL;q=tt0320037+S01E02"));
        let season = Query { season: Some("3".into()), ..q(SearchType::Tv, None) };
        assert_eq!(url(&season).as_deref(), Some("ALL;q=S03"));
        let music = Query { imdbid: Some("tt0111161".into()), ..q(SearchType::Music, Some("x")) };
        assert_eq!(url(&music), None);
        let cats = Query { categories: vec![5040, 2050, 2030], ..q(SearchType::Search, None) };
        assert_eq!(url(&cats).as_deref(), Some("25;11;5;103;21;44;1;32;7;q="));
        let free = td(&[("freeLeechOnly", "true")]);
        let cats = Query { categories: vec![2000], ..q(SearchType::Search, Some("film")) };
        assert_eq!(
            free.search_url(&cats).as_deref(),
            Some("https://td.example/t.json?25;96;11;5;103;3;21;22;13;44;48;1;free;q=film")
        );
        assert_eq!(t.search_url(&Query { tmdbid: Some("278".into()), ..q(SearchType::Movie, Some("x")) }), None);
    }

    fn json(body: &str) -> Response {
        Response {
            status: 200,
            headers: vec![("content-type".into(), "application/json".into())],
            body: body.as_bytes().to_vec(),
        }
    }

    fn rows(body: &str) -> Result<Vec<Release>, SearchError> {
        read(&td(&[]), &json(body), &[]).map(|r| r.releases.iter().map(|r| r.to_owned()).collect())
    }

    const ROW: &str = r#"{"t": 3203, "name": "Some Film 2019", "c": 11, "size": 1024, "files": 12, "completed": 140, "seeders": 25, "leechers": 4, "ctime": 1794313296, "imdb-id": "tt0111161", "download-multiplier": 0.5}"#;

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

    /// Rows (observed `rows` and the variant groups).
    #[test]
    fn rows_are_read_as_prowlarr_reads_them() {
        let r = rows(&format!("[{ROW}]")).expect("read");
        assert_eq!(r.len(), 1);
        let x = &r[0];
        assert_eq!(
            (x.title.as_str(), x.guid.as_deref(), x.download.as_deref()),
            (
                "Some Film 2019",
                Some("https://td.example/details.php?id=3203"),
                Some("https://td.example/download.php/3203/3203.torrent")
            )
        );
        assert_eq!(
            (x.categories.as_slice(), x.size, x.files, x.grabs, x.seeders, x.imdb),
            (&[2050, 100_011][..], Some(1024), Some(12), Some(140), Some(25), Some(111_161))
        );
        assert_eq!(
            (x.download_volume_factor, x.upload_volume_factor, x.minimum_seed_time, x.published),
            (Some(0.5), Some(1.0), Some(259_200), Timestamp(1_794_313_296))
        );
        let one = |change: &str| rows(&with(change)).map(|r| r.into_iter().next());
        assert_eq!(one(r#"{"name": 2019}"#).expect("read").map(|r| r.title), Some("2019".into()));
        assert_eq!(one(r#"{"name": 1.50}"#).expect("read").map(|r| r.title), Some("1.5".into()));
        assert_eq!(one(r#"{"name": true}"#).expect("read").map(|r| r.title), Some("True".into()));
        for gone in [
            r#"{"name": null}"#,
            r#"{"name": "<gone>"}"#,
            r#"{"name": " "}"#,
            r#"{"c": null}"#,
            r#"{"c": 999}"#,
            r#"{"c": [11]}"#,
        ] {
            assert_eq!(one(gone).expect("read").map(|r| r.title), None, "{gone}");
        }
        assert_eq!(
            one(r#"{"t": 3203.5}"#).expect("read").and_then(|r| r.guid),
            Some("https://td.example/details.php?id=3204".into())
        );
        assert_eq!(
            one(r#"{"t": " 3203 ", "c": "11", "files": "12"}"#).expect("read").map(|r| (r.files, r.categories)),
            Some((Some(12), vec![2050, 100_011]))
        );
        assert_eq!(
            one(r#"{"c": 11.0, "size": 1024.5, "completed": true}"#).expect("read").map(|r| (
                r.size,
                r.grabs,
                r.categories
            )),
            Some((Some(1024), Some(1), vec![2050, 100_011]))
        );
        assert_eq!(
            one(r#"{"ctime": 1794313296.6}"#).expect("read").map(|r| r.published),
            Some(Timestamp(1_794_313_297))
        );
        for (change, factor) in [
            (r#"{"download-multiplier": "<gone>"}"#, 1.0),
            (r#"{"download-multiplier": null}"#, 1.0),
            (r#"{"download-multiplier": "0.5"}"#, 0.5),
            (r#"{"download-multiplier": false}"#, 0.0),
            (r#"{"download-multiplier": -1}"#, -1.0),
        ] {
            assert_eq!(one(change).expect("read").and_then(|r| r.download_volume_factor), Some(factor), "{change}");
        }
        for fails in [
            r#"{"t": "abc"}"#,
            r#"{"t": "<gone>"}"#,
            r#"{"c": "<gone>"}"#,
            r#"{"size": null}"#,
            r#"{"files": 3000000000}"#,
            r#"{"seeders": ""}"#,
            r#"{"ctime": 1794313296000}"#,
            r#"{"download-multiplier": ""}"#,
            r#"{"download-multiplier": "free"}"#,
            r#"{"name": {"x": 1}}"#,
        ] {
            assert!(one(fails).is_err(), "{fails}");
        }
    }

    /// IMDb ids (observed `rows`, `imdb-*`).
    #[test]
    fn imdb_ids_are_read_as_prowlarr_reads_them() {
        for (text, id) in [
            ("tt0111161", Some(111_161)),
            ("0111161", Some(111_161)),
            ("111161", Some(111_161)),
            ("tt1", Some(1)),
            ("", None),
            ("TT0111161", None),
            ("tt0111161x", None),
            ("tt-5", None),
            ("tt12345678901", None),
            ("https://www.imdb.com/title/tt0111161/", None),
            ("tt0000000", None),
        ] {
            assert_eq!(imdb_id(text), id, "{text:?}");
        }
    }

    /// Answers (observed `object*`, `list-*`, `null`, `string`, `comment`, `single-quotes`,
    /// `bom`, `trailing`).
    #[test]
    fn answers_are_read_as_newtonsoft_reads_them() {
        assert_eq!(rows("{}").map(|r| r.len()), Ok(0));
        assert_eq!(rows("[]").map(|r| r.len()), Ok(0));
        assert_eq!(rows(&format!("/* x */[{ROW}] // y")).map(|r| r.len()), Ok(1));
        let single = rows("[{'t': 3203, 'name': 'It\\'s \"a\" Film', 'c': 11, 'size': 1, 'files': 1, 'completed': 1, 'seeders': 1, 'leechers': 1, 'ctime': 1}]").expect("read");
        assert_eq!(single[0].title, "It's \"a\" Film");
        for fails in ["", "null", "\"x\"", "{\"error\": \"x\"}", "[1]", "[null]", "[[1]]", "\u{feff}[]", "[] x", "[][]"]
        {
            assert!(rows(fails).is_err(), "{fails:?}");
        }
        assert_eq!(relaxed("[\"a/b\", \"it's\"]"), "[\"a/b\", \"it's\"]");
    }

    /// A key given twice keeps its last value (an earlier bad one fails nothing), an escaped key
    /// is its text, and each failure names the value's kind.
    #[test]
    fn keys_twice_escaped_keys_and_failures() {
        let row = ROW.trim_end_matches('}');
        let twice =
            rows(&format!("[{{\"name\": [1], \"t\": \"x\", {}, \"name\": \"Last\"}}]", &row[1..])).expect("read");
        assert_eq!(
            (twice[0].title.as_str(), twice[0].guid.as_deref()),
            ("Last", Some("https://td.example/details.php?id=3203"))
        );
        let escaped = rows(&format!("[{row}, \"n\\u0061me\": \"Escaped\"}}]")).expect("read");
        assert_eq!(escaped[0].title, "Escaped");
        let fails = |body: &str| rows(body).expect_err(body);
        let response = |m: &str| SearchError::Response(m.into());
        assert_eq!(fails("{\"a\": 1}"), response("not a list of torrents: an object"));
        assert_eq!(fails("null"), response("not a list of torrents: null"));
        assert_eq!(fails("[1]"), SearchError::Row("a torrent that is a number".into()));
        assert_eq!(fails("[[], {}]"), SearchError::Row("a torrent that is a list".into()));
        assert!(
            matches!(fails("[1,"), SearchError::Response(m) if m == "not the site's JSON: EOF while parsing a value at line 1 column 3")
        );
        for (change, why) in [
            (r#"{"name": {"x": 1}}"#, "`name` is an object, not a text"),
            (r#"{"imdb-id": [1]}"#, "`imdb-id` is a list, not a text"),
            (r#"{"t": 1e30}"#, "`t` is not a whole number in range"),
            (r#"{"size": 18446744073709551615}"#, "`size` is not a whole number in range"),
            (r#"{"size": [1]}"#, "`size` is a list"),
            (r#"{"seeders": 2147483648}"#, "`seeders` is not a whole number in range"),
            (r#"{"ctime": null}"#, "`ctime` is null"),
            (r#"{"download-multiplier": {}}"#, "`download-multiplier` is not a number"),
        ] {
            assert_eq!(fails(&with(change)), SearchError::Row(why.into()), "{change}");
        }
        assert_eq!(
            rows(&with(
                r#"{"seeders": -2147483648, "leechers": -1, "download-multiplier": 2, "size": -9223372036854775808}"#
            ))
            .expect("read")[0]
                .size,
            Some(i64::MIN)
        );
    }
}
