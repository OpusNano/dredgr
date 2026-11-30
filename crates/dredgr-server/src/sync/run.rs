//! App sync's executor (SY-b2b1, D-177): talks to one app (Sonarr, Radarr, Lidarr, Whisparr)
//! through its API (`AppKind::api`: `/api/v1` for Lidarr, `/api/v3` for the others; the
//! `X-Api-Key` header), tests it, and syncs it: reads what the app holds, asks
//! the planner (`super::plan_keyed`) what to write, writes it, and records in the store which
//! entries are dredgr's (`store::apps::Entry`).
//!
//! As Prowlarr does (recorded, D-174 (2)): the app's version is read from its answers'
//! `X-Application-Version` header and an answer without one is refused (it is not one of the
//! apps), as is a version Prowlarr does not sync either ([`supported`], D-180); the test sends the app's own test of a Newznab entry at dredgr's indexer 0
//! (`super::test_entry`); an entry the app refuses to save because its own test of the entry
//! failed (a 400 with the app's validation failures) is sent again with `forceSave=true`, so the
//! app holds every indexer it should even while one fails (a POST too: Prowlarr's was not seen
//! refused, D-177).
//!
//! dredgr's own rules: the key is the one thing the app never shows, so `app_entry` keeps the
//! SHA-256 of the key dredgr last wrote into each entry, and an entry whose key dredgr did not
//! write, or wrote another, is written again (`plan_keyed`'s `stale`). An indexer whose
//! categories cannot be known now (a definition that does not compile, a Generic site whose
//! caps cannot be fetched) is left out of the sync: its entries stay as they are rather than be
//! deleted as no longer wanted, and the report names it.
//!
//! The automatic syncs (SY-b2b2, D-178): a change that alters what an app should hold queues a
//! sync (`soon`): of that app after its add or change, of every app not disabled after a change
//! of the indexers or a sync profile. One background task runs the queue, one sync at a time;
//! changes made while it runs are merged into one more pass, so a burst of changes costs at
//! most two syncs of each app. A sync that fails is logged; the next change, the schedule or
//! `POST /apps/{id}/sync` tries again.
//!
//! The apps' health (SY-c2, D-182, `super::status`): every sync and test that reaches an app
//! (or fails to) is recorded; the automatic syncs skip an app in back-off and run the sync it
//! missed when the back-off ends ([`tick`], from the sweep `main` runs every 15 s, which also
//! runs the 6-hourly schedule) or at once when a test of it passes.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use serde_json::Value;
use tokio::time::Instant;

use super::{App, AppKind, Op, Profile, Protocol, caps_categories, plan_keyed, test_entry};
use crate::api::State;
use crate::indexer::{Engine, unix_now};
use crate::store::apps::{self as stored, Entry, key_digest};

/// Whether dredgr syncs `kind` at `version` (as its `X-Application-Version` header says it);
/// why not when it does not. The versions Prowlarr syncs (recorded by `cargo xt compare
/// arrversion`, D-180, D-264): Sonarr 3.0.5 and later; Radarr 3.1.1 to 3.x, and 4.0.4 and
/// later (Radarr 4.0.0 to 4.0.3 are refused); Lidarr 1.0.2 and later; Whisparr any version,
/// whatever it says (Prowlarr reads none of it). Other than Whisparr's, a version that is not
/// numbers between dots is refused (Prowlarr fails its test).
pub fn supported(kind: AppKind, version: &str) -> Result<(), String> {
    let name = kind.name();
    let synced = match kind {
        AppKind::Sonarr => "3.0.5 and later",
        AppKind::Radarr => "3.1.1 to 3.x and 4.0.4 and later",
        AppKind::Lidarr => "1.0.2 and later",
        AppKind::Whisparr => return Ok(()),
    };
    let parts: Option<Vec<u32>> = version.trim().split('.').map(|p| p.parse().ok()).collect();
    let Some(parts) = parts else {
        return Err(format!("{name} says its version is {version:?}, which dredgr cannot read"));
    };
    // Missing parts count as 0 (Radarr "3" is before 3.1.1).
    let at = |i: usize| parts.get(i).copied().unwrap_or(0);
    let v = [at(0), at(1), at(2)];
    let oldest = match kind {
        AppKind::Sonarr => [3, 0, 5],
        AppKind::Radarr if v[0] == 3 => [3, 1, 1],
        AppKind::Radarr => [4, 0, 4],
        AppKind::Lidarr => [1, 0, 2],
        AppKind::Whisparr => [0, 0, 0],
    };
    if v < oldest {
        return Err(format!("{name} {version} is too old: dredgr syncs {name} {synced}"));
    }
    Ok(())
}

/// How long one request to an app may take beyond dredgr's search deadline: the app tests an
/// entry it is sent by searching dredgr, which may take up to the deadline.
const SLACK: Duration = Duration::from_secs(30);

/// What a sync did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// The app's version, as its answers say (empty when nothing was asked of it).
    pub version: String,
    /// The indexers whose entries were added, updated or deleted, by id, in that order.
    pub added: Vec<u32>,
    pub updated: Vec<u32>,
    pub deleted: Vec<u32>,
    /// What did not stop the sync but should be known: indexers left out, entries saved though
    /// the app's own test of them failed.
    pub warnings: Vec<Note>,
    /// Writes that failed; the next sync tries them again.
    pub problems: Vec<Note>,
}

/// A warning or problem of a sync: the indexer it concerns, if one, and what happened (a
/// sentence that does not name the indexer: [`Note::line`] does).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub indexer: Option<u32>,
    pub text: String,
}

impl Note {
    fn of(indexer: u64, text: String) -> Note {
        Note { indexer: Some(indexer_id(indexer)), text }
    }

    fn app(text: impl Into<String>) -> Note {
        Note { indexer: None, text: text.into() }
    }

    /// The note as one line of the log.
    pub fn line(&self) -> String {
        match self.indexer {
            Some(ix) => format!("indexer {ix}: {}", self.text),
            None => self.text.clone(),
        }
    }
}

/// Why a sync or a test could not run.
#[derive(Debug, PartialEq)]
pub enum Failed {
    /// No app has this id.
    NoApp,
    /// The store has stopped or refused the work.
    Store(String),
    /// The app could not be reached, or did not answer as one of the apps does.
    App(String),
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failed::NoApp => f.write_str("no such app"),
            Failed::Store(e) => write!(f, "the store: {e}"),
            Failed::App(e) => f.write_str(e),
        }
    }
}

/// An app's answer.
struct Answer {
    status: u16,
    version: Option<String>,
    body: Value,
}

impl Answer {
    fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// Why the app refused: its validation failures, its message, or the status alone.
    fn refusal(&self, what: &str) -> String {
        let reasons: Vec<&str> = match &self.body {
            Value::Array(failures) => failures.iter().filter_map(|f| f.get("errorMessage").and_then(Value::as_str)).collect(),
            Value::Object(o) => o.get("message").and_then(Value::as_str).into_iter().collect(),
            _ => Vec::new(),
        };
        if reasons.is_empty() { format!("{what}: the app answered {}", self.status) } else { format!("{what}: the app answered {}: {}", self.status, reasons.join(" ")) }
    }
}

/// One app as dredgr reaches it.
struct Client<'a> {
    state: &'a State,
    app: &'a stored::App,
    limit: Duration,
}

impl<'a> Client<'a> {
    fn new(state: &'a State, app: &'a stored::App) -> Client<'a> {
        Client { state, app, limit: state.deadline.get() + SLACK }
    }

    /// The app's API root (`AppKind::api`).
    fn api(&self) -> &'static str {
        self.app.kind.api()
    }

    /// `method` on `{base}{api}{path}`, with `body` as JSON. A transport failure, or a 401
    /// (the app's key is wrong), is an error; any other answer is the app's.
    async fn ask(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Answer, String> {
        let api = self.api();
        let url = format!("{}{api}{path}", self.app.base_url);
        let json = body.map(|b| serde_json::to_vec(b).expect("a JSON value serializes"));
        let headers = [("X-Api-Key", self.app.api_key.as_str()), ("Accept", "application/json")];
        let what = format!("{method} {api}{}", path.split('?').next().unwrap_or(path));
        let r = self.state.system.apps.call(method, &url, &headers, json.as_deref(), self.limit).await.map_err(|e| format!("{what}: {e}"))?;
        if r.status == 401 {
            return Err(format!("{what}: the app refused dredgr's key for it (401): give the app's API key (the app's Settings, General)"));
        }
        let version = r.header("X-Application-Version").map(str::to_string);
        Ok(Answer { status: r.status, version, body: serde_json::from_slice(&r.body).unwrap_or(Value::Null) })
    }

    /// The app's version and indexer schema (`GET /indexer/schema`).
    async fn schema(&self) -> Result<(String, Vec<Value>), String> {
        let a = self.ask("GET", "/indexer/schema", None).await?;
        let name = self.app.kind.name();
        let Some(version) = a.version.clone() else {
            return Err(format!("{} answers without saying its version (no X-Application-Version header): is it a {name}?", self.app.base_url));
        };
        supported(self.app.kind, &version)?;
        match a.body {
            Value::Array(schema) if a.ok() => Ok((version, schema)),
            _ => Err(a.refusal(&format!("GET {}/indexer/schema", self.api()))),
        }
    }

    /// Send an entry (POST or PUT); when the app refuses it because its own test of the entry
    /// failed, again with `forceSave=true`. The answer, and the app's reason when it was forced.
    async fn save(&self, method: &str, path: &str, entry: &Value) -> Result<(Answer, Option<String>), String> {
        let what = format!("{method} {}{path}", self.api());
        let a = self.ask(method, path, Some(entry)).await?;
        if a.ok() {
            return Ok((a, None));
        }
        if a.status != 400 || !a.body.is_array() {
            return Err(a.refusal(&what));
        }
        let why = a.refusal(&what);
        let forced = self.ask(method, &format!("{path}?forceSave=true"), Some(entry)).await?;
        if forced.ok() { Ok((forced, Some(why))) } else { Err(forced.refusal(&what)) }
    }
}

/// The app as the planner sees it.
fn planned(state: &State, app: &stored::App) -> App {
    App {
        kind: app.kind,
        level: app.level,
        dredgr_url: app.dredgr_url.clone(),
        api_key: state.api_key.clone(),
        sync_categories: app.sync_categories.clone(),
        anime_categories: app.anime_categories.clone(),
        anime_standard_format_search: app.anime_standard_format_search,
        reject_blocklisted: app.reject_blocklisted,
        tags: app.tags.iter().map(|&t| u64::from(t)).collect(),
    }
}

/// `work` done on the store.
async fn read<T: Send + 'static>(state: &State, work: impl FnOnce(&mut rusqlite::Connection) -> rusqlite::Result<T> + Send + 'static) -> Result<T, Failed> {
    let store = match &state.system.store {
        Some(s) if s.running() => s.clone(),
        _ => return Err(Failed::Store("it has stopped".into())),
    };
    store.call(work).await.map_err(|e| Failed::Store(e.to_string()))
}

/// Test the app: its version, and whether it reaches dredgr (the app's own test of an entry at
/// dredgr's test indexer). The app's version when it works.
pub async fn test(state: &State, app: &stored::App) -> Result<String, String> {
    let c = Client::new(state, app);
    let (version, schema) = c.schema().await?;
    let entry = test_entry(&planned(state, app), &schema).ok_or("the app's indexer schema has no Newznab entry")?;
    let a = c.ask("POST", "/indexer/test", Some(&entry)).await?;
    if a.ok() { Ok(version) } else { Err(a.refusal("the app's test of dredgr")) }
}

/// Test the stored app `id`; its outcome recorded in the app's health.
pub async fn test_stored(state: &Arc<State>, id: u32) -> Result<Result<String, String>, Failed> {
    let app = read(state, move |c| stored::app(c, id)).await?.ok_or(Failed::NoApp)?;
    let outcome = test(state, &app).await;
    tested(state, id, &outcome);
    Ok(outcome)
}

/// Test every app at once (`POST /apptests`): each app and its test's outcome, in id order;
/// each recorded in the app's health.
pub async fn test_all(state: &Arc<State>) -> Result<Vec<(stored::App, Result<String, String>)>, Failed> {
    let apps = read(state, |c| stored::apps(c)).await?;
    let outcomes = join_all(apps.iter().map(|a| test(state, a)).collect()).await;
    for (a, o) in apps.iter().zip(&outcomes) {
        tested(state, a.id, o);
    }
    Ok(apps.into_iter().zip(outcomes).collect())
}

/// Test every app that syncs (not disabled), once at start (G-2, D-452): their health is known
/// from the start, not empty until their first sync up to 6 hours later. Run beside the service
/// (never delays it); each outcome recorded as a test's (`POST /apps/{id}/test`), so in the first
/// 15 minutes a failure puts no back-off, and logged when it fails.
pub async fn test_at_start(state: &Arc<State>) {
    let Ok(apps) = read(state, |c| stored::apps(c)).await else { return };
    let apps: Vec<stored::App> = apps.into_iter().filter(|a| a.level != super::Level::Disabled).collect();
    let outcomes = join_all(apps.iter().map(|a| test(state, a)).collect()).await;
    for (a, o) in apps.iter().zip(&outcomes) {
        if let Err(why) = o {
            crate::log!(Warn, "app {} ({}) failed its test at start: {why}", a.id, a.name);
        }
        tested(state, a.id, o);
    }
}

/// Await every future, polled together on this task; their outputs in order (one task and no
/// `futures` dependency for the few apps a test all asks).
async fn join_all<F: Future>(futures: Vec<F>) -> Vec<F::Output> {
    let mut futures: Vec<Pin<Box<F>>> = futures.into_iter().map(Box::pin).collect();
    let mut out: Vec<Option<F::Output>> = futures.iter().map(|_| None).collect();
    std::future::poll_fn(|cx| {
        let mut waiting = false;
        for (f, o) in futures.iter_mut().zip(out.iter_mut()) {
            if o.is_none() {
                match f.as_mut().poll(cx) {
                    Poll::Ready(v) => *o = Some(v),
                    Poll::Pending => waiting = true,
                }
            }
        }
        if waiting { Poll::Pending } else { Poll::Ready(()) }
    })
    .await;
    out.into_iter().map(|o| o.expect("every future is ready")).collect()
}

/// The apps' health (`System::app_status`).
pub fn health(state: &State) -> std::sync::MutexGuard<'_, super::status::Apps> {
    // Nothing panics while holding it; a poisoned status is still a status.
    state.system.app_status.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Record a test's outcome; a sync the app missed in back-off runs when its test passes.
fn tested(state: &Arc<State>, id: u32, outcome: &Result<String, String>) {
    let now = unix_now();
    match outcome {
        Ok(_) => {
            let owed = health(state).worked(id, now, false);
            if owed {
                soon(state, Which::App(id));
            }
        }
        Err(why) => health(state).failed(id, now, why.clone(), crate::indexer::in_grace(now)),
    }
    state.system.events().changed(&[crate::events::List::Apps, crate::events::List::Health]);
}

/// dredgr's indexers as the planner needs them, by id; those whose categories cannot be known
/// now are left out and named in `left_out`. `ask`: a Generic site whose caps were not read yet
/// is asked for them (a sync); else its categories are not known now ([`targets`]).
async fn indexers(state: &State, profiles: &[stored::SyncProfile], left_out: &mut Vec<(u32, String)>, ask: bool) -> Vec<super::Indexer> {
    // By id (ids sorted rather than the indexers: one sort of `u32`s the crate has already).
    let all: Vec<Arc<crate::indexer::Indexer>> = state.config.with(|c| {
        let mut ids: Vec<u32> = c.indexers.keys().copied().collect();
        ids.sort_unstable();
        ids.iter().filter_map(|id| c.indexers.get(id).cloned()).collect()
    });
    let mut out = Vec::with_capacity(all.len());
    for ix in all {
        let o = &ix.cfg.options;
        let categories = if o.enable {
            // A Generic site's caps are fetched here when no search has fetched them yet; a site
            // in back-off is not asked.
            let ready = if ask {
                ix.ready_for(state, Instant::now() + state.deadline.get(), true).await.map_err(|f| f.message)
            } else if ix.is_generic() {
                ix.ready_now().ok_or_else(|| "the site's caps have not been read since dredgr started".to_string())
            } else {
                ix.ready().await
            };
            match ready.as_deref().map(|r| &r.engine) {
                Ok(engine) => Some(engine_categories(engine)),
                Err(why) => {
                    left_out.push((ix.id, ix.redact(why).into_owned()));
                    continue;
                }
            }
        } else {
            // A disabled indexer's site is never asked: a definition's categories are its own,
            // a Generic site's those of caps fetched before, else unknown (its entries keep
            // theirs, the planner switches their searches off).
            let ready = if ix.is_generic() { ix.ready_now() } else { ix.ready().await.ok() };
            ready.as_deref().map(|r| engine_categories(&r.engine))
        };
        let profile = profiles.iter().find(|p| p.id == ix.cfg.sync_profile).map_or_else(Profile::default, |p| p.profile);
        out.push(super::Indexer {
            id: u64::from(ix.id),
            name: ix.name.clone(),
            enabled: o.enable,
            protocol: if ix.is_usenet() { Protocol::Usenet } else { Protocol::Torrent },
            priority: i64::from(o.priority),
            categories,
            tags: ix.cfg.tags.iter().map(|&t| u64::from(t)).collect(),
            profile,
            minimum_seeders: o.minimum_seeders,
            seed_ratio: o.seed_ratio,
            seed_time: o.seed_time_minutes,
            pack_seed_time: o.pack_seed_time_minutes,
        });
    }
    out
}

/// Where a sync sends each indexer (G-1, D-451; `GET /sync/targets`, the Health check
/// `indexersNotSynced`).
pub struct Targets {
    /// Whether any app syncs (its level not `disabled`).
    pub syncing: bool,
    /// By indexer id, sorted: the apps whose sync gives it an entry that searches
    /// ([`App::sends`](super::App::sends)), sorted. No site is asked: an enabled indexer whose
    /// categories cannot be known now (a Generic site whose caps were not read since the
    /// start, a definition that does not compile) is left out while an app syncs.
    pub of: Vec<(u32, Vec<u32>)>,
}

/// [`Targets`] as they stand.
pub async fn targets(state: &State) -> Result<Targets, Failed> {
    let (apps, profiles) = read(state, |c| Ok((stored::apps(c)?, stored::profiles(c)?))).await?;
    let apps: Vec<(u32, App)> = apps.iter().filter(|a| a.level != super::Level::Disabled).map(|a| (a.id, planned(state, a))).collect();
    if apps.is_empty() {
        let mut ids: Vec<u32> = state.config.with(|c| c.indexers.keys().copied().collect());
        ids.sort_unstable();
        return Ok(Targets { syncing: false, of: ids.into_iter().map(|id| (id, Vec::new())).collect() });
    }
    let indexers = indexers(state, &profiles, &mut Vec::new(), false).await;
    let of = indexers.iter().map(|ix| (indexer_id(ix.id), apps.iter().filter(|(_, a)| a.sends(ix)).map(|(id, _)| *id).collect())).collect();
    Ok(Targets { syncing: true, of })
}

/// The standard categories an indexer's engine searches.
fn engine_categories(engine: &Engine) -> Vec<u32> {
    match engine {
        Engine::Definition { def, .. } => caps_categories(&def.categories),
        Engine::Torznab(site) => caps_categories(&site.caps.map),
        Engine::Native(native) => caps_categories(&native.caps().map),
    }
}

fn indexer_id(id: u64) -> u32 {
    u32::try_from(id).expect("the planner's indexer ids are dredgr's")
}

/// Sync the stored app `id`: one sync at a time (`System::sync`).
pub async fn sync(state: &State, id: u32) -> Result<Report, Failed> {
    let outcome = sync_now(state, id).await;
    crate::native::events::synced(&state.system.events(), id, &outcome);
    outcome
}

/// [`sync`], unannounced.
async fn sync_now(state: &State, id: u32) -> Result<Report, Failed> {
    let _one = state.system.sync.lock().await;
    let (app, profiles, known) = read(state, move |c| Ok((stored::app(c, id)?, stored::profiles(c)?, stored::entries(c, id)?))).await?;
    let app = app.ok_or(Failed::NoApp)?;
    let mut report = Report::default();
    if app.level == super::Level::Disabled {
        report.warnings.push(Note::app("The app's sync level is disabled: nothing was asked of it or written."));
        return Ok(report);
    }
    let now = unix_now();
    health(state).syncing(id, now);
    let outcome = exchange(state, &app, &profiles, known, report).await;
    match &outcome {
        Ok(_) => {
            health(state).worked(id, unix_now(), true);
        }
        Err(Failed::App(why)) => {
            let now = unix_now();
            health(state).failed(id, now, why.clone(), crate::indexer::in_grace(now));
        }
        Err(_) => {}
    }
    outcome
}

/// What a sync asks of the app and writes into it.
async fn exchange(state: &State, app: &stored::App, profiles: &[stored::SyncProfile], known: Vec<Entry>, mut report: Report) -> Result<Report, Failed> {
    let id = app.id;
    // The app first: one that cannot be synced fails before any site is asked for its caps.
    let c = Client::new(state, app);
    let (version, schema) = c.schema().await.map_err(Failed::App)?;
    report.version = version;
    let mut left_out = Vec::new();
    let indexers = indexers(state, profiles, &mut left_out, true).await;
    let list = c.ask("GET", "/indexer", None).await.map_err(Failed::App)?;
    let listed = format!("GET {}/indexer", c.api());
    let Value::Array(actual) = &list.body else {
        return Err(Failed::App(list.refusal(&listed)));
    };
    if !list.ok() {
        return Err(Failed::App(list.refusal(&listed)));
    }
    let digest = key_digest(&state.api_key);
    let pairs: Vec<(u64, u64)> = known.iter().map(|e| (e.entry, u64::from(e.indexer))).collect();
    let ids: Vec<u64> = actual.iter().filter_map(|e| e.get("id").and_then(Value::as_u64)).collect();
    let stale: Vec<u64> = ids.iter().copied().filter(|id| !known.iter().any(|k| k.entry == *id && k.key == digest)).collect();
    let mut plan = plan_keyed(&planned(state, app), &indexers, actual, &schema, &pairs, &stale);
    for (ix, why) in &left_out {
        report.warnings.push(Note::of(u64::from(*ix), format!("Left out (its entries in the app stay as they are): its categories cannot be known now: {why}")));
    }
    plan.ops.retain(|op| {
        let ix = match op {
            Op::Add { indexer, .. } | Op::Update { indexer, .. } | Op::Delete { indexer, .. } => indexer_id(*indexer),
        };
        !left_out.iter().any(|(l, _)| *l == ix)
    });
    report.problems.extend(plan.problems.into_iter().map(|(ix, text)| Note::of(ix, text)));
    // What dredgr knows afterwards: the entries still in the app, and what this sync wrote.
    let mut after: Vec<Entry> = known.into_iter().filter(|k| ids.contains(&k.entry)).collect();
    for op in plan.ops {
        match op {
            Op::Add { indexer, entry } => match c.save("POST", "/indexer", &entry).await {
                Ok((a, forced)) => match a.body.get("id").and_then(Value::as_u64).filter(|&id| id > 0) {
                    Some(made) => {
                        after.retain(|e| e.entry != made);
                        after.push(Entry { entry: made, indexer: indexer_id(indexer), key: digest });
                        report.added.push(indexer_id(indexer));
                        if let Some(why) = forced {
                            report.warnings.push(Note::of(indexer, format!("Added though the app's own test of it failed ({why}).")));
                        }
                    }
                    None => report.problems.push(Note::of(indexer, "The app answered the add without the entry's id.".into())),
                },
                Err(e) => report.problems.push(Note::of(indexer, format!("Not added: {e}"))),
            },
            Op::Update { indexer, id, entry } => match c.save("PUT", &format!("/indexer/{id}"), &entry).await {
                Ok((_, forced)) => {
                    after.retain(|e| e.entry != id);
                    after.push(Entry { entry: id, indexer: indexer_id(indexer), key: digest });
                    report.updated.push(indexer_id(indexer));
                    if let Some(why) = forced {
                        report.warnings.push(Note::of(indexer, format!("Updated though the app's own test of it failed ({why}).")));
                    }
                }
                Err(e) => report.problems.push(Note::of(indexer, format!("Not updated: {e}"))),
            },
            Op::Delete { indexer, id } => match c.ask("DELETE", &format!("/indexer/{id}"), None).await {
                // Gone already: what was asked.
                Ok(a) if a.ok() || a.status == 404 => {
                    after.retain(|e| e.entry != id);
                    report.deleted.push(indexer_id(indexer));
                }
                Ok(a) => report.problems.push(Note::of(indexer, a.refusal("Not deleted"))),
                Err(e) => report.problems.push(Note::of(indexer, format!("Not deleted: {e}"))),
            },
        }
    }
    match read(state, move |c| stored::set_entries(c, id, &after)).await {
        Ok(_) => {}
        Err(e) => report.problems.push(Note::app(format!("What was written could not be recorded ({e}): the next sync writes those entries again."))),
    }
    Ok(report)
}

/// Log what a sync of app `id` did (`how`: what started it).
pub fn log(id: u32, how: &str, r: &Report) {
    crate::log!(Info, "app {id} synced {how}: {} added, {} updated, {} deleted, {} warning(s), {} problem(s)", r.added.len(), r.updated.len(), r.deleted.len(), r.warnings.len(), r.problems.len());
    for note in r.warnings.iter().chain(&r.problems) {
        crate::log!(Warn, "app {id}: {}", note.line());
    }
}

/// The automatic syncs still to run (`System::syncs`).
#[derive(Debug, Default)]
pub struct Queue {
    /// Every app not disabled.
    all: bool,
    /// The apps whose schedule or missed sync is due ([`tick`]).
    due: bool,
    /// These apps, in the order asked.
    apps: Vec<u32>,
    /// Whether the task that runs the queue is running.
    running: bool,
}

/// Which apps a change concerns.
#[derive(Clone, Copy, Debug)]
pub enum Which {
    All,
    App(u32),
    /// Those whose schedule or missed sync is due ([`tick`]).
    Due,
}

fn queue(state: &State) -> std::sync::MutexGuard<'_, Queue> {
    // Nothing panics while holding it; a poisoned queue is still a queue.
    state.system.syncs.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Queue a sync of `which` after a change, and start the task that runs the queue unless it
/// runs. Without a store there are no apps.
pub fn soon(state: &Arc<State>, which: Which) {
    if state.system.store.is_none() {
        return;
    }
    let mut q = queue(state);
    match which {
        Which::All => q.all = true,
        Which::Due => q.due = true,
        Which::App(id) if !q.apps.contains(&id) => q.apps.push(id),
        Which::App(_) => {}
    }
    if !q.running {
        q.running = true;
        drop(q);
        tokio::spawn(drain(Arc::clone(state)));
    }
}

/// Whether syncs asked for by [`soon`] are queued or running.
pub fn pending(state: &State) -> bool {
    queue(state).running
}

/// Marks the queue's task stopped if it ends by a panic (else nothing would run it again).
struct Running {
    state: Arc<State>,
    ended: bool,
}

impl Drop for Running {
    fn drop(&mut self) {
        if !self.ended {
            queue(&self.state).running = false;
        }
    }
}

/// Run the queue until it is empty.
async fn drain(state: Arc<State>) {
    let mut guard = Running { state: Arc::clone(&state), ended: false };
    let state = &state;
    loop {
        let (all, due, mut ids) = {
            let mut q = queue(state);
            if !q.all && !q.due && q.apps.is_empty() {
                // Marked stopped under the same lock that found it empty: a change queued after
                // this starts a new task.
                q.running = false;
                guard.ended = true;
                return;
            }
            (std::mem::take(&mut q.all), std::mem::take(&mut q.due), std::mem::take(&mut q.apps))
        };
        if all || due {
            match read(state, |c| stored::apps(c)).await {
                Ok(apps) => {
                    let enabled: Vec<u32> = apps.into_iter().filter(|a| a.level != super::Level::Disabled).map(|a| a.id).collect();
                    // Taken even when every app is synced anyway: their schedule counts from now.
                    let due = if due { health(state).due(unix_now(), &enabled) } else { Vec::new() };
                    if all {
                        ids = enabled;
                    } else {
                        for d in due {
                            if !ids.contains(&d) {
                                ids.push(d);
                            }
                        }
                    }
                }
                // The schedule's own reads stay quiet (tried again at the next sweep; a stopped
                // store is in the health checks).
                Err(_) if !all => continue,
                Err(e) => {
                    crate::log!(Error, "the apps not synced automatically: {e}");
                    continue;
                }
            }
        }
        for id in ids {
            if health(state).skip(id, unix_now()) {
                crate::log!(Warn, "app {id} not synced now: it is in back-off after failures; synced when that ends");
                continue;
            }
            match sync(state, id).await {
                Ok(r) => log(id, "automatically", &r),
                // Deleted meanwhile.
                Err(Failed::NoApp) => {}
                Err(e) => crate::log!(Warn, "app {id} not synced automatically: {e}"),
            }
        }
    }
}

/// The schedule (`main`'s sweep, every 15 s): when something may be due, the queue's task syncs
/// each app not disabled that is ([`super::status::Apps::due`]: 6 h after its last sync, or a
/// sync it missed in back-off once that ends).
pub fn tick(state: &Arc<State>) {
    if health(state).wants(unix_now()) {
        soon(state, Which::Due);
    }
}

/// Wait until the queue is empty and its task has ended.
#[cfg(test)]
pub async fn settled(state: &State) {
    let start = std::time::Instant::now();
    while pending(state) {
        assert!(start.elapsed() < Duration::from_secs(60), "the automatic syncs did not end");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[cfg(test)]
mod tests;
