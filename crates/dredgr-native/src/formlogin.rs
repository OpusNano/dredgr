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

use crate::shared::{has, location};
use crate::single::GrabRun;
use crate::{Rows, TrackerRun, push_pair, term};
use dredgr_engine::search::Run;

/// Redirects a request may take (Prowlarr's: the fifth ends it).
const MAX_REDIRECTS: u32 = 4;

/// What a [`FormLogin`] tracker's messages and pages are known by.
#[derive(Debug)]
pub(crate) struct Site {
    /// The tracker's name in messages (`XSpeeds`).
    pub name: &'static str,
    /// What every logged-in page holds.
    pub logged_in: &'static [u8],
    /// What a results page holds.
    pub results: &'static [u8],
}

/// A tracker that logs in with a form and searches with one page.
pub(crate) trait FormLogin: crate::Tracker {
    /// The search's address; none when the site is not asked (a mode the caps lack, a category
    /// it does not have).
    fn search_url(&self, q: &Query) -> Option<String>;
    /// The page asked before the form, for its cookies; none when the form is sent first.
    fn landing(&self) -> Option<String> {
        None
    }
    /// The login form, `session` holding the landing page's cookies.
    fn form(&self, session: &Session) -> Request;
    /// A page's text: UTF-8 unless the tracker says otherwise.
    fn text<'b>(&self, body: &'b [u8]) -> Cow<'b, str> {
        String::from_utf8_lossy(body)
    }
    /// Why the form's answer `page`, which is not logged in, refused the login.
    fn rejected(&self, page: &str) -> String;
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
    mut torrent: impl FnMut(NodeId) -> Result<Option<(Release, Option<u64>)>, SearchError>,
) -> Result<Outcome, SearchError> {
    let rows = rows.select_all(doc, DOCUMENT);
    let mut releases = Releases::default();
    releases.reserve(rows.len(), 256);
    let mut tally = Rows::default();
    let mut seen = HashSet::new();
    for &row in &rows {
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
    /// A login ran (or was adopted) in this search: the next page is read as it is.
    logged_in: bool,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
    clock: Clock<'a>,
}

impl Run for SearchRun<'_> {
    fn step(&mut self) -> Step {
        let name = self.site.name;
        let mut next = std::mem::take(&mut self.at);
        if self.state == State::LoginDue {
            // Prowlarr drops the old session's cookies before the login.
            self.session.clear();
            self.hops = 0;
            self.state = match self.t.landing() {
                Some(url) => {
                    next = url;
                    State::Landing
                }
                None => State::Login,
            };
        }
        let (wait, url) = match self.state {
            State::Landing => (State::LandingWait, next),
            State::Login if next.is_empty() => {
                self.state = State::LoginWait;
                let form = self.t.form(self.session);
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
        self.logged_in = true;
        self.hops = 0;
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
        if (300..400).contains(&resp.status) {
            match self.redirect(from, &resp, true) {
                Ok(()) => self.state = if landing { State::Landing } else { State::Login },
                Err(e) => self.fail_login(e),
            }
            return;
        }
        if !(200..300).contains(&resp.status) {
            return self.fail_login(SearchError::Login(LoginError::Status(resp.status)));
        }
        if landing {
            self.hops = 0;
            self.state = State::Login;
        } else if has(&resp.body, self.site.logged_in) {
            self.logged_in = true;
            self.hops = 0;
            self.state = State::Search;
        } else {
            let why = self.t.rejected(&self.t.text(&resp.body));
            self.fail_login(SearchError::Login(LoginError::Rejected(why)));
        }
    }

    fn read_search(&mut self, resp: Response, from: &str) {
        let site = self.site;
        let read = match resp.status {
            s @ (429 | 500..=599) => Err(SearchError::Status(s)),
            // Prowlarr follows a search's redirect and reads where it leads.
            s if (300..400).contains(&s) => match self.redirect(from, &resp, false) {
                Ok(()) => {
                    self.state = State::Search;
                    return;
                }
                Err(e) => Err(e),
            },
            // The session ended: log in and ask once more.
            _ if !has(&resp.body, site.logged_in) && !self.logged_in => {
                self.state = State::LoginDue;
                return;
            }
            // Right after a login, a page neither logged in nor holding the results fails
            // (Prowlarr: no releases); the results without the menu are read.
            _ if !has(&resp.body, site.logged_in) && !has(&resp.body, site.results) => {
                Err(SearchError::Response(format!(
                    "{} answered the search right after logging in with a page that is neither logged in nor a list of torrents",
                    site.name
                )))
            }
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

/// The grab of the file at `link` of the site at `base`, with the session's cookies.
pub(crate) fn grab(base: &str, link: &str) -> GrabRun {
    GrabRun::with_session(base, link, MAX_REDIRECTS)
}
