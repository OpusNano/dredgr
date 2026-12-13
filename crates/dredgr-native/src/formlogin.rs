//! The search of a tracker whose session is the cookies of a login form: the form (after a
//! landing page for its cookies where the site needs one), every redirect followed, the search
//! asked once more after a login when its page says the session ended; and the grab of a file
//! with the session's cookies.

use std::borrow::Cow;
use std::collections::HashSet;

use dredgr_engine::css::Selector;
use dredgr_engine::date::Clock;
use dredgr_engine::html::{DOCUMENT, Document, NodeId};
use dredgr_engine::login::{LoginError, Session};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};

use crate::shared::{has, location, refused};
use crate::single::GrabRun;
use crate::{Rows, TrackerRun, push_pair, term};
use dredgr_engine::search::Run;

/// Redirects a request may take (Prowlarr's: the fifth ends it).
const MAX_REDIRECTS: u32 = 4;

/// What a [`FormLogin`] tracker's messages and pages are known by, and how its site answers.
#[derive(Debug)]
pub(crate) struct Site {
    /// The tracker's name in messages (`XSpeeds`).
    pub name: &'static str,
    /// What every logged-in page holds.
    pub logged_in: &'static [u8],
    /// What a results page holds, for the default [`FormLogin::is_answer`]; none for a tracker
    /// whose own `is_answer` tells.
    pub results: Option<&'static [u8]>,
    /// The cookie one of the form's answers sets when the login worked; none: the form's last
    /// answer being a logged-in page is the sign.
    pub session_cookie: Option<&'static str>,
    /// Whether a landing page's answer is checked: its redirects followed, a 4xx or 5xx the
    /// login's failure. Otherwise only its cookies are kept.
    pub landing_checked: bool,
    /// What a redirect answering the search means.
    pub search_redirect: SearchRedirect,
}

impl Site {
    /// A site logged in by a logged-in page, its landing pages checked, its search's redirects
    /// followed.
    pub const fn new(name: &'static str, logged_in: &'static [u8], results: &'static [u8]) -> Site {
        Site {
            name,
            logged_in,
            results: Some(results),
            session_cookie: None,
            landing_checked: true,
            search_redirect: SearchRedirect::Follow,
        }
    }
}

/// What a redirect answering a search means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SearchRedirect {
    /// Followed, up to the limit, and where it leads read.
    Follow,
    /// Read as a page.
    Page,
    /// The session ended; right after a login, read as a page.
    SessionEnded,
    /// The session ended when the page it answers with is not logged in; otherwise the search
    /// fails, naming where it leads.
    Refused,
}

/// A tracker that logs in with a form and searches with one page.
pub(crate) trait FormLogin: crate::Tracker {
    /// The search's address; none when the site is not asked (a mode the caps lack, a category
    /// it does not have).
    fn search_url(&self, q: &Query) -> Option<String>;
    /// The `n`th page (from 0) asked before the form, for its cookies; none when the form is
    /// next.
    fn landing(&self, n: u8) -> Option<String> {
        let _ = n;
        None
    }
    /// The `n`th request asked before the form: by default a GET of [`landing`](Self::landing)
    /// with the session's cookies.
    fn landing_request(&self, n: u8, session: &Session) -> Option<Request> {
        self.landing(n).map(|url| session_get(self.base_url(), &url, session))
    }
    /// What the form takes from a checked landing page's answer `body`: by default nothing; an
    /// error is why the login is refused.
    fn token(&self, body: &[u8]) -> Result<String, String> {
        let _ = body;
        Ok(String::new())
    }
    /// The login form, `session` holding the landing pages' cookies and `token` what the last
    /// checked one gave.
    fn form(&self, session: &Session, token: &str) -> Request;
    /// A page's text: UTF-8 unless the tracker says otherwise.
    fn text<'b>(&self, body: &'b [u8]) -> Cow<'b, str> {
        String::from_utf8_lossy(body)
    }
    /// Why the form's answer `page`, which is not logged in, refused the login.
    fn rejected(&self, page: &str) -> String;
    /// Whether `resp`, the search's answer right after a login (`menu`: it holds the site's
    /// `logged_in`), is read: by default a logged-in page or one holding the site's `results`.
    fn is_answer(&self, resp: &Response, menu: bool, site: &Site) -> bool {
        menu || site.results.is_some_and(|r| has(&resp.body, r))
    }
    /// A results page's outcome, only releases in `requested` kept.
    fn read(&self, page: &str, clock: &Clock<'_>, requested: &[u32]) -> Result<Outcome, SearchError>;
}

/// The run of `t`'s search for `query`.
pub(crate) fn search<'a>(
    t: &'a dyn FormLogin,
    site: &'static Site,
    session: &'a mut Session,
    query: &'a Query,
    clock: Clock<'a>,
) -> TrackerRun<'a> {
    let url = t.search_url(query);
    let state = match &url {
        None => State::Finished,
        Some(_) if session.is_empty() => State::LoginDue,
        Some(_) => State::Search,
    };
    TrackerRun::login(SearchRun {
        t,
        site,
        session,
        url,
        state,
        at: String::new(),
        sent: String::new(),
        hops: 0,
        landed: 0,
        token: String::new(),
        cookie: false,
        logged_in: false,
        result: None,
        categories: query.categories.clone(),
        clock,
    })
}

/// A GET of `url` with the session's cookies when it is on the site at `base` (they go there
/// only).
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

/// The query of a `browse.php` search for `q` in the site category `category` (`0`: all), dead
/// torrents too, the newest first; the term's runs of the characters from ` ` to `.` and `_`
/// one space (Prowlarr's `[ -._]+`: the class's ` -.` is a range, ``!"#$%&'()*+,-.``).
pub(crate) fn browse_query(q: &Query, category: &str) -> String {
    let words = term::sanitized(q.q.as_deref().unwrap_or(""));
    let term = match q.kind {
        SearchType::Tv => format!("{} {}", words.trim(), crate::avistaz::episode_term(q, false)),
        _ => words,
    };
    let mut query = String::new();
    push_pair(&mut query, "category", category);
    push_pair(&mut query, "include_dead_torrents", "yes");
    push_pair(&mut query, "sort", "added");
    push_pair(&mut query, "order", "desc");
    let term = term.split(|c| matches!(c, ' '..='.' | '_')).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    if !term.is_empty() {
        push_pair(&mut query, "do", "search");
        push_pair(&mut query, "keywords", &term);
        push_pair(&mut query, "search_type", "t_name");
    }
    query
}

/// The releases of the `rows` of `doc` that `torrent` reads, in the site's order; a torrent
/// listed twice is one release (the first kept).
pub(crate) fn releases(
    doc: &Document,
    rows: &Selector,
    torrent: impl FnMut(NodeId) -> Result<Option<(Release, Option<u64>)>, SearchError>,
) -> Result<Outcome, SearchError> {
    releases_of(&rows.select_all(doc, DOCUMENT), torrent)
}

/// The releases of `rows` that `torrent` reads, in their order; a torrent listed twice is one
/// release (the first kept).
pub(crate) fn releases_of(
    rows: &[NodeId],
    mut torrent: impl FnMut(NodeId) -> Result<Option<(Release, Option<u64>)>, SearchError>,
) -> Result<Outcome, SearchError> {
    let mut releases = Releases::default();
    releases.reserve(rows.len(), 256);
    let mut tally = Rows::default();
    let mut seen = HashSet::new();
    for &row in rows {
        if let Some(Some((release, peers))) = tally.count(torrent(row))?
            && seen.insert(release.guid.clone())
        {
            releases.push_with_peers(&release, peers);
        }
    }
    tally.end(releases)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    LoginDue,
    Landing,
    LandingWait,
    Login,
    LoginWait,
    Search,
    SearchWait,
    Finished,
}

/// A [`FormLogin`] tracker's search in progress.
pub struct SearchRun<'a> {
    t: &'a dyn FormLogin,
    site: &'static Site,
    session: &'a mut Session,
    url: Option<String>,
    state: State,
    /// Where a redirect leads (empty: the step's own address).
    at: String,
    /// The address of the request last sent.
    sent: String,
    hops: u32,
    /// The landing pages answered in this login.
    landed: u8,
    /// What the last checked landing page gave the form.
    token: String,
    /// One of the form's answers set the site's session cookie.
    cookie: bool,
    /// A login ran (or was adopted) in this search: the next page is read as it is.
    logged_in: bool,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
    clock: Clock<'a>,
}

impl Run for SearchRun<'_> {
    fn step(&mut self) -> Step {
        let name = self.site.name;
        let next = std::mem::take(&mut self.at);
        if self.state == State::LoginDue {
            // Prowlarr drops the old session's cookies before the login.
            self.session.clear();
            self.hops = 0;
            self.landed = 0;
            self.cookie = false;
            self.state = State::Landing;
        }
        if self.state == State::Landing && next.is_empty() {
            match self.t.landing_request(self.landed, self.session) {
                Some(request) => {
                    self.state = State::LandingWait;
                    self.sent.clone_from(&request.url);
                    return Step::Request(request);
                }
                None => self.state = State::Login,
            }
        }
        let (wait, url) = match self.state {
            State::Landing => (State::LandingWait, next),
            State::Login if next.is_empty() => {
                self.state = State::LoginWait;
                let form = self.t.form(self.session, &self.token);
                self.sent.clone_from(&form.url);
                return Step::Request(form);
            }
            State::Login => (State::LoginWait, next),
            State::Search if next.is_empty() => {
                (State::SearchWait, self.url.clone().expect("a search with an address"))
            }
            State::Search => (State::SearchWait, next),
            State::Finished => return Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::LoginDue | State::LandingWait | State::LoginWait | State::SearchWait => {
                panic!("{name}: stepped while an answer is owed")
            }
        };
        self.state = wait;
        let mut request = session_get(self.t.base_url(), &url, self.session);
        if wait == State::SearchWait {
            request.headers.push(("Accept".into(), "text/html".into()));
        }
        self.sent = url;
        Step::Request(request)
    }

    fn feed(&mut self, resp: Response) {
        let from = std::mem::take(&mut self.sent);
        match self.state {
            State::LandingWait | State::LoginWait => self.read_login(resp, &from),
            State::SearchWait => self.read_search(resp, &from),
            _ => panic!("{}: an answer nobody asked for", self.site.name),
        }
    }

    fn login_due(&self) -> bool {
        self.state == State::LoginDue
    }

    fn logging_in(&self) -> bool {
        matches!(self.state, State::LoginDue | State::Landing | State::LandingWait | State::Login | State::LoginWait)
    }

    fn adopt_session(&mut self, session: Session) {
        assert_eq!(self.state, State::LoginDue, "{}: adopt_session without a login due", self.site.name);
        *self.session = session;
        self.log_in();
    }

    fn session(&self) -> &Session {
        self.session
    }

    fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

impl SearchRun<'_> {
    /// A redirect from `from` to follow: its target kept; a redirect without one, or one too
    /// many, the error.
    fn redirect(&mut self, from: &str, resp: &Response, login: bool) -> Result<(), SearchError> {
        let Some(to) = location(from, resp) else {
            return Err(if login {
                SearchError::Login(LoginError::Status(resp.status))
            } else {
                SearchError::Status(resp.status)
            });
        };
        if self.hops >= MAX_REDIRECTS {
            let why = format!("{} redirected more than {MAX_REDIRECTS} times", self.site.name);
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

    /// The landing page's or the form's answer, its cookies kept and its redirects followed; a
    /// 4xx or 5xx the login's failure. The landing page leads to the form; the form logs in when
    /// its answer is a logged-in page.
    fn read_login(&mut self, resp: Response, from: &str) {
        let landing = self.state == State::LandingWait;
        self.session.absorb(&resp.headers);
        if landing && !self.site.landing_checked {
            self.landed += 1;
            self.state = State::Landing;
            return;
        }
        if !landing && let Some(name) = self.site.session_cookie {
            self.cookie |= sets_cookie(&resp, name);
        }
        if (300..400).contains(&resp.status) {
            match self.redirect(from, &resp, true) {
                Ok(()) => self.state = if landing { State::Landing } else { State::Login },
                Err(e) => self.fail_login(e),
            }
            return;
        }
        if self.cookie {
            return self.log_in();
        }
        if !(200..300).contains(&resp.status) {
            return self.fail_login(SearchError::Login(LoginError::Status(resp.status)));
        }
        if landing {
            match self.t.token(&resp.body) {
                Ok(token) => self.token = token,
                Err(why) => return self.fail_login(SearchError::Login(LoginError::Rejected(why))),
            }
            self.hops = 0;
            self.landed += 1;
            self.state = State::Landing;
        } else if self.site.session_cookie.is_none() && has(&resp.body, self.site.logged_in) {
            self.log_in();
        } else {
            let why = self.t.rejected(&self.t.text(&resp.body));
            self.fail_login(SearchError::Login(LoginError::Rejected(why)));
        }
    }

    fn log_in(&mut self) {
        self.logged_in = true;
        self.hops = 0;
        self.state = State::Search;
    }

    fn read_search(&mut self, resp: Response, from: &str) {
        let site = self.site;
        let redirected = (300..400).contains(&resp.status);
        let menu = has(&resp.body, site.logged_in);
        let read = match resp.status {
            s @ (429 | 500..=599) => Err(SearchError::Status(s)),
            _ if redirected && site.search_redirect == SearchRedirect::Follow => {
                match self.redirect(from, &resp, false) {
                    Ok(()) => {
                        self.state = State::Search;
                        return;
                    }
                    Err(e) => Err(e),
                }
            }
            // The session ended: log in and ask once more.
            _ if !self.logged_in && (!menu || redirected && site.search_redirect == SearchRedirect::SessionEnded) => {
                self.state = State::LoginDue;
                return;
            }
            _ if redirected && site.search_redirect == SearchRedirect::Refused => Err(refused(from, &resp)),
            // Right after a login, an answer that is not the search's fails (Prowlarr: no
            // releases).
            _ if !self.t.is_answer(&resp, menu, site) => Err(SearchError::Response(format!(
                "{} answered the search right after logging in with a page that is neither logged in nor a list of torrents",
                site.name
            ))),
            _ => self.t.read(&self.t.text(&resp.body), &self.clock, &self.categories),
        };
        self.finish(read);
    }

    fn fail_login(&mut self, e: SearchError) {
        self.session.clear();
        self.finish(Err(e));
    }

    fn finish(&mut self, r: Result<Outcome, SearchError>) {
        self.result = Some(r);
        self.state = State::Finished;
    }
}

/// Whether `resp` sets the cookie `name` (a value, not a removal).
fn sets_cookie(resp: &Response, name: &str) -> bool {
    resp.headers.iter().filter(|(n, _)| n.eq_ignore_ascii_case("set-cookie")).any(|(_, v)| {
        v.split(';')
            .next()
            .and_then(|c| c.split_once('='))
            .is_some_and(|(n, v)| n.trim() == name && !v.trim().is_empty())
    })
}

/// The grab of the file at `link` of the site at `base`, with the session's cookies.
pub(crate) fn grab(base: &str, link: &str) -> GrabRun {
    GrabRun::with_session(base, link, MAX_REDIRECTS)
}
