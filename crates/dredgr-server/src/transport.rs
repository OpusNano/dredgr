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
//! How long an attempt may take (P16, D-063): a connection must be established within
//! [`Limits::connect`] (10 s), a body must not pause longer than [`Limits::stall`] (30 s), and
//! once an indexer has [`LEARN_AFTER`] complete answers, an attempt is cut after the larger of
//! [`Limits::learned_floor`] (20 s) and [`LEARN_FACTOR`] times the p99 of its recent answers, or
//! after a fixed limit configured for the indexer. The request's own deadline (95 s by default,
//! D-024) caps all of them. Each cut is a timeout: one attempt, no retry, as Prowlarr treats
//! timeouts (D-012).
//!
//! Not yet: HTTPS (sites with `https` links are refused with a clear error), compressed
//! answers (no `Accept-Encoding` is sent), proxies, cookies persisted across restarts.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use dredgr_engine::search::{Method, Request, Response};
use http_body_util::{BodyExt as _, Full};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use tokio::time::Instant;

/// Largest answer accepted from a site.
pub const MAX_BODY: usize = 32 << 20;

/// Prowlarr's spacing between request starts to one host (measured: 2.0 s).
pub const HOST_SPACING: Duration = Duration::from_secs(2);

/// How long one attempt may take before it is cut (P16).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Establishing a connection.
    pub connect: Duration,
    /// The longest pause inside a body, from the answer's head on.
    pub stall: Duration,
    /// The least a learned limit can be.
    pub learned_floor: Duration,
    /// A fixed limit per attempt instead of the learned one (configured per indexer).
    pub fixed: Option<Duration>,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits { connect: Duration::from_secs(10), stall: Duration::from_secs(30), learned_floor: Duration::from_secs(20), fixed: None }
    }
}

/// Complete answers an indexer needs before its limit is learned.
pub const LEARN_AFTER: usize = 20;
/// How many recent answers the learned limit looks at.
pub const LEARN_WINDOW: usize = 100;
/// The learned limit is this many times the p99 of the recent answers (or the floor).
pub const LEARN_FACTOR: u32 = 8;

/// Why an attempt was cut.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cut {
    /// The request's deadline passed.
    Deadline,
    /// No connection within [`Limits::connect`].
    Connect(Duration),
    /// The body paused longer than [`Limits::stall`].
    Stall(Duration),
    /// The indexer's fixed limit.
    Fixed(Duration),
    /// The indexer's learned limit, from the p99 of its last `answers` answers.
    Learned { limit: Duration, p99: Duration, answers: usize },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransportError {
    /// The attempt was cut before the site's answer was complete.
    Timeout(Cut),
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
            TransportError::Timeout(Cut::Deadline) => f.write_str("the site did not answer in time"),
            TransportError::Timeout(Cut::Connect(d)) => write!(f, "no connection to the site within {} s", d.as_secs_f64()),
            TransportError::Timeout(Cut::Stall(d)) => write!(f, "the site stopped sending its answer for {} s", d.as_secs_f64()),
            TransportError::Timeout(Cut::Fixed(d)) => write!(f, "the site did not answer within this indexer's limit of {} s", d.as_secs_f64()),
            TransportError::Timeout(Cut::Learned { limit, p99, answers }) => write!(
                f,
                "the site did not answer within {:.1} s, this indexer's learned limit (its last {answers} answers had a p99 of {:.2} s)",
                limit.as_secs_f64(),
                p99.as_secs_f64()
            ),
            TransportError::Connection(e) => write!(f, "connection failed: {e}"),
            TransportError::TooLarge => write!(f, "the answer is larger than {} MiB", MAX_BODY >> 20),
            TransportError::Unsupported(e) => write!(f, "{e}"),
        }
    }
}

/// Where a request's time went, summed over its attempts (the `Server-Timing` answer header,
/// D-062).
#[derive(Clone, Copy, Debug, Default)]
pub struct SendTimes {
    /// Waiting for the host's turn.
    pub queue: Duration,
    /// From handing the request to the client to the answer's head: connection, writing, the
    /// site's own time.
    pub head: Duration,
    /// Reading the answer's body.
    pub body: Duration,
    /// Attempts sent.
    pub attempts: u32,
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
    limits: Limits,
    /// When a new connection to each host was last ready.
    connected: Arc<Mutex<HashMap<String, Instant>>>,
    history: Mutex<History>,
}

/// The HTTP connector: fails a connection that is not established within the connect limit,
/// and notes when each new connection is ready.
#[derive(Clone)]
pub struct TimedConnector {
    inner: HttpConnector,
    connect: Duration,
    connected: Arc<Mutex<HashMap<String, Instant>>>,
}

/// The connector's error when the connect limit passed.
#[derive(Debug)]
struct ConnectTimeout(Duration);

impl std::fmt::Display for ConnectTimeout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "no connection within {} s", self.0.as_secs_f64())
    }
}

impl std::error::Error for ConnectTimeout {}

type BoxError = Box<dyn std::error::Error + Send + Sync>;

impl tower_service::Service<hyper::Uri> for TimedConnector {
    type Response = <HttpConnector as tower_service::Service<hyper::Uri>>::Response;
    type Error = BoxError;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx).map_err(Into::into)
    }

    fn call(&mut self, uri: hyper::Uri) -> Self::Future {
        let host = uri.authority().map(|a| a.as_str().to_string()).unwrap_or_default();
        let connected = Arc::clone(&self.connected);
        let limit = self.connect;
        let fut = self.inner.call(uri);
        Box::pin(async move {
            let stream = match tokio::time::timeout(limit, fut).await {
                Ok(r) => r?,
                Err(_) => return Err(Box::new(ConnectTimeout(limit)) as BoxError),
            };
            connected.lock().expect("connected lock").insert(host, Instant::now());
            Ok(stream)
        })
    }
}

/// How long the indexer's recent complete answers took, for the learned limit.
#[derive(Default)]
struct History {
    recent: VecDeque<Duration>,
}

impl History {
    fn add(&mut self, took: Duration) {
        if self.recent.len() == LEARN_WINDOW {
            self.recent.pop_front();
        }
        self.recent.push_back(took);
    }

    /// The learned limit, once there are enough answers.
    fn limit(&self, floor: Duration) -> Option<Cut> {
        if self.recent.len() < LEARN_AFTER {
            return None;
        }
        let mut sorted: Vec<Duration> = self.recent.iter().copied().collect();
        sorted.sort_unstable();
        // Nearest rank: the smallest value with at least 99% of the answers at or below it.
        let p99 = sorted[(sorted.len() * 99).div_ceil(100) - 1];
        Some(Cut::Learned { limit: (p99 * LEARN_FACTOR).max(floor), p99, answers: sorted.len() })
    }

    fn summary(&self) -> String {
        if self.recent.is_empty() {
            return "no complete answers yet".into();
        }
        let mut sorted: Vec<Duration> = self.recent.iter().copied().collect();
        sorted.sort_unstable();
        let at = |q: usize| sorted[(sorted.len() * q).div_ceil(100).max(1) - 1].as_secs_f64() * 1000.0;
        format!("last {} answers: p50 {:.0} ms, p99 {:.0} ms, max {:.0} ms", sorted.len(), at(50), at(99), at(100))
    }
}

impl Default for Transport {
    fn default() -> Self {
        Transport::new(Limits::default())
    }
}

impl Transport {
    pub fn new(limits: Limits) -> Transport {
        let mut connector = HttpConnector::new();
        connector.set_nodelay(true);
        connector.enforce_http(true);
        let connected = Arc::new(Mutex::new(HashMap::new()));
        let connector = TimedConnector { inner: connector, connect: limits.connect, connected: Arc::clone(&connected) };
        let client = Client::builder(TokioExecutor::new()).pool_idle_timeout(Duration::from_secs(90)).pool_max_idle_per_host(4).build(connector);
        Transport { client, user_agent: format!("dredgr/{}", env!("CARGO_PKG_VERSION")), limits, connected, history: Mutex::new(History::default()) }
    }

    /// The limit on one attempt that is not the request's deadline: the fixed one, or the
    /// learned one once there are enough answers.
    fn attempt_limit(&self) -> Option<(Duration, Cut)> {
        if let Some(d) = self.limits.fixed {
            return Some((d, Cut::Fixed(d)));
        }
        let cut = self.history.lock().expect("history lock").limit(self.limits.learned_floor)?;
        let Cut::Learned { limit, .. } = cut else { unreachable!("History::limit gives learned cuts") };
        Some((limit, cut))
    }

    /// The recent answer times, for log lines about this indexer.
    pub fn history(&self) -> String {
        self.history.lock().expect("history lock").summary()
    }

    /// Send a request with Prowlarr's spacing and retries, and return the site's answer
    /// (whatever its status) or a transport failure.
    pub async fn send(&self, queue: &HostQueue, gap: Duration, req: &Request, deadline: Instant, times: &mut SendTimes) -> Result<Response, TransportError> {
        let host = host_of(&req.url).ok_or_else(|| TransportError::Unsupported(format!("not an absolute URL: {}", req.url)))?;
        if req.url.starts_with("https:") {
            return Err(TransportError::Unsupported("HTTPS sites are not supported yet".into()));
        }
        let (mut answers_5xx, mut broken) = (0, 0);
        let mut wait = true;
        loop {
            let waited = Instant::now();
            if wait && !queue.wait_turn(host, gap, deadline).await {
                return Err(TransportError::Timeout(Cut::Deadline));
            }
            let started = Instant::now();
            times.queue += started - waited;
            times.attempts += 1;
            // The earlier of the request's deadline and the indexer's own limit.
            let (until, cut) = match self.attempt_limit() {
                Some((limit, cut)) if started + limit < deadline => (started + limit, cut),
                _ => (deadline, Cut::Deadline),
            };
            let attempt = tokio::time::timeout_at(until, self.send_once(req, times)).await;
            // The next turn counts from when this request really went out: after the timer
            // woke it, and after a new connection was ready.
            let ready = self.connected.lock().expect("connected lock").get(host).copied();
            let sent = ready.filter(|&r| r > started).unwrap_or(started);
            queue.not_before(host, sent + gap);
            if let Ok(Ok(resp)) = &attempt
                && resp.status < 400
            {
                self.history.lock().expect("history lock").add(started.elapsed());
            }
            match attempt {
                Err(_) => return Err(TransportError::Timeout(cut)),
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

    /// One attempt, no retries, no spacing. Adds its head and body times to `times`.
    pub async fn send_once(&self, req: &Request, times: &mut SendTimes) -> Result<Response, TransportError> {
        let started = Instant::now();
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
        let resp = self.client.request(request).await.map_err(|e| {
            let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(&e);
            while let Some(inner) = cur {
                if let Some(t) = inner.downcast_ref::<ConnectTimeout>() {
                    return TransportError::Timeout(Cut::Connect(t.0));
                }
                cur = inner.source();
            }
            TransportError::Connection(error_chain(&e))
        });
        let head = Instant::now();
        times.head += head - started;
        let resp = resp?;
        let status = resp.status().as_u16();
        let headers: Vec<(String, String)> =
            resp.headers().iter().map(|(k, v)| (k.as_str().to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned())).collect();
        let body = read_body(resp.into_body(), self.limits.stall).await;
        times.body += head.elapsed();
        Ok(Response { status, headers, body: body? })
    }
}

/// The whole body, failing when it pauses longer than `stall` or grows past [`MAX_BODY`].
async fn read_body(mut body: hyper::body::Incoming, stall: Duration) -> Result<Vec<u8>, TransportError> {
    let mut parts: Vec<Bytes> = Vec::new();
    let mut len = 0;
    loop {
        let frame = match tokio::time::timeout(stall, body.frame()).await {
            Err(_) => return Err(TransportError::Timeout(Cut::Stall(stall))),
            Ok(None) => break,
            Ok(Some(Err(e))) => return Err(TransportError::Connection(error_chain(&e))),
            Ok(Some(Ok(frame))) => frame,
        };
        if let Ok(data) = frame.into_data() {
            len += data.len();
            if len > MAX_BODY {
                return Err(TransportError::TooLarge);
            }
            if !data.is_empty() {
                parts.push(data);
            }
        }
    }
    Ok(match parts.len() {
        0 => Vec::new(),
        // `Vec::from(Bytes)` takes the buffer over without copying when it is the only owner.
        1 => Vec::from(parts.pop().expect("one part")),
        _ => {
            let mut out = Vec::with_capacity(len);
            for p in &parts {
                out.extend_from_slice(p);
            }
            out
        }
    })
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

    /// A local site: for each request on a connection, `answer(n)` (n counts requests over all
    /// connections) says what to send: `Some((head_and_body, then_hang))`, or `None` to never
    /// answer.
    async fn site(answer: impl Fn(usize) -> Option<(Vec<u8>, bool)> + Send + Sync + 'static) -> String {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let answer = Arc::new(answer);
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        tokio::spawn(async move {
            loop {
                let (mut s, _) = listener.accept().await.expect("accept");
                let (answer, count) = (Arc::clone(&answer), Arc::clone(&count));
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                            match s.read(&mut chunk).await {
                                Ok(0) | Err(_) => return,
                                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                            }
                        }
                        buf.clear();
                        let n = count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        match answer(n) {
                            Some((bytes, hang)) => {
                                s.write_all(&bytes).await.expect("write");
                                if hang {
                                    std::future::pending::<()>().await;
                                }
                            }
                            None => std::future::pending::<()>().await,
                        }
                    }
                });
            }
        });
        format!("http://{addr}/x")
    }

    fn ok_answer() -> Vec<u8> {
        b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok".to_vec()
    }

    fn short(connect: u64, stall: u64, floor: u64) -> Limits {
        Limits { connect: Duration::from_millis(connect), stall: Duration::from_millis(stall), learned_floor: Duration::from_millis(floor), fixed: None }
    }

    async fn get(t: &Transport, url: &str, within: Duration) -> Result<Response, TransportError> {
        let req = Request { method: Method::Get, url: url.to_string(), headers: Vec::new(), body: None };
        t.send(&HostQueue::default(), Duration::ZERO, &req, Instant::now() + within, &mut SendTimes::default()).await
    }

    #[tokio::test]
    async fn a_stalled_body_is_cut() {
        let url = site(|_| Some((b"HTTP/1.1 200 OK\r\ncontent-length: 100\r\n\r\nfirst ten.".to_vec(), true))).await;
        let t = Transport::new(short(1000, 200, 10_000));
        let started = Instant::now();
        let r = get(&t, &url, Duration::from_secs(10)).await;
        assert_eq!(r.unwrap_err(), TransportError::Timeout(Cut::Stall(Duration::from_millis(200))));
        let took = started.elapsed();
        assert!(took >= Duration::from_millis(200) && took < Duration::from_secs(2), "cut after {took:?}");
    }

    #[tokio::test]
    async fn a_slow_but_steady_body_is_not_cut() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        // Ten pieces 100 ms apart: one second in all, never a pause of 300 ms.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let url = format!("http://{}/x", listener.local_addr().expect("addr"));
        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.expect("accept");
            let mut head = Vec::new();
            let mut chunk = [0u8; 1024];
            while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = s.read(&mut chunk).await.expect("read");
                assert!(n > 0, "request");
                head.extend_from_slice(&chunk[..n]);
            }
            s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 10\r\n\r\n").await.expect("write");
            for _ in 0..10 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                s.write_all(b"x").await.expect("write");
            }
            std::future::pending::<()>().await;
        });
        let t = Transport::new(short(1000, 300, 10_000));
        let r = get(&t, &url, Duration::from_secs(10)).await.expect("whole answer");
        assert_eq!(r.body, b"xxxxxxxxxx");
    }

    #[tokio::test]
    async fn the_learned_limit_cuts_a_hung_answer() {
        // Twenty quick answers, then one that never comes.
        let url = site(|n| (n < LEARN_AFTER).then(|| (ok_answer(), false))).await;
        let t = Transport::new(short(1000, 1000, 250));
        for i in 0..LEARN_AFTER {
            assert_eq!(get(&t, &url, Duration::from_secs(10)).await.expect("answer").body, b"ok", "answer {i}");
            if i + 1 < LEARN_AFTER {
                assert!(t.attempt_limit().is_none(), "no limit before {LEARN_AFTER} answers");
            }
        }
        assert!(matches!(t.attempt_limit(), Some((d, Cut::Learned { answers: LEARN_AFTER, .. })) if d == Duration::from_millis(250)));
        let started = Instant::now();
        let r = get(&t, &url, Duration::from_secs(10)).await;
        assert!(matches!(r, Err(TransportError::Timeout(Cut::Learned { answers: LEARN_AFTER, .. }))), "{r:?}");
        let took = started.elapsed();
        assert!(took >= Duration::from_millis(250) && took < Duration::from_secs(2), "cut after {took:?}");
        // The request's own deadline still wins when it comes first.
        let r = get(&t, &url, Duration::from_millis(100)).await;
        assert_eq!(r.unwrap_err(), TransportError::Timeout(Cut::Deadline));
    }

    #[tokio::test]
    async fn a_fixed_limit_replaces_the_learned_one() {
        let url = site(|_| None).await;
        let t = Transport::new(Limits { fixed: Some(Duration::from_millis(150)), ..short(1000, 1000, 10_000) });
        let r = get(&t, &url, Duration::from_secs(10)).await;
        assert_eq!(r.unwrap_err(), TransportError::Timeout(Cut::Fixed(Duration::from_millis(150))));
    }

    #[tokio::test]
    async fn a_connection_that_is_never_accepted_is_cut_once() {
        // A listener whose accept queue is full drops further connection attempts, so they
        // neither succeed nor fail: the shape of a site that does not answer at all.
        let socket = tokio::net::TcpSocket::new_v4().expect("socket");
        socket.bind("127.0.0.1:0".parse().expect("addr")).expect("bind");
        let addr = socket.local_addr().expect("addr");
        let _listener = socket.listen(1).expect("listen");
        let mut held = Vec::new();
        let mut full = false;
        for _ in 0..16 {
            match std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(200)) {
                Ok(c) => held.push(c),
                Err(_) => {
                    full = true;
                    break;
                }
            }
        }
        assert!(full, "the accept queue never filled");
        let t = Transport::new(short(300, 1000, 10_000));
        let started = Instant::now();
        let mut times = SendTimes::default();
        let req = Request { method: Method::Get, url: format!("http://{addr}/x"), headers: Vec::new(), body: None };
        let r = t.send(&HostQueue::default(), Duration::ZERO, &req, Instant::now() + Duration::from_secs(10), &mut times).await;
        assert_eq!(r.unwrap_err(), TransportError::Timeout(Cut::Connect(Duration::from_millis(300))));
        assert_eq!(times.attempts, 1, "a connect timeout is not retried");
        let took = started.elapsed();
        assert!(took >= Duration::from_millis(300) && took < Duration::from_secs(2), "cut after {took:?}");
    }

    #[test]
    fn learned_limit_rule() {
        let mut h = History::default();
        for ms in 1..=19 {
            h.add(Duration::from_millis(ms * 100));
        }
        assert_eq!(h.limit(Duration::from_secs(20)), None);
        h.add(Duration::from_millis(5000));
        // 20 answers: the p99 by nearest rank is the largest.
        assert_eq!(h.limit(Duration::from_secs(20)), Some(Cut::Learned { limit: Duration::from_secs(40), p99: Duration::from_secs(5), answers: 20 }));
        assert_eq!(h.limit(Duration::from_secs(60)), Some(Cut::Learned { limit: Duration::from_secs(60), p99: Duration::from_secs(5), answers: 20 }));
        // A full window of 100: one slow answer is above the p99, two are not.
        let mut h = History::default();
        for _ in 0..99 {
            h.add(Duration::from_millis(500));
        }
        h.add(Duration::from_secs(9));
        assert_eq!(h.limit(Duration::from_secs(1)), Some(Cut::Learned { limit: Duration::from_secs(4), p99: Duration::from_millis(500), answers: 100 }));
        h.add(Duration::from_secs(9));
        assert_eq!(h.limit(Duration::from_secs(1)), Some(Cut::Learned { limit: Duration::from_secs(72), p99: Duration::from_secs(9), answers: 100 }));
        // Only the last 100 count.
        for _ in 0..100 {
            h.add(Duration::from_millis(10));
        }
        assert_eq!(h.limit(Duration::from_secs(20)), Some(Cut::Learned { limit: Duration::from_secs(20), p99: Duration::from_millis(10), answers: 100 }));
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
