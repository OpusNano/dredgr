//! A small blocking HTTP client for driving the rig. Non-2xx statuses are results, not errors:
//! the harness is as interested in failures as in successes.

use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
    /// Unix microseconds just before the request was sent and just after the body was read.
    pub sent_us: u64,
    pub done_us: u64,
}

impl Reply {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("expected JSON ({e}): {:.300}", self.body))
    }

    pub fn total_ms(&self) -> f64 {
        (self.done_us - self.sent_us) as f64 / 1000.0
    }
}

pub fn now_us() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).expect("clock after 1970").as_micros() as u64
}

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    // Keep-alive towards the system under test, as the *arr apps' HTTP client does.
    AGENT.get_or_init(|| ureq::AgentBuilder::new().max_idle_connections_per_host(256).redirects(0).build())
}

pub fn request(method: &str, url: &str, headers: &[(&str, &str)], body: Option<&str>, timeout_s: u64) -> Result<Reply, String> {
    let mut req = agent().request(method, url).timeout(Duration::from_secs(timeout_s));
    for (k, v) in headers {
        req = req.set(k, v);
    }
    let sent_us = now_us();
    let result = match body {
        Some(b) => req.send_string(b),
        None => req.call(),
    };
    let resp = match result {
        Ok(resp) => resp,
        Err(ureq::Error::Status(_, resp)) => resp,
        Err(ureq::Error::Transport(t)) => return Err(t.to_string()),
    };
    let status = resp.status();
    let headers = resp
        .headers_names()
        .into_iter()
        .filter_map(|n| resp.header(&n).map(|v| (n.clone(), v.to_string())))
        .collect();
    let body = resp.into_string().map_err(|e| format!("reading body: {e}"))?;
    Ok(Reply { status, headers, body, sent_us, done_us: now_us() })
}

pub fn get(url: &str, timeout_s: u64) -> Result<Reply, String> {
    request("GET", url, &[], None, timeout_s)
}
