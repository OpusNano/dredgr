//! Torrent Network (tntracker.org), a private German tracker with a small JSON API. Prowlarr has
//! no indexer for it; its protocol is the one Jackett 0.25.103's `TorrentNetwork.cs` speaks
//! (read as data, the custom-code rule), and Jackett's issues about it (#2224, #5414, #5972); no
//! API documentation could be read without an account. Checked against Jackett in the mock:
//! golden `jackett-0.25.103/native/torrentnetwork.json` (`cargo xt compare jackett
//! torrentnetwork`), replayed by `compare_jackett::replay`.
//!
//! - Login: `POST api/auth` with `{"username": .., "password": ..}` as JSON, answering
//!   `{"token": ..}`; then `POST api/curuser` with the token as the whole `Authorization` header
//!   (and the body `null`, as Jackett sends it), answering the user with its `passkey`. Both are
//!   the session. A refused login says the site's `error`.
//! - Search: `GET api/browse?orderC=4&orderD=desc&start=0&length=100[&genre=..][&search=..]
//!   &cats=<ids>` with the token and the site as referer: the term sanitized with the episode
//!   after it; the genre in the TV, movie, music and book searches (a basic search takes none:
//!   EXPLAINED `torrentnetwork-search-genre`); the mapped categories, every category of the site
//!   when none is asked. One page of 100, newest first (`orderC=4`), cut to the search's limit;
//!   no later pages. A search answered `{"error": ..}` (an old token: `no access`), 401 or 403
//!   logs in again once and asks again (EXPLAINED `torrentnetwork-relogin`: Jackett fails until
//!   the user saves the indexer again); then the site's message is the answer.
//! - Answer: `{"data": [[..], ..]}`, a torrent a list read by position: 0 category, 1 name, 2 id,
//!   3 added (Unix seconds), 5 size, 6 seeders, 7 leechers, 9 genres between commas, 10 the
//!   freeleech kind (2 nothing counts down, 1 half, else all), 11 grabs. Anything else than such
//!   an object, or an answer that is not JSON, fails. A torrent that cannot be read is left out
//!   (`rows-left-out`; Jackett fails the search), as is one of a category the site's list lacks
//!   (no category the apps could use). The freeleech-only setting keeps torrents where nothing
//!   counts down.
//! - Links: details and guid `torrent/<id>`; the file `sdownload/<id>/<passkey>`, the passkey
//!   added only when the file is fetched (a link without it is the site's 404, Jackett #2224),
//!   so no link dredgr hands out holds it and a new passkey does not break old links. The
//!   site's ratio rule as Jackett states it: minimum ratio 0.8, seed time 48 hours.

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::date::Clock;
use dredgr_engine::definition::Privacy;
use dredgr_engine::login::{LoginError, Session};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases, resolve_url};
use dredgr_engine::search::{Grabbed, Method, Outcome, Query, Request, Response, SearchError, Step};
use serde_json::Value;

use crate::{Rows, Setting, SettingKind, Spec, push_pair, term};

pub const SPEC: Spec = Spec {
    id: "torrentnetwork",
    name: "Torrent Network",
    implementation: "TorrentNetwork",
    description: "Torrent Network (TN) is a GERMAN Private site for TV / MOVIES / GENERAL",
    language: "de-DE",
    links: &["https://tntracker.org/"],
    legacy: &[],
    privacy: Privacy::Private,
    settings: &[
        Setting {
            name: "username",
            label: "Username",
            kind: SettingKind::Text,
            help: "Site Username",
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
            name: "freeleech",
            label: "Freeleech only",
            kind: SettingKind::Checkbox,
            help: "Show only torrents where nothing counts down",
            required: false,
            default: "false",
        },
    ],
    compared_with: "0.25.103",
    declared: &["native-add-empty", "rows-left-out", "torrentnetwork-relogin", "torrentnetwork-search-genre"],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Least time between two requests (no limit is known; the private trackers' usual).
pub const SPACING: Duration = Duration::from_secs(2);

/// The torrents the site is asked for, the most the caps offer.
const PAGE: u32 = 100;

/// Redirects a file's link may take on the site.
const MAX_REDIRECTS: u32 = 4;

/// The session's names for the login's token and the user's passkey.
const TOKEN: &str = "token";
const PASSKEY: &str = "passkey";

/// The site's ratio rule (Jackett's).
const MINIMUM_RATIO: f64 = 0.8;
const MINIMUM_SEED_TIME: u64 = 172_800;

/// The site's categories: its id, the standard category, its name (Jackett's list).
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("24", 2030, "Movies GER/SD"),
    ("18", 2040, "Movies GER/720p"),
    ("17", 2040, "Movies GER/1080p"),
    ("20", 2045, "Movies GER/2160p"),
    ("45", 2020, "Movies GER/Remux"),
    ("19", 2050, "Movies GER/BluRay"),
    ("34", 5070, "Movies GER/Anime"),
    ("36", 2060, "Movies GER/3D"),
    ("22", 2030, "Movies ENG/SD"),
    ("35", 2040, "Movies ENG/720p"),
    ("43", 2040, "Movies ENG/1080p"),
    ("48", 2045, "Movies ENG/2160p"),
    ("46", 2020, "Movies ENG/Remux"),
    ("38", 2050, "Movies ENG/BluRay"),
    ("39", 5070, "Movies ENG/Anime"),
    ("27", 5030, "Series GER/SD"),
    ("28", 5040, "Series GER/HD"),
    ("2", 5070, "Series GER/Anime"),
    ("16", 5000, "Series GER/Pack"),
    ("6", 5080, "Docu/SD"),
    ("7", 5080, "Docu/HD"),
    ("29", 5030, "Series ENG/SD"),
    ("40", 5040, "Series ENG/HD"),
    ("41", 5070, "Series ENG/Anime"),
    ("42", 5000, "Series ENG/Pack"),
    ("31", 5060, "Sport"),
    ("10", 4050, "Games/Win"),
    ("12", 1030, "Games/Wii"),
    ("13", 1180, "Games/PSX"),
    ("14", 1040, "Games/XBOX"),
    ("4", 4030, "Apps/Mac"),
    ("5", 4010, "Apps/Win"),
    ("1", 3030, "Misc/aBook"),
    ("8", 7000, "Misc/eBook"),
    ("30", 8000, "Misc/Sonstiges"),
    ("44", 3040, "Musik/Flac"),
    ("25", 3010, "Musik/MP3"),
    ("26", 3020, "Musik/Video"),
    ("32", 6000, "XXX/XXX"),
    ("33", 6000, "XXX/XXX|HD"),
];

#[derive(Debug)]
pub struct TorrentNetwork {
    pub(crate) base: String,
    username: String,
    password: String,
    freeleech: bool,
    pub(crate) caps: Caps,
}

impl TorrentNetwork {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> TorrentNetwork {
        let mappings = CATEGORIES
            .iter()
            .map(|&(tracker, standard, desc)| Mapping {
                tracker: tracker.into(),
                standard,
                custom: Some(custom_id(tracker)),
                desc: Some(desc.into()),
                default: false,
            })
            .collect();
        let caps = Caps {
            limits: Some((PAGE, PAGE)),
            search: Mode { params: vec!["q"] },
            tv: Mode { params: vec!["q", "season", "ep", "genre"] },
            movie: Mode { params: vec!["q", "genre"] },
            music: Mode { params: vec!["q", "genre"] },
            book: Mode { params: vec!["q", "genre"] },
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        TorrentNetwork {
            base,
            username: get("username").to_string(),
            password: get("password").to_string(),
            freeleech: get("freeleech") == "true",
            caps,
        }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        let mut s = vec![self.username.as_str(), self.password.as_str()];
        s.retain(|x| !x.is_empty());
        s
    }

    /// The search's address; none when the site is not asked (a mode, parameter or category the
    /// caps lack).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        let mut url = format!("{}api/browse?", self.base);
        for (k, v) in [("orderC", "4"), ("orderD", "desc"), ("start", "0"), ("length", "100")] {
            push_pair(&mut url, k, v);
        }
        if let Some(genre) = q.genre.as_deref().filter(|g| !g.trim().is_empty()) {
            push_pair(&mut url, "genre", genre);
        }
        let mut words = term::sanitized(q.q.as_deref().unwrap_or("")).trim().to_string();
        if let Some(ep) = q.episode_string() {
            words.push(' ');
            words.push_str(&ep);
        }
        let words = words.trim();
        if !words.is_empty() {
            push_pair(&mut url, "search", words);
        }
        let cats = self.caps.map.tracker_categories(&q.categories);
        if cats.is_empty() {
            push_pair(&mut url, "cats", &CATEGORIES.iter().map(|c| c.0).collect::<Vec<_>>().join(","));
        } else {
            push_pair(&mut url, "cats", &cats.join(","));
        }
        Some(url)
    }

    /// The login's first request: the name and password as Newtonsoft writes them.
    fn auth_request(&self) -> Request {
        let text = |s: &str| serde_json::to_string(s).unwrap_or_default();
        let body = format!("{{\"username\":{},\"password\":{}}}", text(&self.username), text(&self.password));
        self.api(Method::Post, "auth", None, Some(body))
    }

    /// A request to the API: the token when there is one, the site as referer, a body as JSON.
    fn api(&self, method: Method, endpoint: &str, token: Option<&str>, body: Option<String>) -> Request {
        let mut headers = Vec::with_capacity(3);
        if let Some(t) = token {
            headers.push(("Authorization".to_string(), t.to_string()));
        }
        headers.push(("Referer".into(), self.base.clone()));
        if body.is_some() {
            headers.push(("Content-Type".into(), "application/json".into()));
        }
        Request { method, url: format!("{}api/{endpoint}", self.base), headers, body }
    }

    pub(crate) fn search<'a>(&'a self, session: &'a mut Session, query: &Query, _clock: Clock<'a>) -> SearchRun<'a> {
        let categories = query.categories.clone();
        // The site is asked for 100 whatever the limit: the limit cuts its answer (Jackett's).
        let limit = query.limit.filter(|&l| l > 0).map(|l| l as usize);
        match self.search_url(query) {
            Some(url) => {
                SearchRun { x: Some(Exchange::new(self, session, url)), result: None, categories, limit, idle: None }
            }
            None => SearchRun { x: None, result: Some(Ok(Outcome::default())), categories, limit, idle: Some(session) },
        }
    }

    pub(crate) fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> GrabRun<'a> {
        GrabRun { x: Exchange::new(self, session, link.to_string()), url: None, hops: 0, result: None }
    }
}

fn get<'s>(session: &'s Session, name: &str) -> Option<&'s str> {
    session.cookies().iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str()).filter(|v| !v.is_empty())
}

/// A JSON object's text field, trimmed; none when missing, not text or blank.
fn field<'v>(v: &'v Value, k: &str) -> Option<&'v str> {
    v.get(k)?.as_str().map(str::trim).filter(|s| !s.is_empty())
}

/// What the site says went wrong: the answer's `error`, when it is a JSON object holding one.
fn site_error(body: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(body).ok()?;
    match v.get("error")? {
        Value::Null => None,
        Value::String(s) => Some(s.trim().to_string()),
        other => Some(other.to_string()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// The login's first request is due.
    AuthDue,
    AuthWait,
    /// The user (for the passkey) is due.
    UserDue,
    UserWait,
    /// The login is done: the caller's request is due.
    Ready,
    /// The caller's request is out.
    Asked,
}

/// The login when due: the token, then the passkey; a session that holds both is used as it is.
struct Exchange<'a> {
    t: &'a TorrentNetwork,
    session: &'a mut Session,
    /// The search's address or the file's link.
    url: String,
    state: State,
    /// A login ran (or was adopted) here: the site refusing the token again is the answer.
    logged_in: bool,
}

impl<'a> Exchange<'a> {
    fn new(t: &'a TorrentNetwork, session: &'a mut Session, url: String) -> Exchange<'a> {
        let state = if get(session, TOKEN).is_some() && get(session, PASSKEY).is_some() {
            State::Ready
        } else {
            State::AuthDue
        };
        Exchange { t, session, url, state, logged_in: false }
    }

    /// The login's next request, or none when the caller's is due.
    fn login_step(&mut self) -> Option<Request> {
        match self.state {
            State::AuthDue => {
                self.state = State::AuthWait;
                Some(self.t.auth_request())
            }
            State::UserDue => {
                self.state = State::UserWait;
                Some(self.t.api(Method::Post, "curuser", get(self.session, TOKEN), Some("null".into())))
            }
            State::Ready => {
                self.state = State::Asked;
                None
            }
            State::AuthWait | State::UserWait | State::Asked => {
                panic!("TorrentNetwork: stepped while an answer is owed")
            }
        }
    }

    /// A login answer: `Ok(())` when the next request is due.
    fn feed_login(&mut self, resp: &Response) -> Result<(), SearchError> {
        let refused = |why: String| SearchError::Login(LoginError::Rejected(why));
        let json: Option<Value> = serde_json::from_slice(&resp.body).ok().filter(Value::is_object);
        match (self.state, json) {
            (State::AuthWait, Some(v)) if (200..300).contains(&resp.status) => match field(&v, "token") {
                Some(token) => {
                    self.session.clear();
                    self.session.set(TOKEN, token);
                    self.state = State::UserDue;
                    Ok(())
                }
                None => Err(refused(
                    field(&v, "error").map_or_else(|| "the site's login answer holds no token".into(), str::to_string),
                )),
            },
            (State::UserWait, Some(v)) if (200..300).contains(&resp.status) => match field(&v, PASSKEY) {
                Some(passkey) => {
                    self.session.set(PASSKEY, passkey);
                    self.logged_in = true;
                    self.state = State::Ready;
                    Ok(())
                }
                None => Err(refused(field(&v, "error").map_or_else(
                    || "the site's user has no passkey".into(),
                    |e| format!("the site refused the user: {e}"),
                ))),
            },
            // A refusal with the site's message (429 is its limit).
            (_, Some(v)) if (400..500).contains(&resp.status) && resp.status != 429 && field(&v, "error").is_some() => {
                Err(refused(field(&v, "error").unwrap_or_default().to_string()))
            }
            (_, _) if !(200..300).contains(&resp.status) => Err(SearchError::Login(LoginError::Status(resp.status))),
            (_, _) => Err(refused("the site's login answer is not JSON".into())),
        }
    }

    /// The token the site turned away: dropped, and the login due again; false when a login ran
    /// here already.
    fn relogin(&mut self) -> bool {
        if self.logged_in {
            return false;
        }
        self.session.clear();
        self.state = State::AuthDue;
        true
    }

    fn login_due(&self) -> bool {
        self.state == State::AuthDue
    }

    fn logging_in(&self) -> bool {
        matches!(self.state, State::AuthDue | State::AuthWait | State::UserDue | State::UserWait)
    }

    fn adopt_session(&mut self, session: Session) {
        assert!(self.login_due(), "TorrentNetwork: adopt_session without a login due");
        *self.session = session;
        self.logged_in = true;
        self.state = if get(self.session, TOKEN).is_some() && get(self.session, PASSKEY).is_some() {
            State::Ready
        } else {
            State::AuthDue
        };
    }
}

/// A search in progress: the login when due, then one request; a token the site turns away
/// logs in again once.
pub struct SearchRun<'a> {
    x: Option<Exchange<'a>>,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
    limit: Option<usize>,
    /// The session when the site is not asked.
    idle: Option<&'a mut Session>,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        if let Some(r) = self.result.take() {
            return Step::Done(r);
        }
        let Some(x) = self.x.as_mut() else { return Step::Done(Ok(Outcome::default())) };
        match x.login_step() {
            Some(req) => Step::Request(req),
            None => {
                let mut headers = vec![("Authorization".to_string(), get(x.session, TOKEN).unwrap_or("").to_string())];
                headers.push(("Referer".into(), x.t.base.clone()));
                Step::Request(Request { method: Method::Get, url: x.url.clone(), headers, body: None })
            }
        }
    }

    pub fn feed(&mut self, resp: Response) {
        let x = self.x.as_mut().expect("TorrentNetwork: an answer nobody asked for");
        if x.state != State::Asked {
            if let Err(e) = x.feed_login(&resp) {
                self.result = Some(Err(e));
            }
            return;
        }
        // The site's error (an old token: `no access`), or its refusal, logs in again once.
        let error = site_error(&resp.body);
        if (error.is_some() || matches!(resp.status, 401 | 403)) && x.relogin() {
            return;
        }
        self.result = Some(match (resp.status, error) {
            (200, Some(e)) => Err(SearchError::SiteSays(e)),
            (200, None) => read(x.t, &resp.body, &self.categories, self.limit),
            (s @ (401 | 403), _) => Err(SearchError::LoggedOut(s)),
            (s, _) => Err(SearchError::Status(s)),
        });
    }

    pub fn login_due(&self) -> bool {
        self.result.is_none() && self.x.as_ref().is_some_and(Exchange::login_due)
    }

    pub fn logging_in(&self) -> bool {
        self.result.is_none() && self.x.as_ref().is_some_and(Exchange::logging_in)
    }

    pub fn adopt_session(&mut self, session: Session) {
        self.x.as_mut().expect("TorrentNetwork: adopt_session without a login due").adopt_session(session);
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

/// A grab in progress: the login when there is no passkey, then the link with the passkey
/// after it, redirects on the site followed.
pub struct GrabRun<'a> {
    x: Exchange<'a>,
    /// Where the file is asked, once the passkey is known (then a redirect's target).
    url: Option<String>,
    hops: u32,
    result: Option<Result<Grabbed, SearchError>>,
}

impl GrabRun<'_> {
    pub fn step(&mut self) -> Step {
        if let Some(r) = self.result.take() {
            return Step::Done(r.map(|g| Outcome { releases: Releases::default(), grabbed: Some(g), unread: None }));
        }
        if let Some(req) = self.x.login_step() {
            return Step::Request(req);
        }
        let url = self
            .url
            .get_or_insert_with(|| {
                format!("{}/{}", self.x.url.trim_end_matches('/'), get(self.x.session, PASSKEY).unwrap_or(""))
            })
            .clone();
        Step::Request(Request {
            method: Method::Get,
            url,
            headers: vec![("Referer".into(), self.x.t.base.clone())],
            body: None,
        })
    }

    pub fn feed(&mut self, resp: Response) {
        if self.x.state != State::Asked {
            if let Err(e) = self.x.feed_login(&resp) {
                self.result = Some(Err(e));
            }
            return;
        }
        let location = resp.header("location").map(str::trim).filter(|l| !l.is_empty()).map(str::to_string);
        self.result = Some(match (resp.status, location) {
            (300..=399, Some(l)) if l.len() > 7 && l[..7].eq_ignore_ascii_case("magnet:") => Ok(Grabbed::Magnet(l)),
            (300..=399, Some(l)) if self.hops < MAX_REDIRECTS => {
                self.hops += 1;
                let from = self.url.take().unwrap_or_default();
                self.url = Some(resolve_url(&from, &l));
                self.x.state = State::Ready;
                return;
            }
            (300..=399, _) => {
                Err(SearchError::Redirects(format!("the site redirected the file more than {MAX_REDIRECTS} times")))
            }
            (200..=299, _) => Ok(Grabbed::File(resp)),
            (s, _) => Err(SearchError::Status(s)),
        });
    }

    pub fn login_due(&self) -> bool {
        self.result.is_none() && self.x.login_due()
    }

    pub fn logging_in(&self) -> bool {
        self.result.is_none() && self.x.logging_in()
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

/// A search's answer read: its torrents in the site's order (newest first, as asked), the first
/// `limit` of those kept.
fn read(t: &TorrentNetwork, body: &[u8], requested: &[u32], limit: Option<usize>) -> Result<Outcome, SearchError> {
    let answer: Value = serde_json::from_slice(body)
        .map_err(|e| SearchError::Response(format!("TorrentNetwork's answer is not JSON as expected: {e}")))?;
    let data = answer
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| SearchError::Response("TorrentNetwork's answer has no `data` list".into()))?;
    let mut rows = Rows::default();
    let mut releases = Releases::default();
    releases.reserve(data.len(), 256);
    for row in data {
        if let Some(Some((release, peers))) = rows.count(torrent(t, row, requested))? {
            releases.push_with_peers(&release, Some(peers));
            if limit.is_some_and(|l| releases.len() >= l) {
                break;
            }
        }
    }
    rows.end(releases)
}

/// A whole number at `i`: a number, or a text of one.
fn number(row: &[Value], i: usize) -> Result<i64, SearchError> {
    let v = row.get(i).ok_or_else(|| SearchError::Row(format!("a torrent without value {i}")))?;
    let n = match v {
        Value::Number(n) => {
            n.as_i64().or_else(|| n.as_f64().filter(|f| f.fract() == 0.0 && f.abs() < 9.0e18).map(|f| f as i64))
        }
        Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    };
    n.ok_or_else(|| SearchError::Row(format!("a torrent's value {i} {v} is not a whole number")))
}

/// A count at `i`: below 0 is 0.
fn count(row: &[Value], i: usize) -> Result<u64, SearchError> {
    number(row, i).map(|n| u64::try_from(n).unwrap_or(0))
}

/// A value at `i` as text: a string as it is, a number as written.
fn text(row: &[Value], i: usize) -> Option<String> {
    match row.get(i)? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// One torrent: its release and peers; none when the categories asked or the freeleech setting
/// leave it out.
fn torrent(t: &TorrentNetwork, row: &Value, requested: &[u32]) -> Result<Option<(Release, u64)>, SearchError> {
    let row = row.as_array().ok_or_else(|| SearchError::Row(format!("a torrent that is not a list: {row}")))?;
    let id = number(row, 2)?;
    let title = text(row, 1)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| SearchError::Row(format!("torrent {id} has no name")))?;
    let added = number(row, 3)?;
    let published = crate::redacted::in_years(added)
        .ok_or_else(|| SearchError::Row(format!("torrent {id}'s date {added} is out of range")))?;
    let size = number(row, 5)?;
    let seeders = count(row, 6)?;
    let leechers = count(row, 7)?;
    let grabs = count(row, 11)?;
    let dvf = match number(row, 10)? {
        2 => 0.0,
        1 => 0.5,
        _ => 1.0,
    };
    if t.freeleech && dvf != 0.0 {
        return Ok(None);
    }
    let categories = text(row, 0).map(|c| t.caps.map.release_categories(c.trim())).unwrap_or_default();
    if !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    let genres: Vec<&str> =
        row.get(9).and_then(Value::as_str).unwrap_or("").split(',').map(str::trim).filter(|g| !g.is_empty()).collect();
    let details = format!("{}torrent/{id}", t.base);
    let release = Release {
        title,
        guid: Some(details.clone()),
        details: Some(details),
        download: Some(format!("{}sdownload/{id}", t.base)),
        categories,
        size: Some(size),
        grabs: Some(grabs),
        seeders: Some(seeders),
        published,
        description: (!genres.is_empty()).then(|| format!("Genres: {}", genres.join(","))),
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        download_volume_factor: Some(dvf),
        upload_volume_factor: Some(1.0),
        minimum_ratio: Some(MINIMUM_RATIO),
        minimum_seed_time: Some(MINIMUM_SEED_TIME),
        ..Release::default()
    };
    Ok(Some((release, seeders.saturating_add(leechers))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dredgr_engine::date::{Timestamp, UTC};
    use dredgr_engine::search::SearchType;
    use serde_json::json;

    const BASE: &str = "https://tn.test/";

    fn tn(freeleech: bool) -> TorrentNetwork {
        TorrentNetwork::new(BASE.into(), |k| match k {
            "username" => "user",
            "password" => "pa\"ss",
            "freeleech" if freeleech => "true",
            _ => "",
        })
    }

    fn clock() -> Clock<'static> {
        Clock { now: Timestamp(1_800_000_000), zone: &UTC }
    }

    fn query(kind: SearchType, q: Option<&str>, cats: &[u32]) -> Query {
        Query { kind, q: q.map(str::to_string), categories: cats.to_vec(), ..Query::default() }
    }

    fn json(status: u16, body: &serde_json::Value) -> Response {
        Response {
            status,
            headers: vec![("content-type".into(), "application/json".into())],
            body: body.to_string().into_bytes(),
        }
    }

    fn row(id: u64, cat: u32, name: &str, free: u32) -> serde_json::Value {
        json!([cat, name, id, 1_764_000_000, 0, 1000 + id, 5, 2, 70, ",Action,Drama,", free, 9, 1, "up", 0])
    }

    fn logged_in() -> Session {
        let mut s = Session::new();
        s.set(TOKEN, "tok-1");
        s.set(PASSKEY, "pk-1");
        s
    }

    fn request(step: Step) -> Request {
        match step {
            Step::Request(r) => r,
            Step::Done(d) => panic!("done early: {:?}", d.map(|o| o.releases.len())),
        }
    }

    fn done(step: Step) -> Result<Outcome, SearchError> {
        match step {
            Step::Done(d) => d,
            Step::Request(r) => panic!("asked {} instead of ending", r.url),
        }
    }

    fn header<'r>(r: &'r Request, name: &str) -> Option<&'r str> {
        r.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    #[test]
    fn asks_the_term_episode_genre_and_categories() {
        let t = tn(false);
        let all = "cats=24%2C18%2C17%2C20%2C45%2C19%2C34%2C36%2C22%2C35%2C43%2C48%2C46%2C38%2C39%2C27%2C28%2C2%2C16%2C6%2C7%2C29%2C40%2C41%2C42%2C31%2C10%2C12%2C13%2C14%2C4%2C5%2C1%2C8%2C30%2C44%2C25%2C26%2C32%2C33";
        assert_eq!(
            t.search_url(&query(SearchType::Search, None, &[])).unwrap(),
            format!("{BASE}api/browse?orderC=4&orderD=desc&start=0&length=100&{all}")
        );
        let mut q = query(SearchType::Tv, Some(" Some Show! "), &[5070]);
        q.season = Some("1".into());
        q.ep = Some("2".into());
        q.genre = Some("Science Fiction".into());
        assert_eq!(
            t.search_url(&q).unwrap(),
            format!(
                "{BASE}api/browse?orderC=4&orderD=desc&start=0&length=100&genre=Science+Fiction&search=Some+Show+S01E02&cats=34%2C39%2C2%2C41"
            )
        );
        // A category the site lacks asks nothing.
        assert_eq!(t.search_url(&query(SearchType::Search, Some("x"), &[2010])), None);
    }

    #[test]
    fn logs_in_for_the_token_and_passkey_then_searches() {
        let t = tn(false);
        let mut session = Session::new();
        let q = query(SearchType::Search, Some("Some Movie"), &[]);
        let mut run = t.search(&mut session, &q, clock());
        assert!(run.login_due() && run.logging_in());
        let auth = request(run.step());
        assert_eq!(
            (auth.method, auth.url.as_str(), auth.body.as_deref()),
            (Method::Post, "https://tn.test/api/auth", Some(r#"{"username":"user","password":"pa\"ss"}"#))
        );
        assert_eq!(header(&auth, "Content-Type"), Some("application/json"));
        assert_eq!(header(&auth, "Authorization"), None);
        run.feed(json(200, &json!({"token": "tok-1"})));
        let user = request(run.step());
        assert_eq!(
            (user.url.as_str(), user.body.as_deref(), header(&user, "Authorization")),
            ("https://tn.test/api/curuser", Some("null"), Some("tok-1"))
        );
        run.feed(json(200, &json!({"id": 1, "passkey": "pk-1"})));
        assert!(!run.logging_in());
        let search = request(run.step());
        assert_eq!(
            (
                search.method,
                header(&search, "Authorization"),
                header(&search, "Content-Type"),
                header(&search, "Referer")
            ),
            (Method::Get, Some("tok-1"), None, Some(BASE))
        );
        run.feed(json(200, &json!({"data": [row(1, 17, "A.Movie", 0)]})));
        assert_eq!(done(run.step()).unwrap().releases.len(), 1);
        assert_eq!(
            session.cookies(),
            &[(TOKEN.to_string(), "tok-1".to_string()), (PASSKEY.to_string(), "pk-1".to_string())]
        );
    }

    #[test]
    fn a_refused_login_says_why() {
        let t = tn(false);
        let q = query(SearchType::Search, None, &[]);
        let cases: [(Response, SearchError); 4] = [
            (
                json(200, &json!({"error": "Wrong username or password"})),
                SearchError::Login(LoginError::Rejected("Wrong username or password".into())),
            ),
            (json(401, &json!({"error": "denied"})), SearchError::Login(LoginError::Rejected("denied".into()))),
            (json(503, &json!({"error": "maintenance"})), SearchError::Login(LoginError::Status(503))),
            (
                Response { status: 200, headers: Vec::new(), body: b"<html>Login</html>".to_vec() },
                SearchError::Login(LoginError::Rejected("the site's login answer is not JSON".into())),
            ),
        ];
        for (resp, want) in cases {
            let mut session = Session::new();
            let mut run = t.search(&mut session, &q, clock());
            request(run.step());
            run.feed(resp);
            assert_eq!(done(run.step()).unwrap_err(), want);
        }
        // A user without a passkey.
        let mut session = Session::new();
        let mut run = t.search(&mut session, &q, clock());
        request(run.step());
        run.feed(json(200, &json!({"token": "tok-1"})));
        request(run.step());
        run.feed(json(200, &json!({"passkey": ""})));
        assert!(
            matches!(done(run.step()), Err(SearchError::Login(LoginError::Rejected(m))) if m.contains("no passkey"))
        );
    }

    #[test]
    fn an_old_token_logs_in_again_once() {
        let t = tn(false);
        let q = query(SearchType::Search, Some("x"), &[]);
        let mut session = logged_in();
        let mut run = t.search(&mut session, &q, clock());
        assert!(!run.logging_in());
        assert_eq!(header(&request(run.step()), "Authorization"), Some("tok-1"));
        run.feed(json(200, &json!({"error": "no access"})));
        assert!(run.login_due());
        request(run.step());
        run.feed(json(200, &json!({"token": "tok-2"})));
        request(run.step());
        run.feed(json(200, &json!({"passkey": "pk-2"})));
        assert_eq!(header(&request(run.step()), "Authorization"), Some("tok-2"));
        // Turned away again: the site's message is the answer.
        run.feed(json(200, &json!({"error": "no access"})));
        assert_eq!(done(run.step()).unwrap_err(), SearchError::SiteSays("no access".into()));

        // A 403 does the same; an error status without a message is the site's failure.
        let mut session = logged_in();
        let mut run = t.search(&mut session, &q, clock());
        request(run.step());
        run.feed(Response { status: 403, headers: Vec::new(), body: Vec::new() });
        assert!(run.login_due());
        let mut session = logged_in();
        let mut run = t.search(&mut session, &q, clock());
        request(run.step());
        run.feed(Response { status: 500, headers: Vec::new(), body: b"<html>Oops</html>".to_vec() });
        assert_eq!(done(run.step()).unwrap_err(), SearchError::Status(500));
    }

    #[test]
    fn an_adopted_session_is_used_as_it_is() {
        let t = tn(false);
        let mut session = Session::new();
        let q = query(SearchType::Search, None, &[]);
        let mut run = t.search(&mut session, &q, clock());
        assert!(run.login_due());
        run.adopt_session(logged_in());
        assert_eq!(header(&request(run.step()), "Authorization"), Some("tok-1"));
        // Adopted: a refusal now is the answer, no second login.
        run.feed(json(200, &json!({"error": "no access"})));
        assert!(run.failed() || matches!(done(run.step()), Err(SearchError::SiteSays(_))));
    }

    #[test]
    fn reads_rows_by_position() {
        let t = tn(false);
        let mut r6 = row(6, 8, "Some Book", 1);
        r6[6] = json!("7");
        r6[9] = json!("");
        let body = json!({"draw": 0, "data": [row(5, 17, "  A.Movie.1080p  ", 2), r6, row(7, 99, "Unknown", 0), json!([17, "Bad", "x"])]});
        let out = read(&t, body.to_string().as_bytes(), &[], None).unwrap();
        // A category the site's list lacks has no category for the apps: left out, as every
        // tracker's such releases are (and the site is asked for its known categories only).
        assert_eq!(out.releases.len(), 2);
        let a = out.releases.get(0).unwrap().to_owned();
        assert_eq!(
            (a.title.as_str(), a.categories.as_slice(), a.size, a.seeders, a.grabs),
            ("A.Movie.1080p", &[2040, 100_017][..], Some(1005), Some(5), Some(9))
        );
        assert_eq!(
            (a.details.as_deref(), a.guid.as_deref(), a.download.as_deref()),
            (Some("https://tn.test/torrent/5"), Some("https://tn.test/torrent/5"), Some("https://tn.test/sdownload/5"))
        );
        assert_eq!(
            (a.download_volume_factor, a.upload_volume_factor, a.minimum_ratio, a.minimum_seed_time),
            (Some(0.0), Some(1.0), Some(0.8), Some(172_800))
        );
        assert_eq!(
            (a.description.as_deref(), a.genre.as_deref(), a.published),
            (Some("Genres: Action,Drama"), Some("Action, Drama"), Timestamp(1_764_000_000))
        );
        assert_eq!(out.releases.get(0).unwrap().peers(), Some(7));
        let b = out.releases.get(1).unwrap().to_owned();
        assert_eq!((b.download_volume_factor, b.seeders, b.description, b.genre), (Some(0.5), Some(7), None, None));
        assert!(out.unread.is_some(), "the unreadable row is counted");
        // Asked categories and the limit cut; freeleech only keeps what costs nothing.
        assert_eq!(read(&t, body.to_string().as_bytes(), &[7000], None).unwrap().releases.len(), 1);
        assert_eq!(read(&t, body.to_string().as_bytes(), &[], Some(1)).unwrap().releases.len(), 1);
        assert_eq!(read(&tn(true), body.to_string().as_bytes(), &[], None).unwrap().releases.len(), 1);
        // Not the site's answer.
        assert!(matches!(read(&t, b"{\"draw\":0}", &[], None), Err(SearchError::Response(_))));
        assert!(matches!(read(&t, b"<html>", &[], None), Err(SearchError::Response(_))));
    }

    #[test]
    fn grabs_with_the_passkey_logging_in_for_it() {
        let t = tn(false);
        let mut session = logged_in();
        let mut run = t.grab(&mut session, "https://tn.test/sdownload/5");
        let r = request(run.step());
        assert_eq!((r.url.as_str(), header(&r, "Authorization")), ("https://tn.test/sdownload/5/pk-1", None));
        run.feed(Response {
            status: 302,
            headers: vec![("Location".into(), "/files/5.torrent".into())],
            body: Vec::new(),
        });
        assert_eq!(request(run.step()).url, "https://tn.test/files/5.torrent");
        run.feed(Response { status: 200, headers: Vec::new(), body: b"d4:infod4:name1:xee".to_vec() });
        assert!(matches!(done(run.step()).unwrap().grabbed, Some(Grabbed::File(_))));

        let mut session = Session::new();
        let mut run = t.grab(&mut session, "https://tn.test/sdownload/5");
        assert!(run.login_due());
        request(run.step());
        run.feed(json(200, &json!({"token": "tok-9"})));
        request(run.step());
        run.feed(json(200, &json!({"passkey": "pk-9"})));
        assert_eq!(request(run.step()).url, "https://tn.test/sdownload/5/pk-9");
        run.feed(Response { status: 404, headers: Vec::new(), body: b"<html>404</html>".to_vec() });
        assert_eq!(done(run.step()).unwrap_err(), SearchError::Status(404));
    }
}
