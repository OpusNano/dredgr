//! One configured indexer: its compiled definition, session, back-off and in-flight searches
//! (the lane of `docs/DESIGN.md` 3.4, D-008).
//!
//! - The definition is compiled once, in the background after start or on the first request
//!   that needs it (D-030); requests wait on that one compilation.
//! - Identical searches share one run while it is in flight and for [`HOST_SPACING`] after it
//!   finished (D-022): three apps asking for the same RSS page at once cause one upstream
//!   request, where Prowlarr sends three, 2 s apart.
//! - A failed search puts the indexer in back-off, as Prowlarr does (measured): the first failure
//!   for 60 s, an upstream 429 for the next step of the ladder at or above its `Retry-After`
//!   (1 h without one; a date is read as the seconds until it, as Prowlarr does, row D5-date).
//!   While in back-off every request, caps included, is answered at once with Prowlarr's signal
//!   and nothing is sent upstream: also the searches already waiting for their turn at the site
//!   end at once, unsent (D-132; Prowlarr sends them all, 2 s apart, row D5).
//! - One login at a time: searches run on copies of the session, and when several find it
//!   ended at once, one logs in and the others take the session it got (D-134, row C2-expired;
//!   Prowlarr logs in once per search).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dredgr_engine::date::{Clock, Timestamp};
use dredgr_engine::login::Session;
use dredgr_engine::release::Releases;
use dredgr_engine::search::{CompiledDefinition, Config, Query, SearchError, Step};
use tokio::sync::OnceCell;
use tokio::time::Instant;

use crate::config::IndexerConfig;
use crate::transport::{HOST_SPACING, Limits, SendTimes, Stop, Transport, TransportError, host_of};
use crate::tz::LocalZone;

/// The back-off ladder in seconds. The first step (60 s) and the 5 min and 1 h steps for an
/// upstream 429 are measured in Prowlarr 2.7.0; the rest is assumed to be the apps' own ladder,
/// which Prowlarr's answers suggest it shares.
pub const LADDER: [u64; 10] = [0, 60, 300, 900, 1800, 3600, 10_800, 21_600, 43_200, 86_400];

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
    /// into back-off meanwhile): not the site's doing, so no back-off is recorded (D-132).
    pub local: bool,
}

impl Failure {
    fn new(message: impl Into<String>) -> Failure {
        Failure { message: message.into(), upstream_429: None, unsupported: false, local: false }
    }

    fn transport(e: TransportError) -> Failure {
        let local = matches!(e, TransportError::NoTurn | TransportError::Stopped);
        Failure { local, ..Failure::new(e.to_string()) }
    }
}

pub type SearchResult = Result<Releases, Failure>;

/// Where a search's time went inside dredgr (D-062), for the `Server-Timing` answer header.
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
}

/// What is compiled once per indexer.
pub struct Ready {
    pub def: CompiledDefinition,
    pub config: Config,
    pub caps: String,
    /// Why the engine cannot run this definition yet, if it cannot.
    pub unsupported: Option<String>,
    /// Spacing between requests to the site: Prowlarr's 2 s, or the definition's larger delay.
    pub gap: Duration,
}

#[derive(Default)]
struct Backoff {
    level: usize,
    /// Unix seconds until which the indexer is disabled.
    until: Option<i64>,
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
    ready: OnceCell<Result<Arc<Ready>, String>>,
    session: Mutex<Shared>,
    /// Held by the search that is logging in; searches that find the session ended wait here
    /// and then take the session it got, when it got one (D-134).
    login: tokio::sync::Mutex<()>,
    backoff: Mutex<Backoff>,
    /// Fired whenever a failure is recorded: searches waiting for their turn check the back-off.
    failed: tokio::sync::Notify,
    flights: Mutex<HashMap<Query, Arc<Flight>>>,
    transport: Transport,
}

pub fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

impl Indexer {
    pub fn new(cfg: IndexerConfig) -> Indexer {
        let limits = Limits { fixed: cfg.request_timeout_s.map(Duration::from_secs), ..Limits::default() };
        Indexer::with_limits(cfg, limits)
    }

    /// An indexer whose transport cuts attempts at these limits (tests use short ones).
    pub fn with_limits(cfg: IndexerConfig, limits: Limits) -> Indexer {
        Indexer {
            id: cfg.id,
            name: cfg.name.clone(),
            cfg,
            ready: OnceCell::new(),
            session: Mutex::new(Shared::default()),
            login: tokio::sync::Mutex::new(()),
            backoff: Mutex::new(Backoff::default()),
            failed: tokio::sync::Notify::new(),
            flights: Mutex::new(HashMap::new()),
            transport: Transport::new(limits),
        }
    }

    /// The compiled definition, compiling it on a blocking thread the first time.
    pub async fn ready(&self) -> Result<Arc<Ready>, String> {
        self.ready
            .get_or_init(|| async {
                let path = self.cfg.definition.clone();
                let base = self.cfg.base_url.clone();
                let settings = self.cfg.settings.clone();
                let spacing = self.transport.spacing();
                tokio::task::spawn_blocking(move || compile(&path, &base, &settings, spacing)).await.unwrap_or_else(|e| Err(format!("compilation panicked: {e}")))
            })
            .await
            .clone()
    }

    /// Seconds left in back-off and the time it ends, if the indexer is in back-off now.
    pub fn disabled(&self, now: i64) -> Option<(u64, i64)> {
        let b = self.backoff.lock().expect("backoff lock");
        b.until.filter(|&u| u > now).map(|u| ((u - now) as u64, u))
    }

    fn record(&self, result: &SearchResult, now: i64) {
        let mut b = self.backoff.lock().expect("backoff lock");
        match result {
            Ok(_) => {
                // Assumed, as in the apps: each success steps the ladder down by one.
                b.level = b.level.saturating_sub(1);
            }
            Err(f) if f.unsupported || f.local => {}
            Err(f) => {
                let secs = match f.upstream_429 {
                    // Observed: Retry-After 120 gave 300, none gave 3600.
                    Some(Some(after)) => {
                        let step = LADDER.iter().position(|&s| s >= after).unwrap_or(LADDER.len() - 1);
                        b.level = b.level.max(step);
                        LADDER[step]
                    }
                    Some(None) => {
                        b.level = b.level.max(5);
                        LADDER[5]
                    }
                    None => {
                        b.level = (b.level + 1).min(LADDER.len() - 1);
                        LADDER[b.level]
                    }
                };
                b.until = Some(now + secs as i64);
                drop(b);
                self.failed.notify_waiters();
            }
        }
    }

    /// Run a search, sharing it with identical searches in flight or just finished. The flag
    /// says whether this call ran it (rather than sharing another call's run).
    ///
    /// The flight is looked up when this is called, not when first polled (callers await it at
    /// once). Not an `async fn`: one keeps its arguments for its whole life, and the two queries
    /// (504 bytes each) would then sit in the future, and be copied with it, until the end (D-101).
    pub fn search(self: &Arc<Self>, ctx: &Arc<crate::api::State>, query: Query, key: Query, deadline: Instant) -> impl Future<Output = (Arc<Searched>, bool)> + Send + use<> {
        let flight = {
            let mut flights = self.flights.lock().expect("flights lock");
            flights.retain(|_, f| f.finished.lock().expect("flight lock").is_none_or(|t| t.elapsed() < HOST_SPACING));
            flights.entry(key).or_insert_with(|| Arc::new(Flight { result: OnceCell::new(), finished: Mutex::new(None) })).clone()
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
                        let result = me.run(&ctx, &query, deadline, &mut times).await;
                        me.record(&result, unix_now());
                        *f.finished.lock().expect("flight lock") = Some(Instant::now());
                        Arc::new(Searched { result, times, done: std::time::Instant::now() })
                    });
                    task.await.unwrap_or_else(|e| {
                        let result = Err(Failure::new(format!("search task failed: {e}")));
                        Arc::new(Searched { result, times: SearchTimes::default(), done: std::time::Instant::now() })
                    })
                })
                .await
                .clone();
            (searched, led)
        }
    }

    async fn run(&self, ctx: &crate::api::State, query: &Query, deadline: Instant, times: &mut SearchTimes) -> SearchResult {
        let ready = self.ready().await.map_err(|e| Failure { unsupported: true, ..Failure::new(e) })?;
        if let Some(why) = &ready.unsupported {
            return Err(Failure { unsupported: true, ..Failure::new(format!("dredgr cannot run this definition yet: {why}")) });
        }
        // Searches run on a copy of the session, so concurrent searches do not wait for each
        // other; a login during the search stores the new session at once (D-134).
        let (mut session, mut seen) = {
            let shared = self.session.lock().expect("session lock");
            (shared.session.clone(), shared.logins)
        };
        let before = session.clone();
        let mut login_turn: Option<tokio::sync::MutexGuard<'_, ()>> = None;
        let zone: &LocalZone = &ctx.zone;
        let clock = Clock { now: Timestamp(unix_now()), zone };
        let mut last_429: Option<Option<u64>> = None;
        let stopped = || self.disabled(unix_now()).is_some();
        let stop = Stop { wake: &self.failed, stopped: &stopped };
        let outcome = {
            let t = std::time::Instant::now();
            let mut run = ready.def.search(&ready.config, &mut session, query, clock);
            times.engine += t.elapsed();
            loop {
                if run.login_due() {
                    // One login at a time. A search that waited takes the session another
                    // search got meanwhile instead of logging in again; past its deadline it
                    // goes on without the turn and its own request is refused as usual.
                    let turn = tokio::time::timeout_at(deadline, self.login.lock()).await.ok();
                    let newer = {
                        let shared = self.session.lock().expect("session lock");
                        (shared.logins != seen).then(|| (shared.session.clone(), shared.logins))
                    };
                    match newer {
                        Some((s, n)) => {
                            run.adopt_session(s);
                            seen = n;
                        }
                        None => login_turn = turn,
                    }
                }
                let t = std::time::Instant::now();
                let step = run.step();
                times.engine += t.elapsed();
                match step {
                    Step::Request(req) => match self.transport.send(&ctx.hosts, ready.gap, &req, deadline, Some(&stop), &mut times.send).await {
                        Ok(resp) => {
                            last_429 = (resp.status == 429).then(|| resp.header("retry-after").and_then(|v| retry_after_s(v, unix_now())));
                            let t = std::time::Instant::now();
                            run.feed(resp);
                            times.engine += t.elapsed();
                            if login_turn.is_some() && !run.logging_in() {
                                if !run.failed() {
                                    let mut shared = self.session.lock().expect("session lock");
                                    shared.session = run.session().clone();
                                    shared.logins += 1;
                                    seen = shared.logins;
                                }
                                login_turn = None;
                            }
                        }
                        Err(e) => break Err(Failure::transport(e)),
                    },
                    Step::Done(Ok(o)) => break Ok(o.releases),
                    Step::Done(Err(e)) => {
                        let mut f = Failure::new(e.to_string());
                        if matches!(e, SearchError::Status(429) | SearchError::LoggedOut(429)) {
                            f.upstream_429 = Some(last_429.flatten());
                        }
                        if let SearchError::Unsupported(_) = e {
                            f.unsupported = true;
                        }
                        break Err(f);
                    }
                }
            }
        };
        drop(login_turn);
        // Cookies the search's answers set are kept, unless a login of another search stored a
        // newer session meanwhile.
        if session != before {
            let mut shared = self.session.lock().expect("session lock");
            if shared.logins == seen {
                shared.session = session;
            }
        }
        outcome
    }
}

impl Indexer {
    /// How long the site's recent answers took, for log lines.
    pub fn history(&self) -> String {
        self.transport.history()
    }

    /// The session's cookies as a request header, for a grab.
    pub fn cookie_headers(&self) -> Vec<(String, String)> {
        self.session.lock().expect("session lock").session.header().map(|c| vec![("Cookie".to_string(), c)]).unwrap_or_default()
    }

    /// One request through this indexer's transport, with the usual spacing and retries.
    pub async fn fetch(&self, ctx: &crate::api::State, req: &dredgr_engine::search::Request, deadline: Instant, gap: Duration) -> Result<dredgr_engine::search::Response, TransportError> {
        self.transport.send(&ctx.hosts, gap, req, deadline, None, &mut SendTimes::default()).await
    }
}

/// A `Retry-After` value as seconds from `now` (Unix seconds): delay-seconds, or an HTTP date in
/// any of RFC 9110's three formats (5.6.7), a date in the past being 0. Prowlarr reads a date as
/// well: one 120 s ahead put the indexer into the same 5 min back-off as `120` (row D5-date).
pub fn retry_after_s(value: &str, now: i64) -> Option<u64> {
    let v = value.trim();
    if !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) {
        // Too many digits for a u64 is still "a very long time".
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
    let number = |s: &str| if !s.is_empty() && s.len() <= 4 && s.bytes().all(|b| b.is_ascii_digit()) { s.parse::<i64>().ok() } else { None };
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

fn compile(path: &std::path::Path, base: &str, settings: &[(String, String)], spacing: Duration) -> Result<Arc<Ready>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let def = CompiledDefinition::compile(&text).map_err(|d| {
        let errors: Vec<String> = d.iter().filter(|d| d.severity == dredgr_engine::definition::Severity::Error).map(|d| format!("line {} ({}): {}", d.line, d.path, d.message)).collect();
        format!("{}: {}", path.display(), errors.join("; "))
    })?;
    let mut base = base.to_string();
    if !base.ends_with('/') {
        base.push('/');
    }
    host_of(&base).ok_or_else(|| format!("base URL {base} is not an absolute URL"))?;
    let mut config = Config::new(&def.definition, &base);
    for (k, v) in settings {
        config.set(k, v);
    }
    let mut caps = String::new();
    crate::torznab::write_caps(&mut caps, &def.definition, &def.categories);
    let delay = def.definition.request_delay.filter(|d| d.is_finite() && *d > 0.0).map(Duration::from_secs_f64);
    let gap = delay.map_or(spacing, |d| d.max(spacing));
    let unsupported = def.unsupported().map(str::to_string);
    Ok(Arc::new(Ready { def, config, caps, unsupported, gap }))
}

#[cfg(test)]
mod tests {
    use super::*;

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
        for bad in ["", "-5", "1.5", "soon", "Sun, 06 Nov 1994 08:49:37 CET", "Sun, 32 Nov 1994 08:49:37 GMT", "Sun, 06 Nov 1994 24:00:00 GMT", "Sun, 06 Foo 1994 08:49:37 GMT"] {
            assert_eq!(retry_after_s(bad, now), None, "{bad:?}");
        }
    }
}
