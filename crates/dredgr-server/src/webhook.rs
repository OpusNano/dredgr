//! Webhooks for health and grab events: each webhook
//! (`store::webhooks`, the API's `/webhooks`) is sent a JSON body in the shape of Prowlarr's
//! Webhook notification when a health check (`native::health`) starts finding an issue
//! (`Health`) and when it stops (`HealthRestored`), after a grab through an indexer's download
//! link (`Grab`, [`grabbed`]), and `Test` when it is tested, so a receiver made for Prowlarr's
//! keeps working (goldens `webhook/webhook.json`, `webhook/grab.json`).
//!
//! Prowlarr's rule, recorded and read: an event per check when it starts failing and
//! when it stops, none while it keeps failing (a new message or level sends nothing); the
//! restore carries the last issue seen; errors are sent to every webhook, warnings to those
//! that include them, notices never; nothing in the first 15 minutes after a start, then every
//! issue standing at once. Each is sent once; a failure is logged, not repeated, and the webhook
//! is failing (the health check `webhooksFailing`) until a sending or test to it works.

use std::time::Duration;

use serde_json::{Value, json};

use crate::api::State;
use crate::native::health::{HealthCheck, HealthIssue, HealthLevel};
use crate::store::webhooks::Webhook;

/// No event in the first 15 minutes after a start (Prowlarr's start-up grace): what fails
/// while a start settles is reported only if it still does then.
pub const GRACE_S: i64 = 15 * 60;

/// How often the issues are looked at while a webhook wants them.
pub const EVERY: Duration = Duration::from_secs(15);

/// How long one sending may take, the connection included.
pub const SEND_LIMIT: Duration = Duration::from_secs(30);

#[derive(Default)]
pub struct Seen {
    /// The issue each check last found, once the watch has begun (after the grace).
    issues: Option<Vec<(HealthCheck, HealthLevel, String)>>,
    /// The webhooks wanting health events as last read, used while the store cannot be read.
    hooks: Vec<Webhook>,
    /// What was seen of each webhook sent to or tested since the start.
    seen: Vec<(u32, crate::proxy::Seen)>,
    /// Every webhook as read at a count of [`crate::store::webhooks::changes`] ([`all`]).
    read: Option<(u64, std::sync::Arc<[Webhook]>)>,
    /// A digest of the issues last announced to the event streams (`GET /events`).
    announced: Option<u64>,
}

/// Every webhook, by id: the list last read while no webhook was written since, else read from
/// the store again; None when it must be read and the store cannot be.
pub async fn all(state: &State) -> Option<std::sync::Arc<[Webhook]>> {
    let changes_before_read = crate::store::webhooks::changes();
    if let Some(known) = known_at(state, changes_before_read) {
        return Some(known);
    }
    let store = state.system.store.as_ref().filter(|s| s.running())?;
    let read: std::sync::Arc<[Webhook]> = store.call(|c| crate::store::webhooks::all(c)).await.ok()?.into();
    let mut seen = state.system.health_seen.lock().expect("health seen lock");
    if seen.read.as_ref().is_none_or(|r| r.0 <= changes_before_read) {
        seen.read = Some((changes_before_read, std::sync::Arc::clone(&read)));
    }
    Some(read)
}

/// The list [`all`] keeps, if no webhook was written since it was read.
fn known_at(state: &State, at: u64) -> Option<std::sync::Arc<[Webhook]>> {
    let seen = state.system.health_seen.lock().expect("health seen lock");
    seen.read.as_ref().filter(|r| r.0 == at).map(|r| std::sync::Arc::clone(&r.1))
}

/// Note what a sending or test to webhook `id` came to: it is failing, with why, from a failure
/// until one works (Prowlarr's `NotificationStatusCheck` names a webhook only while its
/// back-off lasts, 1 minute after a first failure), and when it was last seen working or
/// failing. Kept in memory: after a start nothing is known of a webhook until dredgr sends to
/// it. The event streams hear of it when it starts or stops failing, or fails for another reason.
pub fn record(state: &State, id: u32, outcome: &Result<(), String>) {
    let now = crate::indexer::unix_now();
    let mut seen = state.system.health_seen.lock().expect("health seen lock");
    let at = match seen.seen.iter().position(|f| f.0 == id) {
        Some(i) => i,
        None => {
            seen.seen.push((id, crate::proxy::Seen::default()));
            seen.seen.len() - 1
        }
    };
    let s = &mut seen.seen[at].1;
    let before = failing_why(s).map(str::to_owned);
    match outcome {
        Ok(()) => s.failing_since = None,
        Err(why) => {
            s.failing_since.get_or_insert(now);
            s.last_failure = Some((now, why.clone()));
        }
    }
    s.last_check = Some((now, outcome.is_ok()));
    if before.as_ref() != outcome.as_ref().err() {
        state.system.events().changed(&[crate::events::List::Webhooks, crate::events::List::Health]);
    }
}

/// Forget what was seen of webhook `id` (deleted, or sent elsewhere untested).
pub fn forget(state: &State, id: u32) {
    let mut seen = state.system.health_seen.lock().expect("health seen lock");
    let Some(i) = seen.seen.iter().position(|f| f.0 == id) else { return };
    let gone = seen.seen.remove(i);
    if gone.1.failing_since.is_some() {
        state.system.events().changed(&[crate::events::List::Webhooks, crate::events::List::Health]);
    }
}

/// Why the webhook is failing, if it is.
fn failing_why(s: &crate::proxy::Seen) -> Option<&str> {
    s.failing_since.and(s.last_failure.as_ref()).map(|f| f.1.as_str())
}

/// The webhooks failing, by id, each with why its last sending failed.
pub fn failing(state: &State) -> Vec<(u32, String)> {
    let seen = state.system.health_seen.lock().expect("health seen lock");
    seen.seen.iter().filter_map(|(id, s)| Some((*id, failing_why(s)?.to_owned()))).collect()
}

/// What was seen of every webhook sent to or tested since the start, by id.
pub fn seen(state: &State) -> Vec<(u32, crate::proxy::Seen)> {
    state.system.health_seen.lock().expect("health seen lock").seen.clone()
}

/// One event to send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    /// `HealthRestored` (the check found nothing this time) rather than `Health`.
    pub restored: bool,
    pub check: HealthCheck,
    /// The issue's, for a restore the last one seen.
    pub level: HealthLevel,
    pub message: String,
}

impl Seen {
    /// The events since the last look, `issues` being what the checks find now; the first look
    /// reports every issue.
    pub fn changes(&mut self, issues: &[HealthIssue]) -> Vec<Event> {
        let before = self.issues.take().unwrap_or_default();
        let mut events = Vec::new();
        for i in issues {
            if !before.iter().any(|b| b.0 == i.check) {
                events.push(Event { restored: false, check: i.check, level: i.level, message: i.message.clone() });
            }
        }
        for (check, level, message) in &before {
            if !issues.iter().any(|i| i.check == *check) {
                events.push(Event { restored: true, check: *check, level: *level, message: message.clone() });
            }
        }
        self.issues = Some(issues.iter().map(|i| (i.check, i.level, i.message.clone())).collect());
        events
    }
}

impl Event {
    /// Whether `w` is sent this event.
    pub fn wanted_by(&self, w: &Webhook) -> bool {
        let level = match self.level {
            HealthLevel::Error => true,
            HealthLevel::Warning => w.include_health_warnings,
            HealthLevel::Notice => false,
        };
        level && if self.restored { w.on_health_restored } else { w.on_health_issue }
    }

    /// The body, as Prowlarr's: keys in its order, the restore without `applicationUrl`; no
    /// `wikiUrl` (Prowlarr's points into its own wiki; it leaves the key out when it has none).
    pub fn body(&self) -> Value {
        let level = match self.level {
            HealthLevel::Error => "error",
            HealthLevel::Warning => "warning",
            HealthLevel::Notice => "notice",
        };
        let mut body = json!({"eventType": if self.restored { "HealthRestored" } else { "Health" }, "instanceName": INSTANCE, "level": level, "message": self.message, "type": source(self.check)});
        if !self.restored {
            body["applicationUrl"] = json!("");
        }
        body
    }
}

/// `instanceName` in every body (Prowlarr's: its instance name, "Prowlarr" unless set).
pub const INSTANCE: &str = "dredgr";

/// A test's body.
pub fn test_body() -> Value {
    json!({"applicationUrl": "", "eventType": "Test", "instanceName": INSTANCE})
}

/// `type`: the name of Prowlarr's check that finds the same, so a receiver that tells them
/// apart by it keeps working; dredgr's own name for the checks Prowlarr has not.
pub fn source(check: HealthCheck) -> &'static str {
    match check {
        HealthCheck::IndexersFailing => "IndexerStatusCheck",
        HealthCheck::IndexersFailingLong => "IndexerLongTermStatusCheck",
        HealthCheck::IndexersVipExpired => "IndexerVIPExpiredCheck",
        HealthCheck::IndexersVipExpiring => "IndexerVIPCheck",
        HealthCheck::IndexerDefinitionUnusable => "IndexerNoDefinitionCheck",
        HealthCheck::NoIndexersEnabled => "IndexerCheck",
        HealthCheck::ProxiesFailing => "IndexerProxyStatusCheck",
        HealthCheck::AppsFailing => "ApplicationStatusCheck",
        HealthCheck::AppsFailingLong => "ApplicationLongTermStatusCheck",
        HealthCheck::WebhooksFailing => "NotificationStatusCheck",
        HealthCheck::StoreStopped => "storeStopped",
        HealthCheck::IndexersLeavingRowsOut => "indexersLeavingRowsOut",
        HealthCheck::DefinitionsRefused => "definitionsRefused",
        HealthCheck::RestartPending => "restartPending",
        HealthCheck::BackupFailing => "backupFailing",
        HealthCheck::IndexersNotSynced => "indexersNotSynced",
    }
}

/// What a webhook's address and login hold that must stay out of the log: the user and
/// password, and the path segments of [`TOKEN_MIN`] bytes or more, where services such as
/// Discord and Slack put the token that lets anyone post (query values and a URL's own
/// user and password are hidden by name, `log::hide`).
fn webhook_secrets(w: &Webhook) -> Vec<&str> {
    let path = w.url.split_once("://").map_or("", |(_, rest)| rest.split(['?', '#']).next().unwrap_or(""));
    let segments = path.split('/').skip(1).filter(|s| s.len() >= TOKEN_MIN);
    [w.username.trim(), w.password.trim()].into_iter().filter(|v| !v.is_empty()).chain(segments).collect()
}

/// The shortest path segment of a webhook's address taken for a token: Discord's are 68 bytes,
/// Slack's 24, while words of a path (`webhooks`, `services`, `api`) are shorter.
const TOKEN_MIN: usize = 16;

/// Send `body` to `w`: its method, JSON, Basic credentials when a user name or password is set
/// (Prowlarr's rule), through the apps' transport (the global proxy, certificate validation).
/// An answer of 2xx is success; the error says what went wrong.
pub async fn send(state: &State, w: &Webhook, body: &Value) -> Result<(), String> {
    crate::log::hide::keep(&format!("webhook {} {}", w.id, w.url), webhook_secrets(w));
    let auth = (!w.username.trim().is_empty() || !w.password.trim().is_empty())
        .then(|| format!("Basic {}", crate::proxy::base64(format!("{}:{}", w.username, w.password).as_bytes())));
    let mut headers = vec![("Accept", "application/json")];
    if let Some(a) = &auth {
        headers.push(("Authorization", a.as_str()));
    }
    let bytes = serde_json::to_vec(body).expect("a JSON value serializes");
    let r = state
        .system
        .apps
        .call(if w.put { "PUT" } else { "POST" }, &w.url, &headers, Some(&bytes), SEND_LIMIT)
        .await
        .map_err(|e| e.to_string())?;
    if (200..300).contains(&r.status) { Ok(()) } else { Err(format!("the webhook answered {}", r.status)) }
}

/// [`tick`] every [`EVERY`], for ever. Spawned as a task of its own: a receiver that takes
/// up to [`SEND_LIMIT`] to answer then holds up nothing else.
pub async fn watch(state: std::sync::Arc<State>) {
    loop {
        tokio::time::sleep(EVERY).await;
        tick(&state).await;
    }
}

/// Look at the issues once and send what changed, when a webhook wants health events and the
/// grace is over: run by [`watch`].
pub async fn tick(state: &State) {
    let hub = state.system.events();
    let watched = hub.watched();
    let started = state.system.started.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    if state.now() - started < GRACE_S {
        if watched {
            announce(state, &hub).await;
        }
        return;
    }
    let read = all(state).await;
    let hooks: Vec<Webhook> = {
        let mut seen = state.system.health_seen.lock().expect("health seen lock");
        if let Some(all) = read {
            seen.hooks = all.iter().filter(|w| w.on_health_issue || w.on_health_restored).cloned().collect();
        }
        if seen.hooks.is_empty() {
            seen.issues = None;
        }
        seen.hooks.clone()
    };
    if hooks.is_empty() {
        if watched {
            announce(state, &hub).await;
        }
        return;
    }
    let Ok(issues) = crate::native::health::issues(state).await else { return };
    if watched {
        announced(state, &hub, &issues);
    }
    let events = state.system.health_seen.lock().expect("health seen lock").changes(&issues);
    for e in &events {
        let body = e.body();
        for w in hooks.iter().filter(|w| e.wanted_by(w)) {
            let what = if e.restored { "end of health issue" } else { "health issue" };
            let outcome = send(state, w, &body).await;
            record(state, w.id, &outcome);
            match outcome {
                Ok(()) => crate::log!(Info, "webhook {} ({}): {what} sent: {}", w.id, w.name, e.message),
                Err(why) => crate::log!(Warn, "webhook {} ({}): {what} not sent: {why}", w.id, w.name),
            }
        }
    }
}

/// Tell the event streams when the issues differ from those last told: some come and go with
/// time alone (an indexer failing for long, a VIP's end coming), with no change to announce them.
async fn announce(state: &State, hub: &crate::events::Hub) {
    if let Ok(issues) = crate::native::health::issues(state).await {
        announced(state, hub, &issues);
    }
}

fn announced(state: &State, hub: &crate::events::Hub, issues: &[crate::native::health::HealthIssue]) {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_vec(issues).unwrap_or_default().hash(&mut h);
    let digest = h.finish();
    let mut seen = state.system.health_seen.lock().expect("health seen lock");
    if seen.announced.replace(digest).is_some_and(|d| d != digest) {
        drop(seen);
        hub.changed(&[crate::events::List::Health]);
    }
}

/// A grab through an indexer's download link (golden `webhook/grab.json`): what its
/// `Grab` event tells. Sent for every grab the history records, a failed one, a magnet and a
/// redirect to the site's link too (Prowlarr's), none for one refused before the site (over a
/// limit, in back-off, switched off).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grab {
    pub indexer: u32,
    pub indexer_name: String,
    /// The indexer's tags, by id: a webhook with tags is sent the grab when it shares one.
    pub indexer_tags: Vec<u32>,
    /// The release's title, as the app's link names it (`file`; empty without one).
    pub title: String,
    /// Who grabbed it, by Prowlarr's rule ([`grab_source`]).
    pub source: String,
    /// Where the request came from; its name is looked up when the event is sent ([`host`]).
    pub peer: Option<std::net::IpAddr>,
}

/// `source` of a grab, Prowlarr's rule over the request's `User-Agent` (recorded: `Sonarr/4.0.9
/// (...)` is `Sonarr`, `curl` is `curl`, a browser's `Mozilla/5.0 ...` and anything else that is
/// not a name of letters and digits followed by `/` and more are `Other`). Not the history's
/// `source`, which keeps a browser's product name.
pub fn grab_source(user_agent: Option<&str>) -> String {
    let ua = user_agent.unwrap_or("").trim();
    if ua.starts_with("Mozilla/5.0") {
        return "Other".into();
    }
    let name_end = ua.bytes().position(|b| !b.is_ascii_alphanumeric()).unwrap_or(ua.len());
    let rest = &ua[name_end..];
    // `.+` after the slash: one more character, not a line break.
    let tail_ok =
        rest.is_empty() || rest.strip_prefix('/').is_some_and(|t| t.chars().next().is_some_and(|c| c != '\n'));
    if name_end > 0 && tail_ok { ua[..name_end].to_string() } else { "Other".into() }
}

impl Grab {
    /// Whether `w` is sent this grab: it wants grabs, and has no tags or shares one with the
    /// indexer (Prowlarr's rule, recorded).
    pub fn wanted_by(&self, w: &Webhook) -> bool {
        w.on_grab && (w.tags.is_empty() || w.tags.iter().any(|t| self.indexer_tags.contains(t)))
    }

    /// The body, as Prowlarr's for a grab through its download link: what it knows of the
    /// release there is the title and the indexer, so categories, genres and flags are empty and
    /// the date is .NET's zero date, as in Prowlarr's; `trigger` `api` (dredgr has no grabs of
    /// its own UI, Prowlarr's `manual`).
    pub fn body(&self, host: &str) -> Value {
        json!({
            "applicationUrl": "",
            "eventType": "Grab",
            "host": host,
            "instanceName": INSTANCE,
            "release": {"categories": [], "genres": [], "indexer": self.indexer_name, "indexerFlags": [], "publishDate": "0001-01-01T00:00:00Z", "releaseTitle": self.title},
            "source": self.source,
            "trigger": "api",
        })
    }
}

/// Send `g`'s event to every webhook that wants it, in a task of its own: the grab's answer
/// never waits for a webhook. Each is sent once, its outcome recorded for `webhooksFailing`.
/// Nothing at all, not even the task, while the webhooks are known and none wants grabs.
pub fn grabbed(state: &std::sync::Arc<State>, g: Grab) {
    if known_at(state, crate::store::webhooks::changes()).is_some_and(|all| !all.iter().any(|w| w.on_grab)) {
        return;
    }
    let state = std::sync::Arc::clone(state);
    tokio::spawn(async move {
        let Some(all) = all(&state).await else { return };
        let hooks: Vec<&Webhook> = all.iter().filter(|w| g.wanted_by(w)).collect();
        if hooks.is_empty() {
            return;
        }
        let host = match g.peer {
            Some(ip) => tokio::task::spawn_blocking(move || host(ip)).await.unwrap_or_default(),
            None => String::new(),
        };
        let body = g.body(&host);
        for w in &hooks {
            let outcome = send(&state, w, &body).await;
            record(&state, w.id, &outcome);
            match outcome {
                Ok(()) => crate::log!(
                    Info,
                    "webhook {} ({}): grab of {:?} from indexer {} sent",
                    w.id,
                    w.name,
                    g.title,
                    g.indexer
                ),
                Err(why) => crate::log!(
                    Warn,
                    "webhook {} ({}): grab of {:?} from indexer {} not sent: {why}",
                    w.id,
                    w.name,
                    g.title,
                    g.indexer
                ),
            }
        }
    });
}

/// `host` of a grab: the first label of the name the address resolves back to, else the address
/// (Prowlarr's rule; `127.0.0.1` is `localhost`, recorded). Blocking: a name service lookup.
pub fn host(ip: std::net::IpAddr) -> String {
    use std::net::IpAddr;
    let ip = match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        v4 => v4,
    };
    reverse(ip)
        .and_then(|name| name.split('.').next().filter(|l| !l.is_empty()).map(str::to_string))
        .unwrap_or_else(|| ip.to_string())
}

/// The name `ip` resolves back to (`getnameinfo`, a name required), if any.
fn reverse(ip: std::net::IpAddr) -> Option<String> {
    #[cfg(unix)]
    {
        let mut buf = [0 as libc::c_char; 1025];
        let rc = match ip {
            std::net::IpAddr::V4(v4) => {
                // SAFETY: a zeroed `sockaddr_in` is valid; the fields are set before use.
                let mut sa: libc::sockaddr_in = unsafe { std::mem::zeroed() };
                sa.sin_family = libc::AF_INET as libc::sa_family_t;
                sa.sin_addr = libc::in_addr { s_addr: u32::from_ne_bytes(v4.octets()) };
                // The BSDs' record carries its own length.
                #[cfg(target_vendor = "apple")]
                {
                    sa.sin_len = std::mem::size_of::<libc::sockaddr_in>() as u8;
                }
                // SAFETY: `sa` and `buf` live across the call, their sizes are given.
                unsafe {
                    libc::getnameinfo(
                        (&raw const sa).cast(),
                        std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
                        buf.as_mut_ptr(),
                        buf.len() as libc::socklen_t,
                        std::ptr::null_mut(),
                        0,
                        libc::NI_NAMEREQD,
                    )
                }
            }
            std::net::IpAddr::V6(v6) => {
                // SAFETY: a zeroed `sockaddr_in6` is valid; the fields are set before use.
                let mut sa: libc::sockaddr_in6 = unsafe { std::mem::zeroed() };
                sa.sin6_family = libc::AF_INET6 as libc::sa_family_t;
                sa.sin6_addr = libc::in6_addr { s6_addr: v6.octets() };
                #[cfg(target_vendor = "apple")]
                {
                    sa.sin6_len = std::mem::size_of::<libc::sockaddr_in6>() as u8;
                }
                // SAFETY: as above.
                unsafe {
                    libc::getnameinfo(
                        (&raw const sa).cast(),
                        std::mem::size_of::<libc::sockaddr_in6>() as libc::socklen_t,
                        buf.as_mut_ptr(),
                        buf.len() as libc::socklen_t,
                        std::ptr::null_mut(),
                        0,
                        libc::NI_NAMEREQD,
                    )
                }
            }
        };
        if rc != 0 {
            return None;
        }
        // SAFETY: on success `getnameinfo` wrote a NUL-terminated name into `buf`.
        let name = unsafe { std::ffi::CStr::from_ptr(buf.as_ptr()) };
        Some(name.to_string_lossy().into_owned())
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Networking::WinSock::{
            AF_INET, AF_INET6, IN_ADDR, IN_ADDR_0, IN6_ADDR, IN6_ADDR_0, NI_NAMEREQD, SOCKADDR_IN, SOCKADDR_IN6,
            getnameinfo,
        };
        // Winsock is started: the listener's socket was made before any grab.
        let mut buf = [0u8; 1025];
        let rc = match ip {
            std::net::IpAddr::V4(v4) => {
                // SAFETY: a zeroed `SOCKADDR_IN` is valid; the fields are set before use.
                let mut sa: SOCKADDR_IN = unsafe { std::mem::zeroed() };
                sa.sin_family = AF_INET;
                sa.sin_addr = IN_ADDR { S_un: IN_ADDR_0 { S_addr: u32::from_ne_bytes(v4.octets()) } };
                // SAFETY: `sa` and `buf` live across the call, their sizes are given.
                unsafe {
                    getnameinfo(
                        (&raw const sa).cast(),
                        std::mem::size_of::<SOCKADDR_IN>() as i32,
                        buf.as_mut_ptr(),
                        buf.len() as u32,
                        std::ptr::null_mut(),
                        0,
                        NI_NAMEREQD as i32,
                    )
                }
            }
            std::net::IpAddr::V6(v6) => {
                // SAFETY: a zeroed `SOCKADDR_IN6` is valid; the fields are set before use.
                let mut sa: SOCKADDR_IN6 = unsafe { std::mem::zeroed() };
                sa.sin6_family = AF_INET6;
                sa.sin6_addr = IN6_ADDR { u: IN6_ADDR_0 { Byte: v6.octets() } };
                // SAFETY: as above.
                unsafe {
                    getnameinfo(
                        (&raw const sa).cast(),
                        std::mem::size_of::<SOCKADDR_IN6>() as i32,
                        buf.as_mut_ptr(),
                        buf.len() as u32,
                        std::ptr::null_mut(),
                        0,
                        NI_NAMEREQD as i32,
                    )
                }
            }
        };
        if rc != 0 {
            return None;
        }
        let name = std::ffi::CStr::from_bytes_until_nul(&buf).ok()?;
        Some(name.to_string_lossy().into_owned())
    }
}

#[cfg(test)]
mod tests;
