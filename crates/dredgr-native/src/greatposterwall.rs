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

use crate::shared::is_redirect;
use crate::shared::on_site;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::date::{Clock, FixedZone, Timestamp};
use dredgr_engine::login::{LoginError, Session};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases, tags};
use dredgr_engine::search::{Grabbed, Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};
use serde::de::{IgnoredAny, MapAccess};

use crate::gazelle::{Body, Fed, FileGrab, Reading, TokenUse, read_answer};
use crate::newton::{Fields, Item, ListOf, Newton, Unused, read_unused};
use crate::{Setting, Spec, Tracker, TrackerRun, push_pair, term};
use dredgr_engine::search::Run;

/// When a freeleech token is spent (Prowlarr's `GazelleFreeleechTokenAction`).
pub(crate) const TOKENS: &[(&str, &str)] = &[("0", "Never"), ("1", "Preferred"), ("2", "Required")];

const SETTINGS: &[Setting] = &[
    Setting::text("username", "Username", "Site Username", false).redacted(),
    Setting::password("password", "Password", "Site Password", false),
    Setting::password(
        "cookie",
        "Cookie",
        "Use the Cookie field only if 2FA is enabled for your account, leave it empty otherwise.",
        false,
    ),
    Setting::FREELEECH_TOKEN,
    Setting::checkbox("freeleechOnly", "Freeleech Only", "Search freeleech torrents only"),
];

pub const SPEC: Spec = Spec {
    id: "greatposterwall",
    name: "GreatPosterWall",
    implementation: "GreatPosterWall",
    description: "GreatPosterWall (GPW) is a CHINESE Private site for MOVIES",
    links: &["https://greatposterwall.com/"],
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
    ..Spec::DEFAULT
};

/// What the caps offer (the site takes no page size).
const PAGE: u32 = 100;

/// The releases an RSS fetch keeps, newest first (Prowlarr's `CleanupReleases`, observed
/// `paging`).
const RSS_KEEP: usize = 50;

/// China's time, the site's dates' zone (Prowlarr adds eight hours).
const CHINA: FixedZone = FixedZone(8 * 3600);

/// What Prowlarr says when the search is redirected to the login page (the user's cookie or
/// credentials no longer work).
const LOGIN_PAGE: &str = "We are being redirected to the login page. Most likely your session expired or was killed. Recheck your cookie or credentials and try testing the indexer.";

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
    pub(crate) fn spec(self) -> &'static Spec {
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
        let tokens = TokenUse::read(get("useFreeleechToken"));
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

    /// Whether a grab the site turns away to its login page logs in and asks again:
    /// never with a `cookie` setting, which no login renews.
    fn logs_in_for_grabs(&self) -> bool {
        self.cookie.is_none()
    }
}

impl Tracker for GreatPosterWall {
    caps_and_base!();
    fn search<'a>(&'a self, session: &'a mut Session, query: &'a Query, clock: Clock<'a>) -> TrackerRun<'a> {
        let url = self.search_url(query);
        let state = match &url {
            None => State::Finished,
            Some(_) if self.cookie.is_none() && session.is_empty() => State::LoginDue,
            Some(_) => State::Search,
        };
        TrackerRun::login(SearchRun {
            t: self,
            session,
            url,
            state,
            logged_in: false,
            result: None,
            categories: query.categories.clone(),
            rss: is_rss(query),
            clock,
        })
    }

    fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> Option<TrackerRun<'a>> {
        let login = if self.logs_in_for_grabs() && session.is_empty() { GrabLogin::Due } else { GrabLogin::None };
        Some(TrackerRun::login(GrabRun {
            t: self,
            session,
            link: link.to_string(),
            file: FileGrab::new(link.to_string(), self.tokens == TokenUse::Preferred),
            login,
            logged_in: false,
            waiting: false,
            result: None,
        }))
    }
    fn derived_secrets(&self) -> Vec<&str> {
        let mut s = Vec::new();
        s.extend(self.cookie.as_deref());
        s.extend(self.cookie_values.iter().map(String::as_str));
        s
    }
}

/// Whether a search is an RSS fetch (cut to 50): no term and no id.
fn is_rss(q: &Query) -> bool {
    let blank = |v: &Option<String>| v.as_deref().is_none_or(|v| v.trim().is_empty());
    let ids = [&q.imdbid, &q.tvdbid, &q.tmdbid, &q.rid, &q.tvmazeid, &q.traktid, &q.doubanid];
    blank(&q.q) && blank(&q.season) && blank(&q.ep) && ids.iter().all(|v| blank(v))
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

impl Run for SearchRun<'_> {
    fn step(&mut self) -> Step {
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

    fn feed(&mut self, resp: Response) {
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

    fn login_due(&self) -> bool {
        self.state == State::LoginDue
    }

    fn logging_in(&self) -> bool {
        matches!(self.state, State::LoginDue | State::LoginWait)
    }

    fn adopt_session(&mut self, session: Session) {
        assert_eq!(self.state, State::LoginDue, "GreatPosterWall: adopt_session without a login due");
        *self.session = session;
        self.logged_in = true;
        self.state = State::Search;
    }

    fn session(&self) -> &Session {
        self.session
    }

    fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

impl SearchRun<'_> {
    fn finish(&mut self, r: Result<Outcome, SearchError>) {
        self.result = Some(r);
        self.state = State::Finished;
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

/// A search's answer read: Prowlarr's checks, then its rows newest first; `results` must be a
/// list whatever the `status` (`GreatPosterWallResponse`'s integer page numbers, observed
/// `results-*`). A group without torrents fails ([`group_info`]).
fn read(t: &GreatPosterWall, url: &str, resp: &Response, requested: &[u32], rss: bool) -> Result<Outcome, SearchError> {
    if resp.status != 200 {
        return Err(refused(url, resp));
    }
    let check = |b: &Body<Group>| {
        b.current_page.clone().int32("currentPage").and(b.pages.clone().int32("pages"))?;
        match b.results {
            ListOf::Items(_) => Ok(()),
            _ => Err("`response.results` is not a list".to_string()),
        }
    };
    let how = Reading { name: "GreatPosterWall", check, keep: if rss { RSS_KEEP } else { usize::MAX } };
    read_answer(
        &how,
        resp,
        |g, ts| group_info(t, g, ts),
        |info, r| r.map_or(Ok(None), |r| torrent(t, info, r, requested)),
    )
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
    file: FileGrab,
    login: GrabLogin,
    /// A login ran (or was adopted) in this grab: the next turn-away is followed and fails.
    logged_in: bool,
    waiting: bool,
    result: Option<Result<Grabbed, SearchError>>,
}

impl Run for GrabRun<'_> {
    fn step(&mut self) -> Step {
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
                if on_site(&self.t.base, &self.file.url)
                    && let Some(c) = self.t.cookie_header(self.session)
                {
                    headers.push(("Cookie".to_string(), c));
                }
                Step::Request(Request { method: Method::Get, url: self.file.url.clone(), headers, body: None })
            }
            Some(Ok(g)) => Step::Done(Ok(Outcome { releases: Releases::default(), grabbed: Some(g), unread: None })),
            Some(Err(e)) => Step::Done(Err(e)),
        }
    }

    fn feed(&mut self, resp: Response) {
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
        let t = self.t;
        let logs_in = !self.logged_in && t.logs_in_for_grabs();
        match self.file.feed(resp, |to| logs_in && on_site(&t.base, to) && is_login_page(to)) {
            Fed::Ask => {}
            Fed::Done(r) => self.result = Some(r),
            Fed::SessionEnded => {
                // The session ended: log in once and ask for the link again (the token page's
                // retry kept).
                self.session.clear();
                self.login = GrabLogin::Due;
                self.file.restart(&self.link);
            }
        }
    }

    fn login_due(&self) -> bool {
        self.login == GrabLogin::Due
    }

    fn logging_in(&self) -> bool {
        self.login != GrabLogin::None
    }

    /// The session another run's login made (logins shared): the link asked with it.
    fn adopt_session(&mut self, session: Session) {
        assert_eq!(self.login, GrabLogin::Due, "{}: adopt_session without a login due", self.t.spec().name);
        *self.session = session;
        self.login = GrabLogin::None;
        self.logged_in = true;
    }

    fn session(&self) -> &Session {
        self.session
    }

    fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// Whether `url` is the site's login page (`login.php`, any case; a search's redirect there is
/// [`LOGIN_PAGE`]).
fn is_login_page(url: &str) -> bool {
    url.to_ascii_lowercase().contains("/login.php")
}

impl crate::gazelle::Group for Group {
    type Torrent = Torrent;
    fn take_torrents(&mut self) -> ListOf<Torrent> {
        std::mem::take(&mut self.torrents)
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
    use crate::{NativeRun, run_blocking};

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
        let out =
            run_blocking(NativeRun(Box::new(Tracker::grab(&t, session, link).expect("a grab of its own"))), |req| {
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
