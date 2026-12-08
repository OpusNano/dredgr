//! AnimeBytes, whose protocol Prowlarr 2.7.0.5723's `Indexers/Definitions/AnimeBytes.cs`
//! speaks (read as data, the custom-code rule); no API page of the site could be read without an
//! account. Checked against Prowlarr in the mock: goldens `native/animebytes.json` and
//! `animebytes-clock.json` (`cargo xt compare native animebytes`), replayed by
//! `compare_native::replay`.
//!
//! - No login: every search is `GET <base>scrape.php?username=..&torrent_pass=..&sort=grouptime&
//!   way=desc&type=anime|music&searchstr=..&limit=50|20` with the year, a music search's artist
//!   and album, the site's categories (`anime[tv_series]=1`), `freeleech=1` and `hentai=0` after.
//! - An answer is kept for 3 minutes ([`KEEP_S`]): the same address with the same settings is
//!   answered from it meanwhile, by every indexer, as Prowlarr's per-implementation cache does
//!   (observed `kept`, `test-fails`: the add's test answers the next RSS search and test).
//! - Answer: a JSON object read as System.Text.Json reads it into Prowlarr's classes
//!   ([`Answer`]); `Error` fails the search, `Matches` 0 is no releases. A group or torrent with
//!   a value of the wrong kind is left out (a group with each of its torrents), the rest read
//!   (Prowlarr fails the search).
//! - Releases: a group's names (its series name, else its full name decoded; the Japanese,
//!   Romaji and alternative titles as set) each make a title with the torrent's properties, and
//!   a single file (subtitles and the like aside) one by its name; newest first; once per guid;
//!   a search without a term keeps the first 20 or those of the last day.
//! - Files at the torrent's `Link`, the passkey in it, fetched as linked.

use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::date::{Clock, Timestamp, days_from_civil};
use dredgr_engine::definition::Privacy;
use dredgr_engine::filter::html_decode;
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::regex::{Regex, Replacement};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError, SearchType, Step, Unread};
use serde::de::{self, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};

use crate::iptorrents::MAX_REDIRECTS;
use crate::strict::{Both, Kind, Nested, NestedList, Row, Strict, Texts, Wrong, key};
use crate::{Rows, Setting, SettingKind, Spec, push_pair, term};

const SETTINGS: &[Setting] = &[
    Setting {
        name: "username",
        label: "Username",
        kind: SettingKind::Text,
        help: "Site Username",
        required: true,
        default: "",
    },
    Setting {
        name: "passkey",
        label: "Passkey",
        kind: SettingKind::Password,
        help: "Site Passkey",
        required: true,
        default: "",
    },
    Setting {
        name: "freeleechOnly",
        label: "Freeleech Only",
        kind: SettingKind::Checkbox,
        help: "Search freeleech torrents only",
        required: false,
        default: "false",
    },
    Setting {
        name: "excludeRaw",
        label: "Exclude RAW",
        kind: SettingKind::Checkbox,
        help: "Exclude RAW torrents from results",
        required: false,
        default: "false",
    },
    Setting {
        name: "excludeHentai",
        label: "Exclude Hentai",
        kind: SettingKind::Checkbox,
        help: "Exclude Hentai torrents from results",
        required: false,
        default: "false",
    },
    Setting {
        name: "searchByYear",
        label: "Search By Year",
        kind: SettingKind::Checkbox,
        help: "Send a year at the end of the term as a parameter of its own",
        required: false,
        default: "false",
    },
    Setting {
        name: "enableSonarrCompatibility",
        label: "Enable Sonarr Compatibility",
        kind: SettingKind::Checkbox,
        help: "Add season information to release names, without which Sonarr matches no season (with false positives)",
        required: false,
        default: "true",
    },
    Setting {
        name: "useFilenameForSingleEpisodes",
        label: "Use Filenames for Single Episodes",
        kind: SettingKind::Checkbox,
        help: "Add a release named by the file of a single-file torrent",
        required: false,
        default: "true",
    },
    Setting {
        name: "addJapaneseTitle",
        label: "Add Japanese title as a synonym",
        kind: SettingKind::Checkbox,
        help: "Add releases under the Japanese title (kanji, hiragana, katakana)",
        required: false,
        default: "true",
    },
    Setting {
        name: "addRomajiTitle",
        label: "Add Romaji title as a synonym",
        kind: SettingKind::Checkbox,
        help: "Add releases under the Romaji title (\"Shingeki no Kyojin\" with Attack on Titan)",
        required: false,
        default: "true",
    },
    Setting {
        name: "addAlternativeTitle",
        label: "Add alternative title as a synonym",
        kind: SettingKind::Checkbox,
        help: "Add releases under the alternative titles (\"AoT\" with Attack on Titan)",
        required: false,
        default: "true",
    },
];

pub const SPEC: Spec = Spec {
    id: "animebytes",
    name: "AnimeBytes",
    implementation: "AnimeBytes",
    description: "AnimeBytes (AB) is the largest private torrent tracker that specialises in anime and anime-related content.",
    language: "en-US",
    links: &["https://animebytes.tv/"],
    legacy: &[],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &["native-force-save", "native-add-empty", "rows-left-out", "animebytes-out-of-range"],
    pages: false,
    lengths: &[("passkey", &[32, 48, 56])],
    query_limit: None,
};

/// Least time between two requests: AnimeBytes' own (Prowlarr's `RateLimit`).
pub const SPACING: Duration = Duration::from_secs(4);

/// What the caps offer.
const PAGE: u32 = 100;

/// How long an answer is kept, in seconds (Prowlarr's 3 minutes).
pub const KEEP_S: i64 = 180;

/// Answers kept at most; the oldest goes first. Prowlarr keeps any number; one a search of an
/// address of its own in 3 minutes stays far below.
const KEEP_MAX: usize = 64;

/// The site's categories: its key, the standard category and its name, in Prowlarr's order
/// (`gamec[..]` twice: consoles and PC games).
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("anime[tv_series]", 5070, "TV Series"),
    ("anime[tv_special]", 5070, "TV Special"),
    ("anime[ova]", 5070, "OVA"),
    ("anime[ona]", 5070, "ONA"),
    ("anime[dvd_special]", 5070, "DVD Special"),
    ("anime[bd_special]", 5070, "BD Special"),
    ("anime[movie]", 2000, "Movie"),
    ("audio", 3000, "Music"),
    ("gamec[game]", 1000, "Game"),
    ("gamec[game]", 4050, "Game"),
    ("gamec[visual_novel]", 1000, "Game Visual Novel"),
    ("gamec[visual_novel]", 4050, "Game Visual Novel"),
    ("printedtype[manga]", 7030, "Manga"),
    ("printedtype[oneshot]", 7030, "Oneshot"),
    ("printedtype[anthology]", 7030, "Anthology"),
    ("printedtype[manhwa]", 7030, "Manhwa"),
    ("printedtype[light_novel]", 7030, "Light Novel"),
    ("printedtype[artbook]", 7030, "Artbook"),
];

/// The categories a season search does not ask (Prowlarr leaves out the specials, `cats-b`
/// `season`).
const SPECIALS: &[&str] = &["anime[tv_special]", "anime[ova]", "anime[dvd_special]", "anime[bd_special]"];

/// The seed time every torrent needs (72 hours), and per whole GiB of its size (5 hours).
const SEED_TIME: i64 = 259_200;
const SEED_PER_GIB: i64 = 18_000;

#[derive(Debug)]
pub struct AnimeBytes {
    pub(crate) base: String,
    user: String,
    passkey: String,
    freeleech_only: bool,
    exclude_raw: bool,
    exclude_hentai: bool,
    search_by_year: bool,
    sonarr: bool,
    filenames: bool,
    japanese: bool,
    romaji: bool,
    alternative: bool,
    pub(crate) caps: Caps,
}

impl AnimeBytes {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> AnimeBytes {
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
            tv: Mode { params: vec!["q", "season", "ep"] },
            movie: Mode { params: vec!["q"] },
            music: Mode { params: vec!["q", "album", "artist", "year"] },
            book: Mode { params: vec!["q"] },
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        let flag = |name: &str, default: bool| match get(name) {
            "" => default,
            v => v == "true",
        };
        AnimeBytes {
            base,
            user: get("username").to_string(),
            passkey: get("passkey").to_string(),
            freeleech_only: flag("freeleechOnly", false),
            exclude_raw: flag("excludeRaw", false),
            exclude_hentai: flag("excludeHentai", false),
            search_by_year: flag("searchByYear", false),
            sonarr: flag("enableSonarrCompatibility", true),
            filenames: flag("useFilenameForSingleEpisodes", true),
            japanese: flag("addJapaneseTitle", true),
            romaji: flag("addRomajiTitle", true),
            alternative: flag("addAlternativeTitle", true),
            caps,
        }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        vec![self.user.as_str(), self.passkey.as_str()]
    }

    /// The search's address, or none when the site is not asked (an id or category the caps
    /// lack, observed `modes-a` `movie-imdb`, `cats-b` `unmapped`).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        let music = q.kind == SearchType::Music;
        // The term as Prowlarr cleans every search's, without a show's episode (`modes-c`).
        let term = term::sanitized(q.q.as_deref().unwrap_or("")).trim().to_string();
        let words = clean_term(&term);
        let mut url = format!("{}scrape.php?", self.base);
        push_pair(&mut url, "username", &self.user);
        push_pair(&mut url, "torrent_pass", &self.passkey);
        push_pair(&mut url, "sort", "grouptime");
        push_pair(&mut url, "way", "desc");
        push_pair(&mut url, "type", if music { "music" } else { "anime" });
        push_pair(&mut url, "searchstr", &words);
        push_pair(&mut url, "limit", if words.trim().is_empty() { "20" } else { "50" });
        if self.search_by_year
            && !music
            && let Some(year) = year_of(&term)
        {
            push_pair(&mut url, "year", &year.to_string());
        }
        if music {
            let given = |v: &Option<String>| v.as_deref().filter(|v| !v.trim().is_empty()).map(str::to_string);
            if let Some(artist) = given(&q.artist).filter(|a| a != "VA") {
                push_pair(&mut url, "artistnames", &artist);
            }
            if let Some(album) = given(&q.album) {
                push_pair(&mut url, "groupname", &album);
            }
            if let Some(year) = q.year.as_deref().and_then(|y| y.trim().parse::<i32>().ok()).filter(|&y| y > 0) {
                push_pair(&mut url, "year", &year.to_string());
            }
        }
        let mut cats = self.caps.map.tracker_categories(&q.categories);
        if q.kind == SearchType::Tv
            && q.season.as_deref().and_then(|s| s.trim().parse::<i32>().ok()).is_some_and(|s| s > 0)
        {
            cats.retain(|c| !SPECIALS.contains(&c.as_str()));
        }
        for c in &cats {
            // The key as written, brackets and all (`modes-c` `tv-rss`).
            if !url.ends_with('?') {
                url.push('&');
            }
            url.push_str(c);
            url.push_str("=1");
        }
        if self.freeleech_only {
            push_pair(&mut url, "freeleech", "1");
        }
        if self.exclude_hentai && !music {
            push_pair(&mut url, "hentai", "0");
        }
        Some(url)
    }

    /// The settings that change what an answer's releases are, with the address: the key an
    /// answer is kept under (Prowlarr's: the address and a digest of the settings).
    fn keep_key(&self, url: &str) -> String {
        let flags = [
            self.freeleech_only,
            self.exclude_raw,
            self.exclude_hentai,
            self.search_by_year,
            self.sonarr,
            self.filenames,
            self.japanese,
            self.romaji,
            self.alternative,
        ];
        let mut key = String::with_capacity(url.len() + 10);
        key.push_str(url);
        key.push('\n');
        key.extend(flags.iter().map(|&f| if f { '1' } else { '0' }));
        key
    }

    pub(crate) fn search<'a>(&'a self, query: &Query, clock: Clock<'_>) -> SearchRun<'a> {
        let url = self.search_url(query);
        let now = clock.now.0;
        let key = url.as_deref().map(|u| self.keep_key(u));
        let kept = key.as_deref().and_then(|k| kept(k, now));
        let state = if url.is_none() || kept.is_some() { State::Done } else { State::Ask };
        let rss = is_rss(query);
        let result = kept.map(|r| Ok(r.outcome(rss, now, &query.categories)));
        SearchRun { t: self, url, key, state, hops: 0, result, categories: query.categories.clone(), rss, now }
    }
}

/// The term as the site is sent it (observed `terms-*`): an episode or number at its end taken
/// off (` 12`, ` S01E02`, ` 1x02`, ` 2019`, `#5`, any script's digits; `86` alone stays, ` S01`
/// stays), then `The Movie` at its end in any case; trimmed.
fn clean_term(term: &str) -> String {
    static PATTERNS: std::sync::OnceLock<[Regex; 4]> = std::sync::OnceLock::new();
    let p = PATTERNS.get_or_init(|| {
        [r"\W(\dx)?\d?\d$", r"\W(S\d\d?E)?\d?\d$", r"\W\d+$", r"(?i)\bThe Movie$"]
            .map(|x| Regex::new(x).expect("the term's patterns compile"))
    });
    let mut t = term.to_string();
    for (i, re) in p.iter().enumerate() {
        if i == 3 {
            t = t.trim().to_string();
        }
        let none = Replacement::new("", re);
        // Anchored at the end with no nested repeats: they cannot give up.
        if let Ok(c) = re.replace_all(&t, &none) {
            t = c.into_owned();
        }
    }
    t.trim().to_string()
}

/// A year from 1900 to 2099 at the end of the term (`by-year`: `Year Film 2019`, `2019` alone;
/// `1899` none).
fn year_of(term: &str) -> Option<i32> {
    static YEAR: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let re = YEAR.get_or_init(|| Regex::new(r"\b((?:19|20)\d{2})$").expect("the year's pattern compiles"));
    re.captures(term).ok()??.get(1)?.parse().ok().filter(|&y| y > 0)
}

/// Whether a search is an RSS fetch, which keeps only the first 20 releases or those of the last
/// day (observed `rss-trim-*`): no term and no id; a show's season alone counts as none
/// (`tv-season`), a music search's artist, album or year do not (`music-artist`, `music-year`).
fn is_rss(q: &Query) -> bool {
    let blank = |v: &Option<String>| v.as_deref().is_none_or(|v| v.trim().is_empty());
    let ids = [&q.imdbid, &q.tvdbid, &q.tmdbid, &q.rid, &q.tvmazeid, &q.traktid, &q.doubanid];
    blank(&q.q)
        && ids.iter().all(|v| blank(v))
        && (q.kind != SearchType::Music || (blank(&q.artist) && blank(&q.album) && blank(&q.year)))
}

/// A release as an answer gives it, before the search's own trimming.
#[derive(Clone, Debug)]
struct Item {
    release: Release,
    peers: u64,
}

/// An answer's items and the torrents it left out, kept together.
struct Read {
    items: Vec<Item>,
    unread: Option<Unread>,
}

impl Read {
    /// The search's outcome from this answer ([`finish`]).
    fn outcome(&self, rss: bool, now: i64, requested: &[u32]) -> Outcome {
        Outcome { releases: finish(&self.items, rss, now, requested), grabbed: None, unread: self.unread.clone() }
    }
}

struct Kept {
    key: String,
    until: i64,
    items: Arc<Read>,
}

/// Every indexer's kept answers, as Prowlarr keeps them per implementation.
static KEPT: Mutex<Vec<Kept>> = Mutex::new(Vec::new());

/// The kept answer under `key`, if still fresh; the stale ones dropped.
fn kept(key: &str, now: i64) -> Option<Arc<Read>> {
    let mut all = KEPT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    all.retain(|k| k.until > now);
    all.iter().find(|k| k.key == key).map(|k| Arc::clone(&k.items))
}

/// Drop every kept answer (a replay's groups, which may share an address: xtask
/// `compare_native::replay`).
pub fn forget_kept() {
    KEPT.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
}

fn keep(key: String, now: i64, items: Arc<Read>) {
    let mut all = KEPT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    all.retain(|k| k.until > now && k.key != key);
    if all.len() >= KEEP_MAX {
        all.remove(0);
    }
    all.push(Kept { key, until: now + KEEP_S, items });
}

/// The search's releases from an answer's: once per guid, an RSS fetch trimmed, those of the
/// categories asked.
fn finish(items: &[Item], rss: bool, now: i64, requested: &[u32]) -> Releases {
    let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::with_capacity(items.len());
    let mut releases = Releases::default();
    releases.reserve(items.len(), 256);
    let mut index = 0usize;
    for item in items {
        let r = &item.release;
        if !seen.insert(r.guid.as_deref().unwrap_or("")) {
            continue;
        }
        let i = index;
        index += 1;
        if rss && i >= 20 && r.published.0 <= now - 86_400 {
            continue;
        }
        if !dredgr_engine::categories::wanted(&r.categories, requested) {
            continue;
        }
        releases.push_with_peers(r, Some(item.peers));
    }
    releases
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ask,
    Wait,
    Done,
}

/// An AnimeBytes search in progress: one request unless kept, its redirects followed (as the
/// site's other trackers' through Prowlarr's client); a 5xx asked three times by the transport,
/// as any search's GET (`e500`, `e503`); a 401 asked once (`e401`).
pub struct SearchRun<'a> {
    t: &'a AnimeBytes,
    url: Option<String>,
    key: Option<String>,
    state: State,
    hops: u32,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
    rss: bool,
    now: i64,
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
            State::Wait => panic!("AnimeBytes: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert_eq!(self.state, State::Wait, "AnimeBytes: an answer nobody asked for");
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
            200 => read(self.t, &resp).map(|read| {
                let read = Arc::new(read);
                if let Some(key) = self.key.take() {
                    keep(key, self.now, Arc::clone(&read));
                }
                read.outcome(self.rss, self.now, &self.categories)
            }),
            s => Err(SearchError::Status(s)),
        });
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// The answer's releases, newest first (observed `rows`; a stable order, the site's for one
/// date): the content type must name `application/json`, in any case (`json-upper` read,
/// `no-type` refused), the body is System.Text.Json's ([`Answer`]: `bom`, `trailing`, `array`, `null`
/// fail), an `Error` that is not blank fails it (`error-200`, `error-200-case`), `Matches` 0 or
/// missing is none (`matches-0`, `matches-missing`), `Groups` must then be a list.
fn read(t: &AnimeBytes, resp: &Response) -> Result<Read, SearchError> {
    let content_type = resp.header("content-type").unwrap_or("");
    if !crate::names_json(content_type) {
        return Err(SearchError::Response(format!(
            "Unexpected response header {content_type} from indexer request, expected application/json"
        )));
    }
    let answer: Answer =
        serde_json::from_slice(&resp.body).map_err(|e| SearchError::Response(format!("not the API's JSON: {e}")))?;
    if let Some(error) = answer.error.filter(|e| !e.trim().is_empty()) {
        return Err(SearchError::Response(format!("Unexpected response from indexer request: {error}")));
    }
    if answer.matches == 0 {
        return Ok(Read { items: Vec::new(), unread: None });
    }
    let groups = answer.groups.ok_or_else(|| SearchError::Response("`Groups` is null".into()))?;
    let mut items = Vec::new();
    let mut rows = Rows::default();
    for Both(g, why) in &groups {
        match why {
            Ok(()) => group_items(t, g, &mut items, &mut rows)?,
            Err(why) => {
                for _ in 0..g.torrents.as_ref().map_or(1, |t| t.len().max(1)) {
                    rows.count::<()>(Err(SearchError::Row(why.clone())))?;
                }
            }
        }
    }
    let unread = rows.finish()?;
    items.sort_by_key(|i| std::cmp::Reverse(i.release.published.0));
    Ok(Read { items, unread })
}

/// Text compared as .NET's `OrdinalIgnoreCase` compares it: each character upper-cased alone.
fn eq_ignore_case(a: &str, b: &str) -> bool {
    let up = |c: char| {
        let mut u = c.to_uppercase();
        match (u.next(), u.next()) {
            (Some(x), None) => x,
            _ => c,
        }
    };
    a.chars().map(up).eq(b.chars().map(up))
}

fn contains_ignore_case(text: &str, part: &str) -> bool {
    text.to_lowercase().contains(&part.to_lowercase())
}

/// The releases of one group (Prowlarr's parser, in its order: each failure where it fails,
/// there failing the search, here leaving the torrent out; a group without its torrents
/// left out as one).
fn group_items(t: &AnimeBytes, g: &Group, items: &mut Vec<Item>, rows: &mut Rows) -> Result<(), SearchError> {
    let category = g.category.as_deref().unwrap_or("");
    let group_name = g.group_name.as_deref().unwrap_or("");
    // The series name as given, else the full name decoded (`series-null`, `series-entities`).
    let main: Option<String> = match g.series.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(s) => Some(s.to_string()),
        None => g.full_name.as_deref().map(html_decode),
    };
    // The titles, once each in any case (`rows`: `some show` with `Some Show`); none for a
    // missing main title, which fails the torrent (Prowlarr: the search) where it is used.
    let mut titles: Vec<Option<String>> = vec![main];
    let add = |titles: &mut Vec<Option<String>>, x: &str| {
        if !titles.iter().any(|t| t.as_deref().is_some_and(|t| eq_ignore_case(t, x))) {
            titles.push(Some(x.to_string()));
        }
    };
    let synonym = |name: &str| {
        g.synonyms
            .iter()
            .flatten()
            .find(|(k, _)| k == name)
            .and_then(|(_, v)| v.as_deref())
            .filter(|v| !v.trim().is_empty())
    };
    if t.japanese
        && let Some(j) = synonym("Japanese")
    {
        add(&mut titles, j.trim());
    }
    if t.romaji
        && let Some(r) = synonym("Romaji")
    {
        add(&mut titles, r.trim());
    }
    if t.alternative
        && let Some(a) = synonym("Alternative")
    {
        for part in a.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            add(&mut titles, part);
        }
    }
    let year = g.year;
    let year_text = year.map_or(String::new(), |y| y.to_string());
    let description = g.description.clone();
    // Kept from one torrent to the next of the group when none of the rules below matches
    // (observed `rows`: the Mac torrent of a game takes the PSP torrent's categories).
    let mut categories: Option<Vec<u32>> = None;
    let Some(torrents) = g.torrents.as_ref() else {
        rows.count::<()>(Err(SearchError::Row("a group's `Torrents` is null".into())))?;
        return Ok(());
    };
    for tor in torrents {
        let tor = match tor {
            Ok(tor) => tor,
            Err(why) => {
                rows.count::<()>(Err(SearchError::Row(why.clone())))?;
                continue;
            }
        };
        let from = items.len();
        let read = (|| -> Result<(), SearchError> {
            if t.freeleech_only && tor.down != 0.0 {
                return Ok(());
            }
            let published = upload_time(tor.upload.as_deref())?;
            let details = format!("{}torrent/{}/group", t.base, tor.id);
            let decoded = html_decode(
                tor.property.as_deref().ok_or_else(|| SearchError::Row("a torrent's `Property` is null".into()))?,
            );
            let mut props: Vec<String> = Vec::new();
            for p in split_properties(&decoded) {
                if !contains_ignore_case(p, "Freeleech") && !props.iter().any(|x| x == p) {
                    props.push(p.to_string());
                }
            }
            if props.iter().any(|p| p.starts_with("M2TS")) && !props.iter().any(|p| p == "BR-DISK") {
                props.push("BR-DISK".into());
            }
            let disc = props.iter().any(|p| p == "RAW" || p.starts_with("M2TS") || p.starts_with("ISO"));
            if t.exclude_raw && disc {
                return Ok(());
            }
            // Whether a file is a remux, asked as soon as there is a property, as Prowlarr asks
            // (a null list, or a file without a name before a remux, fails the torrent, Prowlarr
            // the search: `files-null`, `files-name-null`).
            let remux = !props.is_empty() && files_any(tor, |n| contains_ignore_case(n, "Remux"))?;
            let mut mapped: Vec<String> = Vec::with_capacity(props.len());
            for p in &props {
                let mut p = if disc { disc_codec(p) } else { p.clone() };
                if remux && ["1080i", "1080p", "2160p", "4K"].iter().any(|r| eq_ignore_case(r, &p)) {
                    p.push_str(" Remux");
                }
                if !mapped.contains(&p) {
                    mapped.push(p);
                }
            }
            let props = mapped;
            let (mut season, mut episode): (Option<i32>, Option<i32>) = (None, None);
            let mut info = if t.sonarr && category == "Anime" { "S01".to_string() } else { String::new() };
            if let Some(edition) = tor.edition.as_deref().filter(|e| !e.trim().is_empty()) {
                info = html_decode(edition);
                if t.sonarr
                    && let Some(n) = first_number(&info, "Season")
                {
                    season = Some(coerce_int(n)?);
                }
                if let Some(n) = first_number(&info, "Episode") {
                    episode = Some(coerce_int(n)?);
                }
            }
            if t.sonarr && category == "Anime" && season.is_none() {
                season = season_of_titles(&titles)?;
            }
            if let Some(e) = episode.filter(|&e| e > 0)
                && season.is_none()
            {
                info = format!(" - {e:02}");
            } else if let Some(s) = season.filter(|&s| s > 0)
                && t.sonarr
            {
                info = format!("S{s:02}");
                if let Some(e) = episode.filter(|&e| e > 0) {
                    info.push_str(&format!("E{e:02} - {e:02}"));
                }
            }
            let info = info.trim().to_string();
            if matches!(group_name, "TV Special" | "DVD Special" | "BD Special") {
                return Ok(());
            }
            if let Some(c) = categories_of(category, group_name, &props) {
                categories = Some(c);
            }
            let release_group = match props.iter().rev().find(|p| {
                ["Softsubs", "Hardsubs", "RAW", "Translated"].iter().any(|s| starts_with_ignore_case(p, s))
                    && p.contains('(')
                    && p.contains(')')
            }) {
                Some(p) => {
                    let (open, close) = (p.find('(').unwrap_or(0), p.find(')').unwrap_or(0));
                    if close <= open {
                        return Err(SearchError::Row(format!("a release group in {p:?} that .NET cannot cut out")));
                    }
                    format!("[{}] ", &p[open + 1..close])
                }
                None => String::new(),
            };
            let info_string: String = props.iter().map(|p| format!("[{p}]")).collect();
            let link = |tor: &Torrent| -> Result<String, SearchError> {
                let l = tor.link.as_deref().ok_or_else(|| SearchError::Row("a torrent's `Link` is null".into()))?;
                if !is_absolute(l) {
                    return Err(SearchError::Row(format!("a torrent's `Link` {l:?} is not absolute")));
                }
                Ok(l.to_string())
            };
            let release = |title: String, guid: String, download: String| Release {
                title,
                guid: Some(guid),
                details: Some(details.clone()),
                download: Some(download),
                categories: categories.clone().unwrap_or_default(),
                size: Some(tor.size),
                files: Some(u64::try_from(tor.file_count).unwrap_or(0)),
                grabs: Some(u64::try_from(tor.snatched).unwrap_or(0)),
                // A count below 0 is 0 (EXPLAINED `animebytes-out-of-range`: Prowlarr writes it).
                seeders: Some(u64::try_from(tor.seeders).unwrap_or(0)),
                published,
                download_volume_factor: Some(tor.down),
                upload_volume_factor: Some(tor.up),
                minimum_ratio: Some(1.0),
                minimum_seed_time: Some(seed_time(tor.size)),
                year: year.filter(|&y| y > 0).and_then(|y| u32::try_from(y).ok()),
                description: description.clone(),
                ..Release::default()
            };
            // The sum as given, also beyond 2^31 (EXPLAINED `animebytes-out-of-range`: Prowlarr's
            // wraps).
            let peers = u64::try_from(i64::from(tor.seeders) + i64::from(tor.leechers)).unwrap_or(0);
            let valid = categories.as_ref().is_some_and(|c| !c.is_empty());
            if t.filenames {
                let files =
                    tor.files.as_ref().ok_or_else(|| SearchError::Row("a torrent's `FileList` is null".into()))?;
                let kept: Vec<&Option<String>> = if files.len() > 1 {
                    files.iter().filter(|f| !f.as_deref().is_some_and(excluded_extension)).collect()
                } else {
                    files.iter().collect()
                };
                if let [only] = kept[..] {
                    let name = only.as_deref().ok_or_else(|| SearchError::Row("a file without its name".into()))?;
                    let guid = format!("{details}?nh={}", name_digest(name));
                    let download = link(tor)?;
                    if valid && !name.trim().is_empty() {
                        items.push(Item { release: release(name.to_string(), guid, download), peers });
                    }
                }
            }
            let year_in_title = year.is_some_and(|y| y > 0) && files_any(tor, |n| n.contains(&year_text))?;
            for title in &titles {
                let title = title.as_deref().ok_or_else(|| SearchError::Row("a group without its name".into()))?;
                let text = if matches!(group_name, "Movie" | "Live Action Movie") {
                    format!("{release_group}{title} {year_text} {info_string}")
                } else {
                    let y = if year_in_title { format!(" {year_text}") } else { String::new() };
                    format!("{release_group}{title}{y} {info} {info_string}")
                };
                let guid = format!("{details}?nh={}", name_digest(title));
                let download = link(tor)?;
                let text = text.trim();
                if valid && !text.is_empty() {
                    items.push(Item { release: release(text.to_string(), guid, download), peers });
                }
            }
            Ok(())
        })();
        if rows.count(read)?.is_none() {
            items.truncate(from);
        }
    }
    Ok(())
}

/// A name's digest as Prowlarr's guids carry it: MD5 of the name in ASCII, every other
/// character a `?` (observed `rows`: `サムショウ` as `?????`, `Café` as `Caf?`), in upper-case
/// hex.
fn name_digest(name: &str) -> String {
    let ascii: Vec<u8> = name.chars().map(|c| if c.is_ascii() { c as u8 } else { b'?' }).collect();
    crate::md5::md5_hex(&ascii).to_ascii_uppercase()
}

/// The standard categories a torrent's group and properties give (Prowlarr's rules in its
/// order, the last that matches winning); none when no rule matches.
fn categories_of(category: &str, group_name: &str, props: &[String]) -> Option<Vec<u32>> {
    let has = |p: &str| props.iter().any(|x| x == p);
    let mut out = None;
    if matches!(group_name, "TV Series" | "OVA" | "ONA") {
        out = Some(vec![5070]);
    }
    if matches!(group_name, "Movie" | "Live Action Movie") {
        out = Some(vec![2000]);
    }
    if matches!(category, "Manga" | "Oneshot" | "Anthology" | "Manhwa" | "Manhua" | "Light Novel" | "Novel" | "Artbook")
    {
        out = Some(vec![7030]);
    }
    if matches!(category, "Game" | "Visual Novel") {
        for (prop, sub) in [("PSP", 1020), ("PS3", 1080), ("PS Vita", 1120), ("3DS", 1110), ("NDS", 1010)] {
            if has(prop) {
                out = Some(vec![1000, sub]);
            }
        }
        if ["PSX", "PS2", "SNES", "NES", "GBA", "Switch", "N64"].iter().any(|p| has(p)) {
            out = Some(vec![1000, 1090]);
        }
        if has("PC") {
            out = Some(vec![4050]);
        }
    }
    if matches!(
        category,
        "Single"
            | "EP"
            | "Album"
            | "Compilation"
            | "Soundtrack"
            | "Remix CD"
            | "PV"
            | "Live Album"
            | "Image CD"
            | "Drama CD"
            | "Vocal CD"
    ) {
        out = Some(if props.iter().any(|p| p.contains("Lossless")) {
            vec![3000, 3040]
        } else if props.iter().any(|p| p.contains("MP3")) {
            vec![3000, 3010]
        } else {
            vec![3000, 3050]
        });
    }
    out
}

/// The properties of a torrent: split at ` | ` and ` / `, whichever comes first, each trimmed,
/// empty ones dropped (.NET's `Split` with both separators).
fn split_properties(text: &str) -> impl Iterator<Item = &str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut i = 0;
    let bytes = text.as_bytes();
    while i + 3 <= bytes.len() {
        if &bytes[i..i + 3] == b" | " || &bytes[i..i + 3] == b" / " {
            parts.push(&text[start..i]);
            i += 3;
            start = i;
        } else {
            i += 1;
        }
    }
    parts.push(&text[start..]);
    parts.into_iter().map(str::trim).filter(|p| !p.is_empty())
}

/// A disc's codec by its other name (`H.265`, `h265` to `HEVC`; `H.264` to `AVC`), as a word in
/// any case (`rows`: `[AVC]` for an M2TS disc's `H.264`).
fn disc_codec(p: &str) -> String {
    static CODECS: std::sync::OnceLock<[(Regex, &str); 2]> = std::sync::OnceLock::new();
    let codecs = CODECS.get_or_init(|| {
        [
            (Regex::new(r"(?i)\b(H\.?265)\b").expect("compiles"), "HEVC"),
            (Regex::new(r"(?i)\b(H\.?264)\b").expect("compiles"), "AVC"),
        ]
    });
    let mut out = p.to_string();
    for (re, name) in codecs {
        if let Ok(c) = re.replace_all(&out, &Replacement::new(name, re)) {
            out = c.into_owned();
        }
    }
    out
}

fn starts_with_ignore_case(text: &str, prefix: &str) -> bool {
    text.get(..prefix.len()).is_some_and(|h| h.eq_ignore_ascii_case(prefix))
}

/// Whether any of a torrent's files' names passes `f`, asked in order as .NET's `Any` asks: a
/// null list, or a name that is null before one passes, fails the torrent (Prowlarr: the search).
fn files_any(tor: &Torrent, f: impl Fn(&str) -> bool) -> Result<bool, SearchError> {
    let files = tor.files.as_ref().ok_or_else(|| SearchError::Row("a torrent's `FileList` is null".into()))?;
    for name in files {
        match name {
            Some(n) if f(n) => return Ok(true),
            Some(_) => {}
            None => return Err(SearchError::Row("a file without its name".into())),
        }
    }
    Ok(false)
}

/// The extensions a torrent's other files have that make a single video file: subtitles, fonts,
/// images, checksums (`files-one-sub`: `.ASS` and `.md5` too).
fn excluded_extension(name: &str) -> bool {
    const EXCLUDED: &[&str] = &[
        ".mka", ".mds", ".md5", ".nfo", ".sfv", ".ass", ".mks", ".srt", ".ssa", ".sup", ".jpeg", ".jpg", ".png",
        ".otf", ".ttf",
    ];
    let file = name.rsplit('/').next().unwrap_or(name);
    file.rfind('.').map(|i| &file[i..]).is_some_and(|ext| EXCLUDED.iter().any(|e| e.eq_ignore_ascii_case(ext)))
}

/// The digits after `word ` as a word of its own (`\bSeason (\d+)\b`, case kept).
fn first_number<'t>(text: &'t str, word: &str) -> Option<&'t str> {
    static SEASON: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    static EPISODE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let re = if word == "Season" {
        SEASON.get_or_init(|| Regex::new(r"\bSeason (\d+)\b").expect("compiles"))
    } else {
        EPISODE.get_or_init(|| Regex::new(r"\bEpisode (\d+)\b").expect("compiles"))
    };
    re.captures(text).ok()??.get(1)
}

/// A number as Prowlarr coerces one: beyond 32 bits it fails the torrent (Prowlarr: the search)
/// (`edition-season-big`).
fn coerce_int(digits: &str) -> Result<i32, SearchError> {
    let ascii: String =
        digits.chars().map(|c| c.to_digit(10).and_then(|d| char::from_digit(d, 10)).unwrap_or(c)).collect();
    ascii.parse().map_err(|_| SearchError::Row(format!("the number {digits:?} is beyond 32 bits")))
}

/// The season a group's titles name (Prowlarr's three patterns, title by title; `synonyms-*`):
/// `3rd Season`, `Season 12` in any case; `II` and more at the end (its count); a digit from 2 to
/// 9 at the end, `S` before it allowed, not after `Part `, `No. `, `1/` or `#`.
fn season_of_titles(titles: &[Option<String>]) -> Result<Option<i32>, SearchError> {
    static PATTERNS: std::sync::OnceLock<[Regex; 3]> = std::sync::OnceLock::new();
    let [advanced, roman, number] = PATTERNS.get_or_init(|| {
        [
            r"(?i)\b(?:(\d+)(?:st|nd|rd|th) Season|Season (\d+))\b",
            r"(I{2,})$",
            r"\b(?<!(Part|No\.)[- ._])(?<!\d[/])(?<!\#)(?:S)?(?<season>[2-9])$",
        ]
        .map(|p| Regex::new(p).expect("the season patterns compile"))
    });
    for title in titles {
        let title = title.as_deref().ok_or_else(|| SearchError::Row("a group without its name".into()))?;
        let gave_up = |_| SearchError::Row("a season pattern gave up".into());
        if let Some(c) = advanced.captures(title).map_err(gave_up)? {
            return coerce_int(c.get(1).or_else(|| c.get(2)).unwrap_or("0")).map(Some);
        }
        if let Some(c) = roman.captures(title).map_err(gave_up)? {
            return Ok(Some(c.get(1).map_or(0, |r| r.len() as i32)));
        }
        if let Some(c) = number.captures(title).map_err(gave_up)? {
            return coerce_int(c.get(2).unwrap_or("0")).map(Some);
        }
    }
    Ok(None)
}

/// The seed time a torrent of `size` bytes needs: 72 hours and 5 more per whole GiB (C#'s
/// division, toward zero: `size-neg`); not wrapped at 2^31 (EXPLAINED
/// `animebytes-out-of-range`: Prowlarr's is, `size-big`), never below 0.
fn seed_time(size: i64) -> u64 {
    let gib = size / (1 << 30);
    u64::try_from(SEED_TIME.saturating_add(gib.saturating_mul(SEED_PER_GIB))).unwrap_or(0)
}

/// Whether a link is absolute as .NET's `Uri` takes one: a scheme first (`link-relative`
/// fails the torrent; Prowlarr: the search).
fn is_absolute(link: &str) -> bool {
    let Some((scheme, _)) = link.split_once(':') else { return false };
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// An upload time as Prowlarr reads it: exactly `yyyy-MM-dd HH:mm:ss`, in UTC (`upload-*`: a `T`,
/// no seconds, a space before it, a zone fail the torrent; Prowlarr: the search).
fn upload_time(text: Option<&str>) -> Result<Timestamp, SearchError> {
    let text = text.ok_or_else(|| SearchError::Row("a torrent's `UploadTime` is null".into()))?;
    let fail = || SearchError::Row(format!("a torrent's `UploadTime` {text:?} is not yyyy-MM-dd HH:mm:ss"));
    let b = text.as_bytes();
    if b.len() != 19 || b[4] != b'-' || b[7] != b'-' || b[10] != b' ' || b[13] != b':' || b[16] != b':' {
        return Err(fail());
    }
    let num = |r: std::ops::Range<usize>| -> Result<i64, SearchError> {
        let s = &text[r];
        if s.bytes().all(|c| c.is_ascii_digit()) { s.parse().map_err(|_| fail()) } else { Err(fail()) }
    };
    let (y, mo, d, h, mi, s) = (num(0..4)?, num(5..7)?, num(8..10)?, num(11..13)?, num(14..16)?, num(17..19)?);
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let days_in = [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if y < 1 || !(1..=12).contains(&mo) || d < 1 || d > days_in[(mo - 1) as usize] || h > 23 || mi > 59 || s > 59 {
        return Err(fail());
    }
    let days = days_from_civil(y, mo as u32, d as u32);
    Ok(Timestamp(days * 86_400 + h * 3600 + mi * 60 + s))
}

// System.Text.Json's reading of Prowlarr's classes: keys in any case (`keys-lower`), a value of
// another kind fails (`matches-text`, `year-float`, `synonyms-list`, `link-number`), a missing
// one is its type's default.

/// `AnimeBytesResponse`.
#[derive(Default)]
struct Answer {
    matches: i32,
    /// Each group read apart, with why it is left out (all its torrents with it).
    groups: Option<Vec<Both<Group>>>,
    error: Option<String>,
}

/// `AnimeBytesGroup`, what Prowlarr reads of it (`ID`, `Image` and `Tags` checked only).
#[derive(Default)]
struct Group {
    category: Option<String>,
    full_name: Option<String>,
    group_name: Option<String>,
    series: Option<String>,
    year: Option<i32>,
    /// `SynonymnsV2`: names and values, keys with their case (a dictionary's).
    synonyms: Option<Names>,
    description: Option<String>,
    /// Each torrent read apart: its fields, or why it is left out.
    torrents: Option<Vec<Result<Torrent, String>>>,
}

/// `AnimeBytesTorrent`; `EditionData`'s title only; a file's name only (its size checked).
#[derive(Default)]
struct Torrent {
    id: i64,
    edition: Option<String>,
    down: f64,
    up: f64,
    link: Option<String>,
    property: Option<String>,
    snatched: i32,
    seeders: i32,
    leechers: i32,
    size: i64,
    file_count: i32,
    files: Option<Vec<Option<String>>>,
    upload: Option<String>,
}

macro_rules! object {
    ($t:ty, $what:literal, |$a:ident, $k:ident, $out:ident| $body:block) => {
        impl<'de> serde::Deserialize<'de> for $t {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                struct V;
                impl<'de> Visitor<'de> for V {
                    type Value = $t;
                    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                        f.write_str($what)
                    }
                    fn visit_map<A: MapAccess<'de>>(self, mut $a: A) -> Result<$t, A::Error> {
                        let mut $out = <$t>::default();
                        while let Some($k) = key(&mut $a)? $body
                        Ok($out)
                    }
                }
                d.deserialize_map(V)
            }
        }
    };
}

object!(Answer, "the API's answer", |a, k, out| {
    match k.as_str() {
        "matches" => out.matches = a.next_value::<Strict>()?.int32(&k)?,
        "groups" => out.groups = a.next_value()?,
        "error" => out.error = a.next_value::<Strict>()?.text(&k)?,
        _ => {
            a.next_value::<IgnoredAny>()?;
        }
    }
});

impl Row for Group {
    const WHAT: &'static str = "a group";
    // Every field Prowlarr's class converts, `ID`, `Image` and `Tags` checked only: a value it
    // cannot convert leaves the group out with its torrents (Prowlarr fails the search).
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A, w: &mut Wrong) -> Result<(), A::Error> {
        let g = self;
        let text = |v: Strict| v.text::<Kind>(k);
        match k {
            "id" => w.take(a.next_value::<Strict>()?.int64::<Kind>(k).map(drop)),
            "categoryname" => g.category = w.take(text(a.next_value()?)),
            "fullname" => g.full_name = w.take(text(a.next_value()?)),
            "groupname" => g.group_name = w.take(text(a.next_value()?)),
            "seriesname" => g.series = w.take(text(a.next_value()?)),
            "year" => g.year = w.take(year_value(a.next_value()?)),
            "image" => w.take(text(a.next_value()?).map(drop)),
            "synonymnsv2" => g.synonyms = w.take(a.next_value::<Synonyms>()?.0),
            "description" => g.description = w.take(text(a.next_value()?)),
            "tags" => w.take(a.next_value::<Texts>()?.0.map(drop)),
            "torrents" => g.torrents = w.take(a.next_value::<NestedList<Torrent>>()?.0),
            _ => {
                a.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

impl Row for Torrent {
    const WHAT: &'static str = "a torrent";
    // A value Prowlarr cannot convert leaves the torrent out (Prowlarr fails the search).
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A, w: &mut Wrong) -> Result<(), A::Error> {
        let t = self;
        let text = |v: Strict| v.text::<Kind>(k);
        let int32 = |v: Strict| v.int32::<Kind>(k);
        match k {
            "id" => t.id = w.take(a.next_value::<Strict>()?.int64(k)),
            "editiondata" => t.edition = w.take(a.next_value::<Nested<Edition>>()?.0).and_then(|e| e.0),
            "rawdownmultiplier" => t.down = w.take(a.next_value::<Strict>()?.double(k)),
            "rawupmultiplier" => t.up = w.take(a.next_value::<Strict>()?.double(k)),
            "link" => t.link = w.take(text(a.next_value()?)),
            "property" => t.property = w.take(text(a.next_value()?)),
            "snatched" => t.snatched = w.take(int32(a.next_value()?)),
            "seeders" => t.seeders = w.take(int32(a.next_value()?)),
            "leechers" => t.leechers = w.take(int32(a.next_value()?)),
            "size" => t.size = w.take(a.next_value::<Strict>()?.int64(k)),
            "filecount" => t.file_count = w.take(int32(a.next_value()?)),
            "filelist" => {
                // A file of the wrong kind is the torrent's.
                let files = a
                    .next_value::<NestedList<File>>()?
                    .0
                    .and_then(|l| l.map(|l| l.into_iter().map(|f| f.map(|f| f.0).map_err(Kind)).collect()).transpose());
                t.files = w.take(files);
            }
            "uploadtime" => t.upload = w.take(text(a.next_value()?)),
            _ => {
                a.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

/// `AnimeBytesEditionData`: its title.
#[derive(Default)]
struct Edition(Option<String>);

impl Row for Edition {
    const WHAT: &'static str = "an edition";
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A, w: &mut Wrong) -> Result<(), A::Error> {
        if k == "editiontitle" {
            self.0 = w.take(a.next_value::<Strict>()?.text(k));
        } else {
            a.next_value::<IgnoredAny>()?;
        }
        Ok(())
    }
}

/// `AnimeBytesFile`: its name (its size checked).
#[derive(Default)]
struct File(Option<String>);

impl Row for File {
    const WHAT: &'static str = "a file";
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A, w: &mut Wrong) -> Result<(), A::Error> {
        match k {
            "filename" => self.0 = w.take(a.next_value::<Strict>()?.text(k)),
            "size" => w.take(a.next_value::<Strict>()?.int64::<Kind>(k).map(drop)),
            _ => {
                a.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

/// A group's year: a whole number, or a text of one (Prowlarr's `AllowReadingFromString`:
/// `year-number`, `rows`); an empty text, a fraction or other text fail (`year-empty`,
/// `year-float`, `year-text`).
fn year_value<E: de::Error>(v: Strict) -> Result<Option<i32>, E> {
    match v {
        Strict::Null => Ok(None),
        Strict::Text(t) => {
            let digits = t.strip_prefix('-').unwrap_or(&t);
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return Err(E::custom(format!("`Year` {t:?} is not a number")));
            }
            t.parse().map(Some).map_err(|_| E::custom("`Year` is out of range"))
        }
        other => other.int32("Year").map(Some),
    }
}

/// `SynonymnsV2`: an object of texts, or null; a list or a number value is of the wrong kind
/// (`synonyms-list`, `synonyms-number`), the group's.
struct Synonyms(Result<Option<Names>, Kind>);

/// Names and their values, keys with their case (a dictionary's).
type Names = Vec<(String, Option<String>)>;

impl<'de> serde::Deserialize<'de> for Synonyms {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Synonyms;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_unit<E>(self) -> Result<Synonyms, E> {
                Ok(Synonyms(Ok(None)))
            }
            fn visit_bool<E>(self, _: bool) -> Result<Synonyms, E> {
                Ok(not_object())
            }
            fn visit_i64<E>(self, _: i64) -> Result<Synonyms, E> {
                Ok(not_object())
            }
            fn visit_u64<E>(self, _: u64) -> Result<Synonyms, E> {
                Ok(not_object())
            }
            fn visit_f64<E>(self, _: f64) -> Result<Synonyms, E> {
                Ok(not_object())
            }
            fn visit_str<E>(self, _: &str) -> Result<Synonyms, E> {
                Ok(not_object())
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Synonyms, A::Error> {
                while a.next_element::<IgnoredAny>()?.is_some() {}
                Ok(not_object())
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Synonyms, A::Error> {
                let (mut out, mut w): (Names, Wrong) = (Vec::new(), Wrong::default());
                while let Some(k) = a.next_key::<String>()? {
                    let v = w.take(a.next_value::<Strict>()?.text(&k));
                    match out.iter_mut().find(|(x, _)| *x == k) {
                        Some(slot) => slot.1 = v,
                        None => out.push((k, v)),
                    }
                }
                Ok(Synonyms(w.end(Some(out))))
            }
        }
        fn not_object() -> Synonyms {
            Synonyms(Err(Kind("`SynonymnsV2` is not an object of texts".into())))
        }
        d.deserialize_any(V)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ab(extra: &[(&str, &str)]) -> AnimeBytes {
        let mut s: Vec<(String, String)> = vec![("username".into(), "me".into()), ("passkey".into(), "k".repeat(32))];
        s.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        let get = |name: &str| s.iter().find(|(k, _)| k == name).map_or("", |(_, v)| v.as_str());
        AnimeBytes::new("https://animebytes.tv/".into(), get)
    }

    /// The term as the site was sent it (golden `terms-*`, `by-year`).
    #[test]
    fn terms_are_cleaned_as_observed() {
        for (term, want) in [
            ("Term Show 12", "Term Show"),
            ("Term Show 5", "Term Show"),
            ("Term Show S01E02", "Term Show"),
            ("Term Show S01", "Term Show S01"),
            ("Term Show 1x02", "Term Show"),
            ("Term Show - 7", "Term Show -"),
            ("Term Show 1000", "Term Show"),
            ("Term Film 2019", "Term Film"),
            ("Term Film The Movie", "Term Film"),
            ("Term Film the MOVIE", "Term Film"),
            ("Term Film The Movie 2", "Term Film"),
            ("86", "86"),
            ("Term Show #5", "Term Show"),
            ("Term Show ５", "Term Show"),
            ("Term Show v2", "Term Show v2"),
            ("Some Book Part 2", "Some Book Part"),
        ] {
            assert_eq!(clean_term(term), want, "{term:?}");
        }
        assert_eq!(
            (year_of("Year Film 2019"), year_of("2019"), year_of("Year Film 1899"), year_of("Year 2019 Film")),
            (Some(2019), Some(2019), None, None)
        );
    }

    /// The queries (golden `modes-*`, `cats-*`, `exclude-hentai`, `creds-wide`).
    #[test]
    fn queries_are_prowlarrs() {
        let t = ab(&[("excludeHentai", "true")]);
        let base = format!(
            "https://animebytes.tv/scrape.php?username=me&torrent_pass={}&sort=grouptime&way=desc",
            "k".repeat(32)
        );
        let q = |kind, text: &str, cats: Vec<u32>, season: Option<&str>| Query {
            kind,
            q: Some(text.into()),
            categories: cats,
            season: season.map(str::to_string),
            ..Query::default()
        };
        assert_eq!(
            t.search_url(&q(SearchType::Tv, "Some Show", vec![5070], Some("2"))).unwrap(),
            format!("{base}&type=anime&searchstr=Some+Show&limit=50&anime[tv_series]=1&anime[ona]=1&hentai=0")
        );
        assert_eq!(
            t.search_url(&q(SearchType::Music, "", vec![], None)).unwrap(),
            format!("{base}&type=music&searchstr=&limit=20")
        );
        let music = Query {
            kind: SearchType::Music,
            artist: Some("VA".into()),
            album: Some("Some Album".into()),
            year: Some("0".into()),
            ..Query::default()
        };
        assert_eq!(
            t.search_url(&music).unwrap(),
            format!("{base}&type=music&searchstr=&limit=20&groupname=Some+Album")
        );
        assert_eq!(
            t.search_url(&Query { kind: SearchType::Movie, imdbid: Some("tt1".into()), ..Query::default() }),
            None
        );
    }

    #[test]
    fn seasons_are_read_from_titles_as_observed() {
        let s = |titles: &[&str]| season_of_titles(&titles.iter().map(|t| Some(t.to_string())).collect::<Vec<_>>());
        assert_eq!(s(&["Some Show", "Some Show 3rd Season", "Some Show III"]), Ok(Some(3)));
        assert_eq!(
            s(&["Some Show", "Some Show Part 2", "Some Show No. 3", "Some Show 1/2", "Some Show #4", "Some Show S5"]),
            Ok(Some(5))
        );
        assert_eq!(s(&["Some Show", "Some Show II", "Some Show Season 12"]), Ok(Some(2)));
        assert_eq!(s(&["Some Show", "SS", "Some Show Second"]), Ok(None));
        assert!(s(&["Season 99999999999"]).is_err());
    }

    #[test]
    fn properties_split_as_dotnet() {
        assert_eq!(
            split_properties("Blu-ray & DVD | MKV / 1080p |  | Softsubs (A&B)").collect::<Vec<_>>(),
            ["Blu-ray & DVD", "MKV", "1080p", "Softsubs (A&B)"]
        );
        assert_eq!(disc_codec("h265"), "HEVC");
        assert_eq!(disc_codec("H.264 10-bit"), "AVC 10-bit");
        assert_eq!(disc_codec("xH264"), "xH264");
    }

    #[test]
    fn upload_times_are_read_exactly() {
        assert_eq!(upload_time(Some("2026-11-10 12:34:56")), Ok(Timestamp(1_794_314_096)));
        for bad in [
            "2026-11-10T12:34:56",
            "2026-11-10 12:34",
            " 2026-11-10 12:34:56",
            "2026-11-10 12:34:56Z",
            "2026-02-30 00:00:00",
        ] {
            assert!(upload_time(Some(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn digests_are_of_ascii() {
        assert_eq!(name_digest("Some Show"), "AE5AF1F98C7C6126A4294745986303C9");
        assert_eq!(name_digest("サムショウ"), "A90218782025C48E09BA0436CF30D029");
        assert_eq!(name_digest("Café <Spécial> \"Quoted\""), "91342C1392C599BEC8D54AD2EAF43445");
    }

    #[test]
    fn seed_times_as_prowlarrs_rule() {
        assert_eq!(seed_time(8_589_935_593), 403_200);
        assert_eq!(seed_time(-5_368_709_120), 169_200);
        assert_eq!(seed_time(0), 259_200);
    }

    /// A torrent that cannot be read is left out with the items it gave before it failed, a group
    /// without its torrents as one; the count is kept with the answer, so a search answered from
    /// it says so too; an answer of only such torrents fails with the first one's error.
    #[test]
    fn a_torrent_that_cannot_be_read_is_left_out() {
        // Without the season read from the titles, a nameless group fails at its title, after
        // its single file's item.
        let t = ab(&[("enableSonarrCompatibility", "false")]);
        let torrent = |id: u32, extra: &str| {
            format!(
                r#"{{"ID":{id},"RawDownMultiplier":1,"RawUpMultiplier":1,"Link":"https://animebytes.tv/torrent/{id}/download/k","Property":"Blu-ray | MKV | h264 | 1080p","Snatched":1,"Seeders":2,"Leechers":3,"Size":10,"FileCount":1,"FileList":[{{"filename":"Show {id}.mkv","size":10}}],"UploadTime":"2026-11-10 12:34:56"{extra}}}"#
            )
        };
        let group = |name: &str, torrents: &str| {
            format!(
                r#"{{"ID":1,"CategoryName":"Anime","GroupName":"TV Series","SeriesName":{name},"FullName":null,"Year":2020,"Torrents":{torrents}}}"#
            )
        };
        let answer = |groups: &[String]| Response {
            status: 200,
            headers: vec![("content-type".into(), "application/json".into())],
            body: format!(r#"{{"Matches":{},"Groups":[{}]}}"#, groups.len(), groups.join(",")).into_bytes(),
        };
        let torrents_of = |r: &Read| {
            r.items
                .iter()
                .map(|i| i.release.guid.as_deref().and_then(|g| g.split('/').nth(4)).unwrap_or("").to_string())
                .collect::<Vec<_>>()
        };
        // The nameless group's torrent gave its file's item before its title failed.
        let good = group(r#""Show""#, &format!("[{},{}]", torrent(2, ""), torrent(3, r#","UploadTime":null"#)));
        let read_ok =
            read(&t, &answer(&[group("null", &format!("[{}]", torrent(1, ""))), good.clone()])).expect("read");
        assert_eq!(torrents_of(&read_ok), ["2", "2"]);
        assert_eq!(read_ok.unread, Some(Unread { rows: 2, first: "row 0: a group without its name".into() }));
        let read_ok = read(&t, &answer(&[group(r#""Other""#, "null"), good])).expect("read");
        assert_eq!(
            (torrents_of(&read_ok).len(), read_ok.unread.map(|u| u.first)),
            (2, Some("row 0: a group's `Torrents` is null".into()))
        );
        assert!(
            matches!(read(&t, &answer(&[group("null", &format!("[{}]", torrent(1, "")))])), Err(SearchError::Row(m)) if m == "a group without its name")
        );

        let q = Query { kind: SearchType::Search, q: Some("Left Out Kept".into()), ..Query::default() };
        let clock = Clock { now: Timestamp(1_800_000_000), zone: &dredgr_engine::date::UTC };
        let mut run = t.search(&q, clock);
        assert!(matches!(run.step(), Step::Request(_)));
        run.feed(answer(&[
            group("null", &format!("[{}]", torrent(1, ""))),
            group(r#""Show""#, &format!("[{}]", torrent(2, ""))),
        ]));
        let Step::Done(Ok(first)) = run.step() else { panic!("read") };
        let Step::Done(Ok(kept)) = t.search(&q, clock).step() else { panic!("kept") };
        assert_eq!((first.releases.len(), first.unread.as_ref().map(|u| u.rows)), (2, Some(1)));
        assert_eq!(kept, first, "the second search, answered from the kept answer, says so as well");

        // A torrent with a value of the wrong kind (Prowlarr fails the search) is left out, the
        // next one read: its own fields, its edition's, its files'.
        let show = |torrents: &str| group(r#""Show""#, torrents);
        for (extra, why) in [
            (r#","ID":"seven""#, "`id`"),
            (r#","Seeders":null"#, "`seeders`"),
            (r#","RawDownMultiplier":"one""#, "`rawdownmultiplier`"),
            (r#","Link":5"#, "`link`"),
            (r#","EditionData":[]"#, "an edition is not an object, a list"),
            (r#","EditionData":{"EditionTitle":2}"#, "`editiontitle`"),
            (r#","FileList":{}"#, "a list of files is not a list, an object"),
            (r#","FileList":[{"filename":"a.mkv","size":"one"}]"#, "`size`"),
            (r#","FileList":[3]"#, "a file is not an object, a number"),
        ] {
            let r = read(&t, &answer(&[show(&format!("[{},{}]", torrent(1, extra), torrent(2, "")))])).expect(extra);
            let u = r.unread.as_ref().expect(extra);
            assert_eq!((torrents_of(&r), u.rows), (vec!["2".to_string(), "2".into()], 1), "{extra}");
            assert!(u.first.starts_with("row 0: ") && u.first.contains(why), "{extra}: {}", u.first);
        }
        let r = read(&t, &answer(&[show(&format!("[null,{}]", torrent(2, "")))])).expect("null torrent");
        assert_eq!(r.unread.map(|u| u.first), Some("row 0: a torrent is not an object, null".into()));

        // A group with a value of the wrong kind is left out with each of its torrents, the next
        // group read; one not an object, or whose torrents are no list, counts as one.
        let two = format!("[{},{}]", torrent(1, ""), torrent(3, ""));
        let bad_group = |field: &str| {
            format!(
                r#"{{"ID":1,"CategoryName":"Anime","GroupName":"TV Series","SeriesName":"Bad","Year":2020,{field},"Torrents":{two}}}"#
            )
        };
        for (field, why) in [
            (r#""Year":"abc""#, "`Year`"),
            (r#""Year":2020.5"#, "`Year`"),
            (r#""SynonymnsV2":[]"#, "`SynonymnsV2`"),
            (r#""SynonymnsV2":{"Japanese":1}"#, "`Japanese`"),
            (r#""Description":3"#, "`description`"),
            (r#""Tags":"anime""#, "a list of texts"),
            (r#""Tags":[1]"#, "a list's item"),
            (r#""ID":null"#, "`id`"),
        ] {
            let r = read(&t, &answer(&[bad_group(field), show(&format!("[{}]", torrent(2, "")))])).expect(field);
            let u = r.unread.as_ref().expect(field);
            assert_eq!((torrents_of(&r), u.rows), (vec!["2".to_string(), "2".into()], 2), "{field}");
            assert!(u.first.starts_with("row 0: ") && u.first.contains(why), "{field}: {}", u.first);
        }
        for (g, why) in [
            ("7".to_string(), "a group is not an object, a number"),
            (group(r#""Bad""#, r#"{"a":1}"#), "a list of torrents is not a list, an object"),
        ] {
            let r = read(&t, &answer(&[g, show(&format!("[{}]", torrent(2, "")))])).expect(why);
            assert_eq!(
                (torrents_of(&r).len(), r.unread.map(|u| (u.rows, u.first))),
                (2, Some((1, format!("row 0: {why}"))))
            );
        }
        // Every torrent left out still fails the search; the answer's own shape, and broken
        // JSON, fail it whole.
        assert!(matches!(read(&t, &answer(&[bad_group(r#""Year":"abc""#)])), Err(SearchError::Row(_))));
        let raw = |body: &str| Response {
            status: 200,
            headers: vec![("content-type".into(), "application/json".into())],
            body: body.as_bytes().to_vec(),
        };
        for body in
            [r#"{"Matches":1,"Groups":{}}"#, r#"{"Matches":"one","Groups":[]}"#, r#"{"Matches":1,"Groups":[{"Year":"#]
        {
            assert!(matches!(read(&t, &raw(body)), Err(SearchError::Response(_))), "{body}");
        }
    }
}
