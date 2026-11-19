//! Webhooks for health events (FEATURES V1.x, D-292): each webhook (`store::webhooks`, the
//! API's `/webhooks`) is sent a JSON body in the shape of Prowlarr's Webhook notification when a
//! health check (`native::health`) starts finding an issue (`Health`) and when it stops
//! (`HealthRestored`), and `Test` when it is tested, so a receiver made for Prowlarr's keeps
//! working (golden `webhook/webhook.json`).
//!
//! Prowlarr's rule, recorded and read (D-292): an event per check when it starts failing and
//! when it stops, none while it keeps failing (a new message or level sends nothing); the
//! restore carries the last issue seen; errors are sent to every webhook, warnings to those
//! that include them, notices never; nothing in the first 15 minutes after a start, then every
//! issue standing at once. Each is sent once; a failure is logged, not repeated, and the webhook
//! is failing (the health check `webhooksFailing`, D-294) until a sending or test to it works.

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

/// The issue each check last found, once the watch has begun (after the grace); the webhooks as
/// last read, used while the store cannot be read (its stop is an issue too); and the webhooks
/// failing, each with why.
#[derive(Default)]
pub struct Seen {
    issues: Option<Vec<(HealthCheck, HealthLevel, String)>>,
    hooks: Vec<Webhook>,
    failing: Vec<(u32, String)>,
}

/// Note what a sending or test to webhook `id` came to: it is failing, with why, from a failure
/// until one works (D-294; Prowlarr's `NotificationStatusCheck` names a webhook only while its
/// back-off lasts, 1 minute after a first failure). Kept in memory: after a start nothing is
/// known of a webhook until dredgr sends to it.
pub fn record(state: &State, id: u32, outcome: &Result<(), String>) {
    let mut seen = state.system.health_seen.lock().expect("health seen lock");
    seen.failing.retain(|f| f.0 != id);
    if let Err(why) = outcome {
        seen.failing.push((id, why.clone()));
    }
}

/// The webhooks failing, by id, each with why its last sending failed.
pub fn failing(state: &State) -> Vec<(u32, String)> {
    state.system.health_seen.lock().expect("health seen lock").failing.clone()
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
    }
}

/// Send `body` to `w`: its method, JSON, Basic credentials when a user name or password is set
/// (Prowlarr's rule), through the apps' transport (the global proxy, certificate validation).
/// An answer of 2xx is success; the error says what went wrong.
pub async fn send(state: &State, w: &Webhook, body: &Value) -> Result<(), String> {
    let auth = (!w.username.trim().is_empty() || !w.password.trim().is_empty()).then(|| format!("Basic {}", crate::proxy::base64(format!("{}:{}", w.username, w.password).as_bytes())));
    let mut headers = vec![("Accept", "application/json")];
    if let Some(a) = &auth {
        headers.push(("Authorization", a.as_str()));
    }
    let bytes = serde_json::to_vec(body).expect("a JSON value serializes");
    let r = state.system.apps.call(if w.put { "PUT" } else { "POST" }, &w.url, &headers, Some(&bytes), SEND_LIMIT).await.map_err(|e| e.to_string())?;
    if (200..300).contains(&r.status) { Ok(()) } else { Err(format!("the webhook answered {}", r.status)) }
}

/// Look at the issues once and send what changed, when a webhook wants health events and the
/// grace is over: run by `main` every [`EVERY`].
pub async fn tick(state: &State) {
    let started = state.system.started.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    if state.now() - started < GRACE_S {
        return;
    }
    let read = match state.system.store.as_ref().filter(|s| s.running()) {
        Some(store) => store.call(|c| crate::store::webhooks::all(c)).await.ok(),
        None => None,
    };
    let hooks: Vec<Webhook> = {
        let mut seen = state.system.health_seen.lock().expect("health seen lock");
        if let Some(all) = read {
            seen.hooks = all.into_iter().filter(|w| w.on_health_issue || w.on_health_restored).collect();
        }
        if seen.hooks.is_empty() {
            // Looked at again from scratch when one is added: what stands then is sent then.
            seen.issues = None;
        }
        seen.hooks.clone()
    };
    if hooks.is_empty() {
        return;
    }
    let Ok(issues) = crate::native::health::issues(state).await else { return };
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

#[cfg(test)]
mod tests;
