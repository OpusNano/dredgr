//! XSpeeds, a general UK tracker, whose protocol Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/XSpeeds.cs` speaks (read as data, the custom-code rule); no page of the
//! site could be read without an account. Checked against Prowlarr in the mock: goldens
//! `native/xspeeds.json` and `xspeeds-clock.json` (`cargo xt compare native xspeeds`), replayed
//! by `compare_native::replay`.
//!
//! - Login: `GET <base>login.php` (its cookies kept), then `POST <base>takelogin.php` with
//!   `username` and `password`, redirects followed; the session is the cookies, taken when the
//!   page holds `logout.php`; otherwise the text of `.left_side table:nth-of-type(1)
//!   tr:nth-of-type(2)` or `div.notification-body` is the error.
//! - Search: `GET <base>browse.php?category=<c>&include_dead_torrents=yes&sort=added&order=desc`,
//!   `&do=search&keywords=<term>&search_type=t_name` for a term (runs of ` ` to `.` and `_` one
//!   space); `<c>` the one site category asked, `0` for none or several. One page, no paging. A
//!   page without `logout.php` is a session ended: log in, ask once more.
//! - Answer ([`read`]): the rows of `table#sortabletable > tbody > tr` with a details link; the
//!   icons' titles give the volume factors, the second cell's last `div` the date (`dd-MM-yyyy
//!   HH:mm`, Prowlarr's local time), cells 5 to 8 the size and counts.
//! - Differences: a page without `logout.php` right after a login fails (EXPLAINED
//!   `xspeeds-not-a-results-page`; Prowlarr: no releases); other rows Prowlarr fails on are left
//!   out (`rows-left-out`).

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::css::Selector;
use dredgr_engine::date::{Clock, DateFormat};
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
        help: "Show freeleech releases only",
        required: false,
        default: "false",
    },
];

pub const SPEC: Spec = Spec {
    id: "xspeeds",
    name: "XSpeeds",
    implementation: "XSpeeds",
    description: "XSpeeds (XS) is a Private Torrent Tracker for MOVIES / TV / GENERAL",
    language: "en-US",
    links: &["https://www.xspeeds.eu/"],
    legacy: &[],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-login-first",
        "native-force-save",
        "rows-left-out",
        "xspeeds-not-a-results-page",
        "xspeeds-no-download-link",
        "xspeeds-relative-download-link",
    ],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Prowlarr's spacing between requests to the site.
pub const SPACING: Duration = Duration::from_secs(2);

/// Redirects a request may take (Prowlarr's: the fifth ends it).
const MAX_REDIRECTS: u32 = 4;

/// The ratio Prowlarr writes for every torrent (no seed time).
const MINIMUM_RATIO: f64 = 0.8;

/// The site's categories: its id, the standard category, its name. TOTM and TOTW are under TV
/// and Movies both (Prowlarr's mapping).
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("70", 5070, "Anime"),
    ("113", 5070, "Anime Boxsets"),
    ("112", 2020, "Anime Movies"),
    ("111", 2020, "Anime TV"),
    ("150", 4000, "Apps"),
    ("153", 7000, "Books"),
    ("154", 3030, "Books Audiobooks"),
    ("155", 7000, "Books eBooks & Magazines"),
    ("68", 2020, "Cams/TS"),
    ("140", 5080, "Documentary"),
    ("10", 2070, "DVDR"),
    ("109", 2050, "DVDR Bluray Disc"),
    ("131", 5060, "Fighting"),
    ("134", 5060, "Fighting Boxing"),
    ("133", 5060, "Fighting MMA"),
    ("132", 5060, "Fighting Wrestling"),
    ("72", 2010, "Foreign"),
    ("116", 5020, "Foreign Boxsets"),
    ("114", 2010, "Foreign Movies"),
    ("115", 5020, "Foreign TV"),
    ("103", 1090, "Games Console"),
    ("105", 1090, "Games Console Nintendo"),
    ("104", 1180, "Games Console Playstation"),
    ("106", 1040, "Games Console XBOX"),
    ("6", 4050, "Games PC"),
    ("108", 4000, "Games PC Linux"),
    ("107", 4030, "Games PC Mac"),
    ("11", 2000, "Movie Boxsets"),
    ("118", 2045, "Movie Boxsets 4K"),
    ("162", 2040, "Movie Boxsets AV1"),
    ("143", 2040, "Movie Boxsets HD"),
    ("119", 2040, "Movie Boxsets HEVC"),
    ("144", 2030, "Movie Boxsets SD"),
    ("12", 2000, "Movies"),
    ("117", 2045, "Movies 4K"),
    ("163", 2040, "Movies AV1"),
    ("145", 2040, "Movies HD"),
    ("100", 2040, "Movies HEVC"),
    ("146", 2030, "Movies SD"),
    ("13", 3000, "Music"),
    ("135", 3040, "Music FLAC"),
    ("151", 3000, "Music Karaoke"),
    ("136", 3000, "Music Boxset"),
    ("148", 3020, "Music Videos"),
    ("9", 8000, "Other"),
    ("125", 8000, "Other Pictures"),
    ("54", 5050, "Other Soaps"),
    ("83", 5050, "Other Specials"),
    ("139", 5000, "TOTM (Freeleech)"),
    ("138", 5000, "TOTW (x2 upload)"),
    ("139", 2000, "TOTM (Freeleech)"),
    ("138", 2000, "TOTW (x2 upload)"),
    ("20", 5060, "Sports"),
    ("88", 5060, "Sports/Football"),
    ("86", 5060, "Sports/MotorSports"),
    ("89", 5060, "Sports/Olympics"),
    ("126", 5000, "TV"),
    ("127", 5045, "TV 4K"),
    ("164", 5040, "TV AV1"),
    ("129", 5040, "TV HD"),
    ("130", 5040, "TV HEVC"),
    ("128", 5030, "TV SD"),
    ("149", 5000, "TV Specials"),
    ("21", 5030, "TV Boxsets"),
    ("120", 5045, "TV Boxset 4K"),
    ("165", 5045, "TV Boxset AV1"),
    ("76", 5040, "TV Boxset HD"),
    ("97", 5040, "TV Boxset HEVC"),
    ("147", 5030, "TV Boxset SD"),
];

/// What every logged-in page holds (the menu's logout link).
const LOGGED_IN: &[u8] = b"logout.php";
/// What the results table is named by.
const RESULTS: &[u8] = b"sortabletable";
/// What a search says of a page that is not its answer right after a login.
const NOT_RESULTS: &str =
    "XSpeeds answered the search right after logging in with a page that is neither logged in nor a list of torrents";
/// What the login says when the page names no reason.
const UNKNOWN: &str = "Unknown error message, please report.";

#[derive(Debug)]
pub struct XSpeeds {
    pub(crate) base: String,
    username: String,
    password: String,
    freeleech: bool,
    pub(crate) caps: Caps,
}

impl XSpeeds {
    /// Both credentials required (Prowlarr's validator, `UserPassTorrentBaseSettings`: checked
    /// by the [`Spec`]).
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> XSpeeds {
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
            tv: Mode { params: vec!["q", "season", "ep"] },
            movie: Mode { params: vec!["q"] },
            music: Mode { params: vec!["q"] },
            book: Mode { params: vec!["q"] },
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        XSpeeds {
            base,
            username: get("username").to_string(),
            password: get("password").to_string(),
            freeleech: get("freeleechOnly") == "true",
            caps,
        }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        let mut s = vec![self.username.as_str(), self.password.as_str()];
        s.retain(|x| !x.trim().is_empty());
        s
    }

    /// The search's address; none when the site is not asked (a mode the caps lack, a category
    /// it does not have).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        let words = term::sanitized(q.q.as_deref().unwrap_or(""));
        let term = match q.kind {
            SearchType::Tv => format!("{} {}", words.trim(), crate::avistaz::episode_term(q, false)),
            _ => words,
        };
        let term = spaced(&term);
        // One site category is asked as it is; none or several as `0` (the site takes one).
        let cats = self.caps.map.tracker_categories(&q.categories);
        let category = match cats.as_slice() {
            [one] => one.as_str(),
            _ => "0",
        };
        let mut query = String::new();
        push_pair(&mut query, "category", category);
        push_pair(&mut query, "include_dead_torrents", "yes");
        push_pair(&mut query, "sort", "added");
        push_pair(&mut query, "order", "desc");
        if !term.is_empty() {
            push_pair(&mut query, "do", "search");
            push_pair(&mut query, "keywords", &term);
            push_pair(&mut query, "search_type", "t_name");
        }
        Some(format!("{}browse.php?{query}", self.base))
    }

    /// The login's first step: the login page, for its cookies.
    fn landing_request(&self) -> Request {
        Request { method: Method::Get, url: format!("{}login.php", self.base), headers: Vec::new(), body: None }
    }

    /// The login's form, the landing page's cookies sent.
    fn login_request(&self, session: &Session) -> Request {
        let mut body = String::new();
        push_pair(&mut body, "username", &self.username);
        push_pair(&mut body, "password", &self.password);
        let mut headers = vec![
            ("Content-Type".into(), "application/x-www-form-urlencoded".into()),
            ("Referer".into(), format!("{}login.php", self.base)),
        ];
        if let Some(c) = session.header() {
            headers.push(("Cookie".to_string(), c));
        }
        Request { method: Method::Post, url: format!("{}takelogin.php", self.base), headers, body: Some(body) }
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
            logged_in: false,
            result: None,
            categories: query.categories.clone(),
            clock,
        }
    }

    pub(crate) fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> GrabRun<'a> {
        GrabRun::new(&self.base, session, link)
    }

    fn get(&self, url: &str, session: &Session) -> Request {
        session_get(&self.base, url, session)
    }
}

/// A GET of `url` with the session's cookies when it is on the site at `base` (they go there
/// only). Shared by the trackers whose session is a login's cookies (TorrentBytes).
pub(crate) fn session_get(base: &str, url: &str, session: &Session) -> Request {
    let origin = |u: &str| {
        u.split_once("://").map(|(s, rest)| {
            (s.to_ascii_lowercase(), rest.split(['/', '?', '#']).next().unwrap_or("").to_ascii_lowercase())
        })
    };
    let mut headers = Vec::with_capacity(2);
    if origin(url).is_some_and(|o| Some(o) == origin(base))
        && let Some(c) = session.header()
    {
        headers.push(("Cookie".to_string(), c));
    }
    Request { method: Method::Get, url: url.to_string(), headers, body: None }
}

/// Prowlarr's `[ -._]+` made one space, both ends trimmed: the class is the range from ` ` to
/// `.` (``!"#$%&'()*+,-.``) and `_`.
fn spaced(term: &str) -> String {
    let mut out = String::with_capacity(term.len());
    let mut gap = false;
    for c in term.chars() {
        if matches!(c, ' '..='.' | '_') {
            gap = true;
        } else {
            if gap && !out.is_empty() {
                out.push(' ');
            }
            gap = false;
            out.push(c);
        }
    }
    out
}

fn has(body: &[u8], needle: &[u8]) -> bool {
    body.windows(needle.len()).any(|w| w == needle)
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
    LandingFollow,
    LandingWait,
    Login,
    LoginWait,
    Search,
    SearchWait,
    Finished,
}

pub struct SearchRun<'a> {
    t: &'a XSpeeds,
    session: &'a mut Session,
    url: Option<String>,
    state: State,
    /// Where a redirect leads (empty: the step's own address).
    at: String,
    hops: u32,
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
                self.state = State::LandingWait;
                self.session.clear();
                self.hops = 0;
                Step::Request(self.t.landing_request())
            }
            State::LandingFollow => {
                self.state = State::LandingWait;
                Step::Request(self.t.get(&self.at, self.session))
            }
            State::Login => {
                self.state = State::LoginWait;
                Step::Request(if follow {
                    self.t.get(&self.at, self.session)
                } else {
                    self.t.login_request(self.session)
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
            State::LandingWait | State::LoginWait | State::SearchWait => {
                panic!("XSpeeds: stepped while an answer is owed")
            }
        }
    }

    /// A redirect to follow from `from`: its target kept; a redirect without one, or one too
    /// many, the error.
    fn redirect(&mut self, from: String, resp: &Response, login: bool) -> Result<(), SearchError> {
        let Some(to) = location(&from, resp) else {
            return Err(if login {
                SearchError::Login(LoginError::Status(resp.status))
            } else {
                SearchError::Status(resp.status)
            });
        };
        if self.hops >= MAX_REDIRECTS {
            let why = format!("XSpeeds redirected more than {MAX_REDIRECTS} times");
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
            State::LandingWait => self.read_landing(resp),
            State::LoginWait => self.read_login(resp),
            State::SearchWait => self.read_search(resp),
            _ => panic!("XSpeeds: an answer nobody asked for"),
        }
    }

    /// The landing page's answer: its cookies kept for the form, its redirects followed (observed
    /// `landing-redirect`), a 4xx or 5xx the login's failure (`landing-404`, `landing-500`).
    fn read_landing(&mut self, resp: Response) {
        self.session.absorb(&resp.headers);
        if (300..400).contains(&resp.status) {
            let from =
                if self.at.is_empty() { format!("{}login.php", self.t.base) } else { std::mem::take(&mut self.at) };
            match self.redirect(from, &resp, true) {
                Ok(()) => self.state = State::LandingFollow,
                Err(e) => self.fail_login(e),
            }
            return;
        }
        self.at.clear();
        if !(200..300).contains(&resp.status) {
            return self.fail_login(SearchError::Login(LoginError::Status(resp.status)));
        }
        self.hops = 0;
        self.state = State::Login;
    }

    /// The form's answer, its redirects followed: logged in when it holds `logout.php`.
    fn read_login(&mut self, resp: Response) {
        self.session.absorb(&resp.headers);
        if (300..400).contains(&resp.status) {
            let from =
                if self.at.is_empty() { format!("{}takelogin.php", self.t.base) } else { std::mem::take(&mut self.at) };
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
            // (EXPLAINED `xspeeds-not-a-results-page`; Prowlarr: no releases); the results without
            // the menu are read (observed `rows-no-logout`). 4xx pages are read (`e400`, `e404`).
            _ if !has(&resp.body, LOGGED_IN) && !has(&resp.body, RESULTS) => {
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
        matches!(
            self.state,
            State::LoginDue | State::LandingFollow | State::LandingWait | State::Login | State::LoginWait
        )
    }

    pub fn adopt_session(&mut self, session: Session) {
        assert_eq!(self.state, State::LoginDue, "XSpeeds: adopt_session without a login due");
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

/// The login page's reason: the left side's first table's second row, the notification's body,
/// or Prowlarr's words for none; trimmed, a newline and tab a space.
fn error_text(page: &str) -> String {
    let doc = Document::parse(page);
    let sel = selectors();
    [&sel.error, &sel.notification]
        .into_iter()
        .filter_map(|s| s.select_first(&doc, DOCUMENT))
        .map(|e| net_trim(&doc.text(e)).replace("\n\t", " "))
        .find(|t| !t.is_empty())
        .unwrap_or_else(|| UNKNOWN.to_string())
}

/// .NET's `string.Trim()`: white space as .NET has it, both ends.
fn net_trim(s: &str) -> &str {
    s.trim_matches(char::is_whitespace)
}

struct Selectors {
    error: Selector,
    notification: Selector,
    rows: Selector,
    title: Selector,
    download: Selector,
    genre: Selector,
    category: Selector,
    date: Selector,
    free: Selector,
    silver: Selector,
    double: Selector,
    size: Selector,
    grabs: Selector,
    seeders: Selector,
    leechers: Selector,
}

fn selectors() -> &'static Selectors {
    static S: std::sync::OnceLock<Selectors> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let s = |t: &str| Selector::new(t).expect("XSpeeds' selectors compile");
        Selectors {
            error: s(".left_side table:nth-of-type(1) tr:nth-of-type(2)"),
            notification: s("div.notification-body"),
            rows: s("table#sortabletable > tbody > tr:has(a[href*=\"details.php?id=\"])"),
            title: s("div > a[href*=\"details.php?id=\"]"),
            download: s("a[href*=\"download.php\"]"),
            genre: s(".tooltip-content > div:nth-of-type(2)"),
            category: s("td:nth-of-type(1) a"),
            date: s("td:nth-of-type(2) > div:last-child"),
            free: s("img[title^=\"Free Torrent\"], img[title^=\"Sitewide Free Torrent\"]"),
            silver: s("img[title^=\"Silver Torrent\"]"),
            double: s("img[title^=\"x2 Torrent\"]"),
            size: s("td:nth-of-type(5)"),
            grabs: s("td:nth-child(6)"),
            seeders: s("td:nth-of-type(7)"),
            leechers: s("td:nth-of-type(8)"),
        }
    })
}

/// A row's date, `dd-MM-yyyy HH:mm` (the first place the text has it).
fn date_format() -> &'static DateFormat {
    static F: std::sync::OnceLock<DateFormat> = std::sync::OnceLock::new();
    F.get_or_init(|| DateFormat::new("dd-MM-yyyy HH:mm").expect("XSpeeds' date format compiles"))
}

/// The first `\d{2}-\d{2}-\d{4} \d{2}:\d{2}` in `text` (ASCII digits).
fn date_text(text: &str) -> Option<&str> {
    const SHAPE: &[u8; 16] = b"00-00-0000 00:00";
    let b = text.as_bytes();
    (0..b.len().saturating_sub(SHAPE.len() - 1)).find_map(|i| {
        let ok = SHAPE
            .iter()
            .zip(&b[i..i + SHAPE.len()])
            .all(|(&s, &c)| if s == b'0' { c.is_ascii_digit() } else { c == s });
        ok.then(|| &text[i..i + SHAPE.len()])
    })
}

/// The page's releases, in the site's order.
fn read(t: &XSpeeds, text: &str, clock: &Clock<'_>, requested: &[u32]) -> Result<Outcome, SearchError> {
    let doc = Document::parse(text);
    let rows = selectors().rows.select_all(&doc, DOCUMENT);
    let mut releases = Releases::default();
    releases.reserve(rows.len(), 256);
    let mut tally = Rows::default();
    // A torrent listed twice is one release (observed `row-twice`: the first kept).
    let mut seen = std::collections::HashSet::new();
    for &row in &rows {
        if let Some(Some((release, peers))) = tally.count(torrent(t, &doc, row, clock, requested))?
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
    t: &XSpeeds,
    doc: &Document,
    row: NodeId,
    clock: &Clock<'_>,
    requested: &[u32],
) -> Result<Option<(Release, Option<u64>)>, SearchError> {
    let sel = selectors();
    let missing = |what: &str| SearchError::Row(format!("a row without its {what}"));
    let has = |s: &Selector| s.select_first(doc, row).is_some();
    let down = if has(&sel.free) {
        0.0
    } else if has(&sel.silver) {
        0.5
    } else {
        1.0
    };
    if t.freeleech && down != 0.0 {
        return Ok(None);
    }
    let cell = |s: &Selector| s.select_first(doc, row).map(|c| doc.text(c)).ok_or_else(|| missing("counts"));
    let seeders = count(&cell(&sel.seeders)?)?;
    let leechers = count(&cell(&sel.leechers)?)?;
    let size = dredgr_engine::release::parse_size(&cell(&sel.size)?).map_err(|e| SearchError::Row(e.to_string()))?;
    let grabs = count(&cell(&sel.grabs)?)?;
    // The first cell's link: none, or one with an address but no query, Prowlarr fails on
    // (observed `cat-none`, `cat-no-query`); one without an address is no category
    // (`cat-no-href`: the row dropped).
    let link = sel.category.select_first(doc, row).ok_or_else(|| missing("category link"))?;
    let href = doc.attr(link, "href");
    if href.is_some_and(|h| !h.contains('?')) {
        return Err(SearchError::Row("a category link without a query".into()));
    }
    let category = href.and_then(|h| query_value(h, "category")).unwrap_or("");
    let date = sel.date.select_first(doc, row).ok_or_else(|| missing("date"))?;
    let date = doc.text(date);
    let published = match date_text(net_trim(&date)) {
        Some(d) => {
            date_format().parse(d, clock).map_err(|_| SearchError::Row(format!("a date that cannot be read: {d:?}")))?
        }
        // No date in the text is the time of the search (observed `date-none`, `date-other`).
        None => clock.now,
    };
    let Some(main) = sel.title.select_first(doc, row) else {
        return Ok(None);
    };
    let title = net_trim(&doc.text(main)).to_string();
    // A blank title is no release (Prowlarr drops it).
    if title.is_empty() {
        return Ok(None);
    }
    let categories = categories(category);
    if categories.is_empty() || !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    // The links as the site writes them (observed `details-relative`: Prowlarr keeps them so).
    let details = doc.attr(main, "href").unwrap_or("").to_string();
    // A row without a download link is left out (Prowlarr gives it without one: EXPLAINED
    // `xspeeds-no-download-link`); a relative one is read against the site's address
    // (Prowlarr fails the search: EXPLAINED `xspeeds-relative-download-link`).
    let file = sel
        .download
        .select_first(doc, row)
        .and_then(|a| doc.attr(a, "href"))
        .ok_or_else(|| missing("download link"))?;
    let download = Some(dredgr_engine::release::resolve_url(&t.base, file));
    let description =
        sel.genre.select_first(doc, row).map(|g| net_trim(&doc.text(g).replace('|', ",").replace(' ', "")).to_string());
    let release = Release {
        title,
        guid: Some(details.clone()),
        details: Some(details),
        download,
        categories,
        size: Some(size),
        grabs: Some(grabs),
        seeders: Some(seeders),
        leechers: Some(leechers),
        published,
        download_volume_factor: Some(down),
        upload_volume_factor: Some(if has(&sel.double) { 2.0 } else { 1.0 }),
        minimum_ratio: Some(MINIMUM_RATIO),
        description,
        ..Release::default()
    };
    Ok(Some((release, Some(seeders + leechers))))
}

/// A site category's standard and custom categories, one pair per mapping (Prowlarr's: TOTM's
/// `5000,100139,2000,100139`, observed `cat-totm`).
fn categories(id: &str) -> Vec<u32> {
    CATEGORIES
        .iter()
        .filter(|(tracker, ..)| tracker.eq_ignore_ascii_case(id))
        .flat_map(|&(tracker, standard, _)| [standard, custom_id(tracker)])
        .collect()
}

/// The value of `name` in a link's query.
fn query_value<'h>(href: &'h str, name: &str) -> Option<&'h str> {
    let query = href.split_once('?')?.1.split('#').next().unwrap_or("");
    query.split('&').find_map(|p| p.split_once('=').filter(|(k, _)| *k == name).map(|(_, v)| v))
}

/// An XSpeeds (or TorrentBytes) grab: the file at its link with the session's cookies, redirects
/// followed (a magnet given as it is).
pub struct GrabRun<'a> {
    base: &'a str,
    session: &'a mut Session,
    url: String,
    hops: u32,
    waiting: bool,
    result: Option<Result<Grabbed, SearchError>>,
}

impl<'a> GrabRun<'a> {
    /// The file at `link` of the site at `base`, with the session's cookies.
    pub(crate) fn new(base: &'a str, session: &'a mut Session, link: &str) -> GrabRun<'a> {
        GrabRun { base, session, url: link.to_string(), hops: 0, waiting: false, result: None }
    }

    pub fn step(&mut self) -> Step {
        assert!(!self.waiting, "stepped while an answer is owed");
        match self.result.take() {
            None => {
                self.waiting = true;
                Step::Request(session_get(self.base, &self.url, self.session))
            }
            Some(Ok(g)) => Step::Done(Ok(Outcome { releases: Releases::default(), grabbed: Some(g), unread: None })),
            Some(Err(e)) => Step::Done(Err(e)),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert!(self.waiting, "an answer nobody asked for");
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
