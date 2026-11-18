//! The AvistaZ family (NT-a2, D-236; NT-b1, D-239): AvistaZ, CinemaZ, PrivateHD and ExoticaZ,
//! whose protocol Prowlarr 2.7.0.5723's `Indexers/Definitions/Avistaz/` and each member's file
//! speak (read as data, the custom-code rule); no public API documentation could be read
//! without an account. Checked against Prowlarr in the mock: goldens `native/<member>.json`
//! (`cargo xt compare native`), replayed by `compare_native::replay`.
//!
//! - Login: `POST api/v1/jackett/auth` with the form `username`, `password`, `pid` (only the PID
//!   trimmed), asking for JSON; the answer's `token` is the session (kept as `token`). 401 or 422
//!   is a refused login with the site's `message`.
//! - Search: `GET api/v1/jackett/torrents?in=1&type=..&limit=..[&discount[]=1][&tags=..]
//!   [&video_quality[]=..][&imdb=..|&tmdb=..|&tvdb=..][&search=..]` with `Authorization: Bearer
//!   <token>`, asking for JSON; 401 or 412: log in again (once); 404: no releases; anything but 200
//!   with a JSON content type fails.
//! - Rows: `data`, each a release; one without a size is dropped; newest first. A row's
//!   categories come from its `type` and `video_quality` (one of a type the base does not know
//!   fails the search), ExoticaZ's from the keys of its `category` object.
//! - The members differ in their caps (the ids each mode takes, the categories), the episode
//!   term (AvistaZ alone sends `E<ep>` for an episode without a season) and ExoticaZ's
//!   categories of a row ([`Member`]).
//!
//! Where dredgr differs from Prowlarr (`verify/EXPLAINED.toml`): a search with no token logs in
//! first, where Prowlarr asks with a bare `Bearer`, is turned away and then logs in.

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::date::Clock;
use dredgr_engine::definition::Privacy;
use dredgr_engine::login::{LoginError, Session};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};
use serde_json::Value;

use crate::{Setting, SettingKind, Spec, push_pair, term};

/// The settings every member asks for (Prowlarr's `AvistazSettings`).
const SETTINGS: &[Setting] = &[
    Setting { name: "username", label: "Username", kind: SettingKind::Text, help: "Site Username (only member rank and above can use the API on this indexer)", required: true },
    Setting { name: "password", label: "Password", kind: SettingKind::Password, help: "Site Password", required: true },
    Setting { name: "pid", label: "PID", kind: SettingKind::Password, help: "PID from My Account or My Profile page", required: true },
    Setting { name: "freeleechOnly", label: "Freeleech Only", kind: SettingKind::Checkbox, help: "Search freeleech releases only", required: false },
];

const DECLARED: &[&str] = &["native-login-first", "native-5xx-asked-again", "native-force-save", "native-add-empty"];

/// A member of the family: its spec and what it does differently from the base.
#[derive(Debug)]
pub struct Member {
    pub spec: Spec,
    /// The parameters of TV and movie search (none: the mode is not offered).
    tv: &'static [&'static str],
    movie: &'static [&'static str],
    rows: RowCategories,
    /// An episode without a season (or season 0) searched as `E<ep>` (AvistaZ's `Running Man
    /// E323`); the others leave the episode out then (observed, `modes-tv`).
    bare_episode: bool,
}

/// Where a row's categories come from.
#[derive(Debug)]
enum RowCategories {
    /// Its `type` and `video_quality` (the base's parser); the caps map each tracker type to
    /// these standard categories, with no names.
    ByType(&'static [(&'static str, &'static [u32])]),
    /// The keys of its `category` object, each a tracker id mapped to a standard category with
    /// a name (a custom category too), as ExoticaZ's parser reads them.
    ByKey(&'static [(&'static str, u32, &'static str)]),
}

/// The base's type categories: movies and TV, each with its three qualities.
const BY_TYPE: RowCategories = RowCategories::ByType(&[("1", &[2000, 2045, 2040, 2030]), ("2", &[5000, 5045, 5040, 5030])]);

const fn spec(id: &'static str, name: &'static str, description: &'static str, links: &'static [&'static str]) -> Spec {
    Spec { id, name, description, language: "en-US", links, privacy: Privacy::Private, settings: SETTINGS, compared_with: "2.7.0.5723", declared: DECLARED }
}

pub const AVISTAZ: Member = Member {
    spec: spec("avistaz", "AvistaZ", "Aka AsiaTorrents", &["https://avistaz.to/"]),
    tv: &["q", "season", "ep", "imdbid", "tvdbid", "genre"],
    movie: &["q", "imdbid", "tmdbid", "genre"],
    rows: BY_TYPE,
    bare_episode: true,
};

pub const CINEMAZ: Member = Member {
    spec: spec("cinemaz", "CinemaZ", "CinemaZ (EuTorrents) is a Private Torrent Tracker for FOREIGN NON-ASIAN MOVIES.", &["https://cinemaz.to/"]),
    tv: &["q", "season", "ep", "imdbid", "genre"],
    movie: &["q", "imdbid", "genre"],
    rows: BY_TYPE,
    bare_episode: false,
};

pub const PRIVATEHD: Member = Member {
    spec: spec("privatehd", "PrivateHD", "PrivateHD (PHD) is a Private Torrent Tracker for HD MOVIES / TV and the sister-site of AvistaZ, CinemaZ, ExoticaZ, and AnimeZ", &["https://privatehd.to/"]),
    tv: &["q", "season", "ep", "imdbid", "tvdbid", "genre"],
    movie: &["q", "imdbid", "tmdbid", "genre"],
    rows: BY_TYPE,
    bare_episode: false,
};

pub const EXOTICAZ: Member = Member {
    spec: spec("exoticaz", "ExoticaZ", "ExoticaZ (YourExotic) is a Private Torrent Tracker for 3X", &["https://exoticaz.to/"]),
    tv: &[],
    movie: &[],
    rows: RowCategories::ByKey(&[
        ("1", 6040, "Video Clip"),
        ("2", 6050, "Video Pack"),
        ("3", 6050, "Siterip Pack"),
        ("4", 6050, "Pornstar Pack"),
        ("5", 6010, "DVD"),
        ("6", 6040, "BluRay"),
        ("7", 6060, "Photo Pack"),
        ("8", 6060, "Books & Magazines"),
    ]),
    bare_episode: false,
};

/// Every member, in Prowlarr's alphabetical order of the batch (AvistaZ first, D-158 (4)).
pub const MEMBERS: &[&Member] = &[&AVISTAZ, &CINEMAZ, &PRIVATEHD, &EXOTICAZ];

/// The tracker's own limit between requests (Prowlarr's `RateLimit` for the family).
pub const SPACING: Duration = Duration::from_millis(6100);

/// Releases a page (Prowlarr's `PageSize`; no paging: the API is asked for one page).
const PAGE: u32 = 50;

const LOGIN_PATH: &str = "api/v1/jackett/auth";
const SEARCH_PATH: &str = "api/v1/jackett/torrents";
/// The session value the token is kept under.
const TOKEN: &str = "token";

#[derive(Debug)]
pub struct AvistaZ {
    pub(crate) member: &'static Member,
    pub(crate) base: String,
    username: String,
    password: String,
    pid: String,
    freeleech: bool,
    pub(crate) caps: Caps,
}

impl AvistaZ {
    pub(crate) fn new<'s>(member: &'static Member, base: String, get: impl Fn(&str) -> &'s str) -> AvistaZ {
        let mappings = match member.rows {
            RowCategories::ByType(types) => types.iter().flat_map(|(tracker, cats)| cats.iter().map(move |&standard| Mapping { tracker: (*tracker).to_string(), standard, custom: None, desc: None, default: false })).collect(),
            RowCategories::ByKey(keys) => keys.iter().map(|&(tracker, standard, desc)| Mapping { tracker: tracker.to_string(), standard, custom: Some(custom_id(tracker)), desc: Some(desc.to_string()), default: false }).collect(),
        };
        let caps = Caps {
            limits: Some((PAGE, PAGE)),
            search: Mode { params: vec!["q"] },
            tv: Mode { params: member.tv.to_vec() },
            movie: Mode { params: member.movie.to_vec() },
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        AvistaZ { member, base, username: get("username").to_string(), password: get("password").to_string(), pid: get("pid").to_string(), freeleech: get("freeleechOnly") == "true", caps }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        vec![self.username.as_str(), self.password.as_str(), self.pid.as_str(), self.pid.trim()]
    }

    fn login_request(&self) -> Request {
        let mut body = String::new();
        push_pair(&mut body, "username", &self.username);
        push_pair(&mut body, "password", &self.password);
        push_pair(&mut body, "pid", self.pid.trim());
        Request { method: Method::Post, url: format!("{}{LOGIN_PATH}", self.base), headers: vec![("Accept".into(), "application/json".into())], body: Some(body) }
    }

    /// The search's URL, or none when the site is not asked: a book search, categories asked
    /// for of which the tracker has none, a parameter the mode does not take (Prowlarr's,
    /// [`Caps::answers_empty`]).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        let mapped = self.caps.map.tracker_categories(&q.categories);
        let genre = match q.kind {
            SearchType::Tv | SearchType::Movie => q.genre.as_deref().filter(|g| !g.trim().is_empty()),
            _ => None,
        };
        let mut url = format!("{}{SEARCH_PATH}?", self.base);
        push_pair(&mut url, "in", "1");
        push_pair(&mut url, "type", if mapped.len() == 1 { &mapped[0] } else { "0" });
        push_pair(&mut url, "limit", &PAGE.min(q.limit.unwrap_or(PAGE)).to_string());
        if self.freeleech {
            push_pair(&mut url, "discount[]", "1");
        }
        if let Some(g) = genre {
            push_pair(&mut url, "tags", g);
        }
        // The resolution filter, unless a whole parent category is asked for.
        let cats = &q.categories;
        let has = |c: u32| cats.contains(&c);
        if !has(2000) && !has(5000) && !has(3000) {
            if has(2045) || has(5045) {
                push_pair(&mut url, "video_quality[]", "6");
            }
            if has(2040) || has(5040) {
                for v in ["2", "7", "3"] {
                    push_pair(&mut url, "video_quality[]", v);
                }
            }
            if has(2030) || has(5030) {
                push_pair(&mut url, "video_quality[]", "1");
            }
        }
        let term = || term::sanitized(q.q.as_deref().unwrap_or(""));
        match q.kind {
            SearchType::Book => return None,
            SearchType::Search | SearchType::Music => push_pair(&mut url, "search", term().trim()),
            SearchType::Movie => {
                if let Some(imdb) = term::imdb(q) {
                    push_pair(&mut url, "imdb", &imdb);
                } else if let Some(tmdb) = term::number(q.tmdbid.as_deref()) {
                    push_pair(&mut url, "tmdb", &tmdb.to_string());
                } else {
                    push_pair(&mut url, "search", term().trim());
                }
            }
            SearchType::Tv => {
                let episode = episode_term(q, self.member.bare_episode);
                if let Some(imdb) = term::imdb(q) {
                    push_pair(&mut url, "imdb", &imdb);
                    push_pair(&mut url, "search", episode.trim());
                } else if let Some(tvdb) = term::number(q.tvdbid.as_deref()) {
                    push_pair(&mut url, "tvdb", &tvdb.to_string());
                    push_pair(&mut url, "search", episode.trim());
                } else {
                    push_pair(&mut url, "search", format!("{} {episode}", term()).trim());
                }
            }
        }
        Some(url)
    }

    pub(crate) fn search<'a>(&'a self, session: &'a mut Session, query: &Query, clock: Clock<'a>) -> SearchRun<'a> {
        let url = self.search_url(query);
        let state = match &url {
            None => State::Finished,
            Some(_) if token(session).is_none() => State::LoginDue,
            Some(_) => State::Search,
        };
        SearchRun { t: self, session, clock, url, state, logged_in: false, result: None, categories: query.categories.clone() }
    }
}

/// The episode part of a TV search (observed, `modes-tv`, `terms-a`, `terms-b`): `S01E02` (an
/// episode read as a number: `2a` is 2), `S01`, or `2024.01.15` for a daily show
/// (`season=2024&ep=01/15`). Season 0 is no season. An episode with no season is left out (CinemaZ,
/// PrivateHD, ExoticaZ: `Running Man`), except where the member has episodes without a season
/// (`bare`, AvistaZ's `Running Man E323`): `E<ep>` as given.
fn episode_term(q: &Query, bare: bool) -> String {
    let season = q.season.as_deref().map(str::trim).filter(|s| !s.is_empty()).and_then(|s| s.parse::<u32>().ok());
    let ep = q.ep.as_deref().map(str::trim).filter(|s| !s.is_empty());
    match (season, ep) {
        (None | Some(0), Some(ep)) if bare => format!("E{ep}"),
        // Season 0 is no season (observed, `tv-season0-only`: `season=0` alone is the term
        // alone, not `S00`).
        (None | Some(0), _) => String::new(),
        (Some(s), Some(e)) if e.contains('/') => format!("{s:04}.{}", e.replace('/', ".")),
        (Some(s), Some(e)) => match term::number(Some(e)) {
            Some(n) => format!("S{s:02}E{n:02}"),
            None => format!("S{s:02}E{e}"),
        },
        (Some(s), None) => format!("S{s:02}"),
    }
}

fn token(session: &Session) -> Option<&str> {
    session.cookies().iter().find(|(k, _)| k == TOKEN).map(|(_, v)| v.as_str()).filter(|t| !t.is_empty())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// A login is to be sent before the search.
    LoginDue,
    LoginWait,
    Search,
    SearchWait,
    Finished,
}

/// An AvistaZ search in progress.
pub struct SearchRun<'a> {
    t: &'a AvistaZ,
    session: &'a mut Session,
    clock: Clock<'a>,
    url: Option<String>,
    state: State,
    /// A login ran (or was adopted) in this search: a second refusal fails it.
    logged_in: bool,
    result: Option<Result<Releases, SearchError>>,
    /// The categories asked for: releases in none of them are left out (Prowlarr's).
    categories: Vec<u32>,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::LoginDue => {
                self.state = State::LoginWait;
                Step::Request(self.t.login_request())
            }
            State::Search => {
                self.state = State::SearchWait;
                let auth = format!("Bearer {}", token(self.session).unwrap_or(""));
                let url = self.url.clone().expect("a search with a URL");
                Step::Request(Request { method: Method::Get, url, headers: vec![("Accept".into(), "application/json".into()), ("Authorization".into(), auth)], body: None })
            }
            State::Finished => Step::Done(self.result.take().unwrap_or_else(|| Ok(Releases::default())).map(|releases| Outcome { releases, grabbed: None })),
            State::LoginWait | State::SearchWait => panic!("AvistaZ: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        match self.state {
            State::LoginWait => self.read_login(&resp),
            State::SearchWait => self.read_search(&resp),
            _ => panic!("AvistaZ: an answer nobody asked for"),
        }
    }

    fn fail(&mut self, e: SearchError) {
        self.result = Some(Err(e));
        self.state = State::Finished;
    }

    fn read_login(&mut self, resp: &Response) {
        match resp.status {
            200 => match auth_token(&resp.body) {
                Ok(Some(t)) if !t.is_empty() => {
                    self.session.set(TOKEN, &t);
                    self.logged_in = true;
                    self.state = State::Search;
                }
                Ok(_) => self.fail(SearchError::Login(LoginError::Rejected("the site's login answer holds no token".into()))),
                Err(_) => self.fail(SearchError::Login(LoginError::Rejected("Invalid response from AvistaZ, the response is not valid JSON".into()))),
            },
            401 | 422 => self.fail(SearchError::Login(LoginError::Rejected(message(&resp.body).unwrap_or_else(|| "Unauthorized request to indexer".into())))),
            s => self.fail(SearchError::Login(LoginError::Status(s))),
        }
    }

    fn read_search(&mut self, resp: &Response) {
        match resp.status {
            401 | 412 if !self.logged_in => {
                self.session.clear();
                self.state = State::LoginDue;
            }
            401 | 412 => self.fail(SearchError::LoggedOut(resp.status)),
            404 => {
                self.result = Some(Ok(Releases::default()));
                self.state = State::Finished;
            }
            200 => {
                let ct = resp.header("content-type").unwrap_or("");
                if !ct.contains("application/json") {
                    return self.fail(SearchError::Response(format!("the site answered {ct:?}, not JSON")));
                }
                let read = read_rows(self.t.member, &self.t.caps.map, &resp.body, &self.clock, &self.categories);
                self.result = Some(read);
                self.state = State::Finished;
            }
            s => self.fail(SearchError::Status(s)),
        }
    }

    /// The login is the next request (no token, or the site turned the search away).
    pub fn login_due(&self) -> bool {
        self.state == State::LoginDue
    }

    pub fn logging_in(&self) -> bool {
        matches!(self.state, State::LoginDue | State::LoginWait)
    }

    pub fn adopt_session(&mut self, session: Session) {
        assert_eq!(self.state, State::LoginDue, "AvistaZ: adopt_session without a login due");
        *self.session = session;
        self.logged_in = true;
        self.state = State::Search;
    }

    pub fn session(&self) -> &Session {
        self.session
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// The site's `message`, from an error answer.
fn message(body: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(body).ok()?;
    v.get("message")?.as_str().map(str::to_string)
}

/// The login answer's token: `Err` when it is not JSON, `Ok(None)` without a token.
fn auth_token(body: &[u8]) -> Result<Option<String>, ()> {
    let v: Value = serde_json::from_slice(body).map_err(|_| ())?;
    Ok(v.get("token").and_then(Value::as_str).map(str::to_string))
}

/// A row's field read as the API's type for it, as Prowlarr's reader holds it (a value of
/// another type fails the search; absent or null is none).
struct Fields<'r>(&'r serde_json::Map<String, Value>);

impl Fields<'_> {
    fn get(&self, name: &str) -> Option<&Value> {
        self.0.get(name).filter(|v| !v.is_null())
    }

    fn text(&self, name: &str) -> Result<Option<String>, SearchError> {
        match self.get(name) {
            None => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(v) => Err(SearchError::Row(format!("`{name}` is not text: {v}"))),
        }
    }

    fn int(&self, name: &str) -> Result<Option<i64>, SearchError> {
        match self.get(name) {
            None => Ok(None),
            Some(v) => v.as_i64().map(Some).ok_or_else(|| SearchError::Row(format!("`{name}` is not a whole number: {v}"))),
        }
    }

    fn double(&self, name: &str) -> Result<Option<f64>, SearchError> {
        match self.get(name) {
            None => Ok(None),
            Some(v) => v.as_f64().map(Some).ok_or_else(|| SearchError::Row(format!("`{name}` is not a number: {v}"))),
        }
    }

    /// Checks `category` is an object of texts (or null) when given.
    fn category_object(&self) -> Result<(), SearchError> {
        match self.get("category") {
            None => Ok(()),
            Some(Value::Object(o)) if o.values().all(|v| v.is_string() || v.is_null()) => Ok(()),
            Some(v) => Err(SearchError::Row(format!("`category` is not an object of texts: {v}"))),
        }
    }

    /// The `language` of each entry of a list, one per line; none for no list or no entries.
    fn languages(&self, name: &str) -> Result<Option<String>, SearchError> {
        let Some(v) = self.get(name) else { return Ok(None) };
        let list = v.as_array().ok_or_else(|| SearchError::Row(format!("`{name}` is not a list: {v}")))?;
        let names: Vec<&str> = list.iter().filter_map(|x| x.get("language").and_then(Value::as_str)).collect();
        Ok((!names.is_empty()).then(|| names.join("\n")))
    }
}

/// An id's text: a string as it is, a number as its digits.
fn id_text(ids: Option<&Value>, name: &str) -> Option<String> {
    match ids?.get(name)? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// The page's releases, newest first; a row without a size, title or category dropped; only
/// those in the categories asked for.
fn read_rows(member: &Member, map: &CategoryMap, body: &[u8], clock: &Clock<'_>, requested: &[u32]) -> Result<Releases, SearchError> {
    let page: Value = serde_json::from_slice(body).map_err(|e| SearchError::Response(format!("not the API's JSON: {e}")))?;
    let rows = page.get("data").and_then(Value::as_array).ok_or_else(|| SearchError::Response("the answer has no `data` list".into()))?;
    // The `category` keys in the answer's order (`Value` sorts an object's keys), read only by
    // the members whose rows' categories are those keys.
    let keys = match member.rows {
        RowCategories::ByKey(_) => serde_json::from_slice::<keys::Page>(body).map_err(|e| SearchError::Response(format!("not the API's JSON: {e}")))?.0,
        RowCategories::ByType(_) => Vec::new(),
    };
    let mut out: Vec<(Release, Option<u64>)> = Vec::with_capacity(rows.len());
    for (n, row) in rows.iter().enumerate() {
        let f = Fields(row.as_object().ok_or_else(|| SearchError::Row(format!("a row that is not an object: {row}")))?);
        // Read for every member (Prowlarr's reader holds each as text, `category` as an object
        // of texts: a value of another kind fails the search, observed `cat-list`,
        // `cat-number-key`), used by one kind of member each.
        let (kind, quality) = (f.text("type")?, f.text("video_quality")?);
        f.category_object()?;
        let categories = match member.rows {
            RowCategories::ByType(_) => vec![category(kind.as_deref(), quality.as_deref())?],
            RowCategories::ByKey(_) => {
                // A row without the object fails the search (observed, `cat-null`); every key's
                // categories in turn, a category twice when two keys give it (observed, `rows`:
                // `{"2", "3"}` gave 6050, 100002, 6050, 100003); none mapped drops the row.
                let ids = keys.get(n).and_then(Option::as_ref).ok_or_else(|| SearchError::Row("a row without its `category` object".into()))?;
                let mut out = Vec::new();
                for id in ids {
                    let from = out.len();
                    map.add_release_categories(id, &mut out, from);
                }
                out
            }
        };
        let date = f.text("created_at_iso")?;
        let published = date.as_deref().and_then(|d| term::date(d, clock)).ok_or_else(|| SearchError::Row(format!("the date {date:?} cannot be read")))?;
        let (seed, leech) = (f.int("seed")?, f.int("leech")?);
        let (files, grabs) = (f.int("file_count")?, f.int("completed")?);
        let (dvf, uvf) = (f.double("download_multiply")?, f.double("upload_multiply")?);
        let (url, download, hash) = (f.text("url")?, f.text("download")?, f.text("info_hash")?);
        let (languages, subs) = (f.languages("audio")?, f.languages("subtitle")?);
        // Dropped (observed): a row without a size, or without a title (a blank one assumed
        // the same).
        let Some(size) = f.int("file_size")? else { continue };
        let Some(title) = f.text("file_name")?.filter(|t| !t.trim().is_empty()) else { continue };
        if !dredgr_engine::categories::wanted(&categories, requested) {
            continue;
        }
        let count = |n: Option<i64>| n.and_then(|n| u64::try_from(n).ok());
        let ids = f.get("movie_tv");
        let gb = size as f64 / 1024f64.powi(3);
        let seed_time = if size > 0 {
            if gb > 50.0 { ((100.0 * gb.ln() - 219.2023) as i64 * 3600).max(0) as u64 } else { 259_200 + (gb * 7200.0) as u64 }
        } else {
            259_200
        };
        let release = Release {
            title,
            guid: url.clone(),
            details: url,
            download,
            categories,
            infohash: hash,
            size: Some(size),
            files: count(files),
            grabs: count(grabs),
            seeders: count(seed),
            leechers: count(leech),
            published,
            download_volume_factor: dvf,
            upload_volume_factor: uvf,
            minimum_ratio: Some(1.0),
            minimum_seed_time: Some(seed_time),
            languages,
            subs,
            imdb: id_text(ids, "imdb").and_then(|t| term::imdb_number(&t)),
            tmdb: id_text(ids, "tmdb").and_then(|t| term::number(Some(&t))),
            tvdb: id_text(ids, "tvdb").and_then(|t| term::number(Some(&t))),
            ..Release::default()
        };
        let peers = match (seed, leech) {
            (Some(s), Some(l)) => u64::try_from(s.saturating_add(l)).ok(),
            _ => None,
        };
        out.push((release, peers));
    }
    // Newest first; rows of one date keep the site's order.
    out.sort_by_key(|(r, _)| std::cmp::Reverse(r.published));
    let mut releases = Releases::default();
    releases.reserve(out.len(), 256);
    for (r, peers) in &out {
        releases.push_with_peers(r, *peers);
    }
    Ok(releases)
}

/// A row's category from its type and video quality; a type the tracker is not known to have
/// fails the search (Prowlarr's).
fn category(kind: Option<&str>, quality: Option<&str>) -> Result<u32, SearchError> {
    let hd = matches!(quality, Some("1080p" | "1080i" | "720p"));
    let uhd = quality == Some("2160p");
    let kind = kind.ok_or_else(|| SearchError::Row("a row without a type".into()))?;
    Ok(match kind.to_uppercase().as_str() {
        "MOVIE" if hd => 2040,
        "MOVIE" if uhd => 2045,
        "MOVIE" => 2030,
        "TV-SHOW" if hd => 5040,
        "TV-SHOW" if uhd => 5045,
        "TV-SHOW" => 5030,
        "MUSIC" => 3000,
        _ => return Err(SearchError::Row(format!("a row of a type AvistaZ is not known to have: {kind:?}"))),
    })
}

/// The `category` keys of each row in the order the answer gives them (Prowlarr reads the object
/// into a .NET dictionary, which keeps it; `serde_json::Value` would sort them). Only the keys:
/// the values' kinds are checked on the `Value` read.
mod keys {
    use std::fmt;

    use serde::de::{Deserialize, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};

    /// Per row of `data`, its keys; none where the row has no `category` or it is null.
    pub(super) struct Page(pub(super) Vec<Option<Vec<String>>>);

    struct Rows(Vec<Option<Vec<String>>>);
    struct Row(Option<Vec<String>>);
    struct Keys(Option<Vec<String>>);

    /// A visitor of one kind of value (`$what`) into `$out`, by the `visit_*` functions given.
    macro_rules! visitor {
        ($name:ident, $out:ty, $what:literal, $($body:tt)*) => {
            struct $name;
            impl<'de> Visitor<'de> for $name {
                type Value = $out;
                fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    f.write_str($what)
                }
                $($body)*
            }
        };
    }

    visitor!(PageV, Page, "the API's answer object",
        fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<Page, A::Error> {
            let mut rows = Vec::new();
            while let Some(k) = m.next_key::<String>()? {
                if k == "data" {
                    rows = m.next_value::<Rows>()?.0;
                } else {
                    m.next_value::<IgnoredAny>()?;
                }
            }
            Ok(Page(rows))
        }
    );
    visitor!(RowsV, Rows, "a list of rows",
        fn visit_seq<A: SeqAccess<'de>>(self, mut s: A) -> Result<Rows, A::Error> {
            let mut rows = Vec::new();
            while let Some(r) = s.next_element::<Row>()? {
                rows.push(r.0);
            }
            Ok(Rows(rows))
        }
    );
    visitor!(RowV, Row, "a row object",
        fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<Row, A::Error> {
            let mut keys = None;
            while let Some(k) = m.next_key::<String>()? {
                if k == "category" {
                    keys = m.next_value::<Keys>()?.0;
                } else {
                    m.next_value::<IgnoredAny>()?;
                }
            }
            Ok(Row(keys))
        }
    );
    visitor!(KeysV, Keys, "an object",
        fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<Keys, A::Error> {
            let mut keys = Vec::new();
            while let Some(k) = m.next_key::<String>()? {
                m.next_value::<IgnoredAny>()?;
                keys.push(k);
            }
            Ok(Keys(Some(keys)))
        }
    );

    impl<'de> Deserialize<'de> for Page {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            d.deserialize_map(PageV)
        }
    }
    impl<'de> Deserialize<'de> for Rows {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            d.deserialize_seq(RowsV)
        }
    }
    impl<'de> Deserialize<'de> for Row {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            d.deserialize_map(RowV)
        }
    }
    impl<'de> Deserialize<'de> for Keys {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            d.deserialize_option(KeysOpt)
        }
    }

    /// `null` or an object.
    struct KeysOpt;
    impl<'de> Visitor<'de> for KeysOpt {
        type Value = Keys;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("an object or null")
        }
        fn visit_none<E>(self) -> Result<Keys, E> {
            Ok(Keys(None))
        }
        fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Keys, D::Error> {
            d.deserialize_map(KeysV)
        }
    }
}

#[cfg(test)]
mod tests {
    use dredgr_engine::date::{Clock, Timestamp, UTC};

    use super::*;

    fn row(category: &str, kind: &str) -> String {
        format!(r#"{{"url":"u","download":"d","category":{category},"created_at_iso":"2026-11-10T12:00:00Z","file_name":"t","type":{kind},"file_size":1,"seed":1,"leech":0}}"#)
    }

    fn read(member: &'static Member, rows: &[String], requested: &[u32]) -> Result<Vec<Vec<u32>>, SearchError> {
        let t = AvistaZ::new(member, "http://x/".into(), |_| "v");
        let body = format!(r#"{{"data":[{}],"meta":{{"category":{{"9":"x"}}}}}}"#, rows.join(","));
        let clock = Clock { now: Timestamp(0), zone: &UTC };
        read_rows(member, &t.caps.map, body.as_bytes(), &clock, requested).map(|r| r.iter().map(|r| r.categories().to_vec()).collect())
    }

    /// ExoticaZ's categories are its `category` keys in the answer's order, each key's standard
    /// and custom category (twice where two keys give one); none mapped drops the row; its type
    /// is not read. A `category` null, a list or with a number fails the search, for every
    /// member (the reader is shared).
    #[test]
    fn categories_by_key_keep_the_answers_order() {
        let got = read(&EXOTICAZ, &[row(r#"{"6":"BluRay","4":"x"}"#, r#""Anime""#), row(r#"{"2":"a","3":null}"#, "null"), row(r#"{"99":"x"}"#, "null"), row("{}", "null")], &[]).expect("read");
        assert_eq!(got, [vec![6040, 100_006, 6050, 100_004], vec![6050, 100_002, 6050, 100_003]]);
        assert_eq!(read(&EXOTICAZ, &[row(r#"{"6":"a"}"#, "null"), row(r#"{"7":"a"}"#, "null")], &[6060]).expect("read"), [vec![6060, 100_007]]);
        for bad in ["null", r#"["1"]"#, r#"{"1":5}"#] {
            assert!(read(&EXOTICAZ, &[row(bad, "null")], &[]).is_err(), "{bad}");
        }
        assert!(read(&AVISTAZ, &[row(r#"{"1":5}"#, r#""Movie""#)], &[]).is_err());
        assert_eq!(read(&AVISTAZ, &[row("null", r#""Movie""#)], &[]).expect("read"), [vec![2030]]);
        assert!(read(&CINEMAZ, &[row(r#"{"1":"Movie"}"#, r#""Anime""#)], &[]).is_err(), "the base refuses a type it does not know");
    }

    /// The episode term: AvistaZ's `E<ep>` without a season, the others nothing.
    #[test]
    fn only_avistaz_searches_an_episode_without_a_season() {
        let q = |season: Option<&str>, ep: Option<&str>| Query { season: season.map(str::to_string), ep: ep.map(str::to_string), ..Query::default() };
        assert_eq!(episode_term(&q(None, Some("323")), true), "E323");
        assert_eq!(episode_term(&q(Some("0"), Some("5")), true), "E5");
        assert_eq!(episode_term(&q(None, Some("323")), false), "");
        assert_eq!(episode_term(&q(Some("0"), Some("5")), false), "");
        assert_eq!(episode_term(&q(Some("1"), Some("2")), false), "S01E02");
        for bare in [true, false] {
            assert_eq!(episode_term(&q(Some("0"), None), bare), "", "season 0 alone is no season");
        }
    }
}
