//! One configured indexer: its compiled definition, session, back-off and in-flight searches.
//!
//! - The definition is compiled once, in the background after start or on the first request
//!   that needs it; requests wait on that one compilation.
//! - Identical searches share one run while it is in flight and for [`HOST_SPACING`](crate::transport::HOST_SPACING) after it
//!   finished: three apps asking for the same RSS page at once cause one upstream
//!   request, where Prowlarr sends three, 2 s apart.
//! - A failed search puts the indexer in back-off, as Prowlarr does (measured): the first failure
//!   for 60 s, an upstream 429 for the next step of the ladder at or above its `Retry-After`
//!   (1 h without one; a date is read as the seconds until it, as Prowlarr does).
//!   While in back-off every request, caps included, is answered at once with Prowlarr's signal
//!   and nothing is sent upstream: also the searches already waiting for their turn at the site
//!   end at once, unsent (Prowlarr sends them all, 2 s apart).
//! - One login at a time: searches and grabs run on copies of the session, and when several
//!   find it ended at once, one logs in and the others take the session it got (Prowlarr logs
//!   in once per search, and never for a grab).
//! - The session's cookies are saved to the store whenever they change, without the search
//!   waiting ([`crate::store::sessions::Saver`]), and the indexer starts with them after a
//!   restart, as Prowlarr does.
//! - A Generic Torznab or Newznab indexer has no definition: its caps are fetched
//!   from the site when
//!   the indexer is first needed and kept (not stored: a restart fetches them again);
//!   a failed fetch is a failure like a search's and is tried again after the back-off. Searches
//!   go to the site as `dredgr_engine::newznab` plans them, with paging (`offset`) passed on.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dredgr_engine::date::{Clock, Timestamp};
use dredgr_engine::definition::Privacy;
use dredgr_engine::login::Session;
use dredgr_engine::newznab::{self, FeedError};
use dredgr_engine::release::Releases;
use dredgr_engine::search::{CompiledDefinition, Config, Grabbed, Outcome, Query, Run, SearchError, Step};
use tokio::sync::OnceCell;
use tokio::time::Instant;

use crate::config::IndexerConfig;
use crate::history::Glimpse;
use crate::limits::{Refused, Use, Uses};
use crate::transport::{GRAB_RETRIES_5XX, Limits, RETRIES_5XX, SendTimes, Stop, Transport, TransportError, host_of};

/// The back-off ladder in seconds: each failure (a search's, a caps fetch's or a test's) takes
/// the indexer one step up, each success one step down. Measured in Prowlarr 2.7.0 (`cargo xtask
/// compare ladder`): 60, 300, 900, 1800 and 3600 s for failures in a row, each after the
/// last back-off ran out or during it (a test); 300 s and 1 h for an upstream 429. The
/// steps above, 3, 6, 12 and 24 h, the last one kept for every failure after, were measured on
/// the stepped clock (`compare ladder long`).
pub const LADDER: [u64; 10] = [0, 60, 300, 900, 1800, 3600, 10_800, 21_600, 43_200, 86_400];

/// For this long after dredgr starts a failure backs off at the first step at most, as Prowlarr
/// does (measured): a site that fails while the machine's network is still coming up is
/// not left alone for long.
pub const GRACE_S: i64 = 900;

/// Unix seconds until which failures do not climb the ladder ([`start_grace`]); none until set,
/// as in tests.
static GRACE_UNTIL: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(i64::MIN);

/// Start the window after start in which failures do not climb the ladder ([`GRACE_S`]).
pub fn start_grace(started: SystemTime) {
    let at = started.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    GRACE_UNTIL.store(at + GRACE_S, std::sync::atomic::Ordering::Relaxed);
}

/// Whether `now` (unix seconds) is in the window after start ([`GRACE_S`]).
pub fn in_grace(now: i64) -> bool {
    now < GRACE_UNTIL.load(std::sync::atomic::Ordering::Relaxed)
}

/// A captcha waiting for the user's answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Captcha {
    /// Names this captcha: its page, cookies and image (32 hex digits of their SHA-256). An
    /// answer is taken only for the captcha still waiting under the id the user was shown.
    pub id: String,
    /// The image's `Content-Type` as the site sent it.
    pub content_type: String,
    pub image: Vec<u8>,
}

impl Captcha {
    fn of(session: &Session) -> Option<Captcha> {
        let image = session.captcha()?;
        let mut d = ring::digest::Context::new(&ring::digest::SHA256);
        session.captcha_identity(|part| {
            d.update(&(part.len() as u64).to_le_bytes());
            d.update(part);
        });
        let id = d.finish().as_ref()[..16].iter().map(|b| format!("{b:02x}")).collect();
        Some(Captcha { id, content_type: image.content_type.clone(), image: image.data.clone() })
    }
}

/// Why a search failed, in the terms the server answers with.
#[derive(Clone, Debug)]
pub struct Failure {
    pub message: String,
    /// The site answered 429; its `Retry-After` in seconds, if it sent one.
    pub upstream_429: Option<Option<u64>>,
    /// The definition cannot be run by this version of dredgr; not the site's fault, so no
    /// back-off.
    pub unsupported: bool,
    /// Not sent because of dredgr's own queue (too long for the deadline, or the indexer went
    /// into back-off meanwhile): not the site's doing, so no back-off is recorded.
    pub local: bool,
    /// The site's status in the answer that ended the run (a definition's request answered
    /// other than the definition takes, or a grab's link), when one did: a grab's 404 or 410
    /// means the release is gone, not that the site fails.
    pub status: Option<u16>,
    /// A grab's failure Prowlarr does not back off for: the release's, not the site's (a
    /// download block found no link on its page, observed `dl-login-away-*`), or a
    /// native tracker's login refused during a grab (observed, AnimeZ `grab-login-fails`: the
    /// next search is sent). No back-off.
    pub no_backoff: bool,
    /// The run's login was refused by the site (wrong credentials, as it says).
    pub login_rejected: bool,
}

impl Failure {
    pub fn new(message: impl Into<String>) -> Failure {
        Failure {
            message: message.into(),
            upstream_429: None,
            unsupported: false,
            local: false,
            status: None,
            no_backoff: false,
            login_rejected: false,
        }
    }

    fn transport(e: TransportError) -> Failure {
        let local = matches!(e, TransportError::NoTurn | TransportError::Stopped);
        Failure { local, ..Failure::new(e.to_string()) }
    }

    /// A Torznab site's answer that could not be used. `retry_after` is the site's
    /// `Retry-After` when it answered 429. `Request limit reached` backs off an hour, as
    /// Prowlarr does (observed: `Retry-After: 3600`).
    fn feed(e: FeedError, retry_after: Option<Option<u64>>) -> Failure {
        let upstream_429 = match e {
            FeedError::RequestLimit => Some(Some(3600)),
            FeedError::Status(429) => Some(retry_after.flatten()),
            _ => None,
        };
        let status = match e {
            FeedError::Status(s) => Some(s),
            _ => None,
        };
        Failure { upstream_429, status, ..Failure::new(e.to_string()) }
    }
}

pub type SearchResult = Result<Releases, Failure>;

/// Where a search's time went inside dredgr, for the `Server-Timing` answer header.
#[derive(Clone, Copy, Debug, Default)]
pub struct SearchTimes {
    /// From asking for the search to its task running.
    pub hop: Duration,
    /// The transport's share: waiting for turns, heads, bodies, attempts.
    pub send: SendTimes,
    /// The engine's steps: rendering requests, reading answers, building releases.
    pub engine: Duration,
}

/// A finished search as the flight shares it.
pub struct Searched {
    pub result: SearchResult,
    pub times: SearchTimes,
    /// When the search task finished, to time the hop back to each waiting handler.
    pub done: std::time::Instant,
    /// A search that found nothing: the site's last answer, for the history.
    pub answer: Option<Box<crate::history::Glimpse>>,
}

/// What runs an indexer's searches.
#[allow(
    clippy::large_enum_variant,
    reason = "one per indexer, in its `Ready`'s `Arc`: a box would add a pointer on every definition search's way"
)]
pub enum Engine {
    /// A definition, compiled, with the indexer's settings.
    Definition { def: CompiledDefinition, config: Config },
    /// A Generic Torznab or Newznab site, with the caps it sent.
    Torznab(newznab::Indexer),
    /// A native tracker (`dredgr-native`) with its settings.
    Native(dredgr_native::Native),
}

/// What is compiled (or, for Torznab, fetched) once per indexer.
pub struct Ready {
    pub engine: Engine,
    /// The caps document dredgr answers for this indexer.
    pub caps: String,
    /// The site's base URL with a trailing slash: links under it are sealed without it.
    pub sitelink: String,
    pub privacy: Option<Privacy>,
    /// Why the engine cannot run this definition yet, if it cannot.
    pub unsupported: Option<String>,
    /// Spacing between requests to the site: Prowlarr's 2 s, or the definition's larger delay.
    pub gap: Duration,
    /// Values never written to an error answer ([`Indexer::redact`]): the definition's
    /// text and password settings as set, of [`SECRET_MIN`] bytes or more.
    pub secrets: Vec<String>,
    /// The same values of any length, hidden from the log while this lives.
    pub hidden: crate::log::hide::Hidden,
}

/// An indexer's back-off and what its status shows; kept in the store across restarts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Backoff {
    /// The step on [`LADDER`].
    pub level: usize,
    /// When the back-off ends, to the millisecond (its `Retry-After` is never short).
    pub until: Option<UnixMs>,
    /// Unix seconds of the first failure since the site last answered.
    pub failing_since: Option<i64>,
    /// The last failure: unix seconds and why, its secrets redacted.
    pub last: Option<(i64, String)>,
}

impl Backoff {
    /// Back off after a failure of the site at `now`; `grace` while dredgr has just started
    /// ([`GRACE_S`]).
    fn fail(&mut self, f: &Failure, now: UnixMs, grace: bool) {
        let secs = match f.upstream_429 {
            // Observed: Retry-After 120 gave 300, none gave 3600.
            Some(Some(after)) => {
                let step = LADDER.iter().position(|&s| s >= after).unwrap_or(LADDER.len() - 1);
                self.level = self.level.max(step);
                LADDER[step]
            }
            Some(None) => {
                self.level = self.level.max(5);
                LADDER[5]
            }
            // Measured: inside the grace after start the first step again and again, the step
            // kept; past it one step up per failure.
            None if grace => {
                self.level = self.level.max(1);
                LADDER[self.level]
            }
            None => {
                self.level = (self.level + 1).min(LADDER.len() - 1);
                LADDER[self.level]
            }
        };
        self.until = Some(now.plus_s(secs));
    }
}

/// An indexer's health as the API shows it: what the back-off and the last
/// failures say. Times are unix seconds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// Until when the indexer is in back-off, if it is now.
    pub disabled_until: Option<i64>,
    /// The first failure since the site last answered; none once it answers.
    pub failing_since: Option<i64>,
    /// The last failure (kept after the site answers again) and why.
    pub last_failure: Option<(i64, String)>,
    /// When the site last answered: not kept across starts.
    pub last_success: Option<i64>,
}

/// The indexer's session and how many logins have stored one, so that a search can tell whether
/// another search logged in since it took its copy.
#[derive(Default)]
struct Shared {
    session: Session,
    logins: u64,
}

struct Flight {
    result: OnceCell<Arc<Searched>>,
    finished: Mutex<Option<Instant>>,
}

pub struct Indexer {
    pub id: u32,
    pub name: String,
    pub cfg: IndexerConfig,
    /// A definition's compilation (its error kept: it will not change), or a Torznab site's
    /// caps (only once fetched: a failed fetch is tried again).
    ready: OnceCell<Result<Arc<Ready>, String>>,
    /// The definition file as it was when compiled (none: it could not be looked at), set with
    /// `ready`: a file changed since is taken by an indexer made anew
    /// ([`Indexer::definition_changed`]).
    compiled_from: std::sync::OnceLock<Option<Stamp>>,
    session: Mutex<Shared>,
    /// Held by the search that is logging in; searches that find the session ended wait here
    /// and then take the session it got, when it got one.
    login: tokio::sync::Mutex<()>,
    backoff: Mutex<Backoff>,
    /// Fired whenever a failure is recorded: searches waiting for their turn check the back-off.
    failed: tokio::sync::Notify,
    flights: Mutex<HashMap<Query, Arc<Flight>>>,
    transport: Transport,
    /// A Generic Torznab or Newznab site's API key (as written and URL-encoded); a definition's
    /// secrets are its `Ready`'s.
    secrets: Vec<String>,
    /// That key, of any length, hidden from the log while this lives.
    _hidden: crate::log::hide::Hidden,
    /// Where the session and the back-off go when they change; none in tests
    /// that do not save.
    saver: Option<Arc<crate::store::Saver>>,
    /// The digest the session is bound to; none for Generic sites (no session).
    session_digest: Option<[u8; 32]>,
    /// The queries and grabs counted against the limits (`crate::limits`): shared with the
    /// indexer that replaces this one after an API change, so a search still running on this one
    /// counts there too.
    uses: Arc<Mutex<Uses>>,
    /// Whether the last search that worked left out rows it could not read (definitions and
    /// native trackers): named by the `indexersLeavingRowsOut` health check, so a definition or
    /// native tracker that reads only some of a site's rows is seen, not only logged. Not kept
    /// across starts.
    pub(crate) left_out: std::sync::atomic::AtomicBool,
    /// Unix seconds of the last request the site answered (a search, caps, a grab, a test); 0:
    /// none since dredgr started. In memory only: a healthy success saves nothing.
    last_success: std::sync::atomic::AtomicI64,
}

/// Drop the flights finished longer than `window` ago (their results are shared no more): the
/// transport's spacing, [`HOST_SPACING`](crate::transport::HOST_SPACING) unless a test set a shorter one.
fn forget_finished(flights: &mut HashMap<Query, Arc<Flight>>, window: Duration) {
    flights.retain(|_, f| f.finished.lock().expect("flight lock").is_none_or(|t| t.elapsed() < window));
}

pub fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// A point in time in unix milliseconds: what the back-off keeps and is asked at, so the time
/// left it tells the apps (`Retry-After`) is never short of the time it holds: an app that
/// retries a second early meets another 429.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct UnixMs(pub i64);

impl UnixMs {
    /// The system's time now.
    pub fn now() -> UnixMs {
        UnixMs(SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64))
    }

    /// The start of unix second `s`.
    pub const fn from_s(s: i64) -> UnixMs {
        UnixMs(s.saturating_mul(1000))
    }

    /// The unix second this falls in.
    pub const fn s(self) -> i64 {
        self.0.div_euclid(1000)
    }

    /// This plus `secs` seconds.
    pub const fn plus_s(self, secs: u64) -> UnixMs {
        UnixMs(self.0.saturating_add((secs as i64).saturating_mul(1000)))
    }

    /// Whole seconds from `self` to `end`, rounded up (a part of a second counts as one).
    pub const fn secs_to(self, end: UnixMs) -> u64 {
        let ms = end.0.saturating_sub(self.0);
        if ms > 0 { (ms as u64).div_ceil(1000) } else { 0 }
    }
}

/// The clock the request path reads for the indexers' windows (back-off, limits) and the
/// relative dates of a search: the system's, unless a test set it (the replays of Prowlarr's
/// recordings on its stepped clock). One relaxed load a read.
#[derive(Debug)]
pub struct ServiceClock(std::sync::atomic::AtomicI64);

impl Default for ServiceClock {
    fn default() -> ServiceClock {
        ServiceClock(std::sync::atomic::AtomicI64::new(i64::MIN))
    }
}

impl ServiceClock {
    /// Unix seconds now.
    pub fn now(&self) -> i64 {
        self.now_ms().s()
    }

    /// Now, to the millisecond (the back-off's clock).
    pub fn now_ms(&self) -> UnixMs {
        match self.0.load(std::sync::atomic::Ordering::Relaxed) {
            i64::MIN => UnixMs::now(),
            t => UnixMs(t),
        }
    }

    /// Hold the clock at the start of unix second `t` (tests).
    pub fn set(&self, t: i64) {
        self.0.store(UnixMs::from_s(t).0, std::sync::atomic::Ordering::Relaxed);
    }
}

impl Indexer {
    pub fn new(cfg: IndexerConfig) -> Indexer {
        let limits = Limits { fixed: cfg.request_timeout_s.map(Duration::from_secs), ..Limits::default() };
        Indexer::with_limits(cfg, limits)
    }

    /// An indexer whose transport cuts attempts at these limits (tests use short ones).
    pub fn with_limits(cfg: IndexerConfig, limits: Limits) -> Indexer {
        let mut secrets = Vec::new();
        let key = cfg.generic().and_then(|(g, _)| g.api_key.as_deref());
        if let Some(key) = key.filter(|k| k.len() >= SECRET_MIN) {
            add_secret(&mut secrets, key);
        }
        let hidden = crate::log::hide::hide(key);
        Indexer {
            id: cfg.id,
            name: cfg.name.clone(),
            cfg,
            ready: OnceCell::new(),
            compiled_from: std::sync::OnceLock::new(),
            session: Mutex::new(Shared::default()),
            login: tokio::sync::Mutex::new(()),
            backoff: Mutex::new(Backoff::default()),
            failed: tokio::sync::Notify::new(),
            flights: Mutex::new(HashMap::new()),
            transport: Transport::new(limits),
            secrets,
            _hidden: hidden,
            saver: None,
            session_digest: None,
            uses: Arc::default(),
            left_out: std::sync::atomic::AtomicBool::new(false),
            last_success: std::sync::atomic::AtomicI64::new(0),
        }
    }

    /// Whether the last search that worked left out rows it could not read.
    pub fn left_out_rows(&self) -> bool {
        self.left_out.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The same, starting with the session `cookies` (none for a Generic site) and the
    /// back-off and status `backoff` saved before, when there are any, and saving both
    /// through `saver` from now on.
    pub fn saving(
        mut self,
        saver: &Arc<crate::store::Saver>,
        cookies: Option<crate::store::sessions::Cookies>,
        backoff: Option<Backoff>,
        uses: Option<Uses>,
    ) -> Indexer {
        self.saver = Some(Arc::clone(saver));
        self.session_digest = crate::store::sessions::credentials(&self.cfg);
        if let Some(cookies) = cookies.filter(|_| self.session_digest.is_some()) {
            let session = Session::from_cookies(cookies);
            self.hide_session(&session);
            self.session.get_mut().expect("session lock").session = session;
        }
        if let Some(b) = backoff {
            *self.backoff.get_mut().expect("backoff lock") = b;
        }
        if let Some(u) = uses {
            self.uses = Arc::new(Mutex::new(u));
        }
        self
    }

    /// The same, taking over from `old`, the indexer it replaces after an API change:
    /// its back-off (a site that asked to be left alone is left alone; the test action resets
    /// it) and, when the session is bound to the same values, its session
    /// (otherwise the new values log in afresh: cookies of one account never search as another).
    pub fn continuing(mut self, old: &Indexer) -> Indexer {
        {
            *self.backoff.get_mut().expect("backoff lock") = old.backoff.lock().expect("backoff lock").clone();
        }
        self.uses = Arc::clone(&old.uses);
        *self.last_success.get_mut() = old.last_success.load(std::sync::atomic::Ordering::Relaxed);
        let same = crate::store::sessions::credentials(&self.cfg);
        if same.is_some() && same == crate::store::sessions::credentials(&old.cfg) {
            let cookies = old.session.lock().expect("session lock").session.cookies().to_vec();
            let session = Session::from_cookies(cookies);
            self.hide_session(&session);
            self.session.get_mut().expect("session lock").session = session;
        }
        self
    }

    /// Hand the session and the back-off as they stand to the store: for an indexer that took
    /// over ([`Indexer::continuing`]) from one tested before it was saved, which saved nothing
    /// (the token of the add's login is kept, as Prowlarr keeps it).
    pub fn save_now(&self) {
        {
            let shared = self.session.lock().expect("session lock");
            if !shared.session.cookies().is_empty() {
                self.save_session(&shared.session);
            }
        }
        let b = self.backoff.lock().expect("backoff lock");
        if *b != Backoff::default() {
            self.save_backoff(&b);
        }
    }

    /// `text` with the indexer's secrets (its API key, its definition's text and password
    /// settings) replaced by `<redacted>`: for every line logged about the indexer and every error
    /// answered for it, whatever the site or the engine put in the message (a redirect's
    /// `Location`, a URL with a passkey, a login form echoed back). Borrowed when nothing is found.
    pub fn redact<'a>(&self, text: &'a str) -> std::borrow::Cow<'a, str> {
        let compiled = self.ready.get().and_then(|r| r.as_ref().ok()).map_or(&[][..], |r| &r.secrets[..]);
        let mut out = std::borrow::Cow::Borrowed(text);
        for s in self.secrets.iter().chain(compiled) {
            if out.contains(s.as_str()) {
                out = std::borrow::Cow::Owned(out.replace(s.as_str(), "<redacted>"));
            }
        }
        out
    }

    /// The same, its connections under the service's certificate validation setting.
    pub fn validating(mut self, validation: impl Into<crate::tls::Shared>) -> Indexer {
        self.transport = self.transport.validating(validation);
        self
    }

    /// The same, the global proxy carrying its requests when no proxy of its own does.
    pub fn globally(mut self, global: crate::proxy::Shared) -> Indexer {
        self.transport = self.transport.globally(global);
        self
    }

    /// The same, its requests (searches, logins, grabs, caps) going through `proxy`; none:
    /// straight to the site.
    pub fn through(mut self, proxy: Option<crate::proxy::Proxy>) -> Indexer {
        self.transport = self.transport.through(proxy);
        self
    }

    /// The same, carried as `by` says: through its proxy, past a bot check by
    /// its FlareSolverr.
    pub fn by(self, by: crate::proxy::Carriage) -> Indexer {
        self.through(by.proxy).solving(by.solver)
    }

    /// The same, a site's bot check passed with `solver`; none: not.
    pub fn solving(mut self, solver: Option<crate::solver::Solver>) -> Indexer {
        self.transport = self.transport.solving(solver);
        self
    }

    /// The solver that gets its requests past a site's bot check.
    pub fn solver(&self) -> Option<&crate::solver::Solver> {
        self.transport.solver()
    }

    /// Reach its site (the base URL) through `proxy` as its requests would, without sending
    /// one (the proxy test; [`Transport::reach`]): with an HTTP proxy and a plain site,
    /// the status of the proxy's answer to `HEAD`.
    pub async fn reach_through(
        &self,
        proxy: &crate::proxy::Proxy,
    ) -> Result<Option<u16>, crate::transport::TransportError> {
        let site_requests_go_to = match self.ready().await {
            Ok(r) if !self.is_generic() => r.sitelink.clone(),
            _ => self.cfg.base_url.clone(),
        };
        self.transport.trying(proxy.clone()).reach(&site_requests_go_to).await
    }

    /// The proxy its requests go through; none: straight to the site.
    pub fn proxy(&self) -> Option<&crate::proxy::Proxy> {
        self.transport.proxy()
    }

    /// The compiled definition, compiling it on a blocking thread the first time.
    /// A Torznab indexer is ready only once its caps were fetched ([`Indexer::ready_for`]).
    pub async fn ready(&self) -> Result<Arc<Ready>, String> {
        if let Some(id) = &self.cfg.native {
            return self
                .ready
                .get_or_init(|| async { native_ready(id, &self.cfg.base_url, &self.cfg.settings, &self.transport) })
                .await
                .clone();
        }
        let Some(path) = self.cfg.definition.clone() else {
            return self
                .ready
                .get()
                .cloned()
                .unwrap_or_else(|| Err("the site's caps have not been fetched yet".to_string()));
        };
        self.ready
            .get_or_init(|| async {
                let base = self.cfg.base_url.clone();
                let settings = self.cfg.settings.clone();
                let spacing = self.transport.spacing();
                let (stamp, ready) =
                    tokio::task::spawn_blocking(move || (Stamp::of(&path), compile(&path, &base, &settings, spacing)))
                        .await
                        .unwrap_or_else(|e| (None, Err(format!("compilation panicked: {e}"))));
                let _ = self.compiled_from.set(stamp);
                if let Ok(Engine::Definition { def, .. }) = ready.as_deref().map(|r| &r.engine) {
                    self.transport.accept_certificates(crate::tls::thumbprints(&def.definition.certificates));
                }
                ready
            })
            .await
            .clone()
    }

    /// Whether the definition file changed since it was compiled (a refresh wrote it, or a user
    /// edited a custom one): a stat. False before the compilation and while the file cannot be
    /// looked at (gone, or being replaced: the running definition stays until a file is there).
    pub fn definition_changed(&self) -> bool {
        match (&self.cfg.definition, self.compiled_from.get()) {
            (Some(path), Some(from)) => Stamp::of(path).is_some_and(|now| Some(now) != *from),
            _ => false,
        }
    }

    /// The least time between two requests to the site (before a definition's own delay).
    pub fn spacing(&self) -> Duration {
        self.transport.spacing()
    }

    /// A Generic Torznab or Newznab indexer's base URL with a trailing slash, as its links are
    /// sealed.
    pub fn torznab_sitelink(&self) -> String {
        let mut base = self.cfg.base_url.clone();
        if !base.ends_with('/') {
            base.push('/');
        }
        base
    }

    /// Whether this is a Generic Torznab or Newznab indexer (a site that pages and searches
    /// itself, with caps of its own).
    pub fn is_generic(&self) -> bool {
        self.cfg.generic().is_some()
    }

    /// Whether the indexer's releases are nzb files (Generic Newznab, a native Usenet tracker).
    pub fn is_usenet(&self) -> bool {
        self.cfg.usenet()
    }

    /// Whether the indexer's kind honours the redirect option: Generic Torznab and Newznab, as
    /// Prowlarr's `supportsRedirect`; a definition's grabs go through dredgr whatever it
    /// says.
    pub fn supports_redirect(&self) -> bool {
        self.is_generic()
    }

    /// Whether a grab answers with a redirect to the site's link instead of fetching it.
    pub fn redirects(&self) -> bool {
        self.supports_redirect() && self.cfg.options.redirect_on(self.is_usenet())
    }

    /// What runs the indexer's searches: the compiled definition, or for Torznab the caps,
    /// fetched from the site the first time (one fetch at a time; nothing is sent while the
    /// indexer is in back-off, unless `heed` is false: the test action, which asks the site
    /// whatever the back-off says). A failure is not recorded here: the caller records it.
    pub async fn ready_for(
        &self,
        ctx: &crate::api::State,
        deadline: Instant,
        heed: bool,
    ) -> Result<Arc<Ready>, Failure> {
        let Some((tz, protocol)) = self.cfg.generic() else {
            return self.ready().await.map_err(|e| Failure { unsupported: true, ..Failure::new(e) });
        };
        let ready = self
            .ready
            .get_or_try_init(|| async {
                if heed && self.disabled(ctx.now_ms()).is_some() {
                    return Err(Failure { local: true, ..Failure::new("not sent: the indexer is in back-off") });
                }
                let settings = newznab::Settings {
                    protocol,
                    base_url: self.cfg.base_url.clone(),
                    api_path: tz.api_path.clone(),
                    api_key: tz.api_key.clone(),
                    additional: tz.additional_parameters.clone(),
                };
                let req = settings.caps_request();
                let host = host_of(&req.url).ok_or_else(|| Failure {
                    unsupported: true,
                    ..Failure::new(format!("base URL {} is not an absolute URL", self.cfg.base_url))
                })?;
                let stopped = || heed && self.disabled(ctx.now_ms()).is_some();
                let stop = Stop { wake: &self.failed, stopped: &stopped };
                let gap = self.transport.spacing();
                let mut times = SendTimes::default();
                let resp = self
                    .transport
                    .send(&ctx.hosts, gap, &req, deadline, Some(&stop), &mut times)
                    .await
                    .map_err(Failure::transport)?;
                let retry = retry_of(&resp);
                let caps = newznab::Caps::parse(&resp, &req.url, protocol).map_err(|e| Failure::feed(e, retry))?;
                // The search that needed the caps goes right after them, as Prowlarr sends the two,
                // unless another request queued for the host meanwhile.
                if let Some(left) = times.left_turn {
                    ctx.hosts.give_back(host, left);
                }
                let mut doc = String::new();
                crate::torznab::write_torznab_caps(&mut doc, &caps);
                let sitelink = self.torznab_sitelink();
                // Prowlarr calls every Generic Torznab and Newznab indexer private (observed in its
                // feeds).
                let engine = Engine::Torznab(newznab::Indexer { settings, caps });
                Ok(Ok(Arc::new(Ready {
                    engine,
                    caps: doc,
                    sitelink,
                    privacy: Some(Privacy::Private),
                    unsupported: None,
                    gap,
                    secrets: Vec::new(),
                    hidden: crate::log::hide::hide([""; 0]),
                })))
            })
            .await?;
        ready.clone().map_err(|e| Failure { unsupported: true, ..Failure::new(e) })
    }

    /// What runs the indexer's searches if it is ready now (compiled, or a Generic site's caps
    /// fetched), without compiling or asking the site.
    pub fn ready_now(&self) -> Option<Arc<Ready>> {
        self.ready.get().and_then(|r| r.as_ref().ok()).cloned()
    }

    /// Close idle connections to the site that are past their time or closed by it, and forget
    /// the searches finished longer than [`HOST_SPACING`](crate::transport::HOST_SPACING) ago,
    /// which a search drops only when the indexer is next searched. Run by `main`'s sweep. How
    /// many connections closed.
    pub fn close_idle(&self, now: Instant) -> usize {
        {
            let mut flights = self.flights.lock().expect("flights lock");
            forget_finished(&mut flights, self.transport.spacing());
            if flights.is_empty() {
                flights.shrink_to_fit();
            }
        }
        self.transport.close_idle(now)
    }

    /// Searches in flight or finished within [`HOST_SPACING`](crate::transport::HOST_SPACING) (tests).
    #[cfg(test)]
    pub(crate) fn flights_kept(&self) -> usize {
        self.flights.lock().expect("flights lock").len()
    }

    /// The session's cookies as they stand (tests).
    #[cfg(test)]
    pub(crate) fn session_cookies(&self) -> Vec<(String, String)> {
        self.session.lock().expect("session lock").session.cookies().to_vec()
    }

    /// Seconds left in back-off (a part of one counted whole) and the unix second it ends in,
    /// if the indexer is in back-off now.
    pub fn disabled(&self, now: UnixMs) -> Option<(u64, i64)> {
        let b = self.backoff.lock().expect("backoff lock");
        b.until.filter(|&u| u > now).map(|u| (now.secs_to(u), u.s()))
    }

    /// The indexer's health now ([`Status`]).
    pub fn status(&self, now: UnixMs) -> Status {
        let b = self.backoff.lock().expect("backoff lock");
        let ok = self.last_success.load(std::sync::atomic::Ordering::Relaxed);
        Status {
            disabled_until: b.until.filter(|&u| u > now).map(UnixMs::s),
            failing_since: b.failing_since,
            last_failure: b.last.clone(),
            last_success: (ok > 0).then_some(ok),
        }
    }

    /// Note that the site answered at `now`. The indexer list is told on the first
    /// success since the start, then on the first in each new minute of the clock (it shows
    /// minutes): never a read of the list per search, and a site in steady use still told.
    fn note_success(&self, now: UnixMs) {
        let s = now.s().max(1);
        let before = self.last_success.swap(s, std::sync::atomic::Ordering::Relaxed);
        if before / 60 != s / 60
            && let Some(saver) = &self.saver
        {
            saver.events().changed(&[crate::events::List::Indexers]);
        }
    }

    /// Note a failure that is the site's or the definition's (not dredgr's own queue's) for the
    /// status; returns the lock for the back-off to go on with.
    fn note_failure(&self, f: &Failure, now: UnixMs) -> std::sync::MutexGuard<'_, Backoff> {
        let why = self.redact(&f.message).into_owned();
        let mut b = self.backoff.lock().expect("backoff lock");
        b.failing_since.get_or_insert(now.s());
        b.last = Some((now.s(), why));
        b
    }

    /// Whether the indexer's query or grab limit refuses a request at `now` (`crate::limits`);
    /// nothing is locked when no limit is set.
    pub fn over_limit(&self, kind: Use, now: i64) -> Option<Refused> {
        let o = &self.cfg.options;
        let set = match kind {
            Use::Query => o.query_limit.is_some(),
            Use::Grab => o.grab_limit.is_some(),
        };
        if !set {
            return None;
        }
        self.uses.lock().expect("uses lock").refused(kind, now, o)
    }

    /// Count a query or grab that ended at `at` against the limits, whether one is set or not
    /// (one set later counts the past); handed to the store for the next idle sweep to write.
    pub fn count(&self, kind: Use, at: i64) {
        self.uses.lock().expect("uses lock").note(kind, at);
        if let Some(saver) = &self.saver {
            saver.save_use(self.id, kind, at);
        }
    }

    /// Hand a query's or grab's history entry to the store; never waits for it. Call
    /// where the request is counted ([`Indexer::count`]).
    pub fn remember(&self, entry: crate::history::Entry) {
        if crate::log::enabled(crate::log::Level::Debug) {
            crate::log!(Debug, "{}", self.entry_line(&entry));
        }
        if let Some(saver) = &self.saver {
            saver.save_history(entry);
        }
    }

    /// A history entry as a `debug` line. Out of line: it costs the request path
    /// nothing at other levels.
    #[cold]
    fn entry_line(&self, e: &crate::history::Entry) -> String {
        use crate::history::What;
        let what = match &e.what {
            What::Query(q) => crate::history::query_text(q),
            What::Title(t) => t.clone(),
        };
        let outcome = match (&e.error, e.results) {
            (Some(why), _) => format!("failed: {why}"),
            (None, Some(n)) => format!("{n} release(s)"),
            (None, None) => "handed out".into(),
        };
        let source = if e.source.is_empty() { "-" } else { e.source.as_str() };
        format!(
            "indexer {} ({}): {} {what:?} from {source} ({}): {outcome} in {} ms, site {}",
            self.id,
            self.name,
            e.event.word(),
            e.route.word(),
            e.elapsed_ms,
            e.upstream.word()
        )
    }

    /// The uses counted now (tests, and the store's tests).
    pub fn uses(&self) -> Uses {
        self.uses.lock().expect("uses lock").clone()
    }

    /// Record a search's (or a caps fetch's) outcome in the back-off.
    pub fn record(&self, result: &SearchResult, now: UnixMs) {
        self.record_outcome(result.as_ref().map(|_| ()), now);
    }

    /// [`Indexer::record`] for any request's outcome (a search's or a grab's).
    fn record_outcome(&self, result: Result<(), &Failure>, now: UnixMs) {
        match result {
            Ok(()) => {
                self.note_success(now);
                let mut b = self.backoff.lock().expect("backoff lock");
                let healthy = b.level == 0 && b.failing_since.is_none();
                if !healthy {
                    // Measured: a success steps the ladder down by one (Prowlarr gave
                    // 1800 s again to a failure after a success that followed an 1800 s back-off).
                    b.level -= b.level.min(1);
                    b.failing_since = None;
                    self.save_backoff(&b);
                }
            }
            Err(f) if f.local => {}
            Err(f) if f.unsupported => {
                let b = self.note_failure(f, now);
                self.save_backoff(&b);
            }
            Err(f) => {
                let mut b = self.note_failure(f, now);
                b.fail(f, now, in_grace(now.s()));
                self.save_backoff(&b);
                drop(b);
                self.failed.notify_waiters();
            }
        }
    }

    /// Hand the back-off and status to the store (called under the back-off lock, so the saves
    /// keep the order of the changes); never waits for it.
    fn save_backoff(&self, b: &Backoff) {
        if let Some(saver) = &self.saver {
            saver.save_status(self.id, b.clone());
        }
    }

    /// The test action: the search an app's RSS check sends (`t=search`, no
    /// terms), on the indexer's session, sent whatever the back-off says and shared with no other
    /// search; its outcome put into the back-off ([`Indexer::record_test`]).
    pub async fn test(&self, ctx: &crate::api::State, deadline: Instant) -> SearchResult {
        let query = Query { kind: dredgr_engine::search::SearchType::Search, ..Query::default() };
        let result = self.run(ctx, &query, deadline, &mut SearchTimes::default(), &mut Glimpse::default(), false).await;
        self.record_test(&result, ctx.now_ms());
        result
    }

    /// Record a test's outcome in the back-off as Prowlarr's test does (observed, `cargo xtask
    /// login test-`, `cargo xtask compare test` and `compare ladder`): a working site ends the
    /// back-off (and steps the ladder down, as any success); a failure counts as a search's, one
    /// step up even when the test was sent during a back-off (Prowlarr gave 900 s to a test that
    /// failed in a 300 s back-off). A site that answers with no releases worked: unlike
    /// Prowlarr, which backs off then too, that is not a failure.
    pub fn record_test(&self, result: &SearchResult, now: UnixMs) {
        match result {
            // A feed the site served that dredgr will not add: the site answered.
            Ok(_) | Err(Failure { no_backoff: true, .. }) => {
                if result.is_ok() {
                    self.note_success(now);
                }
                let mut b = self.backoff.lock().expect("backoff lock");
                if b.level > 0 || b.until.is_some() || b.failing_since.is_some() {
                    b.level -= b.level.min(1);
                    b.until = None;
                    b.failing_since = None;
                    self.save_backoff(&b);
                }
            }
            Err(_) => self.record(result, now),
        }
    }

    /// The captcha waiting for an answer in the indexer's session: kept by the
    /// last login that met one (a search, a test, a grab) or by [`Indexer::fetch_captcha`];
    /// none once answered. Asks nothing of the site.
    pub fn captcha(&self) -> Option<Captcha> {
        Captcha::of(&self.session.lock().expect("session lock").session)
    }

    /// Whether a captcha waits in the session ([`Indexer::captcha`] without building it).
    pub fn captcha_waits(&self) -> bool {
        self.session.lock().expect("session lock").session.captcha().is_some()
    }

    /// Whether the indexer's login can show a captcha (a definition's `form` login with
    /// `login.captcha`, a native tracker that says so); None until it is compiled.
    pub fn takes_captcha(&self) -> Option<bool> {
        let ready = self.ready_now()?;
        Some(match &ready.engine {
            Engine::Definition { def, .. } => def
                .definition
                .login
                .as_ref()
                .is_some_and(|l| l.captcha.is_some() && l.method.as_deref() == Some("form")),
            Engine::Native(native) => native.takes_captcha(),
            Engine::Torznab(_) => false,
        })
    }

    /// Fetch the login page and the captcha it shows now, as Prowlarr's `checkCaptcha` does:
    /// kept in the indexer's session in place of any kept before, for the next login to submit
    /// with the answer. Its cookies are left as they were; the back-off neither stops it nor
    /// records it (a user's action, as the test). None: the page shows no captcha
    /// this time (it is kept all the same, and the next login submits it, as Prowlarr's).
    pub async fn fetch_captcha(&self, ctx: &crate::api::State, deadline: Instant) -> Result<Option<Captcha>, Failure> {
        let ready = self.ready_for(ctx, deadline, false).await?;
        let (mut session, mut seen) = self.session_copy();
        let clock = Clock { now: Timestamp(ctx.now()), zone: &ctx.zone };
        let unsupported = || Failure { unsupported: true, ..Failure::new("this indexer's login shows no captcha") };
        match &ready.engine {
            Engine::Definition { def, config } => {
                let mut run = def.captcha(config, &mut session, clock);
                self.drive(
                    ctx,
                    &mut run,
                    ready.gap,
                    deadline,
                    &mut seen,
                    &mut SearchTimes::default(),
                    &mut Glimpse::default(),
                    false,
                    RETRIES_5XX,
                )
                .await?;
            }
            Engine::Native(native) => {
                let mut run = native.captcha(&mut session, clock).ok_or_else(unsupported)?;
                self.drive(
                    ctx,
                    &mut run,
                    ready.gap,
                    deadline,
                    &mut seen,
                    &mut SearchTimes::default(),
                    &mut Glimpse::default(),
                    false,
                    RETRIES_5XX,
                )
                .await?;
            }
            Engine::Torznab(_) => return Err(unsupported()),
        }
        // Into the session as it stands now, whatever another run stored meanwhile: the page
        // the user is shown is the one the next login sends.
        let mut shared = self.session.lock().expect("session lock");
        if let Some(p) = session.take_pending() {
            shared.session.keep_pending(p);
        }
        Ok(Captcha::of(&shared.session))
    }

    /// Answer the waiting captcha if it is the one the user saw (`id`, [`Captcha::id`]); the
    /// next login sends the answer with that captcha's page. Err: another captcha
    /// waits (the one given, a search met a new one meanwhile) or none does (None).
    pub fn answer_captcha(&self, id: &str, answer: &str) -> Result<(), Option<Captcha>> {
        let mut shared = self.session.lock().expect("session lock");
        match Captcha::of(&shared.session) {
            Some(c) if c.id == id => {
                shared.session.answer_captcha(answer);
                Ok(())
            }
            other => Err(other),
        }
    }

    /// A new indexer of the same configuration and transport settings, continuing from this
    /// one ([`Indexer::continuing`]): what a Generic site's test runs on, so its caps are
    /// fetched again (they are otherwise kept until a restart).
    pub fn renewed(&self) -> Indexer {
        let mut ix = Indexer::with_limits(self.cfg.clone(), Limits::default());
        ix.transport = self.transport.fresh();
        ix.saver = self.saver.clone();
        ix.session_digest = self.session_digest;
        ix.continuing(self)
    }

    /// Run a search, sharing it with identical searches in flight or just finished. The flag
    /// says whether this call ran it (rather than sharing another call's run).
    ///
    /// The flight is looked up when this is called, not when first polled (callers await it at
    /// once). Not an `async fn`: one keeps its arguments for its whole life, and the two queries
    /// would then sit in the future, and be copied with it, until the end.
    pub fn search(
        self: &Arc<Self>,
        ctx: &Arc<crate::api::State>,
        query: Query,
        key: Query,
        deadline: Instant,
    ) -> impl Future<Output = (Arc<Searched>, bool)> + Send + use<> {
        let flight = {
            let mut flights = self.flights.lock().expect("flights lock");
            forget_finished(&mut flights, self.transport.spacing());
            flights
                .entry(key)
                .or_insert_with(|| Arc::new(Flight { result: OnceCell::new(), finished: Mutex::new(None) }))
                .clone()
        };
        let me = Arc::clone(self);
        let ctx = Arc::clone(ctx);
        let query = Box::new(query);
        async move {
            let f = Arc::clone(&flight);
            let mut led = false;
            let led_ref = &mut led;
            let searched = flight
                .result
                .get_or_init(|| async move {
                    *led_ref = true;
                    let asked = std::time::Instant::now();
                    // Run on its own task, so a client that hangs up does not cancel a search that
                    // other clients share or that will be reused.
                    let task = tokio::spawn(async move {
                        let mut times = SearchTimes { hop: asked.elapsed(), ..SearchTimes::default() };
                        let mut last = Glimpse::default();
                        let result = me.run(&ctx, &query, deadline, &mut times, &mut last, true).await;
                        me.record(&result, ctx.now_ms());
                        *f.finished.lock().expect("flight lock") = Some(Instant::now());
                        let answer =
                            (result.as_ref().is_ok_and(Releases::is_empty) && last.status != 0).then(|| Box::new(last));
                        Arc::new(Searched { result, times, done: std::time::Instant::now(), answer })
                    });
                    task.await.unwrap_or_else(|e| {
                        let result = Err(Failure::new(format!("search task failed: {e}")));
                        Arc::new(Searched {
                            result,
                            times: SearchTimes::default(),
                            done: std::time::Instant::now(),
                            answer: None,
                        })
                    })
                })
                .await
                .clone();
            (searched, led)
        }
    }

    /// One search. `heed`: whether the back-off stops it (false only for the test action).
    /// `last`: the site's last answer, taken in as it comes (status 0 while none came).
    ///
    /// Releases older than `maxage` days are dropped here, for every kind of indexer, as
    /// Prowlarr does (observed for a definition, Generic Torznab and Torrent RSS); dated by the
    /// clock at the end of the search.
    async fn run(
        &self,
        ctx: &crate::api::State,
        query: &Query,
        deadline: Instant,
        times: &mut SearchTimes,
        last: &mut Glimpse,
        heed: bool,
    ) -> SearchResult {
        let mut result = self.run_any(ctx, query, deadline, times, last, heed).await;
        if let Ok(releases) = &mut result {
            after_search(releases, query, Timestamp(ctx.now()));
            releases.shrink_to_fit();
        }
        result
    }

    async fn run_any(
        &self,
        ctx: &crate::api::State,
        query: &Query,
        deadline: Instant,
        times: &mut SearchTimes,
        last: &mut Glimpse,
        heed: bool,
    ) -> SearchResult {
        let ready = self.ready_for(ctx, deadline, heed).await?;
        if let Some(why) = &ready.unsupported {
            return Err(Failure {
                unsupported: true,
                ..Failure::new(format!("dredgr cannot run this definition yet: {why}"))
            });
        }
        let (def, config) = match &ready.engine {
            Engine::Definition { def, config } => (def, config),
            Engine::Torznab(tz) => {
                return self.run_torznab(ctx, tz, ready.gap, query, deadline, times, last, heed).await;
            }
            Engine::Native(native) => {
                return Box::pin(self.run_native(ctx, native, ready.gap, query, deadline, times, last, heed)).await;
            }
        };
        let (mut session, mut seen) = self.session_copy();
        let before = session.clone();
        let clock = Clock { now: Timestamp(ctx.now()), zone: &ctx.zone };
        let outcome = {
            let t = std::time::Instant::now();
            let mut run = def.search(config, &mut session, query, clock);
            times.engine += t.elapsed();
            self.drive(ctx, &mut run, ready.gap, deadline, &mut seen, times, last, heed, RETRIES_5XX).await
        };
        self.keep_session(session, &before, seen);
        outcome.map(|o| self.releases_of(o))
    }

    /// A search's releases. Rows the engine or a native tracker left out because they could not
    /// be read, while the answer's others could: the search answers the rest; the user sees why
    /// in the log and which indexer in the health checks.
    fn releases_of(&self, o: dredgr_engine::search::Outcome) -> Releases {
        self.left_out.store(o.unread.is_some(), std::sync::atomic::Ordering::Relaxed);
        if let Some(u) = &o.unread {
            let (s, was) = if u.rows == 1 { ("", "was") } else { ("s", "were") };
            crate::log!(
                Warn,
                "indexer {} ({}): {} row{s} of the site's answer could not be read and {was} left out; the first: {}",
                self.id,
                self.name,
                u.rows,
                self.redact(&u.first)
            );
        }
        o.releases
    }

    /// A grab from a definition's site: the file at `link` (or the magnet link it redirects to),
    /// logging in once if the site turned the grab away, through the same one-login-at-a-time
    /// turn as searches; a 5xx is not asked again. The outcome is not
    /// recorded in the back-off here: the caller does ([`Indexer::record_grab`]).
    pub async fn grab(
        &self,
        ctx: &crate::api::State,
        ready: &Ready,
        link: &str,
        deadline: Instant,
    ) -> Result<Grabbed, Failure> {
        let (def, config) = match &ready.engine {
            Engine::Definition { def, config } => (def, config),
            Engine::Native(native) => return Box::pin(self.grab_native(ctx, native, ready.gap, link, deadline)).await,
            Engine::Torznab(_) => return Err(Failure { unsupported: true, ..Failure::new("not a definition") }),
        };
        let (mut session, mut seen) = self.session_copy();
        let before = session.clone();
        let clock = Clock { now: Timestamp(ctx.now()), zone: &ctx.zone };
        let outcome = {
            let mut run = def.grab(config, &mut session, link, clock);
            self.drive(
                ctx,
                &mut run,
                ready.gap,
                deadline,
                &mut seen,
                &mut SearchTimes::default(),
                &mut Glimpse::default(),
                true,
                GRAB_RETRIES_5XX,
            )
            .await
        };
        self.keep_session(session, &before, seen);
        outcome.and_then(|o| o.grabbed.ok_or_else(|| Failure::new("the grab ended without a file")))
    }

    /// A native tracker's grab: a file that needs the session (AnimeZ's token) driven as a
    /// definition's grab, one login at a time, a 5xx not asked again; any other tracker's file
    /// fetched as it is linked, without the session (AvistaZ: observed, `native/avistaz.json`).
    /// Both spaced as its searches.
    async fn grab_native(
        &self,
        ctx: &crate::api::State,
        native: &dredgr_native::Native,
        gap: Duration,
        link: &str,
        deadline: Instant,
    ) -> Result<Grabbed, Failure> {
        let (mut session, mut seen) = self.session_copy();
        let before = session.clone();
        let outcome = match native.grab(&mut session, link) {
            None => return self.grab_link(ctx, link, gap, deadline).await,
            Some(mut run) => {
                let outcome = self
                    .drive(
                        ctx,
                        &mut run,
                        gap,
                        deadline,
                        &mut seen,
                        &mut SearchTimes::default(),
                        &mut Glimpse::default(),
                        true,
                        GRAB_RETRIES_5XX,
                    )
                    .await;
                // A login the site refused on the way spares the indexer (observed, AnimeZ
                // `grab-login-fails`); the next search meets the site and backs off for it.
                outcome.map_err(|f| Failure { no_backoff: f.no_backoff || f.login_rejected, ..f })
            }
        };
        self.keep_session(session, &before, seen);
        outcome.and_then(|o| o.grabbed.ok_or_else(|| Failure::new("the grab ended without a file")))
    }

    /// The session to run a search or grab on, and the count of logins it reflects.
    fn session_copy(&self) -> (Session, u64) {
        let shared = self.session.lock().expect("session lock");
        (shared.session.clone(), shared.logins)
    }

    /// Cookies a run's answers set are kept, unless a login of another run stored a newer
    /// session meanwhile.
    fn keep_session(&self, session: Session, before: &Session, seen: u64) {
        if session != *before {
            let mut shared = self.session.lock().expect("session lock");
            if shared.logins == seen {
                let changed = shared.session.cookies() != session.cookies();
                shared.session = session;
                if changed {
                    self.hide_session(&shared.session);
                    self.save_session(&shared.session);
                }
            }
        }
    }

    /// Hide the session's cookie values of [`SESSION_MIN`] bytes or more from the log, in place of
    /// the ones of the session before.
    fn hide_session(&self, session: &Session) {
        let values = session.cookies().iter().map(|(_, v)| v.as_str()).filter(|v| v.len() >= SESSION_MIN);
        crate::log::hide::keep(&format!("indexer {} {} session", self.id, self.cfg.base_url), values);
    }

    /// Hand the session to the store (called under the session lock, so the saves keep the order
    /// of the changes); never waits for it.
    fn save_session(&self, session: &Session) {
        if let (Some(saver), Some(digest)) = (&self.saver, self.session_digest) {
            saver.save_session(self.id, digest, session.cookies().to_vec());
        }
    }

    /// Send a run's requests until it ends. One login at a time per indexer: a run whose login
    /// is due waits for the turn and takes the session another run got meanwhile instead of
    /// logging in again; a login that ends stores its session at once.
    #[allow(clippy::too_many_arguments, reason = "a search's parts and its outputs, each lent apart")]
    async fn drive(
        &self,
        ctx: &crate::api::State,
        run: &mut impl Run,
        gap: Duration,
        deadline: Instant,
        seen: &mut u64,
        times: &mut SearchTimes,
        last: &mut Glimpse,
        heed: bool,
        retries_5xx: u32,
    ) -> Result<Outcome, Failure> {
        let mut login_turn: Option<tokio::sync::MutexGuard<'_, ()>> = None;
        let mut last_429: Option<Option<u64>> = None;
        let stopped = || heed && self.disabled(ctx.now_ms()).is_some();
        let stop = Stop { wake: &self.failed, stopped: &stopped };
        loop {
            if run.login_due() {
                let turn = tokio::time::timeout_at(deadline, self.login.lock()).await.ok();
                let newer = {
                    let shared = self.session.lock().expect("session lock");
                    (shared.logins != *seen).then(|| (shared.session.clone(), shared.logins))
                };
                match newer {
                    Some((s, n)) => {
                        run.adopt_session(s);
                        *seen = n;
                    }
                    None => login_turn = turn,
                }
            }
            let t = std::time::Instant::now();
            let step = run.step();
            times.engine += t.elapsed();
            match step {
                Step::Request(req) => match run.alongside() {
                    more if !more.is_empty() => {
                        let hold = self.transport.tracker_spacing(run.alongside_spacing() * (more.len() as u32 + 1));
                        let answers = self
                            .send_together(ctx, gap, hold, req, more, deadline, &stop, times, retries_5xx)
                            .await
                            .map_err(Failure::transport)?;
                        for resp in answers {
                            last_429 = retry_of(&resp);
                            last.take(&resp);
                            let t = std::time::Instant::now();
                            run.feed(resp);
                            times.engine += t.elapsed();
                        }
                    }
                    _ => match self
                        .transport
                        .send_with(&ctx.hosts, gap, &req, deadline, Some(&stop), &mut times.send, retries_5xx)
                        .await
                    {
                        Ok(resp) => {
                            last_429 = retry_of(&resp);
                            last.take(&resp);
                            let t = std::time::Instant::now();
                            run.feed(resp);
                            times.engine += t.elapsed();
                            if login_turn.is_some() && !run.logging_in() {
                                if !run.failed() {
                                    let mut shared = self.session.lock().expect("session lock");
                                    let changed = shared.session.cookies() != run.session().cookies();
                                    shared.session = run.session().clone();
                                    shared.logins += 1;
                                    *seen = shared.logins;
                                    if changed {
                                        self.hide_session(&shared.session);
                                        self.save_session(&shared.session);
                                    }
                                }
                                login_turn = None;
                            }
                        }
                        Err(e) => return Err(Failure::transport(e)),
                    },
                },
                Step::Done(Ok(o)) => return Ok(o),
                Step::Done(Err(e)) => {
                    let mut f = Failure::new(e.to_string());
                    let login_limit = run.login_429_is_limit()
                        && matches!(e, SearchError::Login(dredgr_engine::login::LoginError::Status(429)));
                    if login_limit || matches!(e, SearchError::Status(429) | SearchError::LoggedOut(429)) {
                        f.upstream_429 = Some(last_429.flatten());
                    }
                    match e {
                        SearchError::Unsupported(_) => f.unsupported = true,
                        SearchError::Status(s) => f.status = Some(s),
                        SearchError::NoLink(_) => f.no_backoff = true,
                        // Prowlarr's hour, as for a 429 without `Retry-After`.
                        SearchError::RequestLimit(s) => {
                            f.upstream_429 = Some(None);
                            f.status = Some(s);
                        }
                        SearchError::Login(dredgr_engine::login::LoginError::Rejected(_)) => f.login_rejected = true,
                        _ => {}
                    }
                    return Err(f);
                }
            }
        }
    }

    /// Send `first` and `more` at once, at one turn of the host held for `hold`
    /// ([`crate::transport::Transport::send_together`]), and answer them in that order; the
    /// first transport failure fails them all. The send times add the slowest request's, the
    /// wall time a user waits; the attempts every request's. Only a search's pages that do not
    /// depend on each other come here ([`Run::alongside`]), never a login's.
    #[allow(clippy::too_many_arguments, reason = "a search's parts and its outputs, each lent apart")]
    async fn send_together(
        &self,
        ctx: &crate::api::State,
        gap: Duration,
        hold: Duration,
        first: dredgr_engine::search::Request,
        more: Vec<dredgr_engine::search::Request>,
        deadline: Instant,
        stop: &Stop<'_>,
        times: &mut SearchTimes,
        retries_5xx: u32,
    ) -> Result<Vec<dredgr_engine::search::Response>, TransportError> {
        let reqs: Vec<_> = std::iter::once(first).chain(more).collect();
        let done = self.transport.send_together(&ctx.hosts, gap, hold, &reqs, deadline, Some(stop), retries_5xx).await;
        let slowest = done.iter().map(|(_, t)| *t).max_by_key(|t| t.queue + t.head + t.body).unwrap_or_default();
        times.send.queue += slowest.queue;
        times.send.head += slowest.head;
        times.send.body += slowest.body;
        times.send.left_turn = slowest.left_turn;
        times.send.attempts += done.iter().map(|(_, t)| t.attempts).sum::<u32>();
        done.into_iter().map(|(resp, _)| resp).collect()
    }

    /// A Torznab search: one request as the engine plans it (none for a search the site cannot
    /// answer, which is answered empty), its answer read as releases.
    #[allow(clippy::too_many_arguments, reason = "a search's parts and its outputs, each lent apart")]
    async fn run_torznab(
        &self,
        ctx: &crate::api::State,
        tz: &newznab::Indexer,
        gap: Duration,
        query: &Query,
        deadline: Instant,
        times: &mut SearchTimes,
        last: &mut Glimpse,
        heed: bool,
    ) -> SearchResult {
        let t = std::time::Instant::now();
        let req = tz.request(query);
        times.engine += t.elapsed();
        let Some(req) = req else { return Ok(Releases::default()) };
        let stopped = || heed && self.disabled(ctx.now_ms()).is_some();
        let stop = Stop { wake: &self.failed, stopped: &stopped };
        let resp = self
            .transport
            .send(&ctx.hosts, gap, &req, deadline, Some(&stop), &mut times.send)
            .await
            .map_err(Failure::transport)?;
        let retry = retry_of(&resp);
        last.take(&resp);
        let t = std::time::Instant::now();
        let clock = Clock { now: Timestamp(ctx.now()), zone: &ctx.zone };
        let read = tz.read(query, &resp, &req.url, &clock);
        times.engine += t.elapsed();
        read.map_err(|e| Failure::feed(e, retry))
    }

    /// A native tracker's search, driven as a definition's: on a copy of the session, one login
    /// at a time, a 5xx asked again as for definitions (AvistaZ: three times, observed).
    /// In the test (`heed` false), an answer the tracker says Prowlarr refuses to add (a Torrent
    /// RSS feed without sizes) fails it with Prowlarr's message; the site answered, so
    /// that failure backs nothing off (`no_backoff`, [`Indexer::record_test`]).
    #[allow(clippy::too_many_arguments, reason = "a search's parts and its outputs, each lent apart")]
    async fn run_native(
        &self,
        ctx: &crate::api::State,
        native: &dredgr_native::Native,
        gap: Duration,
        query: &Query,
        deadline: Instant,
        times: &mut SearchTimes,
        last: &mut Glimpse,
        heed: bool,
    ) -> SearchResult {
        let (mut session, mut seen) = self.session_copy();
        let before = session.clone();
        if !heed {
            native.before_test(&mut session);
        }
        let clock = Clock { now: Timestamp(ctx.now()), zone: &ctx.zone };
        // The test of a tracker without RSS searches Prowlarr's test term.
        let tested;
        let query = match native.test_term() {
            Some(term) if !heed => {
                tested = Query { q: Some(term.to_string()), ..query.clone() };
                &tested
            }
            _ => query,
        };
        let outcome = {
            let t = std::time::Instant::now();
            let mut run = native.search(&mut session, query, clock);
            times.engine += t.elapsed();
            let outcome = self.drive(ctx, &mut run, gap, deadline, &mut seen, times, last, heed, RETRIES_5XX).await;
            match (run.refusal(), outcome) {
                (Some(why), Ok(_)) if !heed => Err(Failure { no_backoff: true, ..Failure::new(why) }),
                // No release could be read: the test says why in Prowlarr's words.
                (Some(why), Err(f)) if !heed => Err(Failure { message: why.to_string(), ..f }),
                (_, outcome) => outcome,
            }
        };
        self.keep_session(session, &before, seen);
        outcome.map(|o| self.releases_of(o))
    }
}

/// What the server does to any indexer's releases once its search has read them, at `now`
/// those older than `maxage` days dropped. Public for the replays of Prowlarr's
/// recordings, which run the engines without the server.
pub fn after_search(releases: &mut Releases, query: &Query, now: Timestamp) {
    if let Some(oldest) = query.oldest(now) {
        releases.retain_since(oldest);
    }
    // The sizes asked for, as Prowlarr keeps them (observed MyAnonamouse
    // `size-range`).
    let (min, max) = (query.minsize.filter(|&s| s > 0), query.maxsize.filter(|&s| s > 0));
    if min.is_some() || max.is_some() {
        releases.retain_sizes(min, max);
    }
}

/// For a 429 answer, its `Retry-After` in seconds if it has a readable one.
fn retry_of(resp: &dredgr_engine::search::Response) -> Option<Option<u64>> {
    (resp.status == 429).then(|| resp.header("retry-after").and_then(|v| retry_after_s(v, unix_now())))
}

impl Indexer {
    /// How long the site's recent answers took, for log lines.
    pub fn history(&self) -> String {
        self.transport.history()
    }

    /// A grab from a Generic Torznab site: its link asked as Prowlarr asks it (observed, `cargo
    /// xt compare grabfail`): redirects followed, relative ones too and to other
    /// hosts, each hop spaced as any request to its host; a redirect to a magnet link is the
    /// grab's answer; the fifth redirect ends it; a 5xx is not asked again. The site's file
    /// whatever it holds (the caller checks it), or the failure with the site's status.
    pub async fn grab_link(
        &self,
        ctx: &crate::api::State,
        link: &str,
        gap: Duration,
        deadline: Instant,
    ) -> Result<Grabbed, Failure> {
        let stopped = || self.disabled(ctx.now_ms()).is_some();
        let stop = Stop { wake: &self.failed, stopped: &stopped };
        let mut req = dredgr_engine::search::Request {
            method: dredgr_engine::search::Method::Get,
            url: link.to_string(),
            headers: Vec::new(),
            body: None,
        };
        let mut hops = 0;
        loop {
            let resp = self
                .transport
                .send_with(&ctx.hosts, gap, &req, deadline, Some(&stop), &mut SendTimes::default(), GRAB_RETRIES_5XX)
                .await
                .map_err(Failure::transport)?;
            let status = resp.status;
            if (300..400).contains(&status)
                && let Some(location) = resp.header("location").map(str::trim).filter(|l| !l.is_empty())
            {
                if location.len() > 7 && location[..7].eq_ignore_ascii_case("magnet:") {
                    return Ok(Grabbed::Magnet(location.to_string()));
                }
                if hops < MAX_GRAB_REDIRECTS {
                    hops += 1;
                    req.url = dredgr_engine::release::resolve_url(&req.url, location);
                    continue;
                }
                return Err(Failure {
                    status: Some(status),
                    ..Failure::new(format!("the site redirected the grab more than {MAX_GRAB_REDIRECTS} times"))
                });
            }
            return match status {
                200..=299 => Ok(Grabbed::File(resp)),
                429 => Err(Failure {
                    upstream_429: retry_of(&resp),
                    status: Some(429),
                    ..Failure::new("the site answered HTTP 429")
                }),
                s => Err(Failure { status: Some(s), ..Failure::new(format!("the site answered HTTP {s}")) }),
            };
        }
    }

    /// Record a grab's outcome in the back-off: a file or magnet link got steps the
    /// ladder down as a search's success does; a release gone at the site ([`gone`]), one whose
    /// download block found no link (`no_backoff`) and a grab dredgr's own queue never sent
    /// change nothing; any other failure backs off as a search's.
    pub fn record_grab(&self, outcome: Result<(), &Failure>, now: UnixMs) {
        match outcome {
            Err(f) if gone(f) || f.no_backoff => {}
            other => self.record_outcome(other, now),
        }
    }
}

/// Redirects a grab's link may take (observed: Prowlarr asked a redirect loop five times, then
/// failed the grab; the engine's grab the same, `MAX_SEARCH_REDIRECTS`).
const MAX_GRAB_REDIRECTS: u32 = 4;

/// Whether a grab's failure means the release is gone at the site: its link answered 404 or 410
/// (after redirects). Prowlarr answers its 404 with 410 and its 410 with 500 and backs off; both
/// are answered 404 here, without a back-off (`verify/EXPLAINED.toml`: `grab-gone-404`).
pub fn gone(f: &Failure) -> bool {
    matches!(f.status, Some(404 | 410))
}

impl Indexer {}

/// A `Retry-After` value as seconds from `now` (Unix seconds): delay-seconds, or an HTTP date in
/// any of RFC 9110's three formats (5.6.7), a date in the past being 0. Prowlarr reads a date as
/// well: one 120 s ahead put the indexer into the same 5 min back-off as `120` (measured).
pub fn retry_after_s(value: &str, now: i64) -> Option<u64> {
    let v = value.trim();
    if !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) {
        return Some(v.parse().unwrap_or(u64::MAX));
    }
    http_date(v).map(|at| (at - now).max(0) as u64)
}

/// An HTTP date (RFC 9110 5.6.7) as Unix seconds: IMF-fixdate (`Sun, 06 Nov 1994 08:49:37 GMT`),
/// the obsolete RFC 850 form (`Sunday, 06-Nov-94 08:49:37 GMT`) or asctime's
/// (`Sun Nov  6 08:49:37 1994`).
fn http_date(v: &str) -> Option<i64> {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let month = |s: &str| MONTHS.iter().position(|m| *m == s).map(|i| i as u32 + 1);
    let number = |s: &str| {
        if !s.is_empty() && s.len() <= 4 && s.bytes().all(|b| b.is_ascii_digit()) {
            s.parse::<i64>().ok()
        } else {
            None
        }
    };
    let parts: Vec<&str> = v.split_ascii_whitespace().collect();
    let (year, mon, day, time) = match parts.as_slice() {
        [wd, d, mo, y, t, "GMT"] if wd.ends_with(',') && y.len() == 4 => (number(y)?, month(mo)?, number(d)?, *t),
        [wd, dmy, t, "GMT"] if wd.ends_with(',') => {
            let mut it = dmy.split('-');
            let (d, mo, y) = (number(it.next()?)?, month(it.next()?)?, it.next()?);
            if it.next().is_some() || y.len() != 2 {
                return None;
            }
            // RFC 9110: a two-digit year more than 50 years ahead is in the past century.
            let yy = number(y)?;
            (if yy < 70 { 2000 + yy } else { 1900 + yy }, mo, d, *t)
        }
        [wd, mo, d, t, y] if !wd.ends_with(',') && y.len() == 4 => (number(y)?, month(mo)?, number(d)?, *t),
        _ => return None,
    };
    let mut hms = time.split(':');
    let (h, m, s) = (number(hms.next()?)?, number(hms.next()?)?, number(hms.next()?)?);
    if hms.next().is_some() || !(1..=31).contains(&day) || h > 23 || m > 59 || s > 60 {
        return None;
    }
    Some(dredgr_engine::date::days_from_civil(year, mon, day as u32) * 86_400 + h * 3600 + m * 60 + s)
}

/// What tells a changed file: its modification time, size and identity (a file replaced by a
/// rename has another inode, or file index on Windows, even within the clock's resolution).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    modified: Option<SystemTime>,
    len: u64,
    inode: u64,
}

impl Stamp {
    fn of(path: &std::path::Path) -> Option<Stamp> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            let m = std::fs::metadata(path).ok()?;
            Some(Stamp { modified: m.modified().ok(), len: m.len(), inode: m.ino() })
        }
        // Windows: the file index needs the file open.
        #[cfg(windows)]
        {
            let file = std::fs::File::open(path).ok()?;
            let (len, inode) = crate::os::len_and_id(&file).ok()?;
            Some(Stamp { modified: file.metadata().ok()?.modified().ok(), len, inode })
        }
    }
}

/// A native tracker made ready: its caps written, its spacing the larger of the service's and
/// the tracker's own limit, its credentials secret.
fn native_ready(
    id: &str,
    base: &str,
    settings: &[(String, String)],
    transport: &Transport,
) -> Result<Arc<Ready>, String> {
    let native = dredgr_native::Native::new(id, base, settings)?;
    let mut caps = String::new();
    crate::torznab::write_torznab_caps(&mut caps, native.caps());
    let mut secrets = Vec::new();
    for s in native.secrets().into_iter().filter(|s| s.len() >= SECRET_MIN) {
        add_secret(&mut secrets, s);
    }
    let hidden = crate::log::hide::hide(native.secrets());
    let (sitelink, privacy, gap) =
        (native.base_url().to_string(), Some(native.spec().privacy), transport.tracker_spacing(native.spacing()));
    Ok(Arc::new(Ready {
        engine: Engine::Native(native),
        caps,
        sitelink,
        privacy,
        unsupported: None,
        gap,
        secrets,
        hidden,
    }))
}

fn compile(
    path: &std::path::Path,
    base: &str,
    settings: &[(String, String)],
    spacing: Duration,
) -> Result<Arc<Ready>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let def = CompiledDefinition::compile(&text).map_err(|d| {
        let errors: Vec<String> = d
            .iter()
            .filter(|d| d.severity == dredgr_engine::definition::Severity::Error)
            .map(|d| format!("line {} ({}): {}", d.line, d.path, d.message))
            .collect();
        format!("{}: {}", path.display(), errors.join("; "))
    })?;
    // An indexer at one of the site's old addresses goes to its first current one; what is
    // stored and shown stays as the user wrote it, as Prowlarr keeps it.
    let mut base =
        dredgr_engine::definition::current_link(base, &def.definition.links, &def.definition.legacy_links).to_string();
    if !base.ends_with('/') {
        base.push('/');
    }
    host_of(&base).ok_or_else(|| format!("base URL {base} is not an absolute URL"))?;
    if let Some(s) = def.definition.unchosen(|name| settings.iter().any(|(k, _)| k == name)) {
        let options = s.options.iter().map(|(o, _)| format!("{o:?}")).collect::<Vec<_>>().join(", ");
        let default = if s.kind == "multi-select" {
            format!("{:?}", s.defaults.join(","))
        } else {
            format!("{:?}", s.default.as_deref().unwrap_or_default())
        };
        return Err(format!(
            "setting {:?} must be set: the definition's default {default} is not one of its options ({options})",
            s.name
        ));
    }
    let mut config = Config::new(&def.definition, &base);
    for (k, v) in settings {
        config.set(k, v);
    }
    let mut caps = String::new();
    crate::torznab::write_caps(&mut caps, &def.definition, &def.categories);
    let delay = def.definition.request_delay.filter(|d| d.is_finite() && *d > 0.0).map(Duration::from_secs_f64);
    let gap = delay.map_or(spacing, |d| d.max(spacing));
    let unsupported = def.unsupported().map(str::to_string);
    let (sitelink, privacy) = (config.sitelink.clone(), def.definition.privacy);
    let declared = crate::catalogue::settings_of(&def.definition);
    let secrets = secrets_of(&declared, settings);
    let hidden = crate::log::hide::hide(
        settings.iter().filter(|(k, _)| crate::catalogue::is_secret(&declared, k)).map(|(_, v)| v),
    );
    Ok(Arc::new(Ready {
        engine: Engine::Definition { def, config },
        caps,
        sitelink,
        privacy,
        unsupported,
        gap,
        secrets,
        hidden,
    }))
}

/// Values shorter than this are not redacted: they would hide every such run of characters in a
/// message ("1", "en") and keep nothing secret.
const SECRET_MIN: usize = 4;

/// The shortest cookie value hidden from the log: sessions and tokens are longer, while shorter
/// values are a site's preferences (`lang=en`, `theme=dark`), which would hide those words from
/// every line.
const SESSION_MIN: usize = 8;

/// The values of every setting but a checkbox's or a select's: credentials, keys,
/// cookies, passkeys, user names (all of upstream's text settings are such values or harmless to
/// hide), and a value for a name the definition does not declare. Checkbox and select values are
/// the definition's own option keys. A definition without a `settings` key asks for a user name
/// and a password ([`crate::catalogue::settings_of`]).
fn secrets_of(declared: &[dredgr_engine::definition::Setting], settings: &[(String, String)]) -> Vec<String> {
    let mut secrets = Vec::new();
    for (k, v) in settings {
        if v.len() >= SECRET_MIN && crate::catalogue::is_secret(declared, k) {
            add_secret(&mut secrets, v);
        }
    }
    secrets
}

/// A secret as written and as it may appear in a URL (a space as `+` or `%20`, hex in either
/// case), longest first, so that one containing another is hidden whole.
fn add_secret(secrets: &mut Vec<String>, value: &str) {
    let plus = dredgr_engine::filter::url_encode(value);
    let space = plus.replace('+', "%20");
    let lower = |e: &str| {
        let mut out = String::with_capacity(e.len());
        let mut hex = 0u8;
        for c in e.chars() {
            out.push(if hex > 0 { c.to_ascii_lowercase() } else { c });
            hex = if c == '%' { 2 } else { hex.saturating_sub(1) };
        }
        out
    };
    for v in [value.to_string(), lower(&plus), lower(&space), plus, space] {
        if !secrets.contains(&v) {
            let before_shorter = secrets.iter().position(|s| s.len() < v.len()).unwrap_or(secrets.len());
            secrets.insert(before_shorter, v);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A state serving `ix` alone (id 1).
    fn state_of(ix: Indexer) -> crate::api::State {
        crate::api::State {
            api_key: "k".into(),
            url_base: String::new(),
            deadline: Duration::from_secs(20).into(),
            config: crate::store::Current::new(crate::api::Snapshot {
                indexers: std::collections::HashMap::from([(1, Arc::new(ix))]),
            }),
            hosts: Default::default(),
            zone: crate::tz::LocalZone::utc(),
            links: crate::links::LinkKey::from_bytes([7; crate::links::KEY_LEN]),
            system: Default::default(),
        }
    }

    /// A native tracker's search is boxed where a definition's runs: its future would otherwise
    /// be part of the one every definition search carries, which no future holding it can be
    /// smaller than.
    #[test]
    fn a_native_search_stays_out_of_a_definition_searchs_future() {
        let cfg = crate::config::IndexerConfig {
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
        };
        let state = state_of(Indexer::new(cfg));
        let ix = state.config.with(|c| c.indexers[&1].clone());
        let ready = native_ready("knaben", "https://knaben.example/", &[], &ix.transport).expect("ready");
        let Engine::Native(native) = &ready.engine else { panic!("a native engine") };
        let (query, deadline) = (Query::default(), Instant::now());
        let (mut times, mut last) = (SearchTimes::default(), Glimpse::default());
        let any = std::mem::size_of_val(&ix.run_any(&state, &query, deadline, &mut times, &mut last, true));
        let (mut times, mut last) = (SearchTimes::default(), Glimpse::default());
        let run = std::mem::size_of_val(
            &ix.run_native(&state, native, ready.gap, &query, deadline, &mut times, &mut last, true),
        );
        assert!(any < run, "a search's future ({any} bytes) holds a native search's ({run} bytes)");
    }

    /// A definition at exactly one of its `legacylinks` is compiled at its first link: every
    /// request and link goes there (`xtask compare_legacy`); an address written
    /// another way is kept, with the slash added.
    #[test]
    fn a_legacy_link_compiles_to_the_first_link() {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs/dredgrbenchjson.yml"))
            .expect("definition");
        let text = text.replacen(
            "links:\n",
            "legacylinks:\n  - https://old.example/\n  - https://bare.example\nlinks:\n  - https://new.example/\n",
            1,
        );
        let dir = std::env::temp_dir().join(format!("dredgr-legacy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("legacy.yml");
        std::fs::write(&path, text).expect("write");
        let link =
            |base: &str| compile(&path, base, &[], Duration::ZERO).map(|r| r.sitelink.clone()).expect("compiles");
        assert_eq!(link("https://old.example/"), "https://new.example/");
        assert_eq!(link("https://bare.example"), "https://new.example/");
        assert_eq!(link("https://OLD.example/"), "https://OLD.example/");
        assert_eq!(link("https://old.example"), "https://old.example/");
        assert_eq!(link("https://bare.example/"), "https://bare.example/");
        assert_eq!(link("https://other.example/"), "https://other.example/");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The ladder as Prowlarr climbs it (`verify/golden/<prowlarr>/test/ladder.json`):
    /// past the grace 60, 300, 900 s for failures in a row; inside it 60 s each time, the step
    /// kept, so the first failure past it is the second step; a 429 as before.
    #[test]
    fn the_ladder_and_the_grace_after_start() {
        let fail = Failure::new("500");
        let mut b = Backoff::default();
        let mut got = Vec::new();
        for n in 0..4 {
            b.fail(&fail, UnixMs::from_s(1_000 * n), false);
            got.push(b.until.expect("until").s() - 1_000 * n);
        }
        assert_eq!(got, [60, 300, 900, 1800]);
        let mut b = Backoff::default();
        for n in 0..3 {
            b.fail(&fail, UnixMs::from_s(1_000 * n), true);
            assert_eq!(b.until, Some(UnixMs::from_s(1_000 * n + 60)), "inside the grace: the first step");
        }
        b.fail(&fail, UnixMs::from_s(5_000), false);
        assert_eq!(b.until, Some(UnixMs::from_s(5_300)), "past it: one step up from the first");
        let mut b = Backoff::default();
        b.fail(&Failure { upstream_429: Some(None), ..Failure::new("429") }, UnixMs(0), true);
        b.fail(&fail, UnixMs::from_s(4_000), true);
        assert_eq!(
            b.until,
            Some(UnixMs::from_s(4_000 + 3_600)),
            "inside the grace a higher step (from a 429) is kept, not taken back"
        );
    }

    /// A query's or grab's `debug` line: who asked what, what came of it, how long it
    /// took, whether the site was asked; the failure as the history keeps it (redacted).
    #[test]
    fn a_query_and_a_grab_as_debug_lines() {
        use crate::history::{Entry, Event, Route, Upstream, What};
        let cfg = IndexerConfig {
            id: 4,
            name: "s".into(),
            definition: None,
            torznab: Some(Default::default()),
            native: None,
            newznab: None,
            base_url: "http://127.0.0.1:9/".into(),
            settings: Vec::new(),
            request_timeout_s: None,
            tags: Vec::new(),
            sync_profile: 1,
            options: Default::default(),
            source: Default::default(),
        };
        let ix = Indexer::new(cfg);
        let query = Query {
            kind: dredgr_engine::search::SearchType::Tv,
            q: Some("show".into()),
            season: Some("1".into()),
            ..Query::default()
        };
        let mut e = Entry {
            at_ms: 0,
            indexer: 4,
            event: Event::Query,
            route: Route::Feed,
            source: "Sonarr".into(),
            what: What::Query(Box::new(query)),
            successful: true,
            results: Some(12),
            elapsed_ms: 340,
            upstream: Upstream::Asked,
            error: None,
            status: None,
            answer: None,
        };
        assert_eq!(
            ix.entry_line(&e),
            "indexer 4 (s): query \"t=tvsearch&q=show&season=1\" from Sonarr (feed): 12 release(s) in 340 ms, site asked"
        );
        e.successful = false;
        e.results = None;
        e.error = Some("HTTP 500 from the site".into());
        e.source.clear();
        e.upstream = Upstream::Shared;
        assert_eq!(
            ix.entry_line(&e),
            "indexer 4 (s): query \"t=tvsearch&q=show&season=1\" from - (feed): failed: HTTP 500 from the site in 340 ms, site shared"
        );
        let grab = Entry {
            event: Event::Grab,
            route: Route::Search,
            what: What::Title("Show.S01E01".into()),
            successful: true,
            error: None,
            upstream: Upstream::NotAsked,
            elapsed_ms: 2,
            ..e
        };
        assert_eq!(
            ix.entry_line(&grab),
            "indexer 4 (s): grab \"Show.S01E01\" from - (search): handed out in 2 ms, site none"
        );
    }

    /// The status the API shows: when the site started failing (cleared once it answers),
    /// the last failure and why (kept, its secrets redacted), the back-off; dredgr's own queue
    /// is no failure of the site; a definition dredgr cannot run is one, without back-off.
    #[test]
    fn the_status_follows_failures_and_successes() {
        let tz = crate::config::TorznabConfig {
            api_path: "/api".into(),
            api_key: Some("KEY-SECRET".into()),
            additional_parameters: None,
        };
        let cfg = IndexerConfig {
            id: 4,
            name: "s".into(),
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
        };
        let ix = Indexer::new(cfg.clone());
        assert_eq!(ix.status(UnixMs::from_s(1_000)), Status::default());
        ix.record(&Err(Failure::new("refused for /api?apikey=KEY-SECRET")), UnixMs::from_s(1_000));
        let first = Status {
            disabled_until: Some(1_000 + LADDER[1] as i64),
            failing_since: Some(1_000),
            last_failure: Some((1_000, "refused for /api?apikey=<redacted>".into())),
            last_success: None,
        };
        assert_eq!(ix.status(UnixMs::from_s(1_001)), first);
        ix.record(&Err(Failure::new("timed out")), UnixMs::from_s(1_100));
        let second = ix.status(UnixMs::from_s(1_101));
        assert_eq!(
            (second.failing_since, second.last_failure.clone()),
            (Some(1_000), Some((1_100, "timed out".to_string()))),
            "failing since the first"
        );
        assert_eq!(ix.status(UnixMs::from_s(1_100 + 3_600)).disabled_until, None, "the back-off ran out");
        ix.record(&Err(Failure { local: true, ..Failure::new("not sent") }), UnixMs::from_s(1_200));
        assert_eq!(ix.status(UnixMs::from_s(1_201)), second, "dredgr's own queue: nothing recorded");
        assert_eq!(
            Indexer::new(cfg.clone()).continuing(&ix).status(UnixMs::from_s(1_201)),
            second,
            "an indexer rebuilt by an API change goes on with it"
        );
        ix.record(&Ok(Releases::default()), UnixMs::from_s(1_300));
        let answered = Status {
            disabled_until: second.disabled_until.filter(|&u| u > 1_301),
            failing_since: None,
            last_failure: Some((1_100, "timed out".into())),
            last_success: Some(1_300),
        };
        assert_eq!(
            ix.status(UnixMs::from_s(1_301)),
            answered,
            "the site answers: no longer failing, the last failure kept"
        );
        assert_eq!(
            Indexer::new(cfg.clone()).continuing(&ix).status(UnixMs::from_s(1_301)).last_success,
            Some(1_300),
            "kept by an indexer rebuilt by an API change: the site answered all the same"
        );
        ix.record(&Err(Failure::new("timed out")), UnixMs::from_s(1_400));
        assert_eq!(
            ix.status(UnixMs::from_s(1_401)).last_success,
            Some(1_300),
            "a failure later leaves the last success as it was; a test that passes is a success, a feed the site served that dredgr will not add is none"
        );
        ix.record_test(&Err(Failure { no_backoff: true, ..Failure::new("not a feed") }), UnixMs::from_s(1_500));
        assert_eq!(ix.status(UnixMs::from_s(1_501)).last_success, Some(1_300));
        ix.record_test(&Ok(Releases::default()), UnixMs::from_s(1_600));
        assert_eq!(ix.status(UnixMs::from_s(1_601)).last_success, Some(1_600));
        let other = Indexer::new(cfg);
        other.record(&Err(Failure { unsupported: true, ..Failure::new("cannot run") }), UnixMs::from_s(2_000));
        assert_eq!(
            other.status(UnixMs::from_s(2_000)),
            Status {
                disabled_until: None,
                failing_since: Some(2_000),
                last_failure: Some((2_000, "cannot run".into())),
                last_success: None
            },
            "a definition dredgr cannot run: a failure, no back-off"
        );
    }

    /// The time left in back-off is never short of the back-off: a failure late
    /// in one second, asked early in the next, still says the full 60 s, as Prowlarr does; a
    /// part of a second left counts as one; the back-off holds to its millisecond.
    #[test]
    fn the_time_left_is_never_short_across_a_second_boundary() {
        let tz = crate::config::TorznabConfig { api_path: "/api".into(), api_key: None, additional_parameters: None };
        let cfg = IndexerConfig {
            id: 4,
            name: "s".into(),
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
        };
        let ix = Indexer::new(cfg);
        ix.record(&Err(Failure::new("refused")), UnixMs(10_900));
        assert_eq!(ix.disabled(UnixMs(10_901)), Some((60, 70)), "at once");
        assert_eq!(ix.disabled(UnixMs(11_100)), Some((60, 70)), "past a second boundary: 59.8 s left");
        assert_eq!(ix.disabled(UnixMs(70_899)), Some((1, 70)), "1 ms left");
        assert_eq!(ix.disabled(UnixMs(70_900)), None, "ended");
        assert_eq!(ix.status(UnixMs(70_899)).disabled_until, Some(70));
        assert_eq!(ix.status(UnixMs(70_900)).disabled_until, None);
        assert_eq!(UnixMs(-1).s(), -1, "seconds before 1970 floor too");
        assert_eq!(UnixMs(5_000).secs_to(UnixMs(4_000)), 0, "an end in the past");
    }

    #[test]
    fn retry_after_in_seconds_or_as_a_date() {
        let now = 784_111_777 - 120; // two minutes before RFC 9110's example date
        assert_eq!(retry_after_s("120", now), Some(120));
        assert_eq!(retry_after_s(" 0 ", now), Some(0));
        assert_eq!(retry_after_s("99999999999999999999999", now), Some(u64::MAX));
        assert_eq!(retry_after_s("Sun, 06 Nov 1994 08:49:37 GMT", now), Some(120));
        assert_eq!(retry_after_s("Sunday, 06-Nov-94 08:49:37 GMT", now), Some(120));
        assert_eq!(retry_after_s("Sun Nov  6 08:49:37 1994", now), Some(120));
        assert_eq!(retry_after_s("Sun, 06 Nov 1994 08:47:37 GMT", now), Some(0), "now");
        assert_eq!(retry_after_s("Sun, 06 Nov 1994 08:00:00 GMT", now), Some(0), "a date in the past");
        for bad in [
            "",
            "-5",
            "1.5",
            "soon",
            "Sun, 06 Nov 1994 08:49:37 CET",
            "Sun, 32 Nov 1994 08:49:37 GMT",
            "Sun, 06 Nov 1994 24:00:00 GMT",
            "Sun, 06 Foo 1994 08:49:37 GMT",
        ] {
            assert_eq!(retry_after_s(bad, now), None, "{bad:?}");
        }
    }

    /// An indexer rebuilt by an API change keeps the back-off of the one it replaces, and
    /// its session only while the session's digest is the same: a new name or timeout
    /// keeps it, another password or site drops it.
    #[test]
    fn a_rebuilt_indexer_continues_its_backoff_and_same_session() {
        let cfg = |name: &str, password: &str, base: &str| IndexerConfig {
            id: 3,
            name: name.into(),
            definition: Some("/defs/login.yml".into()),
            torznab: None,
            native: None,
            newznab: None,
            base_url: base.into(),
            settings: vec![("username".into(), "me".into()), ("password".into(), password.into())],
            request_timeout_s: None,
            tags: Vec::new(),
            sync_profile: 1,
            options: Default::default(),
            source: crate::config::Source::Api,
        };
        let old = Indexer::new(cfg("a", "pw1", "https://site.example/"));
        old.session.lock().expect("session").session =
            Session::from_cookies(vec![("uid".into(), "1".into()), ("pass".into(), "x".into())]);
        old.record(&Err(Failure::new("site down")), UnixMs::from_s(1_000));
        old.record(&Err(Failure::new("site down")), UnixMs::from_s(1_100));
        let cookies = |ix: &Indexer| ix.session.lock().expect("session").session.cookies().to_vec();
        let mut renamed = cfg("b", "pw1", "https://site.example/");
        renamed.request_timeout_s = Some(9);
        for (next, kept) in [
            (renamed, true),
            (cfg("a", "pw2", "https://site.example/"), false),
            (cfg("a", "pw1", "https://other.example/"), false),
        ] {
            let new = Indexer::new(next).continuing(&old);
            assert_eq!(cookies(&new).len(), if kept { 2 } else { 0 }, "{}", new.cfg.base_url);
            assert_eq!(
                new.disabled(UnixMs::from_s(1_101)),
                old.disabled(UnixMs::from_s(1_101)),
                "the back-off goes on"
            );
            assert!(new.disabled(UnixMs::from_s(1_101)).is_some());
        }
        let mut g = cfg("g", "", "https://site.example/");
        (g.definition, g.settings, g.torznab) = (None, Vec::new(), Some(crate::config::TorznabConfig::default()));
        let new = Indexer::new(g).continuing(&old);
        assert!(cookies(&new).is_empty(), "a Generic site keeps no session; its back-off goes on all the same");
        assert!(new.disabled(UnixMs::from_s(1_101)).is_some());
    }
}
