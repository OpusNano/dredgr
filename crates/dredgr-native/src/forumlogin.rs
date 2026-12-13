//! The search of a forum tracker whose session is the cookies of its login form: the form
//! posted with every redirect followed, the search asked with the session (one request per
//! address), a page without the logged-in mark logging in and asking again; and the grab of a
//! file with the session's cookies.

use dredgr_engine::date::Clock;
use dredgr_engine::login::{LoginError, Session};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, Run, SearchError, Step};

use crate::single::GrabRun;
use crate::{Rows, TrackerRun};

/// Redirects followed for one request, as .NET's client allows.
pub(crate) const MAX_REDIRECTS: u32 = 5;

/// What a [`ForumLogin`] tracker's messages and pages are known by, and how its site answers.
#[derive(Debug)]
pub(crate) struct Forum {
    /// The tracker's name in messages (`RuTracker`).
    pub name: &'static str,
    /// The encoding of the login form and of every page that does not say it is UTF-8.
    pub encoding: &'static str,
    /// The login form's path under the base.
    pub login: &'static str,
    /// What every logged-in page holds.
    pub logged_in: &'static str,
    /// Whether a redirect answering the search is followed; otherwise its page is read.
    pub search_redirects: bool,
    /// Whether the releases are given newest first; otherwise in the pages' order.
    pub newest_first: bool,
}

/// A forum tracker that logs in with a form.
pub(crate) trait ForumLogin: crate::Tracker {
    /// The search's addresses, asked in order; none when the site is not asked.
    fn search_urls(&self, q: &Query) -> Vec<String>;
    /// The login form's fields, in order.
    fn login_fields(&self) -> Vec<(&'static str, &str)>;
    /// Why the form's answer `page`, which is not logged in, refused the login.
    fn rejected(&self, page: &str) -> String;
    /// A results page's rows, appended to `out` with their peers.
    fn read(
        &self,
        page: &str,
        clock: &Clock<'_>,
        tally: &mut Rows,
        out: &mut Vec<(Release, u64)>,
    ) -> Result<(), SearchError>;
}

/// The run of `t`'s search for `query`.
pub(crate) fn search<'a>(
    t: &'a dyn ForumLogin,
    forum: &'static Forum,
    session: &'a mut Session,
    query: &'a Query,
    clock: Clock<'a>,
) -> TrackerRun<'a> {
    let urls = t.search_urls(query);
    let state = match urls.first() {
        None => State::Finished,
        Some(_) if session.is_empty() => State::LoginDue,
        Some(_) => State::List,
    };
    TrackerRun::login(SearchRun {
        t,
        forum,
        session,
        clock,
        urls,
        next: 0,
        url: String::new(),
        hops: 0,
        state,
        logged_in: false,
        login: Session::new(),
        rows: Vec::new(),
        tally: Rows::default(),
        result: None,
        categories: query.categories.clone(),
    })
}

/// A page's text: in the forum's encoding, unless it says it is UTF-8 and is (EXPLAINED
/// `rutracker-utf8-page`: Prowlarr reads RuTracker's as windows-1251 whatever it says).
pub(crate) fn text(forum: &Forum, resp: &Response) -> String {
    let encoding = dredgr_engine::encoding::lookup(forum.encoding).expect("a forum's encoding is known");
    encoding.page(&resp.body, resp.header("content-type")).into_owned()
}

/// Where a redirect answer sends the request, if it is one.
pub(crate) fn redirect(from: &str, resp: &Response) -> Option<String> {
    if !matches!(resp.status, 301 | 302 | 303 | 307 | 308) {
        return None;
    }
    let location = resp.header("location").map(str::trim).filter(|l| !l.is_empty())?;
    Some(dredgr_engine::release::resolve_url(from, location))
}

/// The grab of the file at `link` with the session's cookies, redirects followed.
pub(crate) fn grab(session: &Session, link: &str) -> GrabRun {
    let headers = session.header().map(|c| vec![("Cookie".to_string(), c)]).unwrap_or_default();
    GrabRun::new(link, headers, MAX_REDIRECTS)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    LoginDue,
    LoginWait,
    LoginFollow,
    List,
    ListFollow,
    ListWait,
    Finished,
}

/// A forum search in progress.
pub struct SearchRun<'a> {
    t: &'a dyn ForumLogin,
    forum: &'static Forum,
    session: &'a mut Session,
    clock: Clock<'a>,
    urls: Vec<String>,
    /// The request asked now (an index of `urls`).
    next: usize,
    /// The address asked now (a request, the login or a redirect of either).
    url: String,
    hops: u32,
    state: State,
    /// A login ran (or was adopted) in this search: answers are read as they come.
    logged_in: bool,
    /// The login's cookies so far.
    login: Session,
    rows: Vec<(Release, u64)>,
    tally: Rows,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
}

impl Run for SearchRun<'_> {
    fn step(&mut self) -> Step {
        match self.state {
            State::LoginDue => {
                self.state = State::LoginWait;
                self.login = Session::new();
                self.hops = 0;
                Step::Request(self.login_request())
            }
            State::LoginFollow => {
                self.state = State::LoginWait;
                let headers = self.login.header().map(|c| vec![("Cookie".to_string(), c)]).unwrap_or_default();
                Step::Request(Request { method: Method::Get, url: self.url.clone(), headers, body: None })
            }
            State::List | State::ListFollow => {
                if self.state == State::List {
                    self.url = self.urls[self.next].clone();
                    self.hops = 0;
                }
                self.state = State::ListWait;
                let mut headers = vec![("Accept".to_string(), "text/html".to_string())];
                headers.extend(self.session.header().map(|c| ("Cookie".to_string(), c)));
                Step::Request(Request { method: Method::Get, url: self.url.clone(), headers, body: None })
            }
            State::Finished => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::LoginWait | State::ListWait => panic!("{}: stepped while an answer is owed", self.forum.name),
        }
    }

    fn feed(&mut self, resp: Response) {
        match self.state {
            State::LoginWait => {
                self.login.absorb(&resp.headers);
                if let Some(to) = redirect(&self.url, &resp) {
                    if self.hops >= MAX_REDIRECTS {
                        return self.finish(Err(SearchError::Login(LoginError::Redirects(format!(
                            "more than {MAX_REDIRECTS}"
                        )))));
                    }
                    self.hops += 1;
                    self.url = to;
                    self.state = State::LoginFollow;
                    return;
                }
                if resp.status >= 400 {
                    return self.finish(Err(SearchError::Login(LoginError::Status(resp.status))));
                }
                let page = text(self.forum, &resp);
                if !page.contains(self.forum.logged_in) {
                    return self.finish(Err(SearchError::Login(LoginError::Rejected(self.t.rejected(&page)))));
                }
                *self.session = std::mem::take(&mut self.login);
                self.logged_in = true;
                self.state = State::List;
            }
            State::ListWait => {
                if self.forum.search_redirects
                    && let Some(to) = redirect(&self.url, &resp)
                {
                    if self.hops >= MAX_REDIRECTS {
                        return self.finish(Err(SearchError::Redirects(format!(
                            "the site redirected the search more than {MAX_REDIRECTS} times"
                        ))));
                    }
                    self.hops += 1;
                    self.url = to;
                    self.state = State::ListFollow;
                    return;
                }
                let page = text(self.forum, &resp);
                let failing = matches!(resp.status, 429 | 500..=599);
                // An answer without the logged-in mark: the session is gone, logged in and asked
                // again; not for a 429 or 5xx (EXPLAINED `rutracker-failing-list-no-login`,
                // `toloka-failing-list-no-login`).
                if !page.contains(self.forum.logged_in) && !self.logged_in && !failing {
                    self.session.clear();
                    self.state = State::LoginDue;
                    return;
                }
                if failing {
                    return self.finish(Err(SearchError::Status(resp.status)));
                }
                if let Err(e) = self.t.read(&page, &self.clock, &mut self.tally, &mut self.rows) {
                    return self.finish(Err(e));
                }
                self.next += 1;
                if self.next < self.urls.len() {
                    self.state = State::List;
                } else {
                    self.end();
                }
            }
            _ => panic!("{}: an answer nobody asked for", self.forum.name),
        }
    }

    fn login_due(&self) -> bool {
        self.state == State::LoginDue
    }

    fn logging_in(&self) -> bool {
        matches!(self.state, State::LoginDue | State::LoginWait | State::LoginFollow)
    }

    fn adopt_session(&mut self, session: Session) {
        assert_eq!(self.state, State::LoginDue, "{}: adopt_session without a login due", self.forum.name);
        *self.session = session;
        self.logged_in = true;
        self.state = State::List;
    }

    fn session(&self) -> &Session {
        self.session
    }

    fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

impl SearchRun<'_> {
    /// The login form, in the forum's encoding, without cookies.
    fn login_request(&mut self) -> Request {
        let encoding = dredgr_engine::encoding::lookup(self.forum.encoding).expect("a forum's encoding is known");
        let mut body = String::new();
        for (k, v) in self.t.login_fields() {
            if !body.is_empty() {
                body.push('&');
            }
            body.push_str(k);
            body.push('=');
            encoding.push_url_encoded(v, &mut body);
        }
        self.url = format!("{}{}", self.t.base_url(), self.forum.login);
        let headers = vec![
            ("Content-Type".to_string(), "application/x-www-form-urlencoded".to_string()),
            ("Referer".to_string(), self.url.clone()),
        ];
        Request { method: Method::Post, url: self.url.clone(), headers, body: Some(body) }
    }

    /// The rows of every request (newest first when the forum says so, a stable sort as
    /// Prowlarr's), those of the categories asked, a topic listed twice given once (observed
    /// RuTracker's `same-row-twice`).
    fn end(&mut self) {
        let mut rows = std::mem::take(&mut self.rows);
        if self.forum.newest_first {
            rows.sort_by_key(|r| std::cmp::Reverse(r.0.published.0));
        }
        let mut releases = Releases::default();
        releases.reserve(rows.len(), 256);
        for (release, peers) in rows {
            if dredgr_engine::categories::wanted(&release.categories, &self.categories) {
                releases.push_with_peers(&release, Some(peers));
            }
        }
        releases.dedup_by_guid();
        let r = std::mem::take(&mut self.tally).end(releases);
        self.finish(r);
    }

    fn finish(&mut self, r: Result<Outcome, SearchError>) {
        self.result = Some(r);
        self.state = State::Finished;
    }
}
