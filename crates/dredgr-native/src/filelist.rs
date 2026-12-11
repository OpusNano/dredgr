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
    use super::*;

    #[test]
    fn rows_that_are_not_objects_are_counted_unread() {
        let torrent = r#"{"id":2,"name":"Some Film 2","imdb":"tt0111161","freeleech":0,"doubleup":0,"upload_date":"2026-11-10 12:34:56","download_link":"x","size":10,"internal":0,"moderated":1,"category":"Movies HD","seeders":25,"leechers":4,"times_completed":140,"comments":3,"files":12,"small_description":"Drama"}"#;
        let t = FileList::new("https://fl.test/".into(), |n| if n == "username" { "u" } else { "k" });
        let response = Response {
            status: 200,
            headers: vec![("content-type".into(), "application/json".into())],
            body: format!("[null,{torrent},7]").into_bytes(),
        };
        let read = read(&t, &response, &[], None).expect("read");
        assert_eq!((read.releases.len(), read.unread.map(|u| u.rows)), (1, Some(2)));
    }
}
