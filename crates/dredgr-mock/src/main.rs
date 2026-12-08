//! dredgr-mock: a mock indexer server for the measuring rig.
//!
//! * Synthetic sites under `/site/<name>/...` (JSON API, HTML table, Torznab XML), deterministic,
//!   or at their own loopback host (`host` in the site config) for definitions whose paths start
//!   at the root.
//! * Per-site fault injection: latency, jitter, connection-setup cost, slow bodies, status
//!   overrides, `Retry-After`, hangs, resets, truncation, challenge pages, garbage; pages sent
//!   compressed, well-formed or broken (`encoding`, `encode.rs`).
//! * A log of every site request with arrival and completion timestamps and the connection it
//!   came in on. The log is the measuring instrument: it shows what a system under test sent
//!   upstream, how many connections it opened, and how long it spent outside the upstream call.
//! * A control API under `/__mock/` to configure sites and read or clear the log.
//! * Optional login: fixed routes (login and test pages with any status, headers and body) and a
//!   session (a cookie handed out by the login route, or an API-key header) without which the
//!   site's pages give a configured logged-out answer. Changing the session cookie through the
//!   control API logs every client out.
//! * HTTPS (`--tls-listen`, `--tls-dir`): the same sites over TLS, with certificates from the
//!   rig's throwaway CA, or ones a client must refuse (`tls` in the site config; `tls.rs`). Every
//!   handshake is logged (`/__mock/handshakes`), failed ones too. Inside the rig it also listens
//!   on `[::1]`, and the plain listener takes `CONNECT host:port` as an HTTP proxy would and
//!   serves the TLS site of that host itself (`proxied` in the handshake log): a client
//!   configured with the mock as its proxy reaches "sites" at addresses the namespace does not
//!   have (private and public ones).
//!
//! * Proxies (`--proxy-listen`, `proxy.rs`): HTTP, SOCKS4 and SOCKS5 proxies, one per loopback
//!   address, that serve the mock's own sites and log which proxy carried what.
//! * FlareSolverr (`solver.rs`): its API at each configured address on the plain port, its
//!   browser getting past the challenge a site's `clearance` puts in front of it.
//!
//! It must only ever be run inside the rig's isolated namespace or on loopback.

#![forbid(unsafe_code)]

mod encode;
mod proxy;
mod sites;
mod solver;
mod tls;

use std::collections::{BTreeMap, VecDeque};
use std::future::Future as _;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use http_body_util::BodyExt;
use hyper::body::{Body, Frame, Incoming, SizeHint};
use hyper::header::{CONTENT_TYPE, HOST, HeaderValue, RETRY_AFTER, SERVER};
use hyper::{Method, Request, Response, StatusCode};
use serde::{Deserialize, Serialize};

const MAX_REQUEST_BODY: usize = 1 << 20;
const MAX_LOG_ENTRIES: usize = 200_000;

/// What a log entry says, as a number the corpus run keys its records on: it
/// reuses a record when the mock logs the record's requests as recorded and gives them answers
/// that log byte-identical (status, every header, body). Bump it when the mock answers a site
/// differently in a way its log does not show (framing, connection handling, delays) for a
/// configuration that does not ask for it, or when an entry stops showing all of an answer.
const LOG_FORMAT: u32 = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    #[default]
    Json,
    Html,
    Xml,
}

/// How a site's generated pages look (`kind` says JSON, HTML or XML).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Style {
    /// The bench pages: a flat JSON API, a NexusPHP-style HTML table.
    #[default]
    Classic,
    /// UNIT3D: its JSON API (`api/torrents/filter`) or its HTML torrent list.
    Unit3d,
    /// PassThePopcorn's JSON API (kind `json` only): `torrents.php` answers films with
    /// their torrents (`sites::json_page_ptp`), its `page` counted from 1;
    /// `torrents.php?action=download&id=<id>` is a torrent's file.
    Ptp,
    /// The AvistaZ family's JSON API (kind `json` only): every listing path answers
    /// `sites::json_page_avistaz`, links absolute at the request's origin (a site at a `host` of
    /// its own, as the tracker's paths start at its root); `download/<id>.torrent` is a file. The
    /// login (`api/v1/jackett/auth`) is a route.
    Avistaz,
    /// TorrentDay's JSON search (kind `json` only): every listing path answers
    /// `sites::json_page_torrentday`; `download.php/<t>/<t>.torrent` is a file.
    Torrentday,
    /// 1TamilMV's forum (kind `json` only): its search API answers `total` topics of the term
    /// (`sites::tamilmv_search`), each topic page three releases (`sites::tamilmv_topic`), each
    /// attachment a file; every other path a 404. Nothing cached: the pages depend on the term.
    Tamilmv,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Fault {
    #[default]
    None,
    /// Accept the request and never answer.
    Hang,
    /// Close the connection without answering.
    Reset,
    /// Send half the body, then abort the connection.
    Truncate,
    /// A Cloudflare-style challenge page with status 403.
    Challenge,
    /// Status 200 with a body that is not a document of any kind.
    Garbage,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct SiteConfig {
    kind: Kind,
    style: Style,
    /// Releases the site holds for any query.
    total: usize,
    /// Releases per site page (`page=N`); 0 puts everything on one page.
    page_size: usize,
    /// Delay before the first response byte.
    latency_ms: u64,
    /// Extra delay in `[0, jitter_ms]`, pseudo-random but reproducible.
    jitter_ms: u64,
    /// Extra delay on the first request of every new connection. Stands in for the network
    /// round trips of TCP and TLS setup, so that connection reuse shows up in measurements.
    conn_setup_ms: u64,
    /// When non-zero the body is sent in four parts with this pause between them.
    chunk_delay_ms: u64,
    /// Answer with this status instead of a page.
    status: Option<u16>,
    /// `Retry-After` header value in seconds, sent with `status`.
    retry_after_s: Option<u64>,
    /// `Retry-After` as an HTTP date this many seconds after the answer, sent with `status`.
    retry_after_date_s: Option<u64>,
    fault: Fault,
    /// Fixed answers, checked before the generated pages (login pages, test pages, error pages).
    routes: Vec<Route>,
    /// When set, the generated pages and routes marked `needs_session` require a session.
    session: Option<Session>,
    /// Keep the headers and body of every answer in the log, so a run can be replayed without
    /// the mock. Off by default: benchmark logs hold hundreds of thousands of entries.
    record: bool,
    /// Serve the generated pages of the site of this name instead of this site's own. Two systems
    /// under test measured side by side (`cargo xtask ab`) then read byte-identical pages, while
    /// each has its own sites, faults and log entries.
    pages_of: Option<String>,
    /// Answer requests whose `Host` is this address (without the port) at any path, the whole
    /// path standing for the path under the site. Corpus definitions keep their own paths, which
    /// may start at the site's root (`/browse.php`), so their sites are told apart by host.
    host: Option<String>,
    /// The answer to every request that no route matches, instead of the generated pages (the
    /// corpus run serves each definition a page of its own shape without rows).
    fallback: Option<Route>,
    /// The size in bytes of the torrent files the site serves; about 260 bytes when absent
    /// (`sites::torrent_file`).
    torrent_bytes: Option<usize>,
    /// The certificate of HTTPS connections to `host` (the TLS listener). Changing it
    /// closes that host's idle HTTPS connections, so that the next request meets the new one.
    tls: tls::Cert,
    /// HTTPS connections to `host` may resume an earlier session (the default, as most sites
    /// allow); `false`: every handshake is a full one.
    tls_resume: bool,
    /// HTTPS connections to `host` get the certificate made for this name instead of their own:
    /// one certificate at two addresses (to test where a definition's certificate exceptions
    /// apply).
    tls_as: Option<String>,
    /// Every answer says `Connection: close`, so every request comes on a new connection (and
    /// over HTTPS with a new handshake), as from a site that keeps no connection alive.
    close: bool,
    /// The site's generated pages and torrent files go compressed this way,
    /// whatever the request's `Accept-Encoding`.
    encoding: Option<encode::Encoding>,
    /// A bot check in front of the whole site, as Cloudflare's: every request without
    /// its cookie (and agent) gets the challenge, whatever its path; the mock's FlareSolverr
    /// (`solver.rs`) gets past it.
    clearance: Option<Clearance>,
}

/// A challenge in front of a site and the cookie a browser that solved it holds.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Clearance {
    /// `name=value` of the cookie a solved challenge leaves in the browser (`cf_clearance=...`).
    cookie: String,
    /// The user agent the cookie is bound to: with any other the challenge comes again. Any
    /// agent when absent.
    #[serde(default)]
    user_agent: Option<String>,
    /// The answer to every request without the cookie (`path` and `method` unused).
    challenge: Route,
    /// No browser gets past it: the solver gives up after its wait (`solver.rs`).
    #[serde(default)]
    unsolvable: bool,
}

impl Clearance {
    fn holds(&self, headers: &hyper::HeaderMap) -> bool {
        let cookie_ok = headers
            .get_all(hyper::header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .any(|v| v.split(';').any(|c| c.trim() == self.cookie));
        let agent_ok = self.user_agent.as_ref().is_none_or(|want| {
            headers.get(hyper::header::USER_AGENT).and_then(|v| v.to_str().ok()) == Some(want.as_str())
        });
        cookie_ok && agent_ok
    }
}

/// A fixed answer for one path of a site.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Route {
    /// Method to match (`GET`, `POST`); any method when absent.
    method: Option<String>,
    /// Path under the site, without the query (`login.php`, `` for the site root).
    path: String,
    /// When set, the request's query (without `?`, empty when there is none) must be exactly
    /// this: a login request and a search may share a path (`index.php`, `api/v1/torrents`).
    query: Option<String>,
    /// When set, the request's body must contain this text: a login that checks what was sent
    /// (a captcha's answer, `code=ACC7Q`) and a route after it for every other body.
    body_has: Option<String>,
    status: u16,
    content_type: String,
    headers: Vec<(String, String)>,
    body: String,
    /// `body` holds one byte per character (U+0000 to U+00FF): a page in a legacy encoding
    /// (windows-1251 and the like) is sent as those bytes, not as UTF-8.
    body_latin1: bool,
    /// This route logs in: the answer carries `Set-Cookie` with the session cookie.
    login: bool,
    /// Without a session the site's logged-out answer is given instead.
    needs_session: bool,
}

impl Default for Route {
    fn default() -> Self {
        Self {
            method: None,
            path: String::new(),
            query: None,
            body_has: None,
            status: 200,
            content_type: "text/html; charset=utf-8".into(),
            headers: Vec::new(),
            body: String::new(),
            body_latin1: false,
            login: false,
            needs_session: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Session {
    /// `name=value` of the session cookie the login route hands out.
    cookie: String,
    /// A request header (`name`, `value`) that also counts as a session, as an API key does.
    #[serde(default)]
    header: Option<(String, String)>,
    /// The answer to a request that needs a session and has none (`path` and `method` unused).
    #[serde(default)]
    logged_out: Route,
}

impl Session {
    fn holds(&self, headers: &hyper::HeaderMap) -> bool {
        let cookie_ok = headers
            .get_all(hyper::header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .any(|v| v.split(';').any(|c| c.trim() == self.cookie));
        let header_ok = self.header.as_ref().is_some_and(|(n, want)| {
            headers.get_all(n.as_str()).iter().any(|v| v.to_str().ok() == Some(want.as_str()))
        });
        cookie_ok || header_ok
    }
}

impl Route {
    fn bytes(&self) -> Bytes {
        if self.body_latin1 {
            Bytes::from(
                self.body
                    .chars()
                    .map(|c| u8::try_from(u32::from(c)).expect("body_latin1: a character above U+00FF"))
                    .collect::<Vec<u8>>(),
            )
        } else {
            Bytes::from(self.body.clone())
        }
    }
}

/// The first of the site's routes a request matches: path, query, method and body as the route
/// asks.
fn route_for<'c>(cfg: &'c SiteConfig, method: &str, rest: &str, query: &str, body: &[u8]) -> Option<&'c Route> {
    cfg.routes.iter().find(|r| {
        r.path == rest
            && r.query.as_deref().is_none_or(|q| q == query)
            && r.method.as_deref().is_none_or(|m| m.eq_ignore_ascii_case(method))
            && r.body_has.as_deref().is_none_or(|t| t.is_empty() || body.windows(t.len()).any(|w| w == t.as_bytes()))
    })
}

fn route_response(route: &Route, session: Option<&Session>) -> MockResponse {
    let mut resp = Response::new(MockBody::full(route.bytes()));
    *resp.status_mut() = StatusCode::from_u16(route.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    if let Ok(v) = HeaderValue::from_str(&route.content_type) {
        resp.headers_mut().insert(CONTENT_TYPE, v);
    }
    for (k, v) in &route.headers {
        if let (Ok(k), Ok(v)) = (hyper::header::HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_str(v)) {
            resp.headers_mut().append(k, v);
        }
    }
    if route.login
        && let Some(s) = session
        && let Ok(v) = HeaderValue::from_str(&format!("{}; path=/", s.cookie))
    {
        resp.headers_mut().append(hyper::header::SET_COOKIE, v);
    }
    resp
}

impl Default for SiteConfig {
    fn default() -> Self {
        Self {
            kind: Kind::Json,
            style: Style::Classic,
            total: 100,
            page_size: 0,
            latency_ms: 0,
            jitter_ms: 0,
            conn_setup_ms: 0,
            chunk_delay_ms: 0,
            status: None,
            retry_after_s: None,
            retry_after_date_s: None,
            fault: Fault::None,
            routes: Vec::new(),
            session: None,
            record: false,
            pages_of: None,
            host: None,
            fallback: None,
            torrent_bytes: None,
            tls: tls::Cert::Good,
            tls_resume: true,
            encoding: None,
            tls_as: None,
            close: false,
            clearance: None,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
struct LogEntry {
    seq: u64,
    /// Connection number, counted from mock start.
    conn: u64,
    /// Index of this request on its connection; 0 means the connection was new.
    conn_req: u64,
    site: String,
    method: String,
    uri: String,
    headers: Vec<(String, String)>,
    body: String,
    /// `body` is not UTF-8 and holds one character per byte (U+0000 to U+00FF) instead.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    body_latin1: bool,
    /// Unix microseconds when the request head had been read.
    recv_us: u64,
    /// Unix microseconds when the response was handed back; 0 if none was sent.
    resp_us: u64,
    /// Status sent; 0 if no response was sent (hang, reset).
    status: u16,
    /// With `record`: the answer's headers (without `x-mock-seq`) and body.
    #[serde(skip_serializing_if = "Option::is_none")]
    resp_headers: Option<Vec<(String, String)>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resp_body: Option<String>,
    /// `resp_body` is not UTF-8 and holds one character per byte instead (a page in a legacy
    /// encoding).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    resp_body_latin1: bool,
    /// The request came over HTTPS.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    tls: bool,
    /// The mock proxy that carried it (the address the client reached it at, `proxy.rs`).
    #[serde(skip_serializing_if = "Option::is_none")]
    via: Option<String>,
}

/// One TLS handshake on the HTTPS listener, finished or failed.
#[derive(Clone, Debug, Serialize)]
struct Handshake {
    seq: u64,
    conn: u64,
    /// The name the certificate was chosen for: the client's server name, else the address it
    /// connected to.
    name: String,
    /// The client sent that name (SNI).
    sni: bool,
    cert: tls::Cert,
    /// Unix microseconds when the connection was accepted and when the handshake ended.
    start_us: u64,
    end_us: u64,
    /// Why it failed (the client's alert, or the connection closing); absent when it finished.
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    /// The protocol version agreed, when it finished.
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    /// It resumed an earlier session (no certificate sent), when it finished.
    #[serde(skip_serializing_if = "Option::is_none")]
    resumed: Option<bool>,
    /// It came through a `CONNECT` to the plain listener; `name` is then the requested host
    /// (unless the client sent a server name).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    proxied: bool,
    /// The mock proxy that carried it (`proxy.rs`).
    #[serde(skip_serializing_if = "Option::is_none")]
    via: Option<String>,
}

/// A body as the log keeps it: its text when it is UTF-8, else one character per byte (and
/// `true`), so that a replay gets the very bytes that were sent.
fn log_text(bytes: &[u8]) -> (String, bool) {
    match std::str::from_utf8(bytes) {
        Ok(t) => (t.to_string(), false),
        Err(_) => (bytes.iter().map(|&b| char::from(b)).collect(), true),
    }
}

#[derive(Default)]
struct State {
    sites: Mutex<BTreeMap<String, SiteConfig>>,
    log: Mutex<VecDeque<LogEntry>>,
    seq: AtomicU64,
    connections: AtomicU64,
    /// Pages already built, by everything they depend on (site, shape, query, host for feeds).
    /// A page is a pure function of those, so it is built once and then served from here: the
    /// mock should not spend the measured systems' CPU on building 168 kB pages during a burst.
    pages: Mutex<std::collections::HashMap<String, (StatusCode, &'static str, Bytes)>>,
    handshakes: Mutex<VecDeque<Handshake>>,
    handshake_seq: AtomicU64,
    /// Bumped whenever a site's configuration is put: HTTPS connections whose certificate is no
    /// longer their host's close when idle.
    tls_generation: tokio::sync::watch::Sender<u64>,
    /// The certificates of the HTTPS listener, when there is one (`/__mock/cert`).
    pki: std::sync::OnceLock<Arc<tls::Pki>>,
    /// The proxies' settings by address, their log and its counter (`proxy.rs`).
    proxies: Mutex<BTreeMap<String, proxy::ProxyConfig>>,
    proxy_log: Mutex<VecDeque<proxy::ProxyEntry>>,
    proxy_seq: AtomicU64,
    /// The FlareSolverrs' settings by address, their log, its counter, and their sessions'
    /// cookies (`solver.rs`).
    solvers: Mutex<solver::Solvers>,
    solver_log: Mutex<VecDeque<solver::SolverEntry>>,
    solver_seq: AtomicU64,
    solver_sessions: Mutex<BTreeMap<String, Vec<solver::Cookie>>>,
}

/// Pages kept at most; the cache starts over when full.
const MAX_CACHED_PAGES: usize = 4096;

impl State {
    /// The certificate for HTTPS connections to this name: its kind and the name it was made
    /// for (the site's `tls` and `tls_as`, else the connection's own name).
    fn cert_for(&self, name: &str) -> (tls::Cert, String) {
        let (cert, _, made_for) = self.tls_for(name);
        (cert, made_for)
    }

    /// The certificate for HTTPS connections to this name (kind, and the name it was made for)
    /// and whether they may resume a session: the settings of the site at that host.
    fn tls_for(&self, name: &str) -> (tls::Cert, bool, String) {
        self.sites
            .lock()
            .unwrap()
            .values()
            .find(|c| c.host.as_deref() == Some(name))
            .map_or((tls::Cert::Good, true, name.to_string()), |c| {
                (c.tls, c.tls_resume, c.tls_as.clone().unwrap_or_else(|| name.to_string()))
            })
    }

    fn push_handshake(&self, h: Handshake) {
        let mut log = self.handshakes.lock().unwrap();
        if log.len() == MAX_LOG_ENTRIES {
            log.pop_front();
        }
        log.push_back(h);
    }

    fn push_log(&self, entry: LogEntry) {
        let mut log = self.log.lock().unwrap();
        if log.len() == MAX_LOG_ENTRIES {
            log.pop_front();
        }
        log.push_back(entry);
    }
}

fn now_us() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_micros() as u64).unwrap_or(0)
}

/// A response body that can be paced and can fail part-way, which `Full` cannot.
struct MockBody {
    chunks: VecDeque<Bytes>,
    /// Bytes still promised to the client. With `fail_after` this is more than will be sent.
    remaining: u64,
    delay: Duration,
    sleep: Option<Pin<Box<tokio::time::Sleep>>>,
    fail_after: bool,
    /// No size announced: the body goes in chunked transfer.
    chunked: bool,
}

impl MockBody {
    fn full(data: impl Into<Bytes>) -> Self {
        let data: Bytes = data.into();
        Self {
            remaining: data.len() as u64,
            chunks: VecDeque::from([data]),
            delay: Duration::ZERO,
            sleep: None,
            fail_after: false,
            chunked: false,
        }
    }

    fn paced(data: Bytes, parts: usize, delay: Duration) -> Self {
        let step = data.len().div_ceil(parts.max(1)).max(1);
        let mut chunks = VecDeque::new();
        let mut at = 0;
        while at < data.len() {
            let end = (at + step).min(data.len());
            chunks.push_back(data.slice(at..end));
            at = end;
        }
        Self { remaining: data.len() as u64, chunks, delay, sleep: None, fail_after: false, chunked: false }
    }

    fn truncated(data: Bytes) -> Self {
        let half = data.slice(..data.len() / 2);
        Self {
            remaining: data.len() as u64,
            chunks: VecDeque::from([half]),
            delay: Duration::ZERO,
            sleep: None,
            fail_after: true,
            chunked: false,
        }
    }
}

impl Body for MockBody {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        let this = &mut *self;
        if let Some(sleep) = this.sleep.as_mut() {
            std::task::ready!(sleep.as_mut().poll(cx));
            this.sleep = None;
        }
        match this.chunks.pop_front() {
            Some(chunk) => {
                this.remaining -= chunk.len() as u64;
                if !this.delay.is_zero() && !this.chunks.is_empty() {
                    this.sleep = Some(Box::pin(tokio::time::sleep(this.delay)));
                }
                Poll::Ready(Some(Ok(Frame::data(chunk))))
            }
            None if this.fail_after => {
                this.fail_after = false;
                Poll::Ready(Some(Err(std::io::Error::other("mock: body truncated on purpose"))))
            }
            None => Poll::Ready(None),
        }
    }

    fn is_end_stream(&self) -> bool {
        self.chunks.is_empty() && !self.fail_after && self.sleep.is_none()
    }

    fn size_hint(&self) -> SizeHint {
        if self.chunked {
            return SizeHint::default();
        }
        SizeHint::with_exact(self.remaining)
    }
}

type MockResponse = Response<MockBody>;

fn respond(status: StatusCode, content_type: &'static str, body: impl Into<Bytes>) -> MockResponse {
    let mut resp = Response::new(MockBody::full(body));
    *resp.status_mut() = status;
    resp.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    resp
}

fn json_response<T: Serialize>(status: StatusCode, value: &T) -> MockResponse {
    respond(status, "application/json", serde_json::to_vec(value).expect("serialisable"))
}

fn query_param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        (k == key).then_some(v)
    })
}

fn query_usize(query: &str, key: &str) -> Option<usize> {
    query_param(query, key).and_then(|v| v.parse().ok())
}

/// Reproducible jitter in `[0, max_ms]` derived from the request sequence number.
fn jitter(seq: u64, max_ms: u64) -> u64 {
    if max_ms == 0 {
        return 0;
    }
    let mut x = seq.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    (x ^ (x >> 31)) % (max_ms + 1)
}

async fn control(state: &State, method: &Method, path: &str, query: &str, body: &[u8]) -> MockResponse {
    let rest = path.strip_prefix("/__mock/").unwrap_or_default();
    match (method, rest) {
        (&Method::GET, "health") => respond(StatusCode::OK, "text/plain", "ok"),
        // A body of the given size with no work behind it: the bench's reference for what an
        // HTTP exchange through this stack costs the client.
        (&Method::GET, r) if r.starts_with("blob/") => {
            static BLOB: std::sync::OnceLock<Bytes> = std::sync::OnceLock::new();
            let blob = BLOB.get_or_init(|| {
                Bytes::from((0..1usize << 20).map(|i| b"<item>abc</item>\n"[i % 17]).collect::<Vec<u8>>())
            });
            match r["blob/".len()..].parse::<usize>() {
                Ok(n) if n <= blob.len() => respond(StatusCode::OK, "application/rss+xml", blob.slice(..n)),
                _ => respond(StatusCode::BAD_REQUEST, "text/plain", "blob size: a number up to 1 MiB"),
            }
        }
        (&Method::GET, "stats") => json_response(
            StatusCode::OK,
            &serde_json::json!({
                "connections": state.connections.load(Ordering::Relaxed),
                "requests": state.seq.load(Ordering::Relaxed),
                "handshakes": state.handshake_seq.load(Ordering::Relaxed),
                "proxy_entries": state.proxy_seq.load(Ordering::Relaxed),
                "solver_entries": state.solver_seq.load(Ordering::Relaxed),
                "log_format": LOG_FORMAT,
            }),
        ),
        (&Method::GET, "log") => {
            let since = query_param(query, "since").and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            let site = query_param(query, "site");
            let log = state.log.lock().unwrap();
            let entries: Vec<&LogEntry> =
                log.iter().filter(|e| e.seq >= since && site.is_none_or(|s| e.site == s)).collect();
            json_response(StatusCode::OK, &entries)
        }
        // The SHA-1 thumbprints of the certificates HTTPS connections to `name` get with `tls`
        // (the site's own first, then its issuers), made now if not yet.
        (&Method::GET, "cert") => {
            let Some(pki) = state.pki.get() else {
                return respond(StatusCode::NOT_FOUND, "text/plain", "no HTTPS listener");
            };
            let name = query_param(query, "name").unwrap_or_default();
            let kind = query_param(query, "tls").unwrap_or("good");
            match serde_json::from_value::<tls::Cert>(serde_json::Value::String(kind.to_string())) {
                Ok(cert) if !name.is_empty() => match pki.thumbprints(name, cert) {
                    Ok(sha1) => {
                        json_response(StatusCode::OK, &serde_json::json!({ "name": name, "tls": cert, "sha1": sha1 }))
                    }
                    Err(e) => respond(StatusCode::INTERNAL_SERVER_ERROR, "text/plain", e),
                },
                _ => respond(
                    StatusCode::BAD_REQUEST,
                    "text/plain",
                    "cert: name=<host or address>&tls=<good|unknown_ca|self_signed|expired|wrong_name>",
                ),
            }
        }
        (&Method::GET, "handshakes") => {
            let since = query_param(query, "since").and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            let log = state.handshakes.lock().unwrap();
            let entries: Vec<&Handshake> = log.iter().filter(|h| h.seq >= since).collect();
            json_response(StatusCode::OK, &entries)
        }
        (&Method::DELETE, "log") => {
            let mut log = state.log.lock().unwrap();
            let cleared = log.len();
            log.clear();
            json_response(StatusCode::OK, &serde_json::json!({ "cleared": cleared }))
        }
        (&Method::GET, "sites") => json_response(StatusCode::OK, &*state.sites.lock().unwrap()),
        (&Method::GET, "proxylog") => {
            let since = query_param(query, "since").and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            let log = state.proxy_log.lock().unwrap();
            let entries: Vec<&proxy::ProxyEntry> = log.iter().filter(|e| e.seq >= since).collect();
            json_response(StatusCode::OK, &entries)
        }
        (&Method::DELETE, "proxylog") => {
            let mut log = state.proxy_log.lock().unwrap();
            let cleared = log.len();
            log.clear();
            json_response(StatusCode::OK, &serde_json::json!({ "cleared": cleared }))
        }
        (&Method::GET, "solverlog") => {
            let since = query_param(query, "since").and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            let log = state.solver_log.lock().unwrap();
            let entries: Vec<&solver::SolverEntry> = log.iter().filter(|e| e.seq >= since).collect();
            json_response(StatusCode::OK, &entries)
        }
        (&Method::GET, "solvers") => json_response(StatusCode::OK, &*state.solvers.lock().unwrap()),
        (m, r) if r.starts_with("solvers/") => {
            let addr = &r["solvers/".len()..];
            if addr.parse::<std::net::IpAddr>().is_err() {
                return respond(
                    StatusCode::BAD_REQUEST,
                    "text/plain",
                    "solvers/<the address the solver is reached at>",
                );
            }
            match *m {
                Method::PUT => {
                    match serde_json::from_slice::<solver::SolverConfig>(if body.is_empty() { b"{}" } else { body }) {
                        Ok(cfg) => {
                            state.solvers.lock().unwrap().insert(addr.to_string(), cfg.clone());
                            json_response(StatusCode::OK, &cfg)
                        }
                        Err(e) => respond(StatusCode::BAD_REQUEST, "text/plain", format!("bad solver config: {e}")),
                    }
                }
                Method::DELETE => {
                    let existed = state.solvers.lock().unwrap().remove(addr).is_some();
                    json_response(StatusCode::OK, &serde_json::json!({ "removed": existed }))
                }
                _ => respond(StatusCode::METHOD_NOT_ALLOWED, "text/plain", "use PUT or DELETE"),
            }
        }
        (&Method::GET, "proxies") => json_response(StatusCode::OK, &*state.proxies.lock().unwrap()),
        (m, r) if r.starts_with("proxies/") => {
            let addr = &r["proxies/".len()..];
            if addr.parse::<std::net::IpAddr>().is_err() {
                return respond(StatusCode::BAD_REQUEST, "text/plain", "proxies/<the address the proxy is reached at>");
            }
            match *m {
                Method::PUT => {
                    match serde_json::from_slice::<proxy::ProxyConfig>(if body.is_empty() { b"{}" } else { body }) {
                        Ok(cfg) => {
                            state.proxies.lock().unwrap().insert(addr.to_string(), cfg.clone());
                            json_response(StatusCode::OK, &cfg)
                        }
                        Err(e) => respond(StatusCode::BAD_REQUEST, "text/plain", format!("bad proxy config: {e}")),
                    }
                }
                Method::DELETE => {
                    let existed = state.proxies.lock().unwrap().remove(addr).is_some();
                    json_response(StatusCode::OK, &serde_json::json!({ "removed": existed }))
                }
                _ => respond(StatusCode::METHOD_NOT_ALLOWED, "text/plain", "use PUT or DELETE"),
            }
        }
        (m, r) if r.starts_with("sites/") => {
            let name = &r["sites/".len()..];
            if name.is_empty() || name.contains('/') {
                return respond(StatusCode::BAD_REQUEST, "text/plain", "site name must be one path segment");
            }
            match *m {
                Method::PUT => match serde_json::from_slice::<SiteConfig>(if body.is_empty() { b"{}" } else { body }) {
                    Ok(cfg) => {
                        state.sites.lock().unwrap().insert(name.to_string(), cfg.clone());
                        state.tls_generation.send_modify(|g| *g += 1);
                        json_response(StatusCode::OK, &cfg)
                    }
                    Err(e) => respond(StatusCode::BAD_REQUEST, "text/plain", format!("bad site config: {e}")),
                },
                Method::DELETE => {
                    let existed = state.sites.lock().unwrap().remove(name).is_some();
                    json_response(StatusCode::OK, &serde_json::json!({ "removed": existed }))
                }
                _ => respond(StatusCode::METHOD_NOT_ALLOWED, "text/plain", "use PUT or DELETE"),
            }
        }
        _ => respond(StatusCode::NOT_FOUND, "text/plain", "unknown control endpoint"),
    }
}

/// The cache key of a listing page: JSON and HTML listings depend only on the site, its shape and
/// the `page` parameter (not on the search terms, which the bench makes unique per request).
/// Downloads and Torznab feeds are built every time (small, or rare in the bench).
fn page_key(name: &str, cfg: &SiteConfig, origin: &str, rest: &str, query: &str) -> Option<String> {
    let links_absolute = matches!(cfg.style, Style::Unit3d | Style::Avistaz) && cfg.kind == Kind::Json;
    let origin = if links_absolute { origin } else { "" };
    let listing = match cfg.kind {
        Kind::Json if cfg.style == Style::Ptp => query_param(query, "action") != Some("download"),
        Kind::Json if cfg.style == Style::Torrentday => !rest.starts_with("download.php/"),
        Kind::Json if cfg.style == Style::Tamilmv => false,
        Kind::Json => !rest.starts_with("download/") && rest != "details.php",
        Kind::Html => !rest.starts_with("download.php"),
        Kind::Xml => false,
    };
    listing.then(|| {
        format!(
            "{name}\u{0}{:?}\u{0}{:?}\u{0}{}\u{0}{}\u{0}{}\u{0}{origin}",
            cfg.kind,
            cfg.style,
            cfg.total,
            cfg.page_size,
            query_usize(query, "page").unwrap_or(0)
        )
    })
}

/// The page a healthy site serves for this request: status, content type and body. `origin` is
/// the scheme and host the request came to (`https://127.0.2.1:18443`), for absolute links.
fn site_page(name: &str, cfg: &SiteConfig, origin: &str, rest: &str, query: &str) -> (StatusCode, &'static str, Bytes) {
    let torrent = |id: Option<u64>| match id {
        Some(id) if id >= 1 && id as usize <= cfg.total => {
            (StatusCode::OK, "application/x-bittorrent", Bytes::from(sites::torrent_file(name, id, cfg.torrent_bytes)))
        }
        _ => (StatusCode::NOT_FOUND, "text/plain", Bytes::from_static(b"no such torrent")),
    };
    let page = query_usize(query, "page").unwrap_or(0);
    match cfg.kind {
        Kind::Json if cfg.style == Style::Ptp => {
            if query_param(query, "action") == Some("download") {
                return torrent(query_param(query, "id").and_then(|v| v.parse().ok()));
            }
            let range = sites::page_range(cfg.total, cfg.page_size, page.saturating_sub(1));
            (StatusCode::OK, "application/json", Bytes::from(sites::json_page_ptp(name, cfg.total, range)))
        }
        Kind::Json if cfg.style == Style::Torrentday => {
            if let Some(file) = rest.strip_prefix("download.php/") {
                return torrent(file.split('/').next().and_then(|t| t.parse().ok()));
            }
            let range = sites::page_range(cfg.total, cfg.page_size, page);
            (StatusCode::OK, "application/json", Bytes::from(sites::json_page_torrentday(name, range)))
        }
        Kind::Json if cfg.style == Style::Tamilmv => {
            let page = match rest {
                "search/api/search.php" => {
                    Some(("application/json", sites::tamilmv_search(query_param(query, "q").unwrap_or(""), cfg.total)))
                }
                "index.php" => sites::tamilmv_topic(query).map(|p| ("text/html; charset=UTF-8", p)),
                "applications/core/interface/file/attachment.php" => {
                    return match query_param(query, "id").and_then(|v| v.parse::<u64>().ok()) {
                        Some(id) => (
                            StatusCode::OK,
                            "application/x-bittorrent",
                            Bytes::from(sites::torrent_file(name, id, cfg.torrent_bytes)),
                        ),
                        None => (StatusCode::NOT_FOUND, "text/plain", Bytes::from_static(b"no such torrent")),
                    };
                }
                _ => None,
            };
            match page {
                Some((content_type, body)) => (StatusCode::OK, content_type, Bytes::from(body)),
                None => (
                    StatusCode::NOT_FOUND,
                    "text/html; charset=UTF-8",
                    Bytes::from_static(
                        b"<!DOCTYPE html>\n<html><body><h1>Sorry, we could not find that!</h1></body></html>\n",
                    ),
                ),
            }
        }
        Kind::Json => {
            if let Some(file) = rest.strip_prefix("download/") {
                return torrent(file.trim_end_matches(".torrent").parse().ok());
            }
            if rest == "details.php" {
                return match query_param(query, "id").and_then(|v| v.parse::<u64>().ok()) {
                    Some(id) if id >= 1 && id as usize <= cfg.total => {
                        (StatusCode::OK, "text/html; charset=utf-8", Bytes::from(sites::details_page(name, id)))
                    }
                    _ => (StatusCode::NOT_FOUND, "text/plain", Bytes::from_static(b"no such torrent")),
                };
            }
            let range = sites::page_range(cfg.total, cfg.page_size, page);
            let body = match cfg.style {
                Style::Classic | Style::Ptp | Style::Torrentday | Style::Tamilmv => {
                    sites::json_page(name, cfg.total, range)
                }
                Style::Avistaz => sites::json_page_avistaz(name, &format!("{origin}/"), range),
                Style::Unit3d => sites::json_page_unit3d(name, &format!("{origin}/site/{name}/"), cfg.total, range),
            };
            (StatusCode::OK, "application/json", Bytes::from(body))
        }
        Kind::Html => {
            if rest.starts_with("download.php") {
                return torrent(query_param(query, "id").and_then(|v| v.parse().ok()));
            }
            let range = sites::page_range(cfg.total, cfg.page_size, page);
            let body = match cfg.style {
                Style::Classic | Style::Ptp | Style::Avistaz | Style::Torrentday | Style::Tamilmv => {
                    sites::html_page(name, cfg.total, range)
                }
                Style::Unit3d => sites::html_page_unit3d(name, cfg.total, range),
            };
            (StatusCode::OK, "text/html; charset=utf-8", Bytes::from(body))
        }
        Kind::Xml => {
            if let Some(file) = rest.strip_prefix("download/") {
                return torrent(file.trim_end_matches(".torrent").parse().ok());
            }
            if query_param(query, "t") == Some("caps") {
                return (StatusCode::OK, "application/xml", Bytes::from(sites::torznab_caps()));
            }
            let offset = query_usize(query, "offset").unwrap_or(0).min(cfg.total);
            let limit = query_usize(query, "limit").unwrap_or(100).min(100);
            let range = offset..(offset + limit).min(cfg.total);
            let base = format!("{origin}/site/{name}/");
            (
                StatusCode::OK,
                "application/rss+xml",
                Bytes::from(sites::torznab_feed(name, &base, cfg.total, offset, range)),
            )
        }
    }
}

const CHALLENGE_PAGE: &str = "<!DOCTYPE html><html lang=\"en-US\"><head><title>Just a moment...</title>\
<meta http-equiv=\"refresh\" content=\"390\"></head><body><div class=\"main-wrapper\" role=\"main\">\
<div class=\"main-content\"><noscript><div class=\"h2\"><span id=\"challenge-error-text\">Enable JavaScript and cookies to continue</span></div></noscript>\
</div></div><script>(function(){window._cf_chl_opt={cvId:'3',cZone:'mock.invalid',cType:'managed'};})();</script>\
<script src=\"/cdn-cgi/challenge-platform/h/b/orchestrate/chl_page/v1\"></script></body></html>";

async fn handle(
    state: Arc<State>,
    conn: u64,
    conn_req: u64,
    tls: bool,
    via: Option<Arc<str>>,
    req: Request<Incoming>,
) -> Result<MockResponse, std::io::Error> {
    let recv_us = now_us();
    let (parts, incoming) = req.into_parts();
    let body = match http_body_util::Limited::new(incoming, MAX_REQUEST_BODY).collect().await {
        Ok(collected) => collected.to_bytes(),
        Err(_) => return Ok(respond(StatusCode::PAYLOAD_TOO_LARGE, "text/plain", "request body too large")),
    };
    let path = parts.uri.path();
    let query = parts.uri.query().unwrap_or("");

    if path.starts_with("/__mock/") {
        return Ok(control(&state, &parts.method, path, query, &body).await);
    }
    if let Some(solver) = solver::addressed(&state, &parts.headers) {
        return solver::handle(state, solver, recv_us, parts, body).await;
    }
    serve_site(state, conn, conn_req, tls, via, recv_us, parts, body).await
}

/// The site a request is for, by `/site/<name>/` or by its host, and the path under it.
fn site_name<'p>(state: &State, path: &'p str, headers: &hyper::HeaderMap) -> Option<(String, &'p str)> {
    let by_path =
        path.strip_prefix("/site/").map(|p| p.split_once('/').unwrap_or((p, ""))).filter(|(name, _)| !name.is_empty());
    match by_path {
        Some((name, rest)) => Some((name.to_string(), rest)),
        None => {
            let host = headers.get(HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
            let host = host.rsplit_once(':').map_or(host, |(h, _)| h);
            let found = state
                .sites
                .lock()
                .unwrap()
                .iter()
                .find(|(_, c)| c.host.as_deref() == Some(host))
                .map(|(n, _)| n.clone());
            found.map(|name| (name, path.trim_start_matches('/')))
        }
    }
}

/// The configured site a request is for and its settings.
fn site_of(state: &State, path: &str, headers: &hyper::HeaderMap) -> Option<(String, SiteConfig)> {
    let (name, _) = site_name(state, path, headers)?;
    let cfg = state.sites.lock().unwrap().get(&name).cloned()?;
    Some((name, cfg))
}

/// The answer of the site a request is for (by `/site/<name>/` or by host), logged.
#[allow(
    clippy::too_many_arguments,
    reason = "one request's connection facts, each logged; a struct would only repack them"
)]
async fn serve_site(
    state: Arc<State>,
    conn: u64,
    conn_req: u64,
    tls: bool,
    via: Option<Arc<str>>,
    recv_us: u64,
    parts: hyper::http::request::Parts,
    body: Bytes,
) -> Result<MockResponse, std::io::Error> {
    let path = parts.uri.path();
    let query = parts.uri.query().unwrap_or("");
    let Some((name, rest)) = site_name(&state, path, &parts.headers) else {
        return Ok(respond(StatusCode::NOT_FOUND, "text/plain", "sites live under /site/<name>/ or at their own host"));
    };
    let cfg = state.sites.lock().unwrap().get(&name).cloned();
    let seq = state.seq.fetch_add(1, Ordering::Relaxed);
    let mut entry = LogEntry {
        seq,
        conn,
        conn_req,
        site: name.clone(),
        method: parts.method.to_string(),
        uri: parts.uri.to_string(),
        headers: parts
            .headers
            .iter()
            .map(|(k, v)| (k.as_str().to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned()))
            .collect(),
        body: String::new(),
        body_latin1: false,
        recv_us,
        resp_us: 0,
        status: 0,
        resp_headers: None,
        resp_body: None,
        resp_body_latin1: false,
        tls,
        via: via.map(|v| v.to_string()),
    };
    (entry.body, entry.body_latin1) = log_text(&body);
    let Some(cfg) = cfg else {
        entry.status = 404;
        entry.resp_us = now_us();
        state.push_log(entry);
        return Ok(respond(StatusCode::NOT_FOUND, "text/plain", "no such mock site; PUT /__mock/sites/<name> first"));
    };

    let delay = cfg.latency_ms + jitter(seq, cfg.jitter_ms) + if conn_req == 0 { cfg.conn_setup_ms } else { 0 };
    if delay > 0 {
        tokio::time::sleep(Duration::from_millis(delay)).await;
    }

    match cfg.fault {
        Fault::Hang => {
            state.push_log(entry);
            std::future::pending::<()>().await;
            unreachable!("pending never resolves");
        }
        Fault::Reset => {
            state.push_log(entry);
            return Err(std::io::Error::other("mock: connection reset on purpose"));
        }
        _ => {}
    }

    let host = parts.headers.get(HOST).and_then(|h| h.to_str().ok()).unwrap_or("127.0.0.1");
    let origin = format!("{}://{host}", if tls { "https" } else { "http" });
    let route = route_for(&cfg, parts.method.as_str(), rest, query, &body);
    let logged_out = cfg.session.as_ref().filter(|s| route.is_none_or(|r| r.needs_session) && !s.holds(&parts.headers));
    let challenged = cfg.clearance.as_ref().filter(|c| !c.holds(&parts.headers));
    let mut recorded_body: Option<Bytes> = None;
    let mut resp = if let Some(c) = challenged {
        recorded_body = Some(c.challenge.bytes());
        route_response(&c.challenge, None)
    } else if let Some(session) = logged_out {
        recorded_body = Some(session.logged_out.bytes());
        route_response(&session.logged_out, None)
    } else if let Some(route) = route {
        recorded_body = Some(route.bytes());
        route_response(route, cfg.session.as_ref())
    } else if let Some(route) = &cfg.fallback {
        recorded_body = Some(route.bytes());
        route_response(route, None)
    } else if let Some(code) = cfg.status {
        let status = StatusCode::from_u16(code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let mut resp = respond(status, "text/plain", format!("mock status {code}"));
        if let Some(secs) = cfg.retry_after_s {
            resp.headers_mut().insert(RETRY_AFTER, HeaderValue::from(secs));
        }
        if let Some(secs) = cfg.retry_after_date_s {
            let at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) + secs;
            resp.headers_mut().insert(
                RETRY_AFTER,
                HeaderValue::from_str(&sites::fmt_http_date(at)).expect("an HTTP date is a header value"),
            );
        }
        resp
    } else {
        match cfg.fault {
            Fault::Challenge => {
                let mut resp = respond(StatusCode::FORBIDDEN, "text/html; charset=UTF-8", CHALLENGE_PAGE);
                resp.headers_mut().insert(SERVER, HeaderValue::from_static("cloudflare"));
                resp.headers_mut().insert("cf-mitigated", HeaderValue::from_static("challenge"));
                resp
            }
            Fault::Garbage => {
                respond(StatusCode::OK, "application/octet-stream", &b"\x00\xff\xfe<<<not a document>>>\x00"[..])
            }
            fault => {
                let page_site = cfg.pages_of.clone().unwrap_or_else(|| name.clone());
                let build = || {
                    let (status, content_type, data) = site_page(&page_site, &cfg, &origin, rest, query);
                    match cfg.encoding {
                        Some(e) => (status, content_type, Bytes::from(e.encode(&data))),
                        None => (status, content_type, data),
                    }
                };
                let key = page_key(&page_site, &cfg, &origin, rest, query).map(|k| match cfg.encoding {
                    Some(e) => format!("{k}\u{0}{e:?}"),
                    None => k,
                });
                let (status, content_type, data) = match key {
                    Some(key) => {
                        let cached = state.pages.lock().unwrap().get(&key).cloned();
                        match cached {
                            Some(page) => page,
                            None => {
                                let page = build();
                                let mut pages = state.pages.lock().unwrap();
                                if pages.len() >= MAX_CACHED_PAGES {
                                    pages.clear();
                                }
                                pages.insert(key, page.clone());
                                page
                            }
                        }
                    }
                    None => build(),
                };
                recorded_body = Some(data.clone());
                let mut body = if fault == Fault::Truncate {
                    MockBody::truncated(data)
                } else if cfg.chunk_delay_ms > 0 {
                    MockBody::paced(data, 4, Duration::from_millis(cfg.chunk_delay_ms))
                } else {
                    MockBody::full(data)
                };
                body.chunked = cfg.encoding.is_some_and(encode::Encoding::chunked);
                let mut resp = Response::new(body);
                *resp.status_mut() = status;
                resp.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
                if let Some(e) = cfg.encoding {
                    resp.headers_mut().insert(hyper::header::CONTENT_ENCODING, HeaderValue::from_static(e.header()));
                }
                resp
            }
        }
    };
    if cfg.record {
        entry.resp_headers = Some(
            resp.headers()
                .iter()
                .map(|(k, v)| (k.as_str().to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned()))
                .collect(),
        );
        let (text, latin1) = log_text(recorded_body.as_deref().unwrap_or_default());
        entry.resp_body = Some(text);
        entry.resp_body_latin1 = latin1;
    }
    resp.headers_mut().insert("x-mock-seq", HeaderValue::from(seq));
    if cfg.close {
        resp.headers_mut().insert(hyper::header::CONNECTION, HeaderValue::from_static("close"));
    }
    entry.status = resp.status().as_u16();
    entry.resp_us = now_us();
    state.push_log(entry);
    Ok(resp)
}

/// A listener on the port after the mock's that never accepts, with its accept queue filled by
/// the mock itself: further connections to it neither succeed nor fail, as with a site whose
/// address drops them. The bench points one failure-matrix indexer at it (the transport's
/// 10 s connect limit).
async fn blackhole(mut addr: SocketAddr) {
    addr.set_port(addr.port() + 1);
    let socket = if addr.is_ipv4() { tokio::net::TcpSocket::new_v4() } else { tokio::net::TcpSocket::new_v6() };
    let listener = match socket.and_then(|s| s.bind(addr).map(|()| s)).and_then(|s| s.listen(1)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("dredgr-mock: no never-accepting listener on {addr}: {e}");
            return;
        }
    };
    let mut target = addr;
    if target.ip().is_unspecified() {
        target.set_ip(std::net::Ipv4Addr::LOCALHOST.into());
    }
    let mut held = Vec::new();
    for _ in 0..16 {
        match tokio::time::timeout(Duration::from_millis(200), tokio::net::TcpStream::connect(target)).await {
            Ok(Ok(c)) => held.push(c),
            _ => break,
        }
    }
    eprintln!("dredgr-mock: connections to {addr} are never accepted ({} queued)", held.len());
    let _keep = (listener, held);
    std::future::pending::<()>().await;
}

/// A listener with room for a burst to every site: one listener stands in for every site, each of
/// which would have its own accept queue; a burst to 200 sites must not overflow tokio's default
/// backlog of 128.
fn listener(listen: SocketAddr) -> std::io::Result<tokio::net::TcpListener> {
    let socket = if listen.is_ipv4() { tokio::net::TcpSocket::new_v4()? } else { tokio::net::TcpSocket::new_v6()? };
    socket.set_reuseaddr(true)?;
    socket.bind(listen)?;
    socket.listen(4096)
}

/// Serve HTTP/1.1 on one accepted connection (plain or TLS) until it ends; with `close`, close
/// it once idle when that future resolves.
async fn serve_conn<IO>(
    state: Arc<State>,
    conn: u64,
    tls: bool,
    via: Option<Arc<str>>,
    io: IO,
    close: Option<Pin<Box<dyn std::future::Future<Output = ()> + Send>>>,
) where
    IO: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let requests = Arc::new(AtomicU64::new(0));
    let service = hyper::service::service_fn(move |req| {
        let conn_req = requests.fetch_add(1, Ordering::Relaxed);
        let state = state.clone();
        let via = via.clone();
        async move {
            if req.method() == Method::CONNECT && !tls && via.is_none() {
                return Ok(tunnel(state, req));
            }
            handle(state, conn, conn_req, tls, via, req).await
        }
    });
    let connection = hyper::server::conn::http1::Builder::new()
        .serve_connection(hyper_util::rt::TokioIo::new(io), service)
        .with_upgrades();
    let mut connection = std::pin::pin!(connection);
    // Errors are the injected resets and truncations, or the peer going away.
    match close {
        None => {
            let _ = connection.await;
        }
        Some(mut close) => {
            tokio::select! {
                _ = connection.as_mut() => return,
                () = close.as_mut() => connection.as_mut().graceful_shutdown(),
            }
            let _ = connection.await;
        }
    }
}

async fn serve(listen: SocketAddr, state: Arc<State>) -> std::io::Result<()> {
    let listener = listener(listen)?;
    eprintln!("dredgr-mock listening on {}", listener.local_addr()?);
    tokio::spawn(blackhole(listen));
    loop {
        let (stream, _) = listener.accept().await?;
        let _ = stream.set_nodelay(true);
        let conn = state.connections.fetch_add(1, Ordering::Relaxed);
        tokio::spawn(serve_conn(state.clone(), conn, false, None, stream, None));
    }
}

/// The HTTPS listener: each connection gets the certificate its host's site asks for.
async fn serve_tls(listen: SocketAddr, state: Arc<State>, pki: Arc<tls::Pki>) -> std::io::Result<()> {
    let listener = listener(listen)?;
    eprintln!("dredgr-mock listening for HTTPS on {}", listener.local_addr()?);
    loop {
        let (stream, _) = listener.accept().await?;
        let _ = stream.set_nodelay(true);
        let conn = state.connections.fetch_add(1, Ordering::Relaxed);
        let local = stream.local_addr().map(|a| a.ip().to_string()).unwrap_or_default();
        tokio::spawn(serve_tls_conn(state.clone(), pki.clone(), conn, stream, local, false, None));
    }
}

/// A `CONNECT host:port` on the plain listener: answered 200, then the connection is the TLS
/// site of `host`, as if the client had reached that host's HTTPS listener (the port is not
/// looked at). Refused without the HTTPS listener or with a target that is not `host:port`.
fn tunnel(state: Arc<State>, req: Request<Incoming>) -> MockResponse {
    let Some(pki) = state.pki.get().cloned() else {
        return respond(StatusCode::BAD_GATEWAY, "text/plain", "no HTTPS listener");
    };
    let Some(host) = req.uri().authority().map(|a| a.host().trim_start_matches('[').trim_end_matches(']').to_string())
    else {
        return respond(StatusCode::BAD_REQUEST, "text/plain", "CONNECT needs host:port");
    };
    tokio::spawn(async move {
        let Ok(upgraded) = hyper::upgrade::on(req).await else { return };
        let conn = state.connections.fetch_add(1, Ordering::Relaxed);
        serve_tls_conn(state, pki, conn, hyper_util::rt::TokioIo::new(upgraded), host, true, None).await;
    });
    let mut resp = Response::new(MockBody::full(Bytes::new()));
    *resp.status_mut() = StatusCode::OK;
    resp
}

/// One HTTPS connection: the handshake with the certificate `name`'s site asks for (`name`: the
/// address connected to, or the proxied host; the client's server name wins), logged, then the
/// sites over it.
async fn serve_tls_conn<IO>(
    state: Arc<State>,
    pki: Arc<tls::Pki>,
    conn: u64,
    stream: IO,
    name: String,
    proxied: bool,
    via: Option<Arc<str>>,
) where
    IO: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let start_us = now_us();
    let mut record = Handshake {
        seq: 0,
        conn,
        name,
        sni: false,
        cert: tls::Cert::Good,
        start_us,
        end_us: 0,
        error: None,
        version: None,
        resumed: None,
        proxied,
        via: via.as_ref().map(|v| v.to_string()),
    };
    let done = |state: &State, mut record: Handshake| {
        record.end_us = now_us();
        record.seq = state.handshake_seq.fetch_add(1, Ordering::Relaxed);
        state.push_handshake(record);
    };
    let start = match tokio_rustls::LazyConfigAcceptor::new(rustls::server::Acceptor::default(), stream).await {
        Ok(start) => start,
        Err(e) => {
            record.error = Some(format!("before the client's hello: {e}"));
            return done(&state, record);
        }
    };
    if let Some(sni) = start.client_hello().server_name() {
        record.name = sni.to_string();
        record.sni = true;
    }
    let (resume, made_for);
    (record.cert, resume, made_for) = state.tls_for(&record.name);
    let config = match pki.config(&made_for, record.cert, resume) {
        Ok(c) => c,
        Err(e) => {
            record.error = Some(format!("no certificate: {e}"));
            return done(&state, record);
        }
    };
    let stream = match start.into_stream(config).await {
        Ok(s) => s,
        Err(e) => {
            record.error = Some(e.to_string());
            return done(&state, record);
        }
    };
    record.version = stream.get_ref().1.protocol_version().map(|v| format!("{v:?}"));
    record.resumed = Some(stream.get_ref().1.handshake_kind() == Some(rustls::HandshakeKind::Resumed));
    let (name, cert) = (record.name.clone(), (record.cert, made_for));
    done(&state, record);
    let mut changes = state.tls_generation.subscribe();
    let watcher = state.clone();
    let close = Box::pin(async move {
        while changes.changed().await.is_ok() {
            if watcher.cert_for(&name) != cert {
                return;
            }
        }
        std::future::pending::<()>().await;
    });
    serve_conn(state, conn, true, via, stream, Some(close)).await;
}

fn main() -> std::process::ExitCode {
    let mut listen: SocketAddr = "127.0.0.1:18100".parse().expect("valid default");
    let mut sites_file: Option<String> = None;
    let mut tls_listen: Option<SocketAddr> = None;
    let mut tls_dir: Option<std::path::PathBuf> = None;
    let mut proxy_listen: Option<SocketAddr> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--listen" => match args.next().and_then(|v| v.parse().ok()) {
                Some(addr) => listen = addr,
                None => return usage("--listen needs an address like 127.0.0.1:18100"),
            },
            "--sites" => match args.next() {
                Some(path) => sites_file = Some(path),
                None => return usage("--sites needs a file path"),
            },
            "--tls-listen" => match args.next().and_then(|v| v.parse().ok()) {
                Some(addr) => tls_listen = Some(addr),
                None => return usage("--tls-listen needs an address like 127.0.0.1:18443"),
            },
            "--tls-dir" => match args.next() {
                Some(path) => tls_dir = Some(path.into()),
                None => return usage("--tls-dir needs a directory"),
            },
            "--proxy-listen" => match args.next().and_then(|v| v.parse().ok()) {
                Some(addr) => proxy_listen = Some(addr),
                None => return usage("--proxy-listen needs an address like 127.0.0.1:18200"),
            },
            "-h" | "--help" => return usage(""),
            other => return usage(&format!("unknown argument: {other}")),
        }
    }
    // Inside the rig namespace only the loopback interface exists, so the wildcard address means
    // "every 127.x.y.z address", which lets each mock site have its own host. Anywhere else the
    // mock must stay on loopback.
    let contained = std::env::var("DREDGR_CONTAINED").as_deref() == Ok("1");
    for addr in std::iter::once(listen).chain(tls_listen).chain(proxy_listen) {
        if !(addr.ip().is_loopback() || (addr.ip().is_unspecified() && contained)) {
            return usage("refusing to listen on a non-loopback address outside the rig namespace");
        }
    }
    let pki = match (tls_listen, &tls_dir) {
        (None, None) => None,
        (Some(_), Some(dir)) => match tls::Pki::load_or_create(dir) {
            Ok(pki) => Some(Arc::new(pki)),
            Err(e) => return usage(&format!("cannot set up the rig CA: {e}")),
        },
        _ => return usage("--tls-listen and --tls-dir go together"),
    };

    let state = Arc::new(State::default());
    if let Some(path) = sites_file {
        let parsed = std::fs::read(&path)
            .map_err(|e| e.to_string())
            .and_then(|raw| serde_json::from_slice::<BTreeMap<String, SiteConfig>>(&raw).map_err(|e| e.to_string()));
        match parsed {
            Ok(sites) => *state.sites.lock().unwrap() = sites,
            Err(e) => return usage(&format!("cannot load sites file {path}: {e}")),
        }
    }

    let runtime =
        tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("tokio runtime");
    if let (Some(addr), Some(pki)) = (tls_listen, pki) {
        let _ = state.pki.set(pki.clone());
        let (s, p) = (state.clone(), pki.clone());
        runtime.spawn(async move {
            if let Err(e) = serve_tls(addr, s, p).await {
                eprintln!("dredgr-mock: HTTPS listener: {e}");
                std::process::exit(1);
            }
        });
        // Inside the rig the IPv6 loopback address too (`https://[::1]:port/`, names resolving
        // to it only): optional, IPv6 may be off.
        if addr.ip().is_unspecified() && contained {
            let v6 = SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, addr.port()));
            let state = state.clone();
            runtime.spawn(async move {
                if let Err(e) = serve_tls(v6, state, pki).await {
                    eprintln!("dredgr-mock: HTTPS listener on {v6} (left out): {e}");
                }
            });
        }
    }
    if let Some(addr) = proxy_listen {
        let state = state.clone();
        runtime.spawn(async move {
            if let Err(e) = proxy::serve(addr, state).await {
                eprintln!("dredgr-mock: proxy listener: {e}");
                std::process::exit(1);
            }
        });
    }
    match runtime.block_on(serve(listen, state)) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("dredgr-mock: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn usage(problem: &str) -> std::process::ExitCode {
    if !problem.is_empty() {
        eprintln!("dredgr-mock: {problem}");
    }
    eprintln!(
        "usage: dredgr-mock [--listen 127.0.0.1:18100] [--sites sites.json] [--tls-listen 127.0.0.1:18443 --tls-dir DIR] [--proxy-listen 127.0.0.1:18200]"
    );
    if problem.is_empty() { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::from(2) }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;

    /// A `CONNECT` to the plain listener: answered 200, then the TLS site of the requested host
    /// (an address the machine does not have), its certificate made for that host and trusted
    /// through the CA; the handshake logged as proxied under that host.
    #[tokio::test]
    async fn a_connect_reaches_the_tls_site_of_the_requested_host() {
        let dir = std::env::temp_dir().join(format!("dredgr-mock-connect-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let pki = Arc::new(tls::Pki::load_or_create(&dir).expect("pki"));
        let ca = std::fs::read_to_string(dir.join("ca.pem")).expect("ca.pem");
        let state = Arc::new(State::default());
        let _ = state.pki.set(pki);
        state.sites.lock().unwrap().insert(
            "html1".into(),
            serde_json::from_value(serde_json::json!({"kind": "html", "total": 3})).expect("site"),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = state.clone();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("accept");
            serve_conn(server, 0, false, None, stream, None).await;
        });

        let mut tcp = tokio::net::TcpStream::connect(addr).await.expect("connect");
        tcp.write_all(b"CONNECT 10.77.0.1:18443 HTTP/1.1\r\nHost: 10.77.0.1:18443\r\n\r\n").await.expect("write");
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut b = [0u8; 1];
            assert_eq!(
                tcp.read(&mut b).await.expect("read"),
                1,
                "closed before the answer: {:?}",
                String::from_utf8_lossy(&head)
            );
            head.push(b[0]);
        }
        assert!(head.starts_with(b"HTTP/1.1 200"), "{:?}", String::from_utf8_lossy(&head));

        let mut roots = rustls::RootCertStore::empty();
        roots.add(tls::pem_der(&ca).expect("the CA")).expect("a root");
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("versions")
            .with_root_certificates(roots)
            .with_no_client_auth();
        let name = rustls::pki_types::ServerName::try_from("10.77.0.1").expect("name");
        let mut tls = tokio_rustls::TlsConnector::from(Arc::new(config))
            .connect(name, tcp)
            .await
            .expect("the site's certificate is trusted for 10.77.0.1");
        tls.write_all(b"GET /site/html1/ HTTP/1.1\r\nHost: 10.77.0.1:18443\r\nConnection: close\r\n\r\n")
            .await
            .expect("request");
        let mut answer = Vec::new();
        let _ = tls.read_to_end(&mut answer).await;
        assert!(answer.starts_with(b"HTTP/1.1 200"), "{:?}", String::from_utf8_lossy(&answer[..answer.len().min(200)]));

        let log = state.handshakes.lock().unwrap();
        let h = log.back().expect("a handshake");
        assert!(
            h.proxied && h.name == "10.77.0.1" && !h.sni && h.error.is_none(),
            "{:?} {} {} {:?}",
            h.name,
            h.proxied,
            h.sni,
            h.error
        );
        drop(log);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod route_tests {
    use super::*;

    /// A login that checks the captcha's answer: the route with `body_has` only for a body that
    /// holds the text, the next route for every other one.
    #[test]
    fn a_route_can_ask_for_text_in_the_body() {
        let cfg: SiteConfig = serde_json::from_str(
            r#"{"routes": [{"method": "POST", "path": "takelogin.php", "body_has": "code=ACC7Q", "status": 302},
                           {"method": "POST", "path": "takelogin.php", "body": "wrong"},
                           {"path": "x", "body_has": ""}]}"#,
        )
        .unwrap();
        let status = |body: &[u8]| route_for(&cfg, "POST", "takelogin.php", "", body).map(|r| r.status);
        assert_eq!(status(b"username=u&code=ACC7Q&submit=1"), Some(302));
        assert_eq!(status(b"username=u&code=ACC7&submit=1"), Some(200));
        assert_eq!(status(b""), Some(200));
        assert_eq!(route_for(&cfg, "GET", "takelogin.php", "", b"code=ACC7Q").map(|r| r.status), None);
        assert!(route_for(&cfg, "GET", "x", "", b"").is_some(), "an empty text asks for nothing");
    }
}

#[cfg(test)]
mod ptp_tests {
    use super::*;
    use serde_json::Value;

    /// A PassThePopcorn-style site: its search page counted from 1, its files at
    /// `torrents.php?action=download&id=<id>`, which are not listings (not cached as pages).
    #[test]
    fn ptp_site_serves_pages_and_files() {
        let cfg: SiteConfig =
            serde_json::from_str(r#"{"kind": "json", "style": "ptp", "total": 120, "page_size": 50}"#).unwrap();
        let first = |query: &str| -> Value {
            serde_json::from_slice(&site_page("p", &cfg, "", "torrents.php", query).2).unwrap()
        };
        let ids = |v: &Value| -> Vec<u64> {
            v["Movies"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|f| f["Torrents"].as_array().unwrap().iter().map(|t| t["Id"].as_u64().unwrap()))
                .collect()
        };
        assert_eq!(ids(&first("action=advanced&json=noredirect&searchstr=x")), (1..=50).collect::<Vec<_>>());
        assert_eq!(ids(&first("action=advanced&searchstr=x&page=1")), (1..=50).collect::<Vec<_>>());
        assert_eq!(ids(&first("action=advanced&searchstr=x&page=3")), (101..=120).collect::<Vec<_>>());
        let (status, kind, _) = site_page("p", &cfg, "", "torrents.php", "action=download&id=7");
        assert_eq!((status, kind), (StatusCode::OK, "application/x-bittorrent"));
        assert_eq!(site_page("p", &cfg, "", "torrents.php", "action=download&id=121").0, StatusCode::NOT_FOUND);
        assert!(page_key("p", &cfg, "", "torrents.php", "action=download&id=7").is_none());
        assert!(page_key("p", &cfg, "", "torrents.php", "action=advanced&searchstr=x").is_some());
    }
}
