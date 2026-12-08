//! The HTTP routes the *arr apps use, at Prowlarr's paths: `/{id}/api` and
//! `/api/v1/indexer/{id}/newznab` for caps and searches, `/{id}/download` for grabs, and `/ping`;
//! the rest of `/api` is Prowlarr's REST API (`crate::prowlarr_api`).
//!
//! Answers follow Prowlarr 2.7.0's, captured in `verify/golden/prowlarr-<version>/feed/`
//! (`contract-*.json`): 401 with an empty body for a wrong or missing API key, 404 for an unknown
//! indexer, 400 with Newznab error 200 or 202 for a missing or unknown function, 429 with
//! `Retry-After` and a "disabled till" error document while an indexer is in back-off (caps
//! included), an empty feed without asking the site for `offset` past the first page. `limit`
//! does not cut the feed: Prowlarr returns every row the site gave (measured), and the apps
//! page on while a page holds at least `limit` releases, so a cut would lose the rest.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use dredgr_engine::newznab::Protocol;
use dredgr_engine::search::{Grabbed, Query, SearchType};
use hyper::header::{CONTENT_TYPE, HeaderValue, LOCATION, RETRY_AFTER};
use hyper::{Request, Response, StatusCode};
use tokio::time::Instant;

use crate::history::{Route, Upstream};
use crate::indexer::{Indexer, Ready, Searched};
use crate::limits::Use;
use crate::links::{LinkKey, SiteLink};
use crate::store::Current;
use crate::torznab::{self, CONTENT_TYPE as RSS};
use crate::transport::HostQueue;
use crate::tz::LocalZone;

/// Connections the kernel may hold for the server before it accepts them. An app's RSS sync or
/// search sends one request per indexer at once, on new connections when its pooled ones have
/// gone idle; tokio's `bind` uses the standard library's 128, and with more indexers than that
/// Linux dropped the surplus handshakes, which then waited out the client's 1 s SYN retransmit.
/// Linux caps it at `net.core.somaxconn` (4096 by
/// default); the queue costs nothing while empty.
pub const LISTEN_BACKLOG: u32 = 4096;

/// The server's listening socket, as tokio's `bind` makes it (address reuse on) but with
/// [`LISTEN_BACKLOG`]. Call inside a runtime.
pub fn listen(addr: std::net::SocketAddr) -> std::io::Result<tokio::net::TcpListener> {
    let socket = if addr.is_ipv4() { tokio::net::TcpSocket::new_v4()? } else { tokio::net::TcpSocket::new_v6()? };
    // Unix: a new start binds while the last one's connections wait out TIME_WAIT. Windows binds
    // then anyway, and there the option would let another program bind the same port beside
    // dredgr and take some of its connections.
    #[cfg(unix)]
    socket.set_reuseaddr(true)?;
    socket.bind(addr)?;
    // Windows cuts a plain backlog to 200 (300 connections at once: 100 refused); the
    // negative form (`SOMAXCONN_HINT`) asks for the number itself. Listening again, as tokio does
    // next, succeeds and keeps it (Winsock's `listen`).
    #[cfg(windows)]
    {
        let raw = std::os::windows::io::AsRawSocket::as_raw_socket(&socket)
            as windows_sys::Win32::Networking::WinSock::SOCKET;
        // SAFETY: `raw` is the socket just bound, owned by `socket` for the whole call.
        if unsafe { windows_sys::Win32::Networking::WinSock::listen(raw, -(LISTEN_BACKLOG as i32)) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    socket.listen(LISTEN_BACKLOG)
}

/// How long a client connection may wait for its next request's head, from the moment it is
/// accepted or its last answer was sent, until the head has fully arrived: then it is closed.
/// Without a limit a client that went away without closing (an app killed or cut off by the
/// network, a port scan, a request head never finished) would hold a descriptor and a task for
/// as long as the process ran.
/// 130 s is how long Prowlarr (Kestrel) keeps an idle or silent connection (measured: closed
/// after 131 s; a request head left unfinished after 32 s, where dredgr waits the same 130 s:
/// hyper has one timer for both, `verify/EXPLAINED.toml`), so an app's kept-alive connection
/// lasts as long as with Prowlarr and never meets an earlier close.
pub const CLIENT_QUIET_LIMIT: Duration = Duration::from_secs(130);

/// Serve one accepted client connection until it closes, fails, or stays quiet longer than
/// `quiet_limit` (see [`CLIENT_QUIET_LIMIT`]). A request being worked on is never cut: the limit
/// runs only while the connection waits for a request head.
pub async fn serve_connection(state: Arc<State>, stream: tokio::net::TcpStream, quiet_limit: Duration) {
    let _ = stream.set_nodelay(true);
    let peer = stream.peer_addr().ok().map(|a| a.ip());
    let service = hyper::service::service_fn(move |req| {
        let state = Arc::clone(&state);
        async move {
            let _busy = crate::alloc::Busy::begin();
            // The path only: a query string can hold the API key.
            let seen = crate::log::enabled(crate::log::Level::Debug)
                .then(|| (req.method().clone(), req.uri().path().to_string(), std::time::Instant::now()));
            let answer = handle_from(state, req, peer).await;
            if let Some((method, path, t0)) = seen {
                crate::log!(
                    Debug,
                    "{method} {path}: {} in {:.1} ms",
                    answer.status().as_u16(),
                    t0.elapsed().as_secs_f64() * 1000.0
                );
            }
            Ok::<_, std::convert::Infallible>(answer)
        }
    });
    let _ = hyper::server::conn::http1::Builder::new()
        .timer(hyper_util::rt::TokioTimer::new())
        .header_read_timeout(quiet_limit)
        .keep_alive(true)
        .serve_connection(hyper_util::rt::TokioIo::new(stream), service)
        .await;
}

pub struct State {
    pub api_key: String,
    /// The URL base this process serves under (a change through the API takes effect at the
    /// next start).
    pub url_base: String,
    pub deadline: Deadline,
    /// The configuration the request path reads (the indexers), replaced whole on a change.
    pub config: Current<Snapshot>,
    pub hosts: HostQueue,
    pub zone: LocalZone,
    pub links: LinkKey,
    /// What the native API reports of the process (`crate::native`).
    pub system: System,
}

/// How long a feed request may take before dredgr answers with a failure, as the running
/// service holds it: changed live through the API, one relaxed load a request. A request
/// keeps the deadline it started with.
#[derive(Debug, Default)]
pub struct Deadline(std::sync::atomic::AtomicU64);

impl Deadline {
    pub fn get(&self) -> Duration {
        Duration::from_millis(self.0.load(std::sync::atomic::Ordering::Relaxed))
    }

    pub fn set(&self, d: Duration) {
        self.0.store(u64::try_from(d.as_millis()).unwrap_or(u64::MAX), std::sync::atomic::Ordering::Relaxed);
    }
}

impl From<Duration> for Deadline {
    fn from(d: Duration) -> Deadline {
        let deadline = Deadline::default();
        deadline.set(d);
        deadline
    }
}

/// The process as the native API reports it: since when it runs, where it keeps its state, and
/// the store, whose writer the health route checks.
pub struct System {
    pub started: std::time::SystemTime,
    pub data_dir: std::path::PathBuf,
    /// None only where no store is open (tests, profilers).
    pub store: Option<crate::store::Store>,
    /// The definitions the API offers, read when it first asks.
    pub catalogue: Arc<crate::catalogue::Catalogue>,
    /// Where indexers made or changed through the API save their sessions (none without a
    /// store), and the certificate validation their connections use, shared by every
    /// indexer and changed live through the API.
    pub saver: Option<Arc<crate::store::Saver>>,
    pub validation: crate::tls::Shared,
    /// The service settings as they stand (`crate::settings`): the live ones are also in
    /// `State::deadline` and `validation`; the address and URL base in use are `listen` and
    /// `State::url_base` until the next start. Changed under `edit`.
    pub settings: std::sync::Mutex<crate::settings::Settings>,
    /// The address this process listens on.
    pub listen: std::net::SocketAddr,
    /// Held by an API change of the indexers from its checks to the snapshot's swap, so two
    /// changes at once cannot each swap in a snapshot without the other's; and by a
    /// change of the settings from its checks to their use.
    pub edit: tokio::sync::Mutex<()>,
    /// Held by a sync of an app from reading what it holds to recording what was written
    /// (`sync::run`): one sync at a time, so two cannot each add the same entry.
    pub sync: tokio::sync::Mutex<()>,
    /// The automatic syncs still to run after changes (`sync::run::soon`), done one at a time
    /// by one background task.
    pub syncs: std::sync::Mutex<crate::sync::run::Queue>,
    /// The apps' health, back-off and schedule since the start (`sync::status`, `sync::run`).
    pub app_status: std::sync::Mutex<crate::sync::status::Apps>,
    /// How dredgr reaches the apps (`sync::run`): its own pool, under the service's certificate
    /// validation setting, through the global proxy unless it bypasses the app (as Prowlarr's,
    /// recorded).
    pub apps: crate::transport::Transport,
    /// The clock the request path reads ([`State::now`]): the system's, unless a test set it.
    pub clock: crate::indexer::ServiceClock,
    /// Where `State::api_key` was given at start: the config file or `DREDGR_API_KEY`; none: the
    /// one an import stored.
    pub api_key_given: Option<crate::settings::Source>,
    /// The proxies as the store holds them (FlareSolverr among them),
    /// which decide each indexer's (`Indexer::by`); changed under `edit`, with the indexers
    /// they carry rebuilt.
    pub proxies: std::sync::Mutex<crate::proxy::Proxies>,
    /// The global proxy as the settings hold it, shared with every indexer's
    /// transport (`Indexer::globally`) and the apps' and changed live with the setting; and what
    /// those transports have seen of each proxy.
    pub global_proxy: crate::proxy::Shared,
    /// The upstream definitions' refresh (`crate::upstream`): its state, and the bell a
    /// change of its setting rings.
    pub definitions: crate::upstream::Refresh,
    /// The transport limits of the indexers the API builds (`native::indexers::build`): the
    /// defaults, an indexer's own request timeout over them; replays use shorter spacing.
    pub limits: crate::transport::Limits,
    /// What dredgr started with (none in tests): its config file is put in a backup; a restore
    /// reads the configuration again as the next start will (`crate::backup`).
    pub launch: Option<crate::config::Launch>,
    /// Rung once a restore is staged and its answer sent: `main` stops serving, stores what is
    /// pending, closes the store and starts dredgr again.
    pub restart: tokio::sync::Notify,
    /// The key of the download links Prowlarr minted, once an import brought it: the
    /// download route opens the links the apps still hold with it.
    pub prowlarr_links: std::sync::RwLock<Option<crate::links::ProwlarrLinks>>,
    /// The health issues the webhooks were last told of (`crate::webhook`).
    pub health_seen: std::sync::Mutex<crate::webhook::Seen>,
    /// The GUI's user and the turns of its password checks.
    pub auth: crate::auth::Auth,
    /// The scheduled backups' last run and failure.
    pub backups: crate::backup::scheduled::Schedule,
}

impl System {
    /// Where what changed is announced (`GET /events`): the saver's; a process with no
    /// store (tests) has one nobody else announces on.
    pub fn events(&self) -> crate::events::Hub {
        self.saver.as_ref().map(|s| s.events().clone()).unwrap_or_default()
    }

    /// The proxy and FlareSolverr that carry the indexer `cfg` now.
    pub fn carriage_for(&self, cfg: &crate::config::IndexerConfig) -> crate::proxy::Carriage {
        self.proxies.lock().expect("proxies lock").carriage(cfg.id, &cfg.tags)
    }
}

impl Default for System {
    fn default() -> System {
        let global_proxy = crate::proxy::Shared::default();
        System {
            started: std::time::SystemTime::now(),
            data_dir: std::path::PathBuf::new(),
            store: None,
            auth: Default::default(),
            catalogue: Arc::new(crate::catalogue::Catalogue::new(Vec::new())),
            saver: None,
            validation: crate::tls::Shared::default(),
            settings: Default::default(),
            listen: crate::settings::Values::default().listen,
            edit: tokio::sync::Mutex::new(()),
            sync: tokio::sync::Mutex::new(()),
            syncs: Default::default(),
            app_status: std::sync::Mutex::new(crate::sync::status::Apps::new(crate::indexer::unix_now())),
            apps: crate::transport::Transport::default().globally(global_proxy.clone()),
            clock: Default::default(),
            api_key_given: None,
            proxies: Default::default(),
            global_proxy,
            definitions: Default::default(),
            limits: Default::default(),
            launch: None,
            restart: tokio::sync::Notify::new(),
            prowlarr_links: Default::default(),
            health_seen: Default::default(),
            backups: Default::default(),
        }
    }
}

/// What the request path reads of the configuration: built from the store (the config file's
/// indexers written to it first),
/// replaced whole when either changes, never read from the store on a request.
pub struct Snapshot {
    pub indexers: HashMap<u32, Arc<Indexer>>,
}

impl State {
    /// The configured indexer `id`, as the configuration stands now.
    pub fn indexer(&self, id: u32) -> Option<Arc<Indexer>> {
        self.config.with(|c| c.indexers.get(&id).cloned())
    }

    /// Unix seconds now, as the request path reads them (`System::clock`).
    pub fn now(&self) -> i64 {
        self.system.clock.now()
    }

    /// Now to the millisecond, as the back-off reads it (`System::clock`).
    pub fn now_ms(&self) -> crate::indexer::UnixMs {
        self.system.clock.now_ms()
    }
}

pub type Answer = Response<Reply>;

/// An answer's body: whole (a feed, a file, an error, the native API's JSON), or sent piece by
/// piece as it is made (the aggregate search, `native::search`). Whole is one frame, its exact
/// length known, so hyper sends `Content-Length`; pieces go chunked.
#[derive(Debug)]
pub enum Reply {
    Whole(Option<Bytes>),
    Pieces(tokio::sync::mpsc::Receiver<Bytes>),
    /// Whole, and the sender dropped with the body once hyper is done with it: the restore's
    /// answer, after which dredgr starts again (`native::backup`).
    Signalling(Option<Bytes>, tokio::sync::oneshot::Sender<()>),
}

impl Reply {
    pub fn whole(body: impl Into<Bytes>) -> Reply {
        let body = body.into();
        Reply::Whole((!body.is_empty()).then_some(body))
    }
}

impl hyper::body::Body for Reply {
    type Data = Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<hyper::body::Frame<Bytes>, Self::Error>>> {
        match self.get_mut() {
            Reply::Whole(body) | Reply::Signalling(body, _) => {
                std::task::Poll::Ready(body.take().map(|b| Ok(hyper::body::Frame::data(b))))
            }
            Reply::Pieces(rx) => rx.poll_recv(cx).map(|piece| piece.map(|b| Ok(hyper::body::Frame::data(b)))),
        }
    }

    fn is_end_stream(&self) -> bool {
        matches!(self, Reply::Whole(None) | Reply::Signalling(None, _))
    }

    fn size_hint(&self) -> hyper::body::SizeHint {
        match self {
            Reply::Whole(body) | Reply::Signalling(body, _) => {
                hyper::body::SizeHint::with_exact(body.as_ref().map_or(0, |b| b.len() as u64))
            }
            Reply::Pieces(_) => hyper::body::SizeHint::default(),
        }
    }
}

fn answer(status: StatusCode, content_type: Option<&'static str>, body: impl Into<Bytes>) -> Answer {
    let mut r = Response::new(Reply::whole(body));
    *r.status_mut() = status;
    if let Some(ct) = content_type {
        r.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static(ct));
    }
    r
}

fn error_doc(status: StatusCode, code: u32, description: &str) -> Answer {
    let mut body = String::new();
    torznab::write_error(&mut body, code, description);
    answer(status, Some(RSS), body)
}

/// Prowlarr's answer to a feed request whose `season`, `tvdbid` or `tmdbid` is not a whole number
/// (observed: `verify/golden` native `terms-b` and `modes-*` cases): status 400 with ASP.NET's
/// validation problem, every refused parameter named. `None` when all of them read. An empty
/// value is none, as ASP.NET binds it.
fn refused_numbers(p: &HashMap<String, String>) -> Option<Answer> {
    use std::fmt::Write as _;
    let mut errors = String::new();
    for name in ["season", "tvdbid", "tmdbid"] {
        let Some(value) = p.get(name).filter(|v| !v.is_empty()) else { continue };
        if value.trim().parse::<i32>().is_err() {
            let _ = write!(
                errors,
                "{}\n    \"{name}\": [\n      \"The value '{value}' is not valid for {name}.\"\n    ]",
                if errors.is_empty() { "" } else { "," }
            );
        }
    }
    if errors.is_empty() {
        return None;
    }
    let mut body = String::new();
    let _ = write!(
        body,
        "{{\n  \"type\": \"https://tools.ietf.org/html/rfc9110#section-15.5.1\",\n  \"title\": \"One or more validation errors occurred.\",\n  \"status\": 400,\n  \"errors\": {{{errors}\n  }},\n  \"traceId\": \"{}\"\n}}",
        trace_id()
    );
    Some(answer(StatusCode::BAD_REQUEST, Some("application/problem+json; charset=utf-8"), body))
}

/// A W3C trace parent (`00-<trace>-<span>-00`), unique per call within the process.
fn trace_id() -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let clock = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    format!("00-{:016x}{n:016x}-{:016x}-00", clock, clock.rotate_left(17) ^ n)
}

/// Whether `value` is an IMDb id Prowlarr reads: digits, with or without the `tt`.
fn imdb_id_reads(value: &str) -> bool {
    let digits = value.strip_prefix("tt").unwrap_or(value);
    digits.parse::<i32>().is_ok_and(|n| n >= 0) && digits.bytes().all(|b| b.is_ascii_digit())
}

/// Prowlarr's answer for an indexer in back-off.
fn disabled(state: &State, left: u64, until: i64) -> Answer {
    let text = format!(
        "Indexer is disabled till {} due to recent failures.",
        torznab::short_local(dredgr_engine::date::Timestamp(until), &state.zone)
    );
    let mut r = error_doc(StatusCode::TOO_MANY_REQUESTS, 429, &text);
    r.headers_mut().insert(RETRY_AFTER, HeaderValue::from(left.max(1)));
    r
}

/// Prowlarr's answer at an indexer's query or grab limit (observed: `cargo xt compare limits`),
/// to every feed request and grab, without asking the site.
#[cold]
fn over_limit(refused: &crate::limits::Refused) -> Answer {
    let mut r = error_doc(StatusCode::TOO_MANY_REQUESTS, 429, &refused.text());
    r.headers_mut().insert(RETRY_AFTER, HeaderValue::from(refused.retry_after));
    r
}

/// Prowlarr's answer for an indexer the user switched off (`enable` false), to every feed request
/// and grab, without asking the site (observed: `cargo xt compare options`).
#[cold]
fn switched_off() -> Answer {
    error_doc(StatusCode::GONE, 410, "Indexer is disabled")
}

/// Decode `application/x-www-form-urlencoded` text (`+` is a space).
pub fn form_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                let hex = |x: u8| (x as char).to_digit(16);
                match (hex(b[i + 1]), hex(b[i + 2])) {
                    (Some(h), Some(l)) => {
                        out.push((h * 16 + l) as u8);
                        i += 2;
                    }
                    _ => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// Query parameters with lower-cased names (Newznab names are case-insensitive); the first
/// value of a repeated name wins.
pub fn params(query: Option<&str>) -> HashMap<String, String> {
    let query = query.unwrap_or("");
    let mut out =
        HashMap::with_capacity(if query.is_empty() { 0 } else { query.bytes().filter(|&b| b == b'&').count() + 1 });
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let mut k = form_decode(k);
        k.make_ascii_lowercase();
        out.entry(k).or_insert_with(|| form_decode(v));
    }
    out
}

/// The search a Torznab request asks for. A basic search (`t=search`) has the term and the
/// categories only, as Prowlarr's has: an id, a season or a music search's fields given with it
/// are dropped, not answered empty (observed, AnimeBytes `modes-d` `search-imdb`: `q` with
/// `imdbid` searched by the term).
pub(crate) fn query_from(p: &HashMap<String, String>, kind: SearchType) -> Query {
    let mut q = Query { kind, ..Query::default() };
    for (name, value) in p {
        set_param(&mut q, name, value);
    }
    q
}

/// One feed parameter (`name` in lower case) into `q`, as [`query_from`] reads it: a basic search
/// (`q.kind` set first) takes the term, the categories, paging, age and size only; a number that
/// does not parse is no value; an unknown name changes nothing. The aggregate searches build
/// their `Query` straight through it.
pub(crate) fn set_param(q: &mut Query, name: &str, value: &str) {
    let number = || value.parse().ok();
    let field = match name {
        "q" => {
            q.q = Some(value.to_string());
            return;
        }
        "cat" => {
            q.categories = value.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            return;
        }
        "limit" => return q.limit = number(),
        "offset" => return q.offset = number(),
        "minage" => return q.minage = number(),
        "maxage" => return q.maxage = number(),
        "minsize" => return q.minsize = value.parse().ok(),
        "maxsize" => return q.maxsize = value.parse().ok(),
        _ if q.kind == SearchType::Search => return,
        "season" => &mut q.season,
        "ep" => &mut q.ep,
        "imdbid" => &mut q.imdbid,
        "tvdbid" => &mut q.tvdbid,
        "tmdbid" => &mut q.tmdbid,
        "rid" => &mut q.rid,
        "tvmazeid" => &mut q.tvmazeid,
        "traktid" => &mut q.traktid,
        "doubanid" => &mut q.doubanid,
        "year" => &mut q.year,
        "genre" => &mut q.genre,
        "album" => &mut q.album,
        "artist" => &mut q.artist,
        "label" => &mut q.label,
        "track" => &mut q.track,
        "author" => &mut q.author,
        "title" => &mut q.title,
        "publisher" => &mut q.publisher,
        _ => return,
    };
    *field = Some(value.to_string());
}

/// The key under which identical searches share one run: everything that changes what is asked
/// upstream, the query without `limit` and `offset`.
fn flight_key(q: &Query) -> Query {
    Query { limit: None, offset: None, ..q.clone() }
}

/// Whether the indexer pages itself, and the key its searches for `query` share runs under.
/// Prowlarr answers a page past the first one empty, without asking the site (measured), for
/// definitions; a Torznab or Newznab site pages itself, so there `offset` goes to the site
/// as it does to a native tracker that pages (PassThePopcorn, observed `paging`).
/// A site that pages is asked for `limit` and `offset` too, so they are part of what is shared;
/// another native tracker is asked for `limit` (AvistaZ, observed: `limit=20`).
pub(crate) fn search_key(ix: &Indexer, generic: bool, query: &Query) -> (bool, Query) {
    let pages = generic || ix.cfg.native.as_deref().and_then(dredgr_native::spec).is_some_and(|s| s.pages);
    let key = if pages {
        query.clone()
    } else if ix.cfg.native.is_some() {
        Query { offset: None, ..query.clone() }
    } else {
        flight_key(query)
    };
    (pages, key)
}

pub(crate) fn authorized<B>(state: &State, p: &HashMap<String, String>, req: &Request<B>) -> bool {
    key_given(state, p, req.headers())
}

/// Whether the API key is given: the `apikey` query parameter (names in lower case, `params`)
/// or the `X-Api-Key` header.
pub(crate) fn key_given(state: &State, p: &HashMap<String, String>, headers: &hyper::HeaderMap) -> bool {
    let header = headers.get("x-api-key").and_then(|v| v.to_str().ok());
    let given = p.get("apikey").map(String::as_str).or(header).unwrap_or("");
    constant_time_eq(given.as_bytes(), state.api_key.as_bytes())
}

pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// The `Server-Timing` header of a search answer: milliseconds per stage, so a client
/// (the bench) can tell dredgr's time from the site's and from its own. `pre` is routing, the API
/// key, the query and the definition; `hop` and `back` the trips to and from the search task;
/// `queue`, `head` and `body` the transport (waiting for the host's turn, sending until the
/// answer's head, reading the body); `engine` the definition's steps; `feed` writing the
/// answer; `total` the handler from start to answer, before hyper writes it. A search shared
/// with another request says `shared` and reports the times of the run it shared.
fn server_timing(
    pre: Duration,
    s: &crate::indexer::SearchTimes,
    back: Duration,
    feed: Duration,
    total: Duration,
    led: bool,
) -> HeaderValue {
    use std::fmt::Write as _;
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let mut v = String::with_capacity(160);
    let _ = write!(
        v,
        "pre;dur={:.3}, hop;dur={:.3}, queue;dur={:.3}, head;dur={:.3}, body;dur={:.3}, engine;dur={:.3}, back;dur={:.3}, feed;dur={:.3}, total;dur={:.3}, attempts;desc={}",
        ms(pre),
        ms(s.hop),
        ms(s.send.queue),
        ms(s.send.head),
        ms(s.send.body),
        ms(s.engine),
        ms(back),
        ms(feed),
        ms(total),
        s.send.attempts
    );
    if !led {
        v.push_str(", shared");
    }
    HeaderValue::from_str(&v).expect("ASCII header")
}

/// Answer one request. Generic over the body, which no route reads, so tests can call it
/// without a connection (`Request<()>`); the server passes hyper's `Incoming`.
pub fn handle<B>(state: Arc<State>, req: Request<B>) -> impl std::future::Future<Output = Answer>
where
    B: hyper::body::Body + Send,
    B::Data: Send,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    handle_from(state, req, None)
}

/// `route`'s answer boxed behind `dyn`: its state stays out of the request's future, which hyper
/// keeps per request, and its code is not inlined into [`handle_from`].
fn off_the_search_path<'a>(
    route: impl std::future::Future<Output = Answer> + Send + 'a,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Answer> + Send + 'a>> {
    Box::pin(route)
}

/// [`handle`] for a request from `peer` (its address, when known).
pub async fn handle_from<B>(state: Arc<State>, req: Request<B>, peer: Option<std::net::IpAddr>) -> Answer
where
    B: hyper::body::Body + Send,
    B::Data: Send,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let t0 = std::time::Instant::now();
    let path = req.uri().path().to_string();
    let Some(path) = path.strip_prefix(state.url_base.as_str()) else {
        return answer(StatusCode::NOT_FOUND, None, "");
    };
    if let Some(rest) = path.strip_prefix(crate::native::PREFIX)
        && (rest.is_empty() || rest.starts_with('/'))
    {
        let rest = rest.to_string();
        return off_the_search_path(crate::native::handle(state, req, &rest, peer)).await;
    }
    if path == "/ping" {
        return answer(StatusCode::OK, Some("application/json"), "{\"status\":\"OK\"}");
    }
    let segments: Vec<&str> = path.trim_matches('/').split('/').collect();
    let (id, route) = match segments.as_slice() {
        [id, "api"] => (*id, "api"),
        ["api", "v1", "indexer", id, "newznab"] => (*id, "api"),
        [id, "download"] => (*id, "download"),
        // A backup's file where Prowlarr's backup list points.
        ["backup", "scheduled", name] => {
            let name = name.to_string();
            return off_the_search_path(crate::prowlarr_api::backups::file(state, req, &name)).await;
        }
        ["api", ..] => {
            let path = path.to_string();
            return off_the_search_path(crate::prowlarr_api::handle(state, req, &path)).await;
        }
        _ => {
            return crate::gui::serve(&req, &state.url_base, path, || {
                crate::native::sign_in_needed(&state, req.headers(), peer)
            });
        }
    };
    let p = params(req.uri().query());
    let Ok(id) = id.parse::<u32>() else { return answer(StatusCode::NOT_FOUND, None, "") };
    if route == "download" {
        let keyed = authorized(&state, &p, &req);
        let agent = req.headers().get(hyper::header::USER_AGENT).and_then(|v| v.to_str().ok());
        let who = Grabber {
            source: crate::history::source_of(agent),
            event_source: crate::webhook::grab_source(agent),
            peer,
        };
        return Box::pin(download(&state, id, &p, keyed, who, t0)).await;
    }
    if !authorized(&state, &p, &req) {
        return answer(StatusCode::UNAUTHORIZED, None, "");
    }
    if id == 0 {
        return test_answer(&state, &p);
    }
    if let Some(refused) = refused_numbers(&p) {
        return refused;
    }
    let Some(ix) = state.indexer(id) else {
        return answer(
            StatusCode::NOT_FOUND,
            Some("application/json"),
            format!("{{\"message\":\"Indexer with ID {id} does not exist\"}}"),
        );
    };
    let kind = match p.get("t").map(String::as_str) {
        None | Some("") => return error_doc(StatusCode::BAD_REQUEST, 200, "Missing parameter (t)"),
        Some("caps") => None,
        Some("search") => Some(SearchType::Search),
        Some("tvsearch") => Some(SearchType::Tv),
        Some("movie") => Some(SearchType::Movie),
        Some("music") => Some(SearchType::Music),
        Some("book") => Some(SearchType::Book),
        Some(other) => return error_doc(StatusCode::BAD_REQUEST, 202, &format!("No such function ({other})")),
    };
    if matches!(kind, Some(SearchType::Tv | SearchType::Movie))
        && p.get("imdbid").is_some_and(|v| !v.is_empty() && !imdb_id_reads(v))
    {
        return error_doc(StatusCode::BAD_REQUEST, 201, "Incorrect parameter (imdbid)");
    }
    if !ix.cfg.options.enable {
        return switched_off();
    }
    // The limit before the back-off (their order not observed); caps are refused at
    // the limit too, but not counted.
    let now_ms = state.now_ms();
    if let Some(refused) = ix.over_limit(Use::Query, now_ms.s()) {
        return over_limit(&refused);
    }
    if let Some((left, until)) = ix.disabled(now_ms) {
        return disabled(&state, left, until);
    }
    let generic = ix.is_generic();
    let ready = if generic {
        match ix.ready_for(&state, Instant::now() + state.deadline.get(), true).await {
            Ok(r) => r,
            Err(f) => {
                ix.record(&Err(f.clone()), state.now_ms());
                // A search whose caps fetch failed is a failed query (assumed: Prowlarr fetches
                // the caps as part of the search).
                if let Some(kind) = kind
                    && !f.local
                    && !f.unsupported
                {
                    ix.count(Use::Query, state.now());
                    remember_query(
                        &state,
                        &ix,
                        Route::Feed,
                        user_agent(&req),
                        t0,
                        query_from(&p, kind),
                        Upstream::Asked,
                        Err(&f),
                    );
                }
                return failure_answer(&state, &ix, &f);
            }
        }
    } else {
        match ix.ready().await {
            Ok(r) => r,
            Err(e) => {
                return error_doc(StatusCode::OK, 900, &format!("dredgr cannot load this indexer's definition: {e}"));
            }
        }
    };
    let Some(kind) = kind else {
        return answer(StatusCode::OK, Some(RSS), ready.caps.clone());
    };
    let query = query_from(&p, kind);
    let host = req.headers().get(hyper::header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("localhost").to_string();
    let link_base = format!("http://{host}{}/{id}/download", state.url_base);
    let protocol = if ix.is_usenet() { Protocol::Usenet } else { Protocol::Torrent };
    let indexer = torznab::FeedIndexer { id, name: &ix.name, privacy: ready.privacy, protocol };
    let mut body = String::new();
    let (pages, key) = search_key(&ix, generic, &query);
    if !pages && query.offset.is_some_and(|o| o > 0) {
        torznab::write_feed(
            &mut body,
            &indexer,
            &dredgr_engine::release::Releases::default(),
            &mut |_, _| {},
            &state.zone,
        );
        // Counted as a query let through (assumed: Prowlarr's paging of a Generic site counted).
        ix.count(Use::Query, state.now());
        remember_query(&state, &ix, Route::Feed, user_agent(&req), t0, query, Upstream::NotAsked, Ok((0, None)));
        return answer(StatusCode::OK, Some(RSS), body);
    }
    let deadline = Instant::now() + state.deadline.get();
    let t_pre = std::time::Instant::now();
    let asked = query.clone();
    let (searched, led) = ix.search(&state, query, key, deadline).await;
    // Every query let through counts, a failed one too, dated when it ended; not one
    // dredgr's own queue never sent, nor one dredgr cannot run. The history has the same ones.
    if searched.result.as_ref().is_ok() || searched.result.as_ref().is_err_and(|f| !f.local && !f.unsupported) {
        ix.count(Use::Query, state.now());
        remember_search(&state, &ix, Route::Feed, user_agent(&req), t0, asked, led, &searched);
    }
    let t_back = std::time::Instant::now();
    let back = t_back.saturating_duration_since(searched.done);
    let mut r = feed_answer(&state, id, &ix, &ready, &indexer, &link_base, body, &searched);
    let end = std::time::Instant::now();
    r.headers_mut()
        .insert("server-timing", server_timing(t_pre - t0, &searched.times, back, end - t_back, end - t0, led));
    r
}

/// The request's `User-Agent` product, for the history.
fn user_agent<B>(req: &Request<B>) -> String {
    crate::history::source_of(req.headers().get(hyper::header::USER_AGENT).and_then(|v| v.to_str().ok()))
}

pub(crate) fn elapsed_ms(started: std::time::Instant) -> u32 {
    started.elapsed().as_millis().min(u128::from(u32::MAX)) as u32
}

/// Write a search let through to the history, where it is counted: its releases, or
/// its failure, and for one that found nothing the site's last answer, secrets left out.
/// `led`: whether this request's search asked the site (else it shared another's).
#[allow(clippy::too_many_arguments, reason = "the parts of the history entry, each the request's own")]
#[inline(never)]
pub(crate) fn remember_search(
    state: &State,
    ix: &Indexer,
    route: Route,
    source: String,
    started: std::time::Instant,
    query: Query,
    led: bool,
    searched: &Searched,
) {
    let upstream = if led { Upstream::Asked } else { Upstream::Shared };
    let result = searched.result.as_ref().map(|r| (r.len(), searched.answer.as_deref()));
    remember_query(state, ix, route, source, started, query, upstream, result);
}

/// [`remember_search`] for any query let through: its releases' count and the site's last
/// answer when there are none, or its failure.
#[allow(clippy::too_many_arguments, reason = "the parts of the history entry, each the request's own")]
#[inline(never)]
pub(crate) fn remember_query(
    state: &State,
    ix: &Indexer,
    route: Route,
    source: String,
    started: std::time::Instant,
    query: Query,
    upstream: Upstream,
    result: Result<(usize, Option<&crate::history::Glimpse>), &crate::indexer::Failure>,
) {
    let (successful, results, error, status, answer) = match result {
        Ok((n, glimpse)) => {
            // The excerpt without the indexer's secrets (a page may echo a passkey).
            let answer = glimpse.map(|g| {
                let text = g.text();
                let head = ix.redact(&text).into_owned().into_bytes();
                Box::new(crate::history::Glimpse {
                    status: g.status,
                    content_type: g.content_type.clone(),
                    bytes: g.bytes,
                    head,
                })
            });
            (true, Some(n.min(u32::MAX as usize) as u32), None, None, answer)
        }
        Err(f) => (false, None, Some(ix.redact(&f.message).into_owned()), f.status, None),
    };
    ix.remember(crate::history::Entry {
        at_ms: state.now_ms().0,
        indexer: ix.id,
        event: crate::history::event_of(&query),
        route,
        source,
        what: crate::history::What::Query(Box::new(query)),
        successful,
        results,
        elapsed_ms: elapsed_ms(started),
        upstream,
        error,
        status,
        answer,
    });
}

/// Indexer id 0, which no indexer has: what the apps' connection test asks for when Prowlarr (or
/// dredgr) tests an app (observed, `cargo xtask compare test`): fixed caps, and one
/// test release for every search mode, whatever the terms. Any other `t` is answered as for an
/// id no indexer has.
#[inline(never)]
fn test_answer(state: &State, p: &HashMap<String, String>) -> Answer {
    let mut body = String::new();
    match p.get("t").map(String::as_str) {
        None | Some("") => return error_doc(StatusCode::BAD_REQUEST, 200, "Missing parameter (t)"),
        Some("caps") => torznab::write_test_caps(&mut body),
        Some("search" | "tvsearch" | "movie" | "music" | "book") => {
            torznab::write_test_feed(&mut body, dredgr_engine::date::Timestamp(state.now()), &state.zone)
        }
        Some(_) => {
            return answer(
                StatusCode::NOT_FOUND,
                Some("application/json"),
                "{\"message\":\"Indexer with ID 0 does not exist\"}".to_string(),
            );
        }
    }
    answer(StatusCode::OK, Some(RSS), body)
}

/// The answer to a search that ran: its feed, or the error document for its failure. Kept out
/// of `handle`'s poll function (`inline(never)`): inlined there, the feed writer's frames land
/// below that large, sparsely used frame.
#[allow(clippy::too_many_arguments, reason = "the indexer's and the search's parts, lent apart")]
#[inline(never)]
fn feed_answer(
    state: &State,
    id: u32,
    ix: &Indexer,
    ready: &Ready,
    indexer: &torznab::FeedIndexer,
    link_base: &str,
    mut body: String,
    searched: &Searched,
) -> Answer {
    match &searched.result {
        Ok(releases) => {
            let mut links = crate::links::FeedLinks::new(
                &state.links,
                link_base,
                id,
                &ready.sitelink,
                ix.cfg.options.prefer_magnet_url,
            );
            torznab::write_feed(&mut body, indexer, releases, &mut |r, l| links.write(r, l), &state.zone);
            answer(StatusCode::OK, Some(RSS), body)
        }
        Err(f) => failure_answer(state, ix, f),
    }
}

/// The answer to a failed search or caps fetch: Prowlarr's back-off answer once the failure put
/// the indexer into back-off, else an error document.
fn failure_answer(state: &State, ix: &Indexer, f: &crate::indexer::Failure) -> Answer {
    let message = ix.redact(&f.message);
    if f.unsupported {
        return error_doc(StatusCode::OK, 900, &message);
    }
    crate::log!(Warn, "indexer {} ({}): search failed: {message} ({})", ix.id, ix.name, ix.redact(&ix.history()));
    match ix.disabled(state.now_ms()) {
        Some((left, until)) => disabled(state, left, until),
        None => error_doc(StatusCode::OK, 900, &message),
    }
}

/// A grab: the site's torrent or nzb file through dredgr, or a redirect to the magnet link or,
/// with the indexer's redirect on, to the site's link. The token is the authorisation
/// (`crate::links`). A link Prowlarr minted, which an app still holds after the switch, is
/// opened with Prowlarr's key when the request carries the API key (`keyed`), as Prowlarr's
/// route takes it. A failed grab is answered by [`grab_failed`]'s rule.
async fn download(
    state: &Arc<State>,
    id: u32,
    p: &HashMap<String, String>,
    keyed: bool,
    who: Grabber,
    started: std::time::Instant,
) -> Answer {
    let Some(ix) = state.indexer(id) else { return answer(StatusCode::NOT_FOUND, None, "") };
    let Some(link) = p
        .get("link")
        .and_then(|t| state.links.open(id, t).or_else(|| if keyed { prowlarrs_link(state, t) } else { None }))
    else {
        return answer(StatusCode::NOT_FOUND, None, "");
    };
    // Its own link (the token checked first), but the indexer is switched off: not even a
    // magnet is handed out (observed).
    if !ix.cfg.options.enable {
        return switched_off();
    }
    if let Some(refused) = ix.over_limit(Use::Grab, state.now()) {
        return over_limit(&refused);
    }
    let (mut answer, counted) = grab(state, &ix, link).await;
    // The file named for a browser that saves it (the GUI's Download): the release's title, as
    // Prowlarr names it (observed in every recorded grab); the apps name it themselves.
    let file = answer
        .headers()
        .get(CONTENT_TYPE)
        .is_some_and(|ct| ct == "application/x-bittorrent" || ct == "application/x-nzb");
    if file
        && let Some(v) = p
            .get("file")
            .filter(|f| !f.is_empty())
            .and_then(|f| disposition(f, if ix.is_usenet() { ".nzb" } else { ".torrent" }))
    {
        answer.headers_mut().insert(hyper::header::CONTENT_DISPOSITION, v);
    }
    // Every grab let through counts, of a file or a magnet, a failed one too (assumed), dated
    // when it ended; not one dredgr cannot run, nor one refused for the back-off. The history
    // has the same ones.
    if let Some(c) = counted {
        ix.count(Use::Grab, state.now());
        let (error, status) = c.failure.map_or((None, None), |(m, s)| (Some(m), s));
        let title = p.get("file").cloned().unwrap_or_default();
        crate::webhook::grabbed(
            state,
            crate::webhook::Grab {
                indexer: id,
                indexer_name: ix.name.clone(),
                indexer_tags: ix.cfg.tags.clone(),
                title: title.clone(),
                source: who.event_source,
                peer: who.peer,
            },
        );
        ix.remember(crate::history::Entry {
            at_ms: state.now_ms().0,
            indexer: id,
            event: crate::history::Event::Grab,
            route: Route::Feed,
            source: who.source,
            what: crate::history::What::Title(title),
            successful: error.is_none(),
            results: None,
            elapsed_ms: elapsed_ms(started),
            upstream: c.upstream,
            error,
            status,
            answer: None,
        });
    }
    answer
}

/// `attachment` with the file name `title` and `extension` (RFC 6266): `filename` as ASCII (any
/// other character `_`; quoted unless a token), `filename*` the whole name in UTF-8 (RFC 5987).
fn disposition(title: &str, extension: &str) -> Option<HeaderValue> {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let name = format!("{title}{extension}");
    let ascii: String = name.chars().map(|c| if c.is_ascii() && !c.is_ascii_control() { c } else { '_' }).collect();
    let token = ascii.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b));
    let mut v = String::with_capacity(name.len() * 2 + 40);
    v.push_str("attachment; filename=");
    if token {
        v.push_str(&ascii);
    } else {
        v.push('"');
        for c in ascii.chars() {
            if c == '"' || c == '\\' {
                v.push('\\');
            }
            v.push(c);
        }
        v.push('"');
    }
    v.push_str("; filename*=UTF-8''");
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&b) {
            v.push(b as char);
        } else {
            v.extend(['%', HEX[usize::from(b >> 4)] as char, HEX[usize::from(b & 15)] as char]);
        }
    }
    HeaderValue::from_str(&v).ok()
}

/// Who asked for a grab: the history's `source`, the webhook event's (Prowlarr's rule)
/// and the client's address.
struct Grabber {
    source: String,
    event_source: String,
    peer: Option<std::net::IpAddr>,
}

/// The site's link inside a link Prowlarr minted, if an import brought Prowlarr's key.
fn prowlarrs_link(state: &State, link: &str) -> Option<SiteLink> {
    state.system.prowlarr_links.read().expect("Prowlarr links lock").as_ref()?.open(link).map(SiteLink::Whole)
}

/// How a grab counts against the grab limit and what the history says of it: whether the site
/// was asked, and its failure (secrets left out) with the site's status.
struct GrabCount {
    upstream: Upstream,
    failure: Option<(String, Option<u16>)>,
}

const GRAB_OK: Option<GrabCount> = Some(GrabCount { upstream: Upstream::Asked, failure: None });
const GRAB_NOT_ASKED: Option<GrabCount> = Some(GrabCount { upstream: Upstream::NotAsked, failure: None });

/// The grab itself, and how it counts (`None`: not at all).
async fn grab(state: &Arc<State>, ix: &Indexer, link: SiteLink) -> (Answer, Option<GrabCount>) {
    if let SiteLink::Whole(magnet) = &link
        && magnet.starts_with("magnet:")
    {
        return (redirect(magnet), GRAB_NOT_ASKED);
    }
    let generic = ix.is_generic();
    let (link, ready) = if generic {
        (link.with_base(&ix.torznab_sitelink()), None)
    } else {
        match ix.ready().await {
            Ok(r) => (link.with_base(&r.sitelink), Some(r)),
            Err(e) => return (error_doc(StatusCode::INTERNAL_SERVER_ERROR, 900, &ix.redact(&e)), None),
        }
    };
    // Redirect on: the app is sent to the site's link, the site not asked; counted as a grab
    // (Prowlarr's).
    if generic && ix.redirects() {
        return (redirect(&link), GRAB_NOT_ASKED);
    }
    // A native Usenet tracker's nzb: the app is sent to the site's link as well (observed
    // NZBIndex `rows`, `grab-*`: Prowlarr's 301, the site not asked).
    if ix.cfg.native.is_some() && ix.is_usenet() {
        return (redirect(&link), GRAB_NOT_ASKED);
    }
    // In back-off the site is not asked: Prowlarr's 429 with the time left (observed, `cargo xt
    // compare grabfail`); not counted, as a search refused for it. A magnet or a redirect, which
    // ask nothing of the site, are handed out (assumed: not recorded).
    if let Some((left, until)) = ix.disabled(state.now_ms()) {
        return (disabled(state, left, until), None);
    }
    let deadline = Instant::now() + state.deadline.get();
    let got = match &ready {
        None => ix.grab_link(state, &link, ix.spacing(), deadline).await,
        Some(ready) => ix.grab(state, ready, &link, deadline).await,
    };
    let usenet = ix.is_usenet();
    let got = got.and_then(|g| match g {
        // A torrent indexer's file is checked as Prowlarr checks it: anything else
        // fails the grab here, where the app would only refuse the file and never learn that the
        // indexer fails.
        Grabbed::File(resp) if !usenet && !dredgr_engine::search::is_torrent(&resp.body) => Err(not_a_torrent(&resp)),
        g => Ok(g),
    });
    ix.record_grab(got.as_ref().map(|_| ()), state.now_ms());
    match got {
        Ok(Grabbed::File(resp)) => (
            answer(
                StatusCode::OK,
                Some(if usenet { "application/x-nzb" } else { "application/x-bittorrent" }),
                resp.body,
            ),
            GRAB_OK,
        ),
        Ok(Grabbed::Magnet(magnet)) => (redirect(&magnet), GRAB_OK),
        Err(f) => {
            let (answer, counted) = grab_failed(state, ix, &f);
            (
                answer,
                counted.then(|| GrabCount {
                    upstream: Upstream::Asked,
                    failure: Some((ix.redact(&f.message).into_owned(), f.status)),
                }),
            )
        }
    }
}

/// A file that is not a torrent, as a failure: what it is instead.
#[cold]
fn not_a_torrent(resp: &dredgr_engine::search::Response) -> crate::indexer::Failure {
    let ct = resp.header("content-type").unwrap_or("none");
    let what =
        if resp.body.is_empty() { "an empty answer".to_string() } else { format!("{} bytes of {ct}", resp.body.len()) };
    crate::indexer::Failure::new(format!("the site's answer is not a torrent file ({what}, HTTP {})", resp.status))
}

/// The answer to a failed grab (the apps' reaction to each answer: `cargo xt arr
/// grabfail`): a release gone at the site 404 (the apps drop the release and leave the indexer
/// alone; Prowlarr's 410 makes Sonarr back the indexer off, EXPLAINED `grab-gone-404`); the
/// site's 429 passed on with its `Retry-After` (else the back-off's time left); dredgr's own
/// queue not sending it 429 while in back-off, else 503; every other failure 500 with its reason
/// (Prowlarr's status: the apps back the indexer off for it, as they should). The code in the
/// error document is the status, as Prowlarr's.
#[cold]
#[inline(never)]
fn grab_failed(state: &State, ix: &Indexer, f: &crate::indexer::Failure) -> (Answer, bool) {
    let message = ix.redact(&f.message);
    if f.unsupported {
        return (error_doc(StatusCode::NOT_IMPLEMENTED, 900, &message), false);
    }
    crate::log!(Warn, "indexer {} ({}): grab failed: {message}", ix.id, ix.name);
    if f.local {
        return match ix.disabled(state.now_ms()) {
            Some((left, until)) => (disabled(state, left, until), false),
            None => (error_doc(StatusCode::SERVICE_UNAVAILABLE, 503, &format!("grab not sent: {message}")), false),
        };
    }
    if crate::indexer::gone(f) {
        return (error_doc(StatusCode::NOT_FOUND, 404, &format!("Release no longer available: {message}")), true);
    }
    if let Some(retry) = f.upstream_429 {
        let left = retry.or_else(|| ix.disabled(state.now_ms()).map(|(left, _)| left)).unwrap_or(1);
        let mut r = error_doc(StatusCode::TOO_MANY_REQUESTS, 429, &format!("grab failed: {message}"));
        r.headers_mut().insert(RETRY_AFTER, HeaderValue::from(left.max(1)));
        return (r, true);
    }
    (error_doc(StatusCode::INTERNAL_SERVER_ERROR, 500, &format!("grab failed: {message}")), true)
}

/// The app is sent on to a link (a magnet, or the site's own with redirect on): 301, the link in
/// `Location`, no body (Prowlarr's answer). Bytes a header cannot carry as text (spaces,
/// control characters, anything past ASCII) are percent-encoded, so the header is always there.
fn redirect(link: &str) -> Answer {
    let mut r = answer(StatusCode::MOVED_PERMANENTLY, None, "");
    r.headers_mut().insert(LOCATION, location(link));
    r
}

/// `link` as a `Location` value: visible ASCII kept, every other byte as `%XX`.
fn location(link: &str) -> HeaderValue {
    if let Ok(v) = HeaderValue::from_str(link)
        && link.bytes().all(|b| b.is_ascii_graphic())
    {
        return v;
    }
    let mut out = String::with_capacity(link.len() + 16);
    for b in link.bytes() {
        if b.is_ascii_graphic() {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    HeaderValue::from_str(&out).expect("visible ASCII is a header value")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grab as the route runs it, asked without a `User-Agent`; keyed when `apikey` is the
    /// service's.
    async fn download(state: &Arc<State>, id: u32, p: &HashMap<String, String>) -> Answer {
        let keyed = p.get("apikey").is_some_and(|k| *k == state.api_key);
        super::download(
            state,
            id,
            p,
            keyed,
            super::Grabber { source: String::new(), event_source: String::new(), peer: None },
            std::time::Instant::now(),
        )
        .await
    }
    use crate::indexer::unix_now;

    /// A grab is boxed in [`handle_from`]: its future (a whole exchange with the site) would
    /// otherwise be part of every request's, which hyper keeps for each one; no future holding
    /// it can be smaller than it.
    #[test]
    fn a_grab_stays_out_of_a_requests_future() {
        let state = state_of(Indexer::new(crate::config::IndexerConfig {
            id: 1,
            name: "x".into(),
            definition: None,
            torznab: None,
            native: None,
            newznab: None,
            base_url: "http://127.0.0.1:9/".into(),
            settings: Vec::new(),
            request_timeout_s: None,
            tags: Vec::new(),
            sync_profile: 1,
            options: Default::default(),
            source: Default::default(),
        }));
        let req = Request::builder().uri("/1/download").body(http_body_util::Empty::<Bytes>::new()).expect("request");
        let request = std::mem::size_of_val(&handle_from(state.clone(), req, None));
        let who = Grabber { source: String::new(), event_source: String::new(), peer: None };
        let p = HashMap::new();
        let grab = std::mem::size_of_val(&super::download(&state, 1, &p, true, who, std::time::Instant::now()));
        assert!(request < grab, "a request's future ({request} bytes) holds a grab's ({grab} bytes)");
    }

    /// Searches share a run when they differ only in `limit` and `offset`; any other
    /// field, the kind included, keeps them apart.
    #[test]
    fn flight_key_ignores_only_limit_and_offset() {
        let p = params(Some("t=search&q=Some+Show&cat=5000,5040&season=1&ep=2"));
        let a = query_from(&p, SearchType::Tv);
        let paged = Query { limit: Some(50), offset: Some(100), ..a.clone() };
        assert_eq!(flight_key(&a), flight_key(&paged));
        for other in [
            Query { q: Some("Some Show 2".into()), ..a.clone() },
            Query { kind: SearchType::Search, ..a.clone() },
            Query { categories: vec![5000], ..a.clone() },
            Query { ep: None, ..a.clone() },
            Query { imdbid: Some("tt0000001".into()), ..a.clone() },
        ] {
            assert_ne!(flight_key(&a), flight_key(&other), "{other:?}");
        }
    }

    /// A basic search has the term and the categories only (`search-imdb`).
    #[test]
    fn a_basic_search_drops_what_it_does_not_take() {
        let p = params(Some("t=search&q=Some+Show&cat=5000&season=1&ep=2&imdbid=tt0111161&artist=A&year=2019&limit=5"));
        let q = query_from(&p, SearchType::Search);
        assert_eq!((q.q.as_deref(), q.categories.as_slice(), q.limit), (Some("Some Show"), &[5000][..], Some(5)));
        assert_eq!((q.season, q.ep, q.imdbid, q.artist, q.year), (None, None, None, None, None));
        assert_eq!(query_from(&p, SearchType::Tv).imdbid.as_deref(), Some("tt0111161"));
    }

    fn refusal(query: &str) -> Option<(StatusCode, String)> {
        let r = refused_numbers(&params(Some(query)))?;
        Some((r.status(), body_text(r)))
    }

    fn body_text(r: Answer) -> String {
        use http_body_util::BodyExt as _;
        let rt = tokio::runtime::Builder::new_current_thread().build().expect("runtime");
        let bytes = rt.block_on(async { r.into_body().collect().await.expect("body").to_bytes() });
        String::from_utf8(bytes.to_vec()).expect("UTF-8")
    }

    #[test]
    fn a_season_or_id_that_is_not_a_number_is_refused_as_prowlarr_does() {
        let (status, body) = refusal("t=tvsearch&season=one&tvdbid=x1&tmdbid=12").expect("refused");
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let v: serde_json::Value = serde_json::from_str(&body).expect("JSON");
        assert_eq!(v["title"], "One or more validation errors occurred.");
        assert_eq!(v["status"], 400);
        assert_eq!(
            v["errors"],
            serde_json::json!({"season": ["The value 'one' is not valid for season."], "tvdbid": ["The value 'x1' is not valid for tvdbid."]})
        );
        assert!(
            v["traceId"].as_str().is_some_and(|t| t.len() == 55 && t.starts_with("00-") && t.ends_with("-00")),
            "{body}"
        );
        let (_, other) = refusal("t=movie&tmdbid=12x").expect("refused");
        assert_ne!(serde_json::from_str::<serde_json::Value>(&other).expect("JSON")["traceId"], v["traceId"]);
    }

    #[test]
    fn numbers_empty_values_and_other_parameters_are_not_refused() {
        for q in [
            "t=tvsearch&season=2&tvdbid=71663&tmdbid=278",
            "t=tvsearch&season=&tvdbid=",
            "t=tvsearch&season=-1",
            "t=movie&imdbid=abc&year=abc&ep=x",
            "t=tvsearch&tvdbid=99999999999",
        ] {
            assert_eq!(refusal(q).is_some(), q.ends_with("99999999999"), "{q}");
        }
    }

    #[test]
    fn an_imdb_id_reads_with_or_without_its_tt() {
        for ok in ["tt0111161", "0111161", "111161", "tt0000000"] {
            assert!(imdb_id_reads(ok), "{ok}");
        }
        for bad in ["abc", "ttabc", "tt", "tt-1", "12x", "tt11111111111", "t0111161"] {
            assert!(!imdb_id_reads(bad), "{bad}");
        }
    }

    /// The port dredgr listens on is its own (on Windows SO_REUSEADDR would let another socket
    /// bind it too), and free again for the next start once the listener is dropped, also
    /// with a connection it accepted still open.
    #[tokio::test]
    async fn the_port_is_dredgrs_alone_and_free_after() {
        let listener = super::listen("127.0.0.1:0".parse().expect("addr")).expect("listen");
        let addr = listener.local_addr().expect("addr");
        assert!(super::listen(addr).is_err(), "a second listener on {addr}");
        let client = tokio::net::TcpStream::connect(addr).await.expect("connect");
        let (accepted, _) = listener.accept().await.expect("accept");
        drop((listener, accepted));
        drop(client);
        super::listen(addr).expect("the port again after the listener and its connection closed");
    }

    /// 300 clients connect at once while the server accepts nothing: every handshake completes
    /// at once. With tokio's default backlog (128) the surplus waited 1 s for a SYN retransmit.
    #[tokio::test]
    async fn a_burst_of_connections_fits_the_accept_queue() {
        let listener = super::listen("127.0.0.1:0".parse().expect("addr")).expect("listen");
        let addr = listener.local_addr().expect("addr");
        #[cfg(not(target_vendor = "apple"))]
        let somaxconn: usize = std::fs::read_to_string("/proc/sys/net/core/somaxconn")
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(4096);
        // macOS's cap (128 by default), which `listen` takes silently.
        #[cfg(target_vendor = "apple")]
        let somaxconn: usize = {
            let (mut v, mut len) = (0 as libc::c_int, std::mem::size_of::<libc::c_int>());
            // SAFETY: `v` and `len` live across the call, which writes at most `len` bytes to `v`.
            let rc = unsafe {
                libc::sysctlbyname(
                    c"kern.ipc.somaxconn".as_ptr(),
                    (&raw mut v).cast(),
                    &mut len,
                    std::ptr::null_mut(),
                    0,
                )
            };
            if rc == 0 { usize::try_from(v).unwrap_or(128) } else { 128 }
        };
        let n = 300.min(somaxconn);
        let clients = tokio::task::spawn_blocking(move || {
            let threads: Vec<_> = (0..n)
                .map(|_| {
                    std::thread::spawn(move || std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(500)))
                })
                .collect();
            threads.into_iter().map(|t| t.join().expect("thread")).collect::<Vec<_>>()
        })
        .await
        .expect("clients");
        let failed = clients.iter().filter(|c| c.is_err()).count();
        assert_eq!(failed, 0, "{failed} of {n} connections did not complete within 500 ms");
        drop(listener);
    }

    /// The deadline changed while the service runs: the next feed request to a
    /// hung site is answered at the new one, not the one the service started with.
    #[tokio::test]
    async fn a_deadline_changed_live_cuts_the_next_request() {
        let hung = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let state = one_indexer(format!("http://{}/", hung.local_addr().expect("addr")), Duration::from_secs(60));
        state.indexer(1).expect("indexer").ready().await.expect("definition");
        state.deadline.set(Duration::from_millis(400));
        let started = std::time::Instant::now();
        let req = Request::builder()
            .uri("/api/v1/indexer/1/newznab?t=search&q=x&apikey=k")
            .body(http_body_util::Full::new(Bytes::new()))
            .expect("request");
        let answer = super::handle(Arc::clone(&state), req).await;
        let took = started.elapsed();
        assert!(took >= Duration::from_millis(350) && took < Duration::from_secs(5), "answered after {took:?}");
        assert_ne!(answer.status(), StatusCode::OK, "a hung site is a failure");
        drop(hung);
    }

    /// An indexer's own request timeout (Prowlarr's `queryTimeout`) cuts a search to a hung
    /// site at that time, well before the deadline and the stall limit (30 s).
    #[tokio::test]
    async fn an_indexers_request_timeout_cuts_a_hung_site() {
        let hung = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let state =
            timed_indexer(format!("http://{}/", hung.local_addr().expect("addr")), Duration::from_secs(60), Some(1));
        state.indexer(1).expect("indexer").ready().await.expect("definition");
        let started = std::time::Instant::now();
        let req = Request::builder()
            .uri("/api/v1/indexer/1/newznab?t=search&q=x&apikey=k")
            .body(http_body_util::Full::new(Bytes::new()))
            .expect("request");
        let answer = super::handle(Arc::clone(&state), req).await;
        let took = started.elapsed();
        assert!(took >= Duration::from_millis(950) && took < Duration::from_secs(5), "answered after {took:?}");
        assert_ne!(answer.status(), StatusCode::OK, "a hung site is a failure");
        let why =
            state.indexer(1).expect("indexer").status(crate::indexer::UnixMs::now()).last_failure.map(|(_, why)| why);
        assert_eq!(
            why.as_deref(),
            Some("the site did not answer within this indexer's limit of 1 s"),
            "the fixed limit, not the deadline or a learned one"
        );
        drop(hung);
    }

    /// A client connection that stays quiet is closed after the limit: one that never
    /// sends, one whose request head never ends, and one kept alive after its answer. A request
    /// that takes longer than the limit to answer (a hung site, cut by the deadline) is answered:
    /// the limit runs only while the connection waits for a head.
    #[tokio::test]
    async fn quiet_client_connections_are_closed_and_slow_answers_are_not() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        const LIMIT: Duration = Duration::from_millis(300);
        // A site that accepts nothing: its connections complete in the backlog, no answer comes.
        let hung = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let state = one_indexer(format!("http://{}/", hung.local_addr().expect("addr")), Duration::from_millis(900));
        let listener = super::listen("127.0.0.1:0".parse().expect("addr")).expect("listen");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.expect("accept");
                tokio::spawn(super::serve_connection(Arc::clone(&state), stream, LIMIT));
            }
        });
        /// Reads until the server closes the connection; what it sent and when it closed.
        async fn until_closed(mut s: tokio::net::TcpStream, from: Instant) -> (String, Duration) {
            let mut got = Vec::new();
            let read = tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut got)).await;
            assert!(read.is_ok(), "still open after 5 s: {}", String::from_utf8_lossy(&got));
            (String::from_utf8_lossy(&got).into_owned(), from.elapsed())
        }
        let connect = || tokio::net::TcpStream::connect(addr);
        let silent = connect().await.expect("connect");
        let mut partial = connect().await.expect("connect");
        partial.write_all(b"GET /ping HTTP/1.1\r\nHo").await.expect("write");
        let mut idle = connect().await.expect("connect");
        idle.write_all(b"GET /ping HTTP/1.1\r\nHost: x\r\n\r\n").await.expect("write");
        let mut slow = connect().await.expect("connect");
        slow.write_all(b"GET /api/v1/indexer/1/newznab?t=search&q=x&apikey=k HTTP/1.1\r\nHost: x\r\n\r\n")
            .await
            .expect("write");
        let from = Instant::now();
        let (silent, partial, idle, slow) = tokio::join!(
            until_closed(silent, from),
            until_closed(partial, from),
            until_closed(idle, from),
            until_closed(slow, from)
        );
        for (what, after) in [("silent", silent.1), ("partial head", partial.1), ("kept alive", idle.1)] {
            assert!(after >= LIMIT - Duration::from_millis(50) && after < LIMIT * 3, "{what}: closed after {after:?}");
        }
        assert!(idle.0.starts_with("HTTP/1.1 200"), "{}", idle.0);
        assert!(slow.1 >= Duration::from_millis(850), "the slow request ended after {:?}: {}", slow.1, slow.0);
        assert!(slow.0.starts_with("HTTP/1.1 "), "the slow request was cut without an answer");
        drop(hung);
    }

    /// A grab goes to the indexer's base URL of the moment when its link was minted under the
    /// base: here the address changed from `old.invalid` to a local site after the feed
    /// was written. Magnets still redirect; a token of another indexer and a link Prowlarr minted
    /// are refused.
    #[tokio::test]
    async fn a_grab_follows_a_changed_base_url() {
        use http_body_util::BodyExt as _;
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let new_base = format!("http://{}/moved/", listener.local_addr().expect("addr"));
        let (tx, rx) = tokio::sync::oneshot::channel::<String>();
        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.expect("accept");
            let mut head = Vec::new();
            let mut chunk = [0u8; 1024];
            while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = s.read(&mut chunk).await.expect("read");
                assert!(n > 0, "request");
                head.extend_from_slice(&chunk[..n]);
            }
            let line = String::from_utf8_lossy(&head).lines().next().unwrap_or("").to_string();
            tx.send(line).expect("send");
            s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 21\r\n\r\nd4:infod6:lengthi1eee").await.expect("write");
            std::future::pending::<()>().await;
        });
        let definition =
            std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs/dredgrbenchhtml.yml"));
        let cfg = crate::config::IndexerConfig {
            id: 3,
            name: "x".into(),
            definition: Some(definition),
            torznab: None,
            native: None,
            newznab: None,
            base_url: new_base,
            settings: Vec::new(),
            request_timeout_s: None,
            tags: Vec::new(),
            sync_profile: 1,
            options: Default::default(),
            source: Default::default(),
        };
        let key = LinkKey::from_bytes([7; crate::links::KEY_LEN]);
        let state = Arc::new(State {
            api_key: "k".into(),
            url_base: String::new(),
            deadline: Duration::from_secs(10).into(),
            config: Current::new(Snapshot { indexers: HashMap::from([(3, Arc::new(Indexer::new(cfg)))]) }),
            hosts: HostQueue::default(),
            zone: LocalZone::utc(),
            links: key.clone(),
            system: Default::default(),
        });
        let grab = |token: String| {
            let state = Arc::clone(&state);
            async move { download(&state, 3, &HashMap::from([("link".to_string(), token)])).await }
        };

        let old = "http://old.invalid/";
        let r = grab(key.seal(3, old, "http://old.invalid/download.php?id=5")).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(rx.await.expect("request line"), "GET /moved/download.php?id=5 HTTP/1.1");
        assert_eq!(r.into_body().collect().await.expect("body").to_bytes(), "d4:infod6:lengthi1eee");

        let magnet = "magnet:?xt=urn:btih:a&dn=b";
        let r = grab(key.seal(3, old, magnet)).await;
        assert_eq!(r.status(), StatusCode::MOVED_PERMANENTLY);
        assert_eq!(r.headers()[LOCATION], magnet);

        let r = grab(key.seal(4, old, "http://old.invalid/download.php?id=5")).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "a token of another indexer");

        // A link Prowlarr minted, as the apps still hold it after the switch, in a dredgr that
        // holds no Prowlarr key: 404 without a request to the site, on which the apps drop the
        // release and count no failure against the indexer.
        let prowlarrs = HashMap::from([
            ("apikey".to_string(), "prowlarrs-own-key".to_string()),
            ("link".to_string(), "ek1QWUNVZTduSkZHalVLRzJCSkZQNUVkS01yYmRVS0VXM3NrN2RnTlBtTk5TMVJlbkowWHg4TFZjMFlGa0ZkSTZYYlZZOXNDQ3RaZXcrK1ZJeGxmZ3AwcEMrOWppcnhYNGNaU2ZuM1pjdFk9".to_string()),
            ("file".to_string(), "Mock.Release.0003.S01E05.1080p.WEB-DL.x264-FRESH".to_string()),
        ]);
        let r = download(&state, 3, &prowlarrs).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "a link Prowlarr minted");
    }

    /// A link Prowlarr minted, which an app still holds after the switch: once an
    /// import brought Prowlarr's key, and with the API key in the request as Prowlarr's route
    /// takes it, it is served as dredgr's own link to the same site link (the site's file, a
    /// magnet's redirect); before that, without the API key or with another, or minted with
    /// another key: 404, the site not asked.
    #[tokio::test]
    async fn a_link_prowlarr_minted_is_served_with_its_key() {
        use crate::links::ProwlarrLinks;
        use http_body_util::BodyExt as _;
        const KEY: &str = "0123456789abcdef0123456789abcdef";
        let (base, count) = fixed_site(b"HTTP/1.1 200 OK\r\ncontent-type: application/x-bittorrent\r\ncontent-length: 21\r\n\r\nd4:infod6:lengthi1eee").await;
        let state = one_indexer(base.clone(), Duration::from_secs(5));
        let prowlarr = ProwlarrLinks::new(KEY).expect("key");
        let link = prowlarr.seal([3; 16], &format!("{base}download.php?id=5"));
        let ask = |apikey: Option<&str>, link: &str| {
            let mut p = HashMap::from([
                ("link".to_string(), link.to_string()),
                ("file".to_string(), "Some.Release.1080p".to_string()),
            ]);
            if let Some(k) = apikey {
                p.insert("apikey".into(), k.into());
            }
            p
        };
        assert_eq!(
            download(&state, 1, &ask(Some("k"), &link)).await.status(),
            StatusCode::NOT_FOUND,
            "no key imported"
        );
        *state.system.prowlarr_links.write().expect("lock") = ProwlarrLinks::new(KEY);
        assert_eq!(download(&state, 1, &ask(None, &link)).await.status(), StatusCode::NOT_FOUND, "without the API key");
        assert_eq!(
            download(&state, 1, &ask(Some("other"), &link)).await.status(),
            StatusCode::NOT_FOUND,
            "another API key"
        );
        let another = ProwlarrLinks::new("1123456789abcdef0123456789abcdef")
            .expect("key")
            .seal([3; 16], &format!("{base}download.php?id=5"));
        assert_eq!(
            download(&state, 1, &ask(Some("k"), &another)).await.status(),
            StatusCode::NOT_FOUND,
            "another key's link"
        );
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 0, "the site not asked");

        let r = download(&state, 1, &ask(Some("k"), &link)).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(r.into_body().collect().await.expect("body").to_bytes(), "d4:infod6:lengthi1eee");
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
        let magnet = "magnet:?xt=urn:btih:a&dn=b";
        let r = download(&state, 1, &ask(Some("k"), &prowlarr.seal([9; 16], magnet))).await;
        assert_eq!(
            (r.status(), r.headers().get(LOCATION).map(|v| v.to_str().expect("text").to_string())),
            (StatusCode::MOVED_PERMANENTLY, Some(magnet.to_string()))
        );
        let own = state.links.seal(1, &base, "magnet:?xt=urn:btih:c");
        assert_eq!(
            download(&state, 1, &ask(None, &own)).await.status(),
            StatusCode::MOVED_PERMANENTLY,
            "dredgr's own tokens still need no API key"
        );
    }

    /// A local site answering every request with `answer` on kept-alive connections; counts
    /// the requests.
    async fn fixed_site(answer: &'static [u8]) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let base = format!("http://{}/", listener.local_addr().expect("addr"));
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = Arc::clone(&count);
        tokio::spawn(async move {
            loop {
                let (mut s, _) = listener.accept().await.expect("accept");
                let counted = Arc::clone(&counted);
                tokio::spawn(async move {
                    let mut head = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        while let Some(end) = head.windows(4).position(|w| w == b"\r\n\r\n") {
                            head.drain(..end + 4);
                            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            if s.write_all(answer).await.is_err() {
                                return;
                            }
                        }
                        match s.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => head.extend_from_slice(&chunk[..n]),
                        }
                    }
                });
            }
        });
        (base, count)
    }

    fn one_indexer(base: String, deadline: Duration) -> Arc<State> {
        timed_indexer(base, deadline, None)
    }

    /// [`one_indexer`] with a fixed request timeout of `timeout_s` seconds.
    fn timed_indexer(base: String, deadline: Duration, timeout_s: Option<u64>) -> Arc<State> {
        let definition =
            std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs/dredgrbenchhtml.yml"));
        let cfg = crate::config::IndexerConfig {
            id: 1,
            name: "x".into(),
            definition: Some(definition),
            torznab: None,
            native: None,
            newznab: None,
            base_url: base,
            settings: Vec::new(),
            request_timeout_s: timeout_s,
            tags: Vec::new(),
            sync_profile: 1,
            options: Default::default(),
            source: Default::default(),
        };
        Arc::new(State {
            api_key: "k".into(),
            url_base: String::new(),
            deadline: deadline.into(),
            config: Current::new(Snapshot { indexers: HashMap::from([(1, Arc::new(Indexer::new(cfg)))]) }),
            hosts: HostQueue::default(),
            zone: LocalZone::utc(),
            links: LinkKey::from_bytes([7; crate::links::KEY_LEN]),
            system: Default::default(),
        })
    }

    /// Secrets never reach a log line or an error answer: a definition's text and
    /// password settings (every setting but a checkbox's or a select's), as written and URL-encoded, and a Generic Torznab site's API key are
    /// replaced; select and checkbox values, short values and the rest of the message are not.
    #[tokio::test]
    async fn failures_answer_without_secrets() {
        use http_body_util::BodyExt as _;
        let dir = std::env::temp_dir().join(format!("dredgr-redact-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let def = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs/dredgrbenchhtml.yml"))
            .expect("definition");
        let settings = "settings:\n  - {name: username, type: text, label: User}\n  - {name: password, type: password, label: Password}\n  - {name: passkey, type: text, label: Passkey}\n  - {name: pin, type: text, label: PIN}\n  - {name: sort, type: select, label: Sort, default: seeders, options: {seeders: Seeders, size: Size}}\n  - {name: freeleech, type: checkbox, label: Freeleech, default: false}\n";
        let path = dir.join("redact.yml");
        std::fs::write(&path, def.replace("settings: []\n", settings)).expect("write");
        let set = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let cfg = crate::config::IndexerConfig {
            id: 1,
            name: "x".into(),
            definition: Some(path),
            torznab: None,
            native: None,
            newznab: None,
            base_url: "http://127.0.0.1:9/".into(),
            settings: set(&[
                ("username", "alice.b"),
                ("password", "s3cr3t pw&x"),
                ("passkey", "0123abcd"),
                ("pin", "42"),
                ("sort", "seeders"),
                ("freeleech", "true"),
            ]),
            request_timeout_s: None,
            tags: Vec::new(),
            sync_profile: 1,
            options: Default::default(),
            source: Default::default(),
        };
        let ix = Indexer::new(cfg);
        let ready = ix.ready().await.expect("compiles");
        for v in ["alice.b", "s3cr3t pw&x", "0123abcd"] {
            assert!(ready.secrets.iter().any(|s| s == v), "{v} is a secret");
        }
        assert!(
            !ready.secrets.iter().any(|s| ["seeders", "true", "42"].contains(&s.as_str())),
            "select, checkbox and short values are not"
        );
        let state = one_indexer("http://127.0.0.1:9/".into(), Duration::from_secs(1));
        let message = "redirects: to http://site/dl.php?passkey=0123abcd&pw=s3cr3t%20pw%26x for alice.b (s3cr3t pw&x), sort seeders, true, pin 42";
        let f = crate::indexer::Failure {
            message: message.into(),
            upstream_429: None,
            unsupported: false,
            local: false,
            status: None,
            no_backoff: false,
            login_rejected: false,
        };
        let body = String::from_utf8(
            failure_answer(&state, &ix, &f).into_body().collect().await.expect("body").to_bytes().to_vec(),
        )
        .expect("utf-8");
        for secret in ["0123abcd", "s3cr3t", "alice.b", "%20pw%26x"] {
            assert!(!body.contains(secret), "{secret} in {body}");
        }
        assert!(body.contains("passkey=&lt;redacted&gt;&amp;pw=&lt;redacted&gt; for &lt;redacted&gt; (&lt;redacted&gt;), sort seeders, true, pin 42"), "{body}");

        let tz = crate::config::TorznabConfig {
            api_path: "/api".into(),
            api_key: Some("k/y+1".into()),
            additional_parameters: None,
        };
        let ix = Indexer::new(crate::config::IndexerConfig {
            id: 2,
            name: "tz".into(),
            definition: None,
            torznab: Some(tz),
            native: None,
            newznab: None,
            base_url: "http://127.0.0.1:9/".into(),
            settings: Vec::new(),
            request_timeout_s: None,
            tags: Vec::new(),
            sync_profile: 1,
            options: Default::default(),
            source: Default::default(),
        });
        assert_eq!(
            ix.redact("GET /api?t=caps&apikey=k%2Fy%2B1 (k/y+1)"),
            "GET /api?t=caps&apikey=<redacted> (<redacted>)"
        );
        assert!(matches!(ix.redact("nothing here"), std::borrow::Cow::Borrowed(_)));

        let bare = dir.join("bare.yml");
        std::fs::write(&bare, def.replace("settings: []\n", "")).expect("write");
        let cfg = crate::config::IndexerConfig {
            id: 3,
            name: "bare".into(),
            definition: Some(bare),
            torznab: None,
            native: None,
            newznab: None,
            base_url: "http://127.0.0.1:9/".into(),
            settings: set(&[("username", "bob.c"), ("password", "hunter22"), ("other", "x-other-1")]),
            request_timeout_s: None,
            tags: Vec::new(),
            sync_profile: 1,
            options: Default::default(),
            source: Default::default(),
        };
        let ix = Indexer::new(cfg);
        ix.ready().await.expect("compiles");
        assert_eq!(ix.redact("bob.c hunter22 x-other-1"), "<redacted> <redacted> <redacted>");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An indexer from the config file that leaves unset a select whose default is not one of
    /// its options (upstream: korsar's `sort: t`, rousi-pro's `type: DESC`) cannot run: every
    /// search and caps request answers the reason, the site is asked nothing, and no back-off is
    /// held against it (the API refuses such an indexer). Chosen, it searches.
    #[tokio::test]
    async fn an_unchosen_select_fails_the_indexer_unsent() {
        let (base, count) =
            fixed_site(b"HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: 13\r\n\r\n<html></html>").await;
        let dir = std::env::temp_dir().join(format!("dredgr-unchosen-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let def = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs/dredgrbenchhtml.yml"))
            .expect("definition");
        let settings = "settings:\n  - {name: sort, type: select, label: Sort, default: t, options: {time: Time, size: Size}}\n  - {name: cats, type: multi-select, label: Cats, defaults: [a], options: {a: A, b: B}}\n";
        let path = dir.join("unchosen.yml");
        std::fs::write(&path, def.replace("settings: []\n", settings)).expect("write");
        let state_with = |settings: &[(&str, &str)]| {
            let settings = settings.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            state_of(Indexer::new(crate::config::IndexerConfig {
                id: 1,
                name: "x".into(),
                definition: Some(path.clone()),
                torznab: None,
                native: None,
                newznab: None,
                base_url: base.clone(),
                settings,
                request_timeout_s: None,
                tags: Vec::new(),
                sync_profile: 1,
                options: Default::default(),
                source: Default::default(),
            }))
        };
        let state = state_with(&[]);
        let why = "setting \"sort\" must be set: the definition's default \"t\" is not one of its options (\"time\", \"size\")";
        for uri in ["/1/api?t=search&q=x&apikey=k", "/1/api?t=search&apikey=k", "/1/api?t=caps&apikey=k"] {
            let (status, body) = get(&state, uri).await;
            assert_eq!(status, StatusCode::OK, "{uri}");
            assert!(body.contains("code=\"900\"") && body.contains(&why.replace('"', "&quot;")), "{uri}: {body}");
        }
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 0, "requests that reached the site");
        assert!(state.indexer(1).expect("indexer").disabled(crate::indexer::UnixMs::now()).is_none(), "no back-off");
        std::fs::write(
            &path,
            def.replace(
                "settings: []\n",
                &settings.replace("default: t,", "default: time,").replace("defaults: [a]", "defaults: [a, c]"),
            ),
        )
        .expect("write");
        let (_, body) = get(&state_with(&[]), "/1/api?t=search&q=x&apikey=k").await;
        let why =
            "setting \"cats\" must be set: the definition's default \"a,c\" is not one of its options (\"a\", \"b\")";
        assert!(
            body.contains(&why.replace('"', "&quot;")),
            "a multi-select's defaults that are not all options must be chosen too: {body}"
        );
        std::fs::write(&path, def.replace("settings: []\n", settings)).expect("write");
        let (status, body) = get(&state_with(&[("sort", "size")]), "/1/api?t=search&q=x&apikey=k").await;
        assert_eq!(
            status,
            StatusCode::OK,
            "any value given counts as chosen (the API checks values; a refresh may change options)"
        );
        assert!(!body.contains("error"), "{body}");
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1, "the chosen indexer searched");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A 200 page without rows whose `search.error` check matches is the indexer's
    /// failure: the apps get the back-off answer as for any failure, the indexer's status and
    /// the log carry the site's words, and the next search is refused unsent; Prowlarr answers
    /// such a page with an empty feed.
    #[tokio::test]
    async fn a_page_that_says_the_search_failed_fails_it_and_backs_off() {
        let (base, count) = fixed_site(b"HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: 65\r\n\r\n<html><body><div class=\"error\">Search is down</div></body></html>").await;
        let dir = std::env::temp_dir().join(format!("dredgr-sitesays-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let def = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs/dredgrbenchhtml.yml"))
            .expect("definition");
        assert_eq!(def.matches("\n  rows:\n").count(), 1);
        let path = dir.join("sitesays.yml");
        std::fs::write(&path, def.replace("\n  rows:\n", "\n  error:\n    - selector: div.error\n  rows:\n"))
            .expect("write");
        let state = state_of(Indexer::new(crate::config::IndexerConfig {
            id: 1,
            name: "x".into(),
            definition: Some(path),
            torznab: None,
            native: None,
            newznab: None,
            base_url: base,
            settings: Vec::new(),
            request_timeout_s: None,
            tags: Vec::new(),
            sync_profile: 1,
            options: Default::default(),
            source: Default::default(),
        }));
        let (status, body) = get(&state, "/1/api?t=search&q=x&apikey=k").await;
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1, "requests that reached the site");
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
        assert!(body.contains("disabled till"), "{body}");
        let ix = state.indexer(1).expect("indexer");
        assert!(ix.disabled(crate::indexer::UnixMs::now()).is_some(), "backed off");
        assert!(
            ix.status(crate::indexer::UnixMs::now())
                .last_failure
                .is_some_and(|(_, why)| why == "the site says: Search is down")
        );
        let (status, _) = get(&state, "/1/api?t=search&q=y&apikey=k").await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "refused in back-off");
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1, "not sent");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A page with a row that cannot be read (its date) among readable ones answers
    /// the readable ones, as a success: no back-off, no failure recorded (Prowlarr fails the
    /// whole search). A page of only such rows fails as before.
    #[tokio::test]
    async fn a_row_that_cannot_be_read_is_left_out_and_the_search_succeeds() {
        let row = |id: u32, date: &str| {
            format!(
                "<tr class=\"torrent\"><td><a href=\"browse.php?cat=1\">M</a></td><td><a href=\"details.php?id={id}\" title=\"Release {id}\">R</a></td><td><a href=\"download.php?id={id}\">d</a></td><td class=\"files\">1</td><td class=\"added\"><span title=\"{date}\">x</span></td><td class=\"size\">1 GB</td><td class=\"snatched\">1</td><td class=\"seeders\">2</td><td class=\"leechers\">3</td></tr>"
            )
        };
        let site = |rows: String| -> &'static [u8] {
            let body = format!("<html><body><table id=\"torrents\"><tbody>{rows}</tbody></table></body></html>");
            Box::leak(
                format!("HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\n\r\n{body}", body.len())
                    .into_bytes()
                    .into_boxed_slice(),
            )
        };
        let def =
            Some(std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs/dredgrbenchhtml.yml")));
        let indexer = |base: String| {
            Indexer::new(crate::config::IndexerConfig {
                id: 1,
                name: "x".into(),
                definition: def.clone(),
                torznab: None,
                native: None,
                newznab: None,
                base_url: base,
                settings: Vec::new(),
                request_timeout_s: None,
                tags: Vec::new(),
                sync_profile: 1,
                options: Default::default(),
                source: Default::default(),
            })
        };

        let (base, count) = fixed_site(site(format!(
            "{}{}{}",
            row(1, "2024-11-05 10:00:00"),
            row(2, "last tuesday"),
            row(3, "2024-11-04 10:00:00")
        )))
        .await;
        let state = state_of(indexer(base));
        let (status, body) = get(&state, "/1/api?t=search&q=x&apikey=k").await;
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body.matches("<item>").count(), 2, "{body}");
        assert!(body.contains("Release 1") && body.contains("Release 3") && !body.contains("Release 2"), "{body}");
        let ix = state.indexer(1).expect("indexer");
        assert!(ix.disabled(crate::indexer::UnixMs::now()).is_none(), "no back-off");
        assert!(ix.status(crate::indexer::UnixMs::now()).last_failure.is_none());
        let (status, health) = get(&state, "/dredgr/v1/health/checks?apikey=k").await;
        assert_eq!(status, StatusCode::OK, "{health}");
        assert!(health.contains("\"indexersLeavingRowsOut\"") && health.contains("\"indexers\":[1]"), "{health}");

        let (base, _) =
            fixed_site(site(format!("{}{}", row(1, "2024-11-05 10:00:00"), row(3, "2024-11-04 10:00:00")))).await;
        let state_ok = state_of(indexer(base));
        state_ok.indexer(1).expect("indexer").left_out.store(true, std::sync::atomic::Ordering::Relaxed);
        let (_, body) = get(&state_ok, "/1/api?t=search&q=x&apikey=k").await;
        assert_eq!(body.matches("<item>").count(), 2, "{body}");
        assert!(
            !get(&state_ok, "/dredgr/v1/health/checks?apikey=k").await.1.contains("indexersLeavingRowsOut"),
            "a search that reads every row clears it"
        );

        let (base, _) = fixed_site(site(row(2, "last tuesday"))).await;
        let state = state_of(indexer(base));
        let (status, body) = get(&state, "/1/api?t=search&q=x&apikey=k").await;
        assert_ne!(status, StatusCode::OK, "{body}");
        assert!(
            state
                .indexer(1)
                .expect("indexer")
                .status(crate::indexer::UnixMs::now())
                .last_failure
                .is_some_and(|(_, why)| why.starts_with("row: row 0: ")),
            "{body}"
        );
    }

    /// An app pages a feed as Sonarr's `HttpIndexerBase` does: the next page (`offset` plus
    /// `limit`) while a page holds at least `limit` releases. A site that does not page gives
    /// every release in one answer and its later pages are answered empty without asking it,
    /// so a feed cut at `limit` would lose the rest for good (issue #59).
    #[tokio::test]
    async fn a_site_without_paging_answers_every_release_past_limit() {
        let rows: String = (1..=3).map(|id| format!("<tr class=\"torrent\"><td><a href=\"browse.php?cat=1\">M</a></td><td><a href=\"details.php?id={id}\" title=\"Release {id}\">R</a></td><td><a href=\"download.php?id={id}\">d</a></td><td class=\"files\">1</td><td class=\"added\"><span title=\"2024-11-05 10:00:00\">x</span></td><td class=\"size\">1 GB</td><td class=\"snatched\">1</td><td class=\"seeders\">2</td><td class=\"leechers\">3</td></tr>")).collect();
        let body = format!("<html><body><table id=\"torrents\"><tbody>{rows}</tbody></table></body></html>");
        let answer = Box::leak(
            format!("HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\n\r\n{body}", body.len())
                .into_bytes()
                .into_boxed_slice(),
        );
        let (base, count) = fixed_site(answer).await;
        let state = one_indexer(base, Duration::from_secs(10));
        let (status, first) = get(&state, "/1/api?t=search&q=x&offset=0&limit=2&apikey=k").await;
        assert_eq!((status, first.matches("<item>").count()), (StatusCode::OK, 3), "{first}");
        let (status, second) = get(&state, "/1/api?t=search&q=x&offset=2&limit=2&apikey=k").await;
        assert_eq!((status, second.matches("<item>").count()), (StatusCode::OK, 0), "{second}");
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1, "the second page does not ask the site");
    }

    fn search_for(q: &str) -> Query {
        query_from(&params(Some(&format!("t=search&q={q}"))), SearchType::Search)
    }

    /// Five different searches at once to a site that answers 429 with
    /// `Retry-After: 120`. The first is sent; the four queued behind it (2 s apart) end unsent the
    /// moment the indexer goes into back-off (the ladder's 5 min step), and nothing more reaches
    /// the site. Prowlarr sends all of them.
    #[tokio::test]
    async fn searches_queued_behind_a_429_are_not_sent() {
        let (base, count) =
            fixed_site(b"HTTP/1.1 429 Too Many Requests\r\nretry-after: 120\r\ncontent-length: 4\r\n\r\nslow").await;
        let state = one_indexer(base, Duration::from_secs(60));
        let ix = state.indexer(1).expect("indexer");
        ix.ready().await.expect("definition");
        let started = std::time::Instant::now();
        let deadline = Instant::now() + state.deadline.get();
        let searches: Vec<_> = (0..5)
            .map(|i| {
                ix.search(&state, search_for(&format!("q{i}")), flight_key(&search_for(&format!("q{i}"))), deadline)
            })
            .collect();
        let done = futures_join_all(searches).await;
        let took = started.elapsed();
        assert!(took < Duration::from_secs(1), "the queued searches waited for their turns: {took:?}");
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1, "requests that reached the site");
        let (led, rest): (Vec<_>, Vec<_>) =
            done.iter().partition(|(s, _)| s.result.as_ref().is_err_and(|f| f.upstream_429.is_some()));
        assert_eq!(led.len(), 1);
        assert!(
            rest.iter().all(|(s, _)| s.result.as_ref().is_err_and(|f| f.local)),
            "the others end as dredgr's own, unsent"
        );
        let (left, _) = ix.disabled(crate::indexer::UnixMs::now()).expect("in back-off");
        assert!((298..=300).contains(&left), "back-off left: {left} s");
    }

    /// A definition with a login whose search, sent with the session, is answered
    /// 429 sends nothing more (no login, no second ask) and backs off by the site's
    /// `Retry-After`, as a site without a login does.
    #[tokio::test]
    async fn a_429_to_a_logged_in_search_backs_off_without_a_login() {
        let (base, count) =
            fixed_site(b"HTTP/1.1 429 Too Many Requests\r\nretry-after: 120\r\ncontent-length: 4\r\n\r\nslow").await;
        let definition =
            std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs/dredgrlogincookie.yml"));
        let settings = vec![("cookie".to_string(), "sid=s1".to_string())];
        let state = state_of(Indexer::new(crate::config::IndexerConfig {
            id: 1,
            name: "x".into(),
            definition: Some(definition),
            torznab: None,
            native: None,
            newznab: None,
            base_url: base,
            settings,
            request_timeout_s: None,
            tags: Vec::new(),
            sync_profile: 1,
            options: Default::default(),
            source: Default::default(),
        }));
        let (status, body) = get(&state, "/1/api?t=search&q=x&apikey=k").await;
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1, "requests that reached the site");
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
        let ix = state.indexer(1).expect("indexer");
        let (left, _) = ix.disabled(crate::indexer::UnixMs::now()).expect("in back-off");
        assert!((298..=300).contains(&left), "back-off left: {left} s");
        assert_eq!(ix.session_cookies(), [("sid".to_string(), "s1".to_string())], "the session kept");
    }

    /// A finished search's result is shared for `HOST_SPACING`, then dropped by the sweep, not
    /// kept until the indexer's next search.
    #[tokio::test]
    async fn the_sweep_forgets_finished_searches() {
        let (base, _) =
            fixed_site(b"HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: 13\r\n\r\n<html></html>").await;
        let state = one_indexer(base, Duration::from_secs(60));
        let ix = state.indexer(1).expect("indexer");
        ix.ready().await.expect("definition");
        let deadline = Instant::now() + state.deadline.get();
        let q = search_for("a");
        let key = flight_key(&q);
        assert!(ix.search(&state, q, key, deadline).await.1, "ran the search");
        assert_eq!(ix.flights_kept(), 1);
        ix.close_idle(Instant::now());
        assert_eq!(ix.flights_kept(), 1, "within the spacing it is still shared");
        tokio::time::pause();
        tokio::time::advance(crate::transport::HOST_SPACING).await;
        ix.close_idle(Instant::now());
        assert_eq!(ix.flights_kept(), 0, "the sweep dropped it");
    }

    /// A search whose turn at the site would come after its deadline is refused unsent, and that
    /// is not held against the site: no back-off.
    #[tokio::test]
    async fn a_search_without_a_turn_before_its_deadline_is_no_site_failure() {
        let (base, count) =
            fixed_site(b"HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: 13\r\n\r\n<html></html>").await;
        let state = one_indexer(base, Duration::from_secs(1));
        let ix = state.indexer(1).expect("indexer");
        ix.ready().await.expect("definition");
        let deadline = Instant::now() + state.deadline.get();
        let (a, b) = (search_for("a"), search_for("b"));
        let (ka, kb) = (flight_key(&a), flight_key(&b));
        let done = futures_join_all(vec![ix.search(&state, a, ka, deadline), ix.search(&state, b, kb, deadline)]).await;
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
        let refused: Vec<_> = done.iter().filter_map(|(s, _)| s.result.as_ref().err()).collect();
        assert_eq!(refused.len(), 1, "one search had no turn");
        assert!(refused[0].local, "{:?}", refused[0]);
        assert!(ix.disabled(crate::indexer::UnixMs::now()).is_none(), "no back-off for dredgr's own queue");
    }

    /// What [`login_site`] was asked, and the session it accepts.
    #[derive(Default)]
    struct LoginSite {
        /// The cookie value of the current session (`sid=<n>`); 0 means none was handed out.
        session: std::sync::atomic::AtomicU64,
        logins: std::sync::atomic::AtomicUsize,
        searches: std::sync::atomic::AtomicUsize,
        /// Requests to `download.php`.
        grabs: std::sync::atomic::AtomicUsize,
        /// The login answers with an error page instead of a session.
        refuse: std::sync::atomic::AtomicBool,
    }

    /// A site in the shape of `rig/defs/dredgrbenchlogin.yml`: `browse.php` gives one row and
    /// the logout link with the current session's cookie and redirects to the login page
    /// without it; `POST takelogin.php` hands out a new session (or an error page when told to
    /// refuse) and redirects to `welcome.php`. `download.php` gives a torrent file with the
    /// session and redirects to the login page without; `magnet.php` redirects to a magnet link;
    /// any other path is a page with the logout link (a "torrent not found" page for `gone.php`).
    async fn login_site() -> (String, Arc<LoginSite>) {
        use std::sync::atomic::Ordering::SeqCst;
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        const ROW: &str = "<html><body><a href=\"logout.php\">Logout</a><table id=\"torrents\"><tbody>\
<tr class=\"torrent\"><td><a href=\"browse.php?cat=1\">Movies</a></td><td><a href=\"details.php?id=7\" title=\"Row One 2024 1080p\">Row One</a></td>\
<td><a href=\"download.php?id=7\">DL</a></td><td class=\"files\">3</td><td class=\"added\"><span title=\"2024-05-06 07:08:09\">x</span></td>\
<td class=\"size\">1.5 GB</td><td class=\"snatched\">4</td><td class=\"seeders\">5</td><td class=\"leechers\">6</td></tr></tbody></table></body></html>";
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let base = format!("http://{}/", listener.local_addr().expect("addr"));
        let site = Arc::new(LoginSite::default());
        let shared = Arc::clone(&site);
        tokio::spawn(async move {
            loop {
                let (mut s, _) = listener.accept().await.expect("accept");
                let site = Arc::clone(&shared);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        while let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&buf[..end]).to_string();
                            let length = head
                                .lines()
                                .find_map(|l| {
                                    l.to_ascii_lowercase()
                                        .strip_prefix("content-length:")
                                        .and_then(|v| v.trim().parse::<usize>().ok())
                                })
                                .unwrap_or(0);
                            if buf.len() < end + 4 + length {
                                break;
                            }
                            buf.drain(..end + 4 + length);
                            let line = head.lines().next().unwrap_or_default().to_string();
                            let current = site.session.load(SeqCst);
                            let cookie = format!("sid={current}");
                            let has_session = current != 0
                                && head.lines().any(|l| {
                                    l.to_ascii_lowercase().starts_with("cookie:")
                                        && l.split([':', ';']).any(|c| c.trim() == cookie)
                                });
                            let answer = if line.starts_with("POST /takelogin.php") {
                                site.logins.fetch_add(1, SeqCst);
                                if site.refuse.load(SeqCst) {
                                    let page = "<html><body><div class=\"error\">Wrong password</div></body></html>";
                                    format!(
                                        "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\n\r\n{page}",
                                        page.len()
                                    )
                                } else {
                                    let n = site.session.fetch_add(1, SeqCst) + 1;
                                    format!(
                                        "HTTP/1.1 302 Found\r\nlocation: welcome.php\r\nset-cookie: sid={n}; path=/\r\ncontent-length: 0\r\n\r\n"
                                    )
                                }
                            } else if line.starts_with("GET /download.php") {
                                site.grabs.fetch_add(1, SeqCst);
                                if has_session {
                                    let file = "d8:announce23:http://tracker.invalid/4:infod6:lengthi1e4:name4:file12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaaee";
                                    format!(
                                        "HTTP/1.1 200 OK\r\ncontent-type: application/x-bittorrent\r\ncontent-length: {}\r\n\r\n{file}",
                                        file.len()
                                    )
                                } else {
                                    "HTTP/1.1 302 Found\r\nlocation: login.php?returnto=%2Fdownload.php\r\ncontent-length: 0\r\n\r\n".to_string()
                                }
                            } else if line.starts_with("GET /magnet.php") {
                                "HTTP/1.1 302 Found\r\nlocation: magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567\r\ncontent-length: 0\r\n\r\n".to_string()
                            } else if line.starts_with("GET /browse.php") {
                                site.searches.fetch_add(1, SeqCst);
                                if has_session {
                                    format!(
                                        "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\n\r\n{ROW}",
                                        ROW.len()
                                    )
                                } else {
                                    "HTTP/1.1 302 Found\r\nlocation: login.php\r\ncontent-length: 0\r\n\r\n".to_string()
                                }
                            } else {
                                let page = "<html><body><a href=\"logout.php\">Logout</a></body></html>";
                                format!(
                                    "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\n\r\n{page}",
                                    page.len()
                                )
                            };
                            if s.write_all(answer.as_bytes()).await.is_err() {
                                return;
                            }
                        }
                        match s.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                });
            }
        });
        (base, site)
    }

    /// One `dredgrbenchlogin` indexer on `base`, with requests to the site 20 ms apart.
    fn login_indexer(base: String) -> Arc<State> {
        login_state(login_indexer_with(login_config(base, "p")))
    }

    fn login_config(base: String, password: &str) -> crate::config::IndexerConfig {
        let definition =
            std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs/dredgrbenchlogin.yml"));
        let settings = vec![("username".to_string(), "u".to_string()), ("password".to_string(), password.to_string())];
        crate::config::IndexerConfig {
            id: 1,
            name: "x".into(),
            definition: Some(definition),
            torznab: None,
            native: None,
            newznab: None,
            base_url: base,
            settings,
            request_timeout_s: None,
            tags: Vec::new(),
            sync_profile: 1,
            options: Default::default(),
            source: Default::default(),
        }
    }

    fn login_indexer_with(cfg: crate::config::IndexerConfig) -> Indexer {
        let limits =
            crate::transport::Limits { spacing: Duration::from_millis(20), ..crate::transport::Limits::default() };
        Indexer::with_limits(cfg, limits)
    }

    fn login_state(ix: Indexer) -> Arc<State> {
        Arc::new(State {
            api_key: "k".into(),
            url_base: String::new(),
            deadline: Duration::from_secs(20).into(),
            config: Current::new(Snapshot { indexers: HashMap::from([(1, Arc::new(ix))]) }),
            hosts: HostQueue::default(),
            zone: LocalZone::utc(),
            links: LinkKey::from_bytes([7; crate::links::KEY_LEN]),
            system: Default::default(),
        })
    }

    /// A session kept across a restart: the session a search logged in
    /// for is saved to the store without the search waiting, and after a restart the first search
    /// goes out with it and needs no login, as in Prowlarr. With another password the saved session
    /// is dropped, not sent: the search logs in.
    #[tokio::test]
    async fn a_saved_session_needs_no_login_after_a_restart_unless_the_credentials_changed() {
        use crate::store::{Store, indexers::sync_file, rusqlite::OptionalExtension as _, sessions};
        use std::sync::atomic::Ordering::SeqCst;
        let dir = std::env::temp_dir().join(format!("dredgr-api-session-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (base, site) = login_site().await;
        let start = |cfg: crate::config::IndexerConfig| {
            let dir = dir.clone();
            async move {
                let store = Store::open(&dir).expect("open");
                let file = vec![cfg];
                let (stored, mut loaded) = store
                    .call(move |c| {
                        let (stored, _) = sync_file(c, &file).expect("sync");
                        let loaded = sessions::load(c, &stored)?;
                        Ok((stored, loaded))
                    })
                    .await
                    .expect("store");
                let saver = crate::store::Saver::new(store.clone());
                let cfg = stored.into_iter().next().expect("indexer");
                let state = login_state(login_indexer_with(cfg).saving(&saver, loaded.sessions.remove(&1), None, None));
                (store, saver, state, loaded.dropped)
            }
        };
        let (store, saver, state, _) = start(login_config(base.clone(), "p")).await;
        let done = burst(&state, 1, "a").await;
        assert!(done[0].0.result.is_ok());
        assert_eq!(
            (site.logins.load(SeqCst), site.searches.load(SeqCst)),
            (1, 2),
            "turned away, one login, asked again"
        );
        saver.flush().await;
        store.close().await;

        let (store, saver, state, dropped) = start(login_config(base.clone(), "p")).await;
        assert_eq!(dropped, 0);
        let done = burst(&state, 1, "b").await;
        assert!(done[0].0.result.is_ok());
        assert_eq!(
            (site.logins.load(SeqCst), site.searches.load(SeqCst)),
            (1, 3),
            "the saved session is sent: no login"
        );
        saver.flush().await;
        store.close().await;

        let (store, saver, state, dropped) = start(login_config(base, "new password")).await;
        assert_eq!(dropped, 1, "another password: the session got with the old one is dropped, so the search logs in");
        let done = burst(&state, 1, "c").await;
        assert!(done[0].0.result.is_ok());
        assert_eq!((site.logins.load(SeqCst), site.searches.load(SeqCst)), (2, 5));
        let digest = sessions::credentials(&state.indexer(1).expect("indexer").cfg).expect("digest");
        let mut stored = None;
        for _ in 0..200 {
            stored = store
                .call(|c| {
                    c.query_row("SELECT credentials, cookies FROM session WHERE indexer = 1", [], |r| {
                        Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, String>(1)?))
                    })
                    .optional()
                })
                .await
                .expect("read");
            if stored.as_ref().is_some_and(|(_, k)| k.contains("\"2\"")) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(stored, Some((digest.to_vec(), r#"[["sid","2"]]"#.to_string())));
        drop((saver, state));
        store.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `n` different searches at once on indexer 1.
    async fn burst(state: &Arc<State>, n: usize, tag: &str) -> Vec<(Arc<crate::indexer::Searched>, bool)> {
        let ix = state.indexer(1).expect("indexer");
        let deadline = Instant::now() + state.deadline.get();
        futures_join_all(
            (0..n)
                .map(|i| {
                    ix.search(
                        state,
                        search_for(&format!("{tag}{i}")),
                        flight_key(&search_for(&format!("{tag}{i}"))),
                        deadline,
                    )
                })
                .collect(),
        )
        .await
    }

    /// A session ended in a burst: searches that find the session
    /// missing or ended at once log in once between them; the others take the session that login
    /// got. Prowlarr logs in once per search.
    #[tokio::test]
    async fn searches_that_find_the_session_ended_share_one_login() {
        use std::sync::atomic::Ordering::SeqCst;
        let (base, site) = login_site().await;
        let state = login_indexer(base);
        state.indexer(1).expect("indexer").ready().await.expect("definition");
        for (round, tag) in ["a", "b"].into_iter().enumerate() {
            let done = burst(&state, 5, tag).await;
            for (s, _) in &done {
                let releases = s.result.as_ref().unwrap_or_else(|f| panic!("round {round}: {f:?}"));
                assert_eq!(releases.len(), 1, "round {round}");
            }
            assert_eq!(site.logins.load(SeqCst), round + 1, "logins after round {round}");
            assert_eq!(site.searches.load(SeqCst), 10 * (round + 1), "each search turned away once, then answered");
            site.session.fetch_add(100, SeqCst);
        }
        let _ = burst(&state, 1, "c").await;
        let logins = site.logins.load(SeqCst);
        let done = burst(&state, 3, "d").await;
        assert!(
            done.iter().all(|(s, _)| s.result.is_ok()),
            "one search logs in again; with that session valid, searches need no login"
        );
        assert_eq!(site.logins.load(SeqCst), logins, "a valid session costs no login");
    }

    /// An AvistaZ-shaped site (`dredgr-native`): `POST api/v1/jackett/auth` hands out a new
    /// token (`t<n>`), `GET api/v1/jackett/torrents` answers one row with the current token's
    /// `Bearer` and 401 without it. Counts logins and searches.
    async fn avistaz_site() -> (String, Arc<LoginSite>) {
        use std::sync::atomic::Ordering::SeqCst;
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        const ROWS: &str = r#"{"data":[{"url":"https://a.test/torrents/1","download":"https://a.test/dl/1.torrent","created_at_iso":"2026-11-10T12:00:00+00:00","file_name":"Row One 1080p","file_size":1073741824,"seed":5,"leech":1,"type":"Movie","video_quality":"1080p","subtitle":[{"language":"English"}]}]}"#;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let base = format!("http://{}/", listener.local_addr().expect("addr"));
        let site = Arc::new(LoginSite::default());
        let shared = Arc::clone(&site);
        tokio::spawn(async move {
            loop {
                let (mut s, _) = listener.accept().await.expect("accept");
                let site = Arc::clone(&shared);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        while let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&buf[..end]).to_string();
                            let length = head
                                .lines()
                                .find_map(|l| {
                                    l.to_ascii_lowercase()
                                        .strip_prefix("content-length:")
                                        .and_then(|v| v.trim().parse::<usize>().ok())
                                })
                                .unwrap_or(0);
                            if buf.len() < end + 4 + length {
                                break;
                            }
                            buf.drain(..end + 4 + length);
                            let line = head.lines().next().unwrap_or_default().to_string();
                            let current = site.session.load(SeqCst);
                            let bearer = format!("authorization: bearer t{current}");
                            let has_token = current != 0 && head.lines().any(|l| l.to_ascii_lowercase() == bearer);
                            let (status, body) = if line.starts_with("POST /api/v1/jackett/auth") {
                                site.logins.fetch_add(1, SeqCst);
                                let n = site.session.fetch_add(1, SeqCst) + 1;
                                (200, format!("{{\"token\":\"t{n}\"}}"))
                            } else if line.starts_with("GET /api/v1/jackett/torrents?") {
                                site.searches.fetch_add(1, SeqCst);
                                if has_token {
                                    (200, ROWS.to_string())
                                } else {
                                    (401, r#"{"message":"Unauthenticated."}"#.to_string())
                                }
                            } else {
                                (404, String::new())
                            };
                            let answer = format!(
                                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                                body.len()
                            );
                            if s.write_all(answer.as_bytes()).await.is_err() {
                                return;
                            }
                        }
                        match s.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                });
            }
        });
        (base, site)
    }

    /// A native tracker's searches log in as a definition's do: a burst on an
    /// indexer with no token logs in once before searching (no search goes out without the
    /// token); when the site ends the token, the burst's searches are each turned away once and
    /// share one login. The feed carries the row as AvistaZ reads it.
    #[tokio::test]
    async fn native_searches_share_one_login() {
        use std::sync::atomic::Ordering::SeqCst;
        let (base, site) = avistaz_site().await;
        let settings = vec![
            ("username".to_string(), "u".to_string()),
            ("password".to_string(), "p".to_string()),
            ("pid".to_string(), " x ".to_string()),
        ];
        let cfg = crate::config::IndexerConfig {
            id: 1,
            name: "az".into(),
            definition: None,
            torznab: None,
            native: Some("avistaz".into()),
            newznab: None,
            base_url: base,
            settings,
            request_timeout_s: None,
            tags: Vec::new(),
            sync_profile: 1,
            options: Default::default(),
            source: Default::default(),
        };
        let limits = crate::transport::Limits {
            spacing: Duration::from_millis(20),
            tracker_spacing: false,
            ..crate::transport::Limits::default()
        };
        let state = login_state(Indexer::with_limits(cfg, limits));
        let ready = state.indexer(1).expect("indexer").ready().await.expect("native");
        assert!(
            ready.caps.contains("<tv-search available=\"yes\" supportedParams=\"q,season,ep,imdbid,tvdbid,genre\" />"),
            "{}",
            ready.caps
        );
        let done = burst(&state, 5, "a").await;
        assert!(done.iter().all(|(s, _)| s.result.as_ref().is_ok_and(|r| r.len() == 1)));
        assert_eq!(
            (site.logins.load(SeqCst), site.searches.load(SeqCst)),
            (1, 5),
            "one login first, no search without the token"
        );
        site.session.fetch_add(100, SeqCst);
        let done = burst(&state, 5, "b").await;
        assert!(done.iter().all(|(s, _)| s.result.is_ok()));
        assert_eq!(
            (site.logins.load(SeqCst), site.searches.load(SeqCst)),
            (2, 15),
            "each turned away once, one login between them"
        );
        let (status, feed) = get(&state, "/1/api?t=search&q=c&apikey=k").await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            feed.contains("<torznab:attr name=\"subs\" value=\"English\" />")
                && feed.contains("<category>2040</category>")
                && feed.contains("<torznab:attr name=\"minimumseedtime\" value=\"266400\" />"),
            "{feed}"
        );
    }

    /// An Anilibria site: a term's search finds `releases` releases (ids 1 to n), each with one
    /// torrent; the start of every request is kept, in the order they came.
    async fn anilibria_site(releases: u64) -> (String, Arc<std::sync::Mutex<Vec<(Instant, String)>>>) {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let base = format!("http://{}/", listener.local_addr().expect("addr"));
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let shared = Arc::clone(&asked);
        tokio::spawn(async move {
            loop {
                let (mut s, _) = listener.accept().await.expect("accept");
                let asked = Arc::clone(&shared);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        while let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let line =
                                String::from_utf8_lossy(&buf[..end]).lines().next().unwrap_or_default().to_string();
                            buf.drain(..end + 4);
                            let path = line.split(' ').nth(1).unwrap_or_default().to_string();
                            asked.lock().expect("asked").push((Instant::now(), path.clone()));
                            let body = if path.starts_with("/api/v1/app/search/releases?") {
                                serde_json::Value::from(
                                    (1..=releases).map(|id| serde_json::json!({"id": id})).collect::<Vec<_>>(),
                                )
                                .to_string()
                            } else if let Some(id) = path
                                .strip_prefix("/api/v1/anime/torrents/release/")
                                .and_then(|id| id.parse::<u64>().ok())
                            {
                                serde_json::json!([{"id": id, "hash": format!("{id:040x}"), "size": 1000 + id, "label": format!("Show {id} - AniLiberty.TOP [WEBRip 1080p][HEVC][1-12]"), "seeders": 5, "leechers": 2, "completed_times": 9,
                                    "updated_at": "2026-10-16T04:50:14+00:00", "created_at": "2026-07-09T18:27:17+00:00",
                                    "release": {"id": id, "type": {"value": "TV"}, "name": {"main": "Шоу", "english": format!("Show {id}")}, "alias": "show", "year": 2026, "poster": {"src": "/p.jpg"}}}]).to_string()
                            } else {
                                String::from("[]")
                            };
                            let answer = format!(
                                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                                body.len()
                            );
                            if s.write_all(answer.as_bytes()).await.is_err() {
                                return;
                            }
                        }
                        match s.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                });
            }
        });
        (base, asked)
    }

    /// An Anilibria search asks the site for a term's releases, then their torrents several at
    /// once: twenty releases take the list's turn and five more of the host, not twenty, and
    /// every release is answered in the list's order.
    #[tokio::test]
    async fn anilibria_asks_a_searchs_releases_together() {
        let (base, asked) = anilibria_site(20).await;
        let cfg = crate::config::IndexerConfig {
            id: 1,
            name: "al".into(),
            definition: None,
            torznab: None,
            native: Some("anilibria".into()),
            newznab: None,
            base_url: base,
            settings: Vec::new(),
            request_timeout_s: None,
            tags: Vec::new(),
            sync_profile: 1,
            options: Default::default(),
            source: Default::default(),
        };
        let gap = Duration::from_millis(100);
        let limits =
            crate::transport::Limits { spacing: gap, tracker_spacing: false, ..crate::transport::Limits::default() };
        let state = login_state(Indexer::with_limits(cfg, limits));
        state.indexer(1).expect("indexer").ready().await.expect("native");
        let (status, feed) = get(&state, "/1/api?t=search&q=show&apikey=k").await;
        assert_eq!(status, StatusCode::OK);
        let titles: Vec<&str> = feed.split("<title>").skip(2).filter_map(|t| t.split('<').next()).collect();
        assert_eq!(titles.len(), 20, "{feed}");
        assert!(titles.iter().enumerate().all(|(i, t)| t.contains(&format!("Show {} ", i + 1))), "{titles:?}");
        let asked = asked.lock().expect("asked").clone();
        assert_eq!(asked.len(), 21);
        let turns = asked.windows(2).filter(|w| w[1].0 - w[0].0 >= gap / 2).count() + 1;
        assert_eq!(turns, 6, "{:?}", asked.iter().map(|(t, p)| (*t - asked[0].0, p)).collect::<Vec<_>>());
    }

    /// A login the site refuses is tried once for a burst, not once per search: the failure puts
    /// the indexer into back-off, and the searches waiting for their turn at the site end unsent
    /// (with one login at a time they would otherwise wait for it and log in).
    #[tokio::test]
    async fn a_refused_login_is_tried_once_per_burst() {
        use std::sync::atomic::Ordering::SeqCst;
        let (base, site) = login_site().await;
        site.refuse.store(true, SeqCst);
        let state = login_indexer(base);
        state.indexer(1).expect("indexer").ready().await.expect("definition");
        let done = burst(&state, 5, "a").await;
        assert!(done.iter().all(|(s, _)| s.result.is_err()));
        assert_eq!(site.logins.load(SeqCst), 1, "logins");
        assert!(state.indexer(1).expect("indexer").disabled(crate::indexer::UnixMs::now()).is_some(), "in back-off");
    }

    /// A grab from a login site logs in when the site turns it away: with no
    /// session yet (as after a restart, before any search) and after the site ended the session,
    /// through the same one login at a time as searches. Prowlarr never logs in for a grab: it
    /// fails and backs off (`cargo xtask login grab-`).
    #[tokio::test]
    async fn a_grab_logs_in_when_the_site_turned_it_away() {
        use std::sync::atomic::Ordering::SeqCst;
        let (base, site) = login_site().await;
        let state = login_indexer(base.clone());
        let ix = state.indexer(1).expect("indexer");
        let ready = ix.ready().await.expect("definition");
        let deadline = Instant::now() + state.deadline.get();
        let link = format!("{base}download.php?id=7");
        let is_file = |g: &Result<Grabbed, crate::indexer::Failure>| matches!(g, Ok(Grabbed::File(r)) if r.body.starts_with(b"d8:announce"));
        let got = ix.grab(&state, &ready, &link, deadline).await;
        assert!(is_file(&got), "{got:?}");
        assert_eq!((site.logins.load(SeqCst), site.grabs.load(SeqCst)), (1, 2));
        let done = burst(&state, 1, "a").await;
        assert!(done[0].0.result.is_ok(), "the session the grab got is the indexer's: a search needs no login");
        assert_eq!((site.logins.load(SeqCst), site.searches.load(SeqCst)), (1, 1));
        site.session.fetch_add(100, SeqCst);
        let (g1, g2, g3, searches) = tokio::join!(
            ix.grab(&state, &ready, &link, deadline),
            ix.grab(&state, &ready, &link, deadline),
            ix.grab(&state, &ready, &link, deadline),
            burst(&state, 2, "b")
        );
        assert!(
            [g1, g2, g3].iter().all(is_file),
            "the site ends the session; three grabs and two searches at once share one login"
        );
        assert!(searches.iter().all(|(s, _)| s.result.is_ok()));
        assert_eq!(site.logins.load(SeqCst), 2, "one login for the five");
        let gone = ix.grab(&state, &ready, &format!("{base}gone.php?id=9"), deadline).await;
        assert!(gone.as_ref().is_err_and(|f| f.message.contains("web page")), "{gone:?}");
        assert_eq!(site.logins.load(SeqCst), 2);
        let magnet = ix.grab(&state, &ready, &format!("{base}magnet.php?id=3"), deadline).await;
        assert!(matches!(&magnet, Ok(Grabbed::Magnet(m)) if m.starts_with("magnet:?xt=urn:btih:0123")), "{magnet:?}");
        let (status, feed) = get(&state, "/1/api?t=search&q=c&apikey=k").await;
        assert_eq!(
            status,
            StatusCode::OK,
            "through the API, with the link of a feed: the site ended the session again"
        );
        site.session.fetch_add(100, SeqCst);
        let token = feed.split("?link=").nth(1).and_then(|r| r.split("&amp;").next()).expect("download link");
        let r = download(&state, 1, &HashMap::from([("link".to_string(), token.to_string())])).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(r.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()), Some("application/x-bittorrent"));
        assert_eq!(site.logins.load(SeqCst), 3);
        site.refuse.store(true, SeqCst);
        site.session.fetch_add(100, SeqCst);
        let r = download(&state, 1, &HashMap::from([("link".to_string(), token.to_string())])).await;
        assert_eq!(
            r.status(),
            StatusCode::INTERNAL_SERVER_ERROR,
            "a refused login: the grab fails after one login, with the reason"
        );
        assert_eq!(site.logins.load(SeqCst), 4);
        let r = download(&state, 1, &HashMap::from([("link".to_string(), token.to_string())])).await;
        assert_eq!(
            r.status(),
            StatusCode::TOO_MANY_REQUESTS,
            "the failure put the indexer into back-off: the next grab is refused without the site"
        );
        assert!(r.headers().contains_key(RETRY_AFTER));
        assert_eq!(site.logins.load(SeqCst), 4);
    }

    /// A Generic Torznab site: `t=caps` answers `caps` (HTTP `caps_status`), any other `api`
    /// request one item whose download link is under the site's base URL, `download/1.torrent`
    /// the torrent. Counts caps fetches and searches. `usenet`: a Generic Newznab site, its item
    /// and file an nzb (`download/1.nzb`).
    async fn torznab_site(caps_status: u16, usenet: bool) -> (String, Arc<[std::sync::atomic::AtomicUsize; 3]>) {
        use std::sync::atomic::Ordering::SeqCst;
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let base = format!("http://{}/tz", listener.local_addr().expect("addr"));
        let counts: Arc<[std::sync::atomic::AtomicUsize; 3]> = Arc::new(Default::default());
        let (shared, site_base) = (Arc::clone(&counts), base.clone());
        tokio::spawn(async move {
            loop {
                let (mut s, _) = listener.accept().await.expect("accept");
                let (counts, base) = (Arc::clone(&shared), site_base.clone());
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        while let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let target =
                                String::from_utf8_lossy(&buf[..end]).split(' ').nth(1).unwrap_or("").to_string();
                            buf.drain(..end + 4);
                            let (status, body) = if target.contains("t=caps") {
                                counts[0].fetch_add(1, SeqCst);
                                (caps_status, "<caps><searching><search available=\"yes\"/></searching><categories><category id=\"5000\" name=\"TV\"/></categories></caps>".to_string())
                            } else if target.starts_with("/tz/api?") && usenet {
                                counts[1].fetch_add(1, SeqCst);
                                (
                                    200,
                                    format!(
                                        "<rss version=\"2.0\" xmlns:newznab=\"http://www.newznab.com/DTD/2010/feeds/attributes/\"><channel><item><title>Show S01E01</title><guid>g1</guid><pubDate>Tue, 10 Nov 2026 10:00:00 +0000</pubDate><enclosure url=\"{base}/download/1.nzb\" length=\"5\" type=\"application/x-nzb\"/><newznab:attr name=\"category\" value=\"5000\"/><newznab:attr name=\"usenetdate\" value=\"Mon, 09 Nov 2026 22:00:00 +0000\"/><newznab:attr name=\"seeders\" value=\"9\"/></item></channel></rss>"
                                    ),
                                )
                            } else if target.starts_with("/tz/api?") {
                                counts[1].fetch_add(1, SeqCst);
                                (
                                    200,
                                    format!(
                                        "<rss version=\"2.0\"><channel><item><title>Show S01E01</title><guid>g1</guid><pubDate>Tue, 10 Nov 2026 10:00:00 +0000</pubDate><enclosure url=\"{base}/download/1.torrent\" length=\"5\" type=\"application/x-bittorrent\"/><category>5000</category></item></channel></rss>"
                                    ),
                                )
                            } else if target == "/tz/download/1.torrent" {
                                counts[2].fetch_add(1, SeqCst);
                                (200, "d4:infod6:lengthi1eee".to_string())
                            } else if target == "/tz/download/1.nzb" {
                                counts[2].fetch_add(1, SeqCst);
                                (200, "<nzb/>".to_string())
                            } else {
                                (404, String::new())
                            };
                            let answer = format!("HTTP/1.1 {status} X\r\ncontent-length: {}\r\n\r\n{body}", body.len());
                            if s.write_all(answer.as_bytes()).await.is_err() {
                                return;
                            }
                        }
                        match s.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                });
            }
        });
        (base, counts)
    }

    /// The test action and the back-off: a test is sent while the indexer is in
    /// back-off; one that works ends it and steps the ladder down as any success; one that fails
    /// climbs the ladder as a search's failure does, as Prowlarr's did once past its first
    /// minutes (`cargo xtask compare ladder`).
    #[tokio::test]
    async fn the_test_action_and_the_backoff() {
        use crate::indexer::{Failure, LADDER};
        let failed = || {
            Err(Failure {
                message: "site failed".into(),
                upstream_429: None,
                unsupported: false,
                local: false,
                status: None,
                no_backoff: false,
                login_rejected: false,
            })
        };
        let left = |ix: &Indexer| ix.disabled(crate::indexer::UnixMs::now()).map(|(left, _)| left);
        let (base, counts) = torznab_site(200, false).await;
        let state = torznab_indexer(base, false);
        let ix = state.indexer(1).expect("indexer");
        ix.record(&failed(), crate::indexer::UnixMs::now());
        ix.record(&failed(), crate::indexer::UnixMs::now());
        assert!(left(&ix).is_some_and(|l| l > LADDER[1]), "two failures: the second step");
        let deadline = Instant::now() + Duration::from_secs(10);
        assert!(ix.test(&state, deadline).await.is_ok_and(|r| r.len() == 1), "sent in back-off, and works");
        assert_eq!(left(&ix), None, "a test that works ends the back-off");
        let status = ix.status(crate::indexer::UnixMs::now());
        assert_eq!(
            (status.failing_since, status.last_failure.map(|(_, why)| why)),
            (None, Some("site failed".into())),
            "no longer failing, the last failure kept"
        );
        assert_eq!(counts[1].load(std::sync::atomic::Ordering::SeqCst), 1, "one search sent");
        ix.record(&failed(), crate::indexer::UnixMs::now());
        assert!(
            left(&ix).is_some_and(|l| l > LADDER[1] && l <= LADDER[2]),
            "stepped down once, so the next failure is the second step again"
        );

        // A site that refuses connections: each failing test climbs one step, sent in back-off
        // or not (Prowlarr: 300 s, then 900 s for a test in that back-off).
        let cfg = crate::config::IndexerConfig { base_url: "http://127.0.0.1:9/tz".into(), ..ix.cfg.clone() };
        let refused = Arc::new(Indexer::with_limits(
            cfg,
            crate::transport::Limits { spacing: Duration::from_millis(20), ..crate::transport::Limits::default() },
        ));
        for round in 0..3 {
            assert!(refused.test(&state, deadline).await.is_err(), "round {round}");
            let step = LADDER[round + 1];
            assert!(left(&refused).is_some_and(|l| l > step - 5 && l <= step), "round {round}: {:?}", left(&refused));
            assert!(
                refused
                    .status(crate::indexer::UnixMs::now())
                    .last_failure
                    .is_some_and(|(_, why)| why.contains("127.0.0.1:9")),
                "round {round}: the failing test's reason"
            );
        }
    }

    /// An indexer's back-off and status survive a restart, as in Prowlarr: the
    /// first search after it is refused unsent with the time left, and the API shows the same
    /// status. A success that ends the failing spell is saved too.
    #[tokio::test]
    async fn the_backoff_and_status_survive_a_restart() {
        use crate::indexer::Failure;
        use crate::store::{Saver, Store, indexers::sync_file, status};
        use std::sync::atomic::Ordering::SeqCst;
        let dir = std::env::temp_dir().join(format!("dredgr-api-backoff-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (base, counts) = torznab_site(200, false).await;
        let cfg = torznab_indexer(base, false).indexer(1).expect("indexer").cfg.clone();
        let start = || {
            let (dir, cfg) = (dir.clone(), cfg.clone());
            async move {
                let store = Store::open(&dir).expect("open");
                let (stored, mut statuses) = store
                    .call(move |c| {
                        let (stored, _) = sync_file(c, &[cfg]).expect("sync");
                        Ok((stored, status::load(c)?))
                    })
                    .await
                    .expect("store");
                let saver = Saver::new(store.clone());
                let cfg = stored.into_iter().next().expect("indexer");
                let ix = Indexer::new(cfg).saving(&saver, None, statuses.remove(&1), None);
                let state = Arc::new(State {
                    config: Current::new(Snapshot { indexers: HashMap::from([(1, Arc::new(ix))]) }),
                    ..Arc::try_unwrap(torznab_indexer(String::new(), false)).ok().expect("state")
                });
                (store, saver, state)
            }
        };
        let (store, saver, state) = start().await;
        let ix = state.indexer(1).expect("indexer");
        let now = unix_now();
        ix.record(
            &Err(Failure {
                message: "HTTP 429".into(),
                upstream_429: Some(Some(3600)),
                unsupported: false,
                local: false,
                status: None,
                no_backoff: false,
                login_rejected: false,
            }),
            crate::indexer::UnixMs::from_s(now),
        );
        let before = ix.status(crate::indexer::UnixMs::from_s(now));
        assert!(before.disabled_until.is_some());
        drop((ix, state));
        saver.flush().await;
        store.close().await;

        let (store, saver, state) = start().await;
        let ix = state.indexer(1).expect("indexer");
        assert_eq!(ix.status(crate::indexer::UnixMs::from_s(now)), before, "the status as before the stop");
        let (code, _) = get(&state, "/1/api?t=search&q=x&apikey=k").await;
        assert_eq!(code, StatusCode::TOO_MANY_REQUESTS, "refused in back-off");
        assert_eq!(counts[1].load(SeqCst), 0, "the site was not asked");
        assert!(
            ix.test(&state, Instant::now() + Duration::from_secs(10)).await.is_ok(),
            "the test action ends it; that is saved without a flush (the save queues its own write)"
        );
        let mut row = None;
        for _ in 0..200 {
            row = store.call(|c| status::load(c)).await.expect("load").remove(&1);
            if row.as_ref().is_some_and(|b| b.until.is_none()) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let row = row.expect("the last failure is kept");
        assert_eq!((row.until, row.failing_since, row.level), (None, None, 4), "ended, one step down from 3600 s");
        assert_eq!(row.last.map(|(_, why)| why), Some("HTTP 429".into()));
        drop((ix, state, saver));
        store.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One Generic Torznab indexer (Generic Newznab with `usenet`) on the site at `base`.
    fn torznab_indexer(base: String, usenet: bool) -> Arc<State> {
        torznab_indexer_spaced(base, usenet, Duration::from_millis(20))
    }

    fn torznab_indexer_spaced(base: String, usenet: bool, spacing: Duration) -> Arc<State> {
        torznab_indexer_with(base, usenet, spacing, Default::default())
    }

    fn torznab_indexer_with(
        base: String,
        usenet: bool,
        spacing: Duration,
        options: crate::config::IndexerOptions,
    ) -> Arc<State> {
        let tz = crate::config::TorznabConfig { api_path: "/api".into(), ..Default::default() };
        let (torznab, newznab) = if usenet { (None, Some(tz)) } else { (Some(tz), None) };
        let cfg = crate::config::IndexerConfig {
            id: 1,
            name: "tz".into(),
            definition: None,
            torznab,
            native: None,
            newznab,
            base_url: base,
            settings: Vec::new(),
            request_timeout_s: None,
            tags: Vec::new(),
            sync_profile: 1,
            options,
            source: Default::default(),
        };
        let limits = crate::transport::Limits { spacing, ..crate::transport::Limits::default() };
        state_of(Indexer::with_limits(cfg, limits))
    }

    /// A state serving the one indexer `ix` (id 1).
    fn state_of(ix: Indexer) -> Arc<State> {
        Arc::new(State {
            api_key: "k".into(),
            url_base: String::new(),
            deadline: Duration::from_secs(20).into(),
            config: Current::new(Snapshot { indexers: HashMap::from([(1, Arc::new(ix))]) }),
            hosts: HostQueue::default(),
            zone: LocalZone::utc(),
            links: LinkKey::from_bytes([7; crate::links::KEY_LEN]),
            system: Default::default(),
        })
    }

    async fn get(state: &Arc<State>, uri: &str) -> (StatusCode, String) {
        get_with(state, uri, &[]).await
    }

    async fn get_with(state: &Arc<State>, uri: &str, headers: &[(&str, &str)]) -> (StatusCode, String) {
        get_from(state, uri, headers, None).await
    }

    /// [`get_with`] from the client address `peer`.
    async fn get_from(
        state: &Arc<State>,
        uri: &str,
        headers: &[(&str, &str)],
        peer: Option<std::net::IpAddr>,
    ) -> (StatusCode, String) {
        use http_body_util::BodyExt as _;
        let mut req = Request::builder().uri(uri).header("host", "localhost:9696");
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let req = req.body(http_body_util::Empty::<Bytes>::new()).expect("request");
        let r = handle_from(Arc::clone(state), req, peer).await;
        let status = r.status();
        (status, String::from_utf8(r.into_body().collect().await.expect("body").to_bytes().to_vec()).expect("UTF-8"))
    }

    /// An indexer behind a proxy: its caps, searches and grabs all go through
    /// it; a proxy that refuses fails the search without reaching the site, and backs the
    /// indexer off (Prowlarr's too), so the next search asks neither.
    #[tokio::test]
    async fn an_indexer_behind_a_proxy_uses_it_for_everything() {
        use crate::proxy::{Kind, Proxy, testing};
        use std::sync::atomic::Ordering::SeqCst;
        let (base, counts) = torznab_site(200, false).await;
        let (port, log, _) =
            testing::start(testing::Rules { username: Some("pu".into()), password: Some("pp".into()), refuse: false })
                .await;
        let proxy =
            Proxy { kind: Kind::Http, host: "127.0.0.3".into(), port, username: "pu".into(), password: "pp".into() };
        let cfg = torznab_indexer(base.clone(), false).indexer(1).expect("indexer").cfg.clone();
        let limits =
            crate::transport::Limits { spacing: Duration::from_millis(20), ..crate::transport::Limits::default() };
        let state = state_of(Indexer::with_limits(cfg.clone(), limits).through(Some(proxy)));
        let (status, feed) = get(&state, "/1/api?t=search&q=x&apikey=k").await;
        assert_eq!(status, StatusCode::OK, "{feed}");
        let token = feed.split("?link=").nth(1).and_then(|r| r.split("&amp;").next()).expect("download link");
        assert_eq!(
            download(&state, 1, &HashMap::from([("link".to_string(), token.to_string())])).await.status(),
            StatusCode::OK
        );
        let seen = log.lock().expect("log").clone();
        let site = base.trim_start_matches("http://");
        assert_eq!(seen.len(), 3, "{seen:?}");
        assert!(
            seen[0].starts_with(&format!("http GET http://{site}/api?t=caps"))
                && seen[1].starts_with(&format!("http GET http://{site}/api?t=search")),
            "{seen:?}"
        );
        assert!(seen.iter().all(|l| l.ends_with(" Basic cHU6cHA=")), "{seen:?}");
        assert_eq!((counts[0].load(SeqCst), counts[1].load(SeqCst)), (1, 1));

        let (port, log, _) = testing::start(testing::Rules { refuse: true, ..Default::default() }).await;
        let proxy = Proxy {
            kind: Kind::Socks5,
            host: "127.0.0.3".into(),
            port,
            username: String::new(),
            password: String::new(),
        };
        let state = state_of(Indexer::with_limits(cfg, limits).through(Some(proxy)));
        let (status, body) = get(&state, "/1/api?t=search&q=x&apikey=k").await;
        // Prowlarr's answer to the first failing search too.
        assert!(
            status == StatusCode::TOO_MANY_REQUESTS && body.contains("Indexer is disabled till"),
            "{status}: {body}"
        );
        let failed = state.indexer(1).expect("indexer").status(crate::indexer::UnixMs::now());
        assert!(failed.disabled_until.is_some(), "backed off");
        assert!(
            failed.last_failure.as_ref().is_some_and(
                |(_, why)| why.contains("the socks5 proxy 127.0.0.3:") && why.contains("refused the connection")
            ),
            "{failed:?}"
        );
        let (again, body) = get(&state, "/1/api?t=search&q=y&apikey=k").await;
        assert_eq!(again, StatusCode::TOO_MANY_REQUESTS, "{body}");
        assert_eq!(log.lock().expect("log").len(), 1, "the proxy asked once: {:?}", log.lock().expect("log"));
        assert_eq!(
            (counts[0].load(SeqCst), counts[1].load(SeqCst)),
            (1, 1),
            "the site never reached through the refusing proxy"
        );
    }

    /// The global proxy as `compare proxy` recorded Prowlarr's: it
    /// carries an indexer without a proxy of its own (caps, search, grab), as it stands at each
    /// request; a host on its bypass list, or a local one with that on, goes straight; an
    /// indexer's own proxy wins; one that cannot be reached fails the search and backs the
    /// indexer off (429, as Prowlarr's `global down`).
    #[tokio::test]
    async fn the_global_proxy_carries_indexers_without_their_own() {
        use crate::proxy::{Global, Kind, Proxy, Shared, testing};
        let (base, _) = torznab_site(200, false).await;
        let site = base.trim_start_matches("http://").to_string();
        let (port, log, _) = testing::start(testing::Rules::default()).await;
        let global = |port: u16, bypass: &[&str], bypass_local: bool| Global {
            proxy: Arc::new(Proxy {
                kind: Kind::Http,
                host: "127.0.0.3".into(),
                port,
                username: String::new(),
                password: String::new(),
            }),
            bypass: bypass.iter().map(|b| b.to_string()).collect(),
            bypass_local,
        };
        let shared = Shared::from(Some(global(port, &[], false)));
        let cfg = torznab_indexer(base.clone(), false).indexer(1).expect("indexer").cfg.clone();
        let limits =
            crate::transport::Limits { spacing: Duration::from_millis(20), ..crate::transport::Limits::default() };
        let state = state_of(Indexer::with_limits(cfg.clone(), limits).globally(shared.clone()));
        let (status, feed) = get(&state, "/1/api?t=search&q=a&apikey=k").await;
        assert_eq!(status, StatusCode::OK, "{feed}");
        let token = feed.split("?link=").nth(1).and_then(|r| r.split("&amp;").next()).expect("download link");
        assert_eq!(
            download(&state, 1, &HashMap::from([("link".to_string(), token.to_string())])).await.status(),
            StatusCode::OK
        );
        let seen = log.lock().expect("log").clone();
        assert_eq!(seen.len(), 3, "caps, search and grab through it: {seen:?}");
        assert!(
            seen[0].starts_with(&format!("http GET http://{site}/api?t=caps"))
                && seen[1].starts_with(&format!("http GET http://{site}/api?t=search")),
            "{seen:?}"
        );
        for (i, g) in [global(port, &["127.0.0.*"], false), global(port, &["*.0.0.1"], false), global(port, &[], true)]
            .into_iter()
            .enumerate()
        {
            shared.set(Some(g.clone()));
            let (status, feed) = get(&state, &format!("/1/api?t=search&q=by{i}&apikey=k")).await;
            assert_eq!(status, StatusCode::OK, "{g:?}: {feed}");
            assert_eq!(log.lock().expect("log").len(), 3, "{g:?}: through the proxy");
        }
        shared.set(Some(global(port, &["127.0.0.2", "localhost"], false)));
        assert_eq!(get(&state, "/1/api?t=search&q=b&apikey=k").await.0, StatusCode::OK);
        assert_eq!(log.lock().expect("log").len(), 4, "not bypassed: through the proxy");
        let (own_port, own_log, _) = testing::start(testing::Rules::default()).await;
        let own = Proxy {
            kind: Kind::Http,
            host: "127.0.0.3".into(),
            port: own_port,
            username: String::new(),
            password: String::new(),
        };
        let owned = state_of(Indexer::with_limits(cfg.clone(), limits).globally(shared.clone()).through(Some(own)));
        assert_eq!(
            get(&owned, "/1/api?t=search&q=c&apikey=k").await.0,
            StatusCode::OK,
            "the indexer's own proxy wins over the global one"
        );
        assert_eq!(
            (log.lock().expect("log").len(), own_log.lock().expect("log").len()),
            (4, 2),
            "caps and search through its own"
        );
        shared.set(None);
        assert_eq!(get(&state, "/1/api?t=search&q=d&apikey=k").await.0, StatusCode::OK, "off: straight");
        assert_eq!(log.lock().expect("log").len(), 4);
        let closed = crate::REFUSING_PORT;
        shared.set(Some(global(closed, &[], false)));
        let (status, body) = get(&state, "/1/api?t=search&q=e&apikey=k").await;
        assert!(
            status == StatusCode::TOO_MANY_REQUESTS && body.contains("Indexer is disabled till"),
            "{status}: {body}"
        );
        let failed = state.indexer(1).expect("indexer").status(crate::indexer::UnixMs::now());
        assert!(
            failed
                .last_failure
                .as_ref()
                .is_some_and(|(_, why)| why.contains(&format!("cannot connect to the http proxy 127.0.0.3:{closed}"))),
            "{failed:?}"
        );
    }

    /// The GUI's login never touches the feeds: with the method `forms`, a user
    /// set and the login required, the feeds, `/api/v1`, the grabs and `/ping` answer exactly as
    /// with no login, the API key alone opening them (and its absence refusing them, as before),
    /// also with a login's cookie.
    #[tokio::test]
    async fn the_feeds_answer_the_same_under_a_login() {
        let (base, _) = torznab_site(200, false).await;
        let (plain, forms) = (torznab_indexer(base.clone(), false), torznab_indexer(base, false));
        {
            let mut s = forms.system.settings.lock().expect("settings");
            s.set(crate::settings::Name::AuthenticationMethod, "forms", crate::settings::Source::Api).expect("forms");
            s.set(crate::settings::Name::AuthenticationRequired, "enabled", crate::settings::Source::Api)
                .expect("enabled");
        }
        let hash = crate::auth::Hash::new("pw").expect("hash");
        forms.system.auth.set(Some(crate::auth::User { username: "me".into(), hash: Arc::new(hash) }));
        let opened = forms.system.auth.logins.open(forms.now(), false).expect("session");
        let cookie = format!("{}={}", crate::auth::logins::COOKIE, opened.cookie);
        for uri in [
            "/ping",
            "/1/api?t=caps&apikey=k",
            "/api/v1/indexer/1/newznab?t=caps&apikey=k",
            "/1/api?t=caps",
            "/1/api?t=search&q=x",
            "/api/v1/indexer?apikey=k",
            "/api/v1/indexer",
            "/1/download?link=x&apikey=k",
            "/1/download?link=x",
        ] {
            assert_eq!(get(&forms, uri).await, get(&plain, uri).await, "{uri}");
            assert_eq!(
                get_with(&forms, uri, &[("cookie", &cookie)]).await,
                get(&plain, uri).await,
                "{uri} with a login's cookie"
            );
        }
        assert_eq!(
            get_with(&forms, "/dredgr/v1/indexers", &[("cookie", &cookie)]).await.0,
            StatusCode::OK,
            "the cookie is good for the GUI's API"
        );
        forms
            .system
            .settings
            .lock()
            .expect("settings")
            .set(
                crate::settings::Name::AuthenticationRequired,
                "disabledForLocalAddresses",
                crate::settings::Source::Api,
            )
            .expect("local");
        let loopback = Some(std::net::IpAddr::from([127, 0, 0, 1]));
        for uri in [
            "/ping",
            "/1/api?t=caps&apikey=k",
            "/1/api?t=caps",
            "/1/api?t=search&q=x",
            "/api/v1/indexer",
            "/api/v1/indexer?apikey=k",
            "/1/download?link=x",
        ] {
            assert_eq!(get_from(&forms, uri, &[], loopback).await, get(&plain, uri).await, "{uri} from loopback");
        }
        assert_eq!(
            get_from(&forms, "/dredgr/v1/indexers", &[], loopback).await.0,
            StatusCode::OK,
            "local is good for the GUI's API"
        );
        let (plain_search, forms_search) =
            (get(&plain, "/1/api?t=search&q=x&apikey=k").await, get(&forms, "/1/api?t=search&q=x&apikey=k").await);
        assert_eq!((forms_search.0, plain_search.0), (StatusCode::OK, StatusCode::OK));
        assert!(forms_search.1.contains("<title>Show S01E01</title>"), "{}", forms_search.1);
    }

    /// Prowlarr's REST API under the URL base: the key first (401 with an empty body, also
    /// for a route not served), a JSON 404 naming what is served, a 405 naming the methods, HEAD
    /// and a trailing slash taken; the feed's route under `/api/v1` is still the feed's.
    #[tokio::test]
    async fn prowlarrs_api_routes_under_the_url_base() {
        use http_body_util::BodyExt as _;
        let mut s = torznab_indexer("http://127.0.0.1:9/".into(), false);
        Arc::get_mut(&mut s).expect("one owner").url_base = "/dredgr".into();
        assert_eq!(get(&s, "/dredgr/api/v1/tag").await, (StatusCode::UNAUTHORIZED, String::new()));
        assert_eq!(
            get(&s, "/dredgr/api/v1/system/status?apikey=wrong").await,
            (StatusCode::UNAUTHORIZED, String::new())
        );
        let (status, body) = get(&s, "/dredgr/api/v1/system/status/?apikey=k").await;
        let v: serde_json::Value = serde_json::from_str(&body).expect("JSON");
        assert_eq!(
            (status, v["urlBase"].as_str(), v["appName"].as_str()),
            (StatusCode::OK, Some("/dredgr"), Some("dredgr")),
            "{body}"
        );
        let (status, body) = get_with(&s, "/dredgr/api/v1/tag", &[("x-api-key", "k")]).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(
            body.contains("/api/v1/tag")
                && body.contains("GET /api/v1/system/status")
                && body.contains("/dredgr/dredgr/v1"),
            "{body}"
        );
        assert_eq!(get(&s, "/api/v1/system/status?apikey=k").await.0, StatusCode::NOT_FOUND, "outside the URL base");
        let (status, body) = get(&s, "/dredgr/api/v1/indexer/1/newznab?apikey=k").await;
        assert!(
            status == StatusCode::BAD_REQUEST && body.contains("Missing parameter (t)"),
            "the feed: {status} {body}"
        );
        for (method, uri, want) in [
            ("HEAD", "/dredgr/api", StatusCode::OK),
            ("HEAD", "/dredgr/ping", StatusCode::OK),
            ("POST", "/dredgr/api/v1/system/status", StatusCode::METHOD_NOT_ALLOWED),
        ] {
            let req = Request::builder()
                .method(method)
                .uri(uri)
                .header("x-api-key", "k")
                .body(http_body_util::Empty::<Bytes>::new())
                .expect("request");
            let r = handle(Arc::clone(&s), req).await;
            assert_eq!(r.status(), want, "{method} {uri}");
            if want == StatusCode::METHOD_NOT_ALLOWED {
                assert_eq!(r.headers().get("allow").and_then(|v| v.to_str().ok()), Some("GET"));
                let body = r.into_body().collect().await.expect("body").to_bytes();
                assert!(String::from_utf8_lossy(&body).contains("answers GET, not POST"));
            }
        }
    }

    /// Prowlarr's `POST /api/v1/indexer/testall`: each enabled indexer tested, 400 when
    /// one fails, with Prowlarr's validation failure naming why; `indexerstatus` then lists it.
    #[tokio::test]
    async fn prowlarrs_testall_reports_a_failing_indexer() {
        use http_body_util::BodyExt as _;
        let s = torznab_indexer("http://127.0.0.1:9/".into(), false);
        let req = Request::builder()
            .method("POST")
            .uri("/api/v1/indexer/testall")
            .header("x-api-key", "k")
            .body(http_body_util::Empty::<Bytes>::new())
            .expect("request");
        let r = handle(Arc::clone(&s), req).await;
        let status = r.status();
        let body: serde_json::Value =
            serde_json::from_slice(&r.into_body().collect().await.expect("body").to_bytes()).expect("JSON");
        assert_eq!(
            (status, body.as_array().map(Vec::len), &body[0]["isValid"]),
            (StatusCode::BAD_REQUEST, Some(1), &serde_json::json!(false)),
            "{body}"
        );
        let failure = &body[0]["validationFailures"][0];
        assert!(
            failure["errorMessage"].as_str().is_some_and(|m| !m.is_empty()) && failure["severity"] == "error",
            "{body}"
        );
        let (status, text) = get(&s, "/api/v1/indexerstatus?apikey=k").await;
        let v: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(
            (status, &v[0]["indexerId"], v[0]["initialFailure"].is_string()),
            (StatusCode::OK, &body[0]["id"], true),
            "{text}"
        );
    }

    /// A Generic Torznab indexer: its caps are fetched once, when first needed; the same
    /// search at two offsets is two requests to the site (the site pages itself), where a
    /// definition shares one run and answers the second page empty; the feed's link grabs the
    /// site's torrent through dredgr.
    #[tokio::test]
    async fn a_torznab_site_is_paged_by_the_site_and_grabbed() {
        use std::sync::atomic::Ordering::SeqCst;
        let (base, counts) = torznab_site(200, false).await;
        let state = torznab_indexer(base, false);
        let (status, caps) = get(&state, "/1/api?t=caps&apikey=k").await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            caps.contains("<category id=\"5000\" name=\"TV\" />")
                && caps.contains("<category id=\"105000\" name=\"TV\" />"),
            "{caps}"
        );
        let (first, second) = tokio::join!(
            get(&state, "/1/api?t=search&q=x&offset=0&limit=100&apikey=k"),
            get(&state, "/1/api?t=search&q=x&offset=100&limit=100&apikey=k")
        );
        assert_eq!((first.0, second.0), (StatusCode::OK, StatusCode::OK));
        assert_eq!(counts[1].load(SeqCst), 2, "one request per page");
        assert!(second.1.contains("<title>Show S01E01</title>"), "the second page is the site's: {}", second.1);
        assert_eq!(counts[0].load(SeqCst), 1, "caps fetches");
        let token = first.1.split("?link=").nth(1).and_then(|r| r.split("&amp;").next()).expect("download link");
        let r = download(&state, 1, &HashMap::from([("link".to_string(), token.to_string())])).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(r.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()), Some("application/x-bittorrent"));
        assert_eq!(r.headers().get(hyper::header::CONTENT_DISPOSITION), None, "no file name without `file`");
        assert_eq!(counts[2].load(SeqCst), 1, "the grab reached the site");
        let r = download(
            &state,
            1,
            &HashMap::from([("link".to_string(), token.to_string()), ("file".to_string(), "Show S01E01".to_string())]),
        )
        .await;
        assert_eq!(
            r.headers().get(hyper::header::CONTENT_DISPOSITION).and_then(|v| v.to_str().ok()),
            Some("attachment; filename=\"Show S01E01.torrent\"; filename*=UTF-8''Show%20S01E01.torrent"),
            "with the feed's `file` (the title), the file is named for a browser"
        );
    }

    /// A grab's file name as Prowlarr writes it (every value recorded by `cargo xt compare`:
    /// torrentrss, redacted, rutracker): a token bare, else quoted; anything not ASCII `_` in
    /// `filename`, whole in `filename*`.
    #[test]
    fn a_grab_is_named_as_prowlarr_names_it() {
        let named = |t: &str| disposition(t, ".torrent").and_then(|v| v.to_str().ok().map(str::to_string));
        assert_eq!(
            named("Some.Show.S01E01.720p.HDTV.x264-GRP").as_deref(),
            Some(
                "attachment; filename=Some.Show.S01E01.720p.HDTV.x264-GRP.torrent; filename*=UTF-8''Some.Show.S01E01.720p.HDTV.x264-GRP.torrent"
            )
        );
        assert_eq!(
            named("Caf\u{e9} & <Sp\u{e9}cial> \"Quoted\"\u{a0}S01E01").as_deref(),
            Some(
                "attachment; filename=\"Caf_ & <Sp_cial> \\\"Quoted\\\"_S01E01.torrent\"; filename*=UTF-8''Caf%C3%A9%20&%20%3CSp%C3%A9cial%3E%20%22Quoted%22%C2%A0S01E01.torrent"
            )
        );
        assert_eq!(
            named("Some Book: Part 2 by Author One, Author Two [ENG]").as_deref(),
            Some(
                "attachment; filename=\"Some Book: Part 2 by Author One, Author Two [ENG].torrent\"; filename*=UTF-8''Some%20Book%3A%20Part%202%20by%20Author%20One%2C%20Author%20Two%20%5BENG%5D.torrent"
            )
        );
        assert_eq!(
            named("\u{414}\u{44e}\u{43d}\u{430} / Dune (2021)").as_deref(),
            Some(
                "attachment; filename=\"____ / Dune (2021).torrent\"; filename*=UTF-8''%D0%94%D1%8E%D0%BD%D0%B0%20%2F%20Dune%20%282021%29.torrent"
            )
        );
    }

    /// `maxage`: the server drops releases published longer ago than that many days, for
    /// every kind of indexer (here a Generic Torznab feed, whose reader keeps them all), by the
    /// request path's clock; `maxage=0` drops nothing (as Prowlarr's).
    #[tokio::test]
    async fn maxage_drops_older_releases_for_every_indexer() {
        let (base, _) = torznab_site(200, false).await;
        let state = torznab_indexer(base, false);
        let published = dredgr_engine::date::days_from_civil(2026, 11, 10) * 86_400 + 10 * 3600;
        state.system.clock.set(published + 90_000);
        for (maxage, items) in [("", 1), ("&maxage=1", 0), ("&maxage=2", 1), ("&maxage=0", 1)] {
            let (status, body) = get(&state, &format!("/1/api?t=search&q=x{maxage}&apikey=k")).await;
            assert_eq!((status, body.matches("<item>").count()), (StatusCode::OK, items), "{maxage}: {body}");
        }
        for (age, items) in [(86_400, 1), (86_401, 0)] {
            state.system.clock.set(published + age);
            let (_, body) = get(&state, &format!("/1/api?t=search&q=y{age}&maxage=1&apikey=k")).await;
            assert_eq!(body.matches("<item>").count(), items, "{age} s old");
        }
    }

    /// The history: every query and grab counted against the limits is there,
    /// as it ended: who asked (the `User-Agent`'s product), what (the query as feed parameters,
    /// a grab's title), the releases or the failure with the site's status, which route asked,
    /// whether the site was asked or the search shared, and for a search that found nothing the
    /// site's answer without the indexer's secrets. Caps and refused requests are not.
    /// Read back through `GET /dredgr/v1/history`, filtered and paged.
    #[tokio::test]
    async fn the_history_has_every_counted_query_and_grab() {
        use crate::store::{Saver, Store, indexers::sync_file};
        use http_body_util::BodyExt as _;
        use serde_json::json;
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let dir = std::env::temp_dir().join(format!("dredgr-api-history-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let base = format!("http://{}/tz", listener.local_addr().expect("addr"));
        let site_base = base.clone();
        tokio::spawn(async move {
            loop {
                let (mut s, _) = listener.accept().await.expect("accept");
                let base = site_base.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        while let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let target =
                                String::from_utf8_lossy(&buf[..end]).split(' ').nth(1).unwrap_or("").to_string();
                            buf.drain(..end + 4);
                            let (status, ctype, body) = if target.contains("t=caps") {
                                (200, "text/xml", "<caps><searching><search available=\"yes\"/><tv-search available=\"yes\" supportedParams=\"q,season,ep\"/></searching><categories><category id=\"5000\" name=\"TV\"/></categories></caps>".to_string())
                            } else if target.contains("q=found") {
                                (
                                    200,
                                    "application/rss+xml",
                                    format!(
                                        "<rss version=\"2.0\"><channel><item><title>Show S01E02</title><guid>g1</guid><pubDate>Tue, 10 Nov 2026 10:00:00 +0000</pubDate><enclosure url=\"{base}/download/1.torrent\" length=\"5\" type=\"application/x-bittorrent\"/><category>5000</category></item></channel></rss>"
                                    ),
                                )
                            } else if target.contains("q=fail") {
                                (503, "text/plain", "down".to_string())
                            } else if target.starts_with("/tz/api?") {
                                (200, "application/rss+xml; charset=utf-8", "<rss version=\"2.0\"><channel><title>none for site-KEY-123</title></channel></rss>".to_string())
                            } else if target == "/tz/download/1.torrent" {
                                (200, "application/x-bittorrent", "d4:infod6:lengthi1eee".to_string())
                            } else {
                                (404, "text/plain", String::new())
                            };
                            let answer = format!(
                                "HTTP/1.1 {status} X\r\ncontent-type: {ctype}\r\ncontent-length: {}\r\n\r\n{body}",
                                body.len()
                            );
                            if s.write_all(answer.as_bytes()).await.is_err() {
                                return;
                            }
                        }
                        match s.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                });
            }
        });
        let tz = crate::config::TorznabConfig {
            api_path: "/api".into(),
            api_key: Some("site-KEY-123".into()),
            ..Default::default()
        };
        let cfg = crate::config::IndexerConfig {
            id: 1,
            name: "tz".into(),
            definition: None,
            torznab: Some(tz),
            native: None,
            newznab: None,
            base_url: base,
            settings: Vec::new(),
            request_timeout_s: None,
            tags: Vec::new(),
            sync_profile: 1,
            options: Default::default(),
            source: Default::default(),
        };
        let store = Store::open(&dir).expect("open");
        let stored = store.call(move |c| Ok(sync_file(c, &[cfg]).expect("sync").0)).await.expect("store");
        let saver = Saver::new(store.clone());
        let limits =
            crate::transport::Limits { spacing: Duration::from_millis(5), ..crate::transport::Limits::default() };
        let ix =
            Indexer::with_limits(stored.into_iter().next().expect("indexer"), limits).saving(&saver, None, None, None);
        let system = System { store: Some(store.clone()), saver: Some(Arc::clone(&saver)), ..System::default() };
        let state = Arc::new(State {
            config: Current::new(Snapshot { indexers: HashMap::from([(1, Arc::new(ix))]) }),
            system,
            ..Arc::try_unwrap(torznab_indexer(String::new(), false)).ok().expect("state")
        });
        let ask = |uri: &str, agent: Option<&str>| {
            let mut req = Request::builder().uri(uri).header("host", "localhost:9696");
            if let Some(a) = agent {
                req = req.header("user-agent", a);
            }
            let req = req.body(http_body_util::Empty::<Bytes>::new()).expect("request");
            let state = Arc::clone(&state);
            async move {
                let r = handle(state, req).await;
                let status = r.status();
                (
                    status,
                    String::from_utf8(r.into_body().collect().await.expect("body").to_bytes().to_vec()).expect("UTF-8"),
                )
            }
        };

        assert_eq!(ask("/1/api?t=caps&apikey=k", Some("Sonarr/4")).await.0, StatusCode::OK);
        let (status, found) =
            ask("/1/api?t=tvsearch&q=found&season=1&ep=2&cat=5000&apikey=k", Some("Sonarr/4.0.9.2244 (ubuntu 24.04)"))
                .await;
        assert_eq!(status, StatusCode::OK, "{found}");
        assert_eq!(
            ask("/api/v1/indexer/1/newznab?t=search&cat=5000&apikey=k", Some("Radarr/5.2")).await.0,
            StatusCode::OK
        );
        let link =
            found.split("<link>").nth(1).and_then(|l| l.split("</link>").next()).expect("link").replace("&amp;", "&");
        let grab = link.split_once("localhost:9696").expect("ours").1.to_string();
        assert_eq!(ask(&grab, Some("Sonarr/4")).await.0, StatusCode::OK);
        assert_eq!(
            ask("/1/download?link=nothing&file=x", None).await.0,
            StatusCode::NOT_FOUND,
            "a grab with a token of no link: refused, not counted"
        );
        let (a, b) =
            tokio::join!(ask("/1/api?t=search&q=found&apikey=k", None), ask("/1/api?t=search&q=found&apikey=k", None));
        assert_eq!(
            (a.0, b.0),
            (StatusCode::OK, StatusCode::OK),
            "two identical searches at once: the site asked once, for both"
        );
        let (status, part) = ask("/dredgr/v1/search?query=found%20again&apikey=k", Some("curl/8.5.0")).await;
        assert_eq!(status, StatusCode::OK, "{part}");
        // A failure puts the indexer in back-off: Prowlarr's 429 at once.
        assert_eq!(ask("/1/api?t=search&q=fail&apikey=k", None).await.0, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(
            ask("/1/api?t=search&q=found&apikey=k", None).await.0,
            StatusCode::TOO_MANY_REQUESTS,
            "in back-off now: refused, not counted"
        );

        let (status, page) = ask("/dredgr/v1/history?apikey=k", None).await;
        assert_eq!(status, StatusCode::OK, "{page}");
        let page: serde_json::Value = serde_json::from_str(&page).expect("JSON");
        let mut entries = page["entries"].as_array().expect("entries").clone();
        let mut pair: Vec<String> =
            entries.drain(2..4).map(|e| format!("{} {} {}", e["query"], e["upstream"], e["results"])).collect();
        pair.sort();
        assert_eq!(
            pair,
            ["\"t=search&q=found\" \"asked\" 1", "\"t=search&q=found\" \"shared\" 1"],
            "the shared pair: which of the two asked the site is the race's"
        );
        let row = |e: &serde_json::Value| {
            (
                e["event"].clone(),
                e["route"].clone(),
                e["source"].clone(),
                e["query"].clone(),
                e["successful"].clone(),
                e["results"].clone(),
                e["upstream"].clone(),
                e["error"].clone(),
                e["status"].clone(),
            )
        };
        assert_eq!(
            entries.iter().map(row).collect::<Vec<_>>(),
            vec![
                (
                    json!("query"),
                    json!("feed"),
                    json!(""),
                    json!("t=search&q=fail"),
                    json!(false),
                    json!(null),
                    json!("asked"),
                    json!("site answered HTTP 503"),
                    json!(503)
                ),
                (
                    json!("query"),
                    json!("search"),
                    json!("curl"),
                    json!("t=search&q=found+again"),
                    json!(true),
                    json!(1),
                    json!("asked"),
                    json!(null),
                    json!(null)
                ),
                (
                    json!("grab"),
                    json!("feed"),
                    json!("Sonarr"),
                    json!("Show S01E02"),
                    json!(true),
                    json!(null),
                    json!("asked"),
                    json!(null),
                    json!(null)
                ),
                (
                    json!("rss"),
                    json!("feed"),
                    json!("Radarr"),
                    json!("t=search&cat=5000"),
                    json!(true),
                    json!(0),
                    json!("asked"),
                    json!(null),
                    json!(null)
                ),
                (
                    json!("query"),
                    json!("feed"),
                    json!("Sonarr"),
                    json!("t=tvsearch&q=found&cat=5000&season=1&ep=2"),
                    json!(true),
                    json!(1),
                    json!("asked"),
                    json!(null),
                    json!(null)
                ),
            ],
            "{page}"
        );
        assert_eq!(
            (page["next"].clone(), page["prev"].clone(), page["total"].clone()),
            (json!(null), json!(null), json!(7))
        );
        assert_eq!(
            entries[3]["answer"],
            json!({ "status": 200, "contentType": "application/rss+xml; charset=utf-8", "bytes": 80, "excerpt": "<rss version=\"2.0\"><channel><title>none for <redacted></title></channel></rss>" }),
            "the empty answer, its key left out"
        );
        assert!(
            entries.iter().enumerate().all(|(i, e)| i == 3 || e["answer"].is_null()),
            "only the empty answer's is kept"
        );
        let ids: Vec<i64> =
            page["entries"].as_array().expect("entries").iter().map(|e| e["id"].as_i64().expect("id")).collect();
        assert!(ids.windows(2).all(|w| w[0] > w[1]), "newest first: {ids:?}");

        let ids_of = |page: &str| -> (Vec<i64>, serde_json::Value) {
            let v: serde_json::Value = serde_json::from_str(page).expect("JSON");
            (
                v["entries"].as_array().expect("entries").iter().map(|e| e["id"].as_i64().expect("id")).collect(),
                v["next"].clone(),
            )
        };
        assert_eq!(ids_of(&ask("/dredgr/v1/history?apikey=k&events=grab,rss", None).await.1).0, [ids[4], ids[5]]);
        assert_eq!(ids_of(&ask("/dredgr/v1/history?apikey=k&successful=false", None).await.1).0, [ids[0]]);
        assert_eq!(ids_of(&ask("/dredgr/v1/history?apikey=k&indexerIds=2", None).await.1).0, Vec::<i64>::new());
        assert_eq!(ids_of(&ask("/dredgr/v1/history?apikey=k&source=Radarr", None).await.1).0, [ids[5]]);
        assert_eq!(ids_of(&ask("/dredgr/v1/history?apikey=k&source=curl,Radarr", None).await.1).0, [ids[1], ids[5]]);
        assert_eq!(
            ids_of(&ask("/dredgr/v1/history?apikey=k&source=radarr", None).await.1).0,
            Vec::<i64>::new(),
            "by case, as given"
        );
        assert!(ids_of(&ask("/dredgr/v1/history?apikey=k&source=", None).await.1).0.contains(&ids[0]), "no User-Agent");
        let paged = |page: &str| -> (Vec<i64>, serde_json::Value, serde_json::Value, serde_json::Value) {
            let v: serde_json::Value = serde_json::from_str(page).expect("JSON");
            (ids_of(page).0, v["next"].clone(), v["prev"].clone(), v["total"].clone())
        };
        let at = |q: String| async move { paged(&ask(&format!("/dredgr/v1/history?apikey=k&{q}"), None).await.1) };
        assert_eq!(at("limit=4".into()).await, (ids[..4].to_vec(), json!(ids[3]), json!(null), json!(7)));
        assert_eq!(
            at(format!("limit=4&before={}", ids[3])).await,
            (ids[4..].to_vec(), json!(null), json!(ids[4]), json!(7)),
            "the last page, not full"
        );
        assert_eq!(
            at(format!("limit=4&after={}", ids[4])).await,
            (ids[..4].to_vec(), json!(ids[3]), json!(null), json!(7)),
            "back to the newest"
        );
        assert_eq!(
            at(format!("limit=2&after={}", ids[6])).await,
            (ids[4..6].to_vec(), json!(ids[5]), json!(ids[4]), json!(7)),
            "the two just after it"
        );
        assert_eq!(
            at(format!("limit=4&before={}&source=Sonarr", ids[3])).await,
            (vec![ids[4], ids[6]], json!(null), json!(null), json!(2)),
            "nothing newer of Sonarr's"
        );
        for bad in [
            "events=search",
            "limit=0",
            "limit=1001",
            "before=x",
            "after=x",
            "before=9&after=1",
            "successful=yes",
            "indexerIds=a",
        ] {
            assert_eq!(
                ask(&format!("/dredgr/v1/history?apikey=k&{bad}"), None).await.0,
                StatusCode::BAD_REQUEST,
                "{bad}"
            );
        }

        let (status, stats) = ask("/dredgr/v1/stats?apikey=k", None).await;
        assert_eq!(status, StatusCode::OK, "{stats}");
        let stats: serde_json::Value = serde_json::from_str(&stats).expect("JSON");
        let counts = |e: &serde_json::Value| {
            (
                e["count"].as_u64().expect("count"),
                e["failed"].as_u64().expect("failed"),
                e["averageMs"].is_u64(),
                e["p95Ms"].is_u64(),
            )
        };
        let ix = &stats["indexers"][0];
        assert_eq!(
            (
                stats["indexers"].as_array().map(Vec::len),
                ix["indexerId"].clone(),
                ix["name"].clone(),
                stats["since"].clone()
            ),
            (Some(1), json!(1), json!("tz"), json!(null)),
            "{stats}"
        );
        assert_eq!(
            (counts(&ix["queries"]), counts(&ix["rss"]), counts(&ix["grabs"])),
            ((5, 1, true, true), (1, 0, true, true), (1, 0, true, true))
        );
        type Counts = (u64, u64, bool, bool);
        let by_source = |list: &serde_json::Value| -> Vec<(String, Counts, u64, u64)> {
            list.as_array()
                .expect("sources")
                .iter()
                .map(|s| {
                    (
                        s["source"].as_str().expect("source").to_string(),
                        counts(&s["queries"]),
                        s["rss"]["count"].as_u64().expect("rss"),
                        s["grabs"]["count"].as_u64().expect("grabs"),
                    )
                })
                .collect()
        };
        let want = vec![
            ("".to_string(), (3, 1, true, true), 0, 0),
            ("Radarr".into(), (0, 0, false, false), 1, 0),
            ("Sonarr".into(), (1, 0, true, true), 0, 1),
            ("curl".into(), (1, 0, true, true), 0, 0),
        ];
        assert_eq!(by_source(&ix["sources"]), want, "{stats}");
        assert_eq!(by_source(&stats["sources"]), want, "one indexer: the same over all");
        let (status, early) =
            ask("/dredgr/v1/stats?apikey=k&since=1970-01-01T00:00:00Z&until=1970-01-02T00:00:00%2B01:00", None).await;
        assert_eq!(status, StatusCode::OK, "{early}");
        let early: serde_json::Value = serde_json::from_str(&early).expect("JSON");
        assert_eq!(
            (early["since"].clone(), early["until"].clone(), early["indexers"].clone(), early["sources"].clone()),
            (json!("1970-01-01T00:00:00Z"), json!("1970-01-01T23:00:00Z"), json!([]), json!([]))
        );
        for bad in ["since=yesterday", "until=2026-11-18", "since=2100-01-01T00:00:00Z", "indexerIds=x"] {
            assert_eq!(
                ask(&format!("/dredgr/v1/stats?apikey=k&{bad}"), None).await.0,
                StatusCode::BAD_REQUEST,
                "{bad}"
            );
        }

        let req = Request::builder()
            .uri("/dredgr/v1/metrics?apikey=k")
            .header("host", "localhost:9696")
            .body(http_body_util::Empty::<Bytes>::new())
            .expect("request");
        let r = handle(Arc::clone(&state), req).await;
        assert_eq!(
            (r.status(), r.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok())),
            (StatusCode::OK, Some("text/plain; version=0.0.4; charset=utf-8")),
            "counted for the metrics endpoint, the back-off read at the scrape"
        );
        let text = String::from_utf8(r.into_body().collect().await.expect("body").to_bytes().to_vec()).expect("UTF-8");
        for line in [
            "dredgr_indexer_info{indexer=\"1\",name=\"tz\"} 1",
            "dredgr_indexer_requests_total{indexer=\"1\",event=\"query\",outcome=\"success\"} 4",
            "dredgr_indexer_requests_total{indexer=\"1\",event=\"query\",outcome=\"failure\"} 1",
            "dredgr_indexer_requests_total{indexer=\"1\",event=\"rss\",outcome=\"success\"} 1",
            "dredgr_indexer_requests_total{indexer=\"1\",event=\"grab\",outcome=\"success\"} 1",
            "dredgr_indexer_request_duration_seconds_count{indexer=\"1\",event=\"query\"} 5",
            "dredgr_indexer_failing{indexer=\"1\"} 1",
            "dredgr_indexer_enabled{indexer=\"1\"} 1",
        ] {
            assert!(text.lines().any(|l| l == line), "missing {line:?} in\n{text}");
        }
        let backoff = text
            .lines()
            .find_map(|l| l.strip_prefix("dredgr_indexer_backoff_seconds{indexer=\"1\"} "))
            .and_then(|v| v.parse::<u64>().ok());
        assert!(backoff.is_some_and(|s| s > 0), "in back-off: {backoff:?}");
        let cache =
            text.lines().find_map(|l| l.strip_prefix("dredgr_store_cache_bytes ")).and_then(|v| v.parse::<u64>().ok());
        assert!(cache.is_some_and(|b| b > 4096), "the store's cache: {cache:?}");
        assert_eq!(ask("/dredgr/v1/metrics", None).await.0, StatusCode::UNAUTHORIZED, "the key is needed");
        store.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Redirect on: a Generic Torznab grab answers 301 to the site's link, no body, the
    /// site not asked; the same link a grab with it off fetches. Counted as a grab.
    #[tokio::test]
    async fn a_torznab_grab_with_redirect_on_sends_the_app_to_the_site() {
        use std::sync::atomic::Ordering::SeqCst;
        let (base, counts) = torznab_site(200, false).await;
        let options = crate::config::IndexerOptions { redirect: Some(true), grab_limit: Some(1), ..Default::default() };
        let state = torznab_indexer_with(base.clone(), false, Duration::from_millis(20), options);
        let (_, feed) = get(&state, "/1/api?t=search&q=x&apikey=k").await;
        let token = feed.split("?link=").nth(1).and_then(|r| r.split("&amp;").next()).expect("download link");
        let link = HashMap::from([("link".to_string(), token.to_string())]);
        let r = download(&state, 1, &link).await;
        assert_eq!(r.status(), StatusCode::MOVED_PERMANENTLY);
        assert_eq!(r.headers()[LOCATION], format!("{base}/download/1.torrent").as_str());
        assert_eq!(r.headers().get(CONTENT_TYPE), None);
        assert_eq!(counts[2].load(SeqCst), 0, "the site is not asked");
        assert_eq!(
            download(&state, 1, &link).await.status(),
            StatusCode::TOO_MANY_REQUESTS,
            "counted against the grab limit"
        );
    }

    /// A `Location` carries every link: bytes a header cannot hold as text are percent-encoded,
    /// the rest kept as written.
    #[test]
    fn a_location_keeps_the_link_and_encodes_what_a_header_cannot_hold() {
        assert_eq!(location("magnet:?xt=urn:btih:a&dn=b%20c"), "magnet:?xt=urn:btih:a&dn=b%20c");
        assert_eq!(location("http://s/dl/a b\u{e9}.torrent?x=1\t"), "http://s/dl/a%20b%C3%A9.torrent?x=1%09");
    }

    /// The first search of a Generic Torznab indexer goes right after the caps fetch it needed, as
    /// Prowlarr sends the two; the search after it waits out the host's spacing again.
    #[tokio::test]
    async fn a_torznab_search_follows_its_caps_fetch_at_once() {
        use std::sync::atomic::Ordering::SeqCst;
        let spacing = Duration::from_millis(600);
        let (base, counts) = torznab_site(200, false).await;
        let state = torznab_indexer_spaced(base, false, spacing);
        let t0 = std::time::Instant::now();
        let (status, feed) = get(&state, "/1/api?t=search&q=x&apikey=k").await;
        assert_eq!(status, StatusCode::OK, "{feed}");
        assert_eq!((counts[0].load(SeqCst), counts[1].load(SeqCst)), (1, 1), "caps, search");
        assert!(t0.elapsed() < spacing / 2, "caps and search back to back: {:?}", t0.elapsed());
        let t1 = std::time::Instant::now();
        let (status, _) = get(&state, "/1/api?t=search&q=y&apikey=k").await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            t0.elapsed() >= spacing && t1.elapsed() >= spacing / 2,
            "the next search keeps the spacing: {:?}",
            t0.elapsed()
        );
    }

    /// A Generic Newznab indexer: its feed is Newznab's (namespace, `newznab:attr`, nzb
    /// enclosures, no torrent attributes even where the site states seeders; dated by
    /// `usenetdate`), and a grab redirects to the site's nzb.
    #[tokio::test]
    async fn a_newznab_site_answers_newznab_items_and_nzb_grabs() {
        use std::sync::atomic::Ordering::SeqCst;
        let (base, counts) = torznab_site(200, true).await;
        let state = torznab_indexer(base.clone(), true);
        let (status, feed) = get(&state, "/1/api?t=search&q=x&apikey=k").await;
        assert_eq!(status, StatusCode::OK, "{feed}");
        assert!(
            feed.contains("xmlns:newznab=\"http://www.newznab.com/DTD/2010/feeds/attributes/\">")
                && !feed.contains("torznab"),
            "{feed}"
        );
        assert!(
            feed.contains("length=\"5\" type=\"application/x-nzb\" />")
                && feed.contains("<newznab:attr name=\"category\" value=\"5000\" />"),
            "{feed}"
        );
        assert!(feed.contains("<pubDate>Mon, 09 Nov 2026 22:00:00 +0000</pubDate>"), "{feed}");
        for torrent_only in ["seeders", "peers", "infohash", "volumefactor", "\"tag\""] {
            assert!(!feed.contains(torrent_only), "{torrent_only}: {feed}");
        }
        let token = feed.split("?link=").nth(1).and_then(|r| r.split("&amp;").next()).expect("download link");
        let r = download(&state, 1, &HashMap::from([("link".to_string(), token.to_string())])).await;
        // A Usenet grab always redirects to the site's nzb (Prowlarr's).
        assert_eq!(r.status(), StatusCode::MOVED_PERMANENTLY);
        assert_eq!(r.headers()[LOCATION], format!("{base}/download/1.nzb").as_str());
        assert_eq!(
            (counts[0].load(SeqCst), counts[1].load(SeqCst), counts[2].load(SeqCst)),
            (1, 1, 0),
            "caps, search; the nzb not fetched"
        );
    }

    /// A caps fetch that fails is a site failure: back-off (Prowlarr's 429 answer), nothing sent
    /// while it lasts, and the caps are not kept, so they are fetched again afterwards.
    #[tokio::test]
    async fn a_failed_caps_fetch_backs_off() {
        use std::sync::atomic::Ordering::SeqCst;
        let (base, counts) = torznab_site(404, false).await;
        let state = torznab_indexer(base, false);
        let (status, body) = get(&state, "/1/api?t=search&q=x&apikey=k").await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
        assert!(body.contains("due to recent failures"), "{body}");
        let (status, _) = get(&state, "/1/api?t=caps&apikey=k").await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!((counts[0].load(SeqCst), counts[1].load(SeqCst)), (1, 0), "caps fetches and searches sent");
        assert!(state.indexer(1).expect("indexer").ready().await.is_err(), "failed caps are not kept");
    }

    /// Await every future, in order (no `futures` dependency for one test helper).
    async fn futures_join_all<F: Future + Send + 'static>(fs: Vec<F>) -> Vec<F::Output>
    where
        F::Output: Send,
    {
        let handles: Vec<_> = fs.into_iter().map(tokio::spawn).collect();
        let mut out = Vec::new();
        for h in handles {
            out.push(h.await.expect("task"));
        }
        out
    }

    #[test]
    fn form_decoding() {
        assert_eq!(form_decode("a+b%26c%3d"), "a b&c=");
        assert_eq!(form_decode("%C3%A9%"), "é%");
        assert_eq!(form_decode("01/15"), "01/15");
        assert_eq!(
            form_decode("a%FFb%C3"),
            "a\u{FFFD}b\u{FFFD}",
            "bytes that are not UTF-8 become U+FFFD, the rest kept (taken without a copy)"
        );
        let p = params(Some("T=tvsearch&q=The+Show&ep=01%2F15&q=second&flag&%51=x&AP%49KEY=k"));
        assert_eq!(p["t"], "tvsearch");
        assert_eq!(p["q"], "The Show");
        assert_eq!(p["ep"], "01/15");
        assert_eq!(p["flag"], "");
        assert_eq!(p["apikey"], "k", "names are lower-cased after decoding; the first value of a name wins");
        assert_eq!(p.len(), 5);
        assert!(params(None).is_empty() && params(Some("&&")).is_empty());
    }
}
