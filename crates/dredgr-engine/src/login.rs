//! Login: the session a caller keeps per indexer, and the login flow the search runs when the
//! site turns it away.
//!
//! Observed in Prowlarr 2.7.0 (`cargo xtask login`, `docs/research/prowlarr-observed.md`): the
//! search request is always sent first. Only when its answer is not 2xx, or is an HTML page where
//! JSON was expected, does Prowlarr log in, once, and send the same request again. Logging in
//! starts from an empty cookie jar; the login answer's redirects are followed; the final page is
//! checked against `login.error`; `login.test` is never requested.
//!
//! The flow is a step machine like the search and runs inside it: `LoginFlow::start`
//! gives the first request, `LoginFlow::feed` takes each answer and gives the next request or
//! says the login is done. Cookies live in the caller's [`Session`].

use std::fmt;

use crate::css;
use crate::date::Clock;
use crate::definition::{Definition, ErrorCheck, Selector, Tpl};
use crate::encoding::Encoding;
use crate::filter::Env;
use crate::html::{DOCUMENT, Document, NodeId};
use crate::release::resolve_url;
use crate::search::{Config, Method, Request, Response, uri_normalize};
use crate::template::Context;

/// Redirects followed after one login request. **Probe**: Prowlarr's limit (a chain of two was
/// followed).
const MAX_REDIRECTS: u32 = 10;

/// The cookies of one indexer, kept by the caller between searches and across restarts, and the
/// login page kept for its next login, with the captcha it shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Session {
    cookies: Vec<(String, String)>,
    pending: Option<Box<PendingLogin>>,
}

/// A `form` login's page, fetched and kept for the next login: by
/// [`crate::search::CompiledDefinition::captcha`], or by a login that found a captcha on it. The
/// next login submits its form with the cookies it came with, without asking for the page again,
/// and with the answer to its captcha (observed 2026-11-15, `cargo xtask login`, `cap-*`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingLogin {
    url: String,
    body: Vec<u8>,
    /// The page's `Content-Type`, which says how its text is read (`Encoding::page`).
    content_type: Option<String>,
    cookies: Vec<(String, String)>,
    captcha: Option<CaptchaImage>,
    answer: Option<String>,
}

impl PendingLogin {
    /// A login page a tracker written in code fetched (LostFilm's): its address, bytes,
    /// `Content-Type`, the cookies it and its captcha came with, and the captcha, not yet
    /// answered. Kept with [`Session::keep_pending`]; the tracker's next login sends what it
    /// needs of it ([`PendingLogin::answer`], [`PendingLogin::cookies`]).
    pub fn new(
        url: String,
        body: Vec<u8>,
        content_type: Option<String>,
        cookies: Vec<(String, String)>,
        captcha: Option<CaptchaImage>,
    ) -> PendingLogin {
        PendingLogin { url, body, content_type, cookies, captcha, answer: None }
    }

    pub fn captcha(&self) -> Option<&CaptchaImage> {
        self.captcha.as_ref()
    }

    /// The answer given to the captcha ([`Session::answer_captcha`]), if any.
    pub fn answer(&self) -> Option<&str> {
        self.answer.as_deref()
    }

    /// The cookies the page and its captcha came with: the login that answers it sends them.
    pub fn cookies(&self) -> &[(String, String)] {
        &self.cookies
    }
}

/// A captcha image as the site sent it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptchaImage {
    /// The answer's `Content-Type` (`image/gif`); empty when it had none.
    pub content_type: String,
    pub data: Vec<u8>,
}

impl Session {
    pub fn new() -> Session {
        Session::default()
    }

    /// A session with these cookies, in the order they were set (for restoring a saved one).
    pub fn from_cookies(cookies: Vec<(String, String)>) -> Session {
        Session { cookies, pending: None }
    }

    /// The captcha waiting for an answer: the next login cannot be sent without one.
    pub fn captcha(&self) -> Option<&CaptchaImage> {
        self.pending.as_ref().filter(|p| p.answer.is_none()).and_then(|p| p.captcha.as_ref())
    }

    /// What makes the waiting captcha the one it is, for a caller to tell whether an answer
    /// belongs to the image a user saw: the kept page's address and bytes, its cookies
    /// and the image, each fed to `part`; nothing is fed when no captcha waits.
    pub fn captcha_identity(&self, mut part: impl FnMut(&[u8])) {
        if let Some(p) = self.pending.as_ref().filter(|p| p.answer.is_none())
            && let Some(c) = &p.captcha
        {
            part(p.url.as_bytes());
            part(&p.body);
            for (k, v) in &p.cookies {
                part(k.as_bytes());
                part(v.as_bytes());
            }
            part(c.content_type.as_bytes());
            part(&c.data);
        }
    }

    /// Answer the kept login page's captcha; the next login sends it. False when no captcha is
    /// kept (the answer is then dropped: it belongs to one image).
    pub fn answer_captcha(&mut self, text: &str) -> bool {
        match self.pending.as_mut().filter(|p| p.captcha.is_some()) {
            Some(p) => {
                p.answer = Some(text.to_string());
                true
            }
            None => false,
        }
    }

    pub fn take_pending(&mut self) -> Option<PendingLogin> {
        self.pending.take().map(|b| *b)
    }

    /// Keep this login page for the next login, in place of any kept before.
    pub fn keep_pending(&mut self, pending: PendingLogin) {
        self.pending = Some(Box::new(pending));
    }

    pub fn cookies(&self) -> &[(String, String)] {
        &self.cookies
    }

    pub fn is_empty(&self) -> bool {
        self.cookies.is_empty()
    }

    pub(crate) fn set_cookies(&mut self, cookies: Vec<(String, String)>) {
        self.cookies = cookies;
    }

    /// Drop the cookies (a kept login page stays).
    pub fn clear(&mut self) {
        self.cookies.clear();
    }

    /// Set a cookie: an existing one keeps its place, a new one goes last (observed: a cookie
    /// set by the login page came before the one set by the login answer).
    pub fn set(&mut self, name: &str, value: &str) {
        match self.cookies.iter_mut().find(|(n, _)| n == name) {
            Some(slot) => slot.1 = value.to_string(),
            None => self.cookies.push((name.to_string(), value.to_string())),
        }
    }

    /// The `Cookie` header value, if there are cookies.
    pub fn header(&self) -> Option<String> {
        if self.cookies.is_empty() {
            return None;
        }
        Some(self.cookies.iter().map(|(n, v)| format!("{n}={v}")).collect::<Vec<_>>().join("; "))
    }

    /// Take the cookies of `Set-Cookie` headers. A cookie with `Max-Age` of zero or less is
    /// removed. **Probe**: `Expires`, `Domain` and `Path` are not looked at; every cookie applies
    /// to the whole site.
    pub fn absorb(&mut self, headers: &[(String, String)]) {
        for (name, value) in headers {
            if !name.eq_ignore_ascii_case("set-cookie") {
                continue;
            }
            let mut parts = value.split(';');
            let Some((n, v)) = parts.next().and_then(|p| p.split_once('=')) else { continue };
            let (n, v) = (n.trim(), v.trim());
            if n.is_empty() {
                continue;
            }
            let expired = parts.any(|a| {
                let (k, val) = a.split_once('=').unwrap_or((a, ""));
                k.trim().eq_ignore_ascii_case("max-age") && val.trim().parse::<i64>().is_ok_and(|s| s <= 0)
            });
            if expired {
                self.cookies.retain(|(have, _)| have != n);
            } else {
                self.set(n, v);
            }
        }
    }

    /// Replace the cookies with a `Cookie` header text as a user pasted it (`a=1; b=2`).
    pub fn set_header_text(&mut self, text: &str) {
        self.cookies.clear();
        for piece in text.split(';').map(str::trim).filter(|p| !p.is_empty()) {
            let (n, v) = piece.split_once('=').unwrap_or((piece, ""));
            self.set(n.trim(), v.trim());
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginError {
    /// The site answered the login with a status other than 2xx (observed: reported as an HTTP
    /// failure, before any `error` check).
    Status(u16),
    /// An `error` check matched; the message as Prowlarr would show it.
    Rejected(String),
    /// The `form` login's page has no form matching `login.form`.
    NoForm(String),
    /// `login.selectors`: the login page has no element matching an input's selector.
    NoInput(String),
    /// `login.selectors`: the element an input's selector finds has no `name`.
    UnnamedInput(String),
    /// Too many redirects (more than 10), or a redirect without a `Location`.
    Redirects(String),
    /// The login page shows a captcha and no answer has been given for it: the page and the
    /// image are kept in the session ([`Session::captcha`]) for the next login.
    Captcha,
    /// A template, selector or filter failed.
    Definition(String),
}

impl fmt::Display for LoginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoginError::Status(s) => write!(f, "the site answered the login with HTTP {s}"),
            LoginError::Rejected(m) => write!(f, "login failed: {m}"),
            LoginError::NoForm(sel) => write!(f, "login page has no form matching `{sel}`"),
            LoginError::NoInput(sel) => write!(f, "login page has no input matching `{sel}`"),
            LoginError::UnnamedInput(sel) => write!(f, "the login page's input matching `{sel}` has no name"),
            LoginError::Redirects(m) => write!(f, "login redirects: {m}"),
            LoginError::Captcha => write!(
                f,
                "the site asks for a captcha: answer it in the indexer's settings, then the next login sends it"
            ),
            LoginError::Definition(m) => write!(f, "definition: {m}"),
        }
    }
}

pub(crate) struct LoginEnv<'a> {
    pub def: &'a Definition,
    /// The definition's encoding: login pages are read and form bodies written in it.
    pub encoding: &'static Encoding,
    pub config: &'a Config,
    pub ctx: &'a dyn Context,
    pub clock: Clock<'a>,
}

impl LoginEnv<'_> {
    fn render(&self, t: &Tpl) -> Result<String, LoginError> {
        t.render(self.ctx).map_err(|e| LoginError::Definition(format!("template `{}`: {}", t.as_str(), e.0)))
    }

    /// The headers every login request carries: the search's, then the login block's
    /// (observed: the search headers go with the login requests). **Probe**: `login.headers`.
    fn headers(&self) -> Result<Vec<(String, String)>, LoginError> {
        let mut out = Vec::new();
        let login_headers = self.def.login.as_ref().map(|l| l.headers.as_slice()).unwrap_or_default();
        for (name, values) in self.def.search.headers.iter().chain(login_headers) {
            for v in values {
                out.push((name.clone(), self.render(v)?));
            }
        }
        Ok(out)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// `form`: fetching the page that holds the form.
    Landing,
    /// `form`: fetching the captcha image the page shows.
    CaptchaImage,
    /// Sending the login itself (or following its redirects).
    Submit,
}

#[derive(Debug)]
pub(crate) struct LoginFlow {
    phase: Phase,
    /// The request in flight, for following redirects.
    current: Request,
    /// `Referer` of every request of this phase.
    referer: String,
    headers: Vec<(String, String)>,
    redirects: u32,
    /// The `get` method: a redirect answering the login is its final answer, not followed.
    keep_redirect: bool,
    /// Only fetch the login page and its captcha, keep them in the session and stop
    /// ([`crate::search::CompiledDefinition::captcha`]).
    challenge_only: bool,
    /// The login page, while its captcha image is fetched.
    landing: Option<(String, Vec<u8>, Option<String>)>,
    /// `form`: the login page's address as written, when no redirect led elsewhere.
    page_url: Option<String>,
}

fn request(
    method: Method,
    url: String,
    body: Option<String>,
    headers: &[(String, String)],
    referer: &str,
    session: &Session,
) -> Request {
    let mut h = headers.to_vec();
    h.push(("Referer".into(), referer.to_string()));
    if let Some(c) = session.header() {
        // As on search requests: a `Cookie` header of the definition's own goes after the
        // session's cookies in one header (observed 2026-11-14, `cargo xtask corpus`, eztvl: the
        // login's redirect carried `<session>; sort_no=100; ...`).
        match h.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case("cookie")) {
            Some((_, v)) => *v = format!("{c}; {v}"),
            None => h.push(("Cookie".into(), c)),
        }
    }
    Request { method, url: uri_normalize(&url), headers: h, body }
}

/// `name=value&...` as a login sends it, in the definition's encoding (observed 2026-11-15,
/// `cargo xtask login`, `enc-*` and `form-names`): values form-encoded as query inputs
/// are, with the encoding's best fit and `?` for the rest (`pa ss&word` went out as
/// `pa+ss%26word`, `Ü` as `U` on a windows-1251 site), whether typed in the settings, written
/// in the definition or read from the login page; names as [`Encoding::push_form_name`] writes
/// them.
fn encode_pairs(pairs: &[(String, String)], encoding: &Encoding) -> String {
    let mut out = String::new();
    for (k, v) in pairs {
        if !out.is_empty() {
            out.push('&');
        }
        encoding.push_form_name(k, &mut out);
        out.push('=');
        encoding.push_url_encoded(v, &mut out);
    }
    out
}

/// A login page's text: decoded by the definition's encoding, whatever the page's
/// `Content-Type` says (observed: a windows-1251 page sent as `charset=utf-8`, as
/// `charset=windows-1251` and without a charset read the same), as search pages are,
/// unless the page says UTF-8 and is ([`Encoding::page`]).
fn page_text<'b>(encoding: &Encoding, body: &'b [u8], content_type: Option<&str>) -> std::borrow::Cow<'b, str> {
    encoding.page(body, content_type)
}

impl LoginFlow {
    /// Start a login. `Ok(None)` is a login that needs no request (`cookie`); it is done.
    pub(crate) fn start(env: &LoginEnv<'_>, session: &mut Session) -> Result<Option<(LoginFlow, Request)>, LoginError> {
        let login = env.def.login.as_ref().expect("a definition with a login block");
        let method = login.method.as_deref().unwrap_or_default();
        if method == "cookie" {
            session.set_header_text(&cookie_setting(env)?);
            return Ok(None);
        }
        // A kept login page: its form is submitted right away, with the cookies it came
        // with (observed, `cap-ok`, `cap-retry`: no request for the page, `pre=1; capsess=c7` from
        // the page and the image). One whose captcha has no answer is dropped and the login starts
        // afresh, so that it meets the captcha again (a new image kept) or, when the site no
        // longer shows one, logs in (dredgr's own rule; Prowlarr submits it with the field empty,
        // which the site turns away: `verify/EXPLAINED.toml`).
        if method == "form"
            && let Some(p) = session.pending.take()
            && (p.captcha.is_none() || p.answer.is_some())
        {
            session.cookies = p.cookies.clone();
            let mut flow = LoginFlow::new(
                Phase::Submit,
                Request { method: Method::Get, url: p.url.clone(), headers: Vec::new(), body: None },
                p.url.clone(),
                env.headers()?,
            );
            let doc = Document::parse(&page_text(env.encoding, &p.body, p.content_type.as_deref()));
            let req = flow.form_submit(env, session, &doc, &p.url, p.answer.as_deref())?;
            flow.current = req.clone();
            return Ok(Some((flow, req)));
        }
        Self::start_fresh(env, session, false)
    }

    /// Start a `form` login that only fetches the login page and the captcha it shows, keeps
    /// them in `session` and stops (what Prowlarr's `checkCaptcha` does, observed: the page, then
    /// the image with the page's cookies and the page as `Referer`; a page without a captcha is
    /// kept as well and the next login submits it, `cap-noimg`).
    pub(crate) fn start_challenge(
        env: &LoginEnv<'_>,
        session: &mut Session,
    ) -> Result<(LoginFlow, Request), LoginError> {
        let login = env.def.login.as_ref().expect("a definition with a login block");
        if login.method.as_deref() != Some("form") || login.captcha.is_none() {
            return Err(LoginError::Definition("only a `form` login with a captcha has one to fetch".into()));
        }
        session.pending = None;
        Ok(Self::start_fresh(env, session, true)?.expect("a form login sends a request"))
    }

    fn new(phase: Phase, current: Request, referer: String, headers: Vec<(String, String)>) -> LoginFlow {
        LoginFlow {
            phase,
            current,
            referer,
            headers,
            redirects: 0,
            keep_redirect: false,
            challenge_only: false,
            landing: None,
            page_url: None,
        }
    }

    fn start_fresh(
        env: &LoginEnv<'_>,
        session: &mut Session,
        challenge_only: bool,
    ) -> Result<Option<(LoginFlow, Request)>, LoginError> {
        let login = env.def.login.as_ref().expect("a definition with a login block");
        let sitelink = &env.config.sitelink;
        let method = login.method.as_deref().unwrap_or_default();
        // Observed: the login starts from an empty cookie jar, which holds the definition's
        // `login.cookies` on the `form` and `post` methods (observed 2026-11-15, `cargo xtask
        // login`, `cookies-*`: `JAVA=OK; lang=en` went with the login page, the login and
        // its redirect, and stayed for the searches after, the site's own cookies after them and
        // one of the same name in its place; a `get` login and the `cookie` method sent none).
        session.clear();
        if matches!(method, "form" | "post") {
            for (name, value) in fixed_cookies(&login.cookies) {
                session.set(name, value);
            }
        }
        let headers = env.headers()?;
        let path = match &login.path {
            Some(p) => env.render(p)?,
            None => String::new(),
        };
        let url = resolve_url(sitelink, &path);
        let mut page_url = None;
        let (phase, req) = match method {
            "form" => {
                // An empty query is dropped from the request for the login page, while the page
                // keeps its address as written, which the login's requests send as `Referer`
                // (observed 2026-11-15, `cargo xtask corpus`, drugari: `path: login.php?` was asked
                // as `/login.php`, the login sent `Referer: .../login.php?`). **Probe**: the same on
                // other login requests.
                let mut sent = url.clone();
                if sent.ends_with('?') && sent.matches('?').count() == 1 {
                    sent.pop();
                }
                page_url = Some(url);
                (Phase::Landing, request(Method::Get, sent, None, &headers, sitelink, session))
            }
            "get" | "post" => {
                let pairs = render_inputs(env, &login.inputs)?;
                let encoded = encode_pairs(&pairs, env.encoding);
                let req = if method == "get" {
                    // The inputs always follow a `?`, also when the path has a query of its own,
                    // and a path with a query gets the `?` even without inputs (observed
                    // 2026-11-14: `cargo xtask login`, `getq-inputs`, sent
                    // `api/torrents?sort=new&dir=desc?per_page=1`; `cargo xtask corpus`,
                    // abnormal-api, `Search?name=test&resultByPage=1?`; 0dayfiles-api,
                    // `api/torrents` without inputs, no `?`).
                    let mut url = url;
                    if !encoded.is_empty() || url.contains('?') {
                        url.push('?');
                        url.push_str(&encoded);
                    }
                    request(Method::Get, url, None, &headers, sitelink, session)
                } else {
                    request(Method::Post, url, Some(encoded), &headers, sitelink, session)
                };
                (Phase::Submit, req)
            }
            other => return Err(LoginError::Definition(format!("login method `{other}`"))),
        };
        let mut flow = LoginFlow::new(phase, req.clone(), sitelink.clone(), headers);
        flow.keep_redirect = method == "get";
        flow.challenge_only = challenge_only;
        flow.page_url = page_url;
        Ok(Some((flow, req)))
    }

    /// Take the answer to the last request (its cookies already in `session`). `Ok(None)` means
    /// the login is done and the search can be sent again.
    pub(crate) fn feed(
        &mut self,
        env: &LoginEnv<'_>,
        session: &mut Session,
        resp: &Response,
    ) -> Result<Option<Request>, LoginError> {
        // A `get` login's redirect is not followed: its cookies are kept and its own body is what
        // the `error` checks see (observed 2026-11-13, `cargo xtask corpus`: 13city-api and every
        // other `get` login sent no request to the `Location` of a 302, searched again with the
        // cookie it set, and polishtracker-api's `:root:not(:contains(...))` failed the login on
        // the empty body). `post` and `form` logins follow (observed, `cargo xtask login`).
        // **Probe**: a `get` login answered outside 2xx and 3xx.
        let redirect = (300..400).contains(&resp.status);
        if redirect && self.keep_redirect {
            return self.finish(env, resp);
        }
        if redirect {
            let Some(location) = resp.header("location") else {
                return Err(LoginError::Redirects(format!("HTTP {} without Location", resp.status)));
            };
            self.redirects += 1;
            if self.redirects > MAX_REDIRECTS {
                return Err(LoginError::Redirects(format!("more than {MAX_REDIRECTS}")));
            }
            let url = resolve_url(&self.current.url, location);
            // **Probe**: 307 and 308 keep the method and body, as HTTP says; the others become a
            // GET (observed for 302 and 303).
            let (method, body) = if matches!(resp.status, 307 | 308) {
                (self.current.method, self.current.body.clone())
            } else {
                (Method::Get, None)
            };
            let req = request(method, url, body, &self.headers, &self.referer, session);
            self.current = req.clone();
            return Ok(Some(req));
        }
        if !(200..300).contains(&resp.status) {
            return Err(LoginError::Status(resp.status));
        }
        if self.phase == Phase::Submit {
            return self.finish(env, resp);
        }
        if self.phase == Phase::CaptchaImage {
            // Kept with the page and every cookie so far, the image's own among them (observed,
            // `cap-retry`: the login after the failed one sent `pre=1; capsess=c7`). **Probe**:
            // an image answered outside 2xx (fails the login here, as any login request does).
            let (url, body, page_type) = self.landing.take().expect("the login page");
            let content_type = resp.header("content-type").unwrap_or("").to_string();
            let captcha = Some(CaptchaImage { content_type, data: resp.body.clone() });
            session.pending = Some(Box::new(PendingLogin {
                url,
                body,
                content_type: page_type,
                cookies: session.cookies.clone(),
                captcha,
                answer: None,
            }));
            // Observed, `cap-none`, `cap-blind`, `cap-ok`'s search, `cap-test`: a login that meets
            // a captcha stops after the image ("Found captcha during automatic login, aborting").
            return if self.challenge_only { Ok(None) } else { Err(LoginError::Captcha) };
        }
        let landing = match self.page_url.take() {
            Some(u) if self.redirects == 0 => u,
            _ => self.current.url.clone(),
        };
        let text = page_text(env.encoding, &resp.body, resp.header("content-type"));
        let doc = Document::parse(&text);
        if let Some(src) = captcha_source(env, &doc)? {
            let url = resolve_url(&landing, &src);
            let req = request(Method::Get, url, None, &self.headers, &landing, session);
            self.landing = Some((landing.clone(), resp.body.clone(), resp.header("content-type").map(str::to_string)));
            self.phase = Phase::CaptchaImage;
            self.referer = landing;
            self.redirects = 0;
            self.current = req.clone();
            return Ok(Some(req));
        }
        if self.challenge_only {
            session.pending = Some(Box::new(PendingLogin {
                url: landing,
                body: resp.body.clone(),
                content_type: resp.header("content-type").map(str::to_string),
                cookies: session.cookies.clone(),
                captcha: None,
                answer: None,
            }));
            return Ok(None);
        }
        // Observed, `cap-noimg-noinput`: without a captcha on the page no field is added for it.
        let req = self.form_submit(env, session, &doc, &landing, None)?;
        self.phase = Phase::Submit;
        self.referer = landing;
        self.redirects = 0;
        self.current = req.clone();
        Ok(Some(req))
    }

    fn finish(&self, env: &LoginEnv<'_>, resp: &Response) -> Result<Option<Request>, LoginError> {
        let doc = Document::parse(&page_text(env.encoding, &resp.body, resp.header("content-type")));
        let login = env.def.login.as_ref().expect("login block");
        match check_errors(env, &login.error, &doc)? {
            Some(message) => Err(LoginError::Rejected(message)),
            None => Ok(None),
        }
    }

    /// The `form` login's submission, built from the form on the landing page (observed):
    /// the form's `input` elements in document order, checkboxes and radios only when checked,
    /// with the definition's inputs replacing a field of the same name in place and the others
    /// appended. `select`, `textarea` and `button` elements are not sent, nor `disabled` inputs
    /// or inputs without a `name`; an empty name is sent as one (`=e1`); a name twice is one field
    /// in the first one's place with the last one's value; a checked checkbox without a value is
    /// sent empty, an `image` input empty too (observed 2026-11-15, `cargo xtask login`,
    /// `sel-dupfield`, `sel-formkinds`, `sel-unnamed`). **Probe**: the form's own `method`.
    /// The captcha's answer, when given, goes in after the configured and selector inputs, in
    /// place of a field of its name or else appended (observed, `cap-ok`: `code=XK7P2` in the
    /// form's place; `cap-noinput`: after `keeplogged=1`); with `login.selectors` its `input` is
    /// a selector as the other keys are (`cap-sel`: `cap_code_9f3=XK7P2`). **Probe**: its place
    /// against selector inputs the form lacks.
    fn form_submit(
        &self,
        env: &LoginEnv<'_>,
        session: &Session,
        doc: &Document,
        landing: &str,
        answer: Option<&str>,
    ) -> Result<Request, LoginError> {
        let login = env.def.login.as_ref().expect("login block");
        let default_form;
        let form_sel = match login.form.as_ref().and_then(|s| s.css()) {
            Some(c) => c,
            None if login.form.as_ref().is_some_and(|s| s.contains("{{")) => {
                return Err(LoginError::Definition("templated login.form".into()));
            }
            None => {
                default_form = css::Selector::new("form").expect("valid");
                &default_form
            }
        };
        let form_text = login.form.as_deref().unwrap_or("form").to_string();
        let form = form_sel.select_first(doc, DOCUMENT).ok_or(LoginError::NoForm(form_text))?;
        let inputs = css::Selector::new("input").expect("valid");
        let mut fields: Vec<(String, String)> = Vec::new();
        let put = |fields: &mut Vec<(String, String)>, name: &str, value: String| match fields
            .iter_mut()
            .find(|(n, _)| n == name)
        {
            Some(slot) => slot.1 = value,
            None => fields.push((name.to_string(), value)),
        };
        for el in inputs.select_all(doc, form) {
            let Some(name) = doc.attr(el, "name") else { continue };
            if doc.attr(el, "disabled").is_some() {
                continue;
            }
            let kind = doc.attr(el, "type").unwrap_or("text").to_ascii_lowercase();
            if matches!(kind.as_str(), "checkbox" | "radio") && doc.attr(el, "checked").is_none() {
                continue;
            }
            put(&mut fields, name, doc.attr(el, "value").unwrap_or("").to_string());
        }
        for (key, value) in render_inputs(env, &login.inputs)? {
            if !login.selectors {
                put(&mut fields, &key, value);
                continue;
            }
            // `login.selectors`: the key is a CSS selector and the field is the `name` of the
            // first element it finds anywhere on the page, whatever its kind and whether or not
            // the form holds it (observed 2026-11-15, `cargo xtask login`, `sel-*`: an
            // element outside the form, a `select`, a `textarea` and a `div` each gave their name;
            // two matches, the first). A name without an element (the unchecked `keep`) is
            // appended, as a configured name the form lacks is; an empty name is sent as one
            // (`=extraval`). No element fails the login (Prowlarr: "No input found using selector
            // #extra"), and so does an element without `name` (Prowlarr: "Value cannot be null").
            put(&mut fields, selected_name(doc, &key)?, value);
        }
        // Selector inputs after the configured ones, each in place of a field of its name
        // (observed, `sel-ok`: `uufl` kept its place in the form).
        for (name, sel) in &login.selector_inputs {
            let value = select_value(env, doc, sel)?;
            put(&mut fields, name, value);
        }
        if let (Some(answer), Some(c)) = (answer, &login.captcha) {
            let name = if login.selectors { selected_name(doc, &c.input)? } else { c.input.as_str() };
            put(&mut fields, name, answer.to_string());
        }
        let mut url = match &login.submit_path {
            Some(p) => resolve_url(landing, &env.render(p)?),
            None => resolve_url(landing, doc.attr(form, "action").unwrap_or("")),
        };
        if !login.get_selector_inputs.is_empty() {
            let mut pairs = Vec::new();
            for (name, sel) in &login.get_selector_inputs {
                pairs.push((name.clone(), select_value(env, doc, sel)?));
            }
            url.push(if url.contains('?') { '&' } else { '?' });
            url.push_str(&encode_pairs(&pairs, env.encoding));
        }
        Ok(request(Method::Post, url, Some(encode_pairs(&fields, env.encoding)), &self.headers, landing, session))
    }
}

fn selected_name<'d>(doc: &'d Document, key: &str) -> Result<&'d str, LoginError> {
    let sel =
        css::Selector::new(key).map_err(|e| LoginError::Definition(format!("login input selector `{key}`: {e}")))?;
    let el = sel.select_first(doc, DOCUMENT).ok_or_else(|| LoginError::NoInput(key.to_string()))?;
    doc.attr(el, "name").ok_or_else(|| LoginError::UnnamedInput(key.to_string()))
}

/// The `src` of the captcha image the login page shows, if the definition has a captcha and the
/// page shows it (observed, `cap-noimg`: a page without it logs in as any other). **Probe**: an
/// image without `src` (the page's own address is asked then).
fn captcha_source(env: &LoginEnv<'_>, doc: &Document) -> Result<Option<String>, LoginError> {
    let Some(c) = env.def.login.as_ref().and_then(|l| l.captcha.as_ref()) else { return Ok(None) };
    let sel = css::Selector::new(&c.selector)
        .map_err(|e| LoginError::Definition(format!("login.captcha selector `{}`: {e}", c.selector)))?;
    Ok(sel.select_first(doc, DOCUMENT).map(|el| doc.attr(el, "src").unwrap_or("").to_string()))
}

/// The cookies of `login.cookies` entries, as Prowlarr reads them (observed 2026-11-15, `cargo
/// xtask login`, `cookies-odd`, `cookies-odd2` and `cookies-tpl`): every run of
/// `name=value` in an entry is a cookie, the name and the value each at least one character, the
/// name without `=`, the value with it (`h=x=y`); whitespace, `;`, `,`, `"` and `\` end either
/// (`a=1 b=2`, `c=3;d=4` and `f=6,g=7` give two cookies each, `o=a"b` gives `o=a`, `t=a\b`
/// gives `t=a`; `noequals`, `e = 5`, `=k`, `l=`, `p="x` and `"s"=1` give none). Templates are
/// not rendered (`u={{ .Config.username }}` went out as `u={{`). **Probe**: `\` in a name,
/// whitespace other than space and tab.
pub(crate) fn fixed_cookies(entries: &[String]) -> Vec<(&str, &str)> {
    let ends = |c: char| c.is_ascii_whitespace() || matches!(c, ';' | ',' | '"' | '\\');
    let mut out = Vec::new();
    for entry in entries {
        let mut rest = entry.as_str();
        while !rest.is_empty() {
            let name_len = rest.find(|c: char| ends(c) || c == '=').unwrap_or(rest.len());
            let after = &rest[name_len..];
            if name_len > 0 && after.starts_with('=') {
                let value = &after[1..];
                let value_len = value.find(ends).unwrap_or(value.len());
                if value_len > 0 {
                    out.push((&rest[..name_len], &value[..value_len]));
                    rest = &value[value_len..];
                    continue;
                }
            }
            let step = rest.chars().next().map_or(1, char::len_utf8);
            rest = &rest[step..];
        }
    }
    out
}

/// Why Prowlarr could never log in with these `login.cookies`, if it could not (observed
/// 2026-11-15: a name starting with `$` failed every login, "The 'Name'='$z' part of the
/// cookie is invalid"; a value with `ä` or `日本` failed every request, "Request headers must
/// contain only ASCII characters"). **Probe**: control characters (refused with them).
pub(crate) fn fixed_cookies_refused(entries: &[String]) -> Option<String> {
    for (name, value) in fixed_cookies(entries) {
        if name.starts_with('$') {
            return Some(format!("login.cookies name `{name}` (Prowlarr refuses names starting with `$`)"));
        }
        if !name.chars().chain(value.chars()).all(|c| c.is_ascii_graphic()) {
            return Some(format!("login.cookies cookie `{name}={value}` outside printable ASCII"));
        }
    }
    None
}

/// The `cookie` method's cookie text: its rendered `cookie` input. **Probe**: other inputs.
fn cookie_setting(env: &LoginEnv<'_>) -> Result<String, LoginError> {
    let login = env.def.login.as_ref().expect("login block");
    match login.inputs.iter().find(|(n, _)| n == "cookie") {
        Some((_, t)) => env.render(t),
        None => Ok(String::new()),
    }
}

/// The login's inputs, rendered. **Probe**: whether inputs that render empty are sent (they are).
fn render_inputs(env: &LoginEnv<'_>, inputs: &[(String, Tpl)]) -> Result<Vec<(String, String)>, LoginError> {
    inputs.iter().map(|(k, v)| Ok((k.clone(), env.render(v)?))).collect()
}

fn compiled<'s>(sel: &'s crate::definition::Sel) -> Result<std::borrow::Cow<'s, css::Selector>, LoginError> {
    match sel.css() {
        Some(c) => Ok(std::borrow::Cow::Borrowed(c)),
        None => {
            Err(LoginError::Definition(format!("templated selector `{}` is not supported here", sel.text.as_str())))
        }
    }
}

fn select_value(env: &LoginEnv<'_>, doc: &Document, sel: &Selector) -> Result<String, LoginError> {
    let value = if let Some(t) = &sel.text {
        env.render(t)?
    } else if let Some(s) = &sel.selector {
        let found = compiled(s)?.select_first(doc, DOCUMENT);
        // The attribute name is not a template (observed in the search flow).
        match (found, &sel.attribute) {
            (Some(el), Some(a)) => doc.attr(el, a).unwrap_or("").to_string(),
            (Some(el), None) => element_text(doc, el),
            (None, _) => String::new(),
        }
    } else {
        String::new()
    };
    // Filters run in the definition's encoding (observed: `urlencode` in a selector input
    // wrote windows-1251 bytes).
    let env2 = Env { ctx: env.ctx, clock: env.clock, encoding: env.encoding };
    let mut value = value;
    for f in &sel.filters {
        let c =
            f.compiled.as_ref().ok_or_else(|| LoginError::Definition(format!("filter {} did not compile", f.name)))?;
        value = c.apply(value, &env2).map_err(|e| LoginError::Definition(e.to_string()))?;
    }
    Ok(value)
}

/// An element's text as error messages show it: trimmed (observed: `<b>Login failed:</b>
/// <span>Wrong password</span>` gave `Login failed: Wrong password`).
fn element_text(doc: &Document, el: NodeId) -> String {
    doc.text(el).trim().to_string()
}

pub(crate) fn check_errors(
    env: &LoginEnv<'_>,
    checks: &[ErrorCheck],
    doc: &Document,
) -> Result<Option<String>, LoginError> {
    for check in checks {
        let Some(el) = compiled(&check.selector)?.select_first(doc, DOCUMENT) else { continue };
        let message = match &check.message {
            Some(m) if m.text.is_some() || m.selector.is_some() => select_value(env, doc, m)?,
            _ => element_text(doc, el),
        };
        return Ok(Some(message));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookies_keep_their_place_and_expire() {
        let mut s = Session::new();
        s.absorb(&[("Set-Cookie".into(), "pre=1; path=/".into())]);
        s.absorb(&[("set-cookie".into(), "sid=good1; path=/; HttpOnly".into()), ("Set-Cookie".into(), "pre=2".into())]);
        assert_eq!(s.header().as_deref(), Some("pre=2; sid=good1"));
        s.absorb(&[("Set-Cookie".into(), "pre=; Max-Age=0".into())]);
        assert_eq!(s.header().as_deref(), Some("sid=good1"));
        s.set_header_text(" sid=good1;  theme=dark ;");
        assert_eq!(s.header().as_deref(), Some("sid=good1; theme=dark"));
        s.clear();
        assert_eq!(s.header(), None);
    }

    /// Each entry as Prowlarr read it (the probes `cookies-odd`, `cookies-odd2`, `cookies-tpl`).
    #[test]
    fn fixed_cookies_as_observed() {
        let entries: Vec<String> = [
            "JAVA=OK",
            "a=1 b=2",
            "c=3;d=4",
            "noequals",
            "e = 5",
            "f=6,g=7",
            "h=x=y",
            " i=9",
            "j=\"q\"",
            "=k",
            "l=",
            "m=1\tn=2",
            "u={{ .Config.username }}",
            "o=a\"b",
            "p=\"x",
            "r=x\"",
            "\"s\"=1",
            "t=a\\b",
            "x=$y",
            "y=a(b)",
            "aa=<>",
            "ab=1/2",
            "ac=a?b",
            "ad=a@b",
            "ae=[x]",
            "af=a:b",
            "ag=%41",
            "aj=x+y",
            "ak='q'",
            "al=a{b}",
        ]
        .map(String::from)
        .to_vec();
        let got: Vec<String> = fixed_cookies(&entries).iter().map(|(n, v)| format!("{n}={v}")).collect();
        assert_eq!(
            got.join("; "),
            "JAVA=OK; a=1; b=2; c=3; d=4; f=6; g=7; h=x=y; i=9; m=1; n=2; u={{; o=a; r=x; t=a; x=$y; y=a(b); aa=<>; ab=1/2; ac=a?b; ad=a@b; ae=[x]; af=a:b; ag=%41; aj=x+y; ak='q'; al=a{b}"
        );
        assert_eq!(fixed_cookies_refused(&entries), None);
        assert!(fixed_cookies_refused(&["$z=1".to_string()]).is_some());
        assert!(fixed_cookies_refused(&["w=ä".to_string()]).is_some());
        assert_eq!(fixed_cookies_refused(&["JAVA=OK ä".to_string()]), None);
    }

    #[test]
    fn form_encoding() {
        assert_eq!(
            encode_pairs(
                &[("username".into(), "alice".into()), ("password".into(), "pa ss&word".into())],
                &crate::encoding::UTF8
            ),
            "username=alice&password=pa+ss%26word"
        );
    }
}
