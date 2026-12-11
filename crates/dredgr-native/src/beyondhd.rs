//! BeyondHD, whose protocol Prowlarr 2.7.0.5723's `Indexers/Definitions/BeyondHD.cs`
//! speaks (read as data, the custom-code rule); no API documentation could be read without an
//! account. Checked against Prowlarr in the mock: goldens `native/beyondhd.json` and
//! `beyondhd-clock.json` (`cargo xt compare native beyondhd`), replayed by
//! `compare_native::replay`.
//!
//! - No login: every search is `POST <base>api/torrents/<api key>`, a JSON body indented as
//!   Prowlarr's writer does with `action`, the RSS key, the settings' filters (`freeleech`,
//!   `limited`, `refund`, `rewind`, `types`), one id (IMDb, else TMDb as `movie/<id>`), the term,
//!   the site's categories and `page`.
//! - Answer: `{"status_code": 1, "results": [torrents]}` read strictly (System.Text.Json: a number
//!   is not a text, a text not a number); "Invalid API Key" anywhere is a refused key; a
//!   `status_code` of 0 (or none) fails the search with the site's `status_message`.
//! - Rows: newest first; releases whose title lacks the term's words are dropped
//!   ([`term::Words`]); categories by the site's name of them; the factors from freeleech,
//!   limited and the promotions; files at the torrent's `download_url`, fetched as linked.

use std::fmt;
use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::date::{Clock, FixedZone, Timestamp};
use dredgr_engine::definition::Privacy;
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases, tags};
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};
use serde::de::{Deserializer, IgnoredAny, MapAccess, Visitor};

use crate::btn::push_json_string;
use crate::strict::{List, Row, Strict, Wrong, key};
use crate::{Rows, Setting, SettingKind, Spec, multi_values, term};

/// The release types the site filters by: Prowlarr's option values (its enum's numbers) and the
/// labels sent.
const TYPES: &[(&str, &str)] = &[
    ("0", "UHD 100"),
    ("1", "UHD 66"),
    ("2", "UHD 50"),
    ("3", "UHD Remux"),
    ("4", "BD 50"),
    ("5", "BD 25"),
    ("6", "BD Remux"),
    ("7", "2160p"),
    ("8", "1080p"),
    ("9", "1080i"),
    ("10", "720p"),
    ("11", "576p"),
    ("12", "540p"),
    ("13", "DVD 9"),
    ("14", "DVD 5"),
    ("15", "DVD Remux"),
    ("16", "480p"),
    ("17", "Other"),
];

const SETTINGS: &[Setting] = &[
    Setting {
        name: "apiKey",
        label: "API Key",
        kind: SettingKind::Password,
        help: "The API key of your BeyondHD account (My Security, API Key)",
        required: true,
        default: "",
    },
    Setting {
        name: "rssKey",
        label: "RSS Key",
        kind: SettingKind::Password,
        help: "The RSS key of your BeyondHD account (My Security, RSS Key)",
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
        name: "limitedOnly",
        label: "Limited Only",
        kind: SettingKind::Checkbox,
        help: "Search freeleech releases of limited time only",
        required: false,
        default: "false",
    },
    Setting {
        name: "refundOnly",
        label: "Refund Only",
        kind: SettingKind::Checkbox,
        help: "Search refund releases only",
        required: false,
        default: "false",
    },
    Setting {
        name: "rewindOnly",
        label: "Rewind Only",
        kind: SettingKind::Checkbox,
        help: "Search rewind releases only",
        required: false,
        default: "false",
    },
    Setting {
        name: "searchTypes",
        label: "Search Types",
        kind: SettingKind::MultiSelect(TYPES),
        help: "Only releases of these types; none chosen: all",
        required: false,
        default: "",
    },
];

pub const SPEC: Spec = Spec {
    id: "beyondhd",
    name: "BeyondHD",
    implementation: "BeyondHD",
    description: "BeyondHD (BHD) is a Private Torrent Tracker for HD MOVIES / TV",
    language: "en-US",
    links: &["https://beyond-hd.me/"],
    legacy: &[],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &["native-force-save", "native-add-empty", "rows-left-out", "beyondhd-negative-count"],
    pages: true,
    // Prowlarr's validator (observed `add-key-short`, `add-rss-long`, `add-key-wide`: .NET's
    // length, UTF-16 units).
    lengths: &[("apiKey", &[32]), ("rssKey", &[32])],
    query_limit: None,
};

/// Least time between two requests: Prowlarr's default (BeyondHD sets none of its own).
pub const SPACING: Duration = Duration::from_secs(2);

/// What the caps offer: the site's page.
const PAGE: u32 = 100;

/// The site's categories: its id, the standard category and the name its rows give.
const CATEGORIES: &[(&str, u32, &str)] = &[("1", 2000, "Movies"), ("2", 5000, "TV")];

/// Times a search is asked when the site answers 5xx (observed `e500`, `e503`).
const ASKS_5XX: u32 = 3;

/// The torrent's seed time Prowlarr states (120 hours, as its code says; 48 in fact).
const SEED_TIME: u64 = 172_800;

#[derive(Debug)]
pub struct BeyondHd {
    pub(crate) base: String,
    api_key: String,
    rss_key: String,
    freeleech_only: bool,
    limited_only: bool,
    refund_only: bool,
    rewind_only: bool,
    /// The type labels sent, without repeats, in the settings' order (observed `filters`).
    types: Vec<&'static str>,
    pub(crate) caps: Caps,
}

impl BeyondHd {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> BeyondHd {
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
            movie: Mode { params: vec!["q", "imdbid", "tmdbid"] },
            map: CategoryMap { mappings },
            tags: vec![
                ("internal", "Uploader is an internal release group"),
                ("exclusive", "An exclusive release that must not be uploaded anywhere else"),
            ],
            ..Caps::default()
        };
        let mut types: Vec<&'static str> = Vec::new();
        for v in multi_values(get("searchTypes")) {
            if let Some((_, label)) = TYPES.iter().find(|(o, _)| *o == v)
                && !types.contains(label)
            {
                types.push(label);
            }
        }
        BeyondHd {
            base,
            api_key: get("apiKey").to_string(),
            rss_key: get("rssKey").to_string(),
            freeleech_only: get("freeleechOnly") == "true",
            limited_only: get("limitedOnly") == "true",
            refund_only: get("refundOnly") == "true",
            rewind_only: get("rewindOnly") == "true",
            types,
            caps,
        }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        vec![self.api_key.as_str(), self.rss_key.as_str()]
    }

    /// The search's address: the API key in the path as given, escaped, the end trimmed (observed
    /// `creds-spaces`: a leading space `%20`, a trailing one gone; `add-key-wide`: UTF-8 escaped).
    fn url(&self) -> String {
        let mut url = format!("{}api/torrents/", self.base);
        for b in self.api_key.trim_end().bytes() {
            if b.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@".contains(&b) {
                url.push(b as char);
            } else {
                url.push_str(&format!("%{b:02X}"));
            }
        }
        url
    }

    /// The search's body as Prowlarr's writer indents it, or none when the site is not asked
    /// (observed `modes-d`, `cats-*`: an id or category the caps lack).
    pub fn body(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        let words = term::sanitized(q.q.as_deref().unwrap_or(""));
        let mut imdb: Option<String> = None;
        let mut tmdb: Option<u64> = None;
        let search = match q.kind {
            SearchType::Search | SearchType::Music | SearchType::Book => words,
            SearchType::Movie => {
                imdb = term::imdb(q);
                tmdb = term::number(q.tmdbid.as_deref());
                words
            }
            SearchType::Tv => {
                imdb = term::imdb(q);
                let season = q.season.as_deref().and_then(|s| s.trim().parse::<i32>().ok()).filter(|&s| s > 0);
                let ep = q.ep.as_deref().filter(|e| !e.trim().is_empty());
                // A daily show: the term and the date (`tv-daily`, `tv-daily-blank`); else the term
                // and its episode (`tv-season-ep`, `tv-daily-bad`).
                match season.zip(ep).and_then(|(s, e)| crate::btn::daily(s, e).map(|(m, d)| (s, m, d))) {
                    Some((y, m, d)) => format!("{words} {y:04}-{m:02}-{d:02}"),
                    None => format!("{words} {}", crate::avistaz::episode_term(q, false)),
                }
            }
        };
        let mut out = String::with_capacity(200);
        let field = |out: &mut String, name: &str| {
            out.push_str(if out.len() == 1 { "\n  \"" } else { ",\n  \"" });
            out.push_str(name);
            out.push_str("\": ");
        };
        out.push('{');
        field(&mut out, "action");
        out.push_str("\"search\"");
        field(&mut out, "rsskey");
        push_json_string(&mut out, &self.rss_key);
        for (on, name) in [
            (self.freeleech_only, "freeleech"),
            (self.limited_only, "limited"),
            (self.refund_only, "refund"),
            (self.rewind_only, "rewind"),
        ] {
            if on {
                field(&mut out, name);
                out.push('1');
            }
        }
        // The IMDb id wins (observed `movie-ids`).
        if let Some(id) = imdb {
            field(&mut out, "imdb_id");
            push_json_string(&mut out, &id);
        } else if let Some(id) = tmdb {
            field(&mut out, "tmdb_id");
            push_json_string(&mut out, &format!("movie/{id}"));
        }
        let search = search.trim();
        if !search.is_empty() {
            field(&mut out, "search");
            push_json_string(&mut out, search);
        }
        let list = |out: &mut String, items: &mut dyn Iterator<Item = String>| {
            out.push('[');
            for (i, item) in items.enumerate() {
                out.push_str(if i == 0 { "\n    " } else { ",\n    " });
                out.push_str(&item);
            }
            out.push_str("\n  ]");
        };
        if !q.categories.is_empty() {
            field(&mut out, "categories");
            list(&mut out, &mut self.caps.map.tracker_categories(&q.categories).into_iter());
        }
        if !self.types.is_empty() {
            field(&mut out, "types");
            list(
                &mut out,
                &mut self.types.iter().map(|t| {
                    let mut s = String::new();
                    push_json_string(&mut s, t);
                    s
                }),
            );
        }
        // The page the offset falls in, counted from 1 (`paging`: 40 of 20 is page 3).
        if let (Some(limit), Some(offset)) = (q.limit.filter(|&l| l > 0), q.offset.filter(|&o| o > 0)) {
            field(&mut out, "page");
            out.push_str(&(offset / limit + 1).to_string());
        }
        out.push_str("\n}");
        Some(out)
    }

    pub(crate) fn search<'a>(&'a self, query: &Query) -> SearchRun<'a> {
        let body = self.body(query);
        SearchRun {
            t: self,
            state: if body.is_some() { State::Ask } else { State::Done },
            body,
            result: None,
            categories: query.categories.clone(),
            words: term::Words::of(query),
            asked: 0,
            retried_401: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ask,
    Wait,
    Done,
}

/// A BeyondHD search in progress: one request, asked again on a 401 and a 5xx.
pub struct SearchRun<'a> {
    t: &'a BeyondHd,
    body: Option<String>,
    state: State,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
    words: Option<term::Words>,
    /// Times the request was asked.
    asked: u32,
    retried_401: bool,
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
                Step::Request(Request { method: Method::Post, url: self.t.url(), headers, body: self.body.clone() })
            }
            State::Done => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::Wait => panic!("BeyondHD: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert_eq!(self.state, State::Wait, "BeyondHD: an answer nobody asked for");
        self.state = State::Done;
        self.result = Some(match resp.status {
            200 => read(self.t, &resp, &self.categories, self.words.as_ref()),
            // Asked once more, as Prowlarr does (observed `e401`).
            401 if !self.retried_401 => {
                self.retried_401 = true;
                self.state = State::Ask;
                return;
            }
            500..=599 if self.asked < ASKS_5XX => {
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

/// The answer's releases, newest first (rows of one date in the site's order; observed `rows`).
fn read(t: &BeyondHd, resp: &Response, requested: &[u32], words: Option<&term::Words>) -> Result<Outcome, SearchError> {
    // Prowlarr's `Contains` checks, without case: HTML refused, then anything not naming JSON
    // (observed `html`, `text-plain`; `charset`, `json-suffix` read).
    let content_type = resp.header("content-type").unwrap_or("");
    if crate::names_type(content_type, "text/html") {
        let why = if contains_ignore_case(&resp.body, b"site maintenance") {
            "Site is under maintenance."
        } else {
            "Site is likely blocked or unavailable."
        };
        return Err(SearchError::Response(format!("Indexer responded with HTML content. {why}")));
    }
    if !crate::names_json(content_type) {
        return Err(SearchError::Response(format!(
            "Unexpected response header {content_type} from indexer request, expected application/json"
        )));
    }
    // Anywhere in the answer, any case (observed `invalid-key`, `invalid-key-case`).
    if contains_ignore_case(&resp.body, b"invalid api key") {
        return Err(SearchError::Response("API Key invalid or not authorized".into()));
    }
    let answer: Answer =
        serde_json::from_slice(&resp.body).map_err(|e| SearchError::Response(format!("not the API's JSON: {e}")))?;
    // No status is 0 (observed `status-missing`, `keys-camel`).
    if answer.status == 0 {
        return Err(SearchError::Response(format!("Indexer Error: {}", answer.message.unwrap_or_default())));
    }
    let Some(torrents) = answer.results else {
        return Err(SearchError::Response("the API's answer has no list of results".into()));
    };
    let utc = FixedZone(0);
    // `DateTime.Parse` with `AssumeUniversal`: a date without an offset is UTC (observed
    // `rows`, `created-t`, `created-date`); the clock's day is never used (a date has its year).
    let clock = Clock { now: Timestamp(0), zone: &utc };
    let mut out: Vec<(Release, Option<u64>)> = Vec::with_capacity(torrents.len());
    let mut categories = Vec::new();
    let mut rows = Rows::default();
    for r in torrents {
        if let Some(Some(read)) = rows.count(torrent(t, r, requested, words, &clock, &mut categories))? {
            out.push(read);
        }
    }
    out.sort_by_key(|(r, _)| std::cmp::Reverse(r.published));
    let mut releases = Releases::default();
    releases.reserve(out.len(), 256);
    for (r, peers) in &out {
        releases.push_with_peers(r, *peers);
    }
    rows.end(releases)
}

/// A torrent's release and peers; none when a filter drops it. A torrent with a value of the wrong
/// kind fails ([`SearchError::Row`]) before the filters, so it counts as left out.
fn torrent(
    t: &BeyondHd,
    r: Result<Torrent, String>,
    requested: &[u32],
    words: Option<&term::Words>,
    clock: &Clock<'_>,
    categories: &mut Vec<u32>,
) -> Result<Option<(Release, Option<u64>)>, SearchError> {
    let r = r.map_err(SearchError::Row)?;
    // Only freeleech or limited, when asked (`freeleech`, `limited`).
    if (t.freeleech_only && !r.freeleech) || (t.limited_only && !r.limited) {
        return Ok(None);
    }
    let created = r.created.as_deref().ok_or_else(|| SearchError::Row("a torrent without its date".into()))?;
    let published = term::date(created, clock)
        .ok_or_else(|| SearchError::Row(format!("a torrent's date {created:?} is not a date")))?;
    categories.clear();
    if let Some(c) = &r.category {
        t.caps.map.add_desc_categories(c, categories, 0);
    }
    // Dropped (observed `name-null`, `name-blank`, `category-other`, `cats-a`): no title, a
    // category the site's map lacks, none of the categories asked for, a title without the
    // term's words (`filter-*`).
    let Some(title) = r.name.filter(|n| !n.trim().is_empty()) else { return Ok(None) };
    if categories.is_empty()
        || !dredgr_engine::categories::wanted(categories, requested)
        || words.is_some_and(|w| !w.kept(&title))
    {
        return Ok(None);
    }
    let mut flags = 0;
    if r.internal {
        flags |= tags::INTERNAL;
    }
    if r.exclusive {
        flags |= tags::EXCLUSIVE;
    }
    let download_factor = if r.freeleech || r.limited {
        0.0
    } else if r.promo75 {
        0.25
    } else if r.promo50 {
        0.5
    } else if r.promo25 {
        0.75
    } else {
        1.0
    };
    // Each name between commas, trimmed, empty ones dropped (`rows`, `audios-spaces`).
    let names = |text: Option<String>| -> Option<String> {
        let list: Vec<&str> = text.as_deref()?.split(',').map(str::trim).filter(|n| !n.is_empty()).collect();
        (!list.is_empty()).then(|| list.join("\n"))
    };
    // The second part of `movie/<id>`, coerced (`tmdb-partial`: `12x` is 12; `tmdb-bare`:
    // `278` alone is none).
    let tmdb = r.tmdb.as_deref().and_then(|t| t.split('/').nth(1)).and_then(|id| term::number(Some(id)));
    let release = Release {
        title,
        guid: r.url.clone(),
        details: r.url,
        download: r.download,
        infohash: r.hash,
        categories: categories.to_vec(),
        size: Some(r.size),
        // A negative count is written 0 (EXPLAINED `beyondhd-negative-count`); the peers are
        // the sum as the site gives it.
        grabs: Some(u64::try_from(r.grabs).unwrap_or(0)),
        seeders: Some(u64::try_from(r.seeders).unwrap_or(0)),
        published,
        download_volume_factor: Some(download_factor),
        upload_volume_factor: Some(1.0),
        minimum_ratio: Some(1.0),
        minimum_seed_time: Some(SEED_TIME),
        languages: names(r.audios),
        subs: names(r.subtitles),
        imdb: r.imdb.as_deref().and_then(imdb_id),
        tmdb,
        tags: flags,
        ..Release::default()
    };
    Ok(Some((release, Some(u64::try_from(i64::from(r.seeders) + i64::from(r.leechers)).unwrap_or(0)))))
}

/// An IMDb id as Prowlarr reads a site's: `tt` (assumed: either case) and digits only, above 0
/// (observed `imdb-bare`: digits alone; `imdb-suffix`, `imdb-text`: none).
fn imdb_id(text: &str) -> Option<u64> {
    let t = text.trim();
    let digits = t.strip_prefix("tt").or_else(|| t.strip_prefix("TT")).unwrap_or(t);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u64>().ok().filter(|&n| n > 0 && n <= i32::MAX as u64)
}

fn contains_ignore_case(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w.eq_ignore_ascii_case(needle))
}

/// The answer: its status (0 when missing), message and torrents (none unless a list).
struct Answer {
    status: i32,
    message: Option<String>,
    results: Option<Vec<Result<Torrent, String>>>,
}

/// A torrent's fields as Prowlarr's class holds them; a missing value is the type's default.
#[derive(Default)]
struct Torrent {
    name: Option<String>,
    hash: Option<String>,
    category: Option<String>,
    size: i64,
    grabs: i32,
    seeders: i32,
    leechers: i32,
    audios: Option<String>,
    subtitles: Option<String>,
    created: Option<String>,
    download: Option<String>,
    url: Option<String>,
    imdb: Option<String>,
    tmdb: Option<String>,
    freeleech: bool,
    promo25: bool,
    promo50: bool,
    promo75: bool,
    limited: bool,
    exclusive: bool,
    internal: bool,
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
                let mut answer = Answer { status: 0, message: None, results: None };
                while let Some(k) = key(&mut a)? {
                    match k.as_str() {
                        // A number only (`status-text`, `status-null`, `status-bool`).
                        "status_code" => answer.status = a.next_value::<Strict>()?.int32(&k)?,
                        "status_message" => answer.message = a.next_value::<Strict>()?.text(&k)?,
                        "results" => answer.results = a.next_value::<Option<List<Torrent>>>()?.map(|r| r.0),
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

/// `results`: a list of torrents, each read apart (a torrent of the wrong kind left out); anything
/// else fails (observed `results-object`).
impl Row for Torrent {
    const WHAT: &'static str = "a torrent";
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A, w: &mut Wrong) -> Result<(), A::Error> {
        let t = self;
        // Every field of Prowlarr's class, `type` too: a value it cannot convert leaves the
        // torrent out (Prowlarr: fails the search, `type-number`).
        match k {
            "name" => t.name = w.take(a.next_value::<Strict>()?.text(k)),
            "info_hash" => t.hash = w.take(a.next_value::<Strict>()?.text(k)),
            "category" => t.category = w.take(a.next_value::<Strict>()?.text(k)),
            "type" => {
                w.take(a.next_value::<Strict>()?.text(k));
            }
            "audios" => t.audios = w.take(a.next_value::<Strict>()?.text(k)),
            "subtitles" => t.subtitles = w.take(a.next_value::<Strict>()?.text(k)),
            "created_at" => t.created = w.take(a.next_value::<Strict>()?.text(k)),
            "download_url" => t.download = w.take(a.next_value::<Strict>()?.text(k)),
            "url" => t.url = w.take(a.next_value::<Strict>()?.text(k)),
            "imdb_id" => t.imdb = w.take(a.next_value::<Strict>()?.text(k)),
            "tmdb_id" => t.tmdb = w.take(a.next_value::<Strict>()?.text(k)),
            "size" => t.size = w.take(a.next_value::<Strict>()?.int64(k)),
            "times_completed" => t.grabs = w.take(a.next_value::<Strict>()?.int32(k)),
            "seeders" => t.seeders = w.take(a.next_value::<Strict>()?.int32(k)),
            "leechers" => t.leechers = w.take(a.next_value::<Strict>()?.int32(k)),
            "freeleech" => t.freeleech = w.take(a.next_value::<Strict>()?.boolean(k)),
            "promo25" => t.promo25 = w.take(a.next_value::<Strict>()?.boolean(k)),
            "promo50" => t.promo50 = w.take(a.next_value::<Strict>()?.boolean(k)),
            "promo75" => t.promo75 = w.take(a.next_value::<Strict>()?.boolean(k)),
            "limited" => t.limited = w.take(a.next_value::<Strict>()?.boolean(k)),
            "exclusive" => t.exclusive = w.take(a.next_value::<Strict>()?.boolean(k)),
            "internal" => t.internal = w.take(a.next_value::<Strict>()?.boolean(k)),
            _ => {
                a.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}
