//! Webhooks in dredgr's own API: `/webhooks`, where dredgr sends its health and grab
//! events (`crate::webhook`), in the store alone (`store::webhooks`). The values are Prowlarr's
//! Webhook notification's (goldens `webhook/webhook.json`, `webhook/grab.json`), but the events
//! it cannot send (updates, grabs through its own UI) are not offered.

use hyper::StatusCode;

use super::{Call, NoContent, Problem, ProblemType};
use crate::openapi::{api_enum, api_input, api_object};
use crate::store::webhooks::{self as stored, Error};

api_enum! {
    /// The HTTP method a webhook is sent with.
    pub enum WebhookMethod {
        Post = "POST",
        Put = "PUT",
    }
}

api_object! {
    /// Where dredgr sends its health and grab events: a JSON body in the shape of Prowlarr's
    /// Webhook notification, so a receiver made for Prowlarr's keeps working. `eventType`
    /// `Health` when a health check (`/health/checks`) starts finding an issue, `HealthRestored`
    /// when it stops (with the last issue it found), `Grab` after each grab through an indexer's
    /// download link (a failed one too), `Test` from a test; nothing while an issue stands, even
    /// when its message or level changes; no health event in the first 15 minutes after a
    /// start, then every issue standing. Each event is sent once; a failure is in dredgr's log,
    /// and the webhook is named by the health check `webhooksFailing` until a sending or test
    /// to it works.
    pub struct Webhook {
        /// The webhook's id, given by dredgr and never given again.
        pub id: u32,
        pub name: String,
        /// Where it is sent, as it is (`http://` or `https://`).
        pub url: String,
        pub method: WebhookMethod,
        /// The user name of its Basic authentication; empty for none. The password is never
        /// shown.
        pub username: String,
        /// Whether a password is set (it is never shown).
        pub password_set: bool,
        /// Sent `Health` events: errors, and warnings when `includeHealthWarnings`.
        pub on_health_issue: bool,
        /// Sent `HealthRestored` events, under the same rule for their level.
        pub on_health_restored: bool,
        /// Warnings too, not only errors (notices are never sent).
        pub include_health_warnings: bool,
        /// Sent `Grab` events: the release's title as the app's link names it, the indexer's
        /// name, who grabbed it (`source`, from the request's `User-Agent`) and from where
        /// (`host`: the name the client's address resolves back to, else the address).
        pub on_grab: bool,
        /// Its tags, by id (`/tags`): with any, only the grabs of indexers sharing one of them
        /// are sent; health events always are.
        pub tags: Vec<u32>,
        /// What dredgr's sendings to it and its tests found since dredgr started (or since it
        /// was sent elsewhere untested); its passing test when it was saved counts.
        pub status: super::proxies::ReachStatus,
    }
}

api_input! {
    /// A webhook as it should be: a new one, or every value of one to change (what is left out
    /// takes its default), except the password, which is kept unless given.
    pub struct WebhookInput {
        /// What to call it; no other webhook may have the same name (letter case aside).
        pub name: String,
        /// Where to send it: `http://` or `https://`, its path and query as the receiver wants
        /// them.
        pub url: String,
        /// Left out: `POST`.
        pub method: Option<WebhookMethod>,
        /// Basic authentication, sent when the user name or the password is not blank. Left
        /// out: none.
        pub username: Option<String>,
        /// Left out or null: the one the webhook has (none for a new one).
        pub password: Option<String>,
        /// Left out: true.
        pub on_health_issue: Option<bool>,
        /// Left out: true.
        pub on_health_restored: Option<bool>,
        /// Left out: false.
        pub include_health_warnings: Option<bool>,
        /// Left out: false.
        pub on_grab: Option<bool>,
        /// Left out: none.
        pub tags: Option<Vec<u32>>,
    }
}

api_object! {
    /// What a test of a webhook found.
    pub struct WebhookTest {
        /// Whether the receiver took the test's event (an answer of 2xx).
        pub ok: bool,
        /// Why not, when it did not; null when it did.
        pub reason: Option<String>,
    }
}

fn bad(detail: impl Into<String>) -> Problem {
    Problem::new(StatusCode::BAD_REQUEST, detail)
}

/// The webhook as shown, its status from `seen` ([`crate::webhook::seen`]).
fn shown(w: stored::Webhook, seen: &[(u32, crate::proxy::Seen)]) -> Webhook {
    let status = super::proxies::reach_of(seen.iter().find(|s| s.0 == w.id).map(|s| s.1.clone()).unwrap_or_default());
    Webhook {
        id: w.id,
        name: w.name,
        url: w.url,
        method: if w.put { WebhookMethod::Put } else { WebhookMethod::Post },
        username: w.username,
        password_set: !w.password.is_empty(),
        on_health_issue: w.on_health_issue,
        on_health_restored: w.on_health_restored,
        include_health_warnings: w.include_health_warnings,
        on_grab: w.on_grab,
        tags: w.tags,
        status,
    }
}

/// The webhook `input` describes, checked; `current` is the one it changes.
#[inline(never)]
pub(crate) fn configure(input: WebhookInput, current: Option<&stored::Webhook>) -> Result<stored::Webhook, Problem> {
    let name = input.name.trim();
    if name.is_empty() || name.chars().any(char::is_control) {
        return Err(bad("name: give the webhook a name, without control characters."));
    }
    let url = input.url.trim();
    if let Some(why) = url_problem(url) {
        return Err(bad(format!("url: {url:?} {why}.")));
    }
    let username = input.username.unwrap_or_default();
    let password = input.password.or_else(|| current.map(|c| c.password.clone())).unwrap_or_default();
    if username.contains(':') || username.chars().chain(password.chars()).any(char::is_control) {
        return Err(bad(
            "username, password: Basic credentials take no `:` in the user name (RFC 7617) and no control characters.",
        ));
    }
    Ok(stored::Webhook {
        id: current.map_or(0, |c| c.id),
        name: name.to_string(),
        url: url.to_string(),
        put: input.method == Some(WebhookMethod::Put),
        username,
        password,
        on_health_issue: input.on_health_issue.unwrap_or(true),
        on_health_restored: input.on_health_restored.unwrap_or(true),
        include_health_warnings: input.include_health_warnings.unwrap_or(false),
        on_grab: input.on_grab.unwrap_or(false),
        tags: {
            let mut tags = input.tags.unwrap_or_default();
            tags.sort_unstable();
            tags.dedup();
            tags
        },
    })
}

/// Why `url` cannot be sent to, if it cannot: a query is taken (receivers often want a key in
/// it), credentials in it are not (they go in `username` and `password`).
fn url_problem(url: &str) -> Option<&'static str> {
    if url.bytes().any(|b| b <= b' ' || b == 0x7f) {
        return Some("holds a space or a control character");
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return Some("is not an absolute http:// or https:// address");
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return Some("is not an http:// or https:// address");
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return Some("holds a user name or password; give them as `username` and `password`");
    }
    if authority.is_empty() || authority.starts_with(':') {
        return Some("has no host");
    }
    None
}

enum Op {
    All,
    One(u32),
    Save(stored::Webhook, bool),
    Delete(u32),
}

/// Run `op` on the store's writer: the webhooks found, saved (none when missing), or whether a
/// delete found its row (as one webhook or none).
async fn run(call: &Call, op: Op) -> Result<Vec<stored::Webhook>, Problem> {
    let store = match &call.state.system.store {
        Some(s) if s.running() => s.clone(),
        _ => {
            return Err(Problem::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "The store has stopped: webhooks can be neither read nor changed. dredgr's log says why; restart dredgr.",
            ));
        }
    };
    let found = store
        .call(move |c| {
            Ok(match op {
                Op::All => stored::all(c).map_err(Error::from),
                Op::One(id) => stored::get(c, id).map(|w| w.into_iter().collect()).map_err(Error::from),
                Op::Save(w, change) => stored::save(c, &w, change).map(|w| w.into_iter().collect()),
                Op::Delete(id) => stored::delete(c, id)
                    .map(|gone| if gone { vec![stored::Webhook { id, ..empty() }] } else { Vec::new() })
                    .map_err(Error::from),
            })
        })
        .await
        .map_err(failed)?;
    match found {
        Ok(w) => Ok(w),
        Err(Error::NameTaken(other)) => {
            Err(Problem::new(StatusCode::CONFLICT, format!("name: webhook {other} has this name.")))
        }
        Err(Error::UnknownTag(tag)) => Err(bad(format!("tags: no tag has the id {tag}; `/tags` lists them."))),
        Err(e) => Err(failed(e)),
    }
}

fn empty() -> stored::Webhook {
    stored::Webhook {
        id: 0,
        name: String::new(),
        url: String::new(),
        put: false,
        username: String::new(),
        password: String::new(),
        on_health_issue: false,
        include_health_warnings: false,
        on_health_restored: false,
        on_grab: false,
        tags: Vec::new(),
    }
}

fn failed(e: impl std::fmt::Display) -> Problem {
    crate::log!(Error, "webhooks in the store: {e}");
    Problem::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "The store refused the work; dredgr's log says why. Nothing was changed.",
    )
}

fn id_of(call: &Call) -> Result<u32, Problem> {
    let raw = call.param("id");
    raw.parse::<u32>().ok().filter(|_| !raw.starts_with('+')).ok_or_else(|| missing(raw))
}

fn missing(raw: impl std::fmt::Display) -> Problem {
    Problem::new(StatusCode::NOT_FOUND, format!("No webhook has the id {raw}."))
}

/// The stored webhook the path names; 404 when there is none.
async fn current(call: &Call) -> Result<stored::Webhook, Problem> {
    let id = id_of(call)?;
    run(call, Op::One(id)).await?.pop().ok_or_else(|| missing(id))
}

pub(super) async fn list_webhooks(call: Call) -> Result<Vec<Webhook>, Problem> {
    let seen = crate::webhook::seen(&call.state);
    Ok(run(&call, Op::All).await?.into_iter().map(|w| shown(w, &seen)).collect())
}

pub(super) async fn get_webhook(call: Call) -> Result<Webhook, Problem> {
    let w = current(&call).await?;
    Ok(shown(w, &crate::webhook::seen(&call.state)))
}

pub(super) async fn create_webhook(call: Call, input: WebhookInput) -> Result<Webhook, Problem> {
    save(call, input, false).await
}

pub(super) async fn update_webhook(call: Call, input: WebhookInput) -> Result<Webhook, Problem> {
    save(call, input, true).await
}

/// Add a webhook, or change the one the path names; tested first (sent a `Test` event, as
/// Prowlarr does) unless `forceSave`.
async fn save(call: Call, input: WebhookInput, change: bool) -> Result<Webhook, Problem> {
    let force = call.flag("forceSave")?;
    let was = if change { Some(current(&call).await?) } else { None };
    let w = configure(input, was.as_ref())?;
    if !force && let Err(why) = crate::webhook::send(&call.state, &w, &crate::webhook::test_body()).await {
        crate::log!(
            Warn,
            "webhook {} not {} through the API: its test failed: {why}",
            w.name,
            if change { "changed" } else { "added" }
        );
        return Err(Problem::typed(
            ProblemType::TestFailed,
            format!(
                "The webhook's test failed, so it was not saved: {why}. Correct it, or send the request again with ?forceSave=true to save it as it is."
            ),
            why,
        ));
    }
    let id = w.id;
    let target_changed = was
        .as_ref()
        .is_some_and(|c| (&c.url, c.put, &c.username, &c.password) != (&w.url, w.put, &w.username, &w.password));
    let saved = run(&call, Op::Save(w, change)).await?.pop().ok_or_else(|| missing(id))?;
    if !force {
        crate::webhook::record(&call.state, saved.id, &Ok(()));
    } else if target_changed {
        crate::webhook::forget(&call.state, saved.id);
    }
    crate::log!(
        Info,
        "webhook {} ({}) {} through the API",
        saved.id,
        saved.name,
        if change { "changed" } else { "added" }
    );
    Ok(shown(saved, &crate::webhook::seen(&call.state)))
}

pub(super) async fn delete_webhook(call: Call) -> Result<NoContent, Problem> {
    let id = id_of(&call)?;
    run(&call, Op::Delete(id)).await?.pop().ok_or_else(|| missing(id))?;
    crate::webhook::forget(&call.state, id);
    crate::log!(Info, "webhook {id} deleted through the API");
    Ok(NoContent)
}

pub(super) async fn test_webhook(call: Call) -> Result<WebhookTest, Problem> {
    let w = current(&call).await?;
    let outcome = crate::webhook::send(&call.state, &w, &crate::webhook::test_body()).await;
    crate::webhook::record(&call.state, w.id, &outcome);
    crate::log!(
        Info,
        "webhook {} ({}) tested through the API: {}",
        w.id,
        w.name,
        if outcome.is_ok() { "works" } else { "does not work" }
    );
    Ok(WebhookTest { ok: outcome.is_ok(), reason: outcome.err() })
}
