//! The SpeedApp family: SpeedApp.io and RetroFlix, whose protocol Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/SpeedApp/SpeedAppBase.cs`, `SpeedApp.cs` and
//! `RetroFlix.cs` speak (read as data, the custom-code rule); no public API documentation could
//! be read without an account. Checked against Prowlarr in the mock: goldens
//! `native/speedapp.json`, `speedapp-clock.json` and `retroflix.json` (`cargo xt compare native
//! speedapp retroflix`), replayed by `compare_native::replay`.
//!
//! - Login: `POST api/login` with the JSON `{"username": <email>, "password": ..}` as written;
//!   the answer's `token` (a text, or a number as its text) is the session, kept by Prowlarr in
//!   the hidden setting `apiKey` (what the import reads). Redirects followed; any other status
//!   than 2xx fails.
//! - Search: `GET api/torrent?itemsPerPage=<limit, at most 100>&sort=torrent.createdAt&direction=
//!   desc[&page=<offset / limit + 1>](&imdbId=tt..|&search=<term>)[&season=..][&episode=..]
//!   [&categories[]=<id>..]` with `Authorization: Bearer <token>`, asking for JSON. 401: log in
//!   again, once. Redirects followed; 429 and 5xx are the site's; any other status than 200, or
//!   a content type without `application/json`, fails.
//! - Answer ([`read`]): a JSON list of torrents, each field converted as Newtonsoft converts it
//!   into Prowlarr's typed torrent (keys in any case; a missing or null value its type's
//!   default); the title without `[REQUEST]` or `[REQUESTED]`, spaces and dots trimmed; the date
//!   read as .NET reads it, without an offset in UTC; files at `api/torrent/<id>/download` with the
//!   token. Prowlarr's term filter on the title and the short description together; one release
//!   per guid.
//! - Differences: a search with no token logs in first (EXPLAINED `native-login-first`); a
//!   missing factor is 1, not 0 (`speedapp-missing-factors`); counts below 0 and sums beyond 32
//!   bits (`speedapp-out-of-range`); fields Prowlarr reads but does not use are not checked
//!   (`speedapp-unused-fields`); the content type compared without case
//!   (`speedapp-content-type-case`); rows Prowlarr fails on are left out (`rows-left-out`).

use std::borrow::Cow;
use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::date::{Clock, Timestamp, UTC};
use dredgr_engine::definition::Privacy;
use dredgr_engine::login::{LoginError, Session};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases, resolve_url};
use dredgr_engine::search::{Grabbed, Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};
use serde::de::MapAccess;
use serde_json::Value;

use crate::iptorrents::MAX_REDIRECTS;
use crate::lenient::parse_int64;
use crate::shape::{self, Field, List, Obj, Object, next, skip};
use crate::{Rows, Setting, SettingKind, Spec, push_pair, term};

const SETTINGS: &[Setting] = &[
    Setting { name: "email", label: "Email", kind: SettingKind::Text, help: "Site Email", required: true, default: "" },
    Setting {
        name: "password",
        label: "Password",
        kind: SettingKind::Password,
        help: "Site Password",
        required: true,
        default: "",
    },
];

const DECLARED: &[&str] = &[
    "native-login-first",
    "native-force-save",
    "native-add-empty",
    "rows-left-out",
    "speedapp-missing-factors",
    "speedapp-out-of-range",
    "speedapp-unused-fields",
    "speedapp-content-type-case",
];

/// A member of the family: its spec, categories (tracker id, standard, name), spacing between
/// requests and seed time.
#[derive(Debug)]
pub struct Member {
    pub spec: Spec,
    categories: &'static [(&'static str, u32, &'static str)],
    pub spacing: Duration,
    seed_time: u64,
}

const fn spec(
    id: &'static str,
    name: &'static str,
    implementation: &'static str,
    description: &'static str,
    language: &'static str,
    links: &'static [&'static str],
    legacy: &'static [&'static str],
) -> Spec {
    Spec {
        id,
        name,
        implementation,
        description,
        language,
        links,
        legacy,
        privacy: Privacy::Private,
        settings: SETTINGS,
        compared_with: "3.1.0.5799",
        declared: DECLARED,
        pages: true,
        lengths: &[],
        query_limit: None,
    }
}

pub const SPEEDAPP: Member = Member {
    spec: spec(
        "speedapp",
        "SpeedApp.io",
        "SpeedApp",
        "SpeedApp is a ROMANIAN Private Torrent Tracker for MOVIES / TV / GENERAL",
        "ro-RO",
        &["https://speedapp.io/"],
        &["https://speedapp.io"],
    ),
    categories: &[
        ("38", 2000, "Movie Packs"),
        ("10", 2030, "Movies: SD"),
        ("35", 2030, "Movies: SD Ro"),
        ("8", 2040, "Movies: HD"),
        ("29", 2040, "Movies: HD Ro"),
        ("7", 2070, "Movies: DVD"),
        ("2", 2070, "Movies: DVD Ro"),
        ("17", 2050, "Movies: BluRay"),
        ("24", 2050, "Movies: BluRay Ro"),
        ("59", 2000, "Movies: Ro"),
        ("57", 2045, "Movies: 4K (2160p) Ro"),
        ("61", 2045, "Movies: 4K (2160p)"),
        ("41", 5000, "TV Packs"),
        ("66", 5000, "TV Packs Ro"),
        ("45", 5030, "TV Episodes"),
        ("46", 5030, "TV Episodes Ro"),
        ("43", 5040, "TV Episodes HD"),
        ("44", 5040, "TV Episodes HD Ro"),
        ("60", 5000, "TV Ro"),
        ("11", 4050, "Games: PC-ISO"),
        ("52", 1000, "Games: Console"),
        ("1", 4010, "Applications"),
        ("14", 4000, "Applications: Linux"),
        ("37", 4030, "Applications: Mac"),
        ("19", 4040, "Applications: Mobile"),
        ("62", 5000, "TV Cartoons"),
        ("3", 5070, "TV Anime / Hentai"),
        ("6", 7020, "E-books"),
        ("5", 3000, "Music"),
        ("64", 3020, "Music Video"),
        ("18", 8000, "Images"),
        ("22", 5060, "TV Sports"),
        ("58", 5060, "TV Sports Ro"),
        ("9", 5080, "TV Documentary"),
        ("63", 5080, "TV Documentary Ro"),
        ("65", 8000, "Tutorial"),
        ("67", 8010, "Miscellaneous"),
        ("15", 6000, "XXX Movies"),
        ("47", 6000, "XXX DVD"),
        ("48", 6000, "XXX HD"),
        ("49", 6060, "XXX Images"),
        ("50", 6000, "XXX Packs"),
        ("51", 6000, "XXX SD"),
    ],
    spacing: Duration::from_secs(2),
    seed_time: 172_800,
};

pub const RETROFLIX: Member = Member {
    spec: spec(
        "retroflix",
        "RetroFlix",
        "RetroFlix",
        "RetroFlix (RFX) is a Private Torrent Tracker for Classic Movies / TV / General Releases",
        "en-US",
        &["https://retroflix.club/"],
        &["https://retroflix.net/"],
    ),
    categories: &[
        ("401", 2000, "Movies"),
        ("402", 5000, "TV Series"),
        ("406", 3020, "Music Videos"),
        ("407", 5060, "Sports"),
        ("409", 7000, "Books"),
        ("408", 3000, "HQ Audio"),
    ],
    spacing: Duration::from_millis(2100),
    seed_time: 432_000,
};

pub const MEMBERS: &[&Member] = &[&SPEEDAPP, &RETROFLIX];

/// The setting Prowlarr keeps the login's token in (observed `kept`: `apiKey`).
pub(crate) const STORED_TOKEN: &str = "apiKey";

const TOKEN: &str = "token";

/// Prowlarr's page size (its caps' limits).
const PAGE: u32 = 100;

/// dredgr's session holding `token` (Prowlarr's kept one): `None` when it is empty.
pub(crate) fn session_of(token: &str) -> Option<Vec<(String, String)>> {
    (!token.is_empty()).then(|| vec![(TOKEN.to_string(), token.to_string())])
}

#[derive(Debug)]
pub struct SpeedApp {
    pub(crate) member: &'static Member,
    pub(crate) base: String,
    email: String,
    password: String,
    pub(crate) caps: Caps,
}

impl SpeedApp {
    pub(crate) fn new<'s>(member: &'static Member, base: String, get: impl Fn(&str) -> &'s str) -> SpeedApp {
        let mappings = member
            .categories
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
        SpeedApp { member, base, email: get("email").to_string(), password: get("password").to_string(), caps }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        vec![self.email.as_str(), self.password.as_str()]
    }

    /// The login: the JSON object as Newtonsoft writes it (observed `add-email-odd`: the values
    /// as written, `"` and `\` escaped, other characters kept).
    fn login_request(&self) -> Request {
        let text = |s: &str| serde_json::to_string(s).unwrap_or_default();
        let body = format!("{{\"username\":{},\"password\":{}}}", text(&self.email), text(&self.password));
        Request {
            method: Method::Post,
            url: format!("{}api/login", self.base),
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: Some(body),
        }
    }

    /// The search's address; none when the site is not asked (a mode or id the caps lack, a
    /// category the site does not have).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        let mut query = String::new();
        // The page as Prowlarr counts it (observed `paging`): the limit as asked up to 100 (0
        // as it is), the page only with a limit and an offset.
        let limit = q.limit.unwrap_or(PAGE).min(PAGE);
        push_pair(&mut query, "itemsPerPage", &limit.to_string());
        push_pair(&mut query, "sort", "torrent.createdAt");
        push_pair(&mut query, "direction", "desc");
        if let (Some(limit), Some(offset)) = (q.limit.filter(|&l| l > 0), q.offset.filter(|&o| o > 0)) {
            push_pair(&mut query, "page", &(offset / limit + 1).to_string());
        }
        // A show's or a film's IMDb id instead of the term (`tv-imdb-q`, `movie-imdb-q`); the
        // term trimmed and cleaned, sent empty too (`rss`).
        let imdb = if matches!(q.kind, SearchType::Tv | SearchType::Movie) { term::imdb(q) } else { None };
        match imdb {
            Some(id) => push_pair(&mut query, "imdbId", &id),
            None => push_pair(&mut query, "search", &term::sanitized(q.q.as_deref().unwrap_or("").trim())),
        }
        if q.kind == SearchType::Tv {
            if let Some(season) = q.season.as_deref().map(str::trim).and_then(|s| s.parse::<i32>().ok()) {
                push_pair(&mut query, "season", &season.to_string());
            }
            // The episode as given (`tv-daily`: `05/12`).
            if let Some(ep) = q.ep.as_deref() {
                push_pair(&mut query, "episode", ep);
            }
        }
        for cat in self.caps.map.tracker_categories(&q.categories) {
            push_pair(&mut query, "categories[]", &cat);
        }
        Some(format!("{}api/torrent?{query}", self.base))
    }

    fn download(&self, id: i32) -> String {
        format!("{}api/torrent/{id}/download", self.base)
    }
}

/// The login answer's token: a text, or a number as its text (`login-number-token`); none when
/// the answer is no JSON object or holds no token, an empty one or null (`login-*`).
fn auth_token(body: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(body);
    let v: Value = serde_json::from_str(&crate::torrentday::relaxed(&text)).ok()?;
    match v.as_object()?.iter().find(|(k, _)| k.eq_ignore_ascii_case("token")).map(|(_, v)| v)? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// The site's `message`, from an error answer.
fn message(body: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(body).ok()?;
    v.get("message")?.as_str().map(str::trim).filter(|m| !m.is_empty()).map(str::to_string)
}

fn token(session: &Session) -> Option<&str> {
    session.cookies().iter().find(|(k, _)| k == TOKEN).map(|(_, v)| v.as_str()).filter(|t| !t.is_empty())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    LoginDue,
    LoginWait,
    Ask,
    Wait,
}

/// The site's side of a search or a grab: the login when due (its redirects followed: observed
/// `login-redirect`, a 302 to a page asked with GET), the request with the token (its
/// redirects followed: `redirect-page`), and for a search a token the site turns away (401)
/// dropped and the login sent once more (`expired`; a second 401 is the answer, `e401-always`).
struct Exchange<'a> {
    t: &'a SpeedApp,
    session: &'a mut Session,
    url: String,
    state: State,
    /// Where the login was redirected to, while it is followed.
    login_at: Option<String>,
    login_hops: u32,
    hops: u32,
    /// A login ran (or was adopted) here: a second refusal is the answer.
    logged_in: bool,
    /// A 401 logs in again (searches; a grab's 401 is its answer, observed `grab-401`).
    relogin: bool,
}

/// What an answer did to an [`Exchange`].
enum Fed {
    /// The next request is due.
    Next,
    /// The request's answer, past logins and redirects.
    Answer(Response),
    Failed(SearchError),
}

impl<'a> Exchange<'a> {
    fn new(t: &'a SpeedApp, session: &'a mut Session, url: String, relogin: bool) -> Exchange<'a> {
        let state = if token(session).is_none() { State::LoginDue } else { State::Ask };
        Exchange { t, session, url, state, login_at: None, login_hops: 0, hops: 0, logged_in: false, relogin }
    }

    fn step(&mut self) -> Request {
        match self.state {
            State::LoginDue => {
                self.state = State::LoginWait;
                match &self.login_at {
                    Some(url) => Request { method: Method::Get, url: url.clone(), headers: Vec::new(), body: None },
                    None => self.t.login_request(),
                }
            }
            State::Ask => {
                self.state = State::Wait;
                let auth = format!("Bearer {}", token(self.session).unwrap_or(""));
                Request {
                    method: Method::Get,
                    url: self.url.clone(),
                    headers: vec![("Accept".into(), "application/json".into()), ("Authorization".into(), auth)],
                    body: None,
                }
            }
            State::LoginWait | State::Wait => panic!("SpeedApp: stepped while an answer is owed"),
        }
    }

    fn feed(&mut self, resp: Response) -> Fed {
        match self.state {
            State::LoginWait => self.read_login(&resp),
            State::Wait => self.read_answer(resp),
            _ => panic!("SpeedApp: an answer nobody asked for"),
        }
    }

    fn read_login(&mut self, resp: &Response) -> Fed {
        let location = resp.header("location").map(str::trim).filter(|l| !l.is_empty());
        match (resp.status, location) {
            (200..=299, _) => match auth_token(&resp.body) {
                Some(t) => {
                    self.session.set(TOKEN, &t);
                    self.logged_in = true;
                    self.login_at = None;
                    self.state = State::Ask;
                    Fed::Next
                }
                None => Fed::Failed(SearchError::Login(LoginError::Rejected(
                    "the site's login answer holds no token".into(),
                ))),
            },
            (300..=399, Some(location)) if self.login_hops < MAX_REDIRECTS => {
                let from = self.login_at.clone().unwrap_or_else(|| format!("{}api/login", self.t.base));
                self.login_hops += 1;
                self.login_at = Some(resolve_url(&from, location));
                self.state = State::LoginDue;
                Fed::Next
            }
            (300..=399, Some(_)) => Fed::Failed(SearchError::Login(LoginError::Redirects(format!(
                "the site redirected the login more than {MAX_REDIRECTS} times"
            )))),
            // A refusal with the site's message, quoted (`login-401`, `login-403`); 429 is the
            // site's limit (`c-login-429`).
            (s @ 400..=499, _) if s != 429 => match message(&resp.body) {
                Some(m) => Fed::Failed(SearchError::Login(LoginError::Rejected(m))),
                None => Fed::Failed(SearchError::Login(LoginError::Status(s))),
            },
            (s, _) => Fed::Failed(SearchError::Login(LoginError::Status(s))),
        }
    }

    fn read_answer(&mut self, resp: Response) -> Fed {
        let location = resp.header("location").map(str::trim).filter(|l| !l.is_empty()).map(str::to_string);
        match (resp.status, location) {
            (401, _) if self.relogin && !self.logged_in => {
                self.session.clear();
                self.state = State::LoginDue;
                Fed::Next
            }
            (300..=399, Some(l)) if l.len() > 7 && l[..7].eq_ignore_ascii_case("magnet:") => Fed::Answer(resp),
            (300..=399, Some(l)) if self.hops < MAX_REDIRECTS => {
                self.hops += 1;
                self.url = resolve_url(&self.url, &l);
                self.state = State::Ask;
                Fed::Next
            }
            (300..=399, Some(_)) => {
                Fed::Failed(SearchError::Redirects(format!("the site redirected more than {MAX_REDIRECTS} times")))
            }
            _ => Fed::Answer(resp),
        }
    }

    fn login_due(&self) -> bool {
        self.state == State::LoginDue && self.login_at.is_none()
    }

    fn logging_in(&self) -> bool {
        matches!(self.state, State::LoginDue | State::LoginWait)
    }

    fn adopt_session(&mut self, session: Session) {
        assert!(self.login_due(), "SpeedApp: adopt_session without a login due");
        *self.session = session;
        self.logged_in = true;
        self.state = State::Ask;
    }
}

pub struct SearchRun<'a> {
    x: Option<Exchange<'a>>,
    clock: Clock<'a>,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
    words: Option<term::Words>,
    /// The session when the site is not asked.
    idle: Option<&'a mut Session>,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        match (&mut self.x, self.result.is_some()) {
            (Some(x), false) => Step::Request(x.step()),
            _ => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        let x = self.x.as_mut().expect("SpeedApp: an answer nobody asked for");
        self.result = match x.feed(resp) {
            Fed::Next => None,
            Fed::Failed(e) => Some(Err(e)),
            Fed::Answer(resp) => Some(match resp.status {
                200 => {
                    // Prowlarr's check, without case (EXPLAINED `speedapp-content-type-case`).
                    let ct = resp.header("content-type").unwrap_or("");
                    if crate::names_json(ct) {
                        read(x.t, &resp, &self.clock, &self.categories, self.words.as_ref())
                    } else {
                        Err(SearchError::Response(format!("the site answered {ct:?}, not JSON")))
                    }
                }
                401 => Err(SearchError::LoggedOut(401)),
                s => Err(SearchError::Status(s)),
            }),
        };
    }

    pub fn login_due(&self) -> bool {
        self.result.is_none() && self.x.as_ref().is_some_and(Exchange::login_due)
    }

    pub fn logging_in(&self) -> bool {
        self.result.is_none() && self.x.as_ref().is_some_and(Exchange::logging_in)
    }

    pub fn adopt_session(&mut self, session: Session) {
        self.x.as_mut().expect("SpeedApp: adopt_session without a login due").adopt_session(session);
    }

    pub fn session(&self) -> &Session {
        match (&self.x, &self.idle) {
            (Some(x), _) => x.session,
            (None, Some(s)) => s,
            (None, None) => unreachable!("a search holds its session"),
        }
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// A grab in progress: the file with the token; the login first without one; the site's 401
/// is the grab's answer (Prowlarr does not log in again, observed `grab-401`).
pub struct GrabRun<'a> {
    x: Exchange<'a>,
    result: Option<Result<Grabbed, SearchError>>,
    done: bool,
}

impl GrabRun<'_> {
    pub fn step(&mut self) -> Step {
        if !self.done {
            return Step::Request(self.x.step());
        }
        Step::Done(match self.result.take() {
            Some(Ok(g)) => Ok(Outcome { releases: Releases::default(), grabbed: Some(g), unread: None }),
            Some(Err(e)) => Err(e),
            None => Err(SearchError::Response("the grab ended without a file".into())),
        })
    }

    pub fn feed(&mut self, resp: Response) {
        let r = match self.x.feed(resp) {
            Fed::Next => return,
            Fed::Failed(e) => Err(e),
            Fed::Answer(resp) => match (resp.status, resp.header("location").map(str::trim)) {
                (300..=399, Some(l)) if l.len() > 7 => Ok(Grabbed::Magnet(l.to_string())),
                (200..=299, _) => Ok(Grabbed::File(resp)),
                (s, _) => Err(SearchError::Status(s)),
            },
        };
        self.result = Some(r);
        self.done = true;
    }

    pub fn login_due(&self) -> bool {
        !self.done && self.x.login_due()
    }

    pub fn logging_in(&self) -> bool {
        !self.done && self.x.logging_in()
    }

    pub fn adopt_session(&mut self, session: Session) {
        self.x.adopt_session(session);
    }

    pub fn session(&self) -> &Session {
        self.x.session
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

impl SpeedApp {
    pub(crate) fn search<'a>(&'a self, session: &'a mut Session, query: &Query, clock: Clock<'a>) -> SearchRun<'a> {
        let words = term::Words::of(query);
        let categories = query.categories.clone();
        match self.search_url(query) {
            Some(url) => SearchRun {
                x: Some(Exchange::new(self, session, url, true)),
                clock,
                result: None,
                categories,
                words,
                idle: None,
            },
            None => SearchRun {
                x: None,
                clock,
                result: Some(Ok(Outcome::default())),
                categories,
                words,
                idle: Some(session),
            },
        }
    }

    pub(crate) fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> GrabRun<'a> {
        GrabRun { x: Exchange::new(self, session, link.to_string(), false), result: None, done: false }
    }
}

/// The answer's releases, in the site's order, one per guid (observed `dup-row`, `dup-url`): the
/// body as Newtonsoft reads it ([`relaxed`]: comments taken, `comment`; a byte-order mark
/// skipped, `bom` on Prowlarr 3.1), a list of objects; anything else fails (`json-object`,
/// `json-null`).
///
/// [`relaxed`]: crate::torrentday::relaxed
fn read(
    t: &SpeedApp,
    resp: &Response,
    clock: &Clock<'_>,
    requested: &[u32],
    words: Option<&term::Words>,
) -> Result<Outcome, SearchError> {
    let body = String::from_utf8_lossy(crate::strict::without_bom(&resp.body));
    let text = crate::torrentday::relaxed(&body);
    let rows = match shape::from_slice::<List<Obj<Row>>>(text.as_bytes())
        .map_err(|e| SearchError::Response(format!("not the site's JSON: {e}")))?
    {
        List::Items(rows) => rows,
        List::Other(other) => {
            return Err(SearchError::Response(format!("not a list of torrents: {}", crate::scenehd::kind(&other))));
        }
        List::Null => return Err(SearchError::Response("not a list of torrents: null".into())),
    };
    // Dates without an offset are UTC (observed `rows` 106, 108: Newtonsoft's UTC handling).
    let utc = Clock { now: clock.now, zone: &UTC };
    let mut releases = Releases::default();
    releases.reserve(rows.len(), 256);
    let mut tally = Rows::default();
    for row in &rows {
        if let Some(Some((release, peers))) = tally.count(torrent(t, row, &utc, requested, words))? {
            releases.push_with_peers(&release, peers);
        }
    }
    releases.dedup_by_guid();
    tally.end(releases)
}

/// The fields of a torrent Prowlarr uses, by key in any case (Newtonsoft's, observed
/// `key-case`), each key's last value.
#[derive(Default)]
struct Row<'a> {
    id: Option<Field<'a>>,
    name: Option<Field<'a>>,
    url: Option<Field<'a>>,
    description: Option<Field<'a>>,
    category: Option<Obj<Category<'a>>>,
    size: Option<Field<'a>>,
    created: Option<Field<'a>>,
    grabs: Option<Field<'a>>,
    seeders: Option<Field<'a>>,
    leechers: Option<Field<'a>>,
    dvf: Option<Field<'a>>,
    uvf: Option<Field<'a>>,
    poster: Option<Field<'a>>,
    imdb: Option<Field<'a>>,
}

impl<'de> Object<'de> for Row<'de> {
    fn field<A: MapAccess<'de>>(&mut self, key: &str, a: &mut A) -> Result<(), A::Error> {
        let is = |k: &str| key.eq_ignore_ascii_case(k);
        if is("category") {
            self.category = Some(next(a)?);
            return Ok(());
        }
        let slot = if is("id") {
            &mut self.id
        } else if is("name") {
            &mut self.name
        } else if is("url") {
            &mut self.url
        } else if is("short_description") {
            &mut self.description
        } else if is("size") {
            &mut self.size
        } else if is("created_at") {
            &mut self.created
        } else if is("times_completed") {
            &mut self.grabs
        } else if is("seeders") {
            &mut self.seeders
        } else if is("leechers") {
            &mut self.leechers
        } else if is("download_volume_factor") {
            &mut self.dvf
        } else if is("upload_volume_factor") {
            &mut self.uvf
        } else if is("poster") {
            &mut self.poster
        } else if is("imdb_id") {
            &mut self.imdb
        } else {
            // `description`, `season`, `episode`, `tags`, `uploaded_by`: not used, not
            // checked (EXPLAINED `speedapp-unused-fields`).
            return skip(a);
        };
        *slot = Some(next(a)?);
        Ok(())
    }
}

#[derive(Default)]
struct Category<'a> {
    id: Option<Field<'a>>,
}

impl<'de> Object<'de> for Category<'de> {
    fn field<A: MapAccess<'de>>(&mut self, key: &str, a: &mut A) -> Result<(), A::Error> {
        if key.eq_ignore_ascii_case("id") {
            self.id = Some(next(a)?);
            return Ok(());
        }
        skip(a)
    }
}

/// A torrent's release and peers; none when a filter drops it.
fn torrent(
    t: &SpeedApp,
    row: &Obj<Row>,
    clock: &Clock<'_>,
    requested: &[u32],
    words: Option<&term::Words>,
) -> Result<Option<(Release, Option<u64>)>, SearchError> {
    let row = match row {
        Obj::Is(row) => row,
        Obj::Other(v) => return Err(SearchError::Row(format!("a torrent that is {}", crate::scenehd::kind(v)))),
    };
    let id = int(row.id.as_ref(), "id")?;
    let name = crate::scenehd::text(row.name.as_ref(), "name")?
        .ok_or_else(|| SearchError::Row("a torrent without `name`".into()))?;
    let url = crate::scenehd::text(row.url.as_ref(), "url")?;
    let description = crate::scenehd::text(row.description.as_ref(), "short_description")?;
    let category = match &row.category {
        Some(Obj::Is(c)) => int(c.id.as_ref(), "category.id")?,
        Some(Obj::Other(v)) => return Err(SearchError::Row(format!("`category` is {}", crate::scenehd::kind(v)))),
        None => return Err(SearchError::Row("a torrent without `category`".into())),
    };
    let size = long(row.size.as_ref(), "size")?;
    let published = match row.created.as_ref() {
        None | Some(Field::Null) => clock.now,
        Some(Field::Text(s)) => date(s, clock)?,
        Some(other) => {
            return Err(SearchError::Row(format!(
                "`created_at` is {}, not a date",
                crate::scenehd::kind(&other.to_value())
            )));
        }
    };
    let grabs = int(row.grabs.as_ref(), "times_completed")?;
    let seeders = int(row.seeders.as_ref(), "seeders")?;
    let leechers = int(row.leechers.as_ref(), "leechers")?;
    let dvf = factor(row.dvf.as_ref(), "download_volume_factor")?;
    let uvf = factor(row.uvf.as_ref(), "upload_volume_factor")?;
    let poster = crate::scenehd::text(row.poster.as_ref(), "poster")?;
    let imdb = crate::scenehd::text(row.imdb.as_ref(), "imdb_id")?.and_then(|i| crate::torrentday::imdb_id(&i));

    let title = clean_title(&name);
    if title.is_empty() {
        return Ok(None);
    }
    let categories = t.caps.map.release_categories(&category.to_string());
    if categories.is_empty() || !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    if let Some(w) = words
        && !w.kept_in(&[&title, description.as_deref().unwrap_or("")])
    {
        return Ok(None);
    }
    let download = t.download(id);
    let url = url.map(Cow::into_owned);
    let release = Release {
        title,
        guid: Some(url.clone().unwrap_or_else(|| download.clone())),
        details: url,
        download: Some(download),
        categories,
        size: Some(size),
        grabs: Some(u64::try_from(grabs).unwrap_or(0)),
        // A count below 0 is 0 (EXPLAINED `speedapp-out-of-range`: Prowlarr writes it).
        seeders: Some(u64::try_from(seeders).unwrap_or(0)),
        published,
        imdb,
        poster: poster.map(Cow::into_owned),
        description: description.map(Cow::into_owned),
        download_volume_factor: Some(dvf),
        upload_volume_factor: Some(uvf),
        minimum_ratio: Some(1.0),
        minimum_seed_time: Some(t.member.seed_time),
        ..Release::default()
    };
    // The sum without .NET's 32-bit overflow (EXPLAINED `speedapp-out-of-range`).
    Ok(Some((release, Some(u64::try_from(i64::from(seeders) + i64::from(leechers)).unwrap_or(0)))))
}

/// The title as Prowlarr cleans it (observed `rows`, `name-*`): every `[REQUEST]` and
/// `[REQUESTED]` in any case taken out, then spaces and dots trimmed at both ends (tabs and
/// inner spaces kept).
fn clean_title(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut rest = name;
    while let Some(i) = rest.find('[') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let tag = ["[requested]", "[request]"]
            .into_iter()
            .find(|tag| tail.get(..tag.len()).is_some_and(|h| h.eq_ignore_ascii_case(tag)));
        match tag {
            Some(tag) => rest = &tail[tag.len()..],
            None => {
                out.push('[');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out.trim_matches([' ', '.']).to_string()
}

/// A date as Newtonsoft reads one into Prowlarr's torrent (observed `rows`, `created-*`): ISO or
/// anything .NET's `DateTime.Parse` reads, an offset honoured, none in UTC (`clock` is UTC's).
fn date(text: &str, clock: &Clock<'_>) -> Result<Timestamp, SearchError> {
    term::date(text, clock).ok_or_else(|| SearchError::Row(format!("`created_at` {text:?} is not a date")))
}

/// A 32-bit number as Newtonsoft reads one (observed `id-*`, `seeders-*`, `grabs-*`): missing,
/// null or an empty text 0; a whole number, or a text of one (spaces around, a sign); a
/// fraction, a boolean, another text or a number beyond 32 bits fail.
fn int(v: Option<&Field>, field: &str) -> Result<i32, SearchError> {
    let bad = |why: String| SearchError::Row(format!("`{field}` {why}"));
    let n = match v {
        None | Some(Field::Null) => return Ok(0),
        Some(Field::Text(s)) if s.is_empty() => return Ok(0),
        Some(Field::Int(n)) => Some(*n),
        Some(Field::Text(s)) => parse_int64(s),
        Some(other) => return Err(bad(format!("is {}, not a whole number", crate::scenehd::kind(&other.to_value())))),
    };
    n.and_then(|n| i32::try_from(n).ok()).ok_or_else(|| bad("is not a 32-bit whole number".into()))
}

/// A 64-bit number as Newtonsoft converts one (observed `size-*`): missing or null 0; a
/// fraction rounded half to even (`size-float`), a text of a whole number.
fn long(v: Option<&Field>, field: &str) -> Result<i64, SearchError> {
    match v {
        None | Some(Field::Null) => Ok(0),
        v => crate::scenehd::whole(v, field, |_| true),
    }
}

/// A volume factor (observed `dvf-*`): a number, or a text of one; missing or null is 1, where
/// Prowlarr writes 0 (EXPLAINED `speedapp-missing-factors`: a torrent the site says nothing of
/// is no freeleech).
fn factor(v: Option<&Field>, field: &str) -> Result<f64, SearchError> {
    let bad = || SearchError::Row(format!("`{field}` is not a number"));
    match v {
        None | Some(Field::Null) => Ok(1.0),
        Some(Field::Int(n)) => Ok(*n as f64),
        Some(Field::Bool(b)) => Ok(if *b { 1.0 } else { 0.0 }),
        Some(Field::Text(s)) => {
            dredgr_engine::release::parse_decimal(s.trim()).ok().flatten().filter(|f| f.is_finite()).ok_or_else(bad)
        }
        Some(Field::Other(v)) => v.as_f64().filter(|f| f.is_finite()).ok_or_else(bad),
    }
}

#[cfg(test)]
mod tests {
    use dredgr_engine::date::{Clock, FixedZone, Timestamp};
    use dredgr_engine::login::Session;
    use dredgr_engine::release::Release;
    use dredgr_engine::search::{Grabbed, Method, Query, Request, Response, SearchError, SearchType};

    use super::{RETROFLIX, SPEEDAPP, SpeedApp, clean_title, read};
    use crate::{Native, run_blocking};

    const BASE: &str = "https://speedapp.io/";
    const LOCAL: FixedZone = FixedZone(3600);

    fn spa() -> SpeedApp {
        SpeedApp::new(&SPEEDAPP, BASE.into(), |n| match n {
            "email" => " Odd \"user\"@example.test ",
            "password" => "p\\a\"ss é",
            _ => "",
        })
    }

    fn q(kind: SearchType, text: &str, imdb: &str, categories: Vec<u32>) -> Query {
        let some = |v: &str| (!v.is_empty()).then(|| v.to_string());
        Query { kind, q: some(text), imdbid: some(imdb), categories, ..Query::default() }
    }

    /// The requests as Prowlarr's (golden `native/speedapp.json`, `modes-*`, `paging`, `terms`,
    /// `add-email-odd`): the page, then the IMDb id or the term (sent empty too), a show's season
    /// and episode as given, the site's categories one key each; the login's JSON as written.
    #[test]
    fn requests_are_prowlarrs() {
        let t = spa();
        let at = |rest: &str| Some(format!("{BASE}api/torrent?itemsPerPage={rest}"));
        assert_eq!(
            t.search_url(&q(SearchType::Search, "", "", vec![])),
            at("100&sort=torrent.createdAt&direction=desc&search=")
        );
        assert_eq!(
            t.search_url(&q(SearchType::Search, "  lead  film   trail  ", "", vec![])),
            at("100&sort=torrent.createdAt&direction=desc&search=lead++film+++trail")
        );
        assert_eq!(
            t.search_url(&q(SearchType::Movie, "Some Film", "111161", vec![])),
            at("100&sort=torrent.createdAt&direction=desc&imdbId=tt0111161")
        );
        let mut tv = q(SearchType::Tv, "Show Film", "", vec![]);
        tv.season = Some("2024".into());
        tv.ep = Some("05/12".into());
        assert_eq!(
            t.search_url(&tv),
            at("100&sort=torrent.createdAt&direction=desc&search=Show+Film&season=2024&episode=05%2F12")
        );
        let mut paged = q(SearchType::Search, "film", "", vec![2040]);
        paged.limit = Some(30);
        paged.offset = Some(45);
        assert_eq!(
            t.search_url(&paged),
            at("30&sort=torrent.createdAt&direction=desc&page=2&search=film&categories[]=8&categories[]=29")
        );
        paged.limit = Some(500);
        paged.offset = None;
        assert_eq!(
            t.search_url(&paged),
            at("100&sort=torrent.createdAt&direction=desc&search=film&categories[]=8&categories[]=29")
        );
        for query in [
            q(SearchType::Search, "x", "", vec![3030]),
            Query { tvdbid: Some("81189".into()), ..q(SearchType::Tv, "", "", vec![]) },
        ] {
            assert_eq!(t.search_url(&query), None, "{query:?}");
        }
        let login = t.login_request();
        assert_eq!((login.method, login.url.as_str()), (Method::Post, "https://speedapp.io/api/login"));
        assert_eq!(
            login.body.as_deref(),
            Some(r#"{"username":" Odd \"user\"@example.test ","password":"p\\a\"ss é"}"#)
        );
        let rfx = SpeedApp::new(&RETROFLIX, "https://retroflix.club/".into(), |_| "x");
        assert_eq!(rfx.search_url(&q(SearchType::Search, "", "", vec![7000, 3000])), Some("https://retroflix.club/api/torrent?itemsPerPage=100&sort=torrent.createdAt&direction=desc&search=&categories[]=406&categories[]=409&categories[]=408".into()));
    }

    fn rows(t: &SpeedApp, body: &str, query: &Query) -> Result<Vec<Release>, SearchError> {
        let clock = Clock { now: Timestamp(1_795_000_000), zone: &LOCAL };
        let resp = Response {
            status: 200,
            headers: vec![("content-type".into(), "application/json".into())],
            body: body.as_bytes().to_vec(),
        };
        read(t, &resp, &clock, &query.categories, super::term::Words::of(query).as_ref())
            .map(|r| r.releases.iter().map(|r| r.to_owned()).collect())
    }

    const ROW: &str = r#"{"id": 4201, "name": "[REQUEST] Some Film 2019", "url": "https://speedapp.io/browse/4201", "short_description": "about beta", "category": {"id": 8}, "size": 1024.5, "created_at": "2026-11-05T14:30:00", "times_completed": "120", "seeders": -2, "leechers": 3, "tags": "not a list", "season": "S01"}"#;

    /// Rows as Prowlarr reads them (golden `rows`, `filter`, `seeders-*`, `dvf-*`, `size-float`,
    /// `tags-bad`, `season-text`, `dup-url`), with the declared differences: the date without an
    /// offset in UTC, the title cleaned, a fraction of a size rounded to even, a negative count 0,
    /// missing factors 1, fields not used not checked, one release per guid.
    #[test]
    fn rows_are_read_as_observed() {
        let t = spa();
        let all = q(SearchType::Search, "", "", vec![]);
        let r = rows(&t, &format!("[{ROW}]"), &all).expect("read");
        let r = &r[0];
        assert_eq!((r.title.as_str(), r.size, r.seeders, r.grabs), ("Some Film 2019", Some(1024), Some(0), Some(120)));
        assert_eq!(r.published, Timestamp(1_793_889_000));
        assert_eq!(
            (r.download_volume_factor, r.upload_volume_factor, r.minimum_seed_time),
            (Some(1.0), Some(1.0), Some(172_800))
        );
        assert_eq!(
            (r.guid.as_deref(), r.download.as_deref()),
            (Some("https://speedapp.io/browse/4201"), Some("https://speedapp.io/api/torrent/4201/download"))
        );
        assert_eq!(
            rows(&t, &format!("[{ROW}]"), &q(SearchType::Search, "film beta", "", vec![])).expect("read").len(),
            1
        );
        assert_eq!(
            rows(&t, &format!("[{ROW}]"), &q(SearchType::Search, "film gamma", "", vec![])).expect("read").len(),
            0
        );
        let second = ROW.replace("4201, ", "4202, ").replace("[REQUEST] Some Film", "Other Film");
        assert_eq!(rows(&t, &format!("[{ROW}, {second}]"), &all).expect("read").len(), 1);
        let unnamed = ROW.replace(r#""name": "[REQUEST] Some Film 2019", "#, "");
        assert_eq!(
            rows(&t, &format!("[{unnamed}, {}]", second.replace("browse/4201", "browse/4202")), &all)
                .map(|r| r.len())
                .ok(),
            Some(1)
        );
        for bad in ["{}", "null", "[[1]]"] {
            assert!(rows(&t, bad, &all).is_err(), "{bad}");
        }
        assert_eq!(clean_title(" ..Some Film [requested] 2021 [Request]ed[x] .."), "Some Film  2021 ed[x]");
        assert_eq!(clean_title("[REQUESTED]"), "");
    }

    fn json(status: u16, body: &str) -> Response {
        Response {
            status,
            headers: vec![("content-type".into(), "application/json".into())],
            body: body.as_bytes().to_vec(),
        }
    }

    /// The token's life (golden `modes-*` add, `expired`, `e401-always`, `login-*`, `grab-401`):
    /// the login first, a 401 logs in again once, a second fails; a login answer without a token
    /// fails; a grab's 401 is its answer.
    #[test]
    fn the_token_is_got_and_renewed() {
        let settings = [("email".to_string(), "u@example.test".to_string()), ("password".to_string(), "p".to_string())];
        let native = Native::new("speedapp", BASE, &settings).expect("valid settings");
        let clock = Clock { now: Timestamp(1_795_000_000), zone: &LOCAL };
        let query = q(SearchType::Search, "", "", vec![]);
        let mut session = Session::default();
        let mut asked: Vec<String> = Vec::new();
        let mut answers = vec![json(200, r#"{"token": "t1"}"#), json(200, "[]")].into_iter();
        let send = |r: &Request, asked: &mut Vec<String>| {
            asked.push(format!(
                "{} {}",
                r.url.trim_start_matches(BASE),
                r.headers.iter().find(|(k, _)| k == "Authorization").map_or("", |(_, v)| v.as_str())
            ));
        };
        run_blocking(native.search(&mut session, &query, clock), |r| {
            send(r, &mut asked);
            answers.next().expect("an answer")
        })
        .expect("searched");
        assert_eq!(
            asked,
            ["api/login ", "api/torrent?itemsPerPage=100&sort=torrent.createdAt&direction=desc&search= Bearer t1"]
        );
        let mut answers = vec![json(401, "{}"), json(200, r#"{"token": 12345}"#), json(401, "{}")].into_iter();
        asked.clear();
        let e = run_blocking(native.search(&mut session, &query, clock), |r| {
            send(r, &mut asked);
            answers.next().expect("an answer")
        });
        assert!(matches!(e, Err(SearchError::LoggedOut(401))), "{e:?}");
        assert_eq!(asked.iter().map(|a| a.rsplit(' ').next().unwrap_or("")).collect::<Vec<_>>(), ["t1", "", "12345"]);
        let mut fresh = Session::default();
        let e = run_blocking(native.search(&mut fresh, &query, clock), |_| json(200, r#"{"token": ""}"#));
        assert!(matches!(e, Err(SearchError::Login(_))), "{e:?}");
        let mut answers = vec![json(401, "{}")].into_iter();
        let grab = native.grab(&mut session, "https://speedapp.io/api/torrent/1/download").expect("a grab of its own");
        assert!(matches!(run_blocking(grab, |_| answers.next().expect("one request")), Err(SearchError::Status(401))));
        let grab = native.grab(&mut session, "https://speedapp.io/api/torrent/1/download").expect("a grab of its own");
        let got = run_blocking(grab, |_| Response {
            status: 200,
            headers: Vec::new(),
            body: b"d4:infod4:name1:xee".to_vec(),
        })
        .expect("grabbed");
        assert!(matches!(got.grabbed, Some(Grabbed::File(_))));
    }
}
