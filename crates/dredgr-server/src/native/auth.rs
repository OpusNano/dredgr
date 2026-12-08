//! The GUI's login in dredgr's own API: `GET /auth`, which anyone may
//! read (the GUI asks it before it has a key or a login), and `PUT /auth`, with the key, which
//! sets the method, when the login is asked for, and the one user. The hash is
//! `crate::auth`'s; the method and `required` are settings (`crate::settings`), saved with the
//! user in one transaction ([`super::settings::apply`]). Neither the password nor its hash is
//! ever in an answer or the log.
//!
//! The sessions: `POST /auth/login` opens one (`crate::auth::logins`) and sends its
//! cookie; [`via`] finds it again for each request to this API (never the feeds), and [`csrf`]
//! holds a change signed in with it to its CSRF token and to this host's `Origin`.
//!
//! Local addresses and slowed failures: under `disabledForLocalAddresses`, [`via`] lets
//! a request in as local by `crate::auth::local`'s rule, its changes held to a per-process CSRF
//! token; a failed login (or a wrong `currentPassword`) is counted per client
//! (`crate::auth::failures`), and a blocked client gets 429 `too-many-logins` before any hash.

use std::sync::Arc;

use hyper::StatusCode;
use hyper::header::{CACHE_CONTROL, COOKIE, HOST, HeaderMap, HeaderValue, ORIGIN, SET_COOKIE};

use super::{Call, Problem, ProblemType, Via};
use crate::api::State;
use crate::auth::logins::{COOKIE as NAME, Found, Session};
use crate::auth::{Method, Required, User};
use crate::openapi::{api_input, api_object};
use crate::settings::{Name, Source};

api_object! {
    /// How the GUI signs in. Anyone may read it; the username only with the API key.
    pub struct Auth {
        pub method: Method,
        pub required: Required,
        /// Whether a login is set: true under `external` (a reverse proxy signs in), under
        /// `forms` once a user is set; false under `none`, and under `forms` with no user yet,
        /// when the GUI asks for the API key and then for a login.
        pub login_set: bool,
        /// Whether this request is authorised: by the API key, a login's cookie, or as local
        /// (`disabledForLocalAddresses`).
        pub signed_in: bool,
        /// The user's username (lower case), for an authorised request; null otherwise, or
        /// when no user is set.
        pub username: Option<String>,
        /// Whether a password is set, for an authorised request (it is never shown); false
        /// otherwise.
        pub password_set: bool,
        /// For a request signed in with a login: its session's CSRF token; let in as local: the
        /// token of this run of dredgr's. Every change (`POST`, `PUT`, `PATCH`, `DELETE`) sends it
        /// back in the header `X-Dredgr-Csrf`. Null otherwise (the API key needs none).
        pub csrf: Option<String>,
    }
}

api_input! {
    /// A login (method `forms`).
    pub struct LoginInput {
        /// Any letter case.
        pub username: String,
        pub password: String,
        /// Keep the cookie for 7 days (sliding with use) instead of the browser's session.
        pub remember_me: Option<bool>,
    }
}

api_input! {
    /// The login as it should be; what is left out (or null) stays as it is.
    pub struct AuthInput {
        /// `forms` only with a user, set before or in the same request. `basic` is no longer
        /// supported.
        pub method: Option<Method>,
        pub required: Option<Required>,
        /// The setting `allowedHosts`: host names a local request may name in `Host` under
        /// `disabledForLocalAddresses` (also in `PATCH /settings`).
        pub allowed_hosts: Option<Vec<String>>,
        /// The setting `trustCgnatIpAddresses`: whether 100.64.0.0/10 counts as local (also in
        /// `PATCH /settings`).
        pub trust_cgnat_ip_addresses: Option<bool>,
        /// 1 to 256 bytes, no control character and no space at either end; kept in lower
        /// case. A first user needs a password with it; a new username alone keeps the
        /// password.
        pub username: Option<String>,
        /// 1 to 1024 bytes, no other rule. Hashed (PBKDF2-HMAC-SHA512) before it is kept.
        pub password: Option<String>,
        /// The password as it is: needed when the request is signed in with a login or let in as
        /// local, not with the API key.
        pub current_password: Option<String>,
    }
}

/// `GET /auth`'s answer, with a cookie to set when there is one.
pub struct LoggedIn {
    pub auth: Auth,
    pub cookie: Option<String>,
}

impl super::Body for LoggedIn {
    fn into_answer(self, status: u16) -> crate::api::Answer {
        let mut r = super::json_success(status, &self.auth);
        if let Some(v) = self.cookie.and_then(|c| HeaderValue::from_str(&c).ok()) {
            r.headers_mut().insert(SET_COOKIE, v);
            r.headers_mut().insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
        }
        r
    }
}

impl crate::openapi::Schema for LoggedIn {
    fn schema(c: &mut crate::openapi::Components) -> serde_json::Value {
        <Auth as crate::openapi::Schema>::schema(c)
    }
}

/// Whether the login sessions count now: under `forms` with a user.
fn sessions_count(state: &State) -> bool {
    state.system.settings.lock().expect("settings lock").values.authentication_method == Method::Forms
        && state.system.auth.user().is_some()
}

/// The values of every `DredgrAuth` cookie the request sends.
fn cookies(headers: &HeaderMap) -> impl Iterator<Item = &str> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .filter(|(name, _)| *name == NAME)
        .map(|(_, value)| value.trim_matches('"'))
}

/// Whether a request from `peer` with `headers` is let in as local now: under `forms` with a
/// user and `disabledForLocalAddresses`, by `crate::auth::local`'s rule.
fn local(state: &State, peer: Option<std::net::IpAddr>, headers: &HeaderMap) -> bool {
    let rule = {
        let v = &state.system.settings.lock().expect("settings lock").values;
        v.authentication_required == Required::DisabledForLocalAddresses
            && crate::auth::local::counts_as_local(peer, headers, &v.allowed_hosts, v.trust_cgnat_ip_addresses)
    };
    rule && sessions_count(state)
}

/// How the request is signed in: the API key first, then a login session's cookie (only when
/// the sessions count), then as local. A session found used is written through when its last
/// use moved far enough; one found ended is deleted.
pub(super) fn via(
    state: &State,
    query: &std::collections::HashMap<String, String>,
    headers: &HeaderMap,
    peer: Option<std::net::IpAddr>,
) -> Via {
    if crate::api::key_given(state, query, headers) {
        return Via::Key;
    }
    let by_cookie =
        if cookies(headers).next().is_some() && sessions_count(state) { session(state, headers) } else { None };
    match by_cookie {
        Some(s) => Via::Login(s),
        None if local(state, peer, headers) => Via::Local,
        None => Via::Nobody,
    }
}

/// Whether a page asked by this request must sign in first, as Prowlarr's pages do: the
/// sessions count (`forms` with a user) and the request is neither signed in (the API key, a
/// login's cookie) nor let in as local.
pub(crate) fn sign_in_needed(state: &State, headers: &HeaderMap, peer: Option<std::net::IpAddr>) -> bool {
    sessions_count(state) && matches!(via(state, &Default::default(), headers, peer), Via::Nobody)
}

/// The session a cookie of the request's opens.
fn session(state: &State, headers: &HeaderMap) -> Option<Session> {
    let now = state.now();
    for cookie in cookies(headers) {
        match state.system.auth.logins.find(cookie, now) {
            Found::Valid(session, touch) => {
                if let (Some(t), Some(store)) = (touch, &state.system.store) {
                    let key = session.key;
                    store.submit(move |c| drop(crate::store::logins::touch(c, &key, t)));
                }
                return Some(session);
            }
            Found::Ended(key) => {
                if let Some(store) = &state.system.store {
                    store.submit(move |c| drop(crate::store::logins::delete(c, &[key])));
                }
            }
            Found::Unknown => {}
        }
    }
    None
}

/// Whether the request's `Origin`, when it sends one, is this host: the `Host` header, or the
/// host a reverse proxy names (`X-Forwarded-Host`, `Forwarded: host=`), the scheme's default
/// port aside. `null` and anything unreadable are another site's.
pub(super) fn origin_ok(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(ORIGIN) else { return true };
    let Some((scheme, authority)) = origin.to_str().ok().and_then(|o| o.split_once("://")) else { return false };
    let default = match scheme.to_ascii_lowercase().as_str() {
        "http" => ":80",
        "https" => ":443",
        _ => return false,
    };
    let norm = |a: &str| {
        let a = a.trim().trim_matches('"').to_ascii_lowercase();
        a.strip_suffix(default).map_or_else(|| a.clone(), str::to_string)
    };
    if authority.is_empty() || authority.contains(['/', '?', '#', '@']) {
        return false;
    }
    let want = norm(authority);
    let text = |name| headers.get_all(name).iter().filter_map(|v: &HeaderValue| v.to_str().ok()).collect::<Vec<_>>();
    let forwarded_hosts: Vec<&str> = text("forwarded")
        .into_iter()
        .flat_map(|v| v.split([',', ';']))
        .filter_map(|p| p.trim().split_once('='))
        .filter(|(k, _)| k.eq_ignore_ascii_case("host"))
        .map(|(_, v)| v)
        .collect();
    let mut hosts = text(HOST.as_str())
        .into_iter()
        .chain(text("x-forwarded-host").into_iter().flat_map(|v| v.split(',')))
        .chain(forwarded_hosts);
    hosts.any(|h| norm(h) == want)
}

/// The CSRF token a change signed in `via` sends: the session's, or the per-process one of a
/// local request (none when it could not be made: every such change is refused); `Ok(None)`
/// for the key, which needs none.
fn token<'a>(state: &'a State, via: &'a Via) -> Result<Option<&'a str>, ()> {
    match via {
        Via::Key | Via::Nobody => Ok(None),
        Via::Login(s) => Ok(Some(&s.csrf)),
        Via::Local => state.system.auth.local_csrf.as_deref().map(Some).ok_or(()),
    }
}

/// 403 `csrf` unless a change signed in with a login or as local sends its CSRF token and,
/// when it sends an `Origin`, this host's. The key needs neither.
pub(super) fn csrf(state: &State, via: &Via, headers: &HeaderMap) -> Result<(), Problem> {
    let want = match token(state, via) {
        Ok(None) => return Ok(()),
        Ok(Some(t)) => t,
        Err(()) => {
            return Err(Problem::of(
                ProblemType::Csrf,
                "dredgr has no CSRF token for local requests (its log says why): a change needs the API key or a login. Nothing was changed.",
            ));
        }
    };
    let given = headers.get("x-dredgr-csrf").map_or(&b""[..], HeaderValue::as_bytes);
    if !crate::api::constant_time_eq(given, want.as_bytes()) {
        return Err(Problem::of(
            ProblemType::Csrf,
            "A change signed in with the login needs the header X-Dredgr-Csrf with the session's csrf (GET /dredgr/v1/auth gives it). Nothing was changed.",
        ));
    }
    if !origin_ok(headers) {
        return Err(Problem::of(
            ProblemType::Csrf,
            "The request's Origin is another site's: dredgr takes changes signed in with the login only from its own pages. Nothing was changed.",
        ));
    }
    Ok(())
}

/// Whether the client reached dredgr over HTTPS, as a reverse proxy says
/// (`X-Forwarded-Proto: https`, `Forwarded: proto=https`): the cookie is then `Secure`.
fn https(headers: &HeaderMap) -> bool {
    let first =
        |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).and_then(|v| v.split(',').next()).map(str::trim);
    let proto = first("x-forwarded-proto").map(str::to_string).or_else(|| {
        first("forwarded")?
            .split(';')
            .filter_map(|p| p.trim().split_once('='))
            .find(|(k, _)| k.eq_ignore_ascii_case("proto"))
            .map(|(_, v)| v.trim_matches('"').to_string())
    });
    proto.is_some_and(|p| p.eq_ignore_ascii_case("https"))
}

/// The `Set-Cookie` of the cookie `value`: for `max_age` seconds, or the browser's session
/// when `None`.
pub(super) fn set_cookie(state: &State, headers: &HeaderMap, value: &str, max_age: Option<i64>) -> String {
    let secure = if https(headers) { "; Secure" } else { "" };
    let age = max_age.map(|a| format!("; Max-Age={a}")).unwrap_or_default();
    format!("{NAME}={value}; Path={}/; HttpOnly; SameSite=Strict{secure}{age}", state.url_base)
}

/// The cookie of `session` as the request sent it, sent again for 7 more days when it is a
/// "remember me" one whose use was just written (the 7 days slide in the browser too).
pub(super) fn refreshed(state: &State, headers: &HeaderMap, session: &Session) -> Option<HeaderValue> {
    if !session.remember {
        return None;
    }
    let cookie = cookies(headers).find(|c| crate::auth::logins::key_of(c) == Some(session.key))?;
    HeaderValue::from_str(&set_cookie(state, headers, cookie, Some(session.cookie_age(state.now())))).ok()
}

/// A new session for a good login (or for the changer of the login), kept in the store first;
/// its `Set-Cookie`.
async fn open(call: &Call, remember: bool) -> Result<(Session, String), Problem> {
    let store = super::indexers::store_of(call)?;
    let logins = &call.state.system.auth.logins;
    let opened = logins.open(call.state.now(), remember).map_err(|e| {
        crate::log!(Error, "a GUI login session could not be made: {e}");
        Problem::new(StatusCode::INTERNAL_SERVER_ERROR, "No session could be made; dredgr's log says why.")
    })?;
    let (row, dropped) = (opened.row.clone(), opened.dropped);
    let kept = store
        .call(move |c| {
            let tx = c.transaction()?;
            crate::store::logins::insert(&tx, &row)?;
            crate::store::logins::delete(&tx, dropped.as_slice())?;
            tx.commit()
        })
        .await;
    if let Err(e) = kept {
        logins.end(&opened.session.key);
        crate::log!(Error, "a GUI login session in the store: {e}");
        return Err(Problem::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The store refused the session; dredgr's log says why.",
        ));
    }
    let age = remember.then(|| opened.session.cookie_age(call.state.now()));
    let cookie = set_cookie(&call.state, &call.headers, &opened.cookie, age);
    Ok((opened.session, cookie))
}

fn view(call: &Call, via: &Via) -> Auth {
    let authorised = !matches!(via, Via::Nobody);
    let csrf = token(&call.state, via).ok().flatten().map(str::to_string);
    let sys = &call.state.system;
    let (method, required) = {
        let s = sys.settings.lock().expect("settings lock");
        (s.values.authentication_method, s.values.authentication_required)
    };
    let user = sys.auth.user();
    let login_set = match method {
        Method::None => false,
        Method::Forms => user.is_some(),
        Method::External => true,
    };
    let password_set = authorised && user.is_some();
    Auth {
        method,
        required,
        login_set,
        signed_in: authorised,
        username: user.filter(|_| authorised).map(|u| u.username),
        password_set,
        csrf,
    }
}

pub(super) async fn get_auth(call: Call) -> Result<Auth, Problem> {
    Ok(view(&call, &call.via))
}

pub(super) async fn login(call: Call, input: LoginInput) -> Result<LoggedIn, Problem> {
    if !origin_ok(&call.headers) {
        return Err(Problem::new(
            StatusCode::FORBIDDEN,
            "The request's Origin is another site's: sign in from dredgr's own pages.",
        ));
    }
    let sys = &call.state.system;
    let method = sys.settings.lock().expect("settings lock").values.authentication_method;
    if method != Method::Forms || sys.auth.user().is_none() {
        let why = if method == Method::Forms { "no user is set" } else { "the login method is not forms" };
        return Err(Problem::new(
            StatusCode::BAD_REQUEST,
            format!("There is no login to sign in with: {why} (GET /dredgr/v1/auth says how dredgr signs in)."),
        ));
    }
    let Some(good) = checked(&call, &input.username, &input.password).await? else {
        return Err(Problem::of(ProblemType::LoginFailed, "The username or the password is wrong."));
    };
    if let Some(new) = good.upgraded {
        upgrade(&call, &good.checked, new).await;
    }
    let (session, cookie) = open(&call, input.remember_me.unwrap_or(false)).await?;
    Ok(LoggedIn { auth: view(&call, &Via::Login(session)), cookie: Some(cookie) })
}

/// The check of a login (or of a `currentPassword`) in the client's turn: 429
/// `too-many-logins` while it is blocked, with no hash computed; a failure counted and logged
/// naming the client, never the username or the password; a success clearing its count.
async fn checked(call: &Call, username: &str, password: &str) -> Result<Option<crate::auth::Good>, Problem> {
    let sys = &call.state.system;
    let client = crate::auth::local::client(call.peer, &call.headers);
    let attempt = sys.auth.failures.begin(client, call.state.now_ms().0).map_err(|wait| {
        let mut p = Problem::of(
            ProblemType::TooManyLogins,
            format!("Too many failed logins from here: try again in {wait} s."),
        );
        p.retry_after = Some(wait);
        p
    })?;
    match sys.auth.check(username, password).await {
        Some(good) => {
            attempt.succeeded();
            Ok(Some(good))
        }
        None => {
            let (n, block) = attempt.failed(call.state.now_ms().0);
            let then = if block > 0 { format!("; logins from it wait {} s", block / 1000) } else { String::new() };
            crate::log!(
                Warn,
                "a failed login to the GUI from {} ({n} in a row{then})",
                crate::auth::local::shown(client)
            );
            Ok(None)
        }
    }
}

/// Keep the stronger hash a good login made of an outdated one (an import's), while the user's
/// hash is still the one checked. Not a change of the password: no session ends.
async fn upgrade(call: &Call, checked: &Arc<crate::auth::Hash>, new: crate::auth::Hash) {
    let sys = &call.state.system;
    let _edit = sys.edit.lock().await;
    let Some(user) = sys.auth.user().filter(|u| Arc::ptr_eq(&u.hash, checked)) else { return };
    let Ok(store) = super::indexers::store_of(call) else { return };
    let rows = crate::store::settings::user_rows(Some((user.username.clone(), new.text())));
    match store.call(move |c| crate::store::settings::save(c, &rows)).await {
        Ok(()) => {
            sys.auth.set(Some(User { username: user.username, hash: Arc::new(new) }));
            crate::log!(
                Info,
                "the GUI's password hash was made stronger ({} iterations) at its first login",
                crate::auth::ITERATIONS
            );
        }
        Err(e) => crate::log!(Warn, "the GUI's stronger password hash was not kept: {e}"),
    }
}

pub(super) async fn logout(call: Call) -> Result<LoggedIn, Problem> {
    let sys = &call.state.system;
    let ended: Vec<[u8; 32]> =
        cookies(&call.headers).filter_map(crate::auth::logins::key_of).filter(|k| sys.auth.logins.end(k)).collect();
    if !ended.is_empty()
        && let Some(store) = &sys.store
        && let Err(e) = store.call(move |c| crate::store::logins::delete(c, &ended)).await
    {
        crate::log!(Warn, "a GUI logout in the store (the session ends now, its row at the next start): {e}");
    }
    let via = if let Via::Login(_) = call.via { Via::Nobody } else { call.via.clone() };
    let cookie = set_cookie(&call.state, &call.headers, "", Some(0));
    Ok(LoggedIn { auth: view(&call, &via), cookie: Some(cookie) })
}

pub(super) async fn update_auth(call: Call, input: AuthInput) -> Result<LoggedIn, Problem> {
    let sys = &call.state.system;
    if let Via::Login(_) | Via::Local = &call.via {
        let wrong = || {
            Problem::new(
                StatusCode::FORBIDDEN,
                "currentPassword: signed in with the login (or let in as local), a change of it needs the password as it is; it is missing or wrong. Nothing was changed.",
            )
        };
        let (Some(user), Some(given)) = (sys.auth.user(), input.current_password.as_deref()) else {
            return Err(wrong());
        };
        if checked(&call, &user.username, given).await?.is_none() {
            return Err(wrong());
        }
    }
    let _edit = sys.edit.lock().await;
    let bad = |why: String| Problem::new(StatusCode::BAD_REQUEST, format!("{why}. Nothing was changed."));
    let given: Vec<(Name, String)> = [
        (Name::AuthenticationMethod, input.method.map(|m| m.word().to_string())),
        (Name::AuthenticationRequired, input.required.map(|r| r.word().to_string())),
        (Name::AllowedHosts, input.allowed_hosts.map(|h| h.join(","))),
        (Name::TrustCgnatIpAddresses, input.trust_cgnat_ip_addresses.map(|t| t.to_string())),
    ]
    .into_iter()
    .filter_map(|(n, v)| v.map(|v| (n, v)))
    .collect();
    let mut changes = Vec::with_capacity(given.len());
    let method = {
        let mut check = sys.settings.lock().expect("settings lock").clone();
        super::settings::fixed_at_start(&check, &given.iter().map(|g| g.0).collect::<Vec<_>>())?;
        for (name, text) in given {
            check.set(name, &text, Source::Api).map_err(|why| bad(format!("{}: {why}", name.key())))?;
            changes.push((name, Some(check.values.text(name))));
        }
        check.values.authentication_method
    };
    let username = input
        .username
        .as_deref()
        .map(crate::auth::username)
        .transpose()
        .map_err(|why| bad(format!("username: {why}")))?;
    if let Some(p) = &input.password {
        crate::auth::password(p).map_err(|why| bad(format!("password: {why}")))?;
    }
    let current = sys.auth.user();
    let hash = match input.password {
        Some(p) => Some(Arc::new(sys.auth.hash(p).await.map_err(|e| {
            crate::log!(Error, "hashing the GUI's new password: {e}");
            Problem::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "The password could not be hashed; dredgr's log says why. Nothing was changed.",
            )
        })?)),
        None => None,
    };
    let user = match (current.as_ref(), username, hash) {
        (_, None, None) => None,
        (_, Some(username), Some(hash)) => Some(User { username, hash }),
        (Some(c), Some(username), None) => Some(User { username, hash: Arc::clone(&c.hash) }),
        (Some(c), None, Some(hash)) => Some(User { username: c.username.clone(), hash }),
        (None, _, _) => return Err(bad("username, password: a first login needs both".into())),
    };
    if input.method.is_some() {
        super::settings::login_needed(method, user.as_ref().or(current.as_ref()))?;
    }
    let ended =
        if !changes.is_empty() || user.is_some() { super::settings::apply(&call, changes, user).await? } else { false };
    if let Via::Login(old) = &call.via
        && ended
        && sessions_count(&call.state)
    {
        let (session, cookie) = open(&call, old.remember).await?;
        return Ok(LoggedIn { auth: view(&call, &Via::Login(session)), cookie: Some(cookie) });
    }
    let via = match &call.via {
        Via::Login(_) if ended => Via::Nobody,
        Via::Local if !local(&call.state, call.peer, &call.headers) => Via::Nobody,
        v => v.clone(),
    };
    Ok(LoggedIn { auth: view(&call, &via), cookie: None })
}
