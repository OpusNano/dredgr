//! Sending the engine's requests to the sites.
//!
//! What a tracker sees from dredgr is held to what it sees from Prowlarr 2.7.0 (measured,
//! `docs/research/prowlarr-observed.md`): request starts to one host at least 2 s apart (or the
//! definition's larger `requestDelay`), three attempts at most on a 5xx answer to a search's GET
//! (a POST is not asked again; a grab's link not either), four at most on
//! a broken connection (retried at once, as Prowlarr does), one for anything else. The spacing
//! holds where the site sees it: when a request had to open a new connection, the host's next
//! turn counts from when that connection was ready, and otherwise from when the request really
//! started, after the timer woke it, not from the reserved instant. Unlike Prowlarr,
//! connections are kept alive and reused: one connection setup per idle period instead of one
//! per request.
//!
//! How long an attempt may take: a connection must be established within
//! [`Limits::connect`] (10 s), a body must not pause longer than [`Limits::stall`] (30 s), and
//! once an indexer has [`LEARN_AFTER`] complete answers, an attempt is cut after the larger of
//! [`Limits::learned_floor`] (20 s) and [`LEARN_FACTOR`] times the p99 of its recent answers, or
//! after a fixed limit configured for the indexer. The request's own deadline (95 s by default)
//! caps all of them. Each cut is a timeout: one attempt, no retry, as Prowlarr treats
//! timeouts.
//!
//! A request waiting for its host's turn is dropped, unsent, as soon as its indexer goes into
//! back-off ([`Stop`]): a site that answered 429 is not asked again by the requests queued
//! behind that answer, where Prowlarr sends every one of them, 2 s apart (measured). A
//! request whose turn would come after its deadline is not queued at all
//! ([`TransportError::NoTurn`]).
//!
//! HTTPS runs on the same sockets and pool (`crate::tls`); a connection includes its TLS
//! handshake, within the connect limit. Every request asks `Accept-Encoding: gzip, br`, as
//! Prowlarr's do, and a compressed answer is decoded here, before anyone reads it
//! (`crate::decode`); a broken one is [`TransportError::Compressed`], not retried.
//!
//! An indexer may go through a proxy (`crate::proxy`): its connections are then made
//! through it and kept apart from those made without it or through another (each idle
//! connection says which proxy it went through), so a changed proxy never carries a request on
//! the old one's connection. An indexer may be bound to a FlareSolverr (`crate::solver`):
//! a request a site's bot check stops is then solved once and sent again, and later requests
//! carry what it solved.

use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dredgr_engine::search::{Method, Request, Response};
use tokio::time::Instant;

use crate::h1::{self, Conn};
use crate::proxy::{Kind, Proxy};

/// Largest answer accepted from a site.
pub const MAX_BODY: usize = 32 << 20;

/// The codings every request offers: Prowlarr's, all decoded by `crate::decode`.
pub const ACCEPT_ENCODING: &str = "gzip, br";

/// More attempts at most on a 5xx answer to a search's GET (measured: three in all).
pub const RETRIES_5XX: u32 = 2;

/// More attempts on a 5xx answer to a grab's GET: none (observed, `cargo xt compare grabfail`:
/// Prowlarr asked a link answering 500 or 503 once).
pub const GRAB_RETRIES_5XX: u32 = 0;

/// Prowlarr's spacing between request starts to one host (measured: 2.0 s).
pub const HOST_SPACING: Duration = Duration::from_secs(2);

/// How long one attempt may take before it is cut.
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
    /// The least time between two requests to one host: [`HOST_SPACING`] (tests use less).
    pub spacing: Duration,
    /// Whether a native tracker's own limit between requests (AvistaZ's 6.1 s) widens
    /// `spacing`; off only in tests that replay many requests.
    pub tracker_spacing: bool,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            connect: Duration::from_secs(10),
            stall: Duration::from_secs(30),
            learned_floor: Duration::from_secs(20),
            fixed: None,
            spacing: HOST_SPACING,
            tracker_spacing: true,
        }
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
    /// The site's TLS failed: its certificate is not trusted or not for this name, or it
    /// refused the handshake. Not retried: another attempt would fail the same way.
    Tls(String),
    /// The answer was larger than [`MAX_BODY`] (decoded, when it came compressed).
    TooLarge,
    /// The answer came compressed and its data is broken: damaged, cut short, or not what its
    /// `Content-Encoding` names. Not retried, as Prowlarr's one request.
    Compressed(String),
    /// A URL the transport cannot send.
    Unsupported(String),
    /// Not sent: the host's next free turn comes after the request's deadline (too many requests
    /// queued for this host). Not the site's doing.
    NoTurn,
    /// Not sent: the indexer went into back-off while the request waited for its turn.
    Stopped,
    /// The indexer's proxy refused: the request or the credentials, or did not speak its
    /// protocol (`crate::proxy`). Not retried: Prowlarr asks a refusing proxy once.
    Proxy(String),
    /// The proxy works but gave no way to the site: it refused the tunnel or the connection to
    /// it (or a SOCKS4 proxy cannot be given the site's address). The site's failure, not the
    /// proxy's. Not retried, as [`TransportError::Proxy`].
    Unreached(String),
    /// The site's bot check stopped the request and the indexer's FlareSolverr gave no way past
    /// it: it failed, gave up or did not answer (`crate::solver`). Not retried: the
    /// request is not sent again (recorded).
    Solver(String),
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
            TransportError::Tls(e) => write!(f, "TLS failed: {e}"),
            TransportError::TooLarge => write!(f, "the answer is larger than {} MiB", MAX_BODY >> 20),
            TransportError::Compressed(e) => write!(f, "the site's compressed answer is broken: {e}"),
            TransportError::Unsupported(e) => write!(f, "{e}"),
            TransportError::NoTurn => f.write_str("not sent: too many requests are queued for this site; its next turn comes after this request's deadline"),
            TransportError::Stopped => f.write_str("not sent: the indexer went into back-off while this request waited for its turn"),
            TransportError::Proxy(e) | TransportError::Unreached(e) | TransportError::Solver(e) => write!(f, "{e}"),
        }
    }
}

/// Where a request's time went, summed over its attempts (the `Server-Timing` answer header).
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
    /// The host's next turn as the last attempt left it (its send time plus the gap), for
    /// [`HostQueue::give_back`].
    pub left_turn: Option<Instant>,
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

    /// Hand the host's next turn back to the caller's next request: `left` is the turn a request
    /// just left ([`SendTimes::left_turn`]); if no other request has taken a turn after it since,
    /// the next request may go at once. Else nothing changes: those requests keep their spacing.
    /// For a Torznab site's caps fetch and the search that needed it, which Prowlarr sends
    /// back to back.
    pub fn give_back(&self, host: &str, left: Instant) {
        let mut next = self.next.lock().expect("host queue lock");
        if let Some(slot) = next.get_mut(host)
            && *slot == left
        {
            *slot = Instant::now();
        }
    }

    /// Take this host's next turn, unless it comes after the deadline. The turn stays taken if
    /// the caller then gives up waiting for it (a [`Stop`]): later turns were counted from it.
    pub fn reserve(&self, host: &str, gap: Duration, deadline: Instant) -> Turn {
        let mut next = self.next.lock().expect("host queue lock");
        let now = Instant::now();
        let slot = next.entry(host.to_string()).or_insert(now);
        let start = (*slot).max(now);
        if start > deadline {
            return Turn::AfterDeadline;
        }
        *slot = start + gap;
        // tokio's timer has 1 ms ticks: sleeping until an instant that has already come still
        // waits for the next tick.
        if start > now { Turn::At(start) } else { Turn::Now }
    }

    /// Wait for this host's turn. Returns `false` (without waiting) if the turn comes after the
    /// deadline.
    pub async fn wait_turn(&self, host: &str, gap: Duration, deadline: Instant) -> bool {
        match self.reserve(host, gap, deadline) {
            Turn::AfterDeadline => false,
            Turn::Now => true,
            Turn::At(start) => {
                crate::timer::sleep_until(start).await;
                true
            }
        }
    }
}

/// A host's turn as [`HostQueue::reserve`] hands it out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    Now,
    At(Instant),
    AfterDeadline,
}

/// What ends a request's wait for its turn early: its indexer going into back-off.
/// `stopped` is asked before the wait and each time `wake` fires; the indexer fires it whenever
/// it records a failure.
pub struct Stop<'a> {
    pub wake: &'a tokio::sync::Notify,
    pub stopped: &'a (dyn Fn() -> bool + Sync),
}

impl Stop<'_> {
    /// Sleep until `until`; `false` as soon as the wait is stopped (also at the end).
    async fn sleep(&self, until: Instant) -> bool {
        let sleep = crate::timer::sleep_until(until);
        tokio::pin!(sleep);
        loop {
            // Registered before asking, so a failure recorded in between still wakes this.
            let woken = self.wake.notified();
            tokio::pin!(woken);
            woken.as_mut().enable();
            if (self.stopped)() {
                return false;
            }
            tokio::select! {
                biased;
                () = &mut sleep => return !(self.stopped)(),
                () = woken => {}
            }
        }
    }
}

/// One indexer's HTTP client: its own connection pool, so one indexer cannot exhaust or poison
/// another's connections.
///
/// Connections are not tied to a thread: the runtime has one I/O driver for all its
/// threads, so an idle connection stays registered with it (no registration per request)
/// and the search that takes it does the exchange in its own task ([`h1`]). No connection task,
/// no hop to another thread for each read and write, and still one connection per indexer
/// whichever thread searches. The pool belongs to the runtime it was filled on.
pub struct Transport {
    user_agent: String,
    limits: Limits,
    /// Idle connections, the most recently used last.
    idle: Mutex<Vec<Idle>>,
    /// When a new connection to each host was last ready.
    connected: Mutex<HashMap<String, Instant>>,
    history: Mutex<History>,
    /// The roots to trust instead of the system's (tests).
    roots: Option<std::sync::Arc<rustls::RootCertStore>>,
    /// The certificates the indexer's definition accepts where the roots do not (its
    /// `certificates`); set when the definition is compiled, before its first request.
    accepted: std::sync::OnceLock<Vec<crate::tls::Thumbprint>>,
    /// The TLS configuration, made on the first HTTPS connection: the one indexers without
    /// exceptions share, or one of the indexer's own.
    tls: std::sync::OnceLock<std::sync::Arc<rustls::ClientConfig>>,
    /// The service's certificate validation setting, as it stands now (shared, changed
    /// live through the API): which new connections skip the certificate checks
    /// ([`crate::tls::unchecked`]).
    validation: crate::tls::Shared,
    /// The proxy the indexer's requests go through; none: the global proxy's
    /// way.
    proxy: Option<Arc<Proxy>>,
    /// The global proxy as it stands now (shared, changed live through the
    /// API): it carries the requests when `proxy` is none, unless it bypasses the site's host.
    global: crate::proxy::Shared,
    /// The FlareSolverr that gets the indexer's requests past a site's bot check; none: a
    /// challenge is the site's answer as any other.
    solver: Option<Arc<crate::solver::Solver>>,
    /// What the solver last solved for this indexer.
    solved: Mutex<Solved>,
    /// Held while the solver is asked: an indexer's challenges at once share one call.
    solving: tokio::sync::Mutex<()>,
}

/// The cookies a solver last returned for an indexer, and how many times it has solved (a
/// challenged request that finds the count moved on was solved meanwhile).
#[derive(Default)]
struct Solved {
    cookies: Vec<(String, String)>,
    round: u64,
}

/// How long an idle connection is kept.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(90);
/// Idle connections kept per host.
pub const MAX_IDLE_PER_HOST: usize = 4;
/// How often idle connections past [`IDLE_TIMEOUT`] or closed by their site are closed.
pub const IDLE_SWEEP: Duration = Duration::from_secs(15);

struct Idle {
    /// What the connection is to: the host as URLs give it, and whether it is TLS.
    host: String,
    tls: bool,
    /// The proxy it was made through (none: straight to the site).
    via: Option<Arc<Proxy>>,
    /// The site's address when known (through a proxy that resolves names itself it is not), for
    /// the certificate validation setting.
    site_ip: Option<IpAddr>,
    conn: Conn,
    since: Instant,
}

/// A connection with what it was made through, as the pool keeps it.
struct Link {
    conn: Conn,
    via: Option<Arc<Proxy>>,
    site_ip: Option<IpAddr>,
}

/// Whether an idle socket can carry another request: nothing to read and not closed by the
/// site (a peek that would block). Anything else (the site closed it, sent something unasked,
/// an error) means it cannot. Asked of the socket itself, not of the runtime's readiness, which
/// may not have seen the site's close yet.
fn still_open(stream: &tokio::net::TcpStream) -> bool {
    let mut b = 0u8;
    #[cfg(unix)]
    // SAFETY: a one-byte peek into a local, on a socket this function borrows for the call.
    let n = unsafe {
        libc::recv(std::os::fd::AsRawFd::as_raw_fd(stream), (&raw mut b).cast(), 1, libc::MSG_PEEK | libc::MSG_DONTWAIT)
    };
    // Windows: no per-call flag, but the runtime's sockets are non-blocking; the error
    // is `WSAGetLastError`'s, which is the thread's last error.
    #[cfg(windows)]
    // SAFETY: as above.
    let n = unsafe {
        windows_sys::Win32::Networking::WinSock::recv(
            std::os::windows::io::AsRawSocket::as_raw_socket(stream) as _,
            (&raw mut b).cast(),
            1,
            windows_sys::Win32::Networking::WinSock::MSG_PEEK,
        )
    };
    n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::WouldBlock
}

/// A TCP connection to `addr`. Windows answers a refused connection by sending its SYN again,
/// even to this machine: ~2 s per attempt before the refusal is reported, ~8 s for a request's
/// four attempts through a stopped local proxy or FlareSolverr. To a loopback address, where no
/// SYN is lost, dredgr asks for no retransmission (`SIO_TCP_INITIAL_RTO`), so a refusal comes at
/// once as on Linux and macOS; a full accept queue, which Windows refuses too, is then
/// refused at once and left to dredgr's own attempts. Other addresses keep Windows'
/// retransmissions, as does a Windows that refuses the option.
pub(crate) async fn connect_tcp(addr: std::net::SocketAddr) -> std::io::Result<tokio::net::TcpStream> {
    #[cfg(windows)]
    if addr.ip().to_canonical().is_loopback() {
        use windows_sys::Win32::Networking::WinSock::{
            SIO_TCP_INITIAL_RTO, TCP_INITIAL_RTO_DEFAULT_RTT, TCP_INITIAL_RTO_NO_SYN_RETRANSMISSIONS,
            TCP_INITIAL_RTO_PARAMETERS, WSAIoctl,
        };
        let socket = if addr.is_ipv4() { tokio::net::TcpSocket::new_v4()? } else { tokio::net::TcpSocket::new_v6()? };
        // `MaxSynRetransmissions` is a byte; the header's constant, a `USHORT`, is cast to it
        // there too.
        let params = TCP_INITIAL_RTO_PARAMETERS {
            Rtt: TCP_INITIAL_RTO_DEFAULT_RTT as u16,
            MaxSynRetransmissions: TCP_INITIAL_RTO_NO_SYN_RETRANSMISSIONS as u8,
        };
        let mut returned = 0u32;
        // SAFETY: the socket is open and owned by `socket` for the call; the input is `params`, a
        // local of the size given; no output buffer and no overlapped I/O (the call completes).
        let _ = unsafe {
            WSAIoctl(
                std::os::windows::io::AsRawSocket::as_raw_socket(&socket) as _,
                SIO_TCP_INITIAL_RTO,
                (&raw const params).cast(),
                std::mem::size_of::<TCP_INITIAL_RTO_PARAMETERS>() as u32,
                std::ptr::null_mut(),
                0,
                &raw mut returned,
                std::ptr::null_mut(),
                None,
            )
        };
        return socket.connect(addr).await;
    }
    tokio::net::TcpStream::connect(addr).await
}

#[cfg(test)]
pub(crate) fn tests_still_open(stream: &tokio::net::TcpStream) -> bool {
    still_open(stream)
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
    /// The least time between two requests to one host.
    pub fn spacing(&self) -> Duration {
        self.limits.spacing
    }

    /// The least time between two requests to a native tracker whose own limit is `own`.
    pub fn tracker_spacing(&self, own: Duration) -> Duration {
        if self.limits.tracker_spacing { own.max(self.limits.spacing) } else { self.limits.spacing }
    }

    pub fn new(limits: Limits) -> Transport {
        Transport {
            user_agent: format!("dredgr/{}", env!("CARGO_PKG_VERSION")),
            limits,
            idle: Mutex::new(Vec::new()),
            connected: Mutex::new(HashMap::new()),
            history: Mutex::new(History::default()),
            roots: None,
            accepted: std::sync::OnceLock::new(),
            tls: std::sync::OnceLock::new(),
            validation: crate::tls::Shared::default(),
            proxy: None,
            global: crate::proxy::Shared::default(),
            solver: None,
            solved: Mutex::default(),
            solving: tokio::sync::Mutex::new(()),
        }
    }

    /// A transport of the same settings (limits, roots, validation, proxies) without this one's
    /// connections, history or a definition's accepted certificates (set again when the
    /// definition is compiled).
    pub fn fresh(&self) -> Transport {
        Transport {
            roots: self.roots.clone(),
            validation: self.validation.clone(),
            proxy: self.proxy.clone(),
            global: self.global.clone(),
            solver: self.solver.clone(),
            ..Transport::new(self.limits)
        }
    }

    /// A transport for trying `proxy` on this one's sites (the proxy test): [`fresh`]'s
    /// settings, the accepted certificates kept, its requests through `proxy`.
    ///
    /// [`fresh`]: Transport::fresh
    pub fn trying(&self, proxy: Proxy) -> Transport {
        let t = self.fresh().through(Some(proxy)).solving(None);
        if let Some(accepted) = self.accepted.get() {
            t.accept_certificates(accepted.clone());
        }
        t
    }

    /// The same, its requests going through `proxy` (none: straight to the sites).
    pub fn through(mut self, proxy: Option<Proxy>) -> Transport {
        self.proxy = proxy.map(Arc::new);
        self
    }

    /// The same, the global proxy (as it stands at each request) carrying its requests when it
    /// has no proxy of its own.
    pub fn globally(mut self, global: crate::proxy::Shared) -> Transport {
        self.global = global;
        self
    }

    /// The same, a challenge of a site's bot check solved by `solver`; none:
    /// a challenge is an answer as any other.
    pub fn solving(mut self, solver: Option<crate::solver::Solver>) -> Transport {
        self.solver = solver.map(Arc::new);
        self
    }

    /// The solver that gets its requests past a site's bot check.
    pub fn solver(&self) -> Option<&crate::solver::Solver> {
        self.solver.as_deref()
    }

    /// The proxy of its own its requests go through; none: the global proxy's way.
    pub fn proxy(&self) -> Option<&Proxy> {
        self.proxy.as_deref()
    }

    /// The proxy a request to `url` would go through now; none: straight to the site.
    pub fn route_of(&self, url: &str) -> Result<Option<Arc<Proxy>>, TransportError> {
        Ok(self.route(&Site::of(url)?))
    }

    /// Reach the site of `url` as a request would, its proxy's handshake included, without
    /// sending a request (the proxy test): a new connection within the connect
    /// limit, the tunnel through the proxy, the TLS handshake for HTTPS; then closed. A plain
    /// site through an HTTP proxy has no tunnel: the proxy is asked `HEAD url` in absolute form
    /// and its answer's status given (a 407 is the proxy's refusal, as for a request).
    pub async fn reach(&self, url: &str) -> Result<Option<u16>, TransportError> {
        let site = Site::of(url)?;
        let via = self.route(&site);
        let mut link = self.connect(&site, via.as_ref()).await?;
        let Some(p) = via.as_ref().filter(|p| p.kind == Kind::Http && !site.tls) else { return Ok(None) };
        let request = self.build_parts("HEAD", url, std::iter::empty(), None, &site, Some(p))?;
        let limit = self.limits.connect;
        let mut buf = Vec::new();
        let asked = async {
            h1::write_all(&mut link.conn, &request).await?;
            h1::read_head(&mut link.conn, &mut buf).await
        };
        let head = tokio::time::timeout(limit, asked).await.map_err(|_| {
            TransportError::Connection(format!(
                "the http proxy {} did not answer HEAD within {} s",
                p.address(),
                limit.as_secs_f64()
            ))
        })??;
        if head.status == 407 {
            return Err(self.refused_407(p));
        }
        Ok(Some(head.status))
    }

    /// The proxy a request to `site` goes through: the indexer's own, else the global proxy
    /// unless it bypasses the site; none: straight.
    fn route(&self, site: &Site<'_>) -> Option<Arc<Proxy>> {
        match &self.proxy {
            Some(p) => Some(Arc::clone(p)),
            None => self.global.route(site.host, site.tls),
        }
    }

    /// The same, under this certificate validation setting (a shared one follows its changes).
    pub fn validating(mut self, validation: impl Into<crate::tls::Shared>) -> Transport {
        self.validation = validation.into();
        self
    }

    /// The same, trusting `roots` instead of the system's.
    pub fn with_roots(mut self, roots: std::sync::Arc<rustls::RootCertStore>) -> Transport {
        self.roots = Some(roots);
        self
    }

    /// Accept these certificates too where the roots do not (a definition's `certificates`).
    /// Only before the first HTTPS connection, which fixes the configuration; later
    /// calls change nothing.
    pub fn accept_certificates(&self, accepted: Vec<crate::tls::Thumbprint>) {
        if self.tls.get().is_none() {
            let _ = self.accepted.set(accepted);
        }
    }

    /// The TLS configuration of this transport's connections, made the first time.
    async fn tls_config(&self) -> Result<std::sync::Arc<rustls::ClientConfig>, TransportError> {
        if let Some(c) = self.tls.get() {
            return Ok(c.clone());
        }
        let accepted = self.accepted.get().map_or(&[][..], Vec::as_slice);
        let made = match &self.roots {
            Some(roots) => crate::tls::config(roots.clone(), accepted),
            None => {
                let (roots, shared) = crate::tls::system().await.map_err(TransportError::Tls)?;
                if accepted.is_empty() { shared } else { crate::tls::system_config(roots, accepted) }
            }
        };
        Ok(self.tls.get_or_init(|| made).clone())
    }

    /// An idle connection to `site` through `via` that is still open, the most recently used
    /// first.
    fn checkout(&self, site: &Site<'_>, via: Option<&Arc<Proxy>>) -> Option<Link> {
        let mut idle = self.idle.lock().expect("idle lock");
        let now = Instant::now();
        idle.retain(|c| now.duration_since(c.since) < IDLE_TIMEOUT);
        while let Some(at) =
            idle.iter().rposition(|c| c.host == site.host && c.tls == site.tls && same_proxy(c.via.as_ref(), via))
        {
            let c = idle.remove(at);
            if still_open(c.conn.tcp()) && self.allowed(&c) {
                return Some(Link { conn: c.conn, via: c.via, site_ip: c.site_ip });
            }
        }
        None
    }

    /// Close the idle connections kept since [`IDLE_TIMEOUT`] before `now` and those their site
    /// has closed; how many were closed. Run every [`IDLE_SWEEP`] for every indexer (`main`):
    /// otherwise an indexer that is not asked again keeps its last connections for good, half
    /// closed once the site gives up on them.
    pub fn close_idle(&self, now: Instant) -> usize {
        let mut idle = self.idle.lock().expect("idle lock");
        let before = idle.len();
        idle.retain(|c| {
            now.saturating_duration_since(c.since) < IDLE_TIMEOUT && still_open(c.conn.tcp()) && self.allowed(c)
        });
        before - idle.len()
    }

    /// Whether an idle connection may still carry a request: one whose certificate was not
    /// checked only while the setting as it stands now would not check it either. A setting
    /// tightened through the API so never sends over a connection made under the looser
    /// one.
    fn allowed(&self, c: &Idle) -> bool {
        !c.conn.unchecked() || !self.validation.get().checks_site(&c.host, c.site_ip)
    }

    fn checkin(&self, site: &Site<'_>, link: Link) {
        let mut idle = self.idle.lock().expect("idle lock");
        let same = |c: &Idle| c.host == site.host && c.tls == site.tls && same_proxy(c.via.as_ref(), link.via.as_ref());
        if idle.iter().filter(|c| same(c)).count() >= MAX_IDLE_PER_HOST {
            let oldest = idle.iter().position(same).expect("a connection to this site");
            idle.remove(oldest);
        }
        idle.push(Idle {
            host: site.host.to_string(),
            tls: site.tls,
            via: link.via,
            site_ip: link.site_ip,
            conn: link.conn,
            since: Instant::now(),
        });
    }

    /// A new connection to `site` through `via` (or straight), the proxy's handshake and the
    /// TLS handshake included, within the connect limit. Through an HTTP proxy a plain site's
    /// connection is to the proxy itself (requests in absolute form, [`Transport::build_parts`]);
    /// every other way through a proxy is a tunnel to the site (`crate::proxy`).
    async fn connect(&self, site: &Site<'_>, via: Option<&Arc<Proxy>>) -> Result<Link, TransportError> {
        let limit = self.limits.connect;
        let host = site.host;
        let dial = match via {
            Some(p) => p.address().into(),
            None => site.address(),
        };
        let tcp = async {
            let mut last = None;
            for addr in tokio::net::lookup_host(dial.as_ref()).await? {
                match connect_tcp(addr).await {
                    Ok(s) => return Ok(s),
                    Err(e) => last = Some(e),
                }
            }
            Err(last.unwrap_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "the name has no addresses")))
        };
        // Whether the proxy's part is done (the tunnel open; for an HTTP proxy's plain site, the
        // connection to it): what failed after it is the site's, not the proxy's.
        let through = std::sync::atomic::AtomicBool::new(false);
        let attempt = async {
            let mut stream = tcp.await.map_err(|e| match via {
                Some(p) => TransportError::Connection(format!(
                    "cannot connect to the {} proxy {}: {e}",
                    p.kind.word(),
                    p.address()
                )),
                None => TransportError::Connection(format!("cannot connect to {host}: {e}")),
            })?;
            let _ = stream.set_nodelay(true);
            // The site's address decides the certificate checks: the one the connection reached,
            // not another lookup of the name; through a proxy, the one dredgr knows
            // (an address in the URL, SOCKS4's lookup), else none.
            let site_ip = match via {
                None => stream.peer_addr().ok().map(|a| a.ip()),
                Some(p) if p.kind == Kind::Http && !site.tls => None,
                Some(p) => {
                    let (bare, port) = crate::proxy::split_host(host, site.tls);
                    crate::proxy::tunnel(&mut stream, p, bare, port).await?
                }
            };
            through.store(true, std::sync::atomic::Ordering::Relaxed);
            if !site.tls {
                return Ok(Link { conn: Conn::Plain(stream), via: via.cloned(), site_ip });
            }
            let checked = self.validation.get().checks_site(host, site_ip);
            let config = if checked { self.tls_config().await? } else { crate::tls::unchecked() };
            let name = crate::tls::server_name(host).map_err(TransportError::Tls)?;
            let conn = h1::handshake(stream, config, name, !checked).await?;
            Ok(Link { conn, via: via.cloned(), site_ip })
        };
        let tried = tokio::time::timeout(limit, attempt).await;
        if let Some(p) = via {
            self.saw(p, through.into_inner(), &tried);
        }
        let link = match tried {
            Err(_) => return Err(TransportError::Timeout(Cut::Connect(limit))),
            Ok(r) => r?,
        };
        self.connected.lock().expect("connected lock").insert(host.to_string(), Instant::now());
        Ok(link)
    }

    /// Note what a new connection through `proxy` showed of it ([`crate::proxy::Shared::seen`]):
    /// it worked once its part was `through`; before, it failed unless it refused the
    /// site ([`TransportError::Unreached`]).
    fn saw<T>(
        &self,
        proxy: &Proxy,
        through: bool,
        tried: &Result<Result<T, TransportError>, tokio::time::error::Elapsed>,
    ) {
        match tried {
            _ if through => self.global.worked(proxy, crate::indexer::unix_now()),
            Ok(Err(TransportError::Unreached(_))) | Ok(Ok(_)) => {}
            Ok(Err(e)) => self.global.failed(proxy, crate::indexer::unix_now(), e.to_string()),
            Err(_) => self.global.failed(
                proxy,
                crate::indexer::unix_now(),
                format!(
                    "the {} proxy {} gave no way to the site within {} s",
                    proxy.kind.word(),
                    proxy.address(),
                    self.limits.connect.as_secs_f64()
                ),
            ),
        }
    }

    /// An HTTP proxy's 407 to a request dredgr sent with its credentials or without (it wants
    /// some): the proxy's refusal, noted as its failure.
    fn refused_407(&self, p: &Proxy) -> TransportError {
        let why = if p.basic().is_some() {
            "refused the credentials (407)"
        } else {
            "wants credentials (407); give the proxy a user name and password"
        };
        let e = TransportError::Proxy(format!("the http proxy {} {why}", p.address()));
        self.global.failed(p, crate::indexer::unix_now(), e.to_string());
        e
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
    /// (whatever its status) or a transport failure. With a `stop`, a request (or a retry) that
    /// waits for its turn is dropped unsent once the stop says so.
    pub async fn send(
        &self,
        queue: &HostQueue,
        gap: Duration,
        req: &Request,
        deadline: Instant,
        stop: Option<&Stop<'_>>,
        times: &mut SendTimes,
    ) -> Result<Response, TransportError> {
        self.send_with(queue, gap, req, deadline, stop, times, RETRIES_5XX).await
    }

    /// [`Transport::send`] with `retries_5xx` more attempts at most on a 5xx answer to a GET
    /// ([`RETRIES_5XX`] for a search, [`GRAB_RETRIES_5XX`] for a grab).
    #[allow(
        clippy::too_many_arguments,
        reason = "the queue, spacing, deadline, stop and retries are independent inputs"
    )]
    pub async fn send_with(
        &self,
        queue: &HostQueue,
        gap: Duration,
        req: &Request,
        deadline: Instant,
        stop: Option<&Stop<'_>>,
        times: &mut SendTimes,
        retries_5xx: u32,
    ) -> Result<Response, TransportError> {
        self.send_from(queue, gap, req, deadline, stop, times, retries_5xx, false).await
    }

    /// Send `reqs` at once, each as [`Transport::send_with`] would, and answer them in that
    /// order with each one's times. Those to the first request's host share one turn of it, which
    /// keeps the host for `hold` (at least `gap`): a site's limit counts the group, not each of
    /// its requests. The others, and every retry, take their own turns.
    #[allow(
        clippy::too_many_arguments,
        reason = "the queue, spacing, deadline, stop and retries are independent inputs"
    )]
    pub async fn send_together(
        &self,
        queue: &HostQueue,
        gap: Duration,
        hold: Duration,
        reqs: &[Request],
        deadline: Instant,
        stop: Option<&Stop<'_>>,
        retries_5xx: u32,
    ) -> Vec<(Result<Response, TransportError>, SendTimes)> {
        let host = reqs.first().and_then(|r| Site::of(&r.url).ok()).map(|s| s.host.to_string());
        let waited = Instant::now();
        let turn = match &host {
            Some(host) => self.take_turn(queue, host, hold.max(gap), deadline, stop).await,
            None => Ok(()),
        };
        let queued = waited.elapsed();
        let sends = reqs.iter().map(|req| {
            let shared = host.is_some() && Site::of(&req.url).is_ok_and(|s| Some(s.host) == host.as_deref());
            let turn = turn.clone();
            async move {
                let mut t = SendTimes::default();
                if !shared {
                    let resp = self.send_from(queue, gap, req, deadline, stop, &mut t, retries_5xx, false).await;
                    return (resp, t);
                }
                t.queue = queued;
                let resp = match turn {
                    Ok(()) => self.send_from(queue, gap, req, deadline, stop, &mut t, retries_5xx, true).await,
                    Err(e) => Err(e),
                };
                (resp, t)
            }
        });
        crate::sync::run::join_all(sends.collect()).await
    }

    /// Take `host`'s next turn and hold it for `gap`, waiting for it unless the stop says so.
    async fn take_turn(
        &self,
        queue: &HostQueue,
        host: &str,
        gap: Duration,
        deadline: Instant,
        stop: Option<&Stop<'_>>,
    ) -> Result<(), TransportError> {
        if stop.is_some_and(|s| (s.stopped)()) {
            return Err(TransportError::Stopped);
        }
        match queue.reserve(host, gap, deadline) {
            Turn::AfterDeadline => Err(TransportError::NoTurn),
            Turn::Now => Ok(()),
            Turn::At(start) => match stop {
                None => {
                    crate::timer::sleep_until(start).await;
                    Ok(())
                }
                Some(s) if s.sleep(start).await => Ok(()),
                Some(_) => Err(TransportError::Stopped),
            },
        }
    }

    /// [`Transport::send_with`], whose first attempt goes at once when `turn_taken` (the caller
    /// took the host's turn for it).
    #[allow(
        clippy::too_many_arguments,
        reason = "the queue, spacing, deadline, stop and retries are independent inputs"
    )]
    async fn send_from(
        &self,
        queue: &HostQueue,
        gap: Duration,
        req: &Request,
        deadline: Instant,
        stop: Option<&Stop<'_>>,
        times: &mut SendTimes,
        retries_5xx: u32,
        turn_taken: bool,
    ) -> Result<Response, TransportError> {
        let host = Site::of(&req.url)?.host;
        let (mut answers_5xx, mut broken) = (0, 0);
        let mut wait = !turn_taken;
        let mut solver_asked = false;
        loop {
            let waited = Instant::now();
            if wait {
                self.take_turn(queue, host, gap, deadline, stop).await?;
            }
            let started = Instant::now();
            times.queue += started - waited;
            times.attempts += 1;
            let (until, cut) = match self.attempt_limit() {
                Some((limit, cut)) if started + limit < deadline => (started + limit, cut),
                _ => (deadline, Cut::Deadline),
            };
            let round = self.solver.as_ref().map(|_| self.solved.lock().expect("solved lock").round);
            let attempt = tokio::time::timeout_at(until, self.send_once(req, times)).await;
            let ready = self.connected.lock().expect("connected lock").get(host).copied();
            let sent = ready.filter(|&r| r > started).unwrap_or(started);
            queue.not_before(host, sent + gap);
            times.left_turn = Some(sent + gap);
            if let Ok(Ok(resp)) = &attempt
                && resp.status < 400
            {
                self.history.lock().expect("history lock").add(started.elapsed());
            }
            match attempt {
                Err(_) => return Err(TransportError::Timeout(cut)),
                Ok(Ok(resp)) if !solver_asked && self.solver.is_some() && crate::solver::challenged(&resp) => {
                    solver_asked = true;
                    self.solve(req, round.unwrap_or(0), deadline).await?;
                    wait = true;
                }
                // A POST is not asked again after a 5xx (observed: `dl-before-500`,
                // `dl-post-500`, `post-500`): the site may have acted on it.
                Ok(Ok(resp)) if resp.status >= 500 && answers_5xx < retries_5xx && req.method == Method::Get => {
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

    /// One attempt, no retries, no spacing. Adds its head and body times to `times`. Bound to
    /// a solver, the request carries what it last solved ([`crate::solver::dressed`]).
    pub async fn send_once(&self, req: &Request, times: &mut SendTimes) -> Result<Response, TransportError> {
        let site = Site::of(&req.url)?;
        let via = self.route(&site);
        let request = match &self.solver {
            None => self.build(req, &site, via.as_deref())?,
            Some(_) => {
                let agent = self.global.agent(site.host);
                let dressed =
                    crate::solver::dressed(req, agent.as_deref(), &self.solved.lock().expect("solved lock").cookies);
                self.build(&dressed, &site, via.as_deref())?
            }
        };
        self.exchange(&site, via.as_ref(), &request, times, self.limits.stall).await
    }

    /// Ask the solver past the challenge `req` met, sent when it had solved `round` times
    /// unless another request's call has solved since, one call, within the solver's
    /// timeout and [`crate::solver::SLACK`] (and the request's deadline); its agent kept for
    /// the host, its cookies for the indexer.
    async fn solve(&self, req: &Request, round: u64, deadline: Instant) -> Result<(), TransportError> {
        let solver = self.solver.as_ref().expect("a solver");
        let _one = self.solving.lock().await;
        if self.solved.lock().expect("solved lock").round != round {
            return Ok(());
        }
        let fail = |why: &str| {
            TransportError::Solver(format!(
                "the site's bot check stopped the request and FlareSolverr at {} {why}",
                without_query(&solver.url)
            ))
        };
        let full = solver.timeout + crate::solver::SLACK;
        let limit = full.min(deadline.saturating_duration_since(Instant::now()));
        let answer = self.ask_solver(solver, &crate::solver::command(req, solver.timeout), limit).await;
        // What it says of the solver itself (the health check): not asked, no answer in
        // its own time, or an answer not FlareSolverr's is its failure; an answer of its own,
        // a solution or not, shows it works (a challenge it cannot pass is the site's).
        let solution = match answer {
            Ok(answer) => {
                let solution = crate::solver::solution(&answer);
                match &solution {
                    Err(why) if !crate::solver::spoke(&answer) => self.global.solver_failed(
                        solver,
                        crate::indexer::unix_now(),
                        format!("the FlareSolverr at {} {why}", without_query(&solver.url)),
                    ),
                    _ => self.global.solver_worked(solver, crate::indexer::unix_now()),
                }
                solution.map_err(|why| fail(&why))?
            }
            Err(why) => {
                if limit == full || !why.starts_with("did not answer") {
                    self.global.solver_failed(
                        solver,
                        crate::indexer::unix_now(),
                        format!("the FlareSolverr at {} {why}", without_query(&solver.url)),
                    );
                }
                return Err(fail(&why));
            }
        };
        self.global.set_agent(Site::of(&req.url)?.host, &solution.user_agent);
        let mut solved = self.solved.lock().expect("solved lock");
        solved.cookies = solution.cookies;
        solved.round += 1;
        Ok(())
    }

    /// Send `command` to `solver`'s API, within `limit`, the global proxy's way (never the
    /// indexer's proxy: recorded): its answer, or why there is none.
    pub async fn ask_solver(
        &self,
        solver: &crate::solver::Solver,
        command: &[u8],
        limit: Duration,
    ) -> Result<Response, String> {
        let endpoint = solver.endpoint();
        let site = Site::of(&endpoint).map_err(|e| format!("could not be asked: {e}"))?;
        let via = self.global.route(site.host, site.tls);
        self.call_via(via, "POST", &endpoint, &[], Some(command), limit).await.map_err(|e| match e {
            TransportError::Timeout(_) => format!("did not answer within {} s", limit.as_secs()),
            e => format!("could not be asked: {e}"),
        })
    }

    /// One request outside the engine's (an app's API): any method, a JSON body, the
    /// whole exchange within `limit` (connection included), no retries or spacing: the caller
    /// decides what a failure means. Shares the pool, TLS and decoding of the engine's requests.
    pub async fn call(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        json: Option<&[u8]>,
        limit: Duration,
    ) -> Result<Response, TransportError> {
        hide_credentials(url, headers);
        self.call_via(self.route(&Site::of(url)?), method, url, headers, json, limit).await
    }

    /// [`Transport::call`] through `via` (none: straight).
    async fn call_via(
        &self,
        via: Option<Arc<Proxy>>,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        json: Option<&[u8]>,
        limit: Duration,
    ) -> Result<Response, TransportError> {
        let site = Site::of(url)?;
        let request = self.build_parts(
            method,
            url,
            headers.iter().copied(),
            json.map(|b| ("application/json", b)),
            &site,
            via.as_deref(),
        )?;
        let mut times = SendTimes::default();
        tokio::time::timeout(limit, self.exchange(&site, via.as_ref(), &request, &mut times, limit))
            .await
            .map_err(|_| TransportError::Timeout(Cut::Fixed(limit)))?
    }

    /// Write `request` on a connection to `site` (a kept one, or a new one) and read the answer;
    /// the connection is kept when the answer ended cleanly. A body may pause up to `stall`.
    async fn exchange(
        &self,
        site: &Site<'_>,
        via: Option<&Arc<Proxy>>,
        request: &[u8],
        times: &mut SendTimes,
        stall: Duration,
    ) -> Result<Response, TransportError> {
        let started = Instant::now();
        let mut link = match self.checkout(site, via) {
            Some(s) => s,
            None => match self.connect(site, via).await {
                Ok(s) => s,
                Err(e) => {
                    times.head += started.elapsed();
                    return Err(e);
                }
            },
        };
        let mut buf = Vec::new();
        let exchanged = async {
            h1::write_all(&mut link.conn, request).await?;
            h1::read_head(&mut link.conn, &mut buf).await
        }
        .await;
        let head = Instant::now();
        times.head += head - started;
        let answer = exchanged?;
        // An HTTP proxy that carries the request itself answers 407 for credentials it refuses
        // (sent with every request, `crate::proxy`), or that it wants and has not been given.
        if answer.status == 407
            && let Some(p) = via.filter(|p| p.kind == Kind::Http && !site.tls)
        {
            return Err(self.refused_407(p));
        }
        let body = h1::read_body(&mut link.conn, &answer, &mut buf, stall).await;
        times.body += head.elapsed();
        let (body, clean_end) = body?;
        if answer.keep_alive && clean_end && link.conn.nothing_buffered() {
            self.checkin(site, link);
        }
        let mut headers = answer.headers;
        let decoding = Instant::now();
        let body = crate::decode::decode(&mut headers, body, MAX_BODY);
        times.body += decoding.elapsed();
        let body = body.map_err(|e| match e {
            crate::decode::Broken::TooLarge => TransportError::TooLarge,
            e => TransportError::Compressed(e.to_string()),
        })?;
        Ok(Response { status: answer.status, headers, body })
    }

    /// The request as an HTTP/1.1 client writes it on a connection: origin-form target, `Host`
    /// (the port only when it is not 80) and `User-Agent` first, then the definition's headers,
    /// `Accept-Encoding` ([`ACCEPT_ENCODING`], unless the definition sets its own), and a form
    /// body with its type and length. Names are lower-case and one name's lines are
    /// written together, in the order the names first appear, as hyper writes them (pinned by
    /// `what_the_site_receives`). Targets, names and values are checked by the `http` crate's
    /// rules. Framing headers from a definition are dropped: the transport frames the body (no
    /// definition sets them). A definition's own `User-Agent` replaces dredgr's (Prowlarr sends
    /// only the definition's).
    ///
    /// Through an HTTP proxy, a plain site's request goes to the proxy: the target in absolute
    /// form (scheme, host as the URL gives it, path and query; no user info, no fragment) and the
    /// proxy's credentials last (`proxy-authorization`), the rest as above.
    fn build(&self, req: &Request, site: &Site<'_>, via: Option<&Proxy>) -> Result<Vec<u8>, TransportError> {
        let method = match req.method {
            Method::Get => "GET",
            Method::Post => "POST",
        };
        // A body is a form unless the request names its type (a native tracker's JSON-RPC call,
        // BroadcasTheNet's), which then is not written twice.
        let own_type = req
            .body
            .as_ref()
            .and_then(|_| req.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-type")))
            .map(|(_, v)| v.as_str());
        let headers = req
            .headers
            .iter()
            .filter(|(k, _)| own_type.is_none() || !k.eq_ignore_ascii_case("content-type"))
            .map(|(k, v)| (k.as_str(), v.as_str()));
        self.build_parts(
            method,
            &req.url,
            headers,
            req.body.as_deref().map(|b| (own_type.unwrap_or("application/x-www-form-urlencoded"), b.as_bytes())),
            site,
            via,
        )
    }

    /// [`Transport::build`] of any method and a body of any type (`body`: its type and bytes;
    /// the type is sent even for an empty body, the length for a body that is not and for any
    /// POST).
    #[allow(clippy::too_many_arguments, reason = "a request's parts and the way it goes are independent inputs")]
    fn build_parts<'h>(
        &self,
        method: &str,
        url: &str,
        headers: impl Iterator<Item = (&'h str, &'h str)> + Clone,
        body: Option<(&str, &[u8])>,
        site: &Site<'_>,
        via: Option<&Proxy>,
    ) -> Result<Vec<u8>, TransportError> {
        let refuse =
            |e: &dyn std::fmt::Display| TransportError::Unsupported(format!("cannot send {}: {e}", without_query(url)));
        let rest = url.split_once("://").map_or("", |(_, r)| r);
        let target = match rest.find(['/', '?']) {
            Some(i) if rest.as_bytes()[i] == b'/' => rest[i..].split('#').next().unwrap_or("/").to_string(),
            Some(i) => format!("/{}", rest[i..].split('#').next().unwrap_or("")),
            None => "/".to_string(),
        };
        let target = hyper::Uri::try_from(target).map_err(|e| refuse(&e))?;
        let host_header = site.host.strip_suffix(if site.tls { ":443" } else { ":80" }).unwrap_or(site.host);
        let mut lines: Vec<(hyper::header::HeaderName, &str)> = Vec::with_capacity(headers.size_hint().0 + 4);
        lines.push((hyper::header::HOST, host_header));
        let own_agent = headers.clone().find(|(k, _)| k.eq_ignore_ascii_case("user-agent")).map(|(_, v)| v);
        lines.push((hyper::header::USER_AGENT, own_agent.unwrap_or(&self.user_agent)));
        for (k, v) in headers {
            let name = hyper::header::HeaderName::from_bytes(k.as_bytes()).map_err(|e| refuse(&e))?;
            if name == hyper::header::CONTENT_LENGTH
                || name == hyper::header::TRANSFER_ENCODING
                || name == hyper::header::USER_AGENT
            {
                continue;
            }
            lines.push((name, v));
        }
        // Prowlarr's codings, unless the definition asks its own.
        if !lines.iter().any(|(n, _)| *n == hyper::header::ACCEPT_ENCODING) {
            lines.push((hyper::header::ACCEPT_ENCODING, ACCEPT_ENCODING));
        }
        let length;
        if let Some((content_type, _)) = body {
            lines.push((hyper::header::CONTENT_TYPE, content_type));
        }
        // A POST always says its length, `0` for none (Prowlarr's, observed `dl-post`: a
        // download block's POST with no body has `Content-Length: 0` and no type; some servers
        // answer 411 to a POST without a length).
        if body.is_some_and(|(_, b)| !b.is_empty()) || method == "POST" {
            length = body.map_or(0, |(_, b)| b.len()).to_string();
            lines.push((hyper::header::CONTENT_LENGTH, &length));
        }
        let body = body.map(|(_, b)| b).filter(|b| !b.is_empty());
        let absolute = via.is_some_and(|p| p.kind == Kind::Http) && !site.tls;
        let credentials = via.and_then(Proxy::basic).filter(|_| absolute);
        if let Some(c) = &credentials {
            lines.push((hyper::header::PROXY_AUTHORIZATION, c));
        }
        for (_, v) in &lines {
            // `HeaderValue::from_str`'s rule: visible ASCII, space and tab.
            if !v.bytes().all(|b| (32..127).contains(&b) || b == b'\t') {
                return Err(refuse(&"failed to parse header value"));
            }
        }
        let pq = target.path_and_query().map_or("/", |p| p.as_str());
        let mut out = Vec::with_capacity(
            64 + pq.len()
                + lines.iter().map(|(k, v)| k.as_str().len() + v.len() + 4).sum::<usize>()
                + body.map_or(0, <[u8]>::len),
        );
        out.extend_from_slice(method.as_bytes());
        out.push(b' ');
        if absolute {
            out.extend_from_slice(b"http://");
            out.extend_from_slice(site.host.as_bytes());
        }
        out.extend_from_slice(pq.as_bytes());
        out.extend_from_slice(b" HTTP/1.1\r\n");
        for (first, (first_name, _)) in lines.iter().enumerate() {
            if lines[..first].iter().any(|(n, _)| n == first_name) {
                continue;
            }
            for (name, value) in lines[first..].iter().filter(|(n, _)| n == first_name) {
                out.extend_from_slice(name.as_str().as_bytes());
                out.extend_from_slice(b": ");
                out.extend_from_slice(value.as_bytes());
                out.extend_from_slice(b"\r\n");
            }
        }
        out.extend_from_slice(b"\r\n");
        if let Some(b) = body {
            out.extend_from_slice(b);
        }
        Ok(out)
    }
}

/// Whether two connections went the same way: straight, or through equal proxies.
fn same_proxy(a: Option<&Arc<Proxy>>, b: Option<&Arc<Proxy>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a == b,
        _ => false,
    }
}

/// A URL without its query and fragment, for messages: API keys and passkeys travel in the
/// query, and messages reach the apps and the log.
pub(crate) fn without_query(url: &str) -> &str {
    url.split(['?', '#']).next().unwrap_or("")
}

/// The values of `headers` that carry credentials (an API key, an `Authorization`, cookies)
/// hidden from the log for `url`'s host, in place of those the last request to it sent: the
/// error a request returns may be logged after the caller let go of them.
fn hide_credentials(url: &str, headers: &[(&str, &str)]) {
    let mut values = Vec::new();
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("x-api-key") {
            values.push(*value);
        } else if name.eq_ignore_ascii_case("authorization") {
            values.push(*value);
            values.extend(value.split_once(' ').map(|(_, token)| token.trim()));
        } else if name.eq_ignore_ascii_case("cookie") {
            values.extend(value.split(';').filter_map(|c| c.split_once('=')).map(|(_, v)| v.trim()));
        }
    }
    crate::log::hide::keep(&format!("call {}", host_of(url).unwrap_or(url)), values);
}

/// The host (and port) of an absolute URL.
pub fn host_of(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    Some(authority.rsplit_once('@').map_or(authority, |(_, h)| h))
}

/// Where a request goes: its host as the URL gives it (`name`, `name:port`, `[v6]:port`), and
/// whether it is HTTPS.
struct Site<'a> {
    host: &'a str,
    tls: bool,
}

impl<'a> Site<'a> {
    fn of(url: &'a str) -> Result<Site<'a>, TransportError> {
        let not = |why: &str| TransportError::Unsupported(format!("{why}: {}", without_query(url)));
        let (scheme, _) = url.split_once("://").ok_or_else(|| not("not an absolute URL"))?;
        let tls = if scheme.eq_ignore_ascii_case("https") {
            true
        } else if scheme.eq_ignore_ascii_case("http") {
            false
        } else {
            return Err(not("not an HTTP or HTTPS URL"));
        };
        let host = host_of(url).filter(|h| !h.is_empty()).ok_or_else(|| not("no host in the URL"))?;
        Ok(Site { host, tls })
    }

    /// The host with its port: the URL's, or the scheme's default.
    fn address(&self) -> std::borrow::Cow<'a, str> {
        let has_port = match self.host.rfind(']') {
            Some(close) => self.host[close..].contains(':'),
            None => self.host.contains(':'),
        };
        if has_port { self.host.into() } else { format!("{}:{}", self.host, if self.tls { 443 } else { 80 }).into() }
    }
}

#[cfg(test)]
pub(crate) mod tests {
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
        Limits {
            connect: Duration::from_millis(connect),
            stall: Duration::from_millis(stall),
            learned_floor: Duration::from_millis(floor),
            fixed: None,
            spacing: HOST_SPACING,
            tracker_spacing: true,
        }
    }

    async fn get(t: &Transport, url: &str, within: Duration) -> Result<Response, TransportError> {
        let req = Request { method: Method::Get, url: url.to_string(), headers: Vec::new(), body: None };
        t.send(&HostQueue::default(), Duration::ZERO, &req, Instant::now() + within, None, &mut SendTimes::default())
            .await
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
        let url = site(|n| (n < LEARN_AFTER).then(|| (ok_answer(), false))).await;
        let t = Transport::new(short(1000, 1000, 250));
        for i in 0..LEARN_AFTER {
            assert_eq!(get(&t, &url, Duration::from_secs(10)).await.expect("answer").body, b"ok", "answer {i}");
            if i + 1 < LEARN_AFTER {
                assert!(t.attempt_limit().is_none(), "no limit before {LEARN_AFTER} answers");
            }
        }
        assert!(
            matches!(t.attempt_limit(), Some((d, Cut::Learned { answers: LEARN_AFTER, .. })) if d == Duration::from_millis(250))
        );
        let started = Instant::now();
        let r = get(&t, &url, Duration::from_secs(10)).await;
        assert!(matches!(r, Err(TransportError::Timeout(Cut::Learned { answers: LEARN_AFTER, .. }))), "{r:?}");
        let took = started.elapsed();
        assert!(took >= Duration::from_millis(250) && took < Duration::from_secs(2), "cut after {took:?}");
        let r = get(&t, &url, Duration::from_millis(100)).await;
        assert_eq!(
            r.unwrap_err(),
            TransportError::Timeout(Cut::Deadline),
            "the request's deadline wins when it comes first"
        );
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
        #[cfg(not(windows))]
        let ip = std::net::Ipv4Addr::LOCALHOST;
        // Windows refuses them instead and sends the SYN again, which reads as no answer; but
        // not on loopback, where dredgr asks for no second SYN ([`connect_tcp`]): this
        // machine's own address on its network (a UDP `connect` sends nothing) keeps the retries.
        #[cfg(windows)]
        let ip = {
            let probe = std::net::UdpSocket::bind("0.0.0.0:0").expect("udp");
            probe.connect("192.0.2.1:9").expect("a route out");
            match probe.local_addr().expect("addr").ip() {
                std::net::IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() => ip,
                other => panic!("no address of this machine's own: {other}"),
            }
        };
        socket.bind((ip, 0).into()).expect("bind");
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
        let r = t
            .send(
                &HostQueue::default(),
                Duration::ZERO,
                &req,
                Instant::now() + Duration::from_secs(10),
                None,
                &mut times,
            )
            .await;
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

    /// A local HTTPS site with `config`'s certificate, at 127.0.0.2 (a loopback address the
    /// certificate validation setting does not exempt), answering every request with
    /// `answer`; the heads it received, and how many connections it accepted.
    fn tls_site(
        config: Arc<rustls::ServerConfig>,
        answer: &'static [u8],
    ) -> (String, Heads, Arc<std::sync::atomic::AtomicUsize>) {
        tls_site_at("127.0.0.2", "127.0.0.2", config, answer)
    }

    /// What a test site received: request heads, or the error it read instead.
    type Heads = Arc<Mutex<Vec<String>>>;

    /// The same, listening at `bind` and reached in its URL as `host`.
    fn tls_site_at(
        bind: &str,
        host: &str,
        config: Arc<rustls::ServerConfig>,
        answer: &'static [u8],
    ) -> (String, Heads, Arc<std::sync::atomic::AtomicUsize>) {
        use std::io::{Read as _, Write as _};
        // A name (`localhost`) may resolve to `::1` first: the site listens there too, on the same
        // port, so a connection by name reaches this site whichever address it takes, never
        // another test's site on that port at `::1` (seen once: a `[::1]` site of the same test
        // answered a `localhost` request). Not a socket held bound and not listening at `::1`:
        // Linux refuses a connection to one, macOS drops it unanswered.
        let listeners = loop {
            let listener = std::net::TcpListener::bind((bind, 0)).expect("bind");
            if host.parse::<std::net::IpAddr>().is_ok() || host.starts_with('[') {
                break vec![listener];
            }
            let port = listener.local_addr().expect("addr").port();
            if let Ok(v6) = std::net::TcpListener::bind((std::net::Ipv6Addr::LOCALHOST, port)) {
                break vec![listener, v6];
            }
        };
        let url = format!("https://{host}:{}/x?a=1", listeners[0].local_addr().expect("addr").port());
        let heads = Arc::new(Mutex::new(Vec::new()));
        let accepted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        for listener in listeners {
            let (config, seen, count) = (Arc::clone(&config), Arc::clone(&heads), Arc::clone(&accepted));
            std::thread::spawn(move || {
                for s in listener.incoming() {
                    let Ok(s) = s else { return };
                    count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let (config, seen) = (Arc::clone(&config), Arc::clone(&seen));
                    std::thread::spawn(move || {
                        let mut s = rustls::StreamOwned::new(rustls::ServerConnection::new(config).expect("server"), s);
                        let mut buf = Vec::new();
                        let mut chunk = [0u8; 4096];
                        loop {
                            while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                                match s.read(&mut chunk) {
                                    Ok(0) => return,
                                    Err(e) => return seen.lock().expect("heads").push(format!("error: {e}")),
                                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                                }
                            }
                            seen.lock().expect("heads").push(String::from_utf8_lossy(&buf).into_owned());
                            buf.clear();
                            if s.write_all(answer).and_then(|()| s.flush()).is_err() {
                                return;
                            }
                        }
                    });
                }
            });
        }
        (url, heads, accepted)
    }

    #[tokio::test]
    async fn https_sites_are_reached_and_their_connections_kept() {
        let pki = crate::tls::testing::pki();
        let (url, heads, accepted) = tls_site(pki.site.clone(), b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok");
        let t = Transport::default().with_roots(pki.roots.clone());
        for _ in 0..3 {
            assert_eq!(get(&t, &url, Duration::from_secs(5)).await.expect("answer").body, b"ok");
        }
        assert_eq!(accepted.load(std::sync::atomic::Ordering::SeqCst), 1);
        let port = url.split(':').nth(2).and_then(|p| p.split('/').next()).expect("port");
        let ua = format!("dredgr/{}", env!("CARGO_PKG_VERSION"));
        assert_eq!(
            heads.lock().expect("heads")[0],
            format!(
                "GET /x?a=1 HTTP/1.1\r\nhost: 127.0.0.2:{port}\r\nuser-agent: {ua}\r\naccept-encoding: gzip, br\r\n\r\n"
            )
        );
    }

    /// A certificate dredgr cannot trust, or one for another name, fails the request with the
    /// reason, after one connection: another attempt would fail the same way. The site is told
    /// why with an alert, as other clients do.
    #[tokio::test]
    async fn an_untrusted_certificate_fails_once_and_says_why() {
        let pki = crate::tls::testing::pki();
        let cases = [
            (&pki.self_signed, "invalid peer certificate: UnknownIssuer", "UnknownCA"),
            (
                &pki.other_name,
                "invalid peer certificate: certificate not valid for name \"127.0.0.2\"",
                "BadCertificate",
            ),
        ];
        for (server, why, alert) in cases {
            let (url, heads, accepted) = tls_site(server.clone(), b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok");
            let t = Transport::default().with_roots(pki.roots.clone());
            match get(&t, &url, Duration::from_secs(5)).await {
                Err(TransportError::Tls(e)) => assert!(e.starts_with(why), "{e}"),
                other => panic!("{other:?}"),
            }
            assert_eq!(accepted.load(std::sync::atomic::Ordering::SeqCst), 1);
            let deadline = Instant::now() + Duration::from_secs(5);
            while heads.lock().expect("heads").is_empty() && Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert_eq!(*heads.lock().expect("heads"), [format!("error: received fatal alert: {alert}")]);
        }
    }

    /// A definition's `certificates`: the site's own certificate, by its thumbprint, is
    /// accepted where the roots refuse it, whatever their reason; an issuer's thumbprint or
    /// another certificate's is not; a trusted site stays trusted; and an indexer that lists
    /// nothing still refuses the certificate another indexer accepts (no shared trust or session).
    #[tokio::test]
    async fn a_listed_certificate_is_accepted_by_its_indexer_alone() {
        let pki = crate::tls::testing::pki();
        let [site, other_name, self_signed, ca] = &pki.ders;
        let print = |der: &rustls::pki_types::CertificateDer<'_>| dredgr_engine::sha1::sha1(der);
        let cases = [
            ("self-signed, its own", &pki.self_signed, vec![print(self_signed)], None),
            ("another name, its own", &pki.other_name, vec![print(other_name)], None),
            ("self-signed, its own among others", &pki.self_signed, vec![print(site), print(self_signed)], None),
            (
                "self-signed, another's",
                &pki.self_signed,
                vec![print(other_name)],
                Some("invalid peer certificate: UnknownIssuer"),
            ),
            (
                "another name, its issuer's",
                &pki.other_name,
                vec![print(ca)],
                Some("invalid peer certificate: certificate not valid for name"),
            ),
            ("trusted, another's listed", &pki.site, vec![print(self_signed)], None),
        ];
        for (case, server, listed, refused) in cases {
            let (url, _, accepted) = tls_site(server.clone(), b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok");
            let t = Transport::default().with_roots(pki.roots.clone());
            t.accept_certificates(listed);
            for _ in 0..2 {
                match (get(&t, &url, Duration::from_secs(5)).await, refused) {
                    (Ok(r), None) => assert_eq!(r.body, b"ok", "{case}"),
                    (Err(TransportError::Tls(e)), Some(why)) => assert!(e.starts_with(why), "{case}: {e}"),
                    (other, _) => panic!("{case}: {other:?}"),
                }
            }
            assert_eq!(
                accepted.load(std::sync::atomic::Ordering::SeqCst),
                if refused.is_some() { 2 } else { 1 },
                "{case}: one connection kept, or one attempt per refused request"
            );
        }
        let (url, _, _) = tls_site(pki.self_signed.clone(), b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok");
        let listing = Transport::default().with_roots(pki.roots.clone());
        listing.accept_certificates(vec![print(self_signed)]);
        assert!(get(&listing, &url, Duration::from_secs(5)).await.is_ok());
        let plain = Transport::default().with_roots(pki.roots.clone());
        assert!(matches!(get(&plain, &url, Duration::from_secs(5)).await, Err(TransportError::Tls(_))));
        plain.accept_certificates(vec![print(self_signed)]);
        assert!(
            matches!(get(&plain, &url, Duration::from_secs(5)).await, Err(TransportError::Tls(_))),
            "the first connection fixed the exceptions"
        );
    }

    /// The certificate validation setting: a site addressed as this machine is not
    /// checked under any setting, other loopback addresses are under "enabled" only (they are
    /// local), and "disabled" accepts any certificate. Checked or not, an accepted connection is
    /// kept and used again.
    #[tokio::test]
    async fn the_validation_setting_skips_the_checks_it_names() {
        use crate::tls::Validation::{self, *};
        let pki = crate::tls::testing::pki();
        let ok = b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok";
        // (bind, host in the URL, certificate, accepted under enabled, local addresses, disabled)
        let cases: [(&str, &str, &Arc<rustls::ServerConfig>, [bool; 3]); 7] = [
            ("127.0.0.1", "localhost", &pki.self_signed, [true, true, true]),
            ("127.0.0.1", "localhost", &pki.other_name, [true, true, true]),
            ("127.0.0.1", "127.0.0.1", &pki.self_signed, [true, true, true]),
            ("::1", "[::1]", &pki.self_signed, [true, true, true]),
            ("127.0.0.2", "127.0.0.2", &pki.self_signed, [false, true, true]),
            ("127.0.0.2", "127.0.0.2", &pki.other_name, [false, true, true]),
            ("127.0.0.2", "127.0.0.2", &pki.site, [true, true, true]),
        ];
        for (bind, host, server, want) in cases {
            for (validation, want) in [Enabled, DisabledForLocalAddresses, Disabled].into_iter().zip(want) {
                let (url, _, accepted) = tls_site_at(bind, host, server.clone(), ok);
                let t = Transport::default().with_roots(pki.roots.clone()).validating(validation);
                for _ in 0..2 {
                    match get(&t, &url, Duration::from_secs(5)).await {
                        Ok(r) if want => assert_eq!(r.body, b"ok"),
                        Err(TransportError::Tls(e)) if !want => {
                            assert!(e.starts_with("invalid peer certificate"), "{e}")
                        }
                        other => panic!("{host} under {validation:?}: {other:?}"),
                    }
                }
                let connections = accepted.load(std::sync::atomic::Ordering::SeqCst);
                assert_eq!(connections, if want { 1 } else { 2 }, "{host} under {validation:?}");
            }
        }
        assert_eq!(Validation::default(), Enabled);
        for (bind, host) in [("127.0.0.1", "localhost"), ("127.0.0.2", "127.0.0.2")] {
            for validation in [Enabled, DisabledForLocalAddresses, Disabled] {
                let (url, _, _) = tls_site_at(bind, host, pki.stolen.clone(), ok);
                let t = Transport::default().with_roots(pki.roots.clone()).validating(validation);
                match get(&t, &url, Duration::from_secs(5)).await {
                    Err(TransportError::Tls(e)) if validation == Enabled && host != "localhost" => {
                        assert_eq!(e, "invalid peer certificate: UnknownIssuer", "checked, the issuer fails first")
                    }
                    Err(TransportError::Tls(e)) => {
                        assert_eq!(e, "invalid peer certificate: BadSignature", "{host} under {validation:?}")
                    }
                    other => panic!("{host} under {validation:?}: {other:?}"),
                }
            }
        }
    }

    /// The setting changed live: tightened, no connection made unchecked under
    /// the looser one carries another request (the next request connects anew and is checked;
    /// the sweep closes such a connection too); loosened, checked connections are kept.
    #[tokio::test]
    async fn a_tightened_setting_retires_the_unchecked_connections() {
        use crate::tls::Validation::*;
        use std::sync::atomic::Ordering::SeqCst;
        let pki = crate::tls::testing::pki();
        let ok = b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok";
        let within = Duration::from_secs(5);
        let (url, _, accepted) = tls_site_at("127.0.0.2", "127.0.0.2", pki.self_signed.clone(), ok);
        let setting = crate::tls::Shared::from(Disabled);
        let t = Transport::default().with_roots(pki.roots.clone()).validating(setting.clone());
        assert!(get(&t, &url, within).await.is_ok() && get(&t, &url, within).await.is_ok());
        assert_eq!(accepted.load(SeqCst), 1, "kept and used again");
        setting.set(DisabledForLocalAddresses);
        assert_eq!(t.close_idle(Instant::now()), 0, "still unchecked under the new setting: kept");
        assert!(get(&t, &url, within).await.is_ok());
        assert_eq!(accepted.load(SeqCst), 1);
        setting.set(Enabled);
        assert_eq!(t.close_idle(Instant::now()), 1, "tightened: the sweep closes it");
        assert!(
            matches!(get(&t, &url, within).await, Err(TransportError::Tls(e)) if e.starts_with("invalid peer certificate"))
        );
        assert_eq!(accepted.load(SeqCst), 2);
        setting.set(Disabled);
        assert!(get(&t, &url, within).await.is_ok());
        assert_eq!(accepted.load(SeqCst), 3);
        setting.set(Enabled);
        assert!(matches!(get(&t, &url, within).await, Err(TransportError::Tls(_))));
        assert_eq!(accepted.load(SeqCst), 4);
        let (url, _, accepted) = tls_site_at("127.0.0.2", "127.0.0.2", pki.site.clone(), ok);
        assert!(get(&t, &url, within).await.is_ok());
        setting.set(Disabled);
        assert_eq!(t.close_idle(Instant::now()), 0);
        assert!(get(&t, &url, within).await.is_ok());
        assert_eq!(accepted.load(SeqCst), 1, "loosened: a checked connection carries on");
    }

    /// A site that accepts the connection but never answers the TLS handshake is cut at the
    /// connect limit: the handshake is part of connecting.
    #[tokio::test]
    async fn a_handshake_that_never_comes_is_cut_at_the_connect_limit() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let url = format!("https://127.0.0.1:{}/x", listener.local_addr().expect("addr").port());
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((s, _)) = listener.accept().await {
                held.push(s);
            }
        });
        let t = Transport::new(short(200, 5000, 5000)).with_roots(crate::tls::testing::pki().roots.clone());
        let started = Instant::now();
        assert_eq!(
            get(&t, &url, Duration::from_secs(5)).await.unwrap_err(),
            TransportError::Timeout(Cut::Connect(Duration::from_millis(200)))
        );
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    /// Without a port the scheme's is used, and `Host` leaves out the scheme's own port.
    #[test]
    fn ports_follow_the_scheme() {
        let address = |url: &str| Site::of(url).map(|s| s.address().into_owned());
        assert_eq!(address("http://h.example/x").unwrap(), "h.example:80");
        assert_eq!(address("https://h.example?q").unwrap(), "h.example:443");
        assert_eq!(address("HTTPS://u:p@h.example:8443/").unwrap(), "h.example:8443");
        assert_eq!(address("https://[::1]/").unwrap(), "[::1]:443");
        assert_eq!(address("http://[::1]:8080/").unwrap(), "[::1]:8080");
        assert!(matches!(address("ftp://h.example/"), Err(TransportError::Unsupported(_))));
        assert!(matches!(address("http:///x"), Err(TransportError::Unsupported(_))));
        let t = Transport::default();
        let host = |url: &str| {
            let req = Request { method: Method::Get, url: url.to_string(), headers: Vec::new(), body: None };
            let bytes = t.build(&req, &Site::of(url).expect("site"), None).expect("request");
            String::from_utf8(bytes).expect("text").lines().nth(1).expect("host line").to_string()
        };
        assert_eq!(host("https://h.example:443/x"), "host: h.example");
        assert_eq!(host("https://h.example:80/x"), "host: h.example:80");
        assert_eq!(host("http://h.example:80/x"), "host: h.example");
        assert_eq!(host("http://h.example:443/x"), "host: h.example:443");
        assert_eq!(host("http://h.example/x"), "host: h.example");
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

    /// The sweep closes an idle connection once it is past the idle limit, or as soon as the
    /// site has closed it, and keeps it otherwise.
    #[tokio::test]
    async fn the_sweep_closes_expired_and_site_closed_idle_connections() {
        let (url, _) = counting_site(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok", false).await;
        let t = Transport::default();
        assert_eq!(get(&t, &url, Duration::from_secs(5)).await.expect("answer").body, b"ok");
        assert_eq!(t.close_idle(Instant::now()), 0, "open and fresh: kept");
        assert_eq!(t.close_idle(Instant::now() + IDLE_TIMEOUT), 1, "past the idle limit: closed");
        assert_eq!(t.idle.lock().expect("idle").len(), 0);
        let (url, _) = counting_site(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok", true).await;
        assert_eq!(get(&t, &url, Duration::from_secs(5)).await.expect("answer").body, b"ok");
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(t.close_idle(Instant::now()), 1, "closed by the site: closed");
    }

    #[tokio::test]
    async fn a_connection_the_site_closes_is_not_reused() {
        let (url, accepted) =
            counting_site(b"HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-length: 2\r\n\r\nok", true).await;
        let t = Transport::default();
        for _ in 0..3 {
            let mut times = SendTimes::default();
            let req = Request { method: Method::Get, url: url.clone(), headers: Vec::new(), body: None };
            let r = t
                .send(
                    &HostQueue::default(),
                    Duration::ZERO,
                    &req,
                    Instant::now() + Duration::from_secs(5),
                    None,
                    &mut times,
                )
                .await;
            assert_eq!(r.expect("answer").body, b"ok");
            assert_eq!(times.attempts, 1);
        }
        assert_eq!(accepted.load(std::sync::atomic::Ordering::SeqCst), 3);
        let (url, accepted) = counting_site(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok", true).await;
        for _ in 0..3 {
            let mut times = SendTimes::default();
            let req = Request { method: Method::Get, url: url.clone(), headers: Vec::new(), body: None };
            tokio::time::sleep(Duration::from_millis(20)).await;
            let r = t
                .send(
                    &HostQueue::default(),
                    Duration::ZERO,
                    &req,
                    Instant::now() + Duration::from_secs(5),
                    None,
                    &mut times,
                )
                .await;
            assert_eq!(r.expect("answer").body, b"ok");
            assert_eq!(times.attempts, 1, "no failed attempt on a closed idle connection");
        }
        assert_eq!(accepted.load(std::sync::atomic::Ordering::SeqCst), 3);
    }

    /// A compressed answer reaches the engine decoded, its `Content-Encoding` and
    /// `Content-Length` gone; a broken one fails the request once, unretried.
    #[tokio::test]
    async fn compressed_answers_are_decoded_and_broken_ones_not_retried() {
        let page = b"<html>a page, a page, a page</html>".repeat(20);
        let gz = crate::decode::mock_encode::gzip(&page);
        let answer = |body: &[u8]| -> &'static [u8] {
            let mut a = format!("HTTP/1.1 200 OK\r\ncontent-encoding: gzip\r\ncontent-length: {}\r\n\r\n", body.len())
                .into_bytes();
            a.extend_from_slice(body);
            Box::leak(a.into_boxed_slice())
        };
        let t = Transport::default();
        let (url, _) = counting_site(answer(&gz), false).await;
        let resp = get(&t, &url, Duration::from_secs(5)).await.expect("answer");
        assert_eq!(resp.body, page);
        assert!(
            !resp.headers.iter().any(|(k, _)| k == "content-encoding" || k == "content-length"),
            "{:?}",
            resp.headers
        );
        let (url, _) = counting_site(answer(&gz[..gz.len() / 2]), false).await;
        let req = Request { method: Method::Get, url, headers: Vec::new(), body: None };
        let mut times = SendTimes::default();
        let r = t
            .send(
                &HostQueue::default(),
                Duration::ZERO,
                &req,
                Instant::now() + Duration::from_secs(5),
                None,
                &mut times,
            )
            .await;
        assert_eq!(
            r.map(|r| r.status),
            Err(TransportError::Compressed("gzip data ends before its end (cut short)".into()))
        );
        assert_eq!(times.attempts, 1);
    }

    /// A 5xx answer: a GET is asked three times, a POST once (observed, `dl-before-500`,
    /// `dl-post-500`, `post-500`).
    #[tokio::test]
    async fn a_5xx_is_asked_again_for_a_get_only() {
        let url = site(|_| Some((b"HTTP/1.1 500 Oops\r\ncontent-length: 0\r\n\r\n".to_vec(), false))).await;
        let t = Transport::default();
        for (method, attempts) in [(Method::Get, 3), (Method::Post, 1)] {
            let req = Request {
                method,
                url: url.clone(),
                headers: Vec::new(),
                body: (method == Method::Post).then(|| "a=1".into()),
            };
            let mut times = SendTimes::default();
            let r = t
                .send(
                    &HostQueue::default(),
                    Duration::ZERO,
                    &req,
                    Instant::now() + Duration::from_secs(5),
                    None,
                    &mut times,
                )
                .await;
            assert_eq!((r.map(|r| r.status), times.attempts), (Ok(500), attempts), "{method:?}");
        }
    }

    #[tokio::test]
    async fn what_the_site_receives() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let seen = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.expect("accept");
            let mut heads = Vec::new();
            for _ in 0..4 {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let n = s.read(&mut chunk).await.expect("read");
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..end + 4]).to_string();
                        let len: usize = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length: "))
                            .map_or(0, |v| v.parse().expect("length"));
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
        let get = Request {
            method: Method::Get,
            url: format!("http://{addr}/a/b?q=x%20y#frag"),
            headers: vec![("Cookie".into(), "k=v".into())],
            body: None,
        };
        t.send_once(&get, &mut SendTimes::default()).await.expect("get");
        let post = Request {
            method: Method::Post,
            url: format!("http://user:pw@{addr}?z=1"),
            headers: vec![("User-Agent".into(), "Def/1.0".into()), ("Accept-Encoding".into(), "identity".into())],
            body: Some("a=1&b=2".into()),
        };
        t.send_once(&post, &mut SendTimes::default()).await.expect("post");
        let empty = Request {
            method: Method::Post,
            url: format!("http://{addr}/dl.php?id=1"),
            headers: Vec::new(),
            body: None,
        };
        t.send_once(&empty, &mut SendTimes::default()).await.expect("a POST without a body");
        let json = Request {
            method: Method::Post,
            url: format!("http://{addr}/"),
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: Some("{}".into()),
        };
        t.send_once(&json, &mut SendTimes::default()).await.expect("a body of the type the request names");
        let ua = format!("dredgr/{}", env!("CARGO_PKG_VERSION"));
        assert_eq!(
            seen.await.expect("site"),
            vec![
                format!(
                    "GET /a/b?q=x%20y HTTP/1.1\r\nhost: {addr}\r\nuser-agent: {ua}\r\ncookie: k=v\r\naccept-encoding: gzip, br\r\n\r\n"
                ),
                format!(
                    "POST /?z=1 HTTP/1.1\r\nhost: {addr}\r\nuser-agent: Def/1.0\r\naccept-encoding: identity\r\ncontent-type: application/x-www-form-urlencoded\r\ncontent-length: 7\r\n\r\na=1&b=2"
                ),
                format!(
                    "POST /dl.php?id=1 HTTP/1.1\r\nhost: {addr}\r\nuser-agent: {ua}\r\naccept-encoding: gzip, br\r\ncontent-length: 0\r\n\r\n"
                ),
                format!(
                    "POST / HTTP/1.1\r\nhost: {addr}\r\nuser-agent: {ua}\r\naccept-encoding: gzip, br\r\ncontent-type: application/json\r\ncontent-length: 2\r\n\r\n{{}}"
                ),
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
        assert_eq!(
            h.limit(Duration::from_secs(20)),
            Some(Cut::Learned { limit: Duration::from_secs(40), p99: Duration::from_secs(5), answers: 20 }),
            "of 20, the p99 by nearest rank is the largest"
        );
        assert_eq!(
            h.limit(Duration::from_secs(60)),
            Some(Cut::Learned { limit: Duration::from_secs(60), p99: Duration::from_secs(5), answers: 20 })
        );
        let mut h = History::default();
        for _ in 0..99 {
            h.add(Duration::from_millis(500));
        }
        h.add(Duration::from_secs(9));
        assert_eq!(
            h.limit(Duration::from_secs(1)),
            Some(Cut::Learned { limit: Duration::from_secs(4), p99: Duration::from_millis(500), answers: 100 }),
            "one slow answer of 100 is above the p99"
        );
        h.add(Duration::from_secs(9));
        assert_eq!(
            h.limit(Duration::from_secs(1)),
            Some(Cut::Learned { limit: Duration::from_secs(72), p99: Duration::from_secs(9), answers: 100 }),
            "two are not"
        );
        for _ in 0..100 {
            h.add(Duration::from_millis(10));
        }
        assert_eq!(
            h.limit(Duration::from_secs(20)),
            Some(Cut::Learned { limit: Duration::from_secs(20), p99: Duration::from_millis(10), answers: 100 }),
            "only the last 100 count"
        );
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
        assert!(
            !q.wait_turn("a", HOST_SPACING, Instant::now() + Duration::from_secs(1)).await,
            "turn after the deadline"
        );
        let t1 = Instant::now();
        q.not_before("c", t1 + Duration::from_millis(2150));
        assert!(q.wait_turn("c", HOST_SPACING, far).await);
        assert_eq!(t1.elapsed(), Duration::from_millis(2150), "a request that went out late pushes the next turn");
    }

    /// A turn given back goes to the next request at once, unless another request has taken a
    /// turn after it.
    #[tokio::test(start_paused = true)]
    async fn host_queue_gives_back_an_untaken_turn() {
        let q = HostQueue::default();
        let far = Instant::now() + Duration::from_secs(60);
        assert_eq!(q.reserve("a", HOST_SPACING, far), Turn::Now);
        q.give_back("a", Instant::now() + HOST_SPACING);
        assert_eq!(q.reserve("a", HOST_SPACING, far), Turn::Now, "given back");
        let left = Instant::now() + HOST_SPACING;
        assert_eq!(q.reserve("a", HOST_SPACING, far), Turn::At(left));
        q.give_back("a", left);
        assert_eq!(
            q.reserve("a", HOST_SPACING, far),
            Turn::At(left + HOST_SPACING),
            "the queued request keeps its spacing"
        );
        q.give_back("b", Instant::now());
        assert_eq!(q.reserve("b", HOST_SPACING, far), Turn::Now, "an unknown host is unchanged");
    }

    fn proxy(kind: Kind, port: u16, user: &str, pass: &str) -> Proxy {
        Proxy { kind, host: "127.0.0.3".into(), port, username: user.into(), password: pass.into() }
    }

    fn proxy_log(log: &crate::proxy::testing::Log) -> Vec<String> {
        log.lock().expect("log").clone()
    }

    /// Each protocol to a plain and an HTTPS site, without and with credentials: the
    /// proxy is asked as Prowlarr was recorded asking it (HTTP: absolute form for plain sites,
    /// `CONNECT` for HTTPS; SOCKS4: the address, the user name as user id; SOCKS5: methods
    /// `[0]` or `[0, 2]`, names as names), credentials unasked; the site answers through it;
    /// the connection is kept and carries the next request (one connection to the proxy).
    #[tokio::test]
    async fn each_protocol_reaches_plain_and_https_sites() {
        use std::sync::atomic::Ordering::SeqCst;
        let pki = crate::tls::testing::pki();
        let ok: &'static [u8] = b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok";
        let basic = "Basic cHU6cHA=";
        for (kind, user, pass) in [
            (Kind::Http, "", ""),
            (Kind::Http, "pu", "pp"),
            (Kind::Socks4, "", ""),
            (Kind::Socks4, "pu", ""),
            (Kind::Socks5, "", ""),
            (Kind::Socks5, "pu", "pp"),
        ] {
            let rules = crate::proxy::testing::Rules {
                username: (!user.is_empty()).then(|| user.to_string()),
                password: (!pass.is_empty()).then(|| pass.to_string()),
                refuse: false,
            };
            let (plain, plain_accepted) = counting_site(ok, false).await;
            let port = plain.split(':').nth(2).and_then(|p| p.split('/').next()).expect("port").to_string();
            let named = site(|_| Some((b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok".to_vec(), false)))
                .await
                .replace("127.0.0.1", "localhost");
            let named_port = named.split(':').nth(2).and_then(|p| p.split('/').next()).expect("port").to_string();
            let (https, heads, tls_accepted) = tls_site(pki.site.clone(), ok);
            let tls_port = https.split(':').nth(2).and_then(|p| p.split('/').next()).expect("port").to_string();
            for (url, sent) in [(&plain, 3), (&named, 1), (&https, 2)] {
                let (proxy_port, log, accepted) = crate::proxy::testing::start(rules.clone()).await;
                let t = Transport::default()
                    .with_roots(pki.roots.clone())
                    .through(Some(proxy(kind, proxy_port, user, pass)));
                for _ in 0..sent {
                    assert_eq!(
                        get(&t, url, Duration::from_secs(5)).await.map(|r| r.body),
                        Ok(b"ok".to_vec()),
                        "{kind:?} {user:?} {url}"
                    );
                }
                assert_eq!(accepted.load(SeqCst), 1, "{kind:?} {url}: one connection to the proxy, kept");
                let auth = if user.is_empty() { "-" } else { basic };
                let creds = if user.is_empty() { "-".to_string() } else { format!("{user}:{pass}") };
                let methods = if user.is_empty() { "[0]" } else { "[0, 2]" };
                let want: Vec<String> = match (kind, url == &https, url == &named) {
                    (Kind::Http, false, false) => {
                        (0..sent).map(|_| format!("http GET http://127.0.0.1:{port}/x?a=1 HTTP/1.1 {auth}")).collect()
                    }
                    (Kind::Http, false, true) => {
                        vec![format!("http GET http://localhost:{named_port}/x HTTP/1.1 {auth}")]
                    }
                    (Kind::Http, true, _) => vec![format!("http CONNECT 127.0.0.2:{tls_port} HTTP/1.1 {auth}")],
                    (Kind::Socks4, false, false) => vec![format!("socks4 127.0.0.1:{port} {user}")],
                    (Kind::Socks4, false, true) => vec![format!("socks4 127.0.0.1:{named_port} {user}")],
                    (Kind::Socks4, true, _) => vec![format!("socks4 127.0.0.2:{tls_port} {user}")],
                    (Kind::Socks5, false, false) => vec![format!("socks5 {methods} 127.0.0.1:{port} {creds}")],
                    (Kind::Socks5, false, true) => {
                        vec![format!("socks5 {methods} name localhost:{named_port} {creds}")]
                    }
                    (Kind::Socks5, true, _) => vec![format!("socks5 {methods} 127.0.0.2:{tls_port} {creds}")],
                };
                assert_eq!(proxy_log(&log), want, "{kind:?} {user:?} {url}");
            }
            assert_eq!(plain_accepted.load(SeqCst), 1, "{kind:?}: the site saw one connection");
            assert_eq!(tls_accepted.load(SeqCst), 1, "{kind:?}");
            let ua = format!("dredgr/{}", env!("CARGO_PKG_VERSION"));
            assert_eq!(
                heads.lock().expect("heads").clone(),
                vec![
                    format!(
                        "GET /x?a=1 HTTP/1.1\r\nhost: 127.0.0.2:{tls_port}\r\nuser-agent: {ua}\r\naccept-encoding: gzip, br\r\n\r\n"
                    );
                    2
                ],
                "{kind:?}: inside the tunnel, the site's own request"
            );
        }
    }

    /// The proxy test's reach: through each protocol a site is reached as a
    /// request would reach it (the tunnel; TLS spoken through it, the certificate checked) and
    /// no request is sent; a plain site through an HTTP proxy gets only `HEAD` (the proxy's
    /// answer given); a refusal is the proxy's; [`crate::proxy::greet`] tries a proxy alone.
    #[tokio::test]
    async fn the_proxy_test_reaches_sites_without_a_request() {
        use std::sync::atomic::Ordering::SeqCst;
        let pki = crate::tls::testing::pki();
        let requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = Arc::clone(&requests);
        let plain = site(move |_| {
            seen.fetch_add(1, SeqCst);
            Some((b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n".to_vec(), false))
        })
        .await;
        let port = plain.split(':').nth(2).and_then(|p| p.split('/').next()).expect("port").to_string();
        let (https, heads, tls_accepted) =
            tls_site(pki.site.clone(), b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok");
        let tls_port = https.split(':').nth(2).and_then(|p| p.split('/').next()).expect("port").to_string();
        let mut tunnels = 0;
        for (kind, user, pass) in [(Kind::Http, "pu", "pp"), (Kind::Socks4, "pu", ""), (Kind::Socks5, "pu", "pp")] {
            let rules = crate::proxy::testing::Rules {
                username: Some(user.into()),
                password: (!pass.is_empty()).then(|| pass.to_string()),
                refuse: false,
            };
            for url in [&plain, &https] {
                let (proxy_port, log, _) = crate::proxy::testing::start(rules.clone()).await;
                let t = Transport::default()
                    .with_roots(pki.roots.clone())
                    .through(Some(proxy(kind, proxy_port, user, pass)));
                let reached = t.reach(url).await;
                let head = kind == Kind::Http && url == &plain;
                assert_eq!(reached, Ok(head.then_some(200)), "{kind:?} {url}");
                tunnels += usize::from(!head);
                let logged = proxy_log(&log);
                assert_eq!(logged.len(), 1, "{kind:?} {url}: {logged:?}");
                if head {
                    assert_eq!(logged[0], format!("http HEAD http://127.0.0.1:{port}/x HTTP/1.1 Basic cHU6cHA="));
                } else {
                    assert!(
                        logged[0].contains(&if url == &https {
                            format!("127.0.0.2:{tls_port}")
                        } else {
                            format!("127.0.0.1:{port}")
                        }),
                        "{kind:?} {url}: {logged:?}"
                    );
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!((requests.load(SeqCst), tunnels), (1, 5), "one HEAD to the plain site; the tunnels sent nothing");
        assert_eq!(tls_accepted.load(SeqCst), 3, "each TLS tunnel completed its handshake");
        assert!(
            heads.lock().expect("heads").iter().all(|h| h.starts_with("error: ")),
            "no request inside the tunnels: {:?}",
            heads.lock().expect("heads")
        );
        let (bad_port, _, _) = crate::proxy::testing::start(crate::proxy::testing::Rules {
            username: Some("pu".into()),
            password: Some("pp".into()),
            refuse: false,
        })
        .await;
        for (kind, url, why) in [
            (Kind::Http, &plain, "refused the credentials (407)"),
            (Kind::Http, &https, "refused the credentials (407)"),
            (Kind::Socks5, &plain, "refused the credentials"),
        ] {
            let t = Transport::default().through(Some(proxy(kind, bad_port, "pu", "wrong")));
            match t.reach(url).await {
                Err(TransportError::Proxy(e)) => assert!(e.ends_with(why), "{kind:?} {url}: {e}"),
                other => panic!("{kind:?} {url}: {other:?}"),
            }
        }
        let closed_port = crate::REFUSING_PORT;
        assert!(matches!(
            Transport::default().through(Some(proxy(Kind::Socks5, closed_port, "", ""))).reach(&plain).await,
            Err(TransportError::Connection(_))
        ));
        let limit = Duration::from_secs(5);
        assert_eq!(crate::proxy::greet(&proxy(Kind::Socks5, bad_port, "pu", "pp"), limit).await, Ok(()));
        assert!(
            matches!(crate::proxy::greet(&proxy(Kind::Socks5, bad_port, "pu", "wrong"), limit).await, Err(TransportError::Proxy(e)) if e.ends_with("refused the credentials"))
        );
        assert_eq!(
            crate::proxy::greet(&proxy(Kind::Http, bad_port, "pu", "wrong"), limit).await,
            Ok(()),
            "HTTP says nothing before a request"
        );
        assert!(
            matches!(crate::proxy::greet(&proxy(Kind::Http, closed_port, "", ""), limit).await, Err(TransportError::Connection(e)) if e.starts_with("cannot connect to the http proxy"))
        );
    }

    /// What an HTTP proxy receives for a plain site: the target in absolute form with
    /// the URL's host and port, no user info or fragment; the site's headers as sent straight;
    /// the proxy's credentials last. The site's name is not resolved by dredgr.
    #[tokio::test]
    async fn what_an_http_proxy_receives() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.3:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let seen = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.expect("accept");
            let mut heads = Vec::new();
            for _ in 0..2 {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") || (buf.starts_with(b"POST") && !buf.ends_with(b"a=1"))
                {
                    let n = s.read(&mut chunk).await.expect("read");
                    if n == 0 {
                        return heads;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                heads.push(String::from_utf8_lossy(&buf).to_string());
                s.write_all(&ok_answer()).await.expect("write");
            }
            heads
        });
        let t = Transport::default().through(Some(proxy(Kind::Http, port, "pu", "pp")));
        let get = Request {
            method: Method::Get,
            url: "http://user:pw@tracker.invalid:8080/a/b?q=x%20y#frag".into(),
            headers: vec![("Cookie".into(), "k=v".into())],
            body: None,
        };
        t.send_once(&get, &mut SendTimes::default()).await.expect("get");
        let post = Request {
            method: Method::Post,
            url: "http://tracker.invalid:8080/login".into(),
            headers: Vec::new(),
            body: Some("a=1".into()),
        };
        t.send_once(&post, &mut SendTimes::default()).await.expect("post");
        let ua = format!("dredgr/{}", env!("CARGO_PKG_VERSION"));
        assert_eq!(
            seen.await.expect("proxy"),
            vec![
                format!(
                    "GET http://tracker.invalid:8080/a/b?q=x%20y HTTP/1.1\r\nhost: tracker.invalid:8080\r\nuser-agent: {ua}\r\ncookie: k=v\r\naccept-encoding: gzip, br\r\nproxy-authorization: Basic cHU6cHA=\r\n\r\n"
                ),
                format!(
                    "POST http://tracker.invalid:8080/login HTTP/1.1\r\nhost: tracker.invalid:8080\r\nuser-agent: {ua}\r\naccept-encoding: gzip, br\r\ncontent-type: application/x-www-form-urlencoded\r\ncontent-length: 3\r\nproxy-authorization: Basic cHU6cHA=\r\n\r\na=1"
                ),
            ]
        );
    }

    /// A proxy that refuses (the tunnel, the credentials, or wants some it was not given) fails
    /// the request with [`TransportError::Proxy`] after one attempt, as Prowlarr asks a refusing
    /// proxy once; a proxy that cannot be reached is a broken connection, retried
    /// as a site's.
    #[tokio::test]
    async fn a_refusing_proxy_fails_the_request_once() {
        use crate::proxy::testing::Rules;
        let (plain, site_accepted) = counting_site(&b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok"[..], false).await;
        let (https, _, _) =
            tls_site(crate::tls::testing::pki().site.clone(), b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok");
        let refuse = Rules { refuse: true, ..Rules::default() };
        let creds = Rules { username: Some("pu".into()), password: Some("pp".into()), refuse: false };
        // (protocol, its rules, the credentials dredgr has, the URL, the message's end, whether
        // the proxy failed itself: else it refused the site, `Unreached`). SOCKS4's code
        // 91 says "rejected or failed" for the site and the user id alike: the site's.
        let cases = [
            (Kind::Socks5, refuse.clone(), ("", ""), &plain, "connection refused (SOCKS5 code 5)", false),
            (Kind::Socks4, refuse.clone(), ("", ""), &plain, "(SOCKS4 code 91)", false),
            (Kind::Http, refuse.clone(), ("", ""), &https, "(502 Bad Gateway)", false),
            (Kind::Http, creds.clone(), ("pu", "wrong"), &plain, "refused the credentials (407)", true),
            (Kind::Http, creds.clone(), ("pu", "wrong"), &https, "refused the credentials (407)", true),
            (
                Kind::Http,
                creds.clone(),
                ("", ""),
                &plain,
                "wants credentials (407); give the proxy a user name and password",
                true,
            ),
            (Kind::Socks5, creds.clone(), ("pu", "wrong"), &plain, "refused the credentials", true),
            (
                Kind::Socks5,
                creds.clone(),
                ("", ""),
                &plain,
                "wants credentials; give the proxy a user name and password",
                true,
            ),
            (
                Kind::Socks4,
                Rules { username: Some("pu".into()), ..Rules::default() },
                ("other", ""),
                &plain,
                "(SOCKS4 code 91)",
                false,
            ),
        ];
        for (kind, rules, (user, pass), url, why, own) in cases {
            let (port, log, _) = crate::proxy::testing::start(rules).await;
            let shared = crate::proxy::Shared::default();
            let p = proxy(kind, port, user, pass);
            let t = Transport::default()
                .with_roots(crate::tls::testing::pki().roots.clone())
                .globally(shared.clone())
                .through(Some(p.clone()));
            let mut times = SendTimes::default();
            let req = Request { method: Method::Get, url: url.clone(), headers: Vec::new(), body: None };
            let named =
                |e: &str| e.starts_with(&format!("the {} proxy 127.0.0.3:{port} ", kind.word())) && e.ends_with(why);
            match t
                .send(
                    &HostQueue::default(),
                    Duration::ZERO,
                    &req,
                    Instant::now() + Duration::from_secs(5),
                    None,
                    &mut times,
                )
                .await
            {
                Err(TransportError::Proxy(e)) if own => assert!(named(&e), "{kind:?}: {e}"),
                Err(TransportError::Unreached(e)) if !own => assert!(named(&e), "{kind:?}: {e}"),
                other => panic!("{kind:?} {user:?} {url}: {other:?}"),
            }
            assert_eq!((times.attempts, proxy_log(&log).len()), (1, 1), "{kind:?} {user:?} {url}: asked once");
            let seen = shared.seen(&p);
            assert_eq!(seen.failing_since.is_some(), own, "{kind:?} {user:?} {url}: {seen:?}");
            assert!(seen.last_failure.as_ref().is_none_or(|(_, w)| named(w)), "{kind:?} {user:?} {url}: {seen:?}");
        }
        assert_eq!(site_accepted.load(std::sync::atomic::Ordering::SeqCst), 0, "no request reached the site");
        let port = crate::REFUSING_PORT;
        let shared = crate::proxy::Shared::default();
        let t = Transport::default().globally(shared.clone()).through(Some(proxy(Kind::Socks5, port, "", "")));
        let mut times = SendTimes::default();
        let req = Request { method: Method::Get, url: plain.clone(), headers: Vec::new(), body: None };
        match t
            .send(
                &HostQueue::default(),
                Duration::ZERO,
                &req,
                Instant::now() + Duration::from_secs(5),
                None,
                &mut times,
            )
            .await
        {
            Err(TransportError::Connection(e)) => {
                assert!(e.starts_with(&format!("cannot connect to the socks5 proxy 127.0.0.3:{port}: ")), "{e}")
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(times.attempts, 4);
        let seen = shared.seen(&proxy(Kind::Socks5, port, "", ""));
        assert!(
            seen.failing_since.is_some()
                && seen.last_failure.as_ref().is_some_and(|(_, w)| w.contains("cannot connect to the socks5 proxy")),
            "{seen:?}"
        );
    }

    /// What connections through a proxy show of it: failing from its own failure on
    /// (the first time kept), working again from the next tunnel it opens, whatever the site
    /// then does (a certificate refused is the site's); the last failure kept. A proxy that
    /// does not answer within the connect limit failed; a site it refuses does not make it so.
    #[tokio::test]
    async fn connections_through_a_proxy_tell_whether_it_works() {
        use crate::proxy::testing::{Rules, start};
        let pki = crate::tls::testing::pki();
        let (plain, _) = counting_site(&b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok"[..], false).await;
        let (https, _, _) = tls_site(pki.site.clone(), b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok");
        let get = |t: &Transport, url: &str| {
            let req = Request { method: Method::Get, url: url.to_string(), headers: Vec::new(), body: None };
            let t = t.fresh();
            async move { t.send_once(&req, &mut SendTimes::default()).await.map(|r| r.status) }
        };
        let (port, _, _) =
            start(Rules { username: Some("pu".into()), password: Some("pp".into()), refuse: false }).await;
        let shared = crate::proxy::Shared::default();
        let (wrong, right) = (proxy(Kind::Socks5, port, "pu", "wrong"), proxy(Kind::Socks5, port, "pu", "pp"));
        let t = |p: &Proxy| {
            Transport::default().with_roots(pki.roots.clone()).globally(shared.clone()).through(Some(p.clone()))
        };
        assert!(get(&t(&wrong), &plain).await.is_err());
        let first = shared.seen(&wrong);
        let since = first.failing_since.expect("failing");
        assert!(get(&t(&wrong), &plain).await.is_err());
        assert_eq!(shared.seen(&wrong).failing_since, Some(since), "failing since the first failure");
        assert_eq!(shared.seen(&right), crate::proxy::Seen::default(), "another proxy (its credentials) is unseen");
        shared.worked(&right, 5);
        assert_eq!(
            shared.seen(&right),
            crate::proxy::Seen { last_check: Some((5, true)), ..Default::default() },
            "a proxy never failing: its passing check kept"
        );
        let (ok_port, _, _) = start(Rules::default()).await;
        let open = proxy(Kind::Socks5, ok_port, "", "");
        shared.failed(&open, 1, "before".into());
        let through = Transport::default().globally(shared.clone()).through(Some(open.clone()));
        assert!(
            matches!(get(&through, &https).await, Err(TransportError::Tls(_))),
            "no roots: the certificate is refused"
        );
        let seen = shared.seen(&open);
        assert_eq!((seen.failing_since, seen.last_failure.clone()), (None, Some((1, "before".into()))));
        assert!(seen.last_check.is_some_and(|c| c.1 && c.0 > 1), "{seen:?}");
        let (refusing, _, _) = start(Rules { refuse: true, ..Rules::default() }).await;
        let refuser = proxy(Kind::Http, refusing, "", "");
        assert!(matches!(get(&t(&refuser), &https).await, Err(TransportError::Unreached(_))));
        assert_eq!(shared.seen(&refuser), crate::proxy::Seen::default());
        let silent = tokio::net::TcpListener::bind("127.0.0.3:0").await.expect("bind");
        let mute = proxy(Kind::Socks5, silent.local_addr().expect("addr").port(), "", "");
        let limits = Limits { connect: Duration::from_millis(200), ..Limits::default() };
        let slow = Transport::new(limits).globally(shared.clone()).through(Some(mute.clone()));
        assert!(matches!(get(&slow, &plain).await, Err(TransportError::Timeout(Cut::Connect(_)))));
        let seen = shared.seen(&mute);
        assert!(
            seen.failing_since.is_some()
                && seen.last_failure.as_ref().is_some_and(|(_, w)| w.ends_with("gave no way to the site within 0.2 s")),
            "{seen:?}"
        );
        shared.keep_seen(&[&mute], &[]);
        assert_eq!(shared.seen(&wrong), crate::proxy::Seen::default());
        assert!(shared.seen(&mute).failing_since.is_some());
        drop(silent);
    }

    /// Connections are kept apart by the way they went (pools keyed by proxy): one made straight
    /// never carries a request meant for a proxy, nor the other way round, nor one made through
    /// another proxy, also to the same site.
    #[tokio::test]
    async fn connections_are_kept_apart_by_proxy() {
        use std::sync::atomic::Ordering::SeqCst;
        let (url, site_accepted) = counting_site(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok", false).await;
        let (a, _, a_accepted) = crate::proxy::testing::start(Default::default()).await;
        let (b, _, b_accepted) = crate::proxy::testing::start(Default::default()).await;
        let mut t = Transport::default();
        let ask = async |t: &Transport| {
            assert_eq!(get(t, &url, Duration::from_secs(5)).await.map(|r| r.body), Ok(b"ok".to_vec()))
        };
        ask(&t).await;
        t.proxy = Some(Arc::new(proxy(Kind::Socks5, a, "", "")));
        ask(&t).await;
        t.proxy = Some(Arc::new(proxy(Kind::Socks5, b, "", "")));
        ask(&t).await;
        t.proxy = Some(Arc::new(proxy(Kind::Socks5, a, "", "")));
        ask(&t).await;
        t.proxy = None;
        ask(&t).await;
        assert_eq!(
            (site_accepted.load(SeqCst), a_accepted.load(SeqCst), b_accepted.load(SeqCst)),
            (3, 1, 1),
            "straight, through a, through b: one connection each, each used again"
        );
        assert_eq!(t.idle.lock().expect("idle").len(), 3);
    }

    /// Through a proxy that resolves the site's name, the site's address is not known: its
    /// certificate is checked unless validation is disabled, where straight a site addressed as
    /// this machine is not (the proxy's `localhost` is not this machine). An address in the URL,
    /// or SOCKS4's own lookup, is the site's, as straight.
    #[tokio::test]
    async fn certificates_through_a_proxy_are_checked_by_what_dredgr_knows() {
        use crate::tls::Validation::*;
        let pki = crate::tls::testing::pki();
        let ok: &'static [u8] = b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok";
        // (protocol, host in the URL, accepted under enabled, local addresses, disabled)
        let cases = [
            (None, "localhost", [true, true, true]),
            (Some(Kind::Socks5), "localhost", [false, false, true]),
            (Some(Kind::Http), "localhost", [false, false, true]),
            (Some(Kind::Socks4), "localhost", [true, true, true]),
            (Some(Kind::Socks5), "127.0.0.1", [true, true, true]),
        ];
        for (kind, host, want) in cases {
            for (validation, want) in [Enabled, DisabledForLocalAddresses, Disabled].into_iter().zip(want) {
                let (url, _, _) = tls_site_at("127.0.0.1", host, pki.self_signed.clone(), ok);
                let mut t = Transport::default().with_roots(pki.roots.clone()).validating(validation);
                if let Some(kind) = kind {
                    let (port, _, _) = crate::proxy::testing::start(Default::default()).await;
                    t = t.through(Some(proxy(kind, port, "", "")));
                }
                match get(&t, &url, Duration::from_secs(5)).await {
                    Ok(r) if want => assert_eq!(r.body, b"ok"),
                    Err(TransportError::Tls(e)) if !want => assert!(e.starts_with("invalid peer certificate"), "{e}"),
                    other => panic!("{kind:?} {host} under {validation:?}: {other:?}"),
                }
            }
        }
    }

    /// A local HTTP server: each request's head and body to `handle`, which gives the answer's
    /// status, headers and body, after a delay. Bodies by their length only.
    pub(crate) async fn server(
        handle: impl Fn(&str, &[u8]) -> (u16, Vec<(String, String)>, Vec<u8>, Duration) + Send + Sync + 'static,
    ) -> String {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handle = Arc::new(handle);
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let handle = Arc::clone(&handle);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        let end = loop {
                            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                                break i + 4;
                            }
                            match s.read(&mut chunk).await {
                                Ok(0) | Err(_) => return,
                                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                            }
                        };
                        let head = String::from_utf8_lossy(&buf[..end]).into_owned();
                        let len: usize = head
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse().unwrap_or(0))
                            })
                            .unwrap_or(0);
                        while buf.len() < end + len {
                            match s.read(&mut chunk).await {
                                Ok(0) | Err(_) => return,
                                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                            }
                        }
                        let body: Vec<u8> = buf.drain(..end + len).skip(end).collect();
                        let (status, headers, answer, delay) = handle(&head, &body);
                        tokio::time::sleep(delay).await;
                        let mut out = format!("HTTP/1.1 {status} X\r\ncontent-length: {}\r\n", answer.len());
                        for (k, v) in headers {
                            out.push_str(&format!("{k}: {v}\r\n"));
                        }
                        out.push_str("\r\n");
                        let mut bytes = out.into_bytes();
                        bytes.extend_from_slice(&answer);
                        if s.write_all(&bytes).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        format!("http://{addr}/")
    }

    fn head_value(head: &str, name: &str) -> String {
        head.lines()
            .find_map(|l| {
                l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string())
            })
            .unwrap_or_default()
    }

    /// A site behind a Cloudflare-style check (the cookie `cf_clearance` of `clearance` and the
    /// solver's agent let through), and a solver that hands them out (or fails, with `fails`),
    /// as the mock plays them; the site's log (request line, agent, cookie) and the
    /// solver's (commands).
    pub(crate) async fn checked_site(
        fails: bool,
        delay: Duration,
    ) -> (String, String, Arc<Mutex<String>>, Arc<Mutex<Vec<String>>>, Arc<Mutex<Vec<String>>>) {
        let clearance = Arc::new(Mutex::new("one".to_string()));
        let (site_log, solver_log) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(Vec::new())));
        let (c, log) = (Arc::clone(&clearance), Arc::clone(&site_log));
        let site = server(move |head, _| {
            let (ua, cookie) = (head_value(head, "user-agent"), head_value(head, "cookie"));
            log.lock().unwrap().push(format!("{} | {ua} | {cookie}", head.lines().next().unwrap_or("")));
            let want = format!("cf_clearance={}", c.lock().unwrap());
            if ua == "Solver/1" && cookie.split("; ").any(|p| p == want) {
                return (200, Vec::new(), b"ok".to_vec(), Duration::ZERO);
            }
            (
                403,
                vec![("Server".into(), "cloudflare".into())],
                b"<html><title>Just a moment...</title></html>".to_vec(),
                Duration::ZERO,
            )
        })
        .await;
        let (c, log) = (Arc::clone(&clearance), Arc::clone(&solver_log));
        let solver = server(move |head, body| {
            log.lock().unwrap().push(format!("{} {}", head.lines().next().unwrap_or(""), String::from_utf8_lossy(body)));
            if fails {
                return (500, Vec::new(), br#"{"status":"error","message":"Error: Error solving the challenge. Timeout after 60.0 seconds."}"#.to_vec(), delay);
            }
            let answer = serde_json::json!({"status": "ok", "message": "Challenge solved!", "solution": {"userAgent": "Solver/1", "cookies": [{"name": "cf_clearance", "value": *c.lock().unwrap()}]}});
            (200, Vec::new(), answer.to_string().into_bytes(), delay)
        })
        .await;
        (site, solver, clearance, site_log, solver_log)
    }

    fn solver_at(url: &str) -> crate::solver::Solver {
        crate::solver::Solver { url: url.to_string(), timeout: Duration::from_secs(5) }
    }

    /// A challenged request calls the solver once and is sent again with its agent and
    /// cookie; the next requests carry them and need no call; a changed cookie costs one call;
    /// another indexer bound to a solver sends the host's agent but has no cookie of its own;
    /// an indexer without a solver gets the challenge as its answer.
    #[tokio::test]
    async fn a_challenge_is_solved_once_and_kept() {
        let (site, solver, clearance, site_log, solver_log) = checked_site(false, Duration::ZERO).await;
        let shared = crate::proxy::Shared::default();
        let t = Transport::new(short(1000, 1000, 10_000)).globally(shared.clone()).solving(Some(solver_at(&solver)));
        let drain = |l: &Arc<Mutex<Vec<String>>>| std::mem::take(&mut *l.lock().unwrap());
        let r = get(&t, &format!("{site}api?q=1"), Duration::from_secs(5)).await.expect("answered");
        assert_eq!((r.status, &r.body[..]), (200, &b"ok"[..]));
        let sent = drain(&site_log);
        assert_eq!(sent.len(), 2, "{sent:?}");
        assert!(sent[0].starts_with("GET /api?q=1 HTTP/1.1 | dredgr/") && sent[0].ends_with("| "), "{sent:?}");
        assert_eq!(sent[1], "GET /api?q=1 HTTP/1.1 | Solver/1 | cf_clearance=one");
        let calls = drain(&solver_log);
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert!(calls[0].starts_with("POST /v1 HTTP/1.1 {"), "{calls:?}");
        let cmd: serde_json::Value = serde_json::from_str(
            calls[0].split_once(' ').unwrap().1.split_once(" {").map(|(_, b)| format!("{{{b}")).unwrap().as_str(),
        )
        .expect("json");
        assert_eq!(
            cmd,
            serde_json::json!({"cmd": "request.get", "url": format!("{site}api?q=1"), "maxTimeout": 5000, "proxy": {}})
        );
        let r = get(&t, &format!("{site}dl/1"), Duration::from_secs(5)).await.expect("answered");
        assert_eq!(r.status, 200);
        assert_eq!(drain(&site_log), ["GET /dl/1 HTTP/1.1 | Solver/1 | cf_clearance=one"]);
        assert!(drain(&solver_log).is_empty());
        *clearance.lock().unwrap() = "two".into();
        let r = get(&t, &format!("{site}api?q=2"), Duration::from_secs(5)).await.expect("answered");
        assert_eq!(r.status, 200);
        assert_eq!(
            drain(&site_log),
            [
                "GET /api?q=2 HTTP/1.1 | Solver/1 | cf_clearance=one",
                "GET /api?q=2 HTTP/1.1 | Solver/1 | cf_clearance=two"
            ]
        );
        assert_eq!(drain(&solver_log).len(), 1);
        let other =
            Transport::new(short(1000, 1000, 10_000)).globally(shared.clone()).solving(Some(solver_at(&solver)));
        assert_eq!(get(&other, &format!("{site}api"), Duration::from_secs(5)).await.expect("answered").status, 200);
        assert_eq!(
            drain(&site_log),
            ["GET /api HTTP/1.1 | Solver/1 | ", "GET /api HTTP/1.1 | Solver/1 | cf_clearance=two"]
        );
        assert_eq!(drain(&solver_log).len(), 1);
        let plain = Transport::new(short(1000, 1000, 10_000)).globally(shared);
        assert_eq!(get(&plain, &format!("{site}api"), Duration::from_secs(5)).await.expect("answered").status, 403);
        let sent = drain(&site_log);
        assert!(sent.len() == 1 && sent[0].contains("| dredgr/"), "{sent:?}");
        assert!(drain(&solver_log).is_empty());
    }

    /// Recorded (`compare_flare` `mixA`, `mixB`): an indexer with a proxy and a solver
    /// sends every request to the site through the proxy, the one sent again with the solver's
    /// agent and cookie too; the call to the solver goes straight, not through the proxy.
    #[tokio::test]
    async fn a_proxy_and_a_solver_carry_an_indexer_together() {
        let (site, solver, _, site_log, solver_log) = checked_site(false, Duration::ZERO).await;
        let (port, log, _) = crate::proxy::testing::start(Default::default()).await;
        let t = Transport::new(short(1000, 1000, 10_000))
            .through(Some(proxy(Kind::Http, port, "", "")))
            .solving(Some(solver_at(&solver)));
        let r = get(&t, &format!("{site}api?q=1"), Duration::from_secs(5)).await.expect("answered");
        assert_eq!((r.status, &r.body[..]), (200, &b"ok"[..]));
        let sent = std::mem::take(&mut *site_log.lock().unwrap());
        assert_eq!(sent.len(), 2, "{sent:?}");
        assert_eq!(sent[1], "GET /api?q=1 HTTP/1.1 | Solver/1 | cf_clearance=one");
        assert_eq!(solver_log.lock().unwrap().len(), 1);
        let asked = proxy_log(&log);
        assert_eq!(asked.len(), 2, "both the site's requests through the proxy, the call not: {asked:?}");
        assert!(asked.iter().all(|a| a.starts_with(&format!("http GET {site}api?q=1"))), "{asked:?}");
    }

    /// An indexer's requests challenged at once share one call; a POST is asked as
    /// `request.post` with its form; a failing solver fails the request, which is not sent
    /// again; a request challenged again after a solved call is not solved twice.
    #[tokio::test]
    async fn challenges_at_once_share_a_call_and_failures_end_the_request() {
        let (site, solver, _, site_log, solver_log) = checked_site(false, Duration::from_millis(200)).await;
        let t = Transport::new(short(1000, 1000, 10_000)).solving(Some(solver_at(&solver)));
        let (ua, ub) = (format!("{site}a"), format!("{site}b"));
        let (a, b) = tokio::join!(get(&t, &ua, Duration::from_secs(5)), get(&t, &ub, Duration::from_secs(5)));
        assert_eq!((a.expect("a").status, b.expect("b").status), (200, 200));
        assert_eq!(solver_log.lock().unwrap().len(), 1, "{:?}", solver_log.lock().unwrap());
        assert_eq!(site_log.lock().unwrap().len(), 4);

        let (site, solver, _, site_log, solver_log) = checked_site(false, Duration::ZERO).await;
        let t = Transport::new(short(1000, 1000, 10_000)).solving(Some(solver_at(&solver)));
        let post = Request {
            method: Method::Post,
            url: format!("{site}login"),
            headers: Vec::new(),
            body: Some("u=a&p=b".into()),
        };
        let r = t
            .send(
                &HostQueue::default(),
                Duration::ZERO,
                &post,
                Instant::now() + Duration::from_secs(5),
                None,
                &mut SendTimes::default(),
            )
            .await
            .expect("answered");
        assert_eq!(r.status, 200);
        let call = solver_log.lock().unwrap()[0].clone();
        let cmd: serde_json::Value = serde_json::from_str(&call[call.find(" {").unwrap() + 1..]).expect("json");
        assert_eq!(
            (cmd["cmd"].as_str(), cmd["postData"].as_str(), cmd["headers"]["contentType"].as_str()),
            (Some("request.post"), Some("u=a&p=b"), Some("application/x-www-form-urlencoded"))
        );
        assert_eq!(site_log.lock().unwrap().len(), 2);

        let (site, solver, _, site_log, solver_log) = checked_site(true, Duration::ZERO).await;
        let t = Transport::new(short(1000, 1000, 10_000)).solving(Some(solver_at(&solver)));
        let e = get(&t, &format!("{site}api"), Duration::from_secs(5)).await.expect_err("the solver failed");
        assert!(matches!(&e, TransportError::Solver(m) if m.contains("Timeout after 60.0 seconds")), "{e}");
        assert_eq!((site_log.lock().unwrap().len(), solver_log.lock().unwrap().len()), (1, 1));

        let (site, _, _, site_log, _) = checked_site(false, Duration::ZERO).await;
        let wrong = server(|_, _| {
            (
                200,
                Vec::new(),
                br#"{"status":"ok","solution":{"userAgent":"Other/1","cookies":[]}}"#.to_vec(),
                Duration::ZERO,
            )
        })
        .await;
        let t = Transport::new(short(1000, 1000, 10_000)).solving(Some(solver_at(&wrong)));
        assert_eq!(get(&t, &format!("{site}api"), Duration::from_secs(5)).await.expect("answered").status, 403);
        assert_eq!(site_log.lock().unwrap().len(), 2);

        let (site, solver, _, _, _) = checked_site(false, Duration::from_secs(30)).await;
        let t = Transport::new(short(1000, 1000, 10_000)).solving(Some(solver_at(&solver)));
        let started = Instant::now();
        let e = get(&t, &format!("{site}api"), Duration::from_millis(800)).await.expect_err("no answer");
        assert!(matches!(&e, TransportError::Solver(m) if m.contains("did not answer within")), "{e}");
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    /// What a call says of the solver itself, for the health check. Not asked, or an
    /// answer that is not FlareSolverr's: failing, why kept; FlareSolverr's own answer, a
    /// solution or an error about the page: it works (the challenge is the site's failure),
    /// and it is failing no more; a wait the request's deadline cut short says nothing.
    #[tokio::test]
    async fn a_solver_is_failing_only_when_it_does_not_answer_as_flaresolverr() {
        let (site, _, _, _, _) = checked_site(false, Duration::ZERO).await;
        let shared = crate::proxy::Shared::default();
        let mode = Arc::new(std::sync::atomic::AtomicU8::new(0));
        let m = Arc::clone(&mode);
        let solver = server(move |_, _| match m.load(std::sync::atomic::Ordering::SeqCst) {
            0 => (502, Vec::new(), b"<html>Bad Gateway</html>".to_vec(), Duration::ZERO),
            1 => (
                500,
                Vec::new(),
                br#"{"status":"error","message":"Error: Error solving the challenge. Timeout after 5.0 seconds."}"#
                    .to_vec(),
                Duration::ZERO,
            ),
            _ => (200, Vec::new(), b"{}".to_vec(), Duration::from_secs(30)),
        })
        .await;
        let fs = solver_at(&solver);
        let t = || Transport::new(short(1000, 1000, 10_000)).globally(shared.clone()).solving(Some(fs.clone()));
        let e = get(&t(), &format!("{site}a"), Duration::from_secs(5)).await.expect_err("not FlareSolverr's answer");
        assert!(
            matches!(&e, TransportError::Solver(m) if m.contains("answered 502 with something that is not FlareSolverr's JSON")),
            "{e}"
        );
        let seen = shared.solver_seen(&fs);
        assert!(seen.failing_since.is_some(), "{seen:?}");
        assert_eq!(
            seen.last_failure.map(|f| f.1),
            Some(format!("the FlareSolverr at {solver} answered 502 with something that is not FlareSolverr's JSON"))
        );
        mode.store(1, std::sync::atomic::Ordering::SeqCst);
        assert!(get(&t(), &format!("{site}b"), Duration::from_secs(5)).await.is_err());
        assert_eq!(shared.solver_seen(&fs).failing_since, None);
        mode.store(2, std::sync::atomic::Ordering::SeqCst);
        assert!(get(&t(), &format!("{site}c"), Duration::from_millis(800)).await.is_err());
        assert_eq!(shared.solver_seen(&fs).failing_since, None);
        let gone = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let down = solver_at(&format!("http://{}/", gone.local_addr().expect("addr")));
        drop(gone);
        let t = Transport::new(short(1000, 1000, 10_000)).globally(shared.clone()).solving(Some(down.clone()));
        assert!(get(&t, &format!("{site}d"), Duration::from_secs(5)).await.is_err());
        let seen = shared.solver_seen(&down);
        assert!(
            seen.failing_since.is_some()
                && seen.last_failure.as_ref().is_some_and(|f| f.1.contains("could not be asked")),
            "{seen:?}"
        );
        assert_eq!(shared.solver_seen(&fs).failing_since, None, "another solver");
    }
}
