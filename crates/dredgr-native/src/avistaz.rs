//! The AvistaZ family: AvistaZ, CinemaZ, PrivateHD, ExoticaZ and AnimeZ, whose protocol Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/Avistaz/` and each member's file speak (read as data, the
//! custom-code rule); no public API documentation could be read without an account. Checked
//! against Prowlarr in the mock: goldens `native/<member>.json` (`cargo xt compare native`),
//! replayed by `compare_native::replay`.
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
//! - AnimeZ has its own query (`limit`, `format[]` per category, `freeleech=1`, the term; no
//!   `in`, `type` or filters), reads a row's categories from its `format` and its title from
//!   `release_title` before `file_name`, and fetches files with the token ([`GrabRun`]: a 401
//!   logs in again once; the token follows a redirect, as Prowlarr's).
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
use dredgr_engine::search::{Grabbed, Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};
use serde::de::MapAccess;
use serde_json::Value;

use crate::shape::{self, Entries, Field, List, Obj, Object, next, skip};
use crate::{Rows, Setting, SettingKind, Spec, push_pair, term};

/// The settings every member asks for (Prowlarr's `AvistazSettings`).
const SETTINGS: &[Setting] = &[
    Setting {
        name: "username",
        label: "Username",
        kind: SettingKind::Text,
        help: "Site Username (only member rank and above can use the API on this indexer)",
        required: true,
        default: "",
    },
    Setting {
        name: "password",
        label: "Password",
        kind: SettingKind::Password,
        help: "Site Password",
        required: true,
        default: "",
    },
    Setting {
        name: "pid",
        label: "PID",
        kind: SettingKind::Password,
        help: "PID from My Account or My Profile page",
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

const DECLARED: &[&str] =
    &["native-login-first", "native-5xx-asked-again", "native-force-save", "native-add-empty", "rows-left-out"];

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
    /// The book search's parameters: AnimeZ offers it (`q`) but asks the site nothing for it.
    book: &'static [&'static str],
    /// AnimeZ's own ways: its query, its title rule and its files fetched with the token.
    animez: bool,
}

/// Where a row's categories come from.
#[derive(Debug)]
enum RowCategories {
    /// Its `type` and `video_quality` (the base's parser); the caps map each tracker type to
    /// these standard categories, with no names.
    Type(&'static [(&'static str, &'static [u32])]),
    /// The keys of its `category` object, each a tracker id mapped to a standard category with
    /// a name (a custom category too), as ExoticaZ's parser reads them.
    Keys(&'static [(&'static str, u32, &'static str)]),
    /// Its `format`, a tracker id mapped as `Keys`'s (AnimeZ).
    Format(&'static [(&'static str, u32, &'static str)]),
}

/// The base's type categories: movies and TV, each with its three qualities.
const BY_TYPE: RowCategories =
    RowCategories::Type(&[("1", &[2000, 2045, 2040, 2030]), ("2", &[5000, 5045, 5040, 5030])]);

const fn spec(id: &'static str, name: &'static str, description: &'static str, links: &'static [&'static str]) -> Spec {
    Spec {
        id,
        name,
        implementation: name,
        description,
        language: "en-US",
        links,
        legacy: &[],
        privacy: Privacy::Private,
        settings: SETTINGS,
        compared_with: "3.1.0.5799",
        declared: DECLARED,
        pages: false,
        lengths: &[],
        query_limit: None,
    }
}

pub const AVISTAZ: Member = Member {
    spec: spec("avistaz", "AvistaZ", "Aka AsiaTorrents", &["https://avistaz.to/"]),
    tv: &["q", "season", "ep", "imdbid", "tvdbid", "genre"],
    movie: &["q", "imdbid", "tmdbid", "genre"],
    rows: BY_TYPE,
    bare_episode: true,
    book: &[],
    animez: false,
};

pub const CINEMAZ: Member = Member {
    spec: spec(
        "cinemaz",
        "CinemaZ",
        "CinemaZ (EuTorrents) is a Private Torrent Tracker for FOREIGN NON-ASIAN MOVIES.",
        &["https://cinemaz.to/"],
    ),
    tv: &["q", "season", "ep", "imdbid", "genre"],
    movie: &["q", "imdbid", "genre"],
    rows: BY_TYPE,
    bare_episode: false,
    book: &[],
    animez: false,
};

pub const PRIVATEHD: Member = Member {
    spec: spec(
        "privatehd",
        "PrivateHD",
        "PrivateHD (PHD) is a Private Torrent Tracker for HD MOVIES / TV and the sister-site of AvistaZ, CinemaZ, ExoticaZ, and AnimeZ",
        &["https://privatehd.to/"],
    ),
    tv: &["q", "season", "ep", "imdbid", "tvdbid", "genre"],
    movie: &["q", "imdbid", "tmdbid", "genre"],
    rows: BY_TYPE,
    bare_episode: false,
    book: &[],
    animez: false,
};

pub const EXOTICAZ: Member = Member {
    spec: spec(
        "exoticaz",
        "ExoticaZ",
        "ExoticaZ (YourExotic) is a Private Torrent Tracker for 3X",
        &["https://exoticaz.to/"],
    ),
    tv: &[],
    movie: &[],
    rows: RowCategories::Keys(&[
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
    book: &[],
    animez: false,
};

pub const ANIMEZ: Member = Member {
    spec: spec(
        "animez",
        "AnimeZ",
        "AnimeZ (ex-AnimeTorrents) is a Private Torrent Tracker for ANIME / MANGA",
        &["https://animez.to/"],
    ),
    tv: &["q", "season", "ep"],
    movie: &["q"],
    rows: RowCategories::Format(&[
        ("TV", 5070, "Anime > TV"),
        ("TV_SHORT", 5070, "Anime > TV Short"),
        ("MOVIE", 2000, "Anime > Movie"),
        ("SPECIAL", 5070, "Anime > Special"),
        ("OVA", 5070, "Anime > OVA"),
        ("ONA", 5070, "Anime > ONA"),
        ("MUSIC", 5070, "Anime > Music"),
        ("MANGA", 7030, "Manga > Manga"),
        ("NOVEL", 7060, "Manga > Novel"),
        ("ONE_SHOT", 7060, "Manga > One-Shot"),
    ]),
    bare_episode: false,
    book: &["q"],
    animez: true,
};

/// Every member, in Prowlarr's alphabetical order of the batch (AvistaZ first).
pub const MEMBERS: &[&Member] = &[&AVISTAZ, &CINEMAZ, &PRIVATEHD, &EXOTICAZ, &ANIMEZ];

/// The tracker's own limit between requests (Prowlarr's `RateLimit` for the family).
pub const SPACING: Duration = Duration::from_millis(6100);

/// Releases a page (Prowlarr's `PageSize`; no paging: the API is asked for one page).
const PAGE: u32 = 50;

const LOGIN_PATH: &str = "api/v1/jackett/auth";
const SEARCH_PATH: &str = "api/v1/jackett/torrents";
const TOKEN: &str = "token";
/// The stored setting Prowlarr keeps the last login's token in.
pub(crate) const STORED_TOKEN: &str = "token";

/// dredgr's session holding `token` (Prowlarr's kept one): `None` when it is empty.
pub(crate) fn session_of(token: &str) -> Option<Vec<(String, String)>> {
    (!token.is_empty()).then(|| vec![(TOKEN.to_string(), token.to_string())])
}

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
            RowCategories::Type(types) => types
                .iter()
                .flat_map(|(tracker, cats)| {
                    cats.iter().map(move |&standard| Mapping {
                        tracker: (*tracker).to_string(),
                        standard,
                        custom: None,
                        desc: None,
                        default: false,
                    })
                })
                .collect(),
            RowCategories::Keys(keys) | RowCategories::Format(keys) => keys
                .iter()
                .map(|&(tracker, standard, desc)| Mapping {
                    tracker: tracker.to_string(),
                    standard,
                    custom: Some(custom_id(tracker)),
                    desc: Some(desc.to_string()),
                    default: false,
                })
                .collect(),
        };
        let caps = Caps {
            limits: Some((PAGE, PAGE)),
            search: Mode { params: vec!["q"] },
            tv: Mode { params: member.tv.to_vec() },
            movie: Mode { params: member.movie.to_vec() },
            book: Mode { params: member.book.to_vec() },
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        AvistaZ {
            member,
            base,
            username: get("username").to_string(),
            password: get("password").to_string(),
            pid: get("pid").to_string(),
            freeleech: get("freeleechOnly") == "true",
            caps,
        }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        vec![self.username.as_str(), self.password.as_str(), self.pid.as_str(), self.pid.trim()]
    }

    fn login_request(&self) -> Request {
        let mut body = String::new();
        push_pair(&mut body, "username", &self.username);
        push_pair(&mut body, "password", &self.password);
        push_pair(&mut body, "pid", self.pid.trim());
        Request {
            method: Method::Post,
            url: format!("{}{LOGIN_PATH}", self.base),
            headers: vec![("Accept".into(), "application/json".into())],
            body: Some(body),
        }
    }

    /// The search's URL, or none when the site is not asked: a book search, categories asked
    /// for of which the tracker has none, a parameter the mode does not take (Prowlarr's,
    /// [`Caps::answers_empty`]).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        let mapped = self.caps.map.tracker_categories(&q.categories);
        if self.member.animez {
            return self.animez_url(q, &mapped);
        }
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

    /// AnimeZ's query (`AnimeZ.cs`): the limit, a `format[]` per tracker category asked for,
    /// `freeleech=1`, then the base's term per mode; no `in`, `type`, `tags` or resolution
    /// filter. The ids and genres its caps lack were answered empty before.
    fn animez_url(&self, q: &Query, mapped: &[String]) -> Option<String> {
        let mut url = format!("{}{SEARCH_PATH}?", self.base);
        push_pair(&mut url, "limit", &PAGE.min(q.limit.unwrap_or(PAGE)).to_string());
        for c in mapped {
            push_pair(&mut url, "format[]", c);
        }
        if self.freeleech {
            push_pair(&mut url, "freeleech", "1");
        }
        let term = term::sanitized(q.q.as_deref().unwrap_or(""));
        match q.kind {
            SearchType::Book => return None,
            SearchType::Tv => {
                push_pair(&mut url, "search", format!("{term} {}", episode_term(q, self.member.bare_episode)).trim())
            }
            SearchType::Search | SearchType::Music | SearchType::Movie => push_pair(&mut url, "search", term.trim()),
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
        SearchRun {
            t: self,
            session,
            clock,
            url,
            state,
            logged_in: false,
            result: None,
            categories: query.categories.clone(),
        }
    }
}

/// The episode part of a TV search (observed, `modes-tv`, `terms-a`, `terms-b`): `S01E02` (an
/// episode read as a number: `2a` is 2), `S01`, or `2024.01.15` for a daily show
/// (`season=2024&ep=01/15`, a date that exists). Season 0 is no season. An episode with no season is left out (CinemaZ,
/// PrivateHD, ExoticaZ: `Running Man`), except where the member has episodes without a season
/// (`bare`, AvistaZ's `Running Man E323`): `E<ep>` as given.
pub(crate) fn episode_term(q: &Query, bare: bool) -> String {
    let season = q.season.as_deref().map(str::trim).filter(|s| !s.is_empty()).and_then(|s| s.parse::<u32>().ok());
    let ep = q.ep.as_deref().map(str::trim).filter(|s| !s.is_empty());
    match (season, ep) {
        (None | Some(0), Some(ep)) if bare => format!("E{ep}"),
        // Season 0 is no season (observed, `tv-season0-only`: `season=0` alone is the term
        // alone, not `S00`).
        (None | Some(0), _) => String::new(),
        // A date that exists only (observed BeyondHD `tv-daily-bad`: `2024` and `13/45` are
        // `S2024E1345`).
        (Some(s), Some(e)) if i32::try_from(s).is_ok_and(|y| crate::btn::daily(y, e).is_some()) => {
            format!("{s:04}.{}", e.replace('/', "."))
        }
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
    LoginDue,
    LoginWait,
    Search,
    SearchWait,
    Finished,
}

pub struct SearchRun<'a> {
    t: &'a AvistaZ,
    session: &'a mut Session,
    clock: Clock<'a>,
    url: Option<String>,
    state: State,
    /// A login ran (or was adopted) in this search: a second refusal fails it.
    logged_in: bool,
    result: Option<Result<Outcome, SearchError>>,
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
                Step::Request(Request {
                    method: Method::Get,
                    url,
                    headers: vec![("Accept".into(), "application/json".into()), ("Authorization".into(), auth)],
                    body: None,
                })
            }
            State::Finished => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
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
        match read_login(self.session, resp) {
            Ok(()) => {
                self.logged_in = true;
                self.state = State::Search;
            }
            Err(e) => self.fail(e),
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
                self.result = Some(Ok(Outcome::default()));
                self.state = State::Finished;
            }
            200 => {
                let ct = resp.header("content-type").unwrap_or("");
                if !crate::names_json(ct) {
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

/// A login's answer: its token kept in `session`, or why it failed (401 or 422: refused, with
/// the site's message).
fn read_login(session: &mut Session, resp: &Response) -> Result<(), SearchError> {
    match resp.status {
        200 => match auth_token(&resp.body) {
            Ok(Some(t)) if !t.is_empty() => {
                session.set(TOKEN, &t);
                Ok(())
            }
            Ok(_) => Err(SearchError::Login(LoginError::Rejected("the site's login answer holds no token".into()))),
            Err(_) => Err(SearchError::Login(LoginError::Rejected(
                "Invalid response from AvistaZ, the response is not valid JSON".into(),
            ))),
        },
        401 | 422 => Err(SearchError::Login(LoginError::Rejected(
            message(&resp.body).unwrap_or_else(|| "Unauthorized request to indexer".into()),
        ))),
        s => Err(SearchError::Login(LoginError::Status(s))),
    }
}

/// Redirects a grab follows (Prowlarr's: the fifth ends it, as for any grab).
const MAX_GRAB_REDIRECTS: u32 = 4;

impl AvistaZ {
    /// Whether the member's files need the token (AnimeZ: `Authorization: Bearer`, JSON
    /// accepted, observed): its grabs run through [`GrabRun`]; the others' files are fetched as
    /// linked, without the session (observed, AvistaZ's `rows`).
    pub fn files_need_token(&self) -> bool {
        self.member.animez
    }

    pub(crate) fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> GrabRun<'a> {
        let state = if token(session).is_none() { State::LoginDue } else { State::Search };
        GrabRun { t: self, session, url: link.to_string(), hops: 0, state, logged_in: false, result: None }
    }
}

/// A grab of a file that needs the token, in progress (AnimeZ): logs in first without a token,
/// and once more when the site turns the file away with 401 (`AnimeZ.Download`; a second 401
/// fails it; 412 is not a login's cause here, observed `grab-412`); redirects followed, a magnet
/// one the grab's answer.
pub struct GrabRun<'a> {
    t: &'a AvistaZ,
    session: &'a mut Session,
    url: String,
    hops: u32,
    state: State,
    logged_in: bool,
    result: Option<Result<Grabbed, SearchError>>,
}

impl GrabRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::LoginDue => {
                self.state = State::LoginWait;
                Step::Request(self.t.login_request())
            }
            State::Search => {
                self.state = State::SearchWait;
                let auth = format!("Bearer {}", token(self.session).unwrap_or(""));
                Step::Request(Request {
                    method: Method::Get,
                    url: self.url.clone(),
                    headers: vec![("Accept".into(), "application/json".into()), ("Authorization".into(), auth)],
                    body: None,
                })
            }
            State::Finished => Step::Done(match self.result.take() {
                Some(Ok(g)) => Ok(Outcome { releases: Releases::default(), grabbed: Some(g), unread: None }),
                Some(Err(e)) => Err(e),
                None => Err(SearchError::Response("the grab ended without a file".into())),
            }),
            State::LoginWait | State::SearchWait => panic!("AvistaZ: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        match self.state {
            State::LoginWait => match read_login(self.session, &resp) {
                Ok(()) => {
                    self.logged_in = true;
                    self.state = State::Search;
                }
                Err(e) => self.finish(Err(e)),
            },
            State::SearchWait => self.read_file(resp),
            _ => panic!("AvistaZ: an answer nobody asked for"),
        }
    }

    fn finish(&mut self, r: Result<Grabbed, SearchError>) {
        self.result = Some(r);
        self.state = State::Finished;
    }

    fn read_file(&mut self, resp: Response) {
        match resp.status {
            401 if !self.logged_in => {
                self.session.clear();
                self.state = State::LoginDue;
            }
            300..=399 => {
                let Some(location) =
                    resp.header("location").map(str::trim).filter(|l| !l.is_empty()).map(str::to_string)
                else {
                    return self.finish(Err(SearchError::Status(resp.status)));
                };
                if location.len() > 7 && location[..7].eq_ignore_ascii_case("magnet:") {
                    return self.finish(Ok(Grabbed::Magnet(location)));
                }
                if self.hops >= MAX_GRAB_REDIRECTS {
                    return self.finish(Err(SearchError::Redirects(format!(
                        "the site redirected the grab more than {MAX_GRAB_REDIRECTS} times"
                    ))));
                }
                self.hops += 1;
                self.url = dredgr_engine::release::resolve_url(&self.url, &location);
                self.state = State::Search;
            }
            200..=299 => self.finish(Ok(Grabbed::File(resp))),
            s => self.finish(Err(SearchError::Status(s))),
        }
    }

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

/// The answer as read (`crate::shape`): the rows of its last `data`, each field Prowlarr's
/// `AvistazRelease` reads in its place, the rest skipped.
#[derive(Default)]
struct Page<'a> {
    data: Option<List<Obj<Row<'a>>>>,
}

const TYPE: usize = 0;
const QUALITY: usize = 1;
const FORMAT: usize = 2;
const RELEASE_TITLE: usize = 3;
const DATE: usize = 4;
const SEED: usize = 5;
const LEECH: usize = 6;
const FILE_COUNT: usize = 7;
const COMPLETED: usize = 8;
const DOWN: usize = 9;
const UP: usize = 10;
const URL: usize = 11;
const DOWNLOAD: usize = 12;
const HASH: usize = 13;
const SIZE: usize = 14;
const FILE_NAME: usize = 15;
const ROW_FIELDS: &[&str] = &[
    "type",
    "video_quality",
    "format",
    "release_title",
    "created_at_iso",
    "seed",
    "leech",
    "file_count",
    "completed",
    "download_multiply",
    "upload_multiply",
    "url",
    "download",
    "info_hash",
    "file_size",
    "file_name",
];

/// A row's field's place in [`ROW_FIELDS`].
fn row_slot(key: &str) -> Option<usize> {
    Some(match key {
        "type" => TYPE,
        "video_quality" => QUALITY,
        "format" => FORMAT,
        "release_title" => RELEASE_TITLE,
        "created_at_iso" => DATE,
        "seed" => SEED,
        "leech" => LEECH,
        "file_count" => FILE_COUNT,
        "completed" => COMPLETED,
        "download_multiply" => DOWN,
        "upload_multiply" => UP,
        "url" => URL,
        "download" => DOWNLOAD,
        "info_hash" => HASH,
        "file_size" => SIZE,
        "file_name" => FILE_NAME,
        _ => return None,
    })
}

#[derive(Default)]
struct Row<'a> {
    f: [Option<Field<'a>>; ROW_FIELDS.len()],
    category: Option<Entries<'a, Field<'a>>>,
    audio: Option<List<Obj<Language<'a>>>>,
    subtitle: Option<List<Obj<Language<'a>>>>,
    movie_tv: Option<Obj<Ids<'a>>>,
}

/// An entry of `audio` or `subtitle`.
#[derive(Default)]
struct Language<'a> {
    language: Option<Field<'a>>,
}

/// `movie_tv`'s ids.
#[derive(Default)]
struct Ids<'a> {
    imdb: Option<Field<'a>>,
    tmdb: Option<Field<'a>>,
    tvdb: Option<Field<'a>>,
}

impl<'de> Object<'de> for Page<'de> {
    fn field<A: MapAccess<'de>>(&mut self, key: &str, a: &mut A) -> Result<(), A::Error> {
        match key {
            "data" => self.data = Some(next(a)?),
            _ => skip(a)?,
        }
        Ok(())
    }
}

impl<'de> Object<'de> for Row<'de> {
    fn field<A: MapAccess<'de>>(&mut self, key: &str, a: &mut A) -> Result<(), A::Error> {
        match (key, row_slot(key)) {
            (_, Some(i)) => self.f[i] = Some(next(a)?),
            ("category", _) => self.category = Some(next(a)?),
            ("audio", _) => self.audio = Some(next(a)?),
            ("subtitle", _) => self.subtitle = Some(next(a)?),
            ("movie_tv", _) => self.movie_tv = Some(next(a)?),
            _ => skip(a)?,
        }
        Ok(())
    }
}

impl<'de> Object<'de> for Language<'de> {
    fn field<A: MapAccess<'de>>(&mut self, key: &str, a: &mut A) -> Result<(), A::Error> {
        match key {
            "language" => self.language = Some(next(a)?),
            _ => skip(a)?,
        }
        Ok(())
    }
}

impl<'de> Object<'de> for Ids<'de> {
    fn field<A: MapAccess<'de>>(&mut self, key: &str, a: &mut A) -> Result<(), A::Error> {
        match key {
            "imdb" => self.imdb = Some(next(a)?),
            "tmdb" => self.tmdb = Some(next(a)?),
            "tvdb" => self.tvdb = Some(next(a)?),
            _ => skip(a)?,
        }
        Ok(())
    }
}

/// A row's fields read as the API's type for each, as Prowlarr's reader holds it (a value of
/// another type fails the torrent (Prowlarr: the search); absent or null is none).
impl<'a> Row<'a> {
    fn get(&self, i: usize) -> Option<&Field<'a>> {
        self.f[i].as_ref().filter(|v| !matches!(v, Field::Null))
    }

    fn text(&self, i: usize) -> Result<Option<&str>, SearchError> {
        match self.get(i) {
            None => Ok(None),
            Some(Field::Text(s)) => Ok(Some(s)),
            Some(v) => Err(SearchError::Row(format!("`{}` is not text: {}", ROW_FIELDS[i], v.to_value()))),
        }
    }

    fn int(&self, i: usize) -> Result<Option<i64>, SearchError> {
        match self.get(i) {
            None => Ok(None),
            Some(Field::Int(n)) => Ok(Some(*n)),
            Some(v) => Err(SearchError::Row(format!("`{}` is not a whole number: {}", ROW_FIELDS[i], v.to_value()))),
        }
    }

    fn double(&self, i: usize) -> Result<Option<f64>, SearchError> {
        match self.get(i) {
            None => Ok(None),
            Some(Field::Int(n)) => Ok(Some(*n as f64)),
            Some(v) => v
                .to_value()
                .as_f64()
                .map(Some)
                .ok_or_else(|| SearchError::Row(format!("`{}` is not a number: {}", ROW_FIELDS[i], v.to_value()))),
        }
    }

    /// Checks `category` is an object of texts (or null) when given.
    fn category_object(&self) -> Result<(), SearchError> {
        match &self.category {
            None => Ok(()),
            Some(Entries::Other(v)) if v.is_null() => Ok(()),
            Some(c @ Entries::Is(_)) if c.kept().all(|v| matches!(v, Field::Text(_) | Field::Null)) => Ok(()),
            Some(c) => Err(SearchError::Row(format!("`category` is not an object of texts: {}", c.to_value()))),
        }
    }

    /// The `category` keys in the answer's order; none where it is absent or null.
    fn category_keys(&self) -> Option<impl Iterator<Item = &str>> {
        match &self.category {
            Some(Entries::Is(e)) => Some(e.iter().map(|(k, _)| &**k)),
            _ => None,
        }
    }
}

/// The `language` of each entry of a list, one per line; none for no list or no entries.
fn languages(list: Option<&List<Obj<Language<'_>>>>, name: &str) -> Result<Option<String>, SearchError> {
    let list = match list {
        None | Some(List::Null) => return Ok(None),
        Some(List::Items(l)) => l,
        Some(List::Other(v)) => return Err(SearchError::Row(format!("`{name}` is not a list: {v}"))),
    };
    let mut out: Option<String> = None;
    for l in list {
        if let Obj::Is(Language { language: Some(Field::Text(t)) }) = l {
            match &mut out {
                Some(o) => {
                    o.push('\n');
                    o.push_str(t);
                }
                None => out = Some(t.to_string()),
            }
        }
    }
    Ok(out)
}

/// An id's text: a string as it is, a number as its digits.
fn id_text(id: Option<&Field<'_>>) -> Option<String> {
    match id? {
        Field::Text(s) => Some(s.to_string()),
        Field::Int(n) => Some(n.to_string()),
        Field::Other(v) => match &**v {
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        },
        Field::Null | Field::Bool(_) => None,
    }
}

/// The page's releases, newest first; a row without a size, title or category dropped; only
/// those in the categories asked for.
fn read_rows(
    member: &Member,
    map: &CategoryMap,
    body: &[u8],
    clock: &Clock<'_>,
    requested: &[u32],
) -> Result<Outcome, SearchError> {
    let not_json = |e: serde_json::Error| SearchError::Response(format!("not the API's JSON: {e}"));
    let page = shape::from_slice::<Obj<Page>>(body).map_err(not_json)?;
    let rows = match &page {
        Obj::Is(Page { data: Some(List::Items(rows)) }) => rows,
        _ => return Err(SearchError::Response("the answer has no `data` list".into())),
    };
    let torrent = |row: &Obj<Row>| -> Result<Option<(Release, Option<u64>)>, SearchError> {
        let f = match row {
            Obj::Is(f) => f,
            Obj::Other(v) => return Err(SearchError::Row(format!("a row that is not an object: {v}"))),
        };
        // Read for every member (Prowlarr's reader holds each as text, `category` as an object
        // of texts: a value of another kind fails the torrent, Prowlarr the search, observed
        // `cat-list`, `cat-number-key`), used by one kind of member each.
        let (kind, quality, format) = (f.text(TYPE)?, f.text(QUALITY)?, f.text(FORMAT)?);
        let release_title = f.text(RELEASE_TITLE)?;
        f.category_object()?;
        let categories = match member.rows {
            RowCategories::Type(_) => vec![category(kind, quality)?],
            RowCategories::Keys(_) => {
                // A row without the object fails (Prowlarr: the search, `cat-null`); every key's
                // categories in turn, a category twice when two keys give it (observed, `rows`:
                // `{"2", "3"}` gave 6050, 100002, 6050, 100003); none mapped drops the row.
                let ids =
                    f.category_keys().ok_or_else(|| SearchError::Row("a row without its `category` object".into()))?;
                let mut out = Vec::new();
                for id in ids {
                    let from = out.len();
                    map.add_release_categories(id, &mut out, from);
                }
                out
            }
            RowCategories::Format(_) => {
                let mut out = Vec::new();
                if let Some(format) = format {
                    map.add_release_categories(format, &mut out, 0);
                }
                out
            }
        };
        let date = f.text(DATE)?;
        let published = date
            .and_then(|d| term::date(d, clock))
            .ok_or_else(|| SearchError::Row(format!("the date {date:?} cannot be read")))?;
        let (seed, leech) = (f.int(SEED)?, f.int(LEECH)?);
        let (files, grabs) = (f.int(FILE_COUNT)?, f.int(COMPLETED)?);
        let (dvf, uvf) = (f.double(DOWN)?, f.double(UP)?);
        let (url, download, hash) = (f.text(URL)?, f.text(DOWNLOAD)?, f.text(HASH)?);
        let (languages, subs) = (languages(f.audio.as_ref(), "audio")?, languages(f.subtitle.as_ref(), "subtitle")?);
        // Dropped (observed): a row without a size, or without a title (a blank one assumed
        // the same).
        let Some(size) = f.int(SIZE)? else { return Ok(None) };
        let file_name = f.text(FILE_NAME)?;
        let title = match release_title.filter(|t| member.animez && !t.trim().is_empty()) {
            Some(t) => Some(t),
            None => file_name,
        };
        let Some(title) = title.filter(|t| !t.trim().is_empty()) else { return Ok(None) };
        if !dredgr_engine::categories::wanted(&categories, requested) {
            return Ok(None);
        }
        let count = |n: Option<i64>| n.and_then(|n| u64::try_from(n).ok());
        let (imdb, tmdb, tvdb) = match &f.movie_tv {
            Some(Obj::Is(ids)) => (id_text(ids.imdb.as_ref()), id_text(ids.tmdb.as_ref()), id_text(ids.tvdb.as_ref())),
            _ => (None, None, None),
        };
        let gb = size as f64 / 1024f64.powi(3);
        let seed_time = if size > 0 {
            if gb > 50.0 {
                ((100.0 * gb.ln() - 219.2023) as i64 * 3600).max(0) as u64
            } else {
                259_200 + (gb * 7200.0) as u64
            }
        } else {
            259_200
        };
        let release = Release {
            title: title.to_string(),
            guid: url.map(str::to_string),
            details: url.map(str::to_string),
            download: download.map(str::to_string),
            categories,
            infohash: hash.map(str::to_string),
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
            imdb: imdb.and_then(|t| term::imdb_number(&t)),
            tmdb: tmdb.and_then(|t| term::number(Some(&t))),
            tvdb: tvdb.and_then(|t| term::number(Some(&t))),
            ..Release::default()
        };
        let peers = match (seed, leech) {
            (Some(s), Some(l)) => u64::try_from(s.saturating_add(l)).ok(),
            _ => None,
        };
        Ok(Some((release, peers)))
    };
    let mut out: Vec<(Release, Option<u64>)> = Vec::with_capacity(rows.len());
    let mut tally = Rows::default();
    for row in rows {
        if let Some(Some(read)) = tally.count(torrent(row))? {
            out.push(read);
        }
    }
    out.sort_by_key(|(r, _)| std::cmp::Reverse(r.published));
    let mut releases = Releases::default();
    releases.reserve(out.len(), 256);
    for (r, peers) in &out {
        releases.push_with_peers(r, *peers);
    }
    tally.end(releases)
}

/// A row's category from its type and video quality; a type the tracker is not known to have
/// fails the torrent (Prowlarr's: the search).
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

#[cfg(test)]
mod tests {
    use dredgr_engine::date::{Clock, Timestamp, UTC};
    use dredgr_engine::search::Unread;

    use super::*;

    fn row(category: &str, kind: &str) -> String {
        format!(
            r#"{{"url":"u","download":"d","category":{category},"created_at_iso":"2026-11-10T12:00:00Z","file_name":"t","type":{kind},"file_size":1,"seed":1,"leech":0}}"#
        )
    }

    fn read(member: &'static Member, rows: &[String], requested: &[u32]) -> Result<Vec<Vec<u32>>, SearchError> {
        let t = AvistaZ::new(member, "http://x/".into(), |_| "v");
        let body = format!(r#"{{"data":[{}],"meta":{{"category":{{"9":"x"}}}}}}"#, rows.join(","));
        let clock = Clock { now: Timestamp(0), zone: &UTC };
        read_rows(member, &t.caps.map, body.as_bytes(), &clock, requested)
            .map(|r| r.releases.iter().map(|r| r.categories().to_vec()).collect())
    }

    /// ExoticaZ's categories are its `category` keys in the answer's order, each key's standard
    /// and custom category (twice where two keys give one); none mapped drops the row; its type
    /// is not read. A `category` null, a list or with a number leaves the row out, the
    /// other rows read; a page of only such rows fails the search; the reader is shared.
    #[test]
    fn categories_by_key_keep_the_answers_order() {
        let got = read(
            &EXOTICAZ,
            &[
                row(r#"{"6":"BluRay","4":"x"}"#, r#""Anime""#),
                row(r#"{"2":"a","3":null}"#, "null"),
                row(r#"{"99":"x"}"#, "null"),
                row("{}", "null"),
            ],
            &[],
        )
        .expect("read");
        assert_eq!(got, [vec![6040, 100_006, 6050, 100_004], vec![6050, 100_002, 6050, 100_003]]);
        assert_eq!(
            read(&EXOTICAZ, &[row(r#"{"6":"a"}"#, "null"), row(r#"{"7":"a"}"#, "null")], &[6060]).expect("read"),
            [vec![6060, 100_007]]
        );
        for bad in ["null", r#"["1"]"#, r#"{"1":5}"#, "3", r#""1""#] {
            assert!(read(&EXOTICAZ, &[row(bad, "null")], &[]).is_err(), "{bad}");
        }
        assert!(read(&AVISTAZ, &[row(r#"{"1":5}"#, r#""Movie""#)], &[]).is_err());
        assert_eq!(read(&AVISTAZ, &[row("null", r#""Movie""#)], &[]).expect("read"), [vec![2030]]);
        assert!(
            read(&CINEMAZ, &[row(r#"{"1":"Movie"}"#, r#""Anime""#)], &[]).is_err(),
            "the base refuses a type it does not know"
        );
    }

    /// ExoticaZ's row whose `category` is of the wrong kind (a list, a number, a text, an object
    /// with a number) or null, or a row that is not an object, is left out and counted; the rows
    /// around it are read (Prowlarr: the search fails, `cat-list`, `cat-number-key`,
    /// `cat-null`). Only the answer's own `data` not a list still fails it.
    #[test]
    fn a_torrent_that_cannot_be_read_is_left_out() {
        let t = AvistaZ::new(&EXOTICAZ, "http://x/".into(), |_| "v");
        let clock = Clock { now: Timestamp(0), zone: &UTC };
        let page = |rows: &[String]| {
            read_rows(&EXOTICAZ, &t.caps.map, format!(r#"{{"data":[{}]}}"#, rows.join(",")).as_bytes(), &clock, &[])
        };
        let good = row(r#"{"2":"a"}"#, "null");
        for (bad, why) in [
            (row(r#"["1"]"#, "null"), r#"`category` is not an object of texts: ["1"]"#),
            (row("3", "null"), "`category` is not an object of texts: 3"),
            (row(r#""1""#, "null"), r#"`category` is not an object of texts: "1""#),
            (row(r#"{"1":5}"#, "null"), r#"`category` is not an object of texts: {"1":5}"#),
            (row("null", "null"), "a row without its `category` object"),
            ("[1]".to_string(), "a row that is not an object: [1]"),
        ] {
            let got = page(&[bad.clone(), good.clone(), bad.clone()]).expect(why);
            assert_eq!(
                got.releases.iter().map(|r| r.categories().to_vec()).collect::<Vec<_>>(),
                [vec![6050, 100_002]],
                "{why}"
            );
            assert_eq!(got.unread, Some(Unread { rows: 2, first: format!("row 0: {why}") }), "{why}");
            assert!(matches!(page(&[bad]), Err(SearchError::Row(m)) if m == why), "{why}");
        }
        for body in [r#"{"data":{"0":{}}}"#, r#"{"data":null}"#] {
            assert!(
                matches!(
                    read_rows(&EXOTICAZ, &t.caps.map, body.as_bytes(), &clock, &[]),
                    Err(SearchError::Response(_))
                ),
                "{body}"
            );
        }
    }

    fn answer(status: u16, headers: &[(&str, &str)], body: &str) -> Response {
        Response {
            status,
            headers: headers.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect(),
            body: body.as_bytes().to_vec(),
        }
    }

    /// AnimeZ's grab: the file with the token and JSON accepted; without a token a login
    /// first; a 401 logs in once more and asks again, a second 401 fails; a redirect to a magnet
    /// link is the grab's answer. The other members' files need no token.
    #[test]
    fn animez_grabs_with_the_token_and_logs_in_again_once() {
        let settings = |_: &str| "v";
        assert!(!AvistaZ::new(&AVISTAZ, "http://x/".into(), settings).files_need_token());
        let t = AvistaZ::new(&ANIMEZ, "http://x/".into(), settings);
        assert!(t.files_need_token());
        let login = answer(200, &[("content-type", "application/json")], r#"{"token":"tok2"}"#);
        let file = answer(200, &[("content-type", "application/x-bittorrent")], "d4:infod4:name1:xee");
        let unauthorized = answer(401, &[("content-type", "application/json")], r#"{"message":"Unauthenticated."}"#);
        let mut session = Session::default();
        session.set(TOKEN, "tok1");
        let mut sent = Vec::new();
        let mut answers = vec![unauthorized.clone(), login.clone(), file.clone()].into_iter();
        let got = crate::run_blocking(
            crate::NativeRun(crate::Inner::AvistaZGrab(t.grab(&mut session, "http://x/rss/download/1/a.torrent"))),
            |r| {
                sent.push((r.method, r.url.clone(), r.headers.clone()));
                answers.next().expect("an answer")
            },
        );
        assert!(matches!(got, Ok(Outcome { grabbed: Some(Grabbed::File(_)), .. })), "{got:?}");
        assert_eq!(sent.len(), 3);
        assert_eq!(
            sent[0].2,
            [
                ("Accept".to_string(), "application/json".to_string()),
                ("Authorization".to_string(), "Bearer tok1".to_string())
            ]
        );
        assert_eq!((sent[1].0, sent[1].1.as_str()), (Method::Post, "http://x/api/v1/jackett/auth"));
        assert_eq!(sent[2].2[1].1, "Bearer tok2");
        assert_eq!(token(&session), Some("tok2"));
        let mut answers = vec![unauthorized.clone(), login.clone(), unauthorized.clone()].into_iter();
        let got = crate::run_blocking(
            crate::NativeRun(crate::Inner::AvistaZGrab(t.grab(&mut session, "http://x/f"))),
            |_| answers.next().expect("an answer"),
        );
        assert!(matches!(got, Err(SearchError::Status(401))), "{got:?}");
        let mut empty = Session::default();
        let mut answers = vec![login, answer(302, &[("location", "magnet:?xt=urn:btih:00")], "")].into_iter();
        let got =
            crate::run_blocking(crate::NativeRun(crate::Inner::AvistaZGrab(t.grab(&mut empty, "http://x/f"))), |_| {
                answers.next().expect("an answer")
            });
        assert!(
            matches!(&got, Ok(Outcome { grabbed: Some(Grabbed::Magnet(m)), .. }) if m == "magnet:?xt=urn:btih:00"),
            "{got:?}"
        );
    }

    /// A search's answer names JSON in any case (RFC 9110 8.3.1); any other type fails it.
    #[test]
    fn a_search_answer_typed_json_in_any_case_is_read() {
        let t = AvistaZ::new(&AVISTAZ, "http://x/".into(), |_| "v");
        let query = Query { q: Some("x".into()), ..Query::default() };
        for (ct, ok) in [("Application/JSON", true), ("application/json; charset=utf-8", true), ("text/plain", false)] {
            let mut session = Session::default();
            session.set(TOKEN, "tok");
            let mut answers = vec![answer(200, &[("content-type", ct)], r#"{"data":[]}"#)].into_iter();
            let got = crate::run_blocking(
                crate::NativeRun(crate::Inner::AvistaZ(t.search(
                    &mut session,
                    &query,
                    Clock { now: Timestamp(1_795_877_402), zone: &UTC },
                ))),
                |_| answers.next().expect("one answer"),
            );
            assert_eq!(got.is_ok(), ok, "{ct}: {got:?}");
        }
    }

    /// AnimeZ's query: the limit, a `format[]` per tracker category asked for (a parent asks
    /// for its children's), `freeleech=1`, the term; no `in`, `type` or resolution filter; ids,
    /// genres and book searches ask nothing (observed, `native/animez.json`).
    #[test]
    fn animez_asks_its_own_query() {
        let t = AvistaZ::new(&ANIMEZ, "http://x/".into(), |k| if k == "freeleechOnly" { "true" } else { "v" });
        let q = |kind: SearchType, text: &str, cats: &[u32]| Query {
            kind,
            q: Some(text.into()),
            categories: cats.to_vec(),
            ..Query::default()
        };
        let url =
            |q: &Query| t.search_url(q).map(|u| u.trim_start_matches("http://x/api/v1/jackett/torrents?").to_string());
        assert_eq!(
            url(&q(SearchType::Search, "x", &[7000])).as_deref(),
            Some("limit=50&format[]=MANGA&format[]=NOVEL&format[]=ONE_SHOT&freeleech=1&search=x")
        );
        assert_eq!(
            url(&Query { season: Some("1".into()), ep: Some("2".into()), ..q(SearchType::Tv, "Show", &[]) }).as_deref(),
            Some("limit=50&freeleech=1&search=Show+S01E02")
        );
        assert_eq!(url(&q(SearchType::Music, "Album", &[])).as_deref(), Some("limit=50&freeleech=1&search=Album"));
        for asks_nothing in [
            q(SearchType::Book, "x", &[]),
            q(SearchType::Search, "x", &[2040]),
            Query { imdbid: Some("tt1".into()), ..q(SearchType::Movie, "", &[]) },
            Query { genre: Some("Drama".into()), ..q(SearchType::Tv, "x", &[]) },
        ] {
            assert_eq!(url(&asks_nothing), None, "{asks_nothing:?}");
        }
    }

    /// AnimeZ's rows: categories from `format` (any case; none mapped drops the row), the title
    /// from `release_title` unless blank, else `file_name`.
    #[test]
    fn animez_reads_format_and_release_title() {
        let t = AvistaZ::new(&ANIMEZ, "http://x/".into(), |_| "v");
        let row = |format: &str, release: &str, file: &str| {
            format!(
                r#"{{"url":"u","download":"d","created_at_iso":"2026-11-10T12:00:00Z","file_name":{file},"release_title":{release},"format":{format},"type":"Anime","file_size":1}}"#
            )
        };
        let body = format!(
            r#"{{"data":[{}]}}"#,
            [
                row(r#""TV""#, r#""Release""#, r#""file""#),
                row(r#""manga""#, r#"" ""#, r#""file2""#),
                row(r#""MKV""#, r#""a""#, r#""b""#),
                row("null", r#""a""#, r#""b""#),
                row(r#""NOVEL""#, r#""only""#, "null")
            ]
            .join(",")
        );
        let clock = Clock { now: Timestamp(0), zone: &UTC };
        let got: Vec<(String, Vec<u32>)> = read_rows(&ANIMEZ, &t.caps.map, body.as_bytes(), &clock, &[])
            .expect("read")
            .releases
            .iter()
            .map(|r| (r.title().to_string(), r.categories().to_vec()))
            .collect();
        let custom = |id: &str| custom_id(id);
        assert_eq!(
            got,
            [
                ("Release".to_string(), vec![5070, custom("TV")]),
                ("file2".to_string(), vec![7030, custom("MANGA")]),
                ("only".to_string(), vec![7060, custom("NOVEL")])
            ]
        );
    }

    /// The episode term: AvistaZ's `E<ep>` without a season, the others nothing.
    #[test]
    fn only_avistaz_searches_an_episode_without_a_season() {
        let q = |season: Option<&str>, ep: Option<&str>| Query {
            season: season.map(str::to_string),
            ep: ep.map(str::to_string),
            ..Query::default()
        };
        assert_eq!(episode_term(&q(None, Some("323")), true), "E323");
        assert_eq!(episode_term(&q(Some("0"), Some("5")), true), "E5");
        assert_eq!(episode_term(&q(None, Some("323")), false), "");
        assert_eq!(episode_term(&q(Some("0"), Some("5")), false), "");
        assert_eq!(episode_term(&q(Some("1"), Some("2")), false), "S01E02");
        for bare in [true, false] {
            assert_eq!(episode_term(&q(Some("0"), None), bare), "", "season 0 alone is no season");
        }
    }

    /// The typed read (`crate::shape`): a field of another kind is named with the value printed
    /// as a `Value` prints it (an object's keys sorted, a key given twice its last), numbers sorted
    /// into kinds as `as_i64` and `as_f64` do, odd language entries and ids passed over, and
    /// ExoticaZ's ordered keys (a key twice counted twice), read from the last `data` and the last
    /// `category` as every other field.
    #[test]
    fn shape_errors_name_the_value() {
        let good = r#"{"url":"u","category":{"1":"a"},"created_at_iso":"2026-11-10T12:00:00Z","file_name":"t","type":"Movie","file_size":1}"#;
        let with = |extra: &str| format!(r#"{{"data":[{}{extra}}}]}}"#, &good[..good.len() - 1]);
        let run = |member: &'static Member, body: &str| {
            let t = AvistaZ::new(member, "http://x/".into(), |_| "v");
            let clock = Clock { now: Timestamp(0), zone: &UTC };
            read_rows(member, &t.caps.map, body.as_bytes(), &clock, &[])
        };
        let row_error = |member, body: &str| match run(member, body) {
            Err(SearchError::Row(why)) => why,
            r => panic!("{body}: {r:?}"),
        };
        for (extra, want) in [
            (r#","type":{"b":1,"a":[2]}"#, r#"`type` is not text: {"a":[2],"b":1}"#),
            (r#","type":{"a":1,"a":"x"}"#, r#"`type` is not text: {"a":"x"}"#),
            (r#","category":{"1":"x","1":5}"#, r#"`category` is not an object of texts: {"1":5}"#),
            (r#","category":["1"]"#, r#"`category` is not an object of texts: ["1"]"#),
            (r#","seed":1.5"#, "`seed` is not a whole number: 1.5"),
            (r#","seed":18446744073709551615"#, "`seed` is not a whole number: 18446744073709551615"),
            (r#","leech":"3""#, r#"`leech` is not a whole number: "3""#),
            (r#","download_multiply":"1""#, r#"`download_multiply` is not a number: "1""#),
            (r#","audio":{"language":"x"}"#, r#"`audio` is not a list: {"language":"x"}"#),
            (r#","subtitle":"x""#, r#"`subtitle` is not a list: "x""#),
        ] {
            assert_eq!(row_error(&AVISTAZ, &with(extra)), want, "{extra}");
        }
        assert_eq!(row_error(&AVISTAZ, r#"{"data":[[1]]}"#), "a row that is not an object: [1]");
        let read = run(&AVISTAZ, &with(r#","category":{"1":5,"1":"x"},"upload_multiply":18446744073709551615,"download_multiply":1,"audio":[{"language":"x"},{"language":5},3,null,{"language":"y","language":null},{"language":"z"}],"subtitle":[],"movie_tv":{"imdb":1234567,"tmdb":12.0,"tvdb":"81189"}"#)).expect("read");
        let r = read.releases.get(0).expect("a release").to_owned();
        assert_eq!((r.languages.as_deref(), r.subs), (Some("x\nz"), None));
        assert_eq!((r.download_volume_factor, r.upload_volume_factor), (Some(1.0), Some(18_446_744_073_709_551_615.0)));
        assert_eq!((r.imdb, r.tmdb, r.tvdb), (Some(1_234_567), Some(12), Some(81189)));
        assert!(
            run(&AVISTAZ, &with(r#","movie_tv":[1]"#))
                .expect("read")
                .releases
                .get(0)
                .is_some_and(|r| r.to_owned().imdb.is_none())
        );
        let cats = |body: &str| {
            run(&EXOTICAZ, body).map(|o| o.releases.iter().map(|r| r.categories().to_vec()).collect::<Vec<_>>())
        };
        assert_eq!(
            cats(&with(r#","category":{"6":"a","2":"b","6":null}"#)).expect("read"),
            [vec![6040, 100_006, 6050, 100_002, 6040, 100_006]]
        );
        let ok = with("");
        for body in [
            format!(r#"{{"data":[1],{}"#, &ok[1..]),
            format!(r#"{{"data":null,{}"#, &ok[1..]),
            format!(r#"{{"data":[{{"category":[]}}],{}"#, &ok[1..]),
            with(r#","category":3,"category":{"1":"a"}"#),
        ] {
            assert_eq!(cats(&body).expect("read"), [vec![6040, 100_001]], "{body}");
            assert!(run(&AVISTAZ, &body).is_ok(), "{body}");
        }
        assert_eq!(
            row_error(&EXOTICAZ, &with(r#","category":{"1":"a"},"category":[]"#)),
            "`category` is not an object of texts: []"
        );
        for body in [r#"{"data":[]"#, r#"{"data":[]} x"#, "{\"data\":[\"\\ud800\"]}"] {
            let want = format!("not the API's JSON: {}", serde_json::from_str::<Value>(body).expect_err("not JSON"));
            assert!(matches!(run(&EXOTICAZ, body), Err(SearchError::Response(e)) if e == want), "{body}");
        }
        for body in ["[]", "{}", r#"{"data":{}}"#, r#"{"data":[],"data":null}"#] {
            assert!(
                matches!(run(&AVISTAZ, body), Err(SearchError::Response(e)) if e == "the answer has no `data` list"),
                "{body}"
            );
        }
    }
}
