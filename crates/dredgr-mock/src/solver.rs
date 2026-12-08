//! A FlareSolverr for the rig: its public API (`POST /v1` with `request.get`,
//! `request.post` and `sessions.*`, `GET /` and `GET /health`, as FlareSolverr's README gives
//! them), answered at every address configured under `/__mock/solvers/<address>` on the mock's
//! plain port. Its "browser" fetches the mock's own sites, never anything outside: a site's
//! challenge (`clearance` in the site config) is solved by taking the site's clearance cookie,
//! after which the page is fetched again with it. Every call is logged (`/__mock/solverlog`),
//! with the sequence numbers of the site requests it made; those requests carry
//! `via: "solver <address>"` in the request log.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use bytes::Bytes;
use http_body_util::BodyExt;
use hyper::header::{ACCEPT, CONTENT_TYPE, COOKIE, HOST, SET_COOKIE, USER_AGENT};
use hyper::{Method, Request, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{MAX_LOG_ENTRIES, MockResponse, State, json_response, now_us};

/// What a solver at one address does.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SolverConfig {
    pub fault: SolverFault,
    /// The browser's user agent: sent to the sites, returned as `userAgent`.
    pub user_agent: String,
    /// `version` in every answer.
    pub version: String,
    pub delay_ms: u64,
    /// How long the browser tries an unsolvable challenge before giving up (at most the call's
    /// `maxTimeout`); a real one tries until `maxTimeout`.
    pub unsolvable_wait_ms: u64,
}

impl Default for SolverConfig {
    fn default() -> Self {
        Self {
            fault: SolverFault::None,
            user_agent:
                "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36"
                    .into(),
            version: "3.4.6".into(),
            delay_ms: 0,
            unsolvable_wait_ms: 1000,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SolverFault {
    #[default]
    None,
    /// Every command fails (500, `status: error`).
    Error,
    /// Commands are taken and never answered.
    Hang,
    /// Connections are closed without an answer, as from a solver that is down.
    Close,
}

/// One call to a solver.
#[derive(Clone, Debug, Serialize)]
pub struct SolverEntry {
    pub seq: u64,
    /// The address the solver was reached at.
    pub solver: String,
    pub method: String,
    pub uri: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub recv_us: u64,
    /// 0 when no answer was sent (hang).
    pub resp_us: u64,
    pub status: u16,
    /// The answer's `message` (or what happened: `hang`).
    pub outcome: String,
    /// The site requests its browser made (the request log's `seq`).
    pub fetched: Vec<u64>,
}

/// A cookie in a browser, as FlareSolverr returns them.
#[derive(Clone, Debug)]
pub struct Cookie {
    name: String,
    value: String,
    domain: String,
    secure: bool,
}

impl Cookie {
    fn json(&self) -> Value {
        let expires = now_us() / 1_000_000 + 365 * 86_400;
        json!({
            "name": self.name, "value": self.value, "domain": self.domain, "path": "/", "expires": expires,
            "size": self.name.len() + self.value.len(), "httpOnly": true, "secure": self.secure, "session": false, "sameSite": "None",
        })
    }
}

fn set(jar: &mut Vec<Cookie>, name: &str, value: &str, domain: &str, secure: bool) {
    jar.retain(|c| !(c.name == name && c.domain == domain));
    jar.push(Cookie { name: name.into(), value: value.into(), domain: domain.into(), secure });
}

/// The solver a request is addressed to: its `Host` names a configured solver address.
pub fn addressed(state: &State, headers: &hyper::HeaderMap) -> Option<String> {
    let host = headers.get(HOST)?.to_str().ok()?;
    let ip = host.rsplit_once(':').map_or(host, |(h, _)| h);
    state.solvers.lock().unwrap().contains_key(ip).then(|| ip.to_string())
}

fn push(state: &State, entry: SolverEntry) {
    let mut log = state.solver_log.lock().unwrap();
    if log.len() == MAX_LOG_ENTRIES {
        log.pop_front();
    }
    log.push_back(entry);
}

fn now_ms() -> u64 {
    now_us() / 1000
}

pub async fn handle(
    state: Arc<State>,
    solver: String,
    recv_us: u64,
    parts: hyper::http::request::Parts,
    body: Bytes,
) -> Result<MockResponse, std::io::Error> {
    let cfg = state.solvers.lock().unwrap().get(&solver).cloned().unwrap_or_default();
    let mut entry = SolverEntry {
        seq: state.solver_seq.fetch_add(1, Ordering::Relaxed),
        solver: solver.clone(),
        method: parts.method.to_string(),
        uri: parts.uri.to_string(),
        headers: parts
            .headers
            .iter()
            .map(|(k, v)| (k.as_str().to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned()))
            .collect(),
        body: String::from_utf8_lossy(&body).into_owned(),
        recv_us,
        resp_us: 0,
        status: 0,
        outcome: String::new(),
        fetched: Vec::new(),
    };
    if cfg.fault == SolverFault::Close {
        entry.outcome = "closed".into();
        push(&state, entry);
        return Err(std::io::Error::other("mock: solver down on purpose"));
    }
    if cfg.delay_ms > 0 {
        tokio::time::sleep(Duration::from_millis(cfg.delay_ms)).await;
    }
    let started = now_ms();
    let (status, mut value) = match (&parts.method, parts.uri.path()) {
        (&Method::GET, "/") => (
            StatusCode::OK,
            json!({"msg": "FlareSolverr is ready!", "version": cfg.version, "userAgent": cfg.user_agent}),
        ),
        (&Method::GET, "/health") => (StatusCode::OK, json!({"status": "ok"})),
        (&Method::POST, "/v1") => match cfg.fault {
            SolverFault::Hang => {
                entry.outcome = "hang".into();
                push(&state, entry);
                std::future::pending::<()>().await;
                unreachable!("pending never resolves");
            }
            SolverFault::Error => error("Error: Error solving the challenge. Timeout after 60.0 seconds."),
            SolverFault::None | SolverFault::Close => command(&state, &cfg, &solver, &body, &mut entry).await,
        },
        (&Method::POST, _) | (&Method::GET, _) => (StatusCode::NOT_FOUND, json!({"error": "Not found"})),
        _ => (StatusCode::METHOD_NOT_ALLOWED, json!({"error": "Method not allowed"})),
    };
    if parts.uri.path() == "/v1" && parts.method == Method::POST {
        value["startTimestamp"] = json!(started);
        value["endTimestamp"] = json!(now_ms());
        value["version"] = json!(cfg.version);
        entry.outcome = value["message"].as_str().unwrap_or_default().to_string();
    }
    entry.status = status.as_u16();
    entry.resp_us = now_us();
    push(&state, entry);
    Ok(json_response(status, &value))
}

fn error(message: &str) -> (StatusCode, Value) {
    (StatusCode::INTERNAL_SERVER_ERROR, json!({"status": "error", "message": message}))
}

async fn command(
    state: &Arc<State>,
    cfg: &SolverConfig,
    solver: &str,
    body: &[u8],
    entry: &mut SolverEntry,
) -> (StatusCode, Value) {
    let Ok(req) = serde_json::from_slice::<Value>(body) else {
        return error("Error: Request body is not valid JSON.");
    };
    let session = req["session"].as_str().map(str::to_string);
    match req["cmd"].as_str() {
        None => error("Error: Request parameter 'cmd' is mandatory."),
        Some("sessions.create") => {
            let id = session.unwrap_or_else(|| format!("mock-{}", state.solver_seq.load(Ordering::Relaxed)));
            state.solver_sessions.lock().unwrap().entry(id.clone()).or_default();
            (StatusCode::OK, json!({"status": "ok", "message": "Session created successfully.", "session": id}))
        }
        Some("sessions.list") => {
            let ids: Vec<String> = state.solver_sessions.lock().unwrap().keys().cloned().collect();
            (StatusCode::OK, json!({"status": "ok", "message": "", "sessions": ids}))
        }
        Some("sessions.destroy") => match session.and_then(|id| state.solver_sessions.lock().unwrap().remove(&id)) {
            Some(_) => (StatusCode::OK, json!({"status": "ok", "message": "The session has been removed."})),
            None => error("Error: The session doesn't exist."),
        },
        Some(cmd @ ("request.get" | "request.post")) => {
            let Some(url) = req["url"].as_str() else {
                return error(&format!("Error: Request parameter 'url' is mandatory in '{cmd}' command."));
            };
            let post = req["postData"].as_str();
            if cmd == "request.post" && post.is_none() {
                return error("Error: Request parameter 'postData' is mandatory in 'request.post' command.");
            }
            let max = req["maxTimeout"].as_u64().unwrap_or(60_000);
            let mut jar = session
                .as_ref()
                .and_then(|id| state.solver_sessions.lock().unwrap().get(id).cloned())
                .unwrap_or_default();
            let target = Target::parse(url);
            if let (Some(t), Some(given)) = (&target, req["cookies"].as_array()) {
                for c in given {
                    if let (Some(n), Some(v)) = (c["name"].as_str(), c["value"].as_str()) {
                        set(&mut jar, n, v, &t.host, t.tls);
                    }
                }
            }
            let Some(target) = target else {
                return error(&format!("Error: Error solving the challenge. Invalid URL: {url}"));
            };
            let timeout =
                format!("Error: Error solving the challenge. Timeout after {:.1} seconds.", max as f64 / 1000.0);
            let browsed = tokio::time::timeout(
                Duration::from_millis(max),
                browse(state, cfg, solver, &target, post, &mut jar, &mut entry.fetched, max),
            )
            .await;
            if let Some(id) = &session {
                state.solver_sessions.lock().unwrap().insert(id.clone(), jar.clone());
            }
            match browsed {
                Err(_) | Ok(Err(Unsolved::Timeout)) => error(&timeout),
                Ok(Err(Unsolved::Failed(e))) => error(&format!("Error: Error solving the challenge. {e}")),
                Ok(Ok((page, solved))) => {
                    let mut solution = json!({
                        "url": url, "status": 200, "headers": {}, "response": String::from_utf8_lossy(&page),
                        "cookies": jar.iter().filter(|c| c.domain == target.host).map(Cookie::json).collect::<Vec<_>>(),
                        "userAgent": cfg.user_agent,
                    });
                    if req["returnOnlyCookies"].as_bool() == Some(true) {
                        let o = solution.as_object_mut().expect("an object");
                        o.remove("response");
                        o.remove("headers");
                    }
                    let message = if solved { "Challenge solved!" } else { "Challenge not detected!" };
                    (StatusCode::OK, json!({"status": "ok", "message": message, "solution": solution}))
                }
            }
        }
        Some(other) => error(&format!("Error: Request parameter 'cmd' = '{other}' is invalid.")),
    }
}

/// A URL the browser opens: scheme, `host:port`, host, path with query.
struct Target {
    tls: bool,
    authority: String,
    host: String,
    path: String,
}

impl Target {
    fn parse(url: &str) -> Option<Target> {
        let (scheme, rest) = url.split_once("://")?;
        let tls = match scheme.to_ascii_lowercase().as_str() {
            "http" => false,
            "https" => true,
            _ => return None,
        };
        let (authority, path) = rest.find('/').map_or((rest, "/"), |i| (&rest[..i], &rest[i..]));
        let path = path.split('#').next().unwrap_or("/");
        let host = authority.rsplit_once(':').filter(|(_, p)| p.parse::<u16>().is_ok()).map_or(authority, |(h, _)| h);
        Some(Target { tls, authority: authority.into(), host: host.into(), path: path.into() })
    }
}

enum Unsolved {
    Timeout,
    Failed(String),
}

/// Open the page as a browser would: once, and when the site's challenge answered, again with
/// the clearance cookie the challenge leaves. The page's bytes and whether a challenge was met.
#[allow(clippy::too_many_arguments, reason = "the browser's state, passed through each fetch as it is")]
async fn browse(
    state: &Arc<State>,
    cfg: &SolverConfig,
    solver: &str,
    t: &Target,
    post: Option<&str>,
    jar: &mut Vec<Cookie>,
    fetched: &mut Vec<u64>,
    max: u64,
) -> Result<(Bytes, bool), Unsolved> {
    let clearance = {
        let headers = request(t, cfg, jar, post).headers;
        let path = t.path.split('?').next().unwrap_or("/");
        crate::site_of(state, path, &headers).and_then(|(_, cfg)| cfg.clearance).filter(|c| !c.holds(&headers))
    };
    let first = fetch(state, solver, t, cfg, jar, post, fetched).await?;
    let Some(clearance) = clearance else {
        return Ok((first, false));
    };
    if clearance.unsolvable {
        tokio::time::sleep(Duration::from_millis(cfg.unsolvable_wait_ms.min(max))).await;
        return Err(Unsolved::Timeout);
    }
    let (name, value) = clearance.cookie.split_once('=').unwrap_or((clearance.cookie.as_str(), ""));
    set(jar, name, value, &t.host, t.tls);
    Ok((fetch(state, solver, t, cfg, jar, post, fetched).await?, true))
}

fn request(t: &Target, cfg: &SolverConfig, jar: &[Cookie], post: Option<&str>) -> hyper::http::request::Parts {
    let method = if post.is_some() { Method::POST } else { Method::GET };
    let mut b = Request::builder()
        .method(method)
        .uri(t.path.as_str())
        .header(HOST, t.authority.as_str())
        .header(USER_AGENT, cfg.user_agent.as_str())
        .header(ACCEPT, "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8");
    let cookies: Vec<String> =
        jar.iter().filter(|c| c.domain == t.host).map(|c| format!("{}={}", c.name, c.value)).collect();
    if !cookies.is_empty() {
        b = b.header(COOKIE, cookies.join("; "));
    }
    if post.is_some() {
        b = b.header(CONTENT_TYPE, "application/x-www-form-urlencoded");
    }
    b.body(()).expect("a valid request").into_parts().0
}

async fn fetch(
    state: &Arc<State>,
    solver: &str,
    t: &Target,
    cfg: &SolverConfig,
    jar: &mut Vec<Cookie>,
    post: Option<&str>,
    fetched: &mut Vec<u64>,
) -> Result<Bytes, Unsolved> {
    let parts = request(t, cfg, jar, post);
    let conn = state.connections.fetch_add(1, Ordering::Relaxed);
    let via: Arc<str> = format!("solver {solver}").into();
    let body = Bytes::from(post.unwrap_or_default().to_string());
    let resp = crate::serve_site(state.clone(), conn, 0, t.tls, Some(via), now_us(), parts, body)
        .await
        .map_err(|e| Unsolved::Failed(e.to_string()))?;
    if let Some(seq) = resp.headers().get("x-mock-seq").and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok()) {
        fetched.push(seq);
    }
    for c in resp.headers().get_all(SET_COOKIE).iter().filter_map(|v| v.to_str().ok()) {
        let pair = c.split(';').next().unwrap_or_default();
        if let Some((n, v)) = pair.split_once('=') {
            set(jar, n.trim(), v.trim(), &t.host, t.tls);
        }
    }
    let body = resp.into_body().collect().await.map_err(|e| Unsolved::Failed(e.to_string()))?.to_bytes();
    Ok(body)
}

/// The solvers' settings by address.
pub type Solvers = BTreeMap<String, SolverConfig>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_split_as_urls() {
        let t = Target::parse("https://Site.example:8443/a/b?q=1#frag").unwrap();
        assert_eq!(
            (t.tls, t.authority.as_str(), t.host.as_str(), t.path.as_str()),
            (true, "Site.example:8443", "Site.example", "/a/b?q=1")
        );
        let t = Target::parse("http://127.0.0.1").unwrap();
        assert_eq!((t.tls, t.host.as_str(), t.path.as_str()), (false, "127.0.0.1", "/"));
        assert!(Target::parse("ftp://x/").is_none());
        assert!(Target::parse("nothing").is_none());
    }

    async fn call(state: &Arc<State>, body: &str) -> (u16, Value) {
        let parts = Request::builder()
            .method(Method::POST)
            .uri("/v1")
            .header(HOST, "127.0.22.9:18100")
            .body(())
            .unwrap()
            .into_parts()
            .0;
        let resp = handle(state.clone(), "127.0.22.9".into(), now_us(), parts, Bytes::from(body.to_string()))
            .await
            .expect("an answer");
        let status = resp.status().as_u16();
        let bytes = resp.into_body().collect().await.expect("body").to_bytes();
        (status, serde_json::from_slice(&bytes).expect("json"))
    }

    /// The browser meets the challenge, takes the clearance cookie and opens the page again
    /// with it and its own agent; a site without a check is "not detected"; an unsolvable one
    /// times out; the calls and the site requests they made are logged.
    #[tokio::test]
    async fn the_browser_gets_past_the_sites_check() {
        let state = Arc::new(State::default());
        let ua = SolverConfig::default().user_agent;
        state.solvers.lock().unwrap().insert("127.0.22.9".into(), SolverConfig::default());
        let challenge =
            json!({"status": 403, "headers": [["Server", "cloudflare"]], "body": "<title>Just a moment...</title>"});
        for (name, unsolvable) in [("cf", false), ("never", true)] {
            let site = json!({"kind": "json", "total": 2, "clearance": {"cookie": "cf_clearance=k", "user_agent": ua, "challenge": challenge, "unsolvable": unsolvable}});
            state.sites.lock().unwrap().insert(name.into(), serde_json::from_value(site).unwrap());
        }
        state
            .sites
            .lock()
            .unwrap()
            .insert("open".into(), serde_json::from_value(json!({"kind": "json", "total": 2})).unwrap());

        let (status, v) = call(&state, r#"{"cmd":"request.get","url":"http://127.0.0.1:18100/site/cf/api?q=1","cookies":[{"name":"a","value":"b"}]}"#).await;
        assert_eq!(
            (status, v["status"].as_str(), v["message"].as_str()),
            (200, Some("ok"), Some("Challenge solved!")),
            "{v}"
        );
        assert_eq!(v["solution"]["userAgent"], json!(ua));
        assert!(v["solution"]["response"].as_str().unwrap().starts_with("{\"data\""), "{v}");
        let cookies: Vec<&str> =
            v["solution"]["cookies"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
        assert_eq!(cookies, ["a", "cf_clearance"]);
        let log: Vec<(u16, String)> = state
            .log
            .lock()
            .unwrap()
            .iter()
            .map(|e| (e.status, e.headers.iter().find(|h| h.0 == "cookie").map(|h| h.1.clone()).unwrap_or_default()))
            .collect();
        assert_eq!(log, [(403, "a=b".to_string()), (200, "a=b; cf_clearance=k".to_string())]);
        assert!(state.log.lock().unwrap().iter().all(|e| e.via.as_deref() == Some("solver 127.0.22.9")));

        let (_, v) = call(&state, r#"{"cmd":"request.get","url":"http://127.0.0.1:18100/site/open/api"}"#).await;
        assert_eq!(v["message"], "Challenge not detected!");
        assert_eq!(v["solution"]["cookies"], json!([]));

        let (status, v) =
            call(&state, r#"{"cmd":"request.get","url":"http://127.0.0.1:18100/site/never/","maxTimeout":20}"#).await;
        assert_eq!((status, v["status"].as_str()), (500, Some("error")));
        assert_eq!(v["message"], "Error: Error solving the challenge. Timeout after 0.0 seconds.");

        let (status, v) = call(&state, r#"{"cmd":"request.post","url":"http://127.0.0.1:18100/site/cf/api"}"#).await;
        assert_eq!(
            (status, v["message"].as_str()),
            (500, Some("Error: Request parameter 'postData' is mandatory in 'request.post' command."))
        );

        let outcomes: Vec<(u16, String, usize)> =
            state.solver_log.lock().unwrap().iter().map(|e| (e.status, e.outcome.clone(), e.fetched.len())).collect();
        assert_eq!(outcomes[0], (200, "Challenge solved!".to_string(), 2));
        assert_eq!(outcomes[1], (200, "Challenge not detected!".to_string(), 1));
        assert_eq!(outcomes[2].0, 500);
    }

    #[test]
    fn a_cookie_set_again_replaces_the_old_one() {
        let mut jar = Vec::new();
        set(&mut jar, "cf_clearance", "a", "h", false);
        set(&mut jar, "cf_clearance", "b", "h", false);
        set(&mut jar, "cf_clearance", "c", "other", false);
        assert_eq!(
            jar.iter().map(|c| (c.value.as_str(), c.domain.as_str())).collect::<Vec<_>>(),
            [("b", "h"), ("c", "other")]
        );
    }
}
