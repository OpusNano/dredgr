//! LostFilm (`www.lostfilm.tv`, and mirrors such as `lostfilm.today` and `lostfilm.uno` where
//! it is blocked), a semi-private Russian site of TV series voiced in Russian: HTML pages and a
//! small JSON endpoint (`ajaxik.php`), an account needed for the files. Prowlarr never had it;
//! Jackett 0.25.103's `LostFilm.cs` (read as data, the custom-code rule) is the reference it is
//! checked against in the mock: golden `jackett-0.25.103/native/lostfilm.json`
//! (`cargo xt compare jackett lostfilm`), replayed by `compare_jackett::replay`. The pages'
//! shape is the one Jackett's selectors read; nothing here was read from the site itself.
//!
//! - Login: `POST <base>ajaxik.php`, form `act=users&type=login&mail=..&pass=..&rem=1`, no
//!   cookies; the site's JSON says `"success": true` and sets the session's cookies, or gives
//!   an `error` code: 3 a wrong e-mail or password, 1, 2 and 4 a captcha it wants (shown after
//!   failed logins) or a wrong answer to it. The username is the account's e-mail.
//! - Captcha: the login page (`GET <base>login`) and its `img#captcha_pictcha` image, fetched
//!   with the login's cookies and kept in the session for the user to answer (dredgr's captcha
//!   API, as for a definition's login); the next login adds `need_captcha=1&captcha=<answer>`
//!   and sends the cookies the page and image set (EXPLAINED `lostfilm-captcha-cookies`). A page showing the guests' login
//!   link (`href="/login"`), a redirect to `login`, or `v_search.php` answering `log in first`
//!   logs in once more and asks again, once per search.
//! - Newest: `GET <base>new`, each `div.row`'s first link an episode's page.
//! - A term: the series asked of `POST <base>ajaxik.php` (`act=common&type=search&val=..`),
//!   its words dropped from the end until the site finds a series (`data.series[]`, each a
//!   `title_orig` and a `link`); of several, those whose English name holds the most of the
//!   dropped words; the words still left must be in an episode's title. A season and episode
//!   asked read that episode's page (`<series>/season_<s>/episode_<e>`); otherwise the series'
//!   page (`<series>/season_<s>`, or `<series>/seasons`): each season block's whole-season
//!   release (`div.movie-details-block > div.external-btn`) when nothing narrower is asked and
//!   it is out, else its episodes (`table.movie-parts-list` rows), an episode asked without a
//!   season matched in every season (EXPLAINED `lostfilm-episode-no-season`), an ongoing
//!   season's episodes when its whole-season release is not out yet (EXPLAINED
//!   `lostfilm-season-episodes`).
//! - Each episode or season: its button's `PlayEpisode('<series><sss><eee>')` code asked of
//!   `GET <base>v_search.php?c=..&s=..&e=..` (`e=999` a whole season), whose `meta` refresh
//!   leads to the page of its files: one release per `div.inner-box--item`, in each quality.
//!   A page saying the content is blocked in Russia has none. Titles as Jackett writes them,
//!   from the English name: `Prison Break - S5E9 - Ogygia - rus 1080p WEBDL (LostFilm)`,
//!   `Breaking Bad - S5 - rus SD (LostFilm)`. Dates: the episode's (`dd.MM.yyyy`, or
//!   `09 марта 2012 г.`, or a year) at midnight in Moscow (EXPLAINED `lostfilm-moscow-date`),
//!   else the search's time. No seeders or peers (EXPLAINED `lostfilm-made-up`); downloads
//!   free and the site's seeding rule (ratio 1 or 48 hours), Jackett's.
//! - Bounded: at most [`MAX_SERIES`] series and [`MAX_CHAINS`] episodes or seasons a search,
//!   each costing two or three requests (EXPLAINED `lostfilm-bounded`).
//! - Failures: the newest page (EXPLAINED `lostfilm-new-failing`) or the series search
//!   answered other than 2xx, or the search answered without its `data`, fail the search; a
//!   series, episode or file page failing leaves its releases out of the others
//!   (`rows-left-out`).
//! - Grab: the file's link as the page gives it (an address of the site's file host).

use std::collections::VecDeque;
use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id, wanted};
use dredgr_engine::css::Selector;
use dredgr_engine::date::{Clock, Timestamp, days_from_civil};
use dredgr_engine::definition::Privacy;
use dredgr_engine::html::{DOCUMENT, Document, NodeId};
use dredgr_engine::login::{CaptchaImage, LoginError, PendingLogin, Session};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases, parse_size, resolve_url};
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError, Step};

use crate::{Rows, Setting, SettingKind, Spec, push_pair, term};

const SETTINGS: &[Setting] = &[
    Setting {
        name: "username",
        label: "E-mail",
        kind: SettingKind::Text,
        help: "The e-mail address the account logs in with",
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
];

pub const SPEC: Spec = Spec {
    id: "lostfilm",
    name: "LostFilm.tv",
    implementation: "LostFilm",
    description: "Unique portal about foreign series",
    language: "ru-RU",
    links: &[
        "https://www.lostfilm.tv/",
        "https://www.lostfilmtv5.site/",
        "https://www.lostfilmtv2.site/",
        "https://www.lostfilmtv3.site/",
        "https://www.lostfilm.today/",
        "https://www.lostfilm.download/",
        "https://www.lostfilm.run/",
        "https://lostfilm.site/",
        "https://www.lostfilm.life/",
        "https://www.lostfilm.uno/",
        "https://www.lostfilm.tw/",
    ],
    legacy: &["https://lostfilm.tw/", "https://www.lostfilm.win/", "https://www.lostfilmtv.site/"],
    privacy: Privacy::SemiPrivate,
    settings: SETTINGS,
    compared_with: "0.25.103",
    declared: &[
        "native-add-empty",
        "rows-left-out",
        "lostfilm-made-up",
        "lostfilm-moscow-date",
        "lostfilm-season-episodes",
        "lostfilm-episode-no-season",
        "lostfilm-bounded",
        "lostfilm-new-failing",
    ],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Least time between two requests to the site. Jackett keeps none and no limit of the site's
/// is known; a short gap keeps a search of a few dozen requests within the apps' patience
/// while staying gentle.
pub const SPACING: Duration = Duration::from_millis(250);

/// Series followed at most for one term (the site's search is loose: a short term finds many).
pub const MAX_SERIES: usize = 5;

/// Episodes or seasons read at most for one search, each two or three requests: about 60
/// requests at [`SPACING`], answered within the apps' timeouts.
pub const MAX_CHAINS: usize = 20;

/// Redirects followed for one page.
const MAX_REDIRECTS: u32 = 3;

/// What the caps offer.
const PAGE: u32 = 100;

/// The site's one category: TV.
const TV: u32 = 5000;

/// Moscow's offset from UTC (no daylight saving time since 2014), in seconds.
const MOSCOW: i64 = 3 * 3600;

/// The guests' login link: a page holding it was served without a session.
const LOGGED_OUT: &str = "href=\"/login\"";

/// `v_search.php`'s answer without a session.
const LOG_IN_FIRST: &str = "log in first";

/// A files page without files saying why: the content is blocked in Russia.
const GEO_BLOCKED: &str = "Контент недоступен на территории Российской Федерации";

/// The login's refusal when the site wants a captcha (its `error` 1, 2 or 4) and its login
/// page shows none dredgr can read.
pub const CAPTCHA: &str = "The site asks for a captcha after failed logins, but its login page shows none: log in once on the site in a browser, then save the indexer again";

/// The login's refusal for its `error` 3.
pub const WRONG: &str = "E-mail or password is incorrect";

#[derive(Debug)]
pub struct LostFilm {
    pub(crate) base: String,
    username: String,
    password: String,
    pub(crate) caps: Caps,
}

impl LostFilm {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> Result<LostFilm, String> {
        let username = get("username").trim().to_string();
        if !username.is_empty() && !username.contains('@') {
            return Err(format!("{}: the username is the account's e-mail address", SPEC.name));
        }
        let mappings = vec![Mapping {
            tracker: "1".to_string(),
            standard: TV,
            custom: Some(custom_id("1")),
            desc: Some("TV".to_string()),
            default: false,
        }];
        let caps = Caps {
            limits: Some((PAGE, PAGE)),
            search: Mode { params: vec!["q"] },
            tv: Mode { params: vec!["q", "season", "ep"] },
            movie: Mode { params: vec!["q"] },
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        Ok(LostFilm { base, username, password: get("password").to_string(), caps })
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        let mut s = vec![self.username.as_str(), self.password.as_str()];
        s.retain(|x| !x.trim().is_empty());
        s
    }

    /// What `q` asks; none when the site is not asked (a mode, parameter or category the caps
    /// lack).
    fn plan(&self, q: &Query) -> Option<Plan> {
        if self.caps.answers_empty(q) || !wanted(&[TV, custom_id("1")], &q.categories) {
            return None;
        }
        let words: Vec<String> =
            term::sanitized(q.q.as_deref().unwrap_or("")).split_whitespace().map(str::to_string).collect();
        let number = |v: &Option<String>| v.as_deref().and_then(|s| s.trim().parse::<u32>().ok()).filter(|&n| n > 0);
        Some(Plan { words, season: number(&q.season), episode: number(&q.ep) })
    }

    pub(crate) fn search<'a>(&'a self, session: &'a mut Session, query: &Query, clock: Clock<'a>) -> SearchRun<'a> {
        let plan = self.plan(query);
        let mut queue = VecDeque::new();
        let mut state = State::Next;
        match &plan {
            None => state = State::Finished,
            Some(p) if p.words.is_empty() => queue.push_back(Ask::New),
            Some(p) => queue.push_back(Ask::Search { words: p.words.len() }),
        }
        if state == State::Next && session.is_empty() {
            state = State::LoginDue;
        }
        SearchRun {
            t: self,
            session,
            plan: plan.unwrap_or_default(),
            queue,
            current: None,
            url: String::new(),
            hops: 0,
            chains: 0,
            state,
            logged_in: false,
            login: Session::new(),
            page: None,
            challenge_only: false,
            releases: Releases::default(),
            tally: Rows::default(),
            result: None,
            clock,
        }
    }

    /// Fetch the login page and the captcha it shows now, kept in `session` for the next login
    /// to answer, in place of any kept before; the session's cookies are left as they were. The
    /// run ends with nothing found, or fails when the page or image cannot be had. A page without
    /// a captcha is kept all the same: the next login sends its cookies.
    pub(crate) fn captcha<'a>(&'a self, session: &'a mut Session, clock: Clock<'a>) -> SearchRun<'a> {
        let mut run = self.search(session, &Query::default(), clock);
        run.queue.clear();
        run.state = State::PageDue;
        run.challenge_only = true;
        run
    }

    /// The login: with the answer to the captcha the last login met, when one was given
    /// (`&need_captcha=1&captcha=..` after the other fields, observed: Jackett's recording of
    /// `captcha-answered`), and the cookies its page and image came with, which Jackett does not
    /// send (EXPLAINED `lostfilm-captcha-cookies`).
    fn login_request(&self, captcha: Option<&str>, cookies: Option<String>) -> Request {
        let mut body = String::new();
        for (k, v) in [
            ("act", "users"),
            ("type", "login"),
            ("mail", self.username.as_str()),
            ("pass", self.password.as_str()),
            ("rem", "1"),
        ] {
            push_pair(&mut body, k, v);
        }
        if let Some(answer) = captcha {
            push_pair(&mut body, "need_captcha", "1");
            push_pair(&mut body, "captcha", answer);
        }
        let mut headers = vec![form(), ("Referer".to_string(), self.login_page())];
        headers.extend(cookies.map(|c| ("Cookie".to_string(), c)));
        Request { method: Method::Post, url: self.ajax(), headers, body: Some(body) }
    }

    fn login_page(&self) -> String {
        format!("{}login", self.base)
    }

    fn ajax(&self) -> String {
        format!("{}ajaxik.php", self.base)
    }

    /// The site's address for a path the site gives (`/series/X`, `series/X`).
    fn at(&self, path: &str) -> String {
        format!("{}{}", self.base, path.trim().trim_start_matches('/'))
    }
}

fn form() -> (String, String) {
    ("Content-Type".to_string(), "application/x-www-form-urlencoded".to_string())
}

/// A search's question: the term's words, the season and episode asked.
#[derive(Debug, Default)]
struct Plan {
    words: Vec<String>,
    season: Option<u32>,
    episode: Option<u32>,
}

/// An episode's or season's code on the site: the series' id, the season and the episode
/// without their leading zeros (`""` for season 0, `999` for a whole season).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Code {
    series: String,
    season: String,
    episode: String,
}

/// A page or request still to be asked, and what its answer is read for.
#[derive(Clone, Debug)]
enum Ask {
    New,
    /// The series search with the term's first `words` words.
    Search {
        words: usize,
    },
    /// A series' page, read for the episodes or seasons whose titles hold `phrase`'s words.
    Series {
        url: String,
        phrase: Vec<String>,
    },
    /// An episode's page, read for its code and date.
    Episode {
        url: String,
    },
    /// The code asked of `v_search.php`, for the address of its files page.
    Files {
        code: Code,
        details: String,
        published: Option<Timestamp>,
    },
    /// The files page.
    List {
        url: String,
        code: Code,
        details: String,
        published: Option<Timestamp>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    LoginDue,
    LoginWait,
    /// The login page is to be fetched, for the captcha the site wants.
    PageDue,
    PageWait,
    /// The captcha's image is to be fetched ([`SearchRun::page`] says where).
    ImageDue,
    ImageWait,
    Next,
    Wait,
    Finished,
}

/// A LostFilm search in progress.
pub struct SearchRun<'a> {
    t: &'a LostFilm,
    session: &'a mut Session,
    plan: Plan,
    queue: VecDeque<Ask>,
    /// What the request out now asks.
    current: Option<Ask>,
    /// The address asked now (a redirect's target once followed).
    url: String,
    hops: u32,
    /// Episodes and seasons queued so far ([`MAX_CHAINS`]).
    chains: usize,
    state: State,
    /// A login ran (or was adopted) in this search: a logged-out page is not logged in for again.
    logged_in: bool,
    login: Session,
    /// The login page fetched for its captcha: its address, bytes, `Content-Type` and the
    /// image's address.
    page: Option<(String, Vec<u8>, Option<String>, String)>,
    /// Only the login page and its captcha are fetched ([`LostFilm::captcha`]).
    challenge_only: bool,
    releases: Releases,
    tally: Rows,
    result: Option<Result<Outcome, SearchError>>,
    clock: Clock<'a>,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::LoginDue => {
                self.state = State::LoginWait;
                // A kept captcha is sent with its answer and its page's cookies; one without an
                // answer is dropped and the login starts afresh, so that it meets the captcha
                // again (a new image kept) or, when the site no longer wants one, logs in.
                let pending = self.session.take_pending().filter(|p| p.captcha().is_none() || p.answer().is_some());
                self.login = Session::from_cookies(pending.as_ref().map(|p| p.cookies().to_vec()).unwrap_or_default());
                Step::Request(
                    self.t.login_request(pending.as_ref().and_then(PendingLogin::answer), self.login.header()),
                )
            }
            State::PageDue => {
                self.state = State::PageWait;
                let headers = self.login.header().map(|c| ("Cookie".to_string(), c)).into_iter().collect();
                Step::Request(Request { method: Method::Get, url: self.t.login_page(), headers, body: None })
            }
            State::ImageDue => {
                self.state = State::ImageWait;
                let (page, .., image) = self.page.as_ref().expect("the login page");
                let mut headers = vec![("Referer".to_string(), page.clone())];
                headers.extend(self.login.header().map(|c| ("Cookie".to_string(), c)));
                Step::Request(Request { method: Method::Get, url: image.clone(), headers, body: None })
            }
            State::Next => {
                if self.current.is_none() {
                    let Some(ask) = self.queue.pop_front() else {
                        self.end();
                        return self.step();
                    };
                    self.url = self.url_of(&ask);
                    self.hops = 0;
                    self.current = Some(ask);
                }
                self.state = State::Wait;
                Step::Request(self.request())
            }
            State::Finished => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::Wait | State::LoginWait | State::PageWait | State::ImageWait => {
                panic!("LostFilm: stepped while an answer is owed")
            }
        }
    }

    fn url_of(&self, ask: &Ask) -> String {
        match ask {
            Ask::New => format!("{}new", self.t.base),
            Ask::Search { .. } => self.t.ajax(),
            Ask::Series { url, .. } | Ask::Episode { url } | Ask::List { url, .. } => url.clone(),
            Ask::Files { code, .. } => {
                let mut url = format!("{}v_search.php?", self.t.base);
                push_pair(&mut url, "c", &code.series);
                push_pair(&mut url, "s", &code.season);
                push_pair(&mut url, "e", &code.episode);
                url
            }
        }
    }

    /// The request for the current ask, with the session's cookies.
    fn request(&self) -> Request {
        let mut headers = Vec::new();
        headers.extend(self.session.header().map(|c| ("Cookie".to_string(), c)));
        if let (Some(Ask::Search { words }), 0) = (&self.current, self.hops) {
            let mut body = String::new();
            for (k, v) in [("act", "common"), ("type", "search"), ("val", &self.plan.words[..*words].join(" "))] {
                push_pair(&mut body, k, v);
            }
            headers.push(form());
            return Request { method: Method::Post, url: self.url.clone(), headers, body: Some(body) };
        }
        Request { method: Method::Get, url: self.url.clone(), headers, body: None }
    }

    pub fn feed(&mut self, resp: Response) {
        match self.state {
            State::LoginWait => self.feed_login(resp),
            State::PageWait => self.feed_page(resp),
            State::ImageWait => self.feed_image(resp),
            State::Wait => {
                self.state = State::Next;
                let ask = self.current.clone().expect("an ask is out");
                if (300..=399).contains(&resp.status) {
                    let to = resp
                        .header("location")
                        .map(str::trim)
                        .filter(|l| !l.is_empty())
                        .map(|l| resolve_url(&self.url, l));
                    match to {
                        Some(to) if path_is_login(&to) => return self.logged_out(ask),
                        Some(to) if self.hops < MAX_REDIRECTS => {
                            self.hops += 1;
                            self.url = to;
                            return;
                        }
                        _ => return self.failed_ask(&ask, SearchError::Status(resp.status)),
                    }
                }
                self.current = None;
                if !(200..=299).contains(&resp.status) {
                    return self.failed_ask(&ask, SearchError::Status(resp.status));
                }
                let body = String::from_utf8_lossy(&resp.body);
                let guest = match ask {
                    Ask::New | Ask::Series { .. } | Ask::Episode { .. } => body.contains(LOGGED_OUT),
                    Ask::Files { .. } => body.trim() == LOG_IN_FIRST || body.contains(LOGGED_OUT),
                    Ask::Search { .. } | Ask::List { .. } => false,
                };
                if guest && !self.logged_in {
                    return self.logged_out(ask);
                }
                let read = self.read(ask.clone(), &body);
                if let Err(e) = read {
                    self.failed_ask(&ask, e);
                }
            }
            _ => panic!("LostFilm: an answer nobody asked for"),
        }
    }

    fn feed_login(&mut self, resp: Response) {
        self.login.absorb(&resp.headers);
        if !(200..=299).contains(&resp.status) {
            return self.finish(Err(SearchError::Login(LoginError::Status(resp.status))));
        }
        let answer: serde_json::Value = serde_json::from_slice(&resp.body).unwrap_or_default();
        if answer.get("success").and_then(serde_json::Value::as_bool) == Some(true) {
            *self.session = std::mem::take(&mut self.login);
            self.logged_in = true;
            self.state = State::Next;
            return;
        }
        let why = match answer.get("error").and_then(serde_json::Value::as_i64) {
            // A captcha wanted, or the answer sent was wrong: the login page's captcha is
            // fetched for the user to answer.
            Some(1 | 2 | 4) => {
                self.state = State::PageDue;
                return;
            }
            Some(3) => WRONG.to_string(),
            _ => {
                let text = String::from_utf8_lossy(&resp.body);
                let text = text.trim();
                if text.is_empty() {
                    "The site answered the login with nothing".to_string()
                } else {
                    format!("The site refused the login: {}", text.chars().take(200).collect::<String>())
                }
            }
        };
        self.finish(Err(SearchError::Login(LoginError::Rejected(why))))
    }

    /// The login page, for its captcha (`img#captcha_pictcha`, as Jackett's `LostFilm.cs` reads
    /// it). **Probe**: a redirect or another status than 2xx is not followed; it fails the
    /// login.
    fn feed_page(&mut self, resp: Response) {
        self.login.absorb(&resp.headers);
        if !(200..=299).contains(&resp.status) {
            return self.captcha_failed(resp.status, "the login page");
        }
        let url = self.t.login_page();
        let text = String::from_utf8_lossy(&resp.body);
        let doc = Document::parse(&text);
        let src = selectors()
            .captcha
            .select_first(&doc, DOCUMENT)
            .and_then(|n| doc.attr(n, "src"))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| resolve_url(&url, s));
        let content_type = resp.header("content-type").map(str::to_string);
        match src {
            Some(image) => {
                self.page = Some((url, resp.body, content_type, image));
                self.state = State::ImageDue;
            }
            None if self.challenge_only => {
                self.session.keep_pending(PendingLogin::new(
                    url,
                    resp.body,
                    content_type,
                    self.login.cookies().to_vec(),
                    None,
                ));
                self.finish(Ok(Outcome::default()));
            }
            None => self.finish(Err(SearchError::Login(LoginError::Rejected(CAPTCHA.to_string())))),
        }
    }

    /// The captcha's image: kept with its page and every cookie so far (the image's own among
    /// them) in the session, for the user to answer and the next login to send.
    fn feed_image(&mut self, resp: Response) {
        self.login.absorb(&resp.headers);
        if !(200..=299).contains(&resp.status) {
            return self.captcha_failed(resp.status, "the captcha's image");
        }
        let (url, body, content_type, _) = self.page.take().expect("the login page");
        let image =
            CaptchaImage { content_type: resp.header("content-type").unwrap_or("").to_string(), data: resp.body };
        self.session.keep_pending(PendingLogin::new(
            url,
            body,
            content_type,
            self.login.cookies().to_vec(),
            Some(image),
        ));
        self.finish(if self.challenge_only {
            Ok(Outcome::default())
        } else {
            Err(SearchError::Login(LoginError::Captcha))
        });
    }

    /// The login page or its image answered `status`: the captcha cannot be shown.
    fn captcha_failed(&mut self, status: u16, what: &str) {
        let e = if self.challenge_only {
            SearchError::Status(status)
        } else {
            SearchError::Login(LoginError::Rejected(format!("{CAPTCHA} ({what} answered HTTP {status})")))
        };
        self.finish(Err(e));
    }

    /// The session is gone: logged in and the ask asked again, once a search; after that the
    /// ask fails.
    fn logged_out(&mut self, ask: Ask) {
        self.current = None;
        if self.logged_in {
            return self.failed_ask(&ask, SearchError::LoggedOut(200));
        }
        self.session.clear();
        self.queue.push_front(ask);
        self.state = State::LoginDue;
    }

    /// An ask that failed: the search's own pages fail the search, an episode's or season's
    /// leave its releases out.
    fn failed_ask(&mut self, ask: &Ask, e: SearchError) {
        self.current = None;
        self.state = State::Next;
        let e = match (ask, e) {
            (Ask::New | Ask::Search { .. }, e) => return self.finish(Err(e)),
            (_, SearchError::Status(s)) => SearchError::Row(format!("the site answered {} with HTTP {s}", self.url)),
            (_, SearchError::LoggedOut(_)) => {
                SearchError::Row(format!("{} asked for a login again after one", self.url))
            }
            (_, e) => e,
        };
        if let Err(e) = self.tally.count::<()>(Err(e)) {
            self.finish(Err(e));
        }
    }

    fn read(&mut self, ask: Ask, body: &str) -> Result<(), SearchError> {
        match ask {
            Ask::New => {
                let doc = Document::parse(body);
                let sel = selectors();
                for row in sel.new_rows.select_all(&doc, DOCUMENT) {
                    let Some(href) = sel
                        .link
                        .select_first(&doc, row)
                        .and_then(|a| doc.attr(a, "href"))
                        .filter(|h| !h.trim().is_empty())
                    else {
                        continue;
                    };
                    let url = self.t.at(href);
                    self.chain(Ask::Episode { url });
                }
                Ok(())
            }
            Ask::Search { words } => {
                let series = match found(body)? {
                    Some(s) => s,
                    None if words > 1 => {
                        self.queue.push_front(Ask::Search { words: words - 1 });
                        return Ok(());
                    }
                    None => return Ok(()),
                };
                let (series, phrase) = narrowed(series, &self.plan.words[words..]);
                for (_, link) in series.into_iter().take(MAX_SERIES) {
                    let at = self.t.at(link.trim_end_matches('/'));
                    match (self.plan.season, self.plan.episode) {
                        (Some(s), Some(e)) => self.chain(Ask::Episode { url: format!("{at}/season_{s}/episode_{e}") }),
                        (Some(s), None) => self
                            .queue
                            .push_back(Ask::Series { url: format!("{at}/season_{s}"), phrase: phrase.clone() }),
                        (None, _) => {
                            self.queue.push_back(Ask::Series { url: format!("{at}/seasons"), phrase: phrase.clone() })
                        }
                    }
                }
                Ok(())
            }
            Ask::Series { url, phrase } => {
                let doc = Document::parse(body);
                for found in series_page(self.t, &doc, &url, &phrase, self.plan.season, self.plan.episode) {
                    self.chain(found);
                }
                Ok(())
            }
            Ask::Episode { url } => {
                let doc = Document::parse(body);
                if let Some(code) = episode_code(&doc) {
                    let published = episode_date(&doc);
                    self.queue.push_front(Ask::Files { code, details: url, published });
                }
                Ok(())
            }
            Ask::Files { code, details, published } => {
                let doc = Document::parse(body);
                let target = selectors()
                    .meta
                    .select_first(&doc, DOCUMENT)
                    .and_then(|m| doc.attr(m, "content"))
                    .and_then(refresh_target);
                let Some(target) = target else {
                    return Err(SearchError::Row(format!("{} leads to no page of files", self.url)));
                };
                let url = resolve_url(&self.url, target);
                self.queue.push_front(Ask::List { url, code, details, published });
                Ok(())
            }
            Ask::List { url, code, details, published } => {
                let doc = Document::parse(body);
                let published = published.unwrap_or(self.clock.now);
                let read = files_page(&doc, &url, &code, &details, published);
                if let Some(found) = self.tally.count(read)? {
                    for r in &found {
                        self.releases.push(r);
                    }
                }
                Ok(())
            }
        }
    }

    /// An episode or season queued, while the search's bound allows.
    fn chain(&mut self, ask: Ask) {
        if self.chains < MAX_CHAINS {
            self.chains += 1;
            self.queue.push_back(ask);
        }
    }

    fn end(&mut self) {
        let mut releases = std::mem::take(&mut self.releases);
        releases.dedup_by_guid();
        let tally = std::mem::take(&mut self.tally);
        self.finish(tally.end(releases));
    }

    fn finish(&mut self, r: Result<Outcome, SearchError>) {
        self.current = None;
        self.result = Some(r);
        self.state = State::Finished;
    }

    pub fn login_due(&self) -> bool {
        self.state == State::LoginDue
    }

    pub fn logging_in(&self) -> bool {
        !self.challenge_only
            && matches!(
                self.state,
                State::LoginDue
                    | State::LoginWait
                    | State::PageDue
                    | State::PageWait
                    | State::ImageDue
                    | State::ImageWait
            )
    }

    pub fn adopt_session(&mut self, session: Session) {
        assert_eq!(self.state, State::LoginDue, "LostFilm: adopt_session without a login due");
        *self.session = session;
        self.logged_in = true;
        self.state = State::Next;
    }

    pub fn session(&self) -> &Session {
        self.session
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// Whether an address is the site's login page.
fn path_is_login(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or("");
    path.trim_end_matches('/').rsplit('/').next() == Some("login")
}

struct Selectors {
    new_rows: Selector,
    link: Selector,
    blocks: Selector,
    pack: Selector,
    pack_season: Selector,
    episodes: Selector,
    episode_title: Selector,
    episode_button: Selector,
    delta: Selector,
    small: Selector,
    span: Selector,
    button: Selector,
    pane: Selector,
    meta: Selector,
    items: Selector,
    subtitle: Selector,
    text: Selector,
    desc: Selector,
    file: Selector,
    p: Selector,
    captcha: Selector,
}

fn selectors() -> &'static Selectors {
    static S: std::sync::OnceLock<Selectors> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let s = |t: &str| Selector::new(t).expect("LostFilm's selectors compile");
        Selectors {
            new_rows: s("div.row"),
            link: s("a"),
            blocks: s("div.serie-block"),
            pack: s("div.movie-details-block > div.external-btn"),
            pack_season: s("div.movie-details-block > div.haveseen-btn"),
            episodes: s("table.movie-parts-list > tbody > tr"),
            episode_title: s("td.gamma > div"),
            episode_button: s("td.zeta > div.external-btn"),
            delta: s("td.delta"),
            small: s("span.small-text"),
            span: s("span"),
            button: s("div.external-btn"),
            pane: s("div.title-block > div.details-pane > div.left-box"),
            meta: s("meta"),
            items: s("div.inner-box--item"),
            subtitle: s("div.inner-box--subtitle"),
            text: s("div.inner-box--text"),
            desc: s("div.inner-box--desc"),
            file: s("div.inner-box--link > a"),
            p: s("p"),
            captcha: s("img#captcha_pictcha"),
        }
    })
}

fn has_class(doc: &Document, n: NodeId, class: &str) -> bool {
    doc.attr(n, "class").is_some_and(|c| c.split_ascii_whitespace().any(|x| x == class))
}

/// The series of a search's answer, (English name, link) each; none when the site found none.
/// An answer that is no JSON object, or has no `data`, is the site's failure.
fn found(body: &str) -> Result<Option<Vec<(String, String)>>, SearchError> {
    let answer: serde_json::Value = serde_json::from_str(body.trim())
        .map_err(|_| SearchError::Response("the series search answered no JSON".into()))?;
    if answer.is_array() {
        return Ok(None);
    }
    let Some(data) = answer.get("data") else {
        return Err(SearchError::Response("the series search answered without its data".into()));
    };
    let series: Vec<(String, String)> = data
        .get("series")
        .and_then(serde_json::Value::as_array)
        .map(|all| {
            all.iter()
                .filter_map(|s| {
                    let link = s.get("link")?.as_str()?.trim();
                    let name = s.get("title_orig").and_then(serde_json::Value::as_str).unwrap_or("");
                    (!link.is_empty()).then(|| (name.to_string(), link.to_string()))
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Some(series).filter(|s| !s.is_empty()))
}

/// Of several series, those whose English name holds the most of the words the search dropped
/// (case aside), and the words still left, for the episodes' titles; one series keeps them all.
fn narrowed(series: Vec<(String, String)>, dropped: &[String]) -> (Vec<(String, String)>, Vec<String>) {
    if series.len() > 1 {
        for k in (1..=dropped.len()).rev() {
            let phrase = dropped[..k].join(" ").to_lowercase();
            let kept: Vec<_> =
                series.iter().filter(|(name, _)| name.to_lowercase().contains(&phrase)).cloned().collect();
            if !kept.is_empty() {
                return (kept, dropped[k..].to_vec());
            }
        }
    }
    (series, dropped.to_vec())
}

/// The code in a button's `onclick`: `PlayEpisode('119005016')` is series 119, season 5,
/// episode 16.
fn play_code(onclick: &str) -> Option<Code> {
    let at = onclick.find("PlayEpisode('")? + "PlayEpisode('".len();
    let digits: &str = onclick[at..].split('\'').next()?;
    if digits.len() < 7 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (series, rest) = digits.split_at(digits.len() - 6);
    let (season, episode) = rest.split_at(3);
    Some(Code {
        series: series.to_string(),
        season: season.trim_start_matches('0').to_string(),
        episode: episode.trim_start_matches('0').to_string(),
    })
}

/// What a button plays, unless it is greyed out (not out yet).
fn button_code(doc: &Document, button: NodeId) -> Option<Code> {
    if has_class(doc, button, "inactive") {
        return None;
    }
    play_code(doc.attr(button, "onclick")?)
}

/// The episodes or seasons a series' page offers for `phrase` (an episode's title must hold
/// it, case aside), its words dropped from the end until one matches.
fn series_page(
    t: &LostFilm,
    doc: &Document,
    url: &str,
    phrase: &[String],
    season: Option<u32>,
    episode: Option<u32>,
) -> Vec<Ask> {
    for k in (0..=phrase.len()).rev() {
        let found = series_page_for(t, doc, url, &phrase[..k].join(" ").to_lowercase(), season, episode);
        if !found.is_empty() {
            return found;
        }
    }
    Vec::new()
}

fn series_page_for(
    t: &LostFilm,
    doc: &Document,
    url: &str,
    phrase: &str,
    season: Option<u32>,
    episode: Option<u32>,
) -> Vec<Ask> {
    let sel = selectors();
    let mut out = Vec::new();
    for block in sel.blocks.select_all(doc, DOCUMENT) {
        let pack = sel.pack.select_first(doc, block);
        if let (Some(s), Some(_)) = (season, pack) {
            let code = sel
                .pack_season
                .select_first(doc, block)
                .and_then(|n| doc.attr(n, "data-code"))
                .and_then(|c| c.split_once('-'))
                .map(|(_, s)| s.trim().to_string());
            if code.as_deref() != Some(s.to_string().as_str()) {
                continue;
            }
        }
        let rows = sel.episodes.select_all(doc, block);
        // The whole season when nothing narrower is asked and it is out; an ongoing season's
        // episodes otherwise (EXPLAINED `lostfilm-season-episodes`).
        if phrase.is_empty()
            && episode.is_none()
            && let Some(code) = pack.and_then(|b| button_code(doc, b))
        {
            let published = rows.first().and_then(|&r| sel.delta.select_first(doc, r)).and_then(|d| row_date(doc, d));
            out.push(Ask::Files { code, details: url.to_string(), published });
            continue;
        }
        for row in rows {
            if has_class(doc, row, "not-available") {
                continue;
            }
            if !phrase.is_empty()
                && !sel
                    .episode_title
                    .select_first(doc, row)
                    .is_some_and(|n| doc.text(n).to_lowercase().contains(phrase))
            {
                continue;
            }
            let Some(code) = sel.episode_button.select_first(doc, row).and_then(|b| button_code(doc, b)) else {
                continue;
            };
            if episode.is_some_and(|e| code.episode != e.to_string()) {
                continue;
            }
            let delta = sel.delta.select_first(doc, row);
            let published = delta.and_then(|d| row_date(doc, d));
            let details = delta
                .and_then(|d| doc.attr(d, "onclick"))
                .and_then(quoted)
                .map_or_else(|| url.to_string(), |p| t.at(p));
            out.push(Ask::Files { code, details, published });
        }
    }
    out
}

/// The text between the first and the last `'`: `goTo('/series/X/season_5/episode_9/',false)`.
fn quoted(s: &str) -> Option<&str> {
    let (a, b) = (s.find('\'')?, s.rfind('\'')?);
    (b > a + 1).then(|| &s[a + 1..b])
}

/// An episode row's date: its `Eng: 23.05.2017` when it has one, else its first span's.
fn row_date(doc: &Document, delta: NodeId) -> Option<Timestamp> {
    let sel = selectors();
    let text = match sel.small.select_first(doc, delta).map(|n| doc.text(n)).filter(|t| !t.trim().is_empty()) {
        Some(t) => t.split_once(':').map_or(t.clone(), |(_, d)| d.to_string()),
        None => doc.text(sel.span.select_first(doc, delta)?),
    };
    site_date(&text)
}

/// An episode page's code, when its button is out.
fn episode_code(doc: &Document) -> Option<Code> {
    button_code(doc, selectors().button.select_first(doc, DOCUMENT)?)
}

/// An episode page's date: the English premiere's (`Дата выхода eng: 09 марта 2012 г.`), or
/// the Russian one's while the English is to be announced.
fn episode_date(doc: &Document) -> Option<Timestamp> {
    let text = doc.text(selectors().pane.select_first(doc, DOCUMENT)?);
    let key = if text.contains("TBA") { "ru: " } else { "eng: " };
    let from = text.find(key)? + key.len();
    let to = text.rfind(" г.").filter(|&e| e >= from)?;
    site_date(&text[from..to])
}

/// A date as the site writes it (`23.05.2017`, `09 марта 2012`, `2012`) at midnight in Moscow.
fn site_date(text: &str) -> Option<Timestamp> {
    const MONTHS: [&str; 12] = ["янв", "фев", "мар", "апр", "ма", "июн", "июл", "авг", "сен", "окт", "ноя", "дек"];
    let text = text.trim();
    let num = |s: &str| s.parse::<u32>().ok();
    let (d, m, y) = if text.len() == 4 {
        (1, 1, num(text)?)
    } else if let [d, m, y] = text.split('.').map(str::trim).collect::<Vec<_>>()[..] {
        (num(d)?, num(m)?, num(y)?)
    } else if let [d, m, y] = text.split_whitespace().collect::<Vec<_>>()[..] {
        let m = m.to_lowercase();
        // `мар` before `ма` (May: `мая`, `май`).
        let month = if m.starts_with("мар") { 3 } else { MONTHS.iter().position(|p| m.starts_with(p))? as u32 + 1 };
        (num(d)?, month, num(y)?)
    } else {
        return None;
    };
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || !(1900..=2200).contains(&y) {
        return None;
    }
    Some(Timestamp(days_from_civil(i64::from(y), m, d) * 86400 - MOSCOW))
}

/// The target of a `meta` refresh's `content` (`0; url=/V/?c=..`).
fn refresh_target(content: &str) -> Option<&str> {
    let at = content.to_ascii_lowercase().find("url=")? + 4;
    Some(content[at..].trim().trim_matches(['\'', '"'])).filter(|t| !t.is_empty())
}

/// The releases of a files page, one per quality; none on a page saying the content is blocked
/// in Russia; any other page without files is the site's failure for this episode or season.
fn files_page(
    doc: &Document,
    url: &str,
    code: &Code,
    details: &str,
    published: Timestamp,
) -> Result<Vec<Release>, SearchError> {
    let sel = selectors();
    let items = sel.items.select_all(doc, DOCUMENT);
    if items.is_empty() {
        let page = doc.text(DOCUMENT);
        if page.contains(GEO_BLOCKED) {
            return Ok(Vec::new());
        }
        let why = sel
            .p
            .select_first(doc, DOCUMENT)
            .map(|p| doc.text(p).trim().to_string())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "no files".into());
        return Err(SearchError::Row(format!("the files page {url}: {why}")));
    }
    let series = sel.subtitle.select_first(doc, DOCUMENT).map(|n| doc.text(n)).unwrap_or_default();
    let series = series.rsplit_once(',').map_or(series.as_str(), |(s, _)| s).trim().to_string();
    let name = sel.text.select_first(doc, DOCUMENT).map(|n| doc.text(n)).and_then(|t| {
        let (a, b) = (t.find('(')?, t.rfind(')')?);
        (b > a).then(|| t[a + 1..b].trim().to_string())
    });
    let numbering = episode_numbering(code);
    let mut out = Vec::new();
    for item in items {
        let Some(link) =
            sel.file.select_first(doc, item).and_then(|a| doc.attr(a, "href")).map(str::trim).filter(|h| !h.is_empty())
        else {
            continue;
        };
        let link = resolve_url(url, link);
        let desc = sel.desc.select_first(doc, item).map(|n| doc.text(n)).unwrap_or_default();
        let (quality, size) = described(&desc);
        let tech = if quality.is_empty() { "rus (LostFilm)".to_string() } else { format!("rus {quality} (LostFilm)") };
        let parts = [series.as_str(), numbering.as_str(), name.as_deref().unwrap_or(""), tech.as_str()];
        let title = parts.iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join(" - ");
        out.push(Release {
            title,
            guid: Some(link.clone()),
            download: Some(link),
            details: Some(details.to_string()),
            categories: vec![TV, custom_id("1")],
            published,
            size,
            download_volume_factor: Some(0.0),
            upload_volume_factor: Some(1.0),
            minimum_ratio: Some(1.0),
            minimum_seed_time: Some(172_800),
            ..Release::default()
        });
    }
    Ok(out)
}

/// `S5E9`, `S5` for a whole season, nothing for season 0 (the extras).
fn episode_numbering(code: &Code) -> String {
    if code.season.is_empty() || code.season == "999" {
        return String::new();
    }
    let mut s = format!("S{}", code.season);
    if !code.episode.is_empty() && code.episode != "999" {
        s.push_str(&format!("E{}", code.episode));
    }
    s
}

/// The quality and size of a file's description:
/// `Видео: 1080p WEB-DLRip. Размер: 3.45 ГБ. Перевод: ...` is `1080p WEBDL`, 3.45 GiB.
fn described(desc: &str) -> (String, Option<i64>) {
    let Some(v) = desc.find("Видео:") else { return (String::new(), None) };
    let rest = &desc[v + "Видео:".len()..];
    let Some(r) = rest.find("Размер:") else { return (String::new(), None) };
    let quality = quality(rest[..r].trim().trim_end_matches(['.', ',']).trim());
    let after = &rest[r + "Размер:".len()..];
    let size = after[..after.find("Перевод").unwrap_or(after.len())].trim().trim_end_matches(['.', ',']).trim();
    let size = size.to_uppercase().replace("ТБ", "TB").replace("ГБ", "GB").replace("МБ", "MB").replace("КБ", "KB");
    (quality, parse_size(&size).ok().filter(|&n| n > 0))
}

/// The quality as Jackett writes it: `WEB-DLRip` and `WEB-DL` `WEBDL`, `HDTVRip` `HDTV`,
/// `-Rip` `Rip`, a bare `1080` or `720` with its `p`.
fn quality(raw: &str) -> String {
    let mut q = raw.to_string();
    for (from, to) in [
        ("-Rip", "Rip"),
        ("WEB-DLRip", "WEBDL"),
        ("WEB-DL", "WEBDL"),
        ("HDTVRip", "HDTV"),
        ("1080 ", "1080p "),
        ("720 ", "720p "),
    ] {
        q = replace_ascii_ci(&q, from, to);
    }
    q
}

/// Every occurrence of `from` (ASCII, case aside) replaced by `to`.
fn replace_ascii_ci(s: &str, from: &str, to: &str) -> String {
    let lower = s.to_ascii_lowercase();
    let pat = from.to_ascii_lowercase();
    let mut out = String::with_capacity(s.len());
    let mut at = 0;
    while let Some(i) = lower[at..].find(&pat) {
        out.push_str(&s[at..at + i]);
        out.push_str(to);
        at += i + pat.len();
    }
    out.push_str(&s[at..]);
    out
}

#[cfg(test)]
mod tests {
    use dredgr_engine::date::FixedZone;
    use dredgr_engine::search::SearchType;

    use super::*;

    const BASE: &str = "https://www.lostfilm.tv/";

    fn lostfilm() -> LostFilm {
        LostFilm::new(BASE.into(), |k| match k {
            "username" => "user@example.org",
            "password" => "secret",
            _ => "",
        })
        .expect("valid settings")
    }

    const ZONE: FixedZone = FixedZone(0);

    fn clock() -> Clock<'static> {
        Clock { now: Timestamp(1_765_000_000), zone: &ZONE }
    }

    fn q(term: &str, season: Option<&str>, ep: Option<&str>) -> Query {
        Query {
            kind: SearchType::Tv,
            q: Some(term.into()),
            season: season.map(Into::into),
            ep: ep.map(Into::into),
            ..Query::default()
        }
    }

    fn ok(body: &str) -> Response {
        Response { status: 200, headers: Vec::new(), body: body.as_bytes().to_vec() }
    }

    #[test]
    fn username_must_be_an_email() {
        assert!(LostFilm::new(BASE.into(), |k| if k == "username" { "someone" } else { "x" }).is_err());
    }

    #[test]
    fn codes_and_numbering() {
        let c = play_code("PlayEpisode('119005016')").expect("a code");
        assert_eq!(c, Code { series: "119".into(), season: "5".into(), episode: "16".into() });
        assert_eq!(episode_numbering(&c), "S5E16");
        let pack = play_code("PlayEpisode('119005999')").expect("a code");
        assert_eq!(episode_numbering(&pack), "S5");
        let extra = play_code("PlayEpisode('119000001')").expect("a code");
        assert_eq!(episode_numbering(&extra), "");
        assert_eq!(play_code("PlayEpisode('123456')"), None);
        assert_eq!(play_code("PlayEpisode('12a456789')"), None);
    }

    #[test]
    fn dates_at_moscow_midnight() {
        let midnight = |y, m, d| Some(Timestamp(days_from_civil(y, m, d) * 86400 - MOSCOW));
        assert_eq!(site_date(" 23.05.2017"), midnight(2017, 5, 23));
        assert_eq!(site_date("09 марта 2012"), midnight(2012, 3, 9));
        assert_eq!(site_date("1 мая 2020"), midnight(2020, 5, 1));
        assert_eq!(site_date("31 декабря 2020"), midnight(2020, 12, 31));
        assert_eq!(site_date("2015"), midnight(2015, 1, 1));
        assert_eq!(site_date("скоро"), None);
        assert_eq!(site_date("32.01.2017"), None);
    }

    #[test]
    fn descriptions() {
        assert_eq!(
            described("Видео: 1080p WEB-DLRip. Размер: 3.45 ГБ. Перевод: Многоголосый"),
            ("1080p WEBDL".into(), Some(3_704_409_292))
        );
        assert_eq!(described("Видео: SD. Размер: 700 МБ. Перевод: x"), ("SD".into(), Some(734_003_200)));
        assert_eq!(described("Видео: 720 HDTVRip. Размер: 1,2 ГБ"), ("720p HDTV".into(), parse_size("1,2 GB").ok()));
        assert_eq!(described("nothing"), (String::new(), None));
        assert_eq!(quality("web-dl 1080"), "WEBDL 1080");
    }

    #[test]
    fn series_narrowed_by_dropped_words() {
        let s = vec![
            ("Star Wars: The Clone Wars".to_string(), "/series/A".to_string()),
            ("Star Wars: Andor".to_string(), "/series/B".to_string()),
        ];
        let w = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let (kept, left) = narrowed(s.clone(), &w(&["Clone", "Wars", "Finale"]));
        assert_eq!((kept.len(), kept[0].1.as_str(), left), (1, "/series/A", w(&["Finale"])));
        let (kept, left) = narrowed(s, &w(&["Nothing"]));
        assert_eq!((kept.len(), left), (2, w(&["Nothing"])));
    }

    #[test]
    fn search_answers() {
        assert_eq!(found(r#"{"data":false,"result":"ok"}"#).expect("read"), None);
        assert_eq!(found("[]").expect("read"), None);
        assert!(found(r#"{"result":"ok"}"#).is_err());
        assert!(found("<html>").is_err());
        let s = found(r#"{"data":{"series":[{"title_orig":"Prison Break","link":"/series/Prison_Break"}]}}"#)
            .expect("read")
            .expect("series");
        assert_eq!(s, vec![("Prison Break".to_string(), "/series/Prison_Break".to_string())]);
    }

    fn files(items: &str) -> String {
        format!(
            r#"<html><body><div class="inner-box--subtitle">Prison Break, 5 сезон 9 серия</div><div class="inner-box--text">Побег (Ogygia)</div>{items}</body></html>"#
        )
    }

    fn item(desc: &str, link: &str) -> String {
        format!(
            r#"<div class="inner-box--item"><div class="inner-box--desc">{desc}</div><div class="inner-box--link"><a href="{link}">x</a></div></div>"#
        )
    }

    #[test]
    fn files_pages() {
        let code = Code { series: "119".into(), season: "5".into(), episode: "9".into() };
        let html = files(
            &(item("Видео: 1080p WEB-DLRip. Размер: 3.45 ГБ. Перевод: x", "https://n.tracktor.site/td.php?s=a")
                + &item("Видео: SD. Размер: 700 МБ. Перевод: x", "/td.php?s=b")),
        );
        let doc = Document::parse(&html);
        let r = files_page(
            &doc,
            "https://www.lostfilm.tv/V/?c=119",
            &code,
            "https://www.lostfilm.tv/series/Prison_Break/season_5/episode_9/",
            Timestamp(7),
        )
        .expect("read");
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].title, "Prison Break - S5E9 - Ogygia - rus 1080p WEBDL (LostFilm)");
        assert_eq!(r[1].title, "Prison Break - S5E9 - Ogygia - rus SD (LostFilm)");
        assert_eq!(r[1].download.as_deref(), Some("https://www.lostfilm.tv/td.php?s=b"));
        assert_eq!((r[0].seeders, r[0].leechers, r[0].published), (None, None, Timestamp(7)));
        let blocked = Document::parse(&format!("<p>{GEO_BLOCKED}</p>"));
        assert_eq!(files_page(&blocked, "u", &code, "d", Timestamp(0)).expect("read").len(), 0);
        let other = Document::parse("<p>Ошибка</p>");
        assert!(
            matches!(files_page(&other, "u", &code, "d", Timestamp(0)), Err(SearchError::Row(w)) if w.ends_with("Ошибка"))
        );
    }

    fn series_html() -> String {
        let row = |code: &str, title: &str, class: &str| {
            format!(
                r#"<tr class="{class}"><td class="gamma"><div>{title}</div></td><td class="delta" onclick="goTo('/series/X/season_2/episode_{code}/',false)"><span class="small-text">Eng: 0{code}.03.2020</span></td><td class="zeta"><div class="external-btn" onclick="PlayEpisode('7002{code:0>3}')"></div></td></tr>"#
            )
        };
        format!(
            r#"<div class="serie-block"><div class="movie-details-block"><div class="external-btn inactive" onclick="PlayEpisode('7002999')"></div><div class="haveseen-btn" data-code="7-2"></div></div><table class="movie-parts-list"><tbody>{}{}{}</tbody></table></div>
            <div class="serie-block"><div class="movie-details-block"><div class="external-btn" onclick="PlayEpisode('7001999')"></div><div class="haveseen-btn" data-code="7-1"></div></div><table class="movie-parts-list"><tbody>{}</tbody></table></div>"#,
            row("3", "Third one", "not-available"),
            row("2", "The Second", ""),
            row("1", "Pilot", ""),
            row("9", "Old", ""),
        )
    }

    fn codes(asks: &[Ask]) -> Vec<String> {
        asks.iter()
            .map(|a| match a {
                Ask::Files { code, .. } => format!("{}:{}", code.season, code.episode),
                _ => "?".into(),
            })
            .collect()
    }

    #[test]
    fn series_pages() {
        let doc = Document::parse(&series_html());
        let t = lostfilm();
        assert_eq!(
            codes(&series_page(&t, &doc, "u", &[], None, None)),
            ["2:2", "2:1", "1:999"],
            "season 2's episodes (its whole season not out), season 1 whole"
        );
        assert_eq!(codes(&series_page(&t, &doc, "u", &[], Some(1), None)), ["1:999"]);
        assert_eq!(codes(&series_page(&t, &doc, "u", &[], None, Some(1))), ["2:1"]);
        assert_eq!(
            codes(&series_page(&t, &doc, "u", &["second".into(), "zzz".into()], None, None)),
            ["2:2"],
            "a phrase matching nothing drops its last words"
        );
        let asks = series_page(&t, &doc, "u", &["pilot".into()], None, None);
        let Ask::Files { details, published, .. } = &asks[0] else { panic!("files") };
        assert_eq!(details, "https://www.lostfilm.tv/series/X/season_2/episode_1/");
        assert_eq!(*published, site_date("01.03.2020"));
    }

    #[test]
    fn episode_pages() {
        let page = r#"<div class="title-block"><div class="details-pane"><div class="left-box">Дата выхода ru: 10 марта 2012 г. Дата выхода eng: 09 марта 2012 г.</div></div></div><div class="external-btn" onclick="PlayEpisode('119005009')"></div>"#;
        let doc = Document::parse(page);
        assert_eq!(episode_code(&doc).map(|c| episode_numbering(&c)), Some("S5E9".into()));
        assert_eq!(episode_date(&doc), site_date("09.03.2012"));
        let inactive =
            Document::parse(r#"<div class="external-btn inactive" onclick="PlayEpisode('119005009')"></div>"#);
        assert_eq!(episode_code(&inactive), None);
    }

    /// A whole search against a small site with a stale session: the series search dropping
    /// a word, the series' season page logged out, so a login and the page again, an episode's
    /// files.
    #[test]
    fn a_search_end_to_end() {
        let t = lostfilm();
        let mut session = Session::from_cookies(vec![("lf_session".into(), "0".into())]);
        let mut asked = Vec::new();
        let mut logins = 0;
        let query = q("The Show Extra", Some("2"), None);
        let out = crate::run_blocking(
            crate::NativeRun(crate::Inner::LostFilm(t.search(&mut session, &query, clock()))),
            |req| {
                asked.push(format!("{:?} {}", req.method, req.url));
                let cookie = req.headers.iter().any(|(k, v)| k == "Cookie" && v.contains("lf_session=1"));
                match req.url.as_str() {
                    u if u.ends_with("ajaxik.php") && req.body.as_deref().is_some_and(|b| b.contains("type=login")) => {
                        logins += 1;
                        Response {
                            status: 200,
                            headers: vec![("Set-Cookie".into(), "lf_session=1; path=/".into())],
                            body: br#"{"success":true,"result":"ok"}"#.to_vec(),
                        }
                    }
                    u if u.ends_with("ajaxik.php")
                        && req.body.as_deref().is_some_and(|b| {
                            b.contains("val=The+Show+Extra") || b.contains("val=The%20Show%20Extra")
                        }) =>
                    {
                        ok(r#"{"data":false,"result":"ok"}"#)
                    }
                    u if u.ends_with("ajaxik.php") => {
                        ok(r#"{"data":{"series":[{"title_orig":"The Show","link":"/series/X"}]},"result":"ok"}"#)
                    }
                    u if u.ends_with("series/X/season_2") && !cookie => ok(r#"<a href="/login">login</a>"#),
                    u if u.ends_with("series/X/season_2") => ok(&series_html()),
                    u if u.contains("v_search.php") && cookie => {
                        ok(r#"<meta http-equiv="refresh" content="0; url=/V/?c=7&amp;s=2&amp;e=2">"#)
                    }
                    u if u.contains("/V/") => {
                        ok(&files(&item("Видео: SD. Размер: 700 МБ. Перевод: x", "https://n.tracktor.site/td.php?s=a")))
                    }
                    _ => Response { status: 404, headers: Vec::new(), body: Vec::new() },
                }
            },
        )
        .expect("the search");
        // The season page's `Extra` is no episode title: dropped; season 2's two episodes.
        assert_eq!(out.releases.len(), 1, "{asked:#?}");
        assert_eq!(logins, 1, "{asked:#?}");
        assert_eq!(asked.iter().filter(|a| a.contains("v_search.php")).count(), 2, "{asked:#?}");
    }

    fn with_cookie(status: u16, cookie: &str, content_type: &str, body: &[u8]) -> Response {
        let headers = vec![
            ("Set-Cookie".to_string(), format!("{cookie}; path=/")),
            ("Content-Type".to_string(), content_type.to_string()),
        ];
        Response { status, headers, body: body.to_vec() }
    }

    fn request(run: &mut SearchRun<'_>) -> Request {
        match run.step() {
            Step::Request(r) => r,
            Step::Done(d) => panic!("a request expected, the run ended: {d:?}"),
        }
    }

    fn done(run: &mut SearchRun<'_>) -> Result<Outcome, SearchError> {
        match run.step() {
            Step::Done(d) => d,
            Step::Request(r) => panic!("the run should have ended, it asks {}", r.url),
        }
    }

    fn header<'r>(r: &'r Request, name: &str) -> Option<&'r str> {
        r.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    const CAPTCHA_PAGE: &str = r#"<html><body><a href="/login">Вход</a><form><img id="captcha_pictcha" src="/simple_captcha.php?sid=42"><input name="captcha"></form></body></html>"#;

    /// A login the site turns away for a captcha: the login page, then its image with the page's
    /// cookies and the page as `Referer`; the run fails for the captcha and the session keeps
    /// it, with every cookie so far and the session's own cookies untouched.
    fn meet_captcha(session: &mut Session) {
        let t = lostfilm();
        let mut run = t.search(session, &q("", None, None), clock());
        assert!(run.login_due());
        let login = request(&mut run);
        run.feed(with_cookie(200, "pre=1", "application/json", br#"{"error":1,"result":"ok"}"#));
        assert!(run.logging_in(), "the captcha's fetch is part of the login");
        let page = request(&mut run);
        assert_eq!(
            (page.method, page.url.as_str(), header(&page, "cookie")),
            (Method::Get, "https://www.lostfilm.tv/login", Some("pre=1"))
        );
        run.feed(with_cookie(200, "PHPSESSID=cap7", "text/html; charset=UTF-8", CAPTCHA_PAGE.as_bytes()));
        let image = request(&mut run);
        assert_eq!(image.url, "https://www.lostfilm.tv/simple_captcha.php?sid=42");
        assert_eq!(header(&image, "cookie"), Some("pre=1; PHPSESSID=cap7"));
        assert_eq!(header(&image, "referer"), Some("https://www.lostfilm.tv/login"));
        run.feed(with_cookie(200, "img=2", "image/png", b"\x89PNG"));
        assert!(run.failed() && !run.logging_in());
        assert_eq!(done(&mut run), Err(SearchError::Login(LoginError::Captcha)));
        assert!(!login.body.as_deref().unwrap_or("").contains("captcha"), "{login:?}");
        let c = session.captcha().expect("the captcha kept");
        assert_eq!((c.content_type.as_str(), c.data.as_slice()), ("image/png", b"\x89PNG".as_slice()));
    }

    #[test]
    fn a_captcha_met_is_kept_then_answered() {
        let t = lostfilm();
        let mut session = Session::from_cookies(vec![("old".into(), "1".into())]);
        session.clear();
        meet_captcha(&mut session);
        assert!(session.is_empty(), "the session's cookies are not the captcha's");
        assert!(session.answer_captcha("x7k"));
        assert!(session.captcha().is_none(), "answered");
        let mut run = t.search(&mut session, &q("", None, None), clock());
        let login = request(&mut run);
        assert_eq!(
            login.body.as_deref(),
            Some("act=users&type=login&mail=user%40example.org&pass=secret&rem=1&need_captcha=1&captcha=x7k")
        );
        assert_eq!(header(&login, "cookie"), Some("pre=1; PHPSESSID=cap7; img=2"));
        run.feed(with_cookie(200, "lf_session=s1", "application/json", br#"{"success":true,"result":"ok"}"#));
        assert!(!run.logging_in() && !run.failed());
        assert_eq!(
            run.session().cookies(),
            [
                ("pre".to_string(), "1".to_string()),
                ("PHPSESSID".to_string(), "cap7".to_string()),
                ("img".to_string(), "2".to_string()),
                ("lf_session".to_string(), "s1".to_string())
            ]
        );
        let new = request(&mut run);
        assert_eq!(new.url, "https://www.lostfilm.tv/new");
        drop(run);
        assert!(session.take_pending().is_none(), "the answer was used");
    }

    #[test]
    fn a_wrong_answer_meets_a_new_captcha() {
        let t = lostfilm();
        let mut session = Session::new();
        meet_captcha(&mut session);
        session.answer_captcha("wrong");
        let mut run = t.search(&mut session, &q("", None, None), clock());
        let login = request(&mut run);
        assert!(login.body.as_deref().is_some_and(|b| b.ends_with("&captcha=wrong")));
        run.feed(ok(r#"{"error":2,"result":"ok"}"#));
        let page = request(&mut run);
        assert_eq!(page.url, "https://www.lostfilm.tv/login");
        assert_eq!(header(&page, "cookie"), Some("pre=1; PHPSESSID=cap7; img=2"), "the login's cookies go on");
        run.feed(ok(CAPTCHA_PAGE));
        request(&mut run);
        run.feed(with_cookie(200, "img=3", "image/gif", b"GIF89a"));
        assert_eq!(done(&mut run), Err(SearchError::Login(LoginError::Captcha)));
        drop(run);
        assert_eq!(session.captcha().map(|c| c.data.as_slice()), Some(b"GIF89a".as_slice()));
    }

    #[test]
    fn an_unanswered_captcha_is_dropped_by_the_next_login() {
        let t = lostfilm();
        let mut session = Session::new();
        meet_captcha(&mut session);
        let mut run = t.search(&mut session, &q("", None, None), clock());
        let login = request(&mut run);
        assert_eq!(login.body.as_deref(), Some("act=users&type=login&mail=user%40example.org&pass=secret&rem=1"));
        assert_eq!(header(&login, "cookie"), None);
        run.feed(with_cookie(200, "lf_session=s1", "application/json", br#"{"success":true}"#));
        assert!(!run.failed());
    }

    #[test]
    fn a_captcha_wanted_but_not_shown_is_refused() {
        let t = lostfilm();
        let mut session = Session::new();
        let mut run = t.search(&mut session, &q("", None, None), clock());
        request(&mut run);
        run.feed(ok(r#"{"error":4}"#));
        request(&mut run);
        run.feed(ok("<html><body><form><input name=\"mail\"></form></body></html>"));
        assert_eq!(done(&mut run), Err(SearchError::Login(LoginError::Rejected(CAPTCHA.into()))));
        let mut run = t.search(&mut session, &q("", None, None), clock());
        request(&mut run);
        run.feed(ok(r#"{"error":1}"#));
        request(&mut run);
        run.feed(Response { status: 503, headers: Vec::new(), body: Vec::new() });
        assert_eq!(
            done(&mut run),
            Err(SearchError::Login(LoginError::Rejected(format!("{CAPTCHA} (the login page answered HTTP 503)"))))
        );
        drop(run);
        assert!(session.captcha().is_none());
    }

    #[test]
    fn a_captcha_fetched_on_request() {
        let t = lostfilm();
        let mut session = Session::from_cookies(vec![("lf_session".into(), "s1".into())]);
        let mut run = t.captcha(&mut session, clock());
        assert!(!run.login_due() && !run.logging_in(), "no login turn: the session's cookies are not touched");
        let page = request(&mut run);
        assert_eq!((page.url.as_str(), header(&page, "cookie")), ("https://www.lostfilm.tv/login", None));
        run.feed(with_cookie(200, "PHPSESSID=cap7", "text/html", CAPTCHA_PAGE.as_bytes()));
        let image = request(&mut run);
        assert_eq!(header(&image, "cookie"), Some("PHPSESSID=cap7"));
        run.feed(Response {
            status: 200,
            headers: vec![("Content-Type".into(), "image/png".into())],
            body: b"png".to_vec(),
        });
        assert_eq!(done(&mut run), Ok(Outcome::default()));
        drop(run);
        assert_eq!(session.cookies(), [("lf_session".to_string(), "s1".to_string())]);
        assert!(session.captcha().is_some());
        let mut run = t.captcha(&mut session, clock());
        request(&mut run);
        run.feed(with_cookie(200, "PHPSESSID=cap8", "text/html", b"<html></html>"));
        assert_eq!(done(&mut run), Ok(Outcome::default()));
        drop(run);
        assert!(session.captcha().is_none());
        session.clear();
        let mut login = t.search(&mut session, &q("", None, None), clock());
        session_is_sent(&mut login, "PHPSESSID=cap8");
        let mut run = t.captcha(&mut session, clock());
        request(&mut run);
        run.feed(Response { status: 502, headers: Vec::new(), body: Vec::new() });
        assert_eq!(done(&mut run), Err(SearchError::Status(502)));
    }

    fn session_is_sent(run: &mut SearchRun<'_>, cookie: &str) {
        let login = request(run);
        assert_eq!(header(&login, "cookie"), Some(cookie));
        assert!(!login.body.as_deref().unwrap_or("").contains("captcha"));
        run.feed(ok(r#"{"success":true}"#));
    }
}
