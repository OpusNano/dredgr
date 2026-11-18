//! AvistaZ (NT-a2, D-236): its protocol as Prowlarr 2.7.0.5723's `Indexers/Definitions/Avistaz/`
//! and `AvistaZ.cs` speak it (read as data, the custom-code rule); no public API documentation
//! could be read without an account. Checked against Prowlarr in the mock: golden
//! `native/avistaz.json` (`cargo xt compare native avistaz`), replayed by `compare_native::replay`.
//!
//! - Login: `POST api/v1/jackett/auth` with the form `username`, `password`, `pid` (only the PID
//!   trimmed), asking for JSON; the answer's `token` is the session (kept as `token`). 401 or 422
//!   is a refused login with the site's `message`.
//! - Search: `GET api/v1/jackett/torrents?in=1&type=..&limit=..[&discount[]=1][&tags=..]
//!   [&video_quality[]=..][&imdb=..|&tmdb=..|&tvdb=..][&search=..]` with `Authorization: Bearer
//!   <token>`, asking for JSON; 401 or 412: log in again (once); 404: no releases; anything but 200
//!   with a JSON content type fails.
//! - Rows: `data`, each a release; one of a type it does not know fails the search; one without a
//!   size is dropped; newest first.
//!
//! Where dredgr differs from Prowlarr (`verify/EXPLAINED.toml`): a search with no token logs in
//! first, where Prowlarr asks with a bare `Bearer`, is turned away and then logs in.

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping};
use dredgr_engine::date::Clock;
use dredgr_engine::definition::Privacy;
use dredgr_engine::login::{LoginError, Session};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};
use serde_json::Value;

use crate::{Setting, SettingKind, Spec, push_pair, term};

pub const SPEC: Spec = Spec {
    id: "avistaz",
    name: "AvistaZ",
    description: "Aka AsiaTorrents",
    language: "en-US",
    links: &["https://avistaz.to/"],
    privacy: Privacy::Private,
    settings: &[
        Setting { name: "username", label: "Username", kind: SettingKind::Text, help: "Site Username (only member rank and above can use the API on this indexer)", required: true },
        Setting { name: "password", label: "Password", kind: SettingKind::Password, help: "Site Password", required: true },
        Setting { name: "pid", label: "PID", kind: SettingKind::Password, help: "PID from My Account or My Profile page", required: true },
        Setting { name: "freeleechOnly", label: "Freeleech Only", kind: SettingKind::Checkbox, help: "Search freeleech releases only", required: false },
    ],
    compared_with: "2.7.0.5723",
    declared: &["native-login-first", "native-5xx-asked-again", "native-force-save", "native-add-empty"],
};

/// The tracker's own limit between requests (Prowlarr's `RateLimit` for the family).
pub const SPACING: Duration = Duration::from_millis(6100);

/// Releases a page (Prowlarr's `PageSize`; no paging: the API is asked for one page).
const PAGE: u32 = 50;

const LOGIN_PATH: &str = "api/v1/jackett/auth";
const SEARCH_PATH: &str = "api/v1/jackett/torrents";
/// The session value the token is kept under.
const TOKEN: &str = "token";

/// The standard categories each tracker type maps to, in Prowlarr's order.
const CATEGORIES: &[(&str, &[u32])] = &[("1", &[2000, 2045, 2040, 2030]), ("2", &[5000, 5045, 5040, 5030])];

#[derive(Debug)]
pub struct AvistaZ {
    pub(crate) base: String,
    username: String,
    password: String,
    pid: String,
    freeleech: bool,
    pub(crate) caps: Caps,
}

impl AvistaZ {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> AvistaZ {
        let mappings = CATEGORIES.iter().flat_map(|(tracker, cats)| cats.iter().map(move |&standard| Mapping { tracker: (*tracker).to_string(), standard, custom: None, desc: None, default: false })).collect();
        let caps = Caps {
            limits: Some((PAGE, PAGE)),
            search: Mode { params: vec!["q"] },
            tv: Mode { params: vec!["q", "season", "ep", "imdbid", "tvdbid", "genre"] },
            movie: Mode { params: vec!["q", "imdbid", "tmdbid", "genre"] },
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        AvistaZ { base, username: get("username").to_string(), password: get("password").to_string(), pid: get("pid").to_string(), freeleech: get("freeleechOnly") == "true", caps }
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
                let episode = episode_term(q);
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

/// The episode part of a TV search (observed, `modes-tv`, `terms-a`, `terms-b`): AvistaZ has
/// episodes without a season (`Running Man E323`), so an episode with no season or season 0 is
/// `E<ep>` as given; otherwise `S01E02` (an episode read as a number: `2a` is 2), `S01`, or
/// `2024.01.15` for a daily show (`season=2024&ep=01/15`).
fn episode_term(q: &Query) -> String {
    let season = q.season.as_deref().map(str::trim).filter(|s| !s.is_empty()).and_then(|s| s.parse::<u32>().ok());
    let ep = q.ep.as_deref().map(str::trim).filter(|s| !s.is_empty());
    match (season, ep) {
        (None | Some(0), Some(ep)) => format!("E{ep}"),
        (Some(s), Some(e)) if e.contains('/') => format!("{s:04}.{}", e.replace('/', ".")),
        (Some(s), Some(e)) => match term::number(Some(e)) {
            Some(n) => format!("S{s:02}E{n:02}"),
            None => format!("S{s:02}E{e}"),
        },
        (Some(s), None) => format!("S{s:02}"),
        (None, None) => String::new(),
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
                let read = read_rows(&resp.body, &self.clock, &self.categories);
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

/// The page's releases, newest first; a row without a size or title dropped; only those in the
/// categories asked for.
fn read_rows(body: &[u8], clock: &Clock<'_>, requested: &[u32]) -> Result<Releases, SearchError> {
    let page: Value = serde_json::from_slice(body).map_err(|e| SearchError::Response(format!("not the API's JSON: {e}")))?;
    let rows = page.get("data").and_then(Value::as_array).ok_or_else(|| SearchError::Response("the answer has no `data` list".into()))?;
    let mut out: Vec<(Release, Option<u64>)> = Vec::with_capacity(rows.len());
    for row in rows {
        let f = Fields(row.as_object().ok_or_else(|| SearchError::Row(format!("a row that is not an object: {row}")))?);
        let category = category(f.text("type")?.as_deref(), f.text("video_quality")?.as_deref())?;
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
        if !dredgr_engine::categories::wanted(&[category], requested) {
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
            categories: vec![category],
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
