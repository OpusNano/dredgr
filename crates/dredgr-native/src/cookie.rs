//! A tracker that needs no login: every request carries the user's browser cookie (a setting),
//! and the user agent it came from where the site asks for one, or a key in the search's
//! address. The search is one request whose answer the tracker reads; a file is grabbed with
//! the cookie alone.

use dredgr_engine::date::Clock;
use dredgr_engine::login::Session;
use dredgr_engine::newznab::Caps;
use dredgr_engine::search::{Outcome, Query, Request, Response, SearchError};

use crate::shared::net_trim;
use crate::single::{self, GrabRun, OneRequest, Urls};
use crate::{Spec, TrackerRun};

/// What a cookie tracker is and how its site answers.
pub trait Site: Sized + Send + Sync + std::fmt::Debug {
    const SPEC: &'static Spec;
    /// The search's `Accept` header.
    const ACCEPT: &'static str = "text/html";
    /// Whether every request and grab carries the `cookie` setting; otherwise the site's key is
    /// in its addresses and a file is grabbed as any link.
    const COOKIE: bool = true;
    /// Whether every search carries the `userAgent` setting as its `User-Agent`.
    const AGENT: bool = false;
    /// The tracker's own settings.
    fn new<'s>(get: &impl Fn(&str) -> &'s str) -> Self;
    fn caps() -> Caps;
    /// The search's address; none when the site is not asked (a mode the caps lack, a category
    /// it does not have).
    fn search_url(t: &Indexer<Self>, q: &Query) -> Option<String>;
    /// Times a search answered with `status` is asked in all.
    fn asks(status: u16) -> u32 {
        let _ = status;
        1
    }
    /// Whether an answer is read: by default any but a 429 or a 5xx; one that is not fails on its
    /// status.
    fn reads(resp: &Response) -> bool {
        !matches!(resp.status, 429 | 500..=599)
    }
    /// An answer's outcome.
    fn read(t: &Indexer<Self>, resp: Response, q: &Query, clock: &Clock<'_>) -> Result<Outcome, SearchError>;
}

/// A cookie tracker: its site's address (with a trailing slash), its caps and its own settings.
#[derive(Debug)]
pub struct Indexer<M> {
    pub(crate) base: String,
    /// The `Cookie` header; none when the site takes no cookie.
    cookie: Option<String>,
    agent: Option<String>,
    pub(crate) caps: Caps,
    pub(crate) site: M,
}

impl<M: Site> Indexer<M> {
    /// The settings a [`Spec`] requires are checked by it (Prowlarr's validators).
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> Indexer<M> {
        Indexer {
            base,
            cookie: M::COOKIE.then(|| cookie_header(get("cookie"))),
            agent: M::AGENT.then(|| get("userAgent").to_string()),
            caps: M::caps(),
            site: M::new(&get),
        }
    }

    pub fn search_url(&self, q: &Query) -> Option<String> {
        M::search_url(self, q)
    }
}

impl<M: Site> crate::Tracker for Indexer<M> {
    caps_and_base!();
    fn search<'a>(&'a self, session: &'a mut Session, query: &'a Query, clock: Clock<'a>) -> TrackerRun<'a> {
        single::search(self, M::SPEC.name, session, query, clock)
    }

    /// A torrent's file, fetched with the cookie (not the agent: observed IPTorrents' and
    /// PiXELHD's `rows`).
    fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> Option<TrackerRun<'a>> {
        let cookie = self.cookie.clone()?;
        Some(TrackerRun::no_login(GrabRun::with_cookie(cookie, link), session))
    }
}

/// One request, its redirects followed with the cookie and agent.
impl<M: Site> OneRequest for Indexer<M> {
    fn request(&self, q: &Query) -> Option<Request> {
        let mut request = single::get(M::search_url(self, q)?, M::ACCEPT);
        request.headers.extend(self.cookie.iter().map(|c| ("Cookie".to_string(), c.clone())));
        request.headers.extend(self.agent.iter().map(|a| ("User-Agent".to_string(), a.clone())));
        Some(request)
    }
    fn asks(&self, status: u16) -> u32 {
        M::asks(status)
    }
    fn reads(&self, resp: &Response) -> bool {
        M::reads(resp)
    }
    fn read(&self, resp: Response, _: Urls<'_>, q: &Query, clock: &Clock<'_>) -> Result<Outcome, SearchError> {
        M::read(self, resp, q, clock)
    }
}

/// The cookie setting as the `Cookie` header Prowlarr sends (observed `cookie-*`): the
/// `name=value` parts between `;`, trimmed, split at the first `=`; a part without `=` dropped; a
/// name given twice takes the last value at the first one's place; a `Set-Cookie` attribute's
/// name ([`COOKIE_ATTRIBUTES`], any case) dropped (observed BitHDTV `cookie-attrs`).
pub(crate) fn cookie_header(cookie: &str) -> String {
    let mut pairs: Vec<(&str, &str)> = Vec::new();
    for part in cookie.split(';') {
        let Some((name, value)) = part.split_once('=') else { continue };
        let (name, value) = (net_trim(name), net_trim(value));
        if COOKIE_ATTRIBUTES.iter().any(|a| a.eq_ignore_ascii_case(name)) {
            continue;
        }
        match pairs.iter_mut().find(|(n, _)| *n == name) {
            Some(p) => p.1 = value,
            None => pairs.push((name, value)),
        }
    }
    pairs.iter().map(|(n, v)| format!("{n}={v}")).collect::<Vec<_>>().join("; ")
}

/// The names a pasted cookie may carry that are a `Set-Cookie`'s attributes, not cookies:
/// Prowlarr's cookie reader leaves them out (read in its `CookieUtil`).
const COOKIE_ATTRIBUTES: &[&str] = &[
    "comment",
    "commenturl",
    "discord",
    "domain",
    "expires",
    "max-age",
    "path",
    "port",
    "secure",
    "version",
    "httponly",
    "samesite",
];
