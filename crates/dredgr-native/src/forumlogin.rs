//! The search of a forum tracker whose session is the cookies of its login form: a guest page
//! asked first when the site wants its cookies, the form posted with every redirect followed,
//! the search asked with the session (one list per request, then the pages each list links), a
//! list asking for the login logging in and asking again; and the grab of a file with the
//! session's cookies.

use std::collections::VecDeque;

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
    /// The path under the base of a page asked before the login form, whose cookies the form
    /// is sent with and whose text [`ForumLogin::login_fields`] reads.
    pub guest: Option<&'static str>,
    /// The login form's path under the base.
    pub login: &'static str,
    /// Whether the login form is sent with its own address as `Referer`.
    pub login_referer: bool,
    /// Whether a page asked at an address (the first argument) is logged in.
    pub logged_in: fn(&str, &Response, &str) -> bool,
    /// Whether the guest page and the login's last answer must be 2xx; otherwise only a 4xx or
    /// 5xx fails them.
    pub login_2xx: bool,
    /// Whether `300` is a redirect, beside 301, 302, 303, 307 and 308.
    pub redirect_300: bool,
    /// What a redirect answering a list does.
    pub list_redirects: ListRedirects,
    /// Whether a list that is not logged in logs in again also when it is a 429 or 5xx.
    pub relogin_failing: bool,
    /// Times a list asked with `POST` is asked when it answers 5xx.
    pub asks_5xx: u32,
    /// Whether a list's cookies join the session.
    pub list_cookies: bool,
    /// Whether the releases are given newest first; otherwise in the pages' order.
    pub newest_first: bool,
}

/// What a redirect answering a list does.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ListRedirects {
    /// Not followed: the redirect's page is read.
    Read,
    /// Followed; past [`MAX_REDIRECTS`] the redirect's page is read.
    Follow,
    /// Followed; past [`MAX_REDIRECTS`] the search fails.
    FollowOrFail,
}

/// What the answer to a page a list links does to the search.
pub(crate) enum Linked {
    /// The page is read.
    Read,
    /// The redirect to this address is followed; past [`MAX_REDIRECTS`] the page is read.
    Follow(String),
    /// The page counts as a torrent left out.
    Skip(SearchError),
    /// The search fails.
    Fail(SearchError),
    /// The session is gone: it is cleared and the search fails.
    Expired(SearchError),
}

/// A page of the search to read, and where what it holds goes.
pub(crate) struct Reading<'r, 'c> {
    /// The address the page was read at (after its redirects).
    pub url: &'r str,
    pub page: &'r str,
    pub clock: &'r Clock<'c>,
    pub session: &'r Session,
    pub tally: &'r mut Rows,
    /// The rows read, with their peers.
    pub out: &'r mut Vec<(Release, u64)>,
    /// The pages a list links, asked after it in order; one that cannot be asked counts as a
    /// torrent left out when its turn comes.
    pub linked: &'r mut Vec<Result<Request, SearchError>>,
    /// What the tracker keeps from a list for the pages it links (false before a list).
    pub mark: &'r mut bool,
}

/// A forum tracker that logs in with a form.
pub(crate) trait ForumLogin: crate::Tracker {
    /// The search's requests without the session, asked in order; none when the site is not
    /// asked.
    fn search_requests(&self, q: &Query) -> Vec<Request>;
    /// The login form's fields, in order, given the guest page's text (empty without one).
    fn login_fields(&self, guest: &str) -> Vec<(&'static str, String)>;
    /// Why the form's answer `page`, which is not logged in, refused the login.
    fn rejected(&self, page: &str) -> String;
    /// A list's rows and the pages it links.
    fn read(&self, r: Reading<'_, '_>) -> Result<(), SearchError>;
    /// What the answer `resp` to a page a list links, asked at `url`, does.
    fn linked(&self, url: &str, resp: &Response, page: &str) -> Linked {
        let _ = (url, resp, page);
        Linked::Read
    }
    /// The rows of a page a list links.
    fn read_linked(&self, r: Reading<'_, '_>) -> Result<(), SearchError> {
        let _ = r;
        Ok(())
    }
}

/// A `GET` of the search's `url` taking HTML, without the session.
pub(crate) fn html_get(url: String) -> Request {
    Request { method: Method::Get, url, headers: vec![("Accept".to_string(), "text/html".to_string())], body: None }
}

/// The run of `t`'s search for `query`.
pub(crate) fn search<'a>(
    t: &'a dyn ForumLogin,
    forum: &'static Forum,
    session: &'a mut Session,
    query: &'a Query,
    clock: Clock<'a>,
) -> TrackerRun<'a> {
    let lists = t.search_requests(query);
    let state = match lists.first() {
        None => State::Finished,
        Some(_) if session.is_empty() => State::LoginDue,
        Some(_) => State::List,
    };
    TrackerRun::login(SearchRun {
        t,
        forum,
        session,
        clock,
        lists,
        next: 0,
        asking: None,
        url: String::new(),
        hops: 0,
        asked: 0,
        state,
        logged_in: false,
        login: Session::new(),
        guest: String::new(),
        linked: VecDeque::new(),
        mark: false,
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

/// Where a redirect answer (301, 302, 303, 307 or 308, and 300 when `with_300`) sends the
/// request, if it is one.
pub(crate) fn redirect(from: &str, resp: &Response, with_300: bool) -> Option<String> {
    if !(matches!(resp.status, 301 | 302 | 303 | 307 | 308) || with_300 && resp.status == 300) {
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
    GuestWait,
    LoginPost,
    LoginFollow,
    LoginWait,
    List,
    ListFollow,
    ListWait,
    Linked,
    LinkedWait,
    Finished,
}

/// A forum search in progress.
pub struct SearchRun<'a> {
    t: &'a dyn ForumLogin,
    forum: &'static Forum,
    session: &'a mut Session,
    clock: Clock<'a>,
    lists: Vec<Request>,
    /// The list asked now (an index of `lists`).
    next: usize,
    /// The linked page asked now.
    asking: Option<Request>,
    /// The address asked now (a list, the login, a linked page or a redirect of one).
    url: String,
    hops: u32,
    /// Times the list was asked since it became the one asked.
    asked: u32,
    state: State,
    /// A login ran (or was adopted) in this search: lists are read as they come.
    logged_in: bool,
    /// The login's cookies so far.
    login: Session,
    /// The guest page's text.
    guest: String,
    /// The pages the last list links, not yet asked.
    linked: VecDeque<Result<Request, SearchError>>,
    mark: bool,
    rows: Vec<(Release, u64)>,
    tally: Rows,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
}

impl Run for SearchRun<'_> {
    fn step(&mut self) -> Step {
        let cookies = |s: &Session| s.header().map(|c| ("Cookie".to_string(), c));
        match self.state {
            State::LoginDue => {
                self.login = Session::new();
                self.hops = 0;
                match self.forum.guest {
                    Some(path) => {
                        self.state = State::GuestWait;
                        self.url = format!("{}{path}", self.t.base_url());
                        Step::Request(Request {
                            method: Method::Get,
                            url: self.url.clone(),
                            headers: Vec::new(),
                            body: None,
                        })
                    }
                    None => {
                        self.state = State::LoginWait;
                        Step::Request(self.login_request())
                    }
                }
            }
            State::LoginPost => {
                self.state = State::LoginWait;
                Step::Request(self.login_request())
            }
            State::LoginFollow => {
                self.state = State::LoginWait;
                let headers = cookies(&self.login).into_iter().collect();
                Step::Request(Request { method: Method::Get, url: self.url.clone(), headers, body: None })
            }
            State::List | State::ListFollow => {
                let mut r = self.lists[self.next].clone();
                if self.state == State::List {
                    self.url = r.url.clone();
                    self.hops = 0;
                } else {
                    // A redirect of the list: asked with `GET`, without the form's content type,
                    // as .NET's client does.
                    r = Request {
                        method: Method::Get,
                        url: self.url.clone(),
                        headers: r.headers.into_iter().filter(|(k, _)| k != "Content-Type").collect(),
                        body: None,
                    };
                }
                self.state = State::ListWait;
                self.asked += 1;
                r.headers.extend(cookies(self.session));
                Step::Request(r)
            }
            State::Linked => {
                self.state = State::LinkedWait;
                let mut r = self.asking.clone().expect("a linked page is asked");
                r.url = self.url.clone();
                Step::Request(r)
            }
            State::Finished => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::GuestWait | State::LoginWait | State::ListWait | State::LinkedWait => {
                panic!("{}: stepped while an answer is owed", self.forum.name)
            }
        }
    }

    fn feed(&mut self, resp: Response) {
        match self.state {
            State::GuestWait => {
                if self.login_failing(resp.status) {
                    return self.finish(Err(SearchError::Login(LoginError::Status(resp.status))));
                }
                self.login.absorb(&resp.headers);
                self.guest = text(self.forum, &resp);
                self.state = State::LoginPost;
            }
            State::LoginWait => {
                self.login.absorb(&resp.headers);
                if let Some(to) = redirect(&self.url, &resp, self.forum.redirect_300) {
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
                if self.login_failing(resp.status) {
                    return self.finish(Err(SearchError::Login(LoginError::Status(resp.status))));
                }
                let page = text(self.forum, &resp);
                if !(self.forum.logged_in)(&self.url, &resp, &page) {
                    return self.finish(Err(SearchError::Login(LoginError::Rejected(self.t.rejected(&page)))));
                }
                *self.session = std::mem::take(&mut self.login);
                self.logged_in = true;
                self.ask_list();
            }
            State::ListWait => {
                if self.forum.list_redirects != ListRedirects::Read
                    && let Some(to) = redirect(&self.url, &resp, self.forum.redirect_300)
                {
                    if self.hops < MAX_REDIRECTS {
                        self.hops += 1;
                        self.url = to;
                        self.state = State::ListFollow;
                        return;
                    }
                    if self.forum.list_redirects == ListRedirects::FollowOrFail {
                        return self.finish(Err(SearchError::Redirects(format!(
                            "the site redirected the search more than {MAX_REDIRECTS} times"
                        ))));
                    }
                }
                let page = text(self.forum, &resp);
                let failing = matches!(resp.status, 429 | 500..=599);
                // A list that is not logged in: the session is gone, logged in and asked again;
                // not for a 429 or 5xx (EXPLAINED `rutracker-failing-list-no-login`,
                // `toloka-failing-list-no-login`, `anidub-failing-list-no-login`).
                if !self.logged_in
                    && (!failing || self.forum.relogin_failing)
                    && !(self.forum.logged_in)(&self.url, &resp, &page)
                {
                    self.session.clear();
                    self.state = State::LoginDue;
                    return;
                }
                let form = self.hops == 0 && self.lists[self.next].method == Method::Post;
                if form && (500..=599).contains(&resp.status) && self.asked < self.forum.asks_5xx {
                    self.state = State::List;
                    return;
                }
                if failing {
                    return self.finish(Err(SearchError::Status(resp.status)));
                }
                if self.forum.list_cookies {
                    self.session.absorb(&resp.headers);
                }
                let mut linked = Vec::new();
                let read = self.t.read(Reading {
                    url: &self.url,
                    page: &page,
                    clock: &self.clock,
                    session: self.session,
                    tally: &mut self.tally,
                    out: &mut self.rows,
                    linked: &mut linked,
                    mark: &mut self.mark,
                });
                if let Err(e) = read {
                    return self.finish(Err(e));
                }
                self.linked = linked.into();
                self.next_linked();
            }
            State::LinkedWait => {
                let page = text(self.forum, &resp);
                match self.t.linked(&self.url, &resp, &page) {
                    Linked::Follow(to) if self.hops < MAX_REDIRECTS => {
                        self.hops += 1;
                        self.url = to;
                        self.state = State::Linked;
                        return;
                    }
                    Linked::Read | Linked::Follow(_) => {
                        let read = self.t.read_linked(Reading {
                            url: &self.url,
                            page: &page,
                            clock: &self.clock,
                            session: self.session,
                            tally: &mut self.tally,
                            out: &mut self.rows,
                            linked: &mut Vec::new(),
                            mark: &mut self.mark,
                        });
                        if let Err(e) = read {
                            return self.finish(Err(e));
                        }
                    }
                    Linked::Skip(e) => {
                        if let Err(e) = self.tally.count::<()>(Err(e)) {
                            return self.finish(Err(e));
                        }
                    }
                    Linked::Fail(e) => return self.finish(Err(e)),
                    Linked::Expired(e) => {
                        self.session.clear();
                        return self.finish(Err(e));
                    }
                }
                self.next_linked();
            }
            _ => panic!("{}: an answer nobody asked for", self.forum.name),
        }
    }

    fn login_due(&self) -> bool {
        self.state == State::LoginDue
    }

    fn logging_in(&self) -> bool {
        matches!(
            self.state,
            State::LoginDue | State::GuestWait | State::LoginPost | State::LoginFollow | State::LoginWait
        )
    }

    fn adopt_session(&mut self, session: Session) {
        assert_eq!(self.state, State::LoginDue, "{}: adopt_session without a login due", self.forum.name);
        *self.session = session;
        self.logged_in = true;
        self.ask_list();
    }

    fn session(&self) -> &Session {
        self.session
    }

    fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

impl SearchRun<'_> {
    /// The login form, in the forum's encoding, with the guest page's cookies.
    fn login_request(&mut self) -> Request {
        let encoding = dredgr_engine::encoding::lookup(self.forum.encoding).expect("a forum's encoding is known");
        let mut body = String::new();
        for (k, v) in self.t.login_fields(&self.guest) {
            if !body.is_empty() {
                body.push('&');
            }
            body.push_str(k);
            body.push('=');
            encoding.push_url_encoded(&v, &mut body);
        }
        self.url = format!("{}{}", self.t.base_url(), self.forum.login);
        let mut headers = vec![("Content-Type".to_string(), "application/x-www-form-urlencoded".to_string())];
        if self.forum.login_referer {
            headers.push(("Referer".to_string(), self.url.clone()));
        }
        headers.extend(self.login.header().map(|c| ("Cookie".to_string(), c)));
        Request { method: Method::Post, url: self.url.clone(), headers, body: Some(body) }
    }

    fn login_failing(&self, status: u16) -> bool {
        if self.forum.login_2xx { !(200..=299).contains(&status) } else { status >= 400 }
    }

    /// The list asked again with the session.
    fn ask_list(&mut self) {
        self.asked = 0;
        self.state = State::List;
    }

    /// The next page the list links asked; else the next list, or the search ended when none
    /// is left.
    fn next_linked(&mut self) {
        while let Some(next) = self.linked.pop_front() {
            match next {
                Ok(r) => {
                    self.hops = 0;
                    self.url = r.url.clone();
                    self.asking = Some(r);
                    self.state = State::Linked;
                    return;
                }
                Err(e) => {
                    if let Err(e) = self.tally.count::<()>(Err(e)) {
                        return self.finish(Err(e));
                    }
                }
            }
        }
        self.next += 1;
        self.asked = 0;
        if self.next < self.lists.len() {
            self.state = State::List;
        } else {
            self.end();
        }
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
