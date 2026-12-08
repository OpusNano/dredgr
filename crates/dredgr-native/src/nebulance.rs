//! Nebulance, whose protocol Prowlarr 2.7.0.5723's `Indexers/Definitions/Nebulance.cs`
//! speaks (read as data, the custom-code rule); no API documentation could be read without an
//! account. Checked against Prowlarr in the mock: goldens `native/nebulance.json` and
//! `nebulance-clock.json` (`cargo xt compare native nebulance`), replayed by
//! `compare_native::replay`.
//!
//! - No login: every search is `GET <base>api.php?action=search&age=%3E0..` with the API key in
//!   the query (`api_key`, as given: spaces too); TV and basic searches only (movies, music and
//!   books ask nothing); the term as `release`, a daily show's date as `release` and its term as
//!   `name`, the TVmaze id before the IMDb id; the app's limit as `per_page` (100 without one),
//!   `page` the offset over it. No categories sent.
//! - Answer: `{"total_results": n, "items": [..]}` read strictly (System.Text.Json: keys without
//!   case, trailing commas allowed); `{"error": {"message": ..}}` fails the search with the
//!   site's message; a total of 0 is no releases whatever the items.
//! - Rows: in the site's order, no term filter; the category guessed from the release name
//!   ([`tv_category`]), the requested categories filtered here; dates in UTC unless they say
//!   otherwise; ratioless (download factor 0, ratio 0); files at the torrent's `download` link,
//!   fetched as linked.

use std::fmt;
use std::sync::OnceLock;
use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping};
use dredgr_engine::date::{Clock, FixedZone, Timestamp};
use dredgr_engine::definition::Privacy;
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::regex::Regex;
use dredgr_engine::release::{Release, Releases, tags};
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};
use serde::de::{Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};

use crate::lenient::parse_int32;
use crate::strict::{Each, Row, Strict, Texts, Wrong, key};
use crate::{Rows, Setting, SettingKind, Spec, push_pair, term};

const SETTINGS: &[Setting] = &[Setting {
    name: "apiKey",
    label: "API Key",
    kind: SettingKind::Password,
    help: "API Key from User Settings > Api Keys. Key must have List and Download permissions",
    // Prowlarr adds an indexer without one (observed `add-none`, `add-blank`).
    required: false,
    default: "",
}];

pub const SPEC: Spec = Spec {
    id: "nebulance",
    name: "Nebulance",
    implementation: "Nebulance",
    description: "Nebulance (NBL) is a ratioless Private Torrent Tracker for TV",
    language: "en-US",
    links: &["https://nebulance.io/"],
    legacy: &[],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &["native-force-save", "native-add-empty", "rows-left-out", "nebulance-out-of-range"],
    pages: true,
    lengths: &[],
    query_limit: None,
};

/// Least time between two requests: Prowlarr's default (Nebulance sets none of its own).
pub const SPACING: Duration = Duration::from_secs(2);

/// What the caps offer, and `per_page` without the app's limit.
const PAGE: u32 = 100;

/// The site's categories (its id, the standard category), in Prowlarr's order. No custom
/// categories: Prowlarr's mappings have no names (observed `cats-b`: 100003 asks nothing).
const CATEGORIES: &[(&str, u32)] = &[("1", 5000), ("2", 5030), ("3", 5040), ("4", 5045)];

/// Seed times Prowlarr states: 120 hours for a season, 24 for anything else.
const SEASON_SEED_TIME: u64 = 432_000;
const SEED_TIME: u64 = 86_400;

#[derive(Debug)]
pub struct Nebulance {
    pub(crate) base: String,
    key: String,
    pub(crate) caps: Caps,
}

impl Nebulance {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> Nebulance {
        let mappings = CATEGORIES
            .iter()
            .map(|&(tracker, standard)| Mapping {
                tracker: tracker.to_string(),
                standard,
                custom: None,
                desc: None,
                default: false,
            })
            .collect();
        let caps = Caps {
            limits: Some((PAGE, PAGE)),
            search: Mode { params: vec!["q"] },
            tv: Mode { params: vec!["q", "season", "ep", "imdbid", "tvmazeid"] },
            raw_search: true,
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        // The key as given, spaces too (observed `key-spaces`).
        Nebulance { base, key: get("apiKey").to_string(), caps }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        vec![self.key.as_str()]
    }

    /// The search's address, or none when the site is not asked (observed `modes-*`: a movie,
    /// music or book search; an id or category the caps lack; a season without a term or id; a
    /// term of one or two characters).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) || !matches!(q.kind, SearchType::Search | SearchType::Tv) {
            return None;
        }
        let term = term::sanitized(q.q.as_deref().unwrap_or("")).trim().to_string();
        // Prowlarr's `NameValueCollection`: a key set again keeps its place.
        let mut params: Vec<(&str, String)> = vec![("action", "search".into()), ("age", ">0".into())];
        let set = |params: &mut Vec<(&str, String)>, k: &'static str, v: String| match params
            .iter_mut()
            .find(|(x, _)| *x == k)
        {
            Some(p) => p.1 = v,
            None => params.push((k, v)),
        };
        if q.kind == SearchType::Tv {
            if let Some(id) = term::number(q.tvmazeid.as_deref()) {
                set(&mut params, "tvmaze", id.to_string());
            } else if let Some(id) = term::imdb(q) {
                set(&mut params, "imdb", id);
            }
        }
        if !term.is_empty() {
            set(&mut params, "release", term.clone());
        }
        if q.kind == SearchType::Tv {
            let season = q.season.as_deref().and_then(|s| s.trim().parse::<i32>().ok());
            let ep = q.ep.as_deref().filter(|e| !e.trim().is_empty());
            match season.zip(ep).and_then(|(s, e)| crate::btn::daily(s, e).map(|(m, d)| (s, m, d))) {
                Some((y, m, d)) => {
                    if !term.is_empty() {
                        set(&mut params, "name", term.clone());
                    }
                    set(&mut params, "release", format!("{y:04}.{m:02}.{d:02}"));
                }
                None => {
                    if let Some(s) = season {
                        set(&mut params, "season", s.to_string());
                    }
                    if let Some(e) = ep.and_then(parse_int32) {
                        set(&mut params, "episode", e.to_string());
                    }
                }
            }
            let has = |k: &str| params.iter().any(|(x, v)| *x == k && !v.trim().is_empty());
            if (has("season") || has("episode")) && !["name", "release", "tvmaze", "imdb"].iter().any(|k| has(k)) {
                return None;
            }
        }
        // A name or release of one or two characters (UTF-16 units) is refused by the API.
        if params.iter().any(|(k, v)| matches!(*k, "name" | "release") && (1..=2).contains(&v.encode_utf16().count())) {
            return None;
        }
        params.push(("api_key", self.key.clone()));
        params.push(("per_page", q.limit.unwrap_or(PAGE).to_string()));
        if let (Some(limit), Some(offset)) = (q.limit.filter(|&l| l > 0), q.offset.filter(|&o| o > 0)) {
            params.push(("page", (offset / limit).to_string()));
        }
        let mut url = format!("{}api.php?", self.base);
        for (k, v) in &params {
            push_pair(&mut url, k, v);
        }
        Some(url)
    }

    pub(crate) fn search<'a>(&'a self, query: &Query) -> SearchRun<'a> {
        let url = self.search_url(query);
        SearchRun {
            t: self,
            state: if url.is_some() { State::Ask } else { State::Done },
            url,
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

/// A Nebulance search in progress: one request (observed `e401`: a 401 is not asked again); a
/// 5xx is asked three times by the transport, as any search's GET (`e500`, `e503`).
pub struct SearchRun<'a> {
    t: &'a Nebulance,
    url: Option<String>,
    state: State,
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
            State::Wait => panic!("Nebulance: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert_eq!(self.state, State::Wait, "Nebulance: an answer nobody asked for");
        self.state = State::Done;
        self.result = Some(match resp.status {
            200 => read(self.t, &resp.body, &self.categories),
            s => Err(SearchError::Status(s)),
        });
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// The answer's releases, in the site's order.
fn read(t: &Nebulance, body: &[u8], requested: &[u32]) -> Result<Outcome, SearchError> {
    let answer =
        parse(body).map_err(|e| SearchError::Response(format!("Unexpected response from indexer request: {e}")))?;
    if let Some(error) = answer.error {
        return Err(SearchError::Response(format!(
            "Indexer API call returned an error [{}]",
            error.unwrap_or_default()
        )));
    }
    let torrents = match answer.items {
        Some(items) if answer.total != 0 => items,
        _ => return Ok(Outcome::default()),
    };
    let mut releases = Releases::default();
    releases.reserve(torrents.len(), 256);
    let mut rows = Rows::default();
    for r in torrents {
        if let Some(Some((release, peers))) = rows.count(torrent(t, r, requested))? {
            releases.push_with_peers(&release, peers);
        }
    }
    rows.end(releases)
}

/// The answer read as System.Text.Json reads it with Prowlarr's settings: trailing commas allowed
/// (observed `trailing-comma`), comments and a BOM not (`comment`, `bom`).
fn parse(body: &[u8]) -> Result<Answer, serde_json::Error> {
    crate::strict::from_slice_trailing(body)
}

/// A torrent's release and peers; none when the requested categories drop it. A torrent Prowlarr
/// cannot convert ([`SearchError::Row`]: a value of the wrong kind, no release name, category or
/// date, a date or IMDb id it cannot read, no file list, no title, a relative link) is left out
/// and the others kept (Prowlarr fails the search).
fn torrent(
    t: &Nebulance,
    r: Result<Torrent, String>,
    requested: &[u32],
) -> Result<Option<(Release, Option<u64>)>, SearchError> {
    let r = r.map_err(SearchError::Row)?;
    let rls = r.rls_name.ok_or_else(|| SearchError::Row("a torrent without its release name".into()))?;
    let title = if rls.trim().is_empty() {
        r.group_name.ok_or_else(|| SearchError::Row("a torrent without a name".into()))?
    } else {
        rls.clone()
    };
    let cat = r.cat.ok_or_else(|| SearchError::Row("a torrent without its category".into()))?;
    let files = r.file_list.ok_or_else(|| SearchError::Row("a torrent without its file list".into()))?;
    let utc = r.rls_utc.ok_or_else(|| SearchError::Row("a torrent without its date".into()))?;
    let published =
        utc_date(&utc).ok_or_else(|| SearchError::Row(format!("a torrent's date {utc:?} is not a date")))?;
    let imdb = match &r.imdb_id {
        Some(text) if !text.trim().is_empty() => {
            imdb_id(text).ok_or_else(|| SearchError::Row(format!("a torrent's IMDb id {text:?} is not a number")))?
        }
        _ => None,
    };
    let download = match r.download.filter(|d| !d.is_empty()) {
        Some(d) if !is_absolute(&d) => return Err(SearchError::Row(format!("a torrent's link {d:?} is not absolute"))),
        d => d,
    };
    let category = tv_category(&rls);
    if !dredgr_engine::categories::wanted(&[category], requested) {
        return Ok(None);
    }
    let scene = r.tags.is_some_and(|tags| tags.iter().flatten().any(|x| x.eq_ignore_ascii_case("scene")));
    let details = format!("{}torrents.php?id={}", t.base, r.group_id);
    let release = Release {
        title: title.trim().to_string(),
        guid: Some(details.clone()),
        details: Some(details),
        download,
        categories: vec![category],
        size: Some(r.size),
        files: Some(files as u64),
        // Counts below 0 as 0 (EXPLAINED `nebulance-out-of-range`: Prowlarr writes them as given).
        grabs: Some(u64::try_from(r.snatch).unwrap_or(0)),
        seeders: Some(u64::try_from(r.seed).unwrap_or(0)),
        published,
        download_volume_factor: Some(0.0),
        upload_volume_factor: Some(1.0),
        minimum_ratio: Some(0.0),
        minimum_seed_time: Some(if cat.to_uppercase() == "SEASON" { SEASON_SEED_TIME } else { SEED_TIME }),
        imdb,
        tvmaze: r.tvmaze_id.and_then(|n| u64::try_from(n).ok()).filter(|&n| n > 0),
        tags: if scene { tags::SCENE } else { 0 },
        ..Release::default()
    };
    // The sum as it is, also beyond 2^31 (EXPLAINED `nebulance-out-of-range`: Prowlarr's wraps).
    Ok(Some((release, Some(u64::try_from(i64::from(r.seed) + i64::from(r.leech)).unwrap_or(0)))))
}

/// Whether a link is absolute as .NET's `Uri` takes one: a scheme first (observed
/// `download-relative`: Prowlarr fails the search).
fn is_absolute(link: &str) -> bool {
    let Some((scheme, _)) = link.split_once(':') else { return false };
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// The site's date as .NET's `DateTime.Parse` reads it with `AssumeUniversal`: in UTC unless it
/// names an offset (observed `utc-*`).
fn utc_date(text: &str) -> Option<Timestamp> {
    let utc = FixedZone(0);
    term::date(text, &Clock { now: Timestamp(0), zone: &utc })
}

/// An IMDb id as Prowlarr's `ParseUtil.GetImdbId` reads it: `^(?:tt)?(\d{1,8})$`; no match is
/// none, as is 0 (observed `rows`, `imdb-*`); digits of another script fail the torrent
/// (`imdb-wide`: `int.Parse` refuses them). `Err` as `None` from the caller: the outer `None`.
pub(crate) fn imdb_id(text: &str) -> Option<Option<u64>> {
    static IMDB: OnceLock<Regex> = OnceLock::new();
    let re = IMDB.get_or_init(|| Regex::new(r"^(?:tt)?(\d{1,8})$").expect("the IMDb pattern compiles"));
    let Ok(Some(caps)) = re.captures(text) else { return Some(None) };
    let digits = caps.get(1).unwrap_or("");
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(digits.parse::<u64>().ok().filter(|&n| n > 0))
}

/// The category Prowlarr's `TvCategoryFromQualityParser` gives a release name (the source,
/// resolution and codec it names; observed `rows`): TV/UHD 5045, TV/HD 5040, TV/SD 5030, TV
/// 5000. Each pattern's first match counts.
pub fn tv_category(name: &str) -> u32 {
    struct Patterns {
        source: Regex,
        resolution: Regex,
        codec: Regex,
        raw_hd: Regex,
        hr_ws: Regex,
    }
    static P: OnceLock<Patterns> = OnceLock::new();
    let p = P.get_or_init(|| {
        let re = |p: &str| Regex::new(p).expect("a quality pattern compiles");
        Patterns {
            source: re(r"(?i)\b(?:(BluRay|Blu-Ray|HDDVD|BD)|(WEB[-_. ]DL|WEBDL|WebRip|iTunesHD|WebHD)|(HDTV)|(BDRip)|(BRRip)|(DVD|DVDRip|NTSC|PAL|xvidvd)|(WS[-_. ]DSR|DSR)|(PDTV)|(SDTV)|(TVRip))\b"),
            resolution: re(r"(?i)\b(?:(480p|640x480|848x480)|(576p)|(720p|1280x720)|(1080p|1920x1080)|(2160p))\b"),
            codec: re(r"(?i)\b(?:(x264)|(h264)|(XvidHD)|(Xvid)|(divx))\b"),
            raw_hd: re(r"(?i)\b(?:TrollHD|RawHD|1080i[-_. ]HDTV|Raw[-_. ]HD|MPEG[-_. ]?2)\b"),
            hr_ws: re(r"(?i)hr[-_. ]ws"),
        }
    });
    let name = name.trim().replace('_', " ");
    let name = name.trim();
    let matched_groups = |re: &Regex| -> u16 {
        match re.captures(name) {
            Ok(Some(c)) => (1..re.group_count()).filter(|&i| c.get(i).is_some()).fold(0u16, |acc, i| acc | 1 << i),
            _ => 0,
        }
    };
    let (source, resolution, codec) =
        (matched_groups(&p.source), matched_groups(&p.resolution), matched_groups(&p.codec));
    let has = |set: u16, i: u16| set & (1 << i) != 0;
    const BLURAY: u16 = 1;
    const WEB: u16 = 2;
    const HDTV: u16 = 3;
    const BDRIP: u16 = 4;
    const BRRIP: u16 = 5;
    const DVD: u16 = 6;
    const DSR: u16 = 7;
    const PDTV: u16 = 8;
    const SDTV: u16 = 9;
    const TVRIP: u16 = 10;
    const P480: u16 = 1;
    const P576: u16 = 2;
    const P720: u16 = 3;
    const P1080: u16 = 4;
    const P2160: u16 = 5;
    const XVID: u16 = 4;
    const DIVX: u16 = 5;
    let (uhd, fhd, hd, sd480, sd576) = (
        has(resolution, P2160),
        has(resolution, P1080),
        has(resolution, P720),
        has(resolution, P480),
        has(resolution, P576),
    );
    const TV: u32 = 5000;
    const SD: u32 = 5030;
    const HD: u32 = 5040;
    const UHD: u32 = 5045;
    if has(source, WEB) {
        if uhd {
            return UHD;
        }
        if fhd || hd {
            return HD;
        }
        if sd480 {
            return SD;
        }
    }
    if has(source, HDTV) {
        return if uhd {
            UHD
        } else if fhd || hd {
            HD
        } else {
            SD
        };
    }
    if has(source, BLURAY) || has(source, BDRIP) || has(source, BRRIP) {
        if has(codec, XVID) || has(codec, DIVX) {
            return SD;
        }
        if uhd {
            return UHD;
        }
        if fhd || hd {
            return HD;
        }
        if sd480 || sd576 {
            return SD;
        }
    }
    if has(source, DVD) {
        return SD;
    }
    if has(source, PDTV) || has(source, SDTV) || has(source, DSR) || has(source, TVRIP) {
        return if p.hr_ws.is_match(name).unwrap_or(false) { HD } else { SD };
    }
    if p.raw_hd.is_match(name).unwrap_or(false) {
        return HD;
    }
    TV
}

/// The answer as Prowlarr's `NebulanceResponse` holds it.
#[derive(Default)]
struct Answer {
    total: i32,
    items: Option<Vec<Result<Torrent, String>>>,
    /// The site's error: its message, if any.
    error: Option<Option<String>>,
}

/// A torrent's fields as Prowlarr's `NebulanceTorrent` holds them; a missing value is the
/// type's default (a missing file list or tags list: empty).
struct Torrent {
    rls_name: Option<String>,
    cat: Option<String>,
    size: i64,
    seed: i32,
    leech: i32,
    snatch: i32,
    download: Option<String>,
    file_list: Option<usize>,
    group_name: Option<String>,
    group_id: i32,
    imdb_id: Option<String>,
    tvmaze_id: Option<i32>,
    rls_utc: Option<String>,
    tags: Option<Vec<Option<String>>>,
}

impl Default for Torrent {
    fn default() -> Self {
        Torrent {
            rls_name: None,
            cat: None,
            size: 0,
            seed: 0,
            leech: 0,
            snatch: 0,
            download: None,
            file_list: Some(0),
            group_name: None,
            group_id: 0,
            imdb_id: None,
            tvmaze_id: None,
            rls_utc: None,
            tags: Some(Vec::new()),
        }
    }
}

/// The list of torrents, or null; anything else fails.
struct Items(Option<Vec<Result<Torrent, String>>>);

impl<'de> serde::Deserialize<'de> for Items {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Items;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a list of torrents")
            }
            fn visit_unit<E>(self) -> Result<Items, E> {
                Ok(Items(None))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Items, A::Error> {
                let mut out = Vec::new();
                while let Some(Each(t)) = a.next_element::<Each<Torrent>>()? {
                    out.push(t);
                }
                Ok(Items(Some(out)))
            }
        }
        d.deserialize_any(V)
    }
}

/// The site's error: an object with its message, or null; anything else fails (observed
/// `error-200-text`).
struct Failure(Option<Option<String>>);

impl<'de> serde::Deserialize<'de> for Failure {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Failure;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("the site's error")
            }
            fn visit_unit<E>(self) -> Result<Failure, E> {
                Ok(Failure(None))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Failure, A::Error> {
                let mut message = None;
                while let Some(k) = key(&mut a)? {
                    if k == "message" {
                        message = a.next_value::<Strict>()?.text(&k)?;
                    } else {
                        a.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(Failure(Some(message)))
            }
        }
        d.deserialize_any(V)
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
                let mut answer = Answer::default();
                while let Some(k) = key(&mut a)? {
                    match k.as_str() {
                        "total_results" => answer.total = a.next_value::<Strict>()?.int32(&k)?,
                        "items" => answer.items = a.next_value::<Items>()?.0,
                        "error" => answer.error = a.next_value::<Failure>()?.0,
                        _ => {
                            a.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(answer)
            }
        }
        // `null` is no answer (Prowlarr: a null reference).
        d.deserialize_map(V)
    }
}

impl Row for Torrent {
    const WHAT: &'static str = "a torrent";
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A, w: &mut Wrong) -> Result<(), A::Error> {
        let t = self;
        match k {
            "rls_name" => t.rls_name = w.take(a.next_value::<Strict>()?.text(k)),
            "cat" => t.cat = w.take(a.next_value::<Strict>()?.text(k)),
            "size" => t.size = w.take(a.next_value::<Strict>()?.int64(k)),
            "seed" => t.seed = w.take(a.next_value::<Strict>()?.int32(k)),
            "leech" => t.leech = w.take(a.next_value::<Strict>()?.int32(k)),
            "snatch" => t.snatch = w.take(a.next_value::<Strict>()?.int32(k)),
            "download" => t.download = w.take(a.next_value::<Strict>()?.text(k)),
            "file_list" => t.file_list = w.take(a.next_value::<Texts>()?.0).map(|f| f.len()),
            "group_name" => t.group_name = w.take(a.next_value::<Strict>()?.text(k)),
            "group_id" => t.group_id = w.take(a.next_value::<Strict>()?.int32(k)),
            "imdb_id" => t.imdb_id = w.take(a.next_value::<Strict>()?.text(k)),
            "tvmaze_id" => {
                t.tvmaze_id = match a.next_value::<Strict>()? {
                    Strict::Null => None,
                    v => Some(w.take(v.int32(k))),
                }
            }
            "rls_utc" => t.rls_utc = w.take(a.next_value::<Strict>()?.text(k)),
            "tags" => t.tags = w.take(a.next_value::<Texts>()?.0),
            _ => {
                a.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use dredgr_engine::search::Unread;

    use super::*;

    const KEY: &str = "dredgr-apikey-fake-0000-0001";

    fn nbl() -> Nebulance {
        Nebulance::new("https://nbl.test/".into(), |n| if n == "apiKey" { KEY } else { "" })
    }

    fn q(kind: SearchType, text: &str) -> Query {
        Query { kind, q: Some(text.into()), ..Query::default() }
    }

    /// The query string after `api.php?`, before `api_key` (observed `modes-*`, `paging`,
    /// `cats-*`).
    #[test]
    fn the_search_is_prowlarrs() {
        let t = nbl();
        let s = |v: &str| Some(v.to_string());
        let tv = |text: &str, season: Option<&str>, ep: Option<&str>| Query {
            season: season.map(Into::into),
            ep: ep.map(Into::into),
            ..q(SearchType::Tv, text)
        };
        let cases: &[(Query, Option<&str>)] = &[
            (q(SearchType::Search, ""), Some("")),
            (q(SearchType::Search, "Some Show"), Some("&release=Some+Show")),
            (
                q(SearchType::Search, "Café & co +1 \"quoted\" a’b–c 100%"),
                Some("&release=Caf%C3%A9++co+%2B1+quoted+a%27b-c+100%25"),
            ),
            (q(SearchType::Search, "  lead  and   trail  "), Some("&release=lead++and+++trail")),
            (q(SearchType::Search, "ab"), None),
            (q(SearchType::Search, "abc"), Some("&release=abc")),
            (q(SearchType::Search, "日本"), None),
            (q(SearchType::Search, "ab!!!"), None),
            (q(SearchType::Movie, "Some Film"), None),
            (q(SearchType::Music, "Some Album"), None),
            (q(SearchType::Book, "Some Book"), None),
            (q(SearchType::Tv, ""), Some("")),
            (tv("Some Show", Some("1"), None), Some("&release=Some+Show&season=1")),
            (tv("Some Show", Some("1"), Some("2")), Some("&release=Some+Show&season=1&episode=2")),
            (tv("Some Show", None, Some("2")), Some("&release=Some+Show&episode=2")),
            (tv("Some Show", Some("1"), Some("2a")), Some("&release=Some+Show&season=1")),
            (tv("Some Show", Some("1"), Some("+02")), Some("&release=Some+Show&season=1&episode=2")),
            (tv("Some Show", Some("1"), Some("-1")), Some("&release=Some+Show&season=1&episode=-1")),
            (tv("Some Show", Some("0"), None), Some("&release=Some+Show&season=0")),
            (tv("", Some("3"), Some("4")), None),
            (tv("Some Show", Some("2024"), Some("11/05")), Some("&release=2024.11.05&name=Some+Show")),
            (tv("", Some("2024"), Some("11/05")), Some("&release=2024.11.05")),
            (tv("Some Show", Some("2024"), Some("13/45")), Some("&release=Some+Show&season=2024")),
            (tv("ab", Some("2024"), Some("11/05")), None),
            (tv("ab", Some("1"), None), None),
            (
                Query { imdbid: s("tt0320037"), ..tv("", Some("2024"), Some("11/05")) },
                Some("&imdb=tt0320037&release=2024.11.05"),
            ),
            (
                Query { imdbid: s("tt0320037"), ..tv("Some Show", None, None) },
                Some("&imdb=tt0320037&release=Some+Show"),
            ),
            (
                Query { imdbid: s("tt0320037"), ..tv("", Some("1"), Some("2")) },
                Some("&imdb=tt0320037&season=1&episode=2"),
            ),
            (Query { imdbid: s("320037"), ..tv("", None, None) }, Some("&imdb=tt0320037")),
            (Query { tvmazeid: s("83"), ..tv("", Some("1"), None) }, Some("&tvmaze=83&season=1")),
            (
                Query { tvmazeid: s("83"), imdbid: s("tt0320037"), ..tv("Some Show", None, None) },
                Some("&tvmaze=83&release=Some+Show"),
            ),
            (Query { tvmazeid: s("0"), imdbid: s("tt0320037"), ..tv("", None, None) }, Some("&imdb=tt0320037")),
            (Query { tvdbid: s("71998"), ..tv("Some Show", None, None) }, None),
            (Query { categories: vec![2000], ..q(SearchType::Search, "") }, None),
            (Query { categories: vec![100_003], ..q(SearchType::Search, "") }, None),
            (Query { categories: vec![2000, 5040], ..q(SearchType::Search, "") }, Some("")),
        ];
        for (query, want) in cases {
            let got = t.search_url(query).map(|u| {
                let rest = u
                    .strip_prefix("https://nbl.test/api.php?action=search&age=%3E0")
                    .expect("the API's path")
                    .to_string();
                rest.strip_suffix(&format!("&api_key={KEY}&per_page=100")).expect("the key and page size").to_string()
            });
            assert_eq!(got.as_deref(), *want, "{query:?}");
        }
        let page = |limit: Option<u32>, offset: Option<u32>| {
            t.search_url(&Query { limit, offset, ..q(SearchType::Search, "") })
                .expect("asked")
                .split_once("&api_key=")
                .map(|(_, rest)| rest.to_string())
                .expect("the key")
        };
        assert_eq!(page(Some(20), Some(40)), format!("{KEY}&per_page=20&page=2"));
        assert_eq!(page(None, Some(50)), format!("{KEY}&per_page=100"));
        assert_eq!(page(Some(0), Some(50)), format!("{KEY}&per_page=0"));
        assert_eq!(page(Some(100), Some(1)), format!("{KEY}&per_page=100&page=0"));
        assert_eq!(page(Some(30), Some(70)), format!("{KEY}&per_page=30&page=2"));
        assert_eq!(page(Some(500), None), format!("{KEY}&per_page=500"));
        let spaced = Nebulance::new("https://nbl.test/".into(), |_| " a&b+é ");
        assert!(spaced.search_url(&q(SearchType::Search, "")).expect("asked").contains("&api_key=+a%26b%2B%C3%A9+&"));
    }

    /// Prowlarr's guess of a release's category from its name (observed `rows`).
    #[test]
    fn categories_are_guessed_from_the_name() {
        for (name, want) in [
            ("Some.Show.S01E02.1080p.WEB-DL.DD5.1.H.264-GRP", 5040),
            ("Some.Show.S01.2160p.WEB-DL.DDP5.1.HEVC-GRP", 5045),
            ("Some.Show.S01E03.480p.WEBRip.x264-GRP", 5030),
            ("Other.Show.S02E01.WEB-DL-GRP", 5000),
            ("Other.Show.S02E02.720p.HDTV.x264-GRP", 5040),
            ("Other.Show.S02E03.HDTV.x264-GRP", 5030),
            ("Other.Show.S02E04.1080i.HDTV.MPEG2-GRP", 5030),
            ("Old.Show.S03.BluRay.XviD-GRP", 5030),
            ("Old.Show.S03.2160p.BluRay.x265-GRP", 5045),
            ("Old_Show_S03E01_576p_BDRip", 5030),
            ("Old.Show.S04.DVDRip.XviD-GRP", 5030),
            ("Old.Show.S04E02.PDTV.hr.ws-GRP", 5040),
            ("Old.Show.S04E03.DSR.x264-GRP", 5030),
            ("Raw.Show.S01E01.RawHD-GRP", 5040),
            ("Plain Show S01E01", 5000),
            ("Mixed.Show.S01E01.DVD.WEB-DL.1080p-GRP", 5030),
            ("Some.Show.S01E04.1920x1080.WEBDL-GRP", 5040),
            ("", 5000),
            ("   ", 5000),
            ("  Some.Show.S01E02.720p.HDTV-GRP  ", 5040),
        ] {
            assert_eq!(tv_category(name), want, "{name}");
        }
    }

    fn torrent(id: u32, extra: &str) -> String {
        format!(
            r#"{{"rls_name":"Some.Show.S01E0{id}.1080p.WEB-DL-GRP","cat":"Episode","size":10,"seed":25,"leech":4,"snatch":140,"download":"https://nbl.test/torrents.php?action=download&id={id}","file_list":["a","b"],"group_name":"Some Show","group_id":{id},"imdb_id":"tt0320037","tvmaze_id":83,"rls_utc":"2026-11-10 12:34:56","tags":["hd"]{extra}}}"#
        )
    }

    fn answer(rows: &[String]) -> String {
        format!(r#"{{"total_results":{},"items":[{}]}}"#, rows.len(), rows.join(","))
    }

    fn read_page(body: &str) -> Result<Vec<Release>, SearchError> {
        read(&nbl(), body.as_bytes(), &[]).map(|r| r.releases.iter().map(|r| r.to_owned()).collect())
    }

    /// Rows and their conversions (observed `rows` and the variant groups).
    #[test]
    fn rows_are_read_as_prowlarr_reads_them() {
        let one = |extra: &str| read_page(&answer(&[torrent(1, extra)])).expect("read").remove(0);
        let r = one("");
        assert_eq!(
            (r.guid.as_deref(), r.details.as_deref(), r.download.as_deref()),
            (
                Some("https://nbl.test/torrents.php?id=1"),
                Some("https://nbl.test/torrents.php?id=1"),
                Some("https://nbl.test/torrents.php?action=download&id=1")
            )
        );
        assert_eq!(
            (r.categories.as_slice(), r.imdb, r.tvmaze, r.files, r.grabs, r.seeders, r.size),
            (&[5040][..], Some(320_037), Some(83), Some(2), Some(140), Some(25), Some(10))
        );
        assert_eq!(r.published.0, 1_794_314_096);
        assert_eq!(
            (r.minimum_ratio, r.minimum_seed_time, r.download_volume_factor, r.upload_volume_factor, r.tags),
            (Some(0.0), Some(SEED_TIME), Some(0.0), Some(1.0), 0)
        );
        assert_eq!(one(r#","cat":"season""#).minimum_seed_time, Some(SEASON_SEED_TIME));
        assert_eq!(one(r#","cat":"Pack""#).minimum_seed_time, Some(SEED_TIME));
        assert_eq!(one(r#","tags":["x","SCENE"]"#).tags, tags::SCENE);
        assert_eq!(
            (one(r#","tags":["scenery"]"#).tags, one(r#","tags":null"#).tags, one(r#","tags":[null,"scene"]"#).tags),
            (0, 0, tags::SCENE)
        );
        assert_eq!(one(r#","rls_name":"","group_name":" Group ""#).title, "Group");
        assert_eq!(one(r#","rls_name":"   ""#).categories, [5000]);
        assert_eq!(one(r#","rls_name":"  Some.Show.S01E02.720p.HDTV-GRP  ""#).title, "Some.Show.S01E02.720p.HDTV-GRP");
        assert_eq!(one(r#","group_name":null"#).title, "Some.Show.S01E01.1080p.WEB-DL-GRP");
        for (imdb, want) in [
            (r#""0320037""#, Some(320_037)),
            (r#""tt12345678""#, Some(12_345_678)),
            (r#""tt123456789""#, None),
            (r#""TT0320037""#, None),
            (r#"" tt0320037""#, None),
            (r#""tt0320037 ""#, None),
            (r#""tt+320037""#, None),
            (r#""tt0000000""#, None),
            (r#""""#, None),
            ("null", None),
        ] {
            assert_eq!(one(&format!(r#","imdb_id":{imdb}"#)).imdb, want, "{imdb}");
        }
        for (maze, want) in [("null", None), ("0", None), ("-4", None)] {
            assert_eq!(one(&format!(r#","tvmaze_id":{maze}"#)).tvmaze, want, "{maze}");
        }
        for (date, want) in [
            ("2026-11-10T12:34:56", 1_794_314_096),
            ("2026-11-10T12:34:56Z", 1_794_314_096),
            ("2026-11-10 12:34:56 +01:00", 1_794_314_096 - 3600),
            ("2026-11-10", 1_794_268_800),
            ("2026-11-10 12:34:56.789", 1_794_314_096),
        ] {
            assert_eq!(one(&format!(r#","rls_utc":"{date}""#)).published.0, want, "{date}");
        }
        let neg = one(r#","seed":-3,"snatch":-1,"size":-5,"group_id":-1"#);
        assert_eq!(
            (neg.seeders, neg.grabs, neg.size, neg.guid.as_deref()),
            (Some(0), Some(0), Some(-5), Some("https://nbl.test/torrents.php?id=-1"))
        );
        assert_eq!((one(r#","download":null"#).download, one(r#","download":"""#).download), (None, None));
        assert_eq!((one(r#","file_list":[]"#).files, one(r#","file_list":["a",null,"c"]"#).files), (Some(0), Some(3)));
        let missing: Release = read_page(
            r#"{"total_results":1,"items":[{"rls_name":"x 1080p WEB-DL","cat":"Episode","rls_utc":"2026-11-10"}]}"#,
        )
        .expect("read")
        .remove(0);
        assert_eq!(
            (missing.files, missing.seeders, missing.size, missing.imdb, missing.tvmaze, missing.guid.as_deref()),
            (Some(0), Some(0), Some(0), None, None, Some("https://nbl.test/torrents.php?id=0"))
        );
        assert_eq!(
            read_page(&answer(&[torrent(1, "").to_uppercase().replace("HTTPS://NBL.TEST/", "https://nbl.test/")]))
                .expect("read")[0]
                .grabs,
            Some(140),
            "keys without case"
        );
        assert_eq!(one(r#","rls_name":"Last 720p HDTV""#).title, "Last 720p HDTV", "a key twice: the last");
    }

    /// The answer's shapes (observed, the failing groups).
    #[test]
    fn answers_are_told_apart() {
        let few = answer(&[torrent(1, ""), torrent(2, "")]);
        let count = |body: &str| read_page(body).map(|r| r.len());
        assert_eq!(count(&few).expect("read"), 2);
        for (body, n) in [
            (format!(r#"{{"error":null,"total_results":1,"items":[{}]}}"#, torrent(1, "")), 1),
            (r#"{"result":"Invalid API key"}"#.to_string(), 0),
            ("{}".to_string(), 0),
            (format!(r#"{{"total_results":0,"items":[{}]}}"#, torrent(1, "")), 0),
            (format!(r#"{{"total_results":250,"items":[{}]}}"#, torrent(1, "")), 1),
            (format!(r#"{{"items":[{}]}}"#, torrent(1, "")), 0),
            (r#"{"total_results":3,"items":null}"#.to_string(), 0),
            (r#"{"total_results":3,"items":[]}"#.to_string(), 0),
            (format!(r#"{{"total_results":1,"items":[{},],}}"#, torrent(1, "")), 1),
            (format!("{{\"total_results\":1 ,\n\"items\":[{} ,\n] , }}", torrent(1, "")), 1),
        ] {
            assert_eq!(count(&body).expect("read"), n, "{body}");
        }
        for bad in [
            r#"{"error":{"message":"Invalid API key"}}"#.to_string(),
            r#"{"error":"Invalid API key"}"#.to_string(),
            r#"{"error":{}}"#.to_string(),
            format!(r#"{{"error":{{"message":"Partial"}},"total_results":1,"items":[{}]}}"#, torrent(1, "")),
            "[]".to_string(),
            String::new(),
            "null".to_string(),
            r#"{"total_results": 1, "#.to_string(),
            format!(r#"{{"total_results":"one","items":[{}]}}"#, torrent(1, "")),
            format!(r#"{{"total_results":1,"items":{{"a":{}}}}}"#, torrent(1, "")),
            format!("{{\"total_results\":1, /* c */ \"items\":[{}]}}", torrent(1, "")),
            format!("\u{feff}{few}"),
            r#"{"total_results":1,"items":[,]}"#.to_string(),
            r#"{"total_results":1,"items":[],,}"#.to_string(),
        ] {
            assert!(count(&bad).is_err(), "{bad}");
        }
        let Err(SearchError::Response(m)) = read_page(r#"{"error":{"code":-32001,"message":"Invalid API key"}}"#)
        else {
            panic!("refused")
        };
        assert_eq!(m, "Indexer API call returned an error [Invalid API key]");
        let Err(SearchError::Response(m)) = read_page(r#"{"error":{}}"#) else { panic!("refused") };
        assert_eq!(m, "Indexer API call returned an error []");
        assert_eq!(
            crate::strict::without_trailing_commas(br#"{"a":"x,]","b":[1,]}"#).as_deref(),
            Some(&br#"{"a":"x,]","b":[1]}"#[..])
        );
        assert_eq!(crate::strict::without_trailing_commas(br#"{"a":"\",}"}"#), None);
    }

    #[test]
    fn failures_are_asked_once() {
        let t = nbl();
        let asks = |status: u16| {
            let mut n = 0;
            let r = crate::run_blocking(
                super::super::NativeRun(super::super::Inner::Nebulance(
                    t.search(&q(SearchType::Search, "Some Show")),
                    &mut dredgr_engine::login::Session::default(),
                )),
                |req| {
                    assert_eq!((req.method, req.url.as_str()), (Method::Get, format!("https://nbl.test/api.php?action=search&age=%3E0&release=Some+Show&api_key={KEY}&per_page=100").as_str()));
                    assert_eq!(req.headers, [("Accept".to_string(), "application/json".to_string())]);
                    n += 1;
                    Response { status, headers: Vec::new(), body: Vec::new() }
                },
            );
            (n, r.err())
        };
        for status in [401, 403, 404, 429, 503] {
            assert_eq!(asks(status), (1, Some(SearchError::Status(status))));
        }
    }

    /// A torrent that cannot be read is left out and the others kept; one dropped by the
    /// requested categories counts as read.
    #[test]
    fn a_torrent_that_cannot_be_read_is_left_out() {
        let body = answer(&[
            torrent(1, ""),
            torrent(2, r#","rls_utc":"yesterday""#),
            torrent(3, r#","rls_name":null"#),
            torrent(4, r#","cat":null"#),
            torrent(5, r#","file_list":null"#),
            torrent(6, r#","imdb_id":"tt٣٢٠٠٣٧""#),
            torrent(7, r#","download":"torrents.php?id=7""#),
            torrent(8, r#","rls_name":"","group_name":null"#),
            torrent(9, ""),
        ]);
        let got = read(&nbl(), body.as_bytes(), &[]).expect("read");
        assert_eq!(
            got.releases.iter().map(|r| r.title().to_string()).collect::<Vec<_>>(),
            ["Some.Show.S01E01.1080p.WEB-DL-GRP", "Some.Show.S01E09.1080p.WEB-DL-GRP"]
        );
        assert_eq!(
            got.unread,
            Some(Unread { rows: 7, first: "row 1: a torrent's date \"yesterday\" is not a date".into() })
        );
        let hd = read(
            &nbl(),
            answer(&[torrent(1, ""), torrent(2, r#","rls_name":"Show S01E02 HDTV""#)]).as_bytes(),
            &[5040],
        )
        .expect("read");
        assert_eq!((hd.releases.len(), hd.unread), (1, None));
        assert_eq!(read(&nbl(), answer(&[torrent(1, "")]).as_bytes(), &[5000]).expect("read").releases.len(), 1);
        // A value of the wrong kind (Prowlarr, System.Text.Json: the answer fails) leaves out its
        // torrent, inside a list of texts too; the torrents after it are read.
        for bad in [
            r#","rls_name":42"#,
            r#","group_name":7"#,
            r#","cat":2"#,
            r#","size":"1 GB""#,
            r#","size":5.5"#,
            r#","size":null"#,
            r#","seed":"thirty""#,
            r#","seed":null"#,
            r#","seed":3.0"#,
            r#","leech":3000000000"#,
            r#","snatch":null"#,
            r#","file_list":[1,2]"#,
            r#","file_list":{"a":"b"}"#,
            r#","group_id":"five""#,
            r#","group_id":4000000000"#,
            r#","group_id":null"#,
            r#","imdb_id":320037"#,
            r#","tvmaze_id":"eighty""#,
            r#","tvmaze_id":83.5"#,
            r#","tvmaze_id":3000000000"#,
            r#","rls_utc":1762770000"#,
            r#","tags":"scene""#,
            r#","tags":[1]"#,
        ] {
            let got = read(&nbl(), answer(&[torrent(1, bad), torrent(2, "")]).as_bytes(), &[]).expect(bad);
            assert_eq!((got.releases.len(), got.unread.map(|u| u.rows)), (1, Some(1)), "{bad}");
            assert_eq!(
                got.releases.iter().next().map(|r| r.title().to_string()).as_deref(),
                Some("Some.Show.S01E02.1080p.WEB-DL-GRP"),
                "{bad}"
            );
            assert!(
                matches!(read(&nbl(), answer(&[torrent(1, bad)]).as_bytes(), &[]), Err(SearchError::Row(_))),
                "{bad}"
            );
        }
        let kinds = read(
            &nbl(),
            format!(r#"{{"total_results":4,"items":[null,{},42,["x"]]}}"#, torrent(2, r#","seed":"thirty""#))
                .as_bytes(),
            &[],
        );
        assert!(matches!(&kinds, Err(SearchError::Row(m)) if m == "a torrent is not an object, null"), "{kinds:?}");
        let got = read(
            &nbl(),
            answer(&[torrent(1, r#","seed":"thirty""#), "{}".into(), torrent(3, r#","tags":[1,"x"]"#), torrent(4, "")])
                .as_bytes(),
            &[],
        )
        .expect("read");
        assert_eq!(got.unread, Some(Unread { rows: 3, first: "row 0: `seed` is not a whole number".into() }));
        assert!(
            matches!(
                read(&nbl(), answer(&[torrent(1, r#","seed":3x"#), torrent(2, "")]).as_bytes(), &[]),
                Err(SearchError::Response(_))
            ),
            "broken JSON in a torrent fails the answer"
        );
    }
}
