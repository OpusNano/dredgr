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
use std::pin::pin;
use std::sync::Mutex;
use std::task::Poll;
use std::time::Duration;

use bytes::Bytes;
use dredgr_engine::search::{Method, Request, Response};
use http_body_util::{BodyExt as _, Full};
use hyper_util::rt::TokioIo;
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
///
/// Connections are not tied to a thread (D-065): an idle connection is kept as a plain socket,
/// and the search that takes it registers it with its own thread's reactor and drives hyper's
/// HTTP/1 codec inline, in the search's own task. No connection task, no hop to another thread
/// for each read and write, and still one connection per indexer whichever thread searches.
pub struct Transport {
    user_agent: String,
    limits: Limits,
    /// Idle connections, the most recently used last.
    idle: Mutex<Vec<Idle>>,
    /// When a new connection to each host was last ready.
    connected: Mutex<HashMap<String, Instant>>,
    history: Mutex<History>,
}

/// How long an idle connection is kept.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(90);
/// Idle connections kept per host.
pub const MAX_IDLE_PER_HOST: usize = 4;

struct Idle {
    host: String,
    stream: std::net::TcpStream,
    since: Instant,
}

/// Whether an idle socket can carry another request: nothing to read and not closed by the
/// site (a peek that would block). Anything else (the site closed it, sent something unasked,
/// an error) means it cannot.
fn still_open(stream: &std::net::TcpStream) -> bool {
    let mut b = [0u8; 1];
    matches!(stream.peek(&mut b), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock)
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
        Transport {
            user_agent: format!("dredgr/{}", env!("CARGO_PKG_VERSION")),
            limits,
            idle: Mutex::new(Vec::new()),
            connected: Mutex::new(HashMap::new()),
            history: Mutex::new(History::default()),
        }
    }

    /// An idle connection to `host` that is still open, the most recently used first.
    fn checkout(&self, host: &str) -> Option<std::net::TcpStream> {
        let mut idle = self.idle.lock().expect("idle lock");
        let now = Instant::now();
        idle.retain(|c| now.duration_since(c.since) < IDLE_TIMEOUT);
        while let Some(at) = idle.iter().rposition(|c| c.host == host) {
            let c = idle.remove(at);
            if still_open(&c.stream) {
                return Some(c.stream);
            }
        }
        None
    }

    fn checkin(&self, host: &str, stream: std::net::TcpStream) {
        let mut idle = self.idle.lock().expect("idle lock");
        if idle.iter().filter(|c| c.host == host).count() >= MAX_IDLE_PER_HOST {
            let oldest = idle.iter().position(|c| c.host == host).expect("a connection to this host");
            idle.remove(oldest);
        }
        idle.push(Idle { host: host.to_string(), stream, since: Instant::now() });
    }

    /// A new connection to `host` (`name:port`), within the connect limit.
    async fn connect(&self, host: &str) -> Result<tokio::net::TcpStream, TransportError> {
        let limit = self.limits.connect;
        let attempt = async {
            let mut last = None;
            for addr in tokio::net::lookup_host(host).await? {
                match tokio::net::TcpStream::connect(addr).await {
                    Ok(s) => return Ok(s),
                    Err(e) => last = Some(e),
                }
            }
            Err(last.unwrap_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "the name has no addresses")))
        };
        let stream = match tokio::time::timeout(limit, attempt).await {
            Err(_) => return Err(TransportError::Timeout(Cut::Connect(limit))),
            Ok(Err(e)) => return Err(TransportError::Connection(format!("cannot connect to {host}: {e}"))),
            Ok(Ok(s)) => s,
        };
        let _ = stream.set_nodelay(true);
        self.connected.lock().expect("connected lock").insert(host.to_string(), Instant::now());
        Ok(stream)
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
        let host = host_of(&req.url).ok_or_else(|| TransportError::Unsupported(format!("not an absolute URL: {}", req.url)))?;
        let request = self.build(req, host)?;
        let stream = match self.checkout(host) {
            Some(s) => tokio::net::TcpStream::from_std(s).map_err(|e| TransportError::Connection(format!("cannot reuse the connection: {e}")))?,
            None => match self.connect(host).await {
                Ok(s) => s,
                Err(e) => {
                    times.head += started.elapsed();
                    return Err(e);
                }
            },
        };
        let (mut sender, mut conn) = hyper::client::conn::http1::Builder::new()
            .handshake::<_, Full<Bytes>>(TokioIo::new(stream))
            .await
            .map_err(|e| TransportError::Connection(error_chain(&e)))?;
        let stall = self.limits.stall;
        // The exchange and the connection are polled together, here: the connection reads and
        // writes the socket, the exchange waits for the head and reads the body.
        let exchange = async {
            let resp = sender.send_request(request).await;
            let head = Instant::now();
            times.head += head - started;
            let resp = resp.map_err(|e| TransportError::Connection(error_chain(&e)))?;
            let status = resp.status().as_u16();
            let keep = keep_alive(&resp);
            let headers: Vec<(String, String)> =
                resp.headers().iter().map(|(k, v)| (k.as_str().to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned())).collect();
            let body = read_body(resp.into_body(), stall).await;
            times.body += head.elapsed();
            drop(sender);
            Ok::<_, TransportError>((Response { status, headers, body: body? }, keep))
        };
        let mut exchange = pin!(exchange);
        let mut conn_done: Option<hyper::Result<()>> = None;
        let out = std::future::poll_fn(|cx| {
            if conn_done.is_none()
                && let Poll::Ready(r) = conn.poll_without_shutdown(cx)
            {
                conn_done = Some(r);
            }
            exchange.as_mut().poll(cx)
        })
        .await;
        let (resp, keep) = out?;
        if keep {
            // The answer is complete and the exchange has let go of the connection, so the
            // connection finishes at once; the bound only guards against a codec that does not.
            let finished = match conn_done {
                Some(r) => r.is_ok(),
                None => matches!(tokio::time::timeout(Duration::from_secs(1), std::future::poll_fn(|cx| conn.poll_without_shutdown(cx))).await, Ok(Ok(()))),
            };
            if finished {
                let parts = conn.into_parts();
                if parts.read_buf.is_empty()
                    && let Ok(s) = parts.io.into_inner().into_std()
                {
                    self.checkin(host, s);
                }
            }
        }
        Ok(resp)
    }

    /// The request as hyper sends it on a connection: origin-form target and a `Host` header
    /// (the port only when it is not 80), as an HTTP/1.1 client sends them.
    fn build(&self, req: &Request, host: &str) -> Result<hyper::Request<Full<Bytes>>, TransportError> {
        let rest = req.url.split_once("://").map_or("", |(_, r)| r);
        let target = match rest.find(['/', '?']) {
            Some(i) if rest.as_bytes()[i] == b'/' => rest[i..].split('#').next().unwrap_or("/").to_string(),
            Some(i) => format!("/{}", rest[i..].split('#').next().unwrap_or("")),
            None => "/".to_string(),
        };
        let host_header = host.strip_suffix(":80").unwrap_or(host);
        let mut b = hyper::Request::builder()
            .method(match req.method {
                Method::Get => hyper::Method::GET,
                Method::Post => hyper::Method::POST,
            })
            .uri(target)
            .header(hyper::header::HOST, host_header)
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
        b.body(body).map_err(|e| TransportError::Unsupported(format!("cannot send {}: {e}", req.url)))
    }
}

/// Whether the site lets the connection carry another request after this answer.
fn keep_alive(resp: &hyper::Response<hyper::body::Incoming>) -> bool {
    let says = |word: &str| resp.headers().get_all(hyper::header::CONNECTION).iter().any(|v| v.to_str().is_ok_and(|v| v.split(',').any(|t| t.trim().eq_ignore_ascii_case(word))));
    match resp.version() {
        hyper::Version::HTTP_11 => !says("close"),
        hyper::Version::HTTP_10 => says("keep-alive"),
        _ => false,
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
    use std::sync::Arc;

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

    /// A site that answers every request with `answer` and, after each answer, closes the
    /// connection when `close_after` says so. Returns its URL and the count of connections it
    /// accepted.
    async fn counting_site(answer: &'static [u8], close_after: bool) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let url = format!("http://{}/x?a=1", listener.local_addr().expect("addr"));
        let accepted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = Arc::clone(&accepted);
        tokio::spawn(async move {
            loop {
                let (mut s, _) = listener.accept().await.expect("accept");
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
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
                        let head = String::from_utf8_lossy(&buf).to_string();
                        assert!(head.starts_with("GET /x?a=1 HTTP/1.1\r\n"), "origin-form target: {head}");
                        assert!(head.to_ascii_lowercase().contains("\r\nhost: 127.0.0.1:"), "host header: {head}");
                        buf.clear();
                        s.write_all(answer).await.expect("write");
                        if close_after {
                            return;
                        }
                    }
                });
            }
        });
        (url, accepted)
    }

    #[tokio::test]
    async fn a_kept_alive_connection_is_reused() {
        let (url, accepted) = counting_site(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok", false).await;
        let t = Transport::default();
        for _ in 0..5 {
            assert_eq!(get(&t, &url, Duration::from_secs(5)).await.expect("answer").body, b"ok");
        }
        assert_eq!(accepted.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_connection_the_site_closes_is_not_reused() {
        // Said in the answer.
        let (url, accepted) = counting_site(b"HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-length: 2\r\n\r\nok", true).await;
        let t = Transport::default();
        for _ in 0..3 {
            let mut times = SendTimes::default();
            let req = Request { method: Method::Get, url: url.clone(), headers: Vec::new(), body: None };
            let r = t.send(&HostQueue::default(), Duration::ZERO, &req, Instant::now() + Duration::from_secs(5), &mut times).await;
            assert_eq!(r.expect("answer").body, b"ok");
            assert_eq!(times.attempts, 1);
        }
        assert_eq!(accepted.load(std::sync::atomic::Ordering::SeqCst), 3);
        // Not said: the site closes the idle connection after answering. The next request sees
        // that before sending and opens a new connection instead of failing.
        let (url, accepted) = counting_site(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok", true).await;
        for _ in 0..3 {
            let mut times = SendTimes::default();
            let req = Request { method: Method::Get, url: url.clone(), headers: Vec::new(), body: None };
            // Give the site's close time to arrive.
            tokio::time::sleep(Duration::from_millis(20)).await;
            let r = t.send(&HostQueue::default(), Duration::ZERO, &req, Instant::now() + Duration::from_secs(5), &mut times).await;
            assert_eq!(r.expect("answer").body, b"ok");
            assert_eq!(times.attempts, 1, "no failed attempt on a closed idle connection");
        }
        assert_eq!(accepted.load(std::sync::atomic::Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn what_the_site_receives() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let seen = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.expect("accept");
            let mut heads = Vec::new();
            for _ in 0..2 {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let n = s.read(&mut chunk).await.expect("read");
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..end + 4]).to_string();
                        let len: usize = head.lines().find_map(|l| l.strip_prefix("content-length: ")).map_or(0, |v| v.parse().expect("length"));
                        while buf.len() < end + 4 + len {
                            let n = s.read(&mut chunk).await.expect("read");
                            buf.extend_from_slice(&chunk[..n]);
                        }
                        heads.push(String::from_utf8_lossy(&buf).to_string());
                        break;
                    }
                }
                s.write_all(&ok_answer()).await.expect("write");
            }
            heads
        });
        let t = Transport::default();
        let get = Request { method: Method::Get, url: format!("http://{addr}/a/b?q=x%20y#frag"), headers: vec![("Cookie".into(), "k=v".into())], body: None };
        t.send_once(&get, &mut SendTimes::default()).await.expect("get");
        let post = Request { method: Method::Post, url: format!("http://user:pw@{addr}?z=1"), headers: Vec::new(), body: Some("a=1&b=2".into()) };
        t.send_once(&post, &mut SendTimes::default()).await.expect("post");
        let ua = format!("dredgr/{}", env!("CARGO_PKG_VERSION"));
        assert_eq!(
            seen.await.expect("site"),
            vec![
                format!("GET /a/b?q=x%20y HTTP/1.1\r\nhost: {addr}\r\nuser-agent: {ua}\r\ncookie: k=v\r\n\r\n"),
                format!("POST /?z=1 HTTP/1.1\r\nhost: {addr}\r\nuser-agent: {ua}\r\ncontent-type: application/x-www-form-urlencoded\r\ncontent-length: 7\r\n\r\na=1&b=2"),
            ]
        );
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
