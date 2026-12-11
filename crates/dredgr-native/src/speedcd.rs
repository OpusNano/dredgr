//! Speed.CD, a general tracker, whose protocol Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/SpeedCD.cs` speaks (read as data, the custom-code rule); no page of the
//! site could be read without an account. Checked against Prowlarr in the mock: goldens
//! `native/speedcd.json` and `speedcd-clock.json` (`cargo xt compare native speedcd`), replayed
//! by `compare_native::replay`.
//!
//! - Login, two steps, redirects followed: `POST <base>checkpoint/API` with `username`, answered
//!   with JSON whose escaped HTML holds the form's token (`name=\"a\" value=\"<token>\"`, taken
//!   as it is); then `POST <base>checkpoint/` with `pwd` and `a`, the first step's cookies sent.
//!   Logged in when the answer holds `/browse.php`; otherwise `Wrong Captcha!` or the first
//!   `h5` is the error.
//! - Search: `GET <base>browse/` and path segments: the site's category ids (in the table's
//!   order), `freeleech`, `norar`, `deep` (a movie's or show's IMDb id), `q/<term>`, `p/<page>`
//!   past the first page. A page without `/browse.php` is a session ended: log in, ask once more.
//! - Answer ([`read`]): the rows of `div.boxContent > table > tbody > tr`, fields by
//!   `td:nth-child(n)`; the date the span's `title`, `dddd, MMMM d, yyyy at h:mmtt` in UTC;
//!   `[Freeleech]` in a span of the name's cell makes it free.
//! - Differences: a page without `/browse.php` and without the results right after a login, or
//!   a redirect loop, fails (EXPLAINED `speedcd-not-a-results-page`; Prowlarr: no releases); a
//!   row without its download link is left out (`speedcd-no-download-link`; Prowlarr links the
//!   site's root); other rows Prowlarr fails on are left out (`rows-left-out`).

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::css::Selector;
use dredgr_engine::date::{Clock, DateFormat, UTC};
use dredgr_engine::definition::Privacy;
use dredgr_engine::html::{DOCUMENT, Document, NodeId};
use dredgr_engine::login::{LoginError, Session};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Grabbed, Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};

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
        name: "password",
        label: "Password",
        kind: SettingKind::Password,
        help: "Site Password",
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
        name: "excludeArchives",
        label: "Exclude Archives",
        kind: SettingKind::Checkbox,
        help: "Exclude torrents containing RAR files from results",
        required: false,
        default: "false",
    },
];

pub const SPEC: Spec = Spec {
    id: "speedcd",
    name: "SpeedCD",
    implementation: "SpeedCD",
    description: "Your home now!",
    language: "en-US",
    links: &["https://speed.cd/", "https://speed.click/", "https://speeders.me/"],
    legacy: &[],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-login-first",
        "native-force-save",
        "rows-left-out",
        "speedcd-not-a-results-page",
        "speedcd-no-download-link",
    ],
    pages: true,
    lengths: &[],
    query_limit: None,
};

/// Prowlarr's spacing between requests to the site.
pub const SPACING: Duration = Duration::from_secs(2);

/// Redirects a request may take (Prowlarr's: the fifth ends it).
const MAX_REDIRECTS: u32 = 4;

/// The seeding rules Prowlarr writes for every torrent (72 hours, ratio 1).
const SEED_TIME: u64 = 259_200;

/// The site's categories: its id, the standard category, its name.
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("1", 2020, "Movies/XviD"),
    ("42", 2000, "Movies/Packs"),
    ("32", 2000, "Movies/Kids"),
    ("43", 2040, "Movies/HD"),
    ("47", 2000, "Movies/DiVERSiTY"),
    ("28", 2050, "Movies/B-Ray"),
    ("48", 2060, "Movies/3D"),
    ("40", 2070, "Movies/DVD-R"),
    ("56", 2000, "Movies/Anime"),
    ("50", 5060, "TV/Sports"),
    ("52", 5040, "TV/B-Ray"),
    ("53", 5030, "TV/DVD-R"),
    ("41", 5000, "TV/Packs"),
    ("55", 5000, "TV/Kids"),
    ("57", 5000, "TV/DiVERSiTY"),
    ("49", 5040, "TV/HD"),
    ("2", 5030, "TV/Episodes"),
    ("30", 5070, "TV/Anime"),
    ("25", 4020, "Games/PC ISO"),
    ("39", 1030, "Games/Wii"),
    ("45", 1080, "Games/PS3"),
    ("35", 1000, "Games/Nintendo"),
    ("33", 1050, "Games/XboX360"),
    ("46", 4040, "Mobile"),
    ("24", 4010, "Apps/0DAY"),
    ("51", 4030, "Mac"),
    ("54", 7000, "Educational"),
    ("27", 7000, "Books-Mags"),
    ("26", 3000, "Music/Audio"),
    ("3", 3000, "Music/Flac"),
    ("44", 3000, "Music/Pack"),
    ("29", 3020, "Music/Video"),
];

/// The text of every logged-in page.
const LOGGED_IN: &[u8] = b"/browse.php";
/// What comes before the token in the first step's answer (its HTML escaped in JSON).
const TOKEN_BEFORE: &str = "name=\\\"a\\\" value=\\\"";
/// What a search says of a page that is not its answer right after a login.
const NOT_RESULTS: &str =
    "Speed.CD answered the search right after logging in with a page that is neither logged in nor a list of torrents";
const NO_TOKEN: &str = "Error parsing the login form";
const CAPTCHA: &str = "Captcha required due to a failed login attempt. Login via a browser to whitelist your IP and then reconfigure Prowlarr.";
/// What the login says when the page names no reason.
const UNKNOWN: &str = "Unknown error message, please report.";

#[derive(Debug)]
pub struct SpeedCd {
    pub(crate) base: String,
    username: String,
    password: String,
    freeleech: bool,
    no_rar: bool,
    pub(crate) caps: Caps,
}

impl SpeedCd {
    /// Both credentials required (Prowlarr's validator, `UserPassTorrentBaseSettings`: checked
    /// by the [`Spec`]).
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> SpeedCd {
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
            search: Mode { params: vec!["q"] },
            tv: Mode { params: vec!["q", "season", "ep", "imdbid"] },
            movie: Mode { params: vec!["q", "imdbid"] },
            music: Mode { params: vec!["q"] },
            book: Mode { params: vec!["q"] },
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        SpeedCd {
            base,
            username: get("username").to_string(),
            password: get("password").to_string(),
            freeleech: get("freeleechOnly") == "true",
            no_rar: get("excludeArchives") == "true",
            caps,
        }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        let mut s = vec![self.username.as_str(), self.password.as_str()];
        s.retain(|x| !x.trim().is_empty());
        s
    }

    /// The site's address without its trailing slash (Prowlarr's requests' base).
    fn root(&self) -> &str {
        self.base.trim_end_matches('/')
    }

    /// The search's address; none when the site is not asked (a mode the caps lack, a category
    /// it does not have).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        let words = term::sanitized(q.q.as_deref().unwrap_or(""));
        let imdb = matches!(q.kind, SearchType::Movie | SearchType::Tv).then(|| term::imdb(q)).flatten();
        let term = match (q.kind, imdb) {
            (SearchType::Movie, Some(id)) => id,
            (SearchType::Movie, None) => words.trim().to_string(),
            (SearchType::Tv, Some(mut id)) => {
                let episode = crate::avistaz::episode_term(q, false);
                if !episode.is_empty() {
                    id.push(' ');
                    id.push_str(&episode);
                    // A season without an episode: every episode of it (Prowlarr's `*`).
                    if q.ep.as_deref().is_none_or(|e| e.trim().is_empty()) {
                        id.push('*');
                    }
                }
                id
            }
            (SearchType::Tv, None) => {
                format!("{} {}", words, crate::avistaz::episode_term(q, false)).trim().to_string()
            }
            _ => words.trim().to_string(),
        };
        let mut url = format!("{}/browse/", self.root());
        let mut segments: Vec<String> = self.caps.map.tracker_categories(&q.categories);
        if self.freeleech {
            segments.push("freeleech".into());
        }
        if self.no_rar {
            segments.push("norar".into());
        }
        if matches!(q.kind, SearchType::Movie | SearchType::Tv) && term::imdb(q).is_some() {
            segments.push("deep".into());
        }
        if !term.trim().is_empty() {
            segments.push("q".into());
            segments.push(dredgr_engine::filter::url_encode(&term));
        }
        if let (Some(limit), Some(offset)) = (q.limit.filter(|&l| l > 0), q.offset.filter(|&o| o > 0)) {
            segments.push("p".into());
            segments.push((offset / limit + 1).to_string());
        }
        url.push_str(&segments.join("/"));
        Some(url)
    }

    fn post(&self, path: &str, body: String, session: &Session) -> Request {
        let url = format!("{}/{path}", self.root());
        let mut headers = vec![("Content-Type".into(), "application/x-www-form-urlencoded".into())];
        if let Some(c) = session.header() {
            headers.push(("Cookie".to_string(), c));
        }
        Request { method: Method::Post, url, headers, body: Some(body) }
    }

    /// The login's first step: the user name.
    fn api_request(&self) -> Request {
        let mut body = String::new();
        push_pair(&mut body, "username", &self.username);
        self.post("checkpoint/API", body, &Session::default())
    }

    /// The login's second step: the password and the first step's token, its cookies sent.
    fn login_request(&self, token: &str, session: &Session) -> Request {
        let mut body = String::new();
        push_pair(&mut body, "pwd", &self.password);
        push_pair(&mut body, "a", token);
        self.post("checkpoint/", body, session)
    }

    pub(crate) fn search<'a>(&'a self, session: &'a mut Session, query: &Query, clock: Clock<'a>) -> SearchRun<'a> {
        let url = self.search_url(query);
        let state = match &url {
            None => State::Finished,
            Some(_) if session.is_empty() => State::LoginDue,
            Some(_) => State::Search,
        };
        SearchRun {
            t: self,
            session,
            url,
            state,
            at: String::new(),
            hops: 0,
            token: String::new(),
            logged_in: false,
            result: None,
            categories: query.categories.clone(),
            clock,
        }
    }

    pub(crate) fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> GrabRun<'a> {
        GrabRun { t: self, session, url: link.to_string(), hops: 0, waiting: false, result: None }
    }

    /// Whether `url` is on the site (its cookies go there only).
    fn on_site(&self, url: &str) -> bool {
        let origin = |u: &str| {
            u.split_once("://").map(|(s, rest)| {
                (s.to_ascii_lowercase(), rest.split(['/', '?', '#']).next().unwrap_or("").to_ascii_lowercase())
            })
        };
        origin(url).is_some_and(|o| Some(o) == origin(&self.base))
    }

    fn get(&self, url: &str, session: &Session) -> Request {
        let mut headers = Vec::with_capacity(2);
        if self.on_site(url)
            && let Some(c) = session.header()
        {
            headers.push(("Cookie".to_string(), c));
        }
        Request { method: Method::Get, url: url.to_string(), headers, body: None }
    }
}

fn has(body: &[u8], needle: &[u8]) -> bool {
    body.windows(needle.len()).any(|w| w == needle)
}

/// The token in the first step's answer: Prowlarr's `name=\\"a\\" value=\\"([^"]+)\\"`, the
/// first place it matches, taken as it is (its JSON escapes kept).
fn token(body: &str) -> Option<&str> {
    body.match_indices(TOKEN_BEFORE).find_map(|(at, _)| {
        let rest = &body[at + TOKEN_BEFORE.len()..];
        let value = rest[..rest.find('"')?].strip_suffix('\\')?;
        (!value.is_empty()).then_some(value)
    })
}

/// The redirect's target, resolved against `from`.
fn location(from: &str, resp: &Response) -> Option<String> {
    resp.header("location")
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| dredgr_engine::release::resolve_url(from, l))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    LoginDue,
    ApiFollow,
    ApiWait,
    Login,
    LoginWait,
    Search,
    SearchWait,
    Finished,
}

/// A Speed.CD search in progress.
pub struct SearchRun<'a> {
    t: &'a SpeedCd,
    session: &'a mut Session,
    url: Option<String>,
    state: State,
    /// Where a redirect leads (empty: the step's own address).
    at: String,
    hops: u32,
    token: String,
    /// A login ran (or was adopted) in this search: the next page is read as it is.
    logged_in: bool,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
    clock: Clock<'a>,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        let follow = !self.at.is_empty();
        match self.state {
            State::LoginDue => {
                self.state = State::ApiWait;
                self.session.clear();
                self.hops = 0;
                Step::Request(self.t.api_request())
            }
            State::ApiFollow => {
                self.state = State::ApiWait;
                Step::Request(self.t.get(&self.at, self.session))
            }
            State::Login => {
                self.state = State::LoginWait;
                Step::Request(if follow {
                    self.t.get(&self.at, self.session)
                } else {
                    self.t.login_request(&self.token, self.session)
                })
            }
            State::Search => {
                self.state = State::SearchWait;
                let url =
                    if follow { self.at.as_str() } else { self.url.as_deref().expect("a search with an address") };
                let mut req = self.t.get(url, self.session);
                req.headers.push(("Accept".into(), "text/html".into()));
                Step::Request(req)
            }
            State::Finished => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::ApiWait | State::LoginWait | State::SearchWait => {
                panic!("Speed.CD: stepped while an answer is owed")
            }
        }
    }

    /// A redirect to follow from `from`: its target kept, `true`; a redirect without one, or one
    /// too many, the error.
    fn redirect(&mut self, from: String, resp: &Response, login: bool) -> Result<(), SearchError> {
        let Some(to) = location(&from, resp) else {
            return Err(if login {
                SearchError::Login(LoginError::Status(resp.status))
            } else {
                SearchError::Status(resp.status)
            });
        };
        if self.hops >= MAX_REDIRECTS {
            let why = format!("Speed.CD redirected more than {MAX_REDIRECTS} times");
            return Err(if login {
                SearchError::Login(LoginError::Redirects(why))
            } else {
                SearchError::Redirects(why)
            });
        }
        self.hops += 1;
        self.at = to;
        Ok(())
    }

    pub fn feed(&mut self, resp: Response) {
        match self.state {
            State::ApiWait => self.read_api(resp),
            State::LoginWait => self.read_login(resp),
            State::SearchWait => self.read_search(resp),
            _ => panic!("Speed.CD: an answer nobody asked for"),
        }
    }

    /// The first step's answer: its cookies kept for the second, the token taken.
    fn read_api(&mut self, resp: Response) {
        self.session.absorb(&resp.headers);
        if (300..400).contains(&resp.status) {
            let from = if self.at.is_empty() {
                format!("{}/checkpoint/API", self.t.root())
            } else {
                std::mem::take(&mut self.at)
            };
            match self.redirect(from, &resp, true) {
                // A redirected step is asked again where it leads (a GET), as Prowlarr's client does.
                Ok(()) => self.state = State::ApiFollow,
                Err(e) => self.fail_login(e),
            }
            return;
        }
        self.at.clear();
        if !(200..300).contains(&resp.status) {
            return self.fail_login(SearchError::Login(LoginError::Status(resp.status)));
        }
        match token(&String::from_utf8_lossy(&resp.body)) {
            Some(t) => {
                self.token = t.to_string();
                self.state = State::Login;
            }
            None => self.fail_login(SearchError::Login(LoginError::Rejected(NO_TOKEN.into()))),
        }
    }

    /// The second step's answer, its redirects followed: logged in when it holds `/browse.php`.
    fn read_login(&mut self, resp: Response) {
        self.session.absorb(&resp.headers);
        if (300..400).contains(&resp.status) {
            let from = if self.at.is_empty() {
                format!("{}/checkpoint/", self.t.root())
            } else {
                std::mem::take(&mut self.at)
            };
            match self.redirect(from, &resp, true) {
                Ok(()) => self.state = State::Login,
                Err(e) => self.fail_login(e),
            }
            return;
        }
        self.at.clear();
        if !(200..300).contains(&resp.status) {
            return self.fail_login(SearchError::Login(LoginError::Status(resp.status)));
        }
        if has(&resp.body, LOGGED_IN) {
            self.logged_in = true;
            self.hops = 0;
            self.state = State::Search;
            return;
        }
        self.fail_login(SearchError::Login(LoginError::Rejected(error_text(&String::from_utf8_lossy(&resp.body)))));
    }

    fn read_search(&mut self, resp: Response) {
        let url = if self.at.is_empty() { self.url.clone().unwrap_or_default() } else { std::mem::take(&mut self.at) };
        let read = match resp.status {
            s @ (429 | 500..=599) => Err(SearchError::Status(s)),
            // Prowlarr follows a search's redirect and reads where it leads.
            s if (300..400).contains(&s) => match self.redirect(url, &resp, false) {
                Ok(()) => {
                    self.state = State::Search;
                    return;
                }
                Err(e) => Err(e),
            },
            // The session ended: log in and ask once more (observed `login`, `renewed`).
            _ if !has(&resp.body, LOGGED_IN) && !self.logged_in => {
                self.state = State::LoginDue;
                return;
            }
            // Right after a login, a page neither logged in nor holding the results fails
            // (EXPLAINED `speedcd-not-a-results-page`; Prowlarr: no releases). 4xx pages are read
            // (`e400`, `e404`).
            _ if !has(&resp.body, LOGGED_IN) && !has(&resp.body, b"boxContent") => {
                Err(SearchError::Response(NOT_RESULTS.into()))
            }
            _ => read(self.t, &String::from_utf8_lossy(&resp.body), &self.clock, &self.categories),
        };
        self.finish(read);
    }

    fn fail_login(&mut self, e: SearchError) {
        self.session.clear();
        self.at.clear();
        self.finish(Err(e));
    }

    fn finish(&mut self, r: Result<Outcome, SearchError>) {
        self.result = Some(r);
        self.state = State::Finished;
    }

    pub fn login_due(&self) -> bool {
        self.state == State::LoginDue
    }

    pub fn logging_in(&self) -> bool {
        matches!(self.state, State::LoginDue | State::ApiFollow | State::ApiWait | State::Login | State::LoginWait)
    }

    pub fn adopt_session(&mut self, session: Session) {
        assert_eq!(self.state, State::LoginDue, "Speed.CD: adopt_session without a login due");
        *self.session = session;
        self.logged_in = true;
        self.hops = 0;
        self.state = State::Search;
    }

    pub fn session(&self) -> &Session {
        self.session
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// The login page's reason: the captcha's, the first `h5`'s, or Prowlarr's words for none.
fn error_text(page: &str) -> String {
    if page.contains("Wrong Captcha!") {
        return CAPTCHA.into();
    }
    let doc = Document::parse(page);
    selectors()
        .error
        .select_first(&doc, DOCUMENT)
        .map(|h| doc.text(h).trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| UNKNOWN.to_string())
}

struct Selectors {
    error: Selector,
    rows: Selector,
    title: Selector,
    download: Selector,
    category: Selector,
    date: Selector,
    free: Selector,
    cells: [Selector; 4],
}

fn selectors() -> &'static Selectors {
    static S: std::sync::OnceLock<Selectors> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let s = |t: &str| Selector::new(t).expect("Speed.CD's selectors compile");
        Selectors {
            error: s("h5"),
            rows: s("div.boxContent > table > tbody > tr"),
            title: s("td:nth-child(2) > div > a[href^=\"/t/\"]"),
            download: s("td:nth-child(4) a[href^=\"/download/\"]"),
            category: s("td:nth-child(1) a"),
            date: s("td:nth-child(2) span[class^=\"elapsedDate\"]"),
            free: s("td:nth-child(2) span:contains(\"[Freeleech]\")"),
            cells: [s("td:nth-child(6)"), s("td:nth-child(7)"), s("td:nth-child(8)"), s("td:nth-child(9)")],
        }
    })
}

/// The date of a row's span (`at` taken out): .NET's `dddd, MMMM d, yyyy h:mmtt`, its weekday
/// checked.
fn date_format() -> &'static DateFormat {
    static F: std::sync::OnceLock<DateFormat> = std::sync::OnceLock::new();
    F.get_or_init(|| DateFormat::new("dddd, MMMM d, yyyy h:mmtt").expect("Speed.CD's date format compiles"))
}

/// A title as Prowlarr cleans it: `[REQ]` and `[REQUEST]` (any case) taken out, spaces and dots
/// trimmed from both ends.
fn clean_title(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('[') {
        out.push_str(&rest[..at]);
        let after = &rest[at..];
        let skip = ["[request]", "[req]"]
            .into_iter()
            .find(|tag| after.get(..tag.len()).is_some_and(|t| t.eq_ignore_ascii_case(tag)))
            .map_or(1, str::len);
        if skip == 1 {
            out.push('[');
        }
        rest = &after[skip..];
    }
    out.push_str(rest);
    out.trim_matches([' ', '.']).to_string()
}

/// The page's releases, in the site's order.
fn read(t: &SpeedCd, text: &str, clock: &Clock<'_>, requested: &[u32]) -> Result<Outcome, SearchError> {
    let doc = Document::parse(text);
    let rows = selectors().rows.select_all(&doc, DOCUMENT);
    let mut releases = Releases::default();
    releases.reserve(rows.len(), 256);
    let mut tally = Rows::default();
    let utc = Clock { now: clock.now, zone: &UTC };
    // A torrent listed twice is one release (observed `row-twice`: the first kept).
    let mut seen = std::collections::HashSet::new();
    for &row in &rows {
        if let Some(Some((release, peers))) = tally.count(torrent(t, &doc, row, &utc, requested))?
            && seen.insert(release.guid.clone())
        {
            releases.push_with_peers(&release, peers);
        }
    }
    tally.end(releases)
}

/// A count as Prowlarr's `CoerceInt` reads it.
fn count(text: &str) -> Result<u64, SearchError> {
    dredgr_engine::release::parse_count(text).map_err(|e| SearchError::Row(e.to_string()))
}

fn torrent(
    t: &SpeedCd,
    doc: &Document,
    row: NodeId,
    clock: &Clock<'_>,
    requested: &[u32],
) -> Result<Option<(Release, Option<u64>)>, SearchError> {
    let sel = selectors();
    let missing = |what: &str| SearchError::Row(format!("a row without its {what}"));
    let main = sel.title.select_first(doc, row).ok_or_else(|| missing("title link"))?;
    let date = sel.date.select_first(doc, row).and_then(|d| doc.attr(d, "title")).ok_or_else(|| missing("date"))?;
    let date = date.replace(" at", "");
    let published = date_format()
        .parse(&date, clock)
        .map_err(|_| SearchError::Row(format!("a date that cannot be read: {date:?}")))?;
    let cell = |i: usize| sel.cells[i].select_first(doc, row).map(|c| doc.text(c)).ok_or_else(|| missing("counts"));
    let size = dredgr_engine::release::parse_size(&cell(0)?).map_err(|e| SearchError::Row(e.to_string()))?;
    let grabs = count(&cell(1)?)?;
    let seeders = count(&cell(2)?)?;
    let leechers = count(&cell(3)?)?;
    // A row without its download link is left out (Prowlarr links the site's root: EXPLAINED
    // `speedcd-no-download-link`).
    let file = sel
        .download
        .select_first(doc, row)
        .and_then(|a| doc.attr(a, "href"))
        .ok_or_else(|| missing("download link"))?;
    let title = clean_title(&doc.text(main));
    // A blank title is no release (Prowlarr drops it).
    if title.is_empty() {
        return Ok(None);
    }
    let category = sel
        .category
        .select_first(doc, row)
        .and_then(|a| doc.attr(a, "href"))
        .map_or("", |h| h.rsplit('/').next().unwrap_or(""));
    let categories = t.caps.map.release_categories(category);
    if categories.is_empty() || !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    let details = format!("{}{}", t.base, doc.attr(main, "href").unwrap_or("").trim_start_matches('/'));
    let free = sel.free.select_first(doc, row).is_some();
    let release = Release {
        title,
        guid: Some(details.clone()),
        details: Some(details),
        download: Some(format!("{}{}", t.base, file.trim_start_matches('/'))),
        categories,
        size: Some(size),
        grabs: Some(grabs),
        seeders: Some(seeders),
        leechers: Some(leechers),
        published,
        download_volume_factor: Some(if free { 0.0 } else { 1.0 }),
        upload_volume_factor: Some(1.0),
        minimum_ratio: Some(1.0),
        minimum_seed_time: Some(SEED_TIME),
        ..Release::default()
    };
    Ok(Some((release, Some(seeders + leechers))))
}

/// A Speed.CD grab: the file at its link with the session's cookies, redirects followed (a
/// magnet given as it is).
pub struct GrabRun<'a> {
    t: &'a SpeedCd,
    session: &'a mut Session,
    url: String,
    hops: u32,
    waiting: bool,
    result: Option<Result<Grabbed, SearchError>>,
}

impl GrabRun<'_> {
    pub fn step(&mut self) -> Step {
        assert!(!self.waiting, "Speed.CD: stepped while an answer is owed");
        match self.result.take() {
            None => {
                self.waiting = true;
                Step::Request(self.t.get(&self.url, self.session))
            }
            Some(Ok(g)) => Step::Done(Ok(Outcome { releases: Releases::default(), grabbed: Some(g), unread: None })),
            Some(Err(e)) => Step::Done(Err(e)),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert!(self.waiting, "Speed.CD: an answer nobody asked for");
        self.waiting = false;
        self.result = Some(match resp.status {
            300..=399 => {
                let Some(location) =
                    resp.header("location").map(str::trim).filter(|l| !l.is_empty()).map(str::to_string)
                else {
                    self.result = Some(Err(SearchError::Status(resp.status)));
                    return;
                };
                if location.len() > 7 && location[..7].eq_ignore_ascii_case("magnet:") {
                    Ok(Grabbed::Magnet(location))
                } else if self.hops >= MAX_REDIRECTS {
                    Err(SearchError::Redirects(format!("the site redirected the grab more than {MAX_REDIRECTS} times")))
                } else {
                    self.hops += 1;
                    self.url = dredgr_engine::release::resolve_url(&self.url, &location);
                    return;
                }
            }
            200..=299 => Ok(Grabbed::File(resp)),
            s => Err(SearchError::Status(s)),
        });
    }

    pub fn session(&self) -> &Session {
        self.session
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}
