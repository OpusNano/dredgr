//! The search of a forum tracker whose session is the cookies of its login form: a guest page
//! asked first when the site wants its cookies, the form posted with every redirect followed,
//! the search asked with the session (one list per request, then the pages each list links), a
//! list asking for the login logging in and asking again; and the grab of a file with the
//! session's cookies.

use dredgr_engine::date::Clock;
use dredgr_engine::login::{LoginError, Session};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError};

use crate::asker::Asker;
use crate::single::GrabRun;
use crate::{Rows, TrackerRun};

/// Redirects followed for one request, as .NET's client allows.
pub(crate) const MAX_REDIRECTS: u32 = 5;

/// What a [`ForumLogin`] tracker's messages and pages are known by, and how its site answers.
#[derive(Debug)]
pub(crate) struct Forum {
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
    TrackerRun::code(move |asker| async move {
        if lists.is_empty() {
            return Ok(Outcome::default());
        }
        // A login ran (or was adopted) in this search: lists are read as they come.
        let mut logged_in = false;
        let mut due = session.is_empty();
        let mut rows: Vec<(Release, u64)> = Vec::new();
        let mut tally = Rows::default();
        let mut mark = false;
        for list in &lists {
            // Times the list was asked since it became the one asked, or since a login.
            let mut asked = 0;
            let (url, resp, page) = loop {
                if due {
                    due = false;
                    asker.log_in(session, log_in(t, forum, &asker)).await?;
                    logged_in = true;
                    asked = 0;
                }
                asked += 1;
                let mut url = list.url.clone();
                let mut request = list.clone();
                let mut hops = 0;
                let resp = loop {
                    request.headers.extend(session.header().map(|c| ("Cookie".to_string(), c)));
                    let resp = asker.ask(request).await;
                    if forum.list_redirects != ListRedirects::Read
                        && let Some(to) = redirect(&url, &resp, forum.redirect_300)
                    {
                        if hops < MAX_REDIRECTS {
                            hops += 1;
                            url = to;
                            // A redirect of the list: asked with `GET`, without the form's
                            // content type, as .NET's client does.
                            let headers = list.headers.iter().filter(|(k, _)| k != "Content-Type").cloned().collect();
                            request = Request { method: Method::Get, url: url.clone(), headers, body: None };
                            continue;
                        }
                        if forum.list_redirects == ListRedirects::FollowOrFail {
                            return Err(SearchError::Redirects(format!(
                                "the site redirected the search more than {MAX_REDIRECTS} times"
                            )));
                        }
                    }
                    break resp;
                };
                let page = text(forum, &resp);
                let failing = matches!(resp.status, 429 | 500..=599);
                // A list that is not logged in: the session is gone, logged in and asked again;
                // not for a 429 or 5xx (EXPLAINED `rutracker-failing-list-no-login`,
                // `toloka-failing-list-no-login`, `anidub-failing-list-no-login`).
                if !logged_in && (!failing || forum.relogin_failing) && !(forum.logged_in)(&url, &resp, &page) {
                    session.clear();
                    due = true;
                    continue;
                }
                let form = hops == 0 && list.method == Method::Post;
                if form && (500..=599).contains(&resp.status) && asked < forum.asks_5xx {
                    continue;
                }
                if failing {
                    return Err(SearchError::Status(resp.status));
                }
                break (url, resp, page);
            };
            if forum.list_cookies {
                session.absorb(&resp.headers);
            }
            let mut linked = Vec::new();
            t.read(Reading {
                url: &url,
                page: &page,
                clock: &clock,
                session,
                tally: &mut tally,
                out: &mut rows,
                linked: &mut linked,
                mark: &mut mark,
            })?;
            for next in linked {
                let first = match next {
                    Ok(r) => r,
                    Err(e) => {
                        tally.count::<()>(Err(e))?;
                        continue;
                    }
                };
                let mut url = first.url.clone();
                let mut hops = 0;
                loop {
                    let resp = asker.ask(Request { url: url.clone(), ..first.clone() }).await;
                    let page = text(forum, &resp);
                    match t.linked(&url, &resp, &page) {
                        Linked::Follow(to) if hops < MAX_REDIRECTS => {
                            hops += 1;
                            url = to;
                            continue;
                        }
                        Linked::Read | Linked::Follow(_) => t.read_linked(Reading {
                            url: &url,
                            page: &page,
                            clock: &clock,
                            session,
                            tally: &mut tally,
                            out: &mut rows,
                            linked: &mut Vec::new(),
                            mark: &mut mark,
                        })?,
                        Linked::Skip(e) => {
                            tally.count::<()>(Err(e))?;
                        }
                        Linked::Fail(e) => return Err(e),
                        Linked::Expired(e) => {
                            session.clear();
                            return Err(e);
                        }
                    }
                    break;
                }
            }
        }
        // The rows of every request (newest first when the forum says so, a stable sort as
        // Prowlarr's), those of the categories asked, a topic listed twice given once
        // (observed RuTracker's `same-row-twice`).
        if forum.newest_first {
            rows.sort_by_key(|r| std::cmp::Reverse(r.0.published.0));
        }
        let mut releases = Releases::default();
        releases.reserve(rows.len(), 256);
        for (release, peers) in rows {
            if dredgr_engine::categories::wanted(&release.categories, &query.categories) {
                releases.push_with_peers(&release, Some(peers));
            }
        }
        releases.dedup_by_guid();
        tally.end(releases)
    })
}

/// The login: the guest page, when the forum has one, then the form with its cookies, every
/// redirect followed. The session it got.
async fn log_in(t: &dyn ForumLogin, forum: &Forum, asker: &Asker) -> Result<Session, SearchError> {
    let failing = |status: u16| if forum.login_2xx { !(200..=299).contains(&status) } else { status >= 400 };
    let mut login = Session::new();
    let mut guest = String::new();
    if let Some(path) = forum.guest {
        let url = format!("{}{path}", t.base_url());
        let resp = asker.ask(Request { method: Method::Get, url, headers: Vec::new(), body: None }).await;
        if failing(resp.status) {
            return Err(SearchError::Login(LoginError::Status(resp.status)));
        }
        login.absorb(&resp.headers);
        guest = text(forum, &resp);
    }
    let mut url = format!("{}{}", t.base_url(), forum.login);
    let mut request = login_request(t, forum, &guest, &login, &url);
    let mut hops = 0;
    loop {
        let resp = asker.ask(request).await;
        login.absorb(&resp.headers);
        if let Some(to) = redirect(&url, &resp, forum.redirect_300) {
            if hops >= MAX_REDIRECTS {
                return Err(SearchError::Login(LoginError::Redirects(format!("more than {MAX_REDIRECTS}"))));
            }
            hops += 1;
            url = to;
            let headers = login.header().map(|c| ("Cookie".to_string(), c)).into_iter().collect();
            request = Request { method: Method::Get, url: url.clone(), headers, body: None };
            continue;
        }
        if failing(resp.status) {
            return Err(SearchError::Login(LoginError::Status(resp.status)));
        }
        let page = text(forum, &resp);
        if !(forum.logged_in)(&url, &resp, &page) {
            return Err(SearchError::Login(LoginError::Rejected(t.rejected(&page))));
        }
        return Ok(login);
    }
}

/// The login form at `url`, in the forum's encoding, with the guest page's cookies `login`.
fn login_request(t: &dyn ForumLogin, forum: &Forum, guest: &str, login: &Session, url: &str) -> Request {
    let encoding = dredgr_engine::encoding::lookup(forum.encoding).expect("a forum's encoding is known");
    let mut body = String::new();
    for (k, v) in t.login_fields(guest) {
        if !body.is_empty() {
            body.push('&');
        }
        body.push_str(k);
        body.push('=');
        encoding.push_url_encoded(&v, &mut body);
    }
    let mut headers = vec![("Content-Type".to_string(), "application/x-www-form-urlencoded".to_string())];
    if forum.login_referer {
        headers.push(("Referer".to_string(), url.to_string()));
    }
    headers.extend(login.header().map(|c| ("Cookie".to_string(), c)));
    Request { method: Method::Post, url: url.to_string(), headers, body: Some(body) }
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
