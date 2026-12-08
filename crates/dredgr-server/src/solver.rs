//! FlareSolverr: a service with a browser that gets past a bot check
//! (Cloudflare's, DDoS-Guard's) in front of a site and hands back the cookies and user agent the
//! site then lets through. An indexer bound to a solver keeps both and sends them with its
//! requests; a request the check stops is solved once and sent again.
//!
//! The rule is Prowlarr 2.7.0's as recorded against the mock solver (`cargo xt compare flare`;
//! `compare_flare::tests`, replayed through dredgr by `compare_flare::replay`):
//!
//! - **A challenge** ([`challenged`]) is an answer of status 403 or 503 whose `Server` is
//!   `cloudflare`, `cloudflare-nginx` or `ddos-guard` (letter case aside) and whose page holds
//!   the title of "Just a moment...", "Attention Required! | Cloudflare" or "DDoS-Guard"
//!   (25 recorded pages; five other rules fail them).
//! - **The call** ([`command`]): `POST <solver>/v1`, JSON: `request.get` with the challenged
//!   URL, or `request.post` with its form body as `postData` and the form's content type;
//!   `maxTimeout` the solver's timeout in milliseconds; `proxy` empty; no cookies, no session.
//! - **Then** the request is sent again by dredgr itself (the solver's page is not used) with
//!   the solver's user agent and cookies. The agent stays with the host (every indexer bound to
//!   a solver sends it there from then on, `proxy::Shared::agent`), the cookies with the
//!   indexer (its transport); a cookie the site stops taking costs one call, and a request the
//!   check stops again after a solved call is not solved twice.
//!
//! dredgr's own: an indexer's requests challenged at once share one call (the second waits for
//! the first's and is sent again with its cookies), and the solver's cookies go with every
//! request of the indexer, its login too (Prowlarr's login request went without them and called
//! the solver a second time, recorded `clogin`).

use std::time::Duration;

use dredgr_engine::search::{Method, Request, Response};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Solver {
    /// Its base URL (`http://localhost:8191/`, Prowlarr's default): `v1` is called under it.
    pub url: String,
    /// How long it may take to solve a challenge (`maxTimeout`; Prowlarr's `requestTimeout`,
    /// 60 s by default).
    pub timeout: Duration,
}

/// Prowlarr's default solver timeout (recorded: the schema's `requestTimeout`, 60 seconds).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);

/// How much longer than its own timeout the solver is waited for: its answer that it gave up
/// arrives after `maxTimeout` (assumed; recorded: Prowlarr waited 10 s for a solver hanging at
/// a timeout of 5 s).
pub const SLACK: Duration = Duration::from_secs(5);

impl Solver {
    pub fn endpoint(&self) -> String {
        let base = self.url.split(['?', '#']).next().unwrap_or("");
        if base.ends_with('/') { format!("{base}v1") } else { format!("{base}/v1") }
    }

    /// What is wrong with it, or None: an HTTP or HTTPS URL with a host; a timeout of 1 s to
    /// 10 min.
    pub fn problem(&self) -> Option<&'static str> {
        let rest = ["http://", "https://"]
            .iter()
            .find_map(|s| self.url.get(..s.len()).filter(|p| p.eq_ignore_ascii_case(s)).map(|_| &self.url[s.len()..]));
        let Some(rest) = rest else { return Some("the solver's URL starts with http:// or https://") };
        if rest.split(['/', '?', '#']).next().is_none_or(str::is_empty) {
            return Some("the solver's URL names its host");
        }
        if self.url.bytes().any(|b| !(33..127).contains(&b)) {
            return Some("the solver's URL holds no spaces or characters outside ASCII");
        }
        if !(1..=600).contains(&self.timeout.as_secs()) {
            return Some("the solver's timeout is 1 to 600 seconds");
        }
        None
    }
}

/// The titles of the challenge pages that make the solver called (recorded).
const TITLES: [&[u8]; 3] = [
    b"<title>Just a moment...</title>",
    b"<title>Attention Required! | Cloudflare</title>",
    b"<title>DDoS-Guard</title>",
];

/// The `Server` values of the checks (letter case aside).
const SERVERS: [&str; 3] = ["cloudflare", "cloudflare-nginx", "ddos-guard"];

/// Whether `resp` is a bot check's challenge the solver is called for.
pub fn challenged(resp: &Response) -> bool {
    matches!(resp.status, 403 | 503)
        && resp
            .headers
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("server") && SERVERS.iter().any(|s| v.trim().eq_ignore_ascii_case(s)))
        && TITLES.iter().any(|t| resp.body.windows(t.len()).any(|w| w == *t))
}

/// The command asking the solver to open `req` (the JSON body of `POST /v1`).
pub fn command(req: &Request, timeout: Duration) -> Vec<u8> {
    let ms = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX);
    let mut c = serde_json::json!({"cmd": "request.get", "url": req.url, "maxTimeout": ms, "proxy": {}});
    if req.method == Method::Post {
        c["cmd"] = "request.post".into();
        c["postData"] = req.body.clone().unwrap_or_default().into();
        c["headers"] = serde_json::json!({"contentType": "application/x-www-form-urlencoded"});
    }
    serde_json::to_vec(&c).expect("a command is JSON")
}

/// What a solved challenge leaves: the browser's user agent and its cookies for the site.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Solution {
    pub user_agent: String,
    pub cookies: Vec<(String, String)>,
}

/// The solver's answer to a command: its solution, or why there is none (its own `message`
/// when it gave one).
pub fn solution(resp: &Response) -> Result<Solution, String> {
    let v: serde_json::Value = serde_json::from_slice(&resp.body)
        .map_err(|_| format!("answered {} with something that is not FlareSolverr's JSON", resp.status))?;
    let message = v["message"].as_str().unwrap_or("").trim();
    if v["status"] != "ok" || resp.status != 200 {
        let shown: String = message.chars().take(300).collect();
        return Err(if shown.is_empty() {
            format!("answered {} without a solution", resp.status)
        } else {
            format!("answered {}: {shown}", resp.status)
        });
    }
    let s = &v["solution"];
    let user_agent = s["userAgent"]
        .as_str()
        .filter(|a| header_safe(a) && !a.is_empty())
        .ok_or("gave no user agent a request can carry")?;
    let cookies = s["cookies"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| Some((c["name"].as_str()?, c["value"].as_str()?)))
        .filter(|(n, v)| !n.is_empty() && cookie_safe(n) && !n.contains('=') && cookie_safe(v))
        .map(|(n, v)| (n.to_string(), v.to_string()))
        .collect();
    Ok(Solution { user_agent: user_agent.to_string(), cookies })
}

/// Whether `resp` is FlareSolverr's own answer (a JSON object with its `status`), whatever it
/// says: the solver is up and speaks its API.
pub fn spoke(resp: &Response) -> bool {
    serde_json::from_slice::<serde_json::Value>(&resp.body).is_ok_and(|v| v["status"].is_string())
}

/// The command a FlareSolverr's test sends: `sessions.list`, which every
/// FlareSolverr answers at once without opening a page.
pub const TEST_COMMAND: &[u8] = br#"{"cmd":"sessions.list"}"#;

/// How long a FlareSolverr's test waits for its answer at most (its own timeout, if shorter).
pub const TEST_LIMIT: Duration = Duration::from_secs(10);

/// What its answer to [`TEST_COMMAND`] says: it works, or why not.
pub fn tested(resp: &Response) -> Result<(), String> {
    let v: serde_json::Value = serde_json::from_slice(&resp.body)
        .map_err(|_| format!("answered {} with something that is not FlareSolverr's JSON", resp.status))?;
    if v["status"] == "ok" && resp.status == 200 {
        return Ok(());
    }
    let message: String = v["message"].as_str().unwrap_or("").trim().chars().take(300).collect();
    Err(if message.is_empty() {
        format!("answered {} without its status ok", resp.status)
    } else {
        format!("answered {}: {message}", resp.status)
    })
}

fn header_safe(v: &str) -> bool {
    v.bytes().all(|b| (32..127).contains(&b) || b == b'\t')
}

fn cookie_safe(v: &str) -> bool {
    v.bytes().all(|b| (33..127).contains(&b) && b != b';' && b != b',' && b != b'"' && b != b'\\')
}

/// `req` as an indexer bound to a solver sends it: the solver's user agent for its host (none
/// yet: unchanged) in place of any other, and its cookies first in `Cookie`, those of the
/// request's own of another name after them.
pub fn dressed(req: &Request, agent: Option<&str>, cookies: &[(String, String)]) -> Request {
    let mut out = req.clone();
    if let Some(a) = agent {
        out.headers.retain(|(k, _)| !k.eq_ignore_ascii_case("user-agent"));
        out.headers.push(("User-Agent".into(), a.to_string()));
    }
    if !cookies.is_empty() {
        let mut line: Vec<String> = cookies.iter().map(|(n, v)| format!("{n}={v}")).collect();
        let own = out.headers.iter().position(|(k, _)| k.eq_ignore_ascii_case("cookie"));
        if let Some(i) = own {
            let (_, value) = out.headers.remove(i);
            for pair in value.split(';').map(str::trim).filter(|p| !p.is_empty()) {
                let name = pair.split('=').next().unwrap_or("");
                if !cookies.iter().any(|(n, _)| n == name) {
                    line.push(pair.to_string());
                }
            }
        }
        out.headers.push(("Cookie".into(), line.join("; ")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(status: u16, server: Option<&str>, body: &str) -> Response {
        Response {
            status,
            headers: server.map(|s| vec![("Server".to_string(), s.to_string())]).unwrap_or_default(),
            body: body.as_bytes().to_vec(),
        }
    }

    #[test]
    fn challenges_are_told_by_status_server_and_title() {
        let page = "<html><head><title>Just a moment...</title></head></html>";
        assert!(challenged(&answer(403, Some("cloudflare"), page)));
        assert!(challenged(&answer(503, Some("Cloudflare"), page)));
        assert!(challenged(&answer(403, Some("cloudflare-nginx"), page)));
        assert!(challenged(&answer(403, Some("ddos-guard"), "<title>DDoS-Guard</title>")));
        assert!(challenged(&answer(503, Some("cloudflare"), "<title>Attention Required! | Cloudflare</title>")));
        assert!(!challenged(&answer(429, Some("cloudflare"), page)));
        assert!(!challenged(&answer(200, Some("cloudflare"), page)));
        assert!(!challenged(&answer(403, None, page)));
        assert!(!challenged(&answer(403, Some("nginx"), page)));
        assert!(!challenged(&answer(403, Some("cloudflare"), "<h1>Just a moment...</h1>")));
    }

    #[test]
    fn the_command_is_the_challenged_request() {
        let get = Request {
            method: Method::Get,
            url: "http://h/api?q=1".into(),
            headers: vec![("Cookie".into(), "a=b".into())],
            body: None,
        };
        let v: serde_json::Value = serde_json::from_slice(&command(&get, Duration::from_secs(60))).expect("json");
        assert_eq!(
            v,
            serde_json::json!({"cmd": "request.get", "url": "http://h/api?q=1", "maxTimeout": 60000, "proxy": {}})
        );
        let post = Request {
            method: Method::Post,
            url: "http://h/login".into(),
            headers: Vec::new(),
            body: Some("u=a&p=b".into()),
        };
        let v: serde_json::Value = serde_json::from_slice(&command(&post, Duration::from_secs(5))).expect("json");
        assert_eq!(
            v,
            serde_json::json!({"cmd": "request.post", "url": "http://h/login", "maxTimeout": 5000, "proxy": {}, "postData": "u=a&p=b", "headers": {"contentType": "application/x-www-form-urlencoded"}})
        );
    }

    #[test]
    fn solutions_and_failures_are_read() {
        let ok = r#"{"status":"ok","message":"Challenge solved!","solution":{"userAgent":"UA/1","cookies":[{"name":"cf_clearance","value":"x1"},{"name":"bad","value":"a;b"},{"name":"s","value":"2"}]}}"#;
        let r = Response { status: 200, headers: Vec::new(), body: ok.into() };
        assert_eq!(
            solution(&r),
            Ok(Solution {
                user_agent: "UA/1".into(),
                cookies: vec![("cf_clearance".into(), "x1".into()), ("s".into(), "2".into())]
            })
        );
        let err = Response {
            status: 500,
            headers: Vec::new(),
            body: br#"{"status":"error","message":"Error: Error solving the challenge. Timeout after 60.0 seconds."}"#
                .to_vec(),
        };
        assert_eq!(
            solution(&err),
            Err("answered 500: Error: Error solving the challenge. Timeout after 60.0 seconds.".into())
        );
        assert!(solution(&Response { status: 200, headers: Vec::new(), body: b"<html>".to_vec() }).is_err());
    }

    #[test]
    fn requests_carry_the_solvers_agent_and_cookies_first() {
        let req = Request {
            method: Method::Get,
            url: "http://h/".into(),
            headers: vec![("User-Agent".into(), "def".into()), ("Cookie".into(), "sid=1; cf_clearance=old".into())],
            body: None,
        };
        let d = dressed(&req, Some("UA/1"), &[("cf_clearance".into(), "new".into())]);
        assert_eq!(
            d.headers,
            vec![
                ("User-Agent".to_string(), "UA/1".to_string()),
                ("Cookie".to_string(), "cf_clearance=new; sid=1".to_string())
            ]
        );
        assert_eq!(dressed(&req, None, &[]), req);
    }

    #[test]
    fn solvers_are_checked() {
        let s = |url: &str, t| Solver { url: url.into(), timeout: Duration::from_secs(t) };
        assert_eq!(s("http://localhost:8191/", 60).problem(), None);
        assert_eq!(s("http://localhost:8191/", 60).endpoint(), "http://localhost:8191/v1");
        assert_eq!(s("https://x/fs", 60).endpoint(), "https://x/fs/v1");
        assert!(s("localhost:8191", 60).problem().is_some());
        assert!(s("http:///", 60).problem().is_some());
        assert!(s("http://h/", 0).problem().is_some());
    }
}
