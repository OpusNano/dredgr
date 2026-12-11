//! GreatPosterWall, the first tracker of the Gazelle base, whose protocol Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/GreatPosterWall.cs` and `Gazelle/*.cs` speak (read as data,
//! the custom-code rule); no API documentation could be read without an account. Checked against
//! Prowlarr in the mock: goldens `native/greatposterwall.json` and `greatposterwall-clock.json`
//! (`cargo xt compare native greatposterwall`), replayed by `compare_native::replay`.
//!
//! - Login: `POST login.php` with the form `username`, `password`, `keeplogged=1` as given,
//!   asking for JSON; whatever cookies a 2xx or 3xx answer sets are the session (none: the
//!   search after it is turned away). A `cookie` setting (an account with two-factor login) is
//!   sent as given instead and never logs in, credentials beside it ignored.
//! - Search: `GET ajax.php?action=browse&order_by=time&order_way=desc[&searchstr=..]
//!   [&filter_cat[1]=1][&freetorrent=1]` with the session's cookies, redirects not followed. A
//!   redirect or an answer naming `"bad credentials"` logs in and asks once more (at most one
//!   login a search; without a session the login comes first, EXPLAINED `native-login-first`).
//!   Dots in the term are spaces; a movie's IMDb id replaces its term. Searches past the first
//!   page ask nothing (`pages: false`).
//! - Answer: read as Newtonsoft reads it into Prowlarr's classes ([`Newton`]): keys without
//!   case, trailing commas and comments allowed, texts for numbers and numbers for texts, null
//!   as the type's default. A status other than 200, a redirect, a type other than JSON fail;
//!   a `status` other than `success` or no `response` is no releases. Rows newest first (ties
//!   in the site's order), an RSS fetch cut to 50, others whole (`limit` not applied, as
//!   Prowlarr; the site has no pages to ask for the rest).
//! - Grab: the link with the session's cookies, redirects followed; with tokens "preferred" a
//!   page saying no token can be spent asks again without `usetoken` (EXPLAINED
//!   `greatposterwall-token-retry`). Redirected to the login page (the session ended), or
//!   with no session, it logs in once and asks again (EXPLAINED `gazelle-grab-login`).
//!
//! Secret Cinema, DICMusic, BrokenStones and AlphaRatio log in and ask the same way and run on these runs
//! too ([`Kind`]): the address and session rules are the Gazelle base's (`gazelle.rs`), the
//! answer Secret Cinema's own (`secretcinema.rs`) or the base's (DICMusic,
//! BrokenStones, AlphaRatio).

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::date::{Clock, FixedZone, Timestamp};
use dredgr_engine::definition::Privacy;
use dredgr_engine::login::{LoginError, Session};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases, tags};
use dredgr_engine::search::{Grabbed, Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};
use serde::de::{IgnoredAny, MapAccess};

use crate::newton::{Fields, Item, ListOf, Newton, Unused, read_unused};
use crate::{Rows, Setting, SettingKind, Spec, push_pair, term};

/// When a freeleech token is spent (Prowlarr's `GazelleFreeleechTokenAction`).
pub(crate) const TOKENS: &[(&str, &str)] = &[("0", "Never"), ("1", "Preferred"), ("2", "Required")];

const SETTINGS: &[Setting] = &[
    Setting {
        name: "username",
        label: "Username",
        kind: SettingKind::Text,
        help: "Site Username",
        required: false,
        default: "",
    },
    Setting {
        name: "password",
        label: "Password",
        kind: SettingKind::Password,
        help: "Site Password",
        required: false,
        default: "",
    },
    Setting {
        name: "cookie",
        label: "Cookie",
        kind: SettingKind::Password,
        help: "Use the Cookie field only if 2FA is enabled for your account, leave it empty otherwise.",
        required: false,
        default: "",
    },
    Setting {
        name: "useFreeleechToken",
        label: "Use Freeleech Tokens",
        kind: SettingKind::Select(TOKENS),
        help: "When to use freeleech tokens",
        required: false,
        default: "0",
    },
    Setting {
        name: "freeleechOnly",
        label: "Freeleech Only",
        kind: SettingKind::Checkbox,
        help: "Search freeleech torrents only",
        required: false,
        default: "false",
    },
];

pub const SPEC: Spec = Spec {
    id: "greatposterwall",
    name: "GreatPosterWall",
    implementation: "GreatPosterWall",
    description: "GreatPosterWall (GPW) is a CHINESE Private site for MOVIES",
    language: "en-US",
    links: &["https://greatposterwall.com/"],
    legacy: &[],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-login-first",
        "native-5xx-asked-again",
        "native-force-save",
        "native-add-empty",
        "rows-left-out",
        "greatposterwall-out-of-range",
        "greatposterwall-time-zone",
        "greatposterwall-token-retry",
    ],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Least time between two requests: Prowlarr's default (the Gazelle base sets none of its own).
pub const SPACING: Duration = Duration::from_secs(2);

/// What the caps offer (the site takes no page size).
const PAGE: u32 = 100;

/// The releases an RSS fetch keeps, newest first (Prowlarr's `CleanupReleases`, observed
/// `paging`).
const RSS_KEEP: usize = 50;

/// Redirects a file's link may take (Prowlarr's: the fifth ends it, as for any grab).
const MAX_GRAB_REDIRECTS: u32 = 4;

/// China's time, the site's dates' zone (Prowlarr adds eight hours).
const CHINA: FixedZone = FixedZone(8 * 3600);

/// What Prowlarr says when the search is redirected to the login page (the user's cookie or
/// credentials no longer work).
const LOGIN_PAGE: &str = "We are being redirected to the login page. Most likely your session expired or was killed. Recheck your cookie or credentials and try testing the indexer.";

/// What a file asked with a token says when the token cannot be spent (Prowlarr's four).
const NO_TOKEN: [&str; 4] = [
    "You do not have any freeleech tokens left.",
    "You do not have enough freeleech tokens",
    "This torrent is too large.",
    "You cannot use tokens here",
];

/// Which site an instance is: the runs are one, the addresses and answers each site's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    GreatPosterWall,
    SecretCinema,
    DicMusic,
    BrokenStones,
    DesiGaane,
    AlphaRatio,
}

impl Kind {
    fn spec(self) -> &'static Spec {
        match self {
            Kind::GreatPosterWall => &SPEC,
            Kind::SecretCinema => &crate::secretcinema::SPEC,
            Kind::DicMusic => &crate::dicmusic::SPEC,
            Kind::BrokenStones => &crate::brokenstones::SPEC,
            Kind::DesiGaane => &crate::desigaane::SPEC,
            Kind::AlphaRatio => &crate::alpharatio::SPEC,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TokenUse {
    Never,
    Preferred,
    Required,
}

#[derive(Debug)]
pub struct GreatPosterWall {
    pub(crate) kind: Kind,
    pub(crate) base: String,
    username: String,
    password: String,
    /// The `cookie` setting as its header sends it (trimmed pieces joined by `; `); none: the
    /// login's session.
    cookie: Option<String>,
    /// The cookie setting's values, kept out of logs.
    cookie_values: Vec<String>,
    pub(crate) tokens: TokenUse,
    pub(crate) freeleech: bool,
    /// AlphaRatio's `excludeScene`: `scene=0` asked.
    pub(crate) exclude_scene: bool,
    pub(crate) caps: Caps,
}

impl GreatPosterWall {
    /// Refused as Prowlarr's validator refuses: without a cookie, a username and a password
    /// (each named when blank); with neither, the cookie too (observed `add-*`).
    /// Secret Cinema has no cookie setting and requires both credentials (its [`Spec`]), so
    /// passes these checks once its settings are checked; DICMusic's are GreatPosterWall's.
    pub(crate) fn new<'s>(kind: Kind, base: String, get: impl Fn(&str) -> &'s str) -> Result<GreatPosterWall, String> {
        let blank = |n: &str| get(n).trim().is_empty();
        let mut missing = Vec::new();
        if blank("cookie") {
            if blank("username") {
                missing.push("username");
            }
            if blank("password") {
                missing.push("password");
            }
            if blank("username") && blank("password") {
                missing.push("cookie");
            }
        }
        if !missing.is_empty() {
            return Err(format!(
                "{}: {} required: a username and a password, or the cookie of an account with two-factor login",
                kind.spec().name,
                match missing[..] {
                    [one] => format!("setting {one} is"),
                    _ => format!("settings {} are", missing.join(", ")),
                }
            ));
        }
        let (cookie, cookie_values) = if blank("cookie") {
            (None, Vec::new())
        } else {
            let mut s = Session::new();
            s.set_header_text(get("cookie"));
            (s.header(), s.cookies().iter().map(|(_, v)| v.clone()).filter(|v| !v.is_empty()).collect())
        };
        let caps = match kind {
            Kind::GreatPosterWall => {
                let mappings = vec![Mapping {
                    tracker: "1".into(),
                    standard: 2000,
                    custom: Some(custom_id("1")),
                    desc: Some("Movies 电影".into()),
                    default: false,
                }];
                Caps {
                    limits: Some((PAGE, PAGE)),
                    search: Mode { params: vec!["q"] },
                    movie: Mode { params: vec!["q", "imdbid"] },
                    map: CategoryMap { mappings },
                    ..Caps::default()
                }
            }
            Kind::SecretCinema => crate::secretcinema::caps(),
            Kind::DicMusic => crate::dicmusic::caps(),
            Kind::BrokenStones => crate::brokenstones::caps(),
            Kind::DesiGaane => crate::desigaane::caps(),
            Kind::AlphaRatio => crate::alpharatio::caps(),
        };
        let tokens = match get("useFreeleechToken").trim() {
            "1" => TokenUse::Preferred,
            "2" => TokenUse::Required,
            _ => TokenUse::Never,
        };
        Ok(GreatPosterWall {
            kind,
            base,
            username: get("username").to_string(),
            password: get("password").to_string(),
            cookie,
            cookie_values,
            tokens,
            freeleech: get("freeleechOnly") == "true",
            exclude_scene: get("excludeScene") == "true",
            caps,
        })
    }

    pub(crate) fn spec(&self) -> &'static Spec {
        self.kind.spec()
    }

    /// The time between two requests to the site (Prowlarr's `RateLimit`: AlphaRatio's 3 s).
    pub(crate) fn spacing(&self) -> Duration {
        if self.kind == Kind::AlphaRatio { crate::alpharatio::SPACING } else { SPACING }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        let mut s = vec![self.username.as_str(), self.password.as_str()];
        s.extend(self.cookie.as_deref());
        s.extend(self.cookie_values.iter().map(String::as_str));
        s.retain(|x| !x.trim().is_empty());
        s
    }

    /// The search's address; none when the site is not asked (an id, a category or a parameter
    /// the caps lack: observed `modes-b`, `modes-c`, `cats-*`).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.kind != Kind::GreatPosterWall {
            return crate::gazelle::search_url(self, q);
        }
        if self.caps.answers_empty(q) {
            return None;
        }
        let words = || term::sanitized(q.q.as_deref().unwrap_or("")).trim().to_string();
        let term = match q.kind {
            // A movie's term as given, not cleaned (observed `movie-q-dots`: `:` and `!` sent).
            SearchType::Movie => q.q.as_deref().unwrap_or("").trim().to_string(),
            SearchType::Tv => format!("{} {}", words(), crate::avistaz::episode_term(q, false)).trim().to_string(),
            _ => words(),
        };
        let mut url = format!("{}ajax.php?action=browse&order_by=time&order_way=desc", self.base);
        let imdb = if q.kind == SearchType::Movie { term::imdb(q) } else { None };
        if !term.is_empty() {
            // The IMDb id takes the term's place (observed `movie-imdb-q`).
            push_pair(&mut url, "searchstr", imdb.as_deref().unwrap_or(&term.replace('.', " ")));
        }
        for c in self.caps.map.tracker_categories(&q.categories) {
            push_pair(&mut url, &format!("filter_cat[{c}]"), "1");
        }
        if self.freeleech {
            push_pair(&mut url, "freetorrent", "1");
        }
        if let Some(id) = imdb.filter(|_| term.is_empty()) {
            push_pair(&mut url, "searchstr", &id);
        }
        Some(url)
    }

    /// The login: the form as given, asking for JSON, without the old session's cookies.
    fn login_request(&self) -> Request {
        let mut body = String::new();
        push_pair(&mut body, "username", &self.username);
        push_pair(&mut body, "password", &self.password);
        push_pair(&mut body, "keeplogged", "1");
        let login = format!("{}login.php", self.base);
        let headers = vec![
            ("Content-Type".into(), "application/x-www-form-urlencoded".into()),
            ("Referer".into(), login.clone()),
            ("Accept".into(), "application/json".into()),
        ];
        Request { method: Method::Post, url: login, headers, body: Some(body) }
    }

    /// The cookies a request to the site carries: the setting's, or the session's.
    fn cookie_header(&self, session: &Session) -> Option<String> {
        self.cookie.clone().or_else(|| session.header())
    }

    pub(crate) fn search<'a>(&'a self, session: &'a mut Session, query: &Query, clock: Clock<'a>) -> SearchRun<'a> {
        let url = self.search_url(query);
        let state = match &url {
            None => State::Finished,
            Some(_) if self.cookie.is_none() && session.is_empty() => State::LoginDue,
            Some(_) => State::Search,
        };
        SearchRun {
            t: self,
            session,
            url,
            state,
            logged_in: false,
            result: None,
            categories: query.categories.clone(),
            rss: is_rss(query),
            clock,
        }
    }

    pub(crate) fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> GrabRun<'a> {
        let login = if self.logs_in_for_grabs() && session.is_empty() { GrabLogin::Due } else { GrabLogin::None };
        GrabRun {
            t: self,
            session,
            link: link.to_string(),
            url: link.to_string(),
            hops: 0,
            asked_again: false,
            login,
            logged_in: false,
            waiting: false,
            result: None,
        }
    }

    /// Whether a grab the site turns away to its login page logs in and asks again:
    /// never with a `cookie` setting, which no login renews.
    fn logs_in_for_grabs(&self) -> bool {
        self.cookie.is_none()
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
}

/// Whether a search is an RSS fetch (cut to 50): no term and no id.
fn is_rss(q: &Query) -> bool {
    let blank = |v: &Option<String>| v.as_deref().is_none_or(|v| v.trim().is_empty());
    let ids = [&q.imdbid, &q.tvdbid, &q.tmdbid, &q.rid, &q.tvmazeid, &q.traktid, &q.doubanid];
    blank(&q.q) && blank(&q.season) && blank(&q.ep) && ids.iter().all(|v| blank(v))
}

fn is_redirect(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

/// An answer that says the session is not the site's (Prowlarr's `CheckIfLoginNeeded`).
fn names_bad_credentials(body: &[u8]) -> bool {
    let has = |needle: &[u8]| body.windows(needle.len()).any(|w| w == needle);
    has(b"\"bad credentials\"") || has(b"\"groupName\":\"wrong-creds\"")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    LoginDue,
    LoginWait,
    Search,
    SearchWait,
    Finished,
}

/// A GreatPosterWall search in progress.
pub struct SearchRun<'a> {
    t: &'a GreatPosterWall,
    session: &'a mut Session,
    url: Option<String>,
    state: State,
    /// A login ran (or was adopted) in this search: the next refusal fails it.
    logged_in: bool,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
    rss: bool,
    /// Now and the local zone (DICMusic's rows without a time, its group dates).
    clock: Clock<'a>,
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
                let mut headers = Vec::with_capacity(2);
                if let Some(c) = self.t.cookie_header(self.session) {
                    headers.push(("Cookie".to_string(), c));
                }
                headers.push(("Accept".into(), "application/json".into()));
                Step::Request(Request {
                    method: Method::Get,
                    url: self.url.clone().expect("a search with an address"),
                    headers,
                    body: None,
                })
            }
            State::Finished => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::LoginWait | State::SearchWait => panic!("{}: stepped while an answer is owed", self.t.spec().name),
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
            State::SearchWait => {
                // Turned away: log in and ask once more (observed `login` `renewed`, `c-401`).
                if self.t.cookie.is_none()
                    && !self.logged_in
                    && (is_redirect(resp.status) || names_bad_credentials(&resp.body))
                {
                    self.session.clear();
                    self.state = State::LoginDue;
                    return;
                }
                let url = self.url.as_deref().unwrap_or("");
                let (read, ends) = match self.t.kind {
                    Kind::GreatPosterWall => {
                        let read = read(self.t, url, &resp, &self.categories, self.rss);
                        // Redirected to the login page even so: the session is dropped
                        // (Prowlarr's).
                        let ends = matches!(&read, Err(SearchError::Response(m)) if m == LOGIN_PAGE);
                        (read, ends)
                    }
                    Kind::SecretCinema => (
                        crate::secretcinema::read(self.t, url, &resp, &self.categories),
                        crate::gazelle::ends_session(&resp),
                    ),
                    Kind::DicMusic | Kind::BrokenStones | Kind::DesiGaane | Kind::AlphaRatio => (
                        crate::gazelle::read(self.t, url, &resp, &self.categories, &self.clock),
                        crate::gazelle::ends_session(&resp),
                    ),
                };
                if ends {
                    self.session.clear();
                }
                self.finish(read);
            }
            _ => panic!("{}: an answer nobody asked for", self.t.spec().name),
        }
    }

    fn finish(&mut self, r: Result<Outcome, SearchError>) {
        self.result = Some(r);
        self.state = State::Finished;
    }

    pub fn login_due(&self) -> bool {
        self.state == State::LoginDue
    }

    pub fn logging_in(&self) -> bool {
        matches!(self.state, State::LoginDue | State::LoginWait)
    }

    pub fn adopt_session(&mut self, session: Session) {
        assert_eq!(self.state, State::LoginDue, "GreatPosterWall: adopt_session without a login due");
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

    pub(crate) fn name(&self) -> &'static str {
        self.t.spec().name
    }
}

/// A login's answer: any 2xx or 3xx is taken, its cookies the new session (none set: the next
/// search is turned away, observed `login-wrong`, `login-json`); any other status fails it
/// (observed `login-500`, `login-403`, `login-429`).
fn read_login(session: &mut Session, resp: &Response) -> Result<(), SearchError> {
    match resp.status {
        200..=399 => {
            session.clear();
            session.absorb(&resp.headers);
            Ok(())
        }
        s => Err(SearchError::Login(LoginError::Status(s))),
    }
}

/// A search's answer that is not 200 as Prowlarr fails it: a redirect named (to the login page,
/// [`LOGIN_PAGE`]), any other status as it is.
pub(crate) fn refused(url: &str, resp: &Response) -> SearchError {
    if is_redirect(resp.status)
        && let Some(location) = resp.header("location").map(str::trim).filter(|l| !l.is_empty())
    {
        let to = dredgr_engine::release::resolve_url(url, location);
        return SearchError::Response(if is_login_page(&to) {
            LOGIN_PAGE.to_string()
        } else {
            format!("Redirected to {to} from indexer request")
        });
    }
    SearchError::Status(resp.status)
}

/// A search's answer read: Prowlarr's checks, then its rows newest first.
fn read(t: &GreatPosterWall, url: &str, resp: &Response, requested: &[u32], rss: bool) -> Result<Outcome, SearchError> {
    if resp.status != 200 {
        return Err(refused(url, resp));
    }
    let content_type = resp.header("content-type").unwrap_or("");
    if !content_type.contains("application/json") {
        return Err(SearchError::Response(format!(
            "Unexpected response header {content_type} from indexer request, expected application/json"
        )));
    }
    let answer: Item<Answer> = crate::strict::from_slice_newtonsoft(&resp.body, content_type)
        .map_err(|e| SearchError::Response(format!("GreatPosterWall's answer is not JSON as expected: {e}")))?;
    let not_read = |why: &str| SearchError::Response(format!("GreatPosterWall's answer cannot be read: {why}"));
    let Item::Is(answer) = answer else { return Err(not_read("it is not an object")) };
    let status = answer.status.text("status").map_err(|e| not_read(&e))?;
    let body = match answer.response {
        Item::Is(b) => Some(b),
        Item::Null => None,
        Item::Other => return Err(not_read("`response` is not an object")),
    };
    if let Some(b) = &body {
        b.current_page.clone().int32("currentPage").and(b.pages.clone().int32("pages")).map_err(|e| not_read(&e))?;
        if !matches!(b.results, ListOf::Items(_)) {
            return Err(not_read("`response.results` is not a list"));
        }
    }
    // Not `success` (as written), or no `response`: no releases (observed `failure`,
    // `status-upper`, `response-null`).
    let Some(body) = body.filter(|_| status.as_deref() == Some("success")) else { return Ok(Outcome::default()) };
    let ListOf::Items(groups) = body.results else { unreachable!("checked above") };
    let mut rows = Rows::default();
    let mut page: Vec<(i64, Release, u64)> = Vec::new();
    for g in groups {
        let mut g = match g {
            Item::Is(g) => g,
            Item::Null => {
                rows.count::<()>(Err(SearchError::Row("a group that is null".into())))?;
                continue;
            }
            Item::Other => {
                rows.count::<()>(Err(SearchError::Row("a group that is not an object".into())))?;
                continue;
            }
        };
        let torrents = std::mem::take(&mut g.torrents);
        let info = match group_info(t, &g, &torrents) {
            Ok(info) => info,
            Err(why) => {
                // Every torrent of a group that cannot be read is left out with it.
                let n = match &torrents {
                    ListOf::Items(ts) => ts.len().max(1),
                    _ => 1,
                };
                for _ in 0..n {
                    rows.count::<()>(Err(SearchError::Row(why.clone())))?;
                }
                continue;
            }
        };
        for r in torrents.into_items() {
            if let Some(Some(x)) = rows.count(torrent(t, &info, r, requested))? {
                page.push(x);
            }
        }
    }
    // Newest first, ties in the site's order (a stable sort).
    page.sort_by_key(|(at, ..)| std::cmp::Reverse(*at));
    if rss {
        page.truncate(RSS_KEEP);
    }
    let mut releases = Releases::default();
    releases.reserve(page.len(), 256);
    for (_, release, peers) in &page {
        releases.push_with_peers(release, Some(*peers));
    }
    rows.end(releases)
}

/// What a group gives each of its torrents.
struct GroupInfo {
    id: i32,
    poster: Option<String>,
    imdb: Option<u64>,
}

/// A group's fields as Prowlarr's `GreatPosterWallResult` converts them; the first that fails.
fn group_info(t: &GreatPosterWall, g: &Group, torrents: &ListOf<Torrent>) -> Result<GroupInfo, String> {
    if let Some(e) = &g.unused {
        return Err(e.clone());
    }
    let id = g.id.clone().int32("groupId")?;
    let cover = g.cover.clone().text("cover")?;
    let imdb_text = g.imdb.clone().text("imdbId")?;
    match torrents {
        ListOf::Items(_) => {}
        ListOf::Null => return Err("a group without its torrents".into()),
        ListOf::Other => return Err("a group whose `torrents` is not a list".into()),
    }
    let imdb = match imdb_text.as_deref() {
        None => None,
        Some(t) => crate::nebulance::imdb_id(t).ok_or_else(|| format!("a group's IMDb id {t:?} is not a number"))?,
    };
    Ok(GroupInfo { id, poster: cover.as_deref().and_then(|c| poster(&t.base, c)), imdb })
}

/// The cover as Prowlarr makes it a link: one starting `http` as it is, any other against the
/// site; none when empty (observed `cover-*`).
fn poster(base: &str, cover: &str) -> Option<String> {
    if cover.is_empty() {
        return None;
    }
    if cover.starts_with("http") {
        return Some(cover.to_string());
    }
    Some(format!("{base}{}", cover.trim_start_matches('/')))
}

/// A torrent's date key, release and peers; none when it is dropped (tokens required and none
/// can be spent, a blank name, the requested categories). One Prowlarr cannot convert
/// ([`SearchError::Row`]) is left out, the others kept (Prowlarr fails the search on it).
fn torrent(
    t: &GreatPosterWall,
    g: &GroupInfo,
    r: Item<Torrent>,
    requested: &[u32],
) -> Result<Option<(i64, Release, u64)>, SearchError> {
    let r = match r {
        Item::Is(r) => r,
        Item::Null => return Err(SearchError::Row("a torrent that is null".into())),
        Item::Other => return Err(SearchError::Row("a torrent that is not an object".into())),
    };
    let row = SearchError::Row;
    if let Some(e) = r.unused {
        return Err(row(e));
    }
    let id = r.id.int32("torrentId").map_err(row)?;
    let files = r.files.int32("fileCount").map_err(row)?;
    let time = r.time;
    let size = r.size.int64("size").map_err(row)?;
    let grabs = r.snatches.int32("snatches").map_err(row)?;
    let seeders = r.seeders.int32("seeders").map_err(row)?;
    let leechers = r.leechers.int32("leechers").map_err(row)?;
    let free = r.free.boolean("isFreeleech").map_err(row)?;
    let neutral = r.neutral.boolean("isNeutralLeech").map_err(row)?;
    let personal = r.personal.boolean("isPersonalFreeleech").map_err(row)?;
    let free_type = r.free_type.text("freeType").map_err(row)?;
    let can_token = r.token.boolean("canUseToken").map_err(row)?;
    let scene = r.scene.boolean("scene").map_err(row)?;
    let resolution = r.resolution.text("resolution").map_err(row)?;
    // A name of null cannot be read (Prowlarr trims what `HtmlDecode` gives: nothing).
    let name = r.file.text("fileName").map_err(row)?.ok_or_else(|| row("a torrent without its file name".into()))?;
    let published = china_time(&time).ok_or_else(|| row(format!("a torrent's time {} is not a date", time.shown())))?;
    let is_free = free || neutral || personal;
    if t.tokens == TokenUse::Required && !can_token && !is_free {
        return Ok(None);
    }
    let title = dredgr_engine::filter::html_decode(&name).trim().to_string();
    let hd = matches!(resolution.as_deref(), Some("1080p" | "1080i" | "720p"));
    let categories = vec![
        2000,
        if hd {
            2040
        } else if resolution.as_deref() == Some("2160p") {
            2045
        } else {
            2030
        },
    ];
    if title.is_empty() || !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    let (mut down, mut up) = (if is_free { 0.0 } else { 1.0 }, if neutral { 0.0 } else { 1.0 });
    match free_type.as_deref() {
        Some("11") => down = 0.75,
        Some("12") => down = 0.5,
        Some("13") => down = 0.25,
        Some("1") => down = 0.0,
        Some("2") => (down, up) = (0.0, 0.0),
        _ => {}
    }
    let details = format!("{}torrents.php?id={}&torrentid={id}", t.base, g.id);
    let mut download = format!("{}torrents.php?action=download&id={id}", t.base);
    if t.tokens != TokenUse::Never && can_token && !is_free {
        download.push_str("&usetoken=1");
    }
    let release = Release {
        title,
        guid: Some(details.clone()),
        details: Some(details),
        download: Some(download),
        categories,
        size: Some(size),
        // Counts below 0 as 0 (EXPLAINED `greatposterwall-out-of-range`: Prowlarr writes them as
        // given).
        files: Some(u64::try_from(files).unwrap_or(0)),
        grabs: Some(u64::try_from(grabs).unwrap_or(0)),
        seeders: Some(u64::try_from(seeders).unwrap_or(0)),
        published,
        download_volume_factor: Some(down),
        upload_volume_factor: Some(up),
        minimum_ratio: Some(1.0),
        minimum_seed_time: Some(172_800),
        imdb: g.imdb,
        poster: g.poster.clone(),
        tags: if scene { tags::SCENE } else { 0 },
        ..Release::default()
    };
    // The sum as it is, also beyond 2^31 (EXPLAINED `greatposterwall-out-of-range`: Prowlarr's
    // wraps).
    let peers = u64::try_from(i64::from(seeders) + i64::from(leechers)).unwrap_or(0);
    Ok(Some((published.0, release, peers)))
}

/// A torrent's `time` as Prowlarr reads it: a date and time without a zone in China's time
/// (`2026-11-10 12:34:56`, a date alone at midnight, a fraction dropped). One naming its zone
/// (`Z`, `+01:00`) is read in it, where Prowlarr takes the converted time as China's again
/// (EXPLAINED `greatposterwall-time-zone`). Null, a number, a text that is no date fail.
fn china_time(time: &Newton) -> Option<Timestamp> {
    let Newton::Text(text) = time else { return None };
    term::date(text, &Clock { now: Timestamp(0), zone: &CHINA })
}

/// Where a grab's login stands (GreatPosterWall's).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GrabLogin {
    None,
    Due,
    Wait,
}

/// A GreatPosterWall grab in progress: the file with the session's cookies, redirects followed
/// (observed `grab-redirect`), a magnet one the answer (`grab-magnet`). Without a session it logs
/// in first; a redirect to the login page (the session ended: observed `login-200`,
/// `grab-session-ended`) logs in once and asks for the link again (EXPLAINED
/// `gazelle-grab-login`; Prowlarr follows it to the login page and fails). Turned away
/// again after a login, the login page is followed and is no torrent (observed `grab-login`).
/// A `cookie` setting never logs in for a grab. The other Gazelle kinds alike (their `login-200`
/// and `grab-login`).
pub struct GrabRun<'a> {
    t: &'a GreatPosterWall,
    session: &'a mut Session,
    /// The link as the release gave it: asked again after a login.
    link: String,
    url: String,
    hops: u32,
    /// Asked once more without `usetoken` (tokens preferred, none could be spent).
    asked_again: bool,
    login: GrabLogin,
    /// A login ran (or was adopted) in this grab: the next turn-away is followed and fails.
    logged_in: bool,
    waiting: bool,
    result: Option<Result<Grabbed, SearchError>>,
}

impl GrabRun<'_> {
    pub fn step(&mut self) -> Step {
        assert!(!self.waiting, "{}: stepped while an answer is owed", self.t.spec().name);
        if self.login == GrabLogin::Due {
            self.login = GrabLogin::Wait;
            self.waiting = true;
            return Step::Request(self.t.login_request());
        }
        match self.result.take() {
            None => {
                self.waiting = true;
                let mut headers = Vec::new();
                if self.t.on_site(&self.url)
                    && let Some(c) = self.t.cookie_header(self.session)
                {
                    headers.push(("Cookie".to_string(), c));
                }
                Step::Request(Request { method: Method::Get, url: self.url.clone(), headers, body: None })
            }
            Some(Ok(g)) => Step::Done(Ok(Outcome { releases: Releases::default(), grabbed: Some(g), unread: None })),
            Some(Err(e)) => Step::Done(Err(e)),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert!(self.waiting, "{}: an answer nobody asked for", self.t.spec().name);
        self.waiting = false;
        if self.login == GrabLogin::Wait {
            self.login = GrabLogin::None;
            match read_login(self.session, &resp) {
                Ok(()) => self.logged_in = true,
                Err(e) => self.result = Some(Err(e)),
            }
            return;
        }
        self.result = Some(match resp.status {
            300..=399 => {
                let Some(location) =
                    resp.header("location").map(str::trim).filter(|l| !l.is_empty()).map(str::to_string)
                else {
                    self.result = Some(Err(SearchError::Status(resp.status)));
                    return;
                };
                let to = dredgr_engine::release::resolve_url(&self.url, &location);
                if location.len() > 7 && location[..7].eq_ignore_ascii_case("magnet:") {
                    Ok(Grabbed::Magnet(location))
                } else if !self.logged_in && self.t.logs_in_for_grabs() && self.t.on_site(&to) && is_login_page(&to) {
                    // The session ended: log in once and ask for the link again, its redirects
                    // counted afresh (the token page's retry kept).
                    self.session.clear();
                    self.login = GrabLogin::Due;
                    self.url = if self.asked_again { without_token(&self.link) } else { self.link.clone() };
                    self.hops = 0;
                    return;
                } else if self.hops >= MAX_GRAB_REDIRECTS {
                    Err(SearchError::Redirects(format!(
                        "the site redirected the grab more than {MAX_GRAB_REDIRECTS} times"
                    )))
                } else {
                    self.hops += 1;
                    self.url = to;
                    return;
                }
            }
            200..=299 if self.no_token_left(&resp) => {
                // Asked again without the token (EXPLAINED `greatposterwall-token-retry`:
                // Prowlarr means to, but fails the grab on the page first).
                self.asked_again = true;
                self.url = without_token(&self.url);
                return;
            }
            200..=299 => Ok(Grabbed::File(resp)),
            s => Err(SearchError::Status(s)),
        });
    }

    /// The site's page saying a token cannot be spent, for a link asking to spend one with tokens
    /// "preferred" (Prowlarr's test: not starting as a torrent does, one of its four messages).
    /// The pair's name read without case: Secret Cinema's links say `useToken` (EXPLAINED
    /// `secretcinema-token-retry`).
    fn no_token_left(&self, resp: &Response) -> bool {
        if self.asked_again
            || self.t.tokens != TokenUse::Preferred
            || resp.body.first().is_none_or(|&b| b == b'd')
            || !self
                .url
                .split_once('?')
                .is_some_and(|(_, q)| q.split('&').any(|p| p.eq_ignore_ascii_case("usetoken=1")))
        {
            return false;
        }
        let page = String::from_utf8_lossy(&resp.body);
        NO_TOKEN.iter().any(|m| page.contains(m))
    }

    pub fn login_due(&self) -> bool {
        self.login == GrabLogin::Due
    }

    pub fn logging_in(&self) -> bool {
        self.login != GrabLogin::None
    }

    /// The session another run's login made (logins shared): the link asked with it.
    pub fn adopt_session(&mut self, session: Session) {
        assert_eq!(self.login, GrabLogin::Due, "{}: adopt_session without a login due", self.t.spec().name);
        *self.session = session;
        self.login = GrabLogin::None;
        self.logged_in = true;
    }

    pub fn session(&self) -> &Session {
        self.session
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }

    pub(crate) fn name(&self) -> &'static str {
        self.t.spec().name
    }
}

/// Whether `url` is the site's login page (`login.php`, any case; a search's redirect there is
/// [`LOGIN_PAGE`]).
fn is_login_page(url: &str) -> bool {
    url.to_ascii_lowercase().contains("/login.php")
}

/// The link without its `usetoken` pair (named in any case).
pub(crate) fn without_token(url: &str) -> String {
    let Some((path, query)) = url.split_once('?') else { return url.to_string() };
    let kept: Vec<&str> =
        query.split('&').filter(|p| !p.split('=').next().is_some_and(|k| k.eq_ignore_ascii_case("usetoken"))).collect();
    if kept.is_empty() { path.to_string() } else { format!("{path}?{}", kept.join("&")) }
}

/// The answer as Prowlarr's `GreatPosterWallResponse` holds it.
#[derive(Default)]
struct Answer {
    status: Newton,
    response: Item<Body>,
}

impl Fields for Answer {
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A) -> Result<(), A::Error> {
        match k {
            "status" => self.status = a.next_value()?,
            "response" => self.response = a.next_value()?,
            _ => {
                a.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

/// Its `response`.
#[derive(Default)]
struct Body {
    current_page: Newton,
    pages: Newton,
    results: ListOf<Group>,
}

impl Fields for Body {
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A) -> Result<(), A::Error> {
        match k {
            "currentpage" => self.current_page = a.next_value()?,
            "pages" => self.pages = a.next_value()?,
            "results" => self.results = a.next_value()?,
            _ => {
                a.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

/// A movie group as Prowlarr's `GreatPosterWallResult` holds it: the properties used, and the
/// first failure of those it only converts.
#[derive(Default)]
struct Group {
    id: Newton,
    cover: Newton,
    imdb: Newton,
    torrents: ListOf<Torrent>,
    unused: Option<String>,
}

const GROUP_UNUSED: &[(&str, &str, Unused)] = &[
    ("groupname", "groupName", Unused::Text),
    ("groupsubname", "groupSubName", Unused::Text),
    ("tags", "tags", Unused::Texts),
    ("bookmarked", "bookmarked", Unused::Bool),
    ("groupyear", "groupYear", Unused::Int32),
    ("releasetype", "releaseType", Unused::Text),
    ("grouptime", "groupTime", Unused::Text),
    ("maxsize", "maxSize", Unused::Any),
    ("totalsnatched", "totalSnatched", Unused::Int32),
    ("totalseeders", "totalSeeders", Unused::Int32),
    ("totalleechers", "totalLeechers", Unused::Int32),
    ("imdbrating", "imdbRating", Unused::Text),
    ("imdbvote", "imdbVote", Unused::Text),
    ("doubanid", "doubanId", Unused::Text),
    ("doubanrating", "doubanRating", Unused::Text),
    ("doubanvote", "doubanVote", Unused::Text),
    ("rtrating", "rtRating", Unused::Text),
    ("region", "region", Unused::Text),
];

impl Fields for Group {
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A) -> Result<(), A::Error> {
        match k {
            "groupid" => self.id = a.next_value()?,
            "cover" => self.cover = a.next_value()?,
            "imdbid" => self.imdb = a.next_value()?,
            "torrents" => self.torrents = a.next_value()?,
            _ => match GROUP_UNUSED.iter().find(|(lower, ..)| *lower == k) {
                Some(&(_, name, kind)) => {
                    if let Some(e) = read_unused(a, name, kind)? {
                        self.unused.get_or_insert(e);
                    }
                }
                None => {
                    a.next_value::<IgnoredAny>()?;
                }
            },
        }
        Ok(())
    }
}

/// A torrent as Prowlarr's `GreatPosterWallTorrent` holds it: the properties used, and the first
/// failure of those it only converts.
#[derive(Default)]
struct Torrent {
    id: Newton,
    scene: Newton,
    files: Newton,
    time: Newton,
    size: Newton,
    snatches: Newton,
    seeders: Newton,
    leechers: Newton,
    free: Newton,
    neutral: Newton,
    free_type: Newton,
    personal: Newton,
    token: Newton,
    resolution: Newton,
    file: Newton,
    unused: Option<String>,
}

const TORRENT_UNUSED: &[(&str, &str, Unused)] = &[
    ("editionid", "editionId", Unused::Int32),
    ("remasteryear", "remasterYear", Unused::Int32),
    ("remastertitle", "remasterTitle", Unused::Text),
    ("remastercustomtitle", "remasterCustomTitle", Unused::Text),
    ("jinzhuan", "jinzhuan", Unused::Bool),
    ("hassnatched", "hasSnatched", Unused::Bool),
    ("source", "source", Unused::Text),
    ("codec", "codec", Unused::Text),
    ("container", "container", Unused::Text),
    ("processing", "processing", Unused::Text),
    ("chinesedubbed", "chineseDubbed", Unused::Text),
    ("specialsub", "specialSub", Unused::Text),
    ("subtitles", "subtitles", Unused::Text),
    ("releasegroup", "releaseGroup", Unused::Text),
];

impl Fields for Torrent {
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A) -> Result<(), A::Error> {
        let slot = match k {
            "torrentid" => &mut self.id,
            "scene" => &mut self.scene,
            "filecount" => &mut self.files,
            "time" => &mut self.time,
            "size" => &mut self.size,
            "snatches" => &mut self.snatches,
            "seeders" => &mut self.seeders,
            "leechers" => &mut self.leechers,
            "isfreeleech" => &mut self.free,
            "isneutralleech" => &mut self.neutral,
            "freetype" => &mut self.free_type,
            "ispersonalfreeleech" => &mut self.personal,
            "canusetoken" => &mut self.token,
            "resolution" => &mut self.resolution,
            "filename" => &mut self.file,
            _ => {
                match TORRENT_UNUSED.iter().find(|(lower, ..)| *lower == k) {
                    Some(&(_, name, kind)) => {
                        if let Some(e) = read_unused(a, name, kind)? {
                            self.unused.get_or_insert(e);
                        }
                    }
                    None => {
                        a.next_value::<IgnoredAny>()?;
                    }
                }
                return Ok(());
            }
        };
        *slot = a.next_value()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Inner, NativeRun, run_blocking};

    fn site() -> GreatPosterWall {
        GreatPosterWall::new(Kind::GreatPosterWall, "https://greatposterwall.com/".into(), |n| match n {
            "username" => "u",
            "password" => "p-fake",
            _ => "",
        })
        .expect("valid")
    }

    fn reply(status: u16, headers: &[(&str, &str)]) -> Response {
        Response {
            status,
            headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            body: b"d4:infoe".to_vec(),
        }
    }

    fn grab(session: &mut Session, answers: Vec<Response>) -> (Vec<Method>, Result<Option<Grabbed>, SearchError>) {
        let t = site();
        let link = "https://greatposterwall.com/torrents.php?action=download&id=1";
        let mut sent = Vec::new();
        let mut left = answers.into_iter();
        let out = run_blocking(NativeRun(Inner::GreatPosterWallGrab(t.grab(session, link))), |req| {
            sent.push(req.method);
            left.next().expect("an answer for every request")
        });
        (sent, out.map(|o| o.grabbed))
    }

    #[test]
    fn grabs_log_in_without_a_session_and_stop_on_what_cannot_go_on() {
        let cookie = [("set-cookie", "session=s; path=/"), ("location", "index.php")];
        let (sent, got) =
            grab(&mut Session::default(), vec![reply(302, &cookie), reply(200, &[("content-type", "x")])]);
        assert_eq!(sent, [Method::Post, Method::Get]);
        assert!(matches!(got, Ok(Some(Grabbed::File(_)))));

        let (sent, got) = grab(&mut Session::default(), vec![reply(500, &[])]);
        assert_eq!((sent, got.err()), (vec![Method::Post], Some(SearchError::Login(LoginError::Status(500)))));

        let off_site = [("location", "https://elsewhere.test/f")];
        let mut held = Session::from_cookies(vec![("session".to_string(), "s".to_string())]);
        let (sent, got) = grab(&mut held, vec![reply(302, &off_site), reply(200, &[("content-type", "x")])]);
        assert_eq!(sent, [Method::Get, Method::Get]);
        assert!(matches!(got, Ok(Some(Grabbed::File(_)))));

        let mut held = Session::from_cookies(vec![("session".to_string(), "s".to_string())]);
        let (sent, got) = grab(&mut held, vec![reply(302, &[])]);
        assert_eq!((sent, got.err()), (vec![Method::Get], Some(SearchError::Status(302))));
    }

    #[test]
    fn a_null_answer_is_no_object() {
        let resp = reply(200, &[("content-type", "application/json")]);
        let null = Response { body: b"null".to_vec(), ..resp };
        let got = read(&site(), "https://greatposterwall.com/ajax.php", &null, &[], false);
        assert!(matches!(got, Err(SearchError::Response(m)) if m.contains("it is not an object")));
    }
}
