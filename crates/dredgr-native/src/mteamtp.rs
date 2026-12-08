//! M-Team - TP, whose protocol Prowlarr 2.7.0.5723's `Indexers/Definitions/MTeamTp.cs`
//! speaks (read as data, the custom-code rule); no API documentation could be read without an
//! account. Checked against Prowlarr in the mock: goldens `native/mteamtp.json` and
//! `mteamtp-clock.json` (`cargo xt compare native mteamtp`), replayed by
//! `compare_native::replay` (the site at names over HTTPS through a proxy).
//!
//! - The API is at another host than the site: `https://api.` and the base URL past its first
//!   dot ([`api_of`]; `https://kp.m-team.cc/` asks `https://api.m-team.cc/`), always HTTPS.
//! - No login: every search is `POST <api>api/torrent/search` with the key in `x-api-key`
//!   (trimmed, as .NET sends a header; one outside ASCII is refused at the add, as Prowlarr's
//!   client refuses to send it), a fixed browser agent, and an indented JSON body: `mode`,
//!   `categories`, then `discount` (freeleech only), `imdb`, `keyword` when set, page 1 of 100.
//!   A basic or movie search asking for adult categories asks again for them (`mode: adult`),
//!   as Whisparr v3's movie feed needs; no other search does. Searches past the first page ask nothing (`pages: false`).
//! - Answer: `{"code", "message", "data": {"data": [..]}}` read as System.Text.Json reads it
//!   (keys without case, trailing commas, every value a text); no torrents and a message other
//!   than `SUCCESS` fail with the site's message. Rows newest first by the status's date, read
//!   as UTC+8 in exactly `yyyy-MM-dd HH:mm:ss`; one without a readable date last, dated by the
//!   search. A torrent of no known category or with a blank name is dropped (as Prowlarr); one
//!   Prowlarr cannot convert (an id, count or size that is no number, no name, no status, a
//!   value of the wrong kind, null) is left out (`rows-left-out`).
//! - A grab: `POST <link>` (the token, no body), its `data` the file's address, then that file
//!   with the agent only. A token answered otherwise than 2xx or 429, or an address that is not
//!   absolute, fails the grab without a back-off (observed `token-401`, `token-500`,
//!   `token-relative`); a token that is not JSON or names no address backs off (`token-html`,
//!   `token-empty`).

use std::fmt;
use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::date::{Clock, Timestamp, days_from_civil};
use dredgr_engine::definition::Privacy;
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Grabbed, Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};
use serde::de::{Deserializer, IgnoredAny, MapAccess, Visitor};

use crate::btn::push_json_string;
use crate::lenient::{parse_int32, parse_int64};
use crate::strict::{List, Nested, Row, Strict, Wrong, key};
use crate::{Rows, Setting, SettingKind, Spec, term};

const SETTINGS: &[Setting] = &[
    Setting {
        name: "apiKey",
        label: "API Key",
        kind: SettingKind::Password,
        help: "API Key from the Site (Found in User Control Panel => Laboratory)",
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
    id: "mteamtp",
    name: "M-Team - TP",
    implementation: "MTeamTp",
    description: "M-Team TP (MTTP) is a CHINESE Private Torrent Tracker for HD MOVIES / TV / 3X",
    language: "zh-CN",
    links: &["https://kp.m-team.cc/", "https://tp.m-team.cc/", "https://pt.m-team.cc/"],
    legacy: &[],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &["native-force-save", "native-add-empty", "rows-left-out", "mteamtp-out-of-range", "mteamtp-magnet"],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Least time between two requests: Prowlarr's rate limit for M-Team.
pub const SPACING: Duration = Duration::from_secs(5);

/// The browser agent every request carries (Prowlarr's, observed: searches, tokens, files).
pub const AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/87.0.4280.88 Safari/537.35";

/// What the caps offer, and the page always asked.
const PAGE: u32 = 100;

/// Times a search's request is asked when it fails with a 5xx (observed `e500`, `e503`: three).
const ASKS_5XX: u32 = 3;

/// Redirects a file's link may take.
const MAX_GRAB_REDIRECTS: u32 = 4;

/// The site's categories (its id, the standard category, its name), in Prowlarr's order; each
/// also offered as its custom category. The adult ones last, from [`ADULT_FROM`].
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("401", 2030, "Movie(電影)/SD"),
    ("419", 2040, "Movie(電影)/HD"),
    ("420", 2070, "Movie(電影)/DVDiSo"),
    ("421", 2050, "Movie(電影)/Blu-Ray"),
    ("439", 2040, "Movie(電影)/Remux"),
    ("403", 5030, "TV Series(影劇/綜藝)/SD"),
    ("402", 5040, "TV Series(影劇/綜藝)/HD"),
    ("438", 5040, "TV Series(影劇/綜藝)/BD"),
    ("435", 5030, "TV Series(影劇/綜藝)/DVDiSo"),
    ("404", 5080, "紀錄教育"),
    ("434", 3000, "Music(無損)"),
    ("406", 3020, "MV(演唱)"),
    ("423", 4050, "PCGame(PC遊戲)"),
    ("448", 1090, "TvGame(TV遊戲)"),
    ("405", 5070, "Anime(動畫)"),
    ("453", 5070, "Anime(動畫)/BluRay"),
    ("407", 5060, "Sports(運動)"),
    ("427", 7020, "Study/Edu ebook(教育書面)"),
    ("422", 4010, "Software(軟體)"),
    ("442", 3030, "Study/Edu audio(教育音檔)"),
    ("451", 2020, "教育影片"),
    ("409", 8000, "Misc(其他)"),
    ("410", 6000, "AV(有碼)/HD Censored"),
    ("424", 6080, "AV(有碼)/SD Censored"),
    ("437", 6010, "AV(有碼)/DVDiSo Censored"),
    ("431", 6000, "AV(有碼)/Blu-Ray Censored"),
    ("429", 6000, "AV(無碼)/HD Uncensored"),
    ("430", 6080, "AV(無碼)/SD Uncensored"),
    ("426", 6010, "AV(無碼)/DVDiSo Uncensored"),
    ("432", 6000, "AV(無碼)/Blu-Ray Uncensored"),
    ("436", 6000, "AV(網站)/0Day"),
    ("440", 6000, "AV(Gay)/HD"),
    ("425", 6000, "IV(寫真影集)/Video Collection"),
    ("433", 6060, "IV(寫真圖集)/Picture Collection"),
    ("411", 6000, "H-Game(遊戲)"),
    ("412", 6000, "H-Anime(動畫)"),
    ("413", 6000, "H-Comic(漫畫)"),
];

/// Where the adult categories start in [`CATEGORIES`]: those asked for in a request of their own.
const ADULT_FROM: usize = 22;

/// The API's address for a site at `base`: `https://api.` and the base URL past its first dot
/// (Prowlarr's rule, the port and path kept); none when it has no dot.
pub fn api_of(base: &str) -> Option<String> {
    base.split_once('.').map(|(_, rest)| format!("https://api.{rest}"))
}

#[derive(Debug)]
pub struct MTeamTp {
    pub(crate) base: String,
    /// The API's address, with a trailing slash ([`api_of`]).
    api: String,
    /// The key as the header sends it: trimmed.
    key: String,
    freeleech: bool,
    pub(crate) caps: Caps,
}

impl MTeamTp {
    /// Refused: a base URL without a dot (no API address can be made from it), a key with
    /// characters outside ASCII (Prowlarr's client refuses to send such a header, so the site is
    /// never asked; observed `key-wide`, refused even with `forceSave`).
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> Result<MTeamTp, String> {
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
        let api = api_of(&base).ok_or_else(|| {
            format!(
                "{}: the API's address is made from the base URL past its first dot, and {base} has none",
                SPEC.name
            )
        })?;
        let key = get("apiKey").trim_matches([' ', '\t']).to_string();
        if !key.is_ascii() {
            return Err(format!(
                "{}: setting apiKey has characters outside ASCII, which a request header cannot carry",
                SPEC.name
            ));
        }
        Ok(MTeamTp { base, api, key, freeleech: get("freeleechOnly") == "true", caps })
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        vec![self.key.as_str()]
    }

    /// The headers of a search (`json`: with its body's type) and of a token request.
    fn headers(&self, json: bool) -> Vec<(String, String)> {
        let mut h = vec![
            ("Accept".to_string(), "application/json".to_string()),
            ("x-api-key".into(), self.key.clone()),
            ("User-Agent".into(), AGENT.into()),
        ];
        if json {
            h.push(("Content-Type".into(), "application/json".into()));
        }
        h
    }

    /// The search's bodies in the order asked: the normal torrents', then the adult ones' (a
    /// basic or movie search asking for adult categories only); none when the site is not asked
    /// (observed `modes-d`, `cats-*`: an id or category the caps lack).
    pub fn bodies(&self, q: &Query) -> Vec<String> {
        if self.caps.answers_empty(q) {
            return Vec::new();
        }
        let words = term::sanitized(q.q.as_deref().unwrap_or(""));
        let (keyword, imdb) = match q.kind {
            SearchType::Tv => (format!("{} {}", words, crate::avistaz::episode_term(q, false)), term::imdb(q)),
            SearchType::Movie => (words, term::imdb(q)),
            _ => (words, None),
        };
        let mapped = self.caps.map.tracker_categories(&q.categories);
        let adult_ids: Vec<&str> = CATEGORIES[ADULT_FROM..].iter().map(|c| c.0).collect();
        let (adult, normal): (Vec<String>, Vec<String>) =
            mapped.iter().cloned().partition(|c| adult_ids.contains(&c.as_str()));
        let mut out = Vec::new();
        if mapped.is_empty() || !normal.is_empty() {
            out.push(self.body("normal", &normal, keyword.trim(), imdb.as_deref()));
        }
        if matches!(q.kind, SearchType::Search | SearchType::Movie) && !adult.is_empty() {
            out.push(self.body("adult", &adult, keyword.trim(), imdb.as_deref()));
        }
        out
    }

    /// A search's body as Prowlarr's writer indents it (Newtonsoft, two spaces, fields left out
    /// when unset).
    fn body(&self, mode: &str, categories: &[String], keyword: &str, imdb: Option<&str>) -> String {
        let mut out = String::with_capacity(160);
        out.push_str("{\n  \"mode\": \"");
        out.push_str(mode);
        out.push_str("\",\n  \"categories\": [");
        for (i, c) in categories.iter().enumerate() {
            out.push_str(if i == 0 { "\n    " } else { ",\n    " });
            push_json_string(&mut out, c);
        }
        out.push_str(if categories.is_empty() { "]" } else { "\n  ]" });
        let field = |out: &mut String, name: &str, value: &str| {
            out.push_str(",\n  \"");
            out.push_str(name);
            out.push_str("\": ");
            push_json_string(out, value);
        };
        if self.freeleech {
            field(&mut out, "discount", "FREE");
        }
        if let Some(id) = imdb.map(str::trim).filter(|i| !i.is_empty()) {
            field(&mut out, "imdb", id);
        }
        if !keyword.is_empty() {
            field(&mut out, "keyword", keyword);
        }
        out.push_str(",\n  \"pageNumber\": 1,\n  \"pageSize\": 100\n}");
        out
    }

    fn search_url(&self) -> String {
        format!("{}api/torrent/search", self.api)
    }

    pub(crate) fn search<'a>(&'a self, query: &Query, clock: Clock<'_>) -> SearchRun<'a> {
        let bodies = self.bodies(query);
        SearchRun {
            t: self,
            bodies,
            next: 0,
            asked: 0,
            waiting: false,
            releases: Releases::default(),
            rows: Rows::default(),
            error: None,
            categories: query.categories.clone(),
            now: clock.now,
        }
    }

    pub(crate) fn grab(&self, link: &str) -> GrabRun<'_> {
        GrabRun { t: self, url: link.to_string(), stage: Stage::Token, hops: 0, waiting: false, result: None }
    }
}

/// An M-Team search in progress: its requests one after the other, each asked again on a 5xx
/// (three times in all), any failing failing the search (observed `adult-fails`, `normal-fails`).
pub struct SearchRun<'a> {
    t: &'a MTeamTp,
    bodies: Vec<String>,
    next: usize,
    /// Times the current request was asked.
    asked: u32,
    waiting: bool,
    releases: Releases,
    rows: Rows,
    error: Option<SearchError>,
    categories: Vec<u32>,
    now: Timestamp,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        assert!(!self.waiting, "M-Team: stepped while an answer is owed");
        if self.error.is_none()
            && let Some(body) = self.bodies.get(self.next)
        {
            self.waiting = true;
            self.asked += 1;
            return Step::Request(Request {
                method: Method::Post,
                url: self.t.search_url(),
                headers: self.t.headers(true),
                body: Some(body.clone()),
            });
        }
        if let Some(e) = self.error.take() {
            return Step::Done(Err(e));
        }
        let rows = std::mem::take(&mut self.rows);
        Step::Done(rows.end(std::mem::take(&mut self.releases)))
    }

    pub fn feed(&mut self, resp: Response) {
        assert!(self.waiting, "M-Team: an answer nobody asked for");
        self.waiting = false;
        match resp.status {
            500..=599 if self.asked < ASKS_5XX => return,
            200 => {
                if let Err(e) = read(self.t, &resp, &self.categories, self.now, &mut self.rows, &mut self.releases) {
                    self.error = Some(e);
                }
            }
            s => self.error = Some(SearchError::Status(s)),
        }
        self.next += 1;
        self.asked = 0;
    }

    pub fn failed(&self) -> bool {
        self.error.is_some()
    }
}

/// One answer's torrents added to `releases`, newest first (a stable order: the site's for one
/// date; observed `rows`). Prowlarr's checks first: the type must name JSON, in any case
/// (`charset` and `type-upper` read; `type-problem`, `no-type` refused).
fn read(
    t: &MTeamTp,
    resp: &Response,
    requested: &[u32],
    now: Timestamp,
    rows: &mut Rows,
    releases: &mut Releases,
) -> Result<(), SearchError> {
    let content_type = resp.header("content-type").unwrap_or("");
    if !crate::names_json(content_type) {
        return Err(SearchError::Response(format!(
            "Unexpected response header {content_type} from indexer request, expected application/json"
        )));
    }
    let answer: Answer = crate::strict::from_slice_trailing(&resp.body)
        .map_err(|_| SearchError::Response("Invalid response received from M-Team, not a valid JSON".into()))?;
    let Some(torrents) = answer.torrents else {
        // No torrents: a failure when the site says so (observed `message-error`; `SUCCESS` in
        // any case, a blank or no message is none: `message-success-lower`, `message-spaces`).
        if let Some(m) = answer.message.filter(|m| !m.trim().is_empty() && m.to_uppercase() != "SUCCESS") {
            return Err(SearchError::Response(format!(
                "Invalid response received from M-Team. Response from API: {m}"
            )));
        }
        return Ok(());
    };
    let mut page: Vec<(i64, Release, u64)> = Vec::with_capacity(torrents.len());
    for r in torrents {
        if let Some(Some(x)) = rows.count(torrent(t, r, requested, now))? {
            page.push(x);
        }
    }
    page.sort_by_key(|(at, ..)| std::cmp::Reverse(*at));
    releases.reserve(page.len(), 256);
    for (_, release, peers) in &page {
        releases.push_with_peers(release, Some(*peers));
    }
    Ok(())
}

/// A torrent's date key, release and peers; none when it is dropped (no known category, a blank
/// name, the requested categories). A torrent Prowlarr cannot convert ([`SearchError::Row`]) is
/// left out, the others kept (Prowlarr fails the search on it).
fn torrent(
    t: &MTeamTp,
    r: Result<Torrent, String>,
    requested: &[u32],
    now: Timestamp,
) -> Result<Option<(i64, Release, u64)>, SearchError> {
    let r = r.map_err(SearchError::Row)?;
    // .NET's `int.Parse` and `long.Parse` of the text (spaces around and a sign allowed).
    let unread = |v: &Option<String>, what: &str| {
        SearchError::Row(match v {
            None => format!("a torrent without its {what}"),
            Some(t) => format!("a torrent's {what} {t:?} is not a whole number in range"),
        })
    };
    let int32 = |v: &Option<String>, what: &str| v.as_deref().and_then(parse_int32).ok_or_else(|| unread(v, what));
    let id = int32(&r.id, "id")?;
    let name = r.name.ok_or_else(|| SearchError::Row("a torrent without a name".into()))?;
    let files = int32(&r.numfiles, "file count")?;
    let size = r.size.as_deref().and_then(parse_int64).ok_or_else(|| unread(&r.size, "size"))?;
    let status = r.status.ok_or_else(|| SearchError::Row("a torrent without its status".into()))?;
    let grabs = int32(&status.times, "completed count")?;
    let seeders = int32(&status.seeders, "seeders")?;
    let leechers = int32(&status.leechers, "leechers")?;
    let discount = status.discount.ok_or_else(|| SearchError::Row("a torrent without its discount".into()))?;
    let title = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut categories = Vec::new();
    if let Some(cat) = &r.category {
        t.caps.map.add_release_categories(cat, &mut categories, 0);
    }
    if title.is_empty() || !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    let (down, up) = match discount.to_uppercase().as_str() {
        "FREE" => (0.0, 1.0),
        "_2X_FREE" => (0.0, 2.0),
        "PERCENT_50" => (0.5, 1.0),
        "_2X_PERCENT_50" => (0.5, 2.0),
        "PERCENT_70" => (0.3, 1.0),
        _ => (1.0, 1.0),
    };
    let date = status.created.as_deref().and_then(china_date);
    let details = format!("{}/detail/{id}", t.base.trim_end_matches('/'));
    let release = Release {
        title,
        guid: Some(details.clone()),
        details: Some(details),
        download: Some(format!("{}api/torrent/genDlToken?id={id}", t.api)),
        categories,
        description: r.descr,
        size: Some(size),
        // Counts below 0 as 0 (EXPLAINED `mteamtp-out-of-range`: Prowlarr writes them as given).
        files: Some(u64::try_from(files).unwrap_or(0)),
        grabs: Some(u64::try_from(grabs).unwrap_or(0)),
        seeders: Some(u64::try_from(seeders).unwrap_or(0)),
        // Without a date it reads: shown as of the search, sorted last (observed `date-*`).
        published: date.unwrap_or(now),
        download_volume_factor: Some(down),
        upload_volume_factor: Some(up),
        minimum_ratio: Some(1.0),
        minimum_seed_time: Some(172_800),
        ..Release::default()
    };
    // The sum as it is, also beyond 2^31 (EXPLAINED `mteamtp-out-of-range`: Prowlarr's wraps).
    let peers = u64::try_from(i64::from(seeders) + i64::from(leechers)).unwrap_or(0);
    Ok(Some((date.map_or(i64::MIN, |d| d.0), release, peers)))
}

/// The site's date as Prowlarr reads it: exactly `yyyy-MM-dd HH:mm:ss`, in China's time (UTC+8);
/// anything else (other digits, spaces, a `T`, a fraction, an offset) is none (observed `date-*`).
fn china_date(text: &str) -> Option<Timestamp> {
    let b = text.as_bytes();
    if b.len() != 19 || b[4] != b'-' || b[7] != b'-' || b[10] != b' ' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let num = |from: usize, to: usize| -> Option<u32> {
        b[from..to].iter().all(u8::is_ascii_digit).then(|| text[from..to].parse().ok())?
    };
    let (y, mo, d, h, mi, s) = (num(0, 4)?, num(5, 7)?, num(8, 10)?, num(11, 13)?, num(14, 16)?, num(17, 19)?);
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let days_in = [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if y == 0 || !(1..=12).contains(&mo) || d == 0 || d > days_in[mo as usize - 1] || h > 23 || mi > 59 || s > 59 {
        return None;
    }
    let days = days_from_civil(i64::from(y), mo, d);
    Some(Timestamp(days * 86_400 + i64::from(h * 3600 + mi * 60 + s) - 8 * 3600))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// The token is to be asked for.
    Token,
    /// The file is to be fetched at `url`.
    File,
    Done,
}

/// An M-Team grab in progress: the download token, then the file it names (observed `rows`).
pub struct GrabRun<'a> {
    t: &'a MTeamTp,
    /// The token's link, then the file's.
    url: String,
    stage: Stage,
    hops: u32,
    waiting: bool,
    result: Option<Result<Grabbed, SearchError>>,
}

impl GrabRun<'_> {
    pub fn step(&mut self) -> Step {
        assert!(!self.waiting, "M-Team: stepped while an answer is owed");
        match self.stage {
            Stage::Token => {
                self.waiting = true;
                Step::Request(Request {
                    method: Method::Post,
                    url: self.url.clone(),
                    headers: self.t.headers(false),
                    body: None,
                })
            }
            Stage::File => {
                self.waiting = true;
                Step::Request(Request {
                    method: Method::Get,
                    url: self.url.clone(),
                    headers: vec![("User-Agent".into(), AGENT.into())],
                    body: None,
                })
            }
            Stage::Done => Step::Done(match self.result.take() {
                Some(Ok(g)) => Ok(Outcome { releases: Releases::default(), grabbed: Some(g), unread: None }),
                Some(Err(e)) => Err(e),
                None => Err(SearchError::Response("the grab ended without a file".into())),
            }),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert!(self.waiting, "M-Team: an answer nobody asked for");
        self.waiting = false;
        let stage = std::mem::replace(&mut self.stage, Stage::Done);
        self.result = Some(match stage {
            Stage::Token => match self.token(&resp) {
                Ok(Some(magnet)) => Ok(Grabbed::Magnet(magnet)),
                Ok(None) => return,
                Err(e) => Err(e),
            },
            Stage::File => match resp.status {
                300..=399 => {
                    let Some(location) =
                        resp.header("location").map(str::trim).filter(|l| !l.is_empty()).map(str::to_string)
                    else {
                        self.result = Some(Err(SearchError::Status(resp.status)));
                        return;
                    };
                    // A magnet link is handed out (EXPLAINED `mteamtp-magnet`: Prowlarr fails the
                    // grab, observed `file-magnet`).
                    if location.len() > 7 && location[..7].eq_ignore_ascii_case("magnet:") {
                        Ok(Grabbed::Magnet(location))
                    } else if self.hops >= MAX_GRAB_REDIRECTS {
                        Err(SearchError::Redirects(format!(
                            "the site redirected the grab more than {MAX_GRAB_REDIRECTS} times"
                        )))
                    } else {
                        self.hops += 1;
                        self.url = dredgr_engine::release::resolve_url(&self.url, &location);
                        self.stage = Stage::File;
                        return;
                    }
                }
                200..=299 => Ok(Grabbed::File(resp)),
                s => Err(SearchError::Status(s)),
            },
            Stage::Done => unreachable!("waiting in no stage"),
        });
    }

    /// The token's answer read: the file's address taken (the next stage set; `Ok(None)`), or a
    /// magnet link it names. Its status other than 2xx, or an address that is not absolute,
    /// fail the grab without a back-off ([`SearchError::NoLink`]; Prowlarr's, observed
    /// `token-401`, `token-500`, `token-relative`), but a 429 (the site's limit); an answer
    /// that is not JSON or names no address backs off (`token-html`, `token-number`,
    /// `token-empty`).
    fn token(&mut self, resp: &Response) -> Result<Option<String>, SearchError> {
        match resp.status {
            200..=299 => {}
            429 => return Err(SearchError::Status(429)),
            s => return Err(SearchError::NoLink(format!("M-Team answered the download token request with HTTP {s}"))),
        }
        let token: Token = crate::strict::from_slice_trailing(&resp.body)
            .map_err(|_| SearchError::Response("Invalid response received from M-Team, not a valid JSON".into()))?;
        let address = token
            .0
            .filter(|d| !d.trim().is_empty())
            .ok_or_else(|| SearchError::Response(format!("Unable to find download link for: {}", self.url)))?;
        let address = address.trim();
        if address.len() > 7 && address[..7].eq_ignore_ascii_case("magnet:") {
            return Ok(Some(address.to_string()));
        }
        let web = address.split_once("://").is_some_and(|(scheme, rest)| {
            (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")) && !rest.is_empty()
        });
        if !web {
            return Err(SearchError::NoLink(format!("M-Team's download token names no absolute address: {address:?}")));
        }
        self.url = address.to_string();
        self.stage = Stage::File;
        Ok(None)
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// The answer as Prowlarr's `MTeamTpApiResponse` holds it: the torrents (`data.data`) and the
/// message.
#[derive(Default)]
struct Answer {
    torrents: Option<Vec<Result<Torrent, String>>>,
    message: Option<String>,
}

/// A torrent's fields as Prowlarr's `MTeamTpApiTorrent` holds them, every one a text.
#[derive(Default)]
struct Torrent {
    id: Option<String>,
    name: Option<String>,
    descr: Option<String>,
    category: Option<String>,
    numfiles: Option<String>,
    size: Option<String>,
    status: Option<Status>,
}

/// A torrent's `status` as Prowlarr's `MTeamTpApiReleaseStatus` holds it.
#[derive(Default)]
struct Status {
    created: Option<String>,
    discount: Option<String>,
    times: Option<String>,
    seeders: Option<String>,
    leechers: Option<String>,
}

/// The token's answer: its `data`, a text or null.
struct Token(Option<String>);

impl<'de> serde::Deserialize<'de> for Token {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Token;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("the token's answer")
            }
            fn visit_unit<E>(self) -> Result<Token, E> {
                Ok(Token(None))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Token, A::Error> {
                let mut data = None;
                while let Some(k) = key(&mut a)? {
                    if k == "data" {
                        data = a.next_value::<Strict>()?.text(&k)?;
                    } else {
                        a.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(Token(data))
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
            // `null` is no answer: no torrents, no message (observed `null`).
            fn visit_unit<E>(self) -> Result<Answer, E> {
                Ok(Answer::default())
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Answer, A::Error> {
                let mut answer = Answer::default();
                while let Some(k) = key(&mut a)? {
                    match k.as_str() {
                        "data" => answer.torrents = a.next_value::<Data>()?.0,
                        "message" => answer.message = a.next_value::<Strict>()?.text(&k)?,
                        _ => {
                            a.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(answer)
            }
        }
        d.deserialize_any(V)
    }
}

/// The answer's `data`: an object whose `data` is the list of torrents, or null; anything else
/// fails (observed `data-list`, `data-data-object`).
struct Data(Option<Vec<Result<Torrent, String>>>);

impl<'de> serde::Deserialize<'de> for Data {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Data;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("the answer's data")
            }
            fn visit_unit<E>(self) -> Result<Data, E> {
                Ok(Data(None))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Data, A::Error> {
                let mut torrents = None;
                while let Some(k) = key(&mut a)? {
                    if k == "data" {
                        torrents = a.next_value::<Option<List<Torrent>>>()?.map(|l| l.0);
                    } else {
                        a.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(Data(torrents))
            }
        }
        d.deserialize_any(V)
    }
}

impl Row for Torrent {
    const WHAT: &'static str = "a torrent";
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A, w: &mut Wrong) -> Result<(), A::Error> {
        let slot = match k {
            "id" => &mut self.id,
            "name" => &mut self.name,
            "smalldescr" => &mut self.descr,
            "category" => &mut self.category,
            "numfiles" => &mut self.numfiles,
            "size" => &mut self.size,
            // Read by Prowlarr's class, never used: still a text or null.
            "imdb" => &mut None,
            "status" => {
                self.status = w.take(a.next_value::<Nested<Status>>()?.0);
                return Ok(());
            }
            _ => return a.next_value::<IgnoredAny>().map(drop),
        };
        *slot = w.take(a.next_value::<Strict>()?.text(k));
        Ok(())
    }
}

impl Row for Status {
    const WHAT: &'static str = "a torrent's status";
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A, w: &mut Wrong) -> Result<(), A::Error> {
        let slot = match k {
            "createddate" => &mut self.created,
            "discount" => &mut self.discount,
            "timescompleted" => &mut self.times,
            "seeders" => &mut self.seeders,
            "leechers" => &mut self.leechers,
            _ => return a.next_value::<IgnoredAny>().map(drop),
        };
        *slot = w.take(a.next_value::<Strict>()?.text(k));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use dredgr_engine::date::FixedZone;
    use dredgr_engine::login::Session;
    use dredgr_engine::search::Unread;

    use super::*;
    use crate::{Inner, NativeRun, run_blocking};

    const KEY: &str = "dredgr-apikey-fake-0000-0002";

    fn mt(freeleech: bool) -> MTeamTp {
        MTeamTp::new("https://kp.m-team.cc/".into(), |n| match n {
            "apiKey" => KEY,
            "freeleechOnly" if freeleech => "true",
            _ => "",
        })
        .expect("valid")
    }

    fn q(kind: SearchType, text: &str) -> Query {
        Query { kind, q: Some(text.into()), ..Query::default() }
    }

    /// The body's fields between `categories` and `pageNumber`, one per line as written.
    fn body(mode: &str, cats: &[&str], fields: &[(&str, &str)]) -> String {
        let cats = if cats.is_empty() {
            "[]".to_string()
        } else {
            format!("[\n{}\n  ]", cats.iter().map(|c| format!("    \"{c}\"")).collect::<Vec<_>>().join(",\n"))
        };
        let fields: String = fields.iter().map(|(k, v)| format!(",\n  \"{k}\": \"{v}\"")).collect();
        format!(
            "{{\n  \"mode\": \"{mode}\",\n  \"categories\": {cats}{fields},\n  \"pageNumber\": 1,\n  \"pageSize\": 100\n}}"
        )
    }

    /// The bodies Prowlarr sent (golden `native/mteamtp.json`, `modes-*`, `cats-*`, `freeleech`).
    #[test]
    fn adult_categories_are_the_table_from_adult_from() {
        let adult = |c: &(&str, u32, &str)| (6000..7000).contains(&c.1);
        assert!(!CATEGORIES[..ADULT_FROM].iter().any(adult), "an adult category before ADULT_FROM");
        assert!(CATEGORIES[ADULT_FROM..].iter().all(adult), "a category from ADULT_FROM on that is not adult");
    }

    #[test]
    fn the_requests_are_prowlarrs_but_movie_searches_ask_adult_too() {
        let t = mt(false);
        let tv = |text: &str, season: Option<&str>, ep: Option<&str>| Query {
            season: season.map(Into::into),
            ep: ep.map(Into::into),
            ..q(SearchType::Tv, text)
        };
        let adult =
            ["410", "424", "437", "431", "429", "430", "426", "432", "436", "440", "425", "433", "411", "412", "413"];
        let cases: Vec<(Query, Vec<String>)> = vec![
            (q(SearchType::Search, ""), vec![body("normal", &[], &[])]),
            (q(SearchType::Search, "Some Film"), vec![body("normal", &[], &[("keyword", "Some Film")])]),
            (
                q(SearchType::Search, "Café & co +1 \"quoted\" a’b–c 100%"),
                vec![body("normal", &[], &[("keyword", "Café  co +1 quoted a'b-c 100%")])],
            ),
            (
                q(SearchType::Search, "  lead  and   trail  "),
                vec![body("normal", &[], &[("keyword", "lead  and   trail")])],
            ),
            (q(SearchType::Search, "日本 映画"), vec![body("normal", &[], &[("keyword", "日本 映画")])]),
            (
                Query { imdbid: Some("111161".into()), ..q(SearchType::Movie, "Some Film") },
                vec![body("normal", &[], &[("imdb", "tt0111161"), ("keyword", "Some Film")])],
            ),
            (q(SearchType::Music, "Some Album"), vec![body("normal", &[], &[("keyword", "Some Album")])]),
            (tv("Some Show", Some("1"), Some("2")), vec![body("normal", &[], &[("keyword", "Some Show S01E02")])]),
            (tv("Some Show", Some("1"), None), vec![body("normal", &[], &[("keyword", "Some Show S01")])]),
            (tv("Some Show", None, Some("2")), vec![body("normal", &[], &[("keyword", "Some Show")])]),
            (tv("", Some("3"), None), vec![body("normal", &[], &[("keyword", "S03")])]),
            (
                tv("Some Show", Some("2024"), Some("11/05")),
                vec![body("normal", &[], &[("keyword", "Some Show 2024.11.05")])],
            ),
            (
                Query { imdbid: Some("tt0320037".into()), ..tv("", Some("1"), Some("2")) },
                vec![body("normal", &[], &[("imdb", "tt0320037"), ("keyword", "S01E02")])],
            ),
            (Query { tvdbid: Some("71998".into()), ..tv("Some Show", None, None) }, vec![]),
            (Query { tmdbid: Some("278".into()), ..q(SearchType::Movie, "") }, vec![]),
            (
                Query { categories: vec![2000], ..q(SearchType::Search, "") },
                vec![body("normal", &["401", "419", "420", "421", "439", "451"], &[])],
            ),
            (Query { categories: vec![6000], ..q(SearchType::Search, "") }, vec![body("adult", &adult, &[])]),
            (
                Query { categories: vec![2040, 6000], ..q(SearchType::Search, "") },
                vec![body("normal", &["419", "439"], &[]), body("adult", &adult, &[])],
            ),
            (
                Query { categories: vec![2040, 6000], ..q(SearchType::Movie, "") },
                vec![body("normal", &["419", "439"], &[]), body("adult", &adult, &[])],
            ),
            (Query { categories: vec![6000], ..q(SearchType::Movie, "") }, vec![body("adult", &adult, &[])]),
            (
                Query { categories: vec![6000], imdbid: Some("111161".into()), ..q(SearchType::Movie, "Some Film") },
                vec![body("adult", &adult, &[("imdb", "tt0111161"), ("keyword", "Some Film")])],
            ),
            (Query { categories: vec![6000], ..tv("Some Show", Some("1"), None) }, vec![]),
            (Query { categories: vec![5070], ..q(SearchType::Tv, "") }, vec![body("normal", &["405", "453"], &[])]),
            (Query { categories: vec![100_419], ..q(SearchType::Search, "") }, vec![body("normal", &["419"], &[])]),
            (Query { categories: vec![100_003], ..q(SearchType::Search, "") }, vec![]),
        ];
        for (query, want) in cases {
            assert_eq!(t.bodies(&query), want, "{query:?}");
        }
        assert_eq!(
            mt(true).bodies(&q(SearchType::Movie, "Some Film")),
            [body("normal", &[], &[("discount", "FREE"), ("keyword", "Some Film")])]
        );
    }

    /// The API at another host; the key trimmed in its header; refusals at the add.
    #[test]
    fn the_api_and_the_key() {
        assert_eq!(api_of("https://kp.m-team.cc/").as_deref(), Some("https://api.m-team.cc/"));
        assert_eq!(api_of("http://tp.m-team.cc:8443/x/").as_deref(), Some("https://api.m-team.cc:8443/x/"));
        assert_eq!(api_of("http://localhost/"), None);
        let spaced = MTeamTp::new("https://kp.m-team.cc/".into(), |n| if n == "apiKey" { " \tk-1 " } else { "" })
            .expect("valid");
        assert_eq!(
            spaced.headers(true),
            [
                ("Accept".to_string(), "application/json".to_string()),
                ("x-api-key".into(), "k-1".into()),
                ("User-Agent".into(), AGENT.into()),
                ("Content-Type".into(), "application/json".into())
            ]
        );
        assert_eq!(spaced.search_url(), "https://api.m-team.cc/api/torrent/search");
        assert!(
            MTeamTp::new("https://kp.m-team.cc/".into(), |_| "dredgr-apikey-fake-é&=+ 1")
                .is_err_and(|e| e.contains("ASCII"))
        );
        assert!(MTeamTp::new("http://localhost/".into(), |_| KEY).is_err_and(|e| e.contains("first dot")));
        assert_eq!(
            crate::Native::new("mteamtp", "https://kp.m-team.cc", &[]).err().as_deref(),
            Some("M-Team - TP: setting apiKey is required")
        );
    }

    #[test]
    fn dates_are_read_exactly() {
        assert_eq!(china_date("2026-11-10 12:34:56"), Some(Timestamp(1_794_314_096 - 8 * 3600)));
        assert_eq!(china_date("2024-02-29 00:00:00").map(|t| t.0), Some(1_709_164_800 - 8 * 3600));
        for bad in [
            "2026-11-10T12:34:56",
            "2026-11-10T12:34:56Z",
            "2026-11-10 12:34:56.789",
            "2026-11-10",
            "2026-1-5 1:02:03",
            " 2026-11-10 12:34:56 ",
            "yesterday",
            "2026-11-10 12:34:56 +01:00",
            "2026-13-10 12:34:56",
            "2025-02-29 00:00:00",
            "2026-11-10 24:00:00",
            "2026-11-10 12:60:00",
            "２０２６-11-10 12:34:56",
        ] {
            assert_eq!(china_date(bad), None, "{bad}");
        }
    }

    fn torrent(id: u32, name: &str, cat: &str, created: &str, extra: &str) -> String {
        format!(
            r#"{{"id":"{id}","createdDate":"2020-01-01 00:00:00","name":"{name}","smallDescr":"d {id}","imdb":"https://www.imdb.com/title/tt0111161/","category":"{cat}","numfiles":"3","size":"2147483648","labelsNew":["中字"],"status":{{"id":"{id}","createdDate":"{created}","discount":"NORMAL","timesCompleted":"140","seeders":"25","leechers":"4","views":0}}{extra}}}"#
        )
    }

    fn answer(rows: &[String]) -> String {
        format!(
            r#"{{"code":"0","message":"SUCCESS","data":{{"pageNumber":"1","total":"{}","data":[{}]}}}}"#,
            rows.len(),
            rows.join(",")
        )
    }

    fn json(body: &str) -> Response {
        Response {
            status: 200,
            headers: vec![("content-type".into(), "application/json".into())],
            body: body.as_bytes().to_vec(),
        }
    }

    const NOW: Timestamp = Timestamp(1_800_000_000);

    fn read_all(resp: &Response, requested: &[u32]) -> Result<Outcome, SearchError> {
        let (mut rows, mut releases) = (Rows::default(), Releases::default());
        read(&mt(false), resp, requested, NOW, &mut rows, &mut releases)?;
        rows.end(releases)
    }

    fn page(body: &str) -> Result<Vec<Release>, SearchError> {
        read_all(&json(body), &[]).map(|o| o.releases.iter().map(|r| r.to_owned()).collect())
    }

    /// Rows and their conversions (observed `rows` and the variant groups).
    #[test]
    fn rows_are_read_as_prowlarr_reads_them() {
        let one = |extra: &str| {
            page(&answer(&[torrent(5101, "Some.Film.2024.1080p-GRP", "419", "2026-11-10 12:34:56", extra)]))
                .expect("read")
                .remove(0)
        };
        let r = one("");
        assert_eq!(
            (r.guid.as_deref(), r.details.as_deref(), r.download.as_deref()),
            (
                Some("https://kp.m-team.cc/detail/5101"),
                Some("https://kp.m-team.cc/detail/5101"),
                Some("https://api.m-team.cc/api/torrent/genDlToken?id=5101")
            )
        );
        assert_eq!(
            (r.categories.as_slice(), r.files, r.grabs, r.seeders, r.size, r.description.as_deref()),
            (&[2040, 100_419][..], Some(3), Some(140), Some(25), Some(2_147_483_648), Some("d 5101"))
        );
        assert_eq!(
            (r.published.0, r.minimum_ratio, r.minimum_seed_time, r.imdb),
            (1_794_314_096 - 8 * 3600, Some(1.0), Some(172_800), None)
        );
        for (discount, factors) in [
            ("FREE", (0.0, 1.0)),
            ("_2X_FREE", (0.0, 2.0)),
            ("PERCENT_50", (0.5, 1.0)),
            ("_2X_PERCENT_50", (0.5, 2.0)),
            ("PERCENT_70", (0.3, 1.0)),
            ("_2X", (1.0, 1.0)),
            ("free", (0.0, 1.0)),
            ("_2x_free", (0.0, 2.0)),
            ("PERCENT_30", (1.0, 1.0)),
            ("", (1.0, 1.0)),
            (" FREE ", (1.0, 1.0)),
        ] {
            let r = one(&format!(
                r#","status":{{"createdDate":"2026-11-10 12:34:56","discount":"{discount}","timesCompleted":"1","seeders":"2","leechers":"3"}}"#
            ));
            assert_eq!(
                (r.download_volume_factor, r.upload_volume_factor),
                (Some(factors.0), Some(factors.1)),
                "{discount}"
            );
        }
        // Ids, counts and sizes as .NET parses texts; negatives as 0 but the size.
        let ids = |id: &str| one(&format!(r#","id":"{id}""#)).guid;
        assert_eq!(
            (ids("05101"), ids(" 5101 "), ids("+5101"), ids("-5")),
            (
                Some("https://kp.m-team.cc/detail/5101".into()),
                Some("https://kp.m-team.cc/detail/5101".into()),
                Some("https://kp.m-team.cc/detail/5101".into()),
                Some("https://kp.m-team.cc/detail/-5".into())
            )
        );
        let neg = one(
            r#","numfiles":"-1","size":"-5","status":{"createdDate":"","discount":"","timesCompleted":"-1","seeders":"-3","leechers":"4"}"#,
        );
        assert_eq!((neg.files, neg.size, neg.grabs, neg.seeders), (Some(0), Some(-5), Some(0), Some(0)));
        assert_eq!(one(r#","size":" 1234 ""#).size, Some(1234));
        assert_eq!(
            one(r#","name":"  Spaced\tName\nWith\r\nBreaks\u3000Ideographic\u00a0No-break\u2003Em  ""#).title,
            "Spaced Name With Breaks Ideographic No-break Em"
        );
        assert_eq!(one(r#","name":"Trim\u0085Next""#).title, "Trim Next");
        assert_eq!(
            (one(r#","smallDescr":null"#).description, one(r#","extra":{"a":[1]}"#).title),
            (None, "Some.Film.2024.1080p-GRP".into())
        );
        // Keys without case; a key twice: the last.
        assert_eq!(
            page(&answer(&[torrent(5101, "x", "419", "2026-11-10 12:34:56", "").to_uppercase()])).expect("read")[0]
                .grabs,
            Some(140)
        );
        assert_eq!(one(r#","name":"Last""#).title, "Last");
        // A value of the wrong kind leaves out its torrent (System.Text.Json fails the
        // answer); a page of only such torrents still fails.
        for bad in [
            r#","id":5101"#,
            r#","name":42"#,
            r#","smallDescr":5"#,
            r#","category":419"#,
            r#","numfiles":3"#,
            r#","size":1234"#,
            r#","imdb":7"#,
            r#","status":"x""#,
            r#","status":[]"#,
            r#","status":{"seeders":25}"#,
            r#","status":{"createdDate":1762770000}"#,
        ] {
            let kept = read_all(
                &json(&answer(&[
                    torrent(5101, "x", "419", "2026-11-10 12:34:56", bad),
                    torrent(5102, "y", "419", "2026-11-10 12:34:56", ""),
                ])),
                &[],
            )
            .expect(bad);
            assert_eq!((kept.releases.len(), kept.unread.map(|u| u.rows)), (1, Some(1)), "{bad}");
            assert!(
                matches!(
                    page(&answer(&[torrent(5101, "x", "419", "2026-11-10 12:34:56", bad)])),
                    Err(SearchError::Row(_))
                ),
                "{bad}"
            );
        }
    }

    /// Dropped, left out, sorted (observed `rows`, `cat-*`, `name-*`, `date-*` and the variants).
    #[test]
    fn torrents_are_dropped_left_out_and_sorted() {
        let t = |id: u32, name: &str, cat: &str, created: &str, extra: &str| torrent(id, name, cat, created, extra);
        let body = answer(&[
            t(1, "Old", "419", "2026-11-01 00:00:00", ""),
            t(2, "Undated", "419", "2026-11-10T12:34:56", ""),
            t(3, "New", "401", "2026-11-12 08:00:00", ""),
            t(4, "Tie A", "419", "2026-11-10 12:34:56", ""),
            t(5, "Tie B", "421", "2026-11-10 12:34:56", ""),
            t(6, "Unknown", "999", "2026-11-12 04:00:00", ""),
            t(7, "Padded", "0419", "2026-11-12 04:00:00", ""),
            t(8, " \\t ", "419", "2026-11-12 04:00:00", ""),
            t(9, "No status", "419", "", r#","status":null"#),
            t(10, "Big id", "419", "2026-11-12 04:00:00", r#","id":"3000000000""#),
            t(
                11,
                "No discount",
                "419",
                "",
                r#","status":{"createdDate":"2026-11-12 04:00:00","timesCompleted":"1","seeders":"2","leechers":"3"}"#,
            ),
        ]);
        let got = read_all(&json(&body), &[]).expect("read");
        let titles: Vec<&str> = got.releases.iter().map(|r| r.title()).collect();
        assert_eq!(titles, ["New", "Tie A", "Tie B", "Old", "Undated"]);
        assert_eq!(got.releases.iter().last().map(|r| r.to_owned().published), Some(NOW));
        assert_eq!(got.unread, Some(Unread { rows: 3, first: "row 8: a torrent without its status".into() }));
        let movies = read_all(&json(&body), &[2040]).expect("read");
        assert_eq!(movies.releases.iter().map(|r| r.title()).collect::<Vec<_>>(), ["Tie A", "Old", "Undated"]);
        assert!(matches!(
            read_all(&json(&answer(&[t(1, "x", "419", "", r#","status":null"#)])), &[]),
            Err(SearchError::Row(_))
        ));
        assert!(matches!(read_all(&json(r#"{"data":{"data":[null]}}"#), &[]), Err(SearchError::Row(_))));
        let kinds = read_all(
            &json(&format!(
                r#"{{"data":{{"data":[null,7,{},"x",[]]}}}}"#,
                t(1, "Kept", "419", "2026-11-10 12:34:56", "")
            )),
            &[],
        )
        .expect("read");
        assert_eq!(
            (kinds.releases.len(), kinds.unread),
            (1, Some(Unread { rows: 4, first: "row 0: a torrent is not an object, null".into() }))
        );
    }

    /// The answer's shapes (observed, the failing groups).
    #[test]
    fn answers_are_told_apart() {
        let one = answer(&[torrent(1, "x", "419", "2026-11-10 12:34:56", "")]);
        let count = |resp: &Response| read_all(resp, &[]).map(|o| o.releases.len());
        for (body, n) in [
            (one.clone(), 1),
            (r#"{"code":"0","message":"success","data":null}"#.to_string(), 0),
            (r#"{"code":"1","message":"","data":null}"#.to_string(), 0),
            (r#"{"code":"1","message":"  ","data":null}"#.to_string(), 0),
            (r#"{"code":"1","data":null}"#.to_string(), 0),
            (r#"{"code":"1","message":"Partial","data":{"data":[]}}"#.to_string(), 0),
            (r#"{"code":"0","message":"SUCCESS","data":{"data":null}}"#.to_string(), 0),
            ("{}".to_string(), 0),
            ("null".to_string(), 0),
            (one.replace(r#""code":"0","message":"SUCCESS""#, r#""code":"1","message":"Partial""#), 1),
            (one.replace("\"data\":{", "\"DATA\":{").replace("\"data\":[", "\"DATA\":["), 1),
            (format!("{},", &one[..one.len() - 1]) + "}", 1),
            (one.replace("\"name\":\"x\"", "\"name\":\"\\u0078\""), 1),
        ] {
            assert_eq!(count(&json(&body)).expect("read"), n, "{body}");
        }
        for bad in [
            r#"{"code":"1","message":"Invalid API key","data":null}"#,
            r#"{"code":"1","message":7,"data":null}"#,
            r#"{"code":"1","message":"Bad","data":{"total":"0"}}"#,
            r#"{"data":[]}"#,
            r#"{"data":{"data":{"a":{}}}}"#,
            "[]",
            "",
            "{\"code\":\"0\", ",
            "{\"code\":\"0\", /* c */ \"data\":null}",
            "\u{feff}{}",
        ] {
            assert!(count(&json(bad)).is_err(), "{bad}");
        }
        let Err(SearchError::Response(m)) =
            count(&json(r#"{"code":"1","message":"key無效 Invalid API key","data":null}"#))
        else {
            panic!("refused")
        };
        assert_eq!(m, "Invalid response received from M-Team. Response from API: key無效 Invalid API key");
        let typed = |ct: &str| {
            count(&Response {
                status: 200,
                headers: vec![("content-type".into(), ct.into())],
                body: one.as_bytes().to_vec(),
            })
        };
        assert_eq!(typed("application/json; charset=utf-8").expect("read"), 1);
        assert_eq!(typed("Application/JSON").expect("read"), 1);
        for ct in ["application/problem+json", "text/plain", "text/html; charset=utf-8", ""] {
            assert!(typed(ct).is_err(), "{ct}");
        }
        assert!(count(&Response { status: 200, headers: Vec::new(), body: one.into_bytes() }).is_err());
    }

    /// A basic search with adult categories asks twice, in turn; a 5xx three times, any other
    /// failure once; either failing fails the search (observed `cats-a`, `e*`, `*-fails`).
    #[test]
    fn searches_ask_in_turn() {
        let t = mt(false);
        let both = Query { categories: vec![2040, 6000], ..q(SearchType::Search, "Some Film") };
        let run = |answers: &[u16]| {
            let mut asked = Vec::new();
            let mut session = Session::default();
            let mut left = answers.iter();
            let out = run_blocking(
                NativeRun(Inner::MTeamTp(t.search(&both, Clock { now: NOW, zone: &FixedZone(0) }), &mut session)),
                |req| {
                    assert_eq!(
                        (req.method, req.url.as_str()),
                        (Method::Post, "https://api.m-team.cc/api/torrent/search")
                    );
                    asked.push(if req.body.as_deref().is_some_and(|b| b.contains("\"adult\"")) {
                        "adult"
                    } else {
                        "normal"
                    });
                    match left.next() {
                        Some(200) | None => json(&answer(&[torrent(
                            asked.len() as u32,
                            "x",
                            if asked.last() == Some(&"adult") { "410" } else { "419" },
                            "2026-11-10 12:34:56",
                            "",
                        )])),
                        Some(&s) => Response { status: s, headers: Vec::new(), body: Vec::new() },
                    }
                },
            );
            (asked, out.map(|o| o.releases.len()))
        };
        assert_eq!(run(&[200, 200]), (vec!["normal", "adult"], Ok(2)));
        assert_eq!(run(&[500, 503, 200, 200]), (vec!["normal", "normal", "normal", "adult"], Ok(2)));
        assert_eq!(run(&[500, 500, 500]), (vec!["normal"; 3], Err(SearchError::Status(500))));
        assert_eq!(
            run(&[200, 500, 500, 500]),
            (vec!["normal", "adult", "adult", "adult"], Err(SearchError::Status(500)))
        );
        assert_eq!(run(&[401]), (vec!["normal"], Err(SearchError::Status(401))));
        assert_eq!(run(&[200, 429]), (vec!["normal", "adult"], Err(SearchError::Status(429))));
    }

    /// A request as sent: method, URL, headers, body.
    type Sent = (Method, String, Vec<(String, String)>, Option<String>);

    /// A grab: the token with the key and no body, then the file with the agent only (observed
    /// `rows`, `token-*`, `file-*`).
    #[test]
    fn grabs_take_the_token_then_the_file() {
        let t = mt(false);
        let link = "https://api.m-team.cc/api/torrent/genDlToken?id=5101";
        let grab = |token: Response, file: Response| {
            let mut sent: Vec<Sent> = Vec::new();
            let mut session = Session::default();
            let mut answers = vec![token, file].into_iter();
            let out = run_blocking(NativeRun(Inner::MTeamTpGrab(t.grab(link), &mut session)), |req| {
                sent.push((req.method, req.url.clone(), req.headers.clone(), req.body.clone()));
                answers.next().unwrap_or(Response { status: 200, headers: Vec::new(), body: b"d4:infoe".to_vec() })
            });
            (sent, out.map(|o| o.grabbed))
        };
        let token = |data: &str| json(&format!(r#"{{"code":"0","message":"SUCCESS","data":{data}}}"#));
        let file = Response {
            status: 200,
            headers: vec![("content-type".into(), "application/x-bittorrent".into())],
            body: b"d4:infoe".to_vec(),
        };
        let (sent, got) = grab(token(r#""https://api.m-team.cc/api/rss/dlv2?sign=s&tid=5101""#), file.clone());
        assert_eq!(sent[0], (Method::Post, link.to_string(), t.headers(false), None));
        assert_eq!(
            sent[1],
            (
                Method::Get,
                "https://api.m-team.cc/api/rss/dlv2?sign=s&tid=5101".to_string(),
                vec![("User-Agent".to_string(), AGENT.to_string())],
                None
            )
        );
        assert!(matches!(got, Ok(Some(Grabbed::File(_)))));
        assert!(matches!(
            grab(json(r#"{"CODE":"0","DATA":"https://x.test/f"}"#), file.clone()).1,
            Ok(Some(Grabbed::File(_)))
        ));
        for bad in [
            Response { status: 200, headers: Vec::new(), body: b"<html>login</html>".to_vec() },
            token("null"),
            token(r#""""#),
            token(r#""   ""#),
            token("5101"),
            token(r#"{"url":"x"}"#),
        ] {
            let (sent, got) = grab(bad, file.clone());
            assert!(sent.len() == 1 && matches!(got, Err(SearchError::Response(_))), "{got:?}");
        }
        for (bad, why) in [
            (token(r#""api/rss/dlv2?tid=5101""#), "relative"),
            (Response { status: 401, headers: Vec::new(), body: Vec::new() }, "401"),
            (Response { status: 500, headers: Vec::new(), body: Vec::new() }, "500"),
        ] {
            assert!(matches!(grab(bad, file.clone()).1, Err(SearchError::NoLink(_))), "{why}");
        }
        assert_eq!(
            grab(Response { status: 429, headers: Vec::new(), body: Vec::new() }, file.clone()).1.err(),
            Some(SearchError::Status(429))
        );
        let redirect =
            |to: &str| Response { status: 302, headers: vec![("location".into(), to.into())], body: Vec::new() };
        let (sent, got) = grab(token(r#""https://api.m-team.cc/f""#), redirect("/moved.torrent"));
        assert_eq!((sent.len(), sent[2].1.as_str()), (3, "https://api.m-team.cc/moved.torrent"));
        assert!(matches!(got, Ok(Some(Grabbed::File(_)))));
        assert!(
            matches!(grab(token(r#""https://api.m-team.cc/f""#), redirect("magnet:?xt=urn:btih:00")).1, Ok(Some(Grabbed::Magnet(m))) if m == "magnet:?xt=urn:btih:00")
        );
        assert_eq!(
            grab(
                token(r#""https://api.m-team.cc/f""#),
                Response { status: 403, headers: Vec::new(), body: Vec::new() }
            )
            .1
            .err(),
            Some(SearchError::Status(403))
        );
    }
}
