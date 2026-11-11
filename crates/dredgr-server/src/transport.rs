//! Sending the engine's requests to the sites (`docs/DESIGN.md` 3.3, D-007, D-012).
//!
//! What a tracker sees from dredgr is held to what it sees from Prowlarr 2.7.0 (measured,
//! `docs/research/prowlarr-observed.md`): request starts to one host at least 2 s apart (or the
//! definition's larger `requestDelay`), three attempts at most on a 5xx answer, four at most on
//! a broken connection (retried at once, as Prowlarr does), one for anything else. The spacing
//! holds where the site sees it: when a request had to open a new connection, the host's next
//! turn counts from when that connection was ready, and otherwise from when the request really
//! started, after the timer woke it, not from the reserved instant (measured
//! 2026-11-11: counted from the start, a retry on the kept-alive connection arrived 1991 ms after
//! a first request that had paid for the connection). Unlike
//! Prowlarr, connections are kept alive and reused: one connection setup per idle period instead
//! of one per request.
//!
//! Not yet: HTTPS (sites with `https` links are refused with a clear error), compressed
//! answers (no `Accept-Encoding` is sent), proxies, cookies persisted across restarts.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use dredgr_engine::search::{Method, Request, Response};
use http_body_util::{BodyExt as _, Full, Limited};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use tokio::time::Instant;

/// Largest answer accepted from a site.
pub const MAX_BODY: usize = 32 << 20;

/// Prowlarr's spacing between request starts to one host (measured: 2.0 s).
pub const HOST_SPACING: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransportError {
    /// The deadline passed before the site answered.
    Timeout,
    /// No connection, or the connection broke before a whole answer arrived.
    Connection(String),
    /// The answer was larger than [`MAX_BODY`].
    TooLarge,
    /// Something the transport cannot do yet (HTTPS) or a URL it cannot send.
    Unsupported(String),
}

impl std::fmt::Display for TransportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TransportError::Timeout => f.write_str("the site did not answer in time"),
            TransportError::Connection(e) => write!(f, "connection failed: {e}"),
            TransportError::TooLarge => write!(f, "the answer is larger than {} MiB", MAX_BODY >> 20),
            TransportError::Unsupported(e) => write!(f, "{e}"),
        }
    }
}

/// When each host may next be sent a request. Shared by all indexers, because Prowlarr spaces
/// requests per host, not per indexer (measured: two indexers on one host share the queue).
#[derive(Default)]
pub struct HostQueue {
    next: Mutex<HashMap<String, Instant>>,
}

impl HostQueue {
    /// The host's next turn is not before `when`.
    pub fn not_before(&self, host: &str, when: Instant) {
        let mut next = self.next.lock().expect("host queue lock");
        let slot = next.entry(host.to_string()).or_insert(when);
        *slot = (*slot).max(when);
    }

    /// Wait for this host's turn. Returns `false` (without waiting) if the turn comes after the
    /// deadline.
    pub async fn wait_turn(&self, host: &str, gap: Duration, deadline: Instant) -> bool {
        let start = {
            let mut next = self.next.lock().expect("host queue lock");
            let now = Instant::now();
            let slot = next.entry(host.to_string()).or_insert(now);
            let start = (*slot).max(now);
            if start > deadline {
                return false;
            }
            *slot = start + gap;
            (start > now).then_some(start)
        };
        // Only sleep when the turn is in the future: tokio's timer has 1 ms ticks, so sleeping
        // until an instant that has already come still waits for the next tick (measured: p50
        // 1.11 ms, `examples/sleep_now.rs`), which was most of B1's overhead.
        if let Some(start) = start {
            tokio::time::sleep_until(start).await;
        }
        true
    }
}

/// One indexer's HTTP client: its own connection pool, so one indexer cannot exhaust or poison
/// another's connections.
pub struct Transport {
    client: Client<TimedConnector, Full<Bytes>>,
    user_agent: String,
    /// When a new connection to each host was last ready.
    connected: Arc<Mutex<HashMap<String, Instant>>>,
}

/// The HTTP connector, noting when each new connection is ready.
#[derive(Clone)]
pub struct TimedConnector {
    inner: HttpConnector,
    connected: Arc<Mutex<HashMap<String, Instant>>>,
}

impl tower_service::Service<hyper::Uri> for TimedConnector {
    type Response = <HttpConnector as tower_service::Service<hyper::Uri>>::Response;
    type Error = <HttpConnector as tower_service::Service<hyper::Uri>>::Error;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, uri: hyper::Uri) -> Self::Future {
        let host = uri.authority().map(|a| a.as_str().to_string()).unwrap_or_default();
        let connected = Arc::clone(&self.connected);
        let fut = self.inner.call(uri);
        Box::pin(async move {
            let r = fut.await;
            if r.is_ok() {
                connected.lock().expect("connected lock").insert(host, Instant::now());
            }
            r
        })
    }
}

impl Default for Transport {
    fn default() -> Self {
        Transport::new()
    }
}

impl Transport {
    pub fn new() -> Transport {
        let mut connector = HttpConnector::new();
        connector.set_nodelay(true);
        connector.enforce_http(true);
        connector.set_connect_timeout(Some(Duration::from_secs(30)));
        let connected = Arc::new(Mutex::new(HashMap::new()));
        let connector = TimedConnector { inner: connector, connected: Arc::clone(&connected) };
        let client = Client::builder(TokioExecutor::new()).pool_idle_timeout(Duration::from_secs(90)).pool_max_idle_per_host(4).build(connector);
        Transport { client, user_agent: format!("dredgr/{}", env!("CARGO_PKG_VERSION")), connected }
    }

    /// Send a request with Prowlarr's spacing and retries, and return the site's answer
    /// (whatever its status) or a transport failure.
    pub async fn send(&self, queue: &HostQueue, gap: Duration, req: &Request, deadline: Instant) -> Result<Response, TransportError> {
        let host = host_of(&req.url).ok_or_else(|| TransportError::Unsupported(format!("not an absolute URL: {}", req.url)))?;
        if req.url.starts_with("https:") {
            return Err(TransportError::Unsupported("HTTPS sites are not supported yet".into()));
        }
        let (mut answers_5xx, mut broken) = (0, 0);
        let mut wait = true;
        loop {
            if wait && !queue.wait_turn(host, gap, deadline).await {
                return Err(TransportError::Timeout);
            }
            let started = Instant::now();
            let attempt = tokio::time::timeout_at(deadline, self.send_once(req)).await;
            // The next turn counts from when this request really went out: after the timer
            // woke it, and after a new connection was ready.
            let ready = self.connected.lock().expect("connected lock").get(host).copied();
            let sent = ready.filter(|&r| r > started).unwrap_or(started);
            queue.not_before(host, sent + gap);
            match attempt {
                Err(_) => return Err(TransportError::Timeout),
                Ok(Ok(resp)) if resp.status >= 500 && answers_5xx < 2 => {
                    answers_5xx += 1;
                    wait = true;
                }
                Ok(Ok(resp)) => return Ok(resp),
                Ok(Err(TransportError::Connection(_))) if broken < 3 => {
                    broken += 1;
                    wait = false;
                }
                Ok(Err(e)) => return Err(e),
            }
        }
    }

    /// One attempt, no retries, no spacing.
    pub async fn send_once(&self, req: &Request) -> Result<Response, TransportError> {
        let mut b = hyper::Request::builder()
            .method(match req.method {
                Method::Get => hyper::Method::GET,
                Method::Post => hyper::Method::POST,
            })
            .uri(&req.url)
            .header(hyper::header::USER_AGENT, &self.user_agent);
        for (k, v) in &req.headers {
            b = b.header(k.as_str(), v.as_str());
        }
        let body = match &req.body {
            Some(text) => {
                b = b.header(hyper::header::CONTENT_TYPE, "application/x-www-form-urlencoded");
                Full::new(Bytes::from(text.clone()))
            }
            None => Full::new(Bytes::new()),
        };
        let request = b.body(body).map_err(|e| TransportError::Unsupported(format!("cannot send {}: {e}", req.url)))?;
        let resp = self.client.request(request).await.map_err(|e| TransportError::Connection(error_chain(&e)))?;
        let status = resp.status().as_u16();
        let headers: Vec<(String, String)> =
            resp.headers().iter().map(|(k, v)| (k.as_str().to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned())).collect();
        let body = Limited::new(resp.into_body(), MAX_BODY).collect().await.map_err(|e| {
            if e.downcast_ref::<http_body_util::LengthLimitError>().is_some() { TransportError::TooLarge } else { TransportError::Connection(e.to_string()) }
        })?;
        // `Vec::from(Bytes)` takes the buffer over without copying when it is the only owner.
        Ok(Response { status, headers, body: Vec::from(body.to_bytes()) })
    }
}

fn error_chain(e: &dyn std::error::Error) -> String {
    let mut s = e.to_string();
    let mut cur = e.source();
    while let Some(inner) = cur {
        s.push_str(": ");
        s.push_str(&inner.to_string());
        cur = inner.source();
    }
    s
}

/// The host (and port) of an absolute URL.
pub fn host_of(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    Some(authority.rsplit_once('@').map_or(authority, |(_, h)| h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts() {
        assert_eq!(host_of("http://127.0.0.1:18100/site/x/"), Some("127.0.0.1:18100"));
        assert_eq!(host_of("https://u:p@h.invalid?q"), Some("h.invalid"));
        assert_eq!(host_of("nope"), None);
    }

    #[tokio::test(start_paused = true)]
    async fn host_queue_spaces_starts() {
        let q = HostQueue::default();
        let t0 = Instant::now();
        let far = t0 + Duration::from_secs(60);
        assert!(q.wait_turn("a", HOST_SPACING, far).await);
        assert!(q.wait_turn("b", HOST_SPACING, far).await, "another host is not held up");
        assert_eq!(t0.elapsed(), Duration::ZERO);
        assert!(q.wait_turn("a", HOST_SPACING, far).await);
        assert_eq!(t0.elapsed(), HOST_SPACING);
        assert!(!q.wait_turn("a", HOST_SPACING, Instant::now() + Duration::from_secs(1)).await, "turn after the deadline");
        // A request that went out late (a new connection, a late timer) pushes the next turn.
        let t1 = Instant::now();
        q.not_before("c", t1 + Duration::from_millis(2150));
        assert!(q.wait_turn("c", HOST_SPACING, far).await);
        assert_eq!(t1.elapsed(), Duration::from_millis(2150));
    }
}
