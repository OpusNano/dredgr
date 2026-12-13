//! The search of a tracker whose session is the cookies of a login form: the form (after a
//! landing page for its cookies where the site needs one), every redirect followed, the search
//! asked once more after a login when its page says the session ended; and the grab of a file
//! with the session's cookies.

use std::borrow::Cow;

use dredgr_engine::css::Selector;
use dredgr_engine::date::Clock;
use dredgr_engine::html::{DOCUMENT, Document, NodeId};
use dredgr_engine::login::{LoginError, Session};
use dredgr_engine::release::Release;
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError, SearchType};

use crate::asker::Asker;
use crate::shared::{has, location, refused};
use crate::single::GrabRun;
use crate::{Rows, TrackerRun, push_pair, term};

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
    TrackerRun::code(move |asker| async move {
        let Some(url) = url else { return Ok(Outcome::default()) };
        // A login ran (or was adopted) in this search: the next page is read as it is.
        let mut logged_in = false;
        let mut due = session.is_empty();
        loop {
            if due {
                asker.log_in(session, log_in(t, site, &asker)).await?;
                logged_in = true;
            }
            let mut from = url.clone();
            let mut hops = 0;
            let resp = loop {
                let mut request = session_get(t.base_url(), &from, session);
                request.headers.push(("Accept".into(), "text/html".into()));
                let resp = asker.ask(request).await;
                if !(300..400).contains(&resp.status) || site.search_redirect != SearchRedirect::Follow {
                    break resp;
                }
                from = redirect(site, &from, &resp, &mut hops, false)?;
            };
            let redirected = (300..400).contains(&resp.status);
            let menu = has(&resp.body, site.logged_in);
            return match resp.status {
                s @ (429 | 500..=599) => Err(SearchError::Status(s)),
                // The session ended: log in and ask once more.
                _ if !logged_in && (!menu || redirected && site.search_redirect == SearchRedirect::SessionEnded) => {
                    due = true;
                    continue;
                }
                _ if redirected && site.search_redirect == SearchRedirect::Refused => Err(refused(&from, &resp)),
                // Right after a login, an answer that is not the search's fails (Prowlarr: no
                // releases).
                _ if !t.is_answer(&resp, menu, site) => Err(SearchError::Response(format!(
                    "{} answered the search right after logging in with a page that is neither logged in nor a list of torrents",
                    site.name
                ))),
                _ => t.read(&t.text(&resp.body), &clock, &query.categories),
            };
        }
    })
}

/// The landing pages and the form, their cookies kept and their redirects followed; a 4xx or
/// 5xx the login's failure. The form logs in when one of its answers sets the site's session
/// cookie, or else when its last answer is a logged-in page. The session it got.
async fn log_in(t: &dyn FormLogin, site: &Site, asker: &Asker) -> Result<Session, SearchError> {
    let mut session = Session::new();
    let mut token = String::new();
    let mut n = 0;
    while let Some(mut request) = t.landing_request(n, &session) {
        n += 1;
        let mut hops = 0;
        loop {
            let from = request.url.clone();
            let resp = asker.ask(request).await;
            session.absorb(&resp.headers);
            if !site.landing_checked {
                break;
            }
            if (300..400).contains(&resp.status) {
                let to = redirect(site, &from, &resp, &mut hops, true)?;
                request = session_get(t.base_url(), &to, &session);
                continue;
            }
            if !(200..300).contains(&resp.status) {
                return Err(SearchError::Login(LoginError::Status(resp.status)));
            }
            token = t.token(&resp.body).map_err(|why| SearchError::Login(LoginError::Rejected(why)))?;
            break;
        }
    }
    let mut request = t.form(&session, &token);
    let mut hops = 0;
    let mut cookie = false;
    loop {
        let from = request.url.clone();
        let resp = asker.ask(request).await;
        session.absorb(&resp.headers);
        if let Some(name) = site.session_cookie {
            cookie |= sets_cookie(&resp, name);
        }
        if (300..400).contains(&resp.status) {
            let to = redirect(site, &from, &resp, &mut hops, true)?;
            request = session_get(t.base_url(), &to, &session);
            continue;
        }
        if cookie {
            return Ok(session);
        }
        if !(200..300).contains(&resp.status) {
            return Err(SearchError::Login(LoginError::Status(resp.status)));
        }
        if site.session_cookie.is_none() && has(&resp.body, site.logged_in) {
            return Ok(session);
        }
        let why = t.rejected(&t.text(&resp.body));
        return Err(SearchError::Login(LoginError::Rejected(why)));
    }
}

/// Where the redirect `resp` to the request of `from` leads, counted in `hops`; a redirect
/// without a target, or one too many, the error (the login's when `login`).
fn redirect(site: &Site, from: &str, resp: &Response, hops: &mut u32, login: bool) -> Result<String, SearchError> {
    let Some(to) = location(from, resp) else {
        return Err(if login {
            SearchError::Login(LoginError::Status(resp.status))
        } else {
            SearchError::Status(resp.status)
        });
    };
    if *hops >= MAX_REDIRECTS {
        let why = format!("{} redirected more than {MAX_REDIRECTS} times", site.name);
        return Err(if login { SearchError::Login(LoginError::Redirects(why)) } else { SearchError::Redirects(why) });
    }
    *hops += 1;
    Ok(to)
}

/// A GET of `url` with the session's cookies when it is on the site at `base` (they go there
/// only).
pub(crate) fn session_get(base: &str, url: &str, session: &Session) -> Request {
    let mut headers = Vec::with_capacity(2);
    if crate::shared::on_site(base, url)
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
    Rows::collect_unique(rows.select_all(doc, DOCUMENT).into_iter(), torrent)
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
