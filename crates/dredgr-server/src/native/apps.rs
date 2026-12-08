//! Apps and sync profiles in dredgr's own API: `/apps` (the Sonarr, Radarr,
//! Lidarr and Whisparr instances dredgr keeps in step with its indexers) and `/syncprofiles` (which of an app's
//! searches an indexer serves; an indexer names its profile, `syncProfileId`). They live in the
//! store alone (`store::apps`): the request path does not read them. The sync that writes the
//! indexers into the apps is `crate::sync`.
//!
//! The values and their defaults are Prowlarr's (its app schema and its "Standard" profile,
//! recorded in `verify/golden/<prowlarr>/sync/sync.json` and `syncmore.json`); the names are
//! dredgr's API's.

use hyper::StatusCode;

use super::{Call, NoContent, Problem, ProblemType};
use crate::openapi::{DateTime, api_enum, api_input, api_object};
use crate::store::apps::{self as stored, Error};
use crate::sync::{self, Profile};

api_enum! {
    /// Which app it is.
    pub enum AppKind {
        Sonarr = "sonarr",
        Radarr = "radarr",
        Lidarr = "lidarr",
        Whisparr = "whisparr",
    }
}

api_enum! {
    /// How far dredgr keeps the app's indexers in step with its own.
    pub enum SyncLevel {
        /// dredgr writes nothing into the app.
        Disabled = "disabled",
        /// dredgr adds the indexers the app should have and removes those it should not, but
        /// leaves the entries it holds as the app has them.
        AddOnly = "addOnly",
        /// dredgr also writes its values into the entries it holds when they differ.
        FullSync = "fullSync",
    }
}

api_object! {
    /// An app dredgr keeps in step with its indexers: each indexer the app should use is an
    /// indexer entry in the app that searches through dredgr.
    pub struct App {
        /// The app's id, given by dredgr and never given again.
        pub id: u32,
        pub name: String,
        pub kind: AppKind,
        pub sync_level: SyncLevel,
        /// The app's address, as dredgr reaches it. The app's API key is never shown.
        pub base_url: String,
        /// dredgr's address as the app reaches it, without a trailing `/`: the app's entries
        /// search `{dredgrUrl}/{indexer id}/api`.
        pub dredgr_url: String,
        /// The categories the app takes: an indexer that has none of them (and, for Sonarr, none
        /// of the anime ones) is not given to the app.
        pub sync_categories: Vec<u32>,
        /// Sonarr's anime categories; null for the other apps.
        pub anime_sync_categories: Option<Vec<u32>>,
        /// Sonarr's "anime standard format search" for the entries; null for the other apps.
        pub anime_standard_format_search: Option<bool>,
        /// The entries' "reject blocklisted torrent hashes while grabbing" (torrent indexers;
        /// Whisparr's entries have no such setting).
        pub reject_blocklisted_torrent_hashes: bool,
        /// The tags it holds, by id (`/tags`): with tags, the app gets only the indexers that
        /// share one of them; without, every indexer.
        pub tags: Vec<u32>,
        pub status: AppStatus,
    }
}

api_object! {
    /// How the app is doing since dredgr started: its back-off, its last failure and its
    /// schedule. A sync or test that fails puts the app in back-off (60 s, then 5 min, 15 min,
    /// 30 min, 1 h, 3 h, 6 h, 12 h and 24 h for failures in a row; none in the first 15 minutes
    /// after dredgr starts); a sync or test that works ends it.
    pub struct AppStatus {
        /// Until when the automatic syncs (after changes, and the schedule) leave the app
        /// alone; the syncs they skip are made up for when it ends, or at once when a test of
        /// the app passes. A sync or test asked through the API is always sent. Null when the
        /// app is not in back-off.
        pub disabled_until: Option<DateTime>,
        /// The first failure since the app last worked: when it started failing; null while it
        /// works.
        pub failing_since: Option<DateTime>,
        /// When a sync or test of the app last failed, kept after it works again; null when none
        /// has failed since dredgr started.
        pub last_failure: Option<DateTime>,
        /// Why it last failed; null with `lastFailure`.
        pub last_failure_reason: Option<String>,
        /// When dredgr last synced the app (or tried to); null when it has not since it started.
        pub last_sync: Option<DateTime>,
        /// When the schedule syncs the app next, whole (6 hours after its last sync, or after
        /// dredgr started); null while its sync level is `disabled`.
        pub next_sync: Option<DateTime>,
        /// When a sync or test of the app last came to an outcome (the test of a save that
        /// tested it too), passing or failing; null when none has since dredgr started or the
        /// app was last changed.
        pub last_check: Option<DateTime>,
        /// Whether that sync or test worked; null with `lastCheck`.
        pub last_check_ok: Option<bool>,
    }
}

api_object! {
    /// One app's test, in a test of every app.
    pub struct AppTested {
        /// The app's id.
        pub id: u32,
        pub name: String,
        /// Whether the app works with dredgr.
        pub ok: bool,
        /// The app's version, as it says it; null when it could not be asked.
        pub version: Option<String>,
        /// Why the app does not work with dredgr, when it does not; null when it does.
        pub reason: Option<String>,
    }
}

api_input! {
    /// An app as it should be: a new one, or every value of one to change (what is left out
    /// takes its default), except the API key, which is kept unless given.
    pub struct AppInput {
        /// What to call it; no other app may have the same name (letter case aside).
        pub name: String,
        /// Which app it is; an app's kind cannot change.
        pub kind: AppKind,
        /// Left out: `fullSync`.
        pub sync_level: Option<SyncLevel>,
        /// The app's address (`http://` or `https://`, its URL base included). Left out: where
        /// the app listens by default (`http://localhost:8989` for Sonarr, `:7878` for Radarr,
        /// `:8686` for Lidarr, `:6969` for Whisparr).
        pub base_url: Option<String>,
        /// The app's API key (the app's Settings, General). Required for a new app; left out or
        /// null keeps the one the app has.
        pub api_key: Option<String>,
        /// dredgr's address as the app reaches it. Left out: `http://localhost:{port}{url base}`
        /// of the address and URL base dredgr runs with.
        pub dredgr_url: Option<String>,
        /// Left out: the app's usual ones (Sonarr: 5000, 5010, 5020, 5030, 5040, 5045, 5050,
        /// 5090; Radarr: 2000 to 2090; Lidarr: 3000, 3010, 3030, 3040, 3050, 3060; Whisparr:
        /// 6000 to 6090 but 6060).
        pub sync_categories: Option<Vec<u32>>,
        /// Sonarr only; left out: 5070.
        pub anime_sync_categories: Option<Vec<u32>>,
        /// Sonarr only; left out: true.
        pub anime_standard_format_search: Option<bool>,
        /// Left out: false. Whisparr's entries have no such setting: kept, but not written.
        pub reject_blocklisted_torrent_hashes: Option<bool>,
        /// Tag ids (`/tags`); each must exist. Left out for none.
        pub tags: Option<Vec<u32>>,
    }
}

api_object! {
    /// A sync profile: which of the apps' searches the indexers holding it serve, written into
    /// their entries in the apps.
    pub struct SyncProfile {
        /// The profile's id; 1 is the default, which an indexer has unless it names another and
        /// which is never deleted.
        pub id: u32,
        pub name: String,
        /// Whether the apps use the indexers for their RSS sync.
        pub enable_rss: bool,
        /// Whether the apps search the indexers on their own (missing and upgrades).
        pub enable_automatic_search: bool,
        /// Whether the apps search the indexers when the user asks.
        pub enable_interactive_search: bool,
        /// The fewest seeders a torrent release needs for the apps to take it, unless the indexer
        /// sets its own.
        pub minimum_seeders: u32,
        /// The indexers that hold it, by id.
        pub indexer_ids: Vec<u32>,
    }
}

api_input! {
    /// A sync profile to add or change; what is left out takes its default.
    pub struct SyncProfileInput {
        /// What to call it; no other profile may have the same name (letter case aside).
        pub name: String,
        /// Left out: true.
        pub enable_rss: Option<bool>,
        /// Left out: true.
        pub enable_automatic_search: Option<bool>,
        /// Left out: true.
        pub enable_interactive_search: Option<bool>,
        /// Left out: 1.
        pub minimum_seeders: Option<u32>,
    }
}

api_object! {
    /// What a test of an app found: whether it answers as the app it is said to be, at a
    /// version dredgr syncs (Sonarr 3.0.5 and later, Radarr 3.1.1 and later but 4.0.0 to
    /// 4.0.3, Lidarr 1.0.2 and later, any Whisparr), takes its API key, and reaches dredgr (the app's own test of an indexer entry at dredgr's test
    /// feed, `{dredgrUrl}/0/api`).
    pub struct AppTest {
        /// Whether the app works with dredgr.
        pub ok: bool,
        /// The app's version, as it says it; null when it could not be asked.
        pub version: Option<String>,
        /// Why the app does not work with dredgr, when it does not; null when it does.
        pub reason: Option<String>,
    }
}

api_object! {
    /// What a sync wrote into the app.
    pub struct SyncReport {
        /// The app's version, as it says it; empty when nothing was asked of it (sync level
        /// disabled).
        pub version: String,
        /// The indexers whose entries were added to the app, by id.
        pub added_indexer_ids: Vec<u32>,
        /// The indexers whose entries in the app were written again (their values, or dredgr's
        /// key alone at `addOnly`), by id.
        pub updated_indexer_ids: Vec<u32>,
        /// The indexers whose entries were deleted from the app, by id.
        pub deleted_indexer_ids: Vec<u32>,
        /// What did not stop the sync but should be known: indexers left out because their
        /// categories cannot be known now (their entries stay as they are), entries the app
        /// saved though its own test of them failed.
        pub warnings: Vec<SyncNote>,
        /// Writes that failed; the next sync tries them again.
        pub problems: Vec<SyncNote>,
    }
}

api_object! {
    /// A warning or problem of a sync.
    pub struct SyncNote {
        /// The indexer it concerns, by id; null when it concerns the app or the sync as a whole.
        pub indexer_id: Option<u32>,
        /// What happened, as a sentence that does not name the indexer.
        pub text: String,
    }
}

impl From<sync::run::Report> for SyncReport {
    fn from(r: sync::run::Report) -> SyncReport {
        let notes =
            |n: Vec<sync::run::Note>| n.into_iter().map(|n| SyncNote { indexer_id: n.indexer, text: n.text }).collect();
        SyncReport {
            version: r.version,
            added_indexer_ids: r.added,
            updated_indexer_ids: r.updated,
            deleted_indexer_ids: r.deleted,
            warnings: notes(r.warnings),
            problems: notes(r.problems),
        }
    }
}

fn kind_of(k: sync::AppKind) -> AppKind {
    match k {
        sync::AppKind::Sonarr => AppKind::Sonarr,
        sync::AppKind::Radarr => AppKind::Radarr,
        sync::AppKind::Lidarr => AppKind::Lidarr,
        sync::AppKind::Whisparr => AppKind::Whisparr,
    }
}

fn status_of(s: &sync::status::Apps, id: u32, disabled: bool, now: i64) -> AppStatus {
    use super::indexers::at;
    let st = s.get(id);
    let (last_failure, last_failure_reason) =
        st.last_failure.clone().map_or((None, None), |(t, why)| (Some(at(t)), Some(why)));
    AppStatus {
        disabled_until: st.disabled_until(now).map(at),
        failing_since: st.failing_since.map(at),
        last_failure,
        last_failure_reason,
        last_sync: st.last_sync.map(at),
        next_sync: (!disabled).then(|| at(s.next_sync(id))),
        last_check: st.last_check.map(|c| at(c.0)),
        last_check_ok: st.last_check.map(|c| c.1),
    }
}

fn app_of(a: stored::App, health: &sync::status::Apps, now: i64) -> App {
    let sonarr = a.kind == sync::AppKind::Sonarr;
    let status = status_of(health, a.id, a.level == sync::Level::Disabled, now);
    App {
        id: a.id,
        name: a.name,
        kind: kind_of(a.kind),
        sync_level: match a.level {
            sync::Level::Disabled => SyncLevel::Disabled,
            sync::Level::AddOnly => SyncLevel::AddOnly,
            sync::Level::Full => SyncLevel::FullSync,
        },
        base_url: a.base_url,
        dredgr_url: a.dredgr_url,
        sync_categories: a.sync_categories,
        anime_sync_categories: sonarr.then_some(a.anime_categories),
        anime_standard_format_search: sonarr.then_some(a.anime_standard_format_search),
        reject_blocklisted_torrent_hashes: a.reject_blocklisted,
        tags: a.tags,
        status,
    }
}

fn profile_of(p: stored::SyncProfile) -> SyncProfile {
    let f = p.profile;
    SyncProfile {
        id: p.id,
        name: p.name,
        enable_rss: f.rss,
        enable_automatic_search: f.automatic,
        enable_interactive_search: f.interactive,
        minimum_seeders: f.minimum_seeders,
        indexer_ids: p.indexers,
    }
}

fn bad(detail: impl Into<String>) -> Problem {
    Problem::new(StatusCode::BAD_REQUEST, detail)
}

fn name_of(given: &str, what: &str) -> Result<String, Problem> {
    let name = given.trim();
    if name.is_empty() || name.chars().any(char::is_control) {
        return Err(bad(format!("name: give the {what} a name, without control characters.")));
    }
    Ok(name.to_string())
}

/// `url` checked as an address (`base_url_problem`), without its trailing `/`s.
fn address(field: &str, url: &str) -> Result<String, Problem> {
    match super::indexers::base_url_problem(url) {
        Some(why) => Err(bad(format!("{field}: {url:?} {why}."))),
        None => Ok(url.trim_end_matches('/').to_string()),
    }
}

/// Sorted, each once.
fn set_of(mut v: Vec<u32>) -> Vec<u32> {
    v.sort_unstable();
    v.dedup();
    v
}

/// The app `input` describes, checked; `current` is the app it changes (None for a new one);
/// `default_dredgr_url` gives dredgr's address when the input leaves it out. The importer
/// (`crate::import::plan`) checks Prowlarr's apps with it too.
#[inline(never)]
pub(crate) fn configure(
    input: AppInput,
    current: Option<&stored::App>,
    default_dredgr_url: &dyn Fn() -> String,
) -> Result<stored::App, Problem> {
    let name = name_of(&input.name, "app")?;
    let kind = match input.kind {
        AppKind::Sonarr => sync::AppKind::Sonarr,
        AppKind::Radarr => sync::AppKind::Radarr,
        AppKind::Lidarr => sync::AppKind::Lidarr,
        AppKind::Whisparr => sync::AppKind::Whisparr,
    };
    if let Some(c) = current
        && c.kind != kind
    {
        return Err(bad(format!(
            "kind: an app's kind cannot change (this one is {}); add a new app and delete this one.",
            c.kind.word()
        )));
    }
    let (default_url, default_sync, default_anime) = kind.defaults();
    let sonarr = kind == sync::AppKind::Sonarr;
    if !sonarr && (input.anime_sync_categories.is_some() || input.anime_standard_format_search.is_some()) {
        return Err(bad("animeSyncCategories, animeStandardFormatSearch: only Sonarr takes them."));
    }
    let api_key = match input.api_key {
        Some(k) => k.trim().to_string(),
        None => current.map(|c| c.api_key.clone()).unwrap_or_default(),
    };
    if api_key.is_empty() || api_key.chars().any(char::is_control) {
        return Err(bad(
            "apiKey: give the app's API key (the app's Settings, General), without spaces or control characters around it.",
        ));
    }
    let dredgr_url = match &input.dredgr_url {
        Some(u) => address("dredgrUrl", u)?,
        None => default_dredgr_url(),
    };
    Ok(stored::App {
        id: current.map_or(0, |c| c.id),
        name,
        kind,
        level: match input.sync_level.unwrap_or(SyncLevel::FullSync) {
            SyncLevel::Disabled => sync::Level::Disabled,
            SyncLevel::AddOnly => sync::Level::AddOnly,
            SyncLevel::FullSync => sync::Level::Full,
        },
        base_url: address("baseUrl", input.base_url.as_deref().unwrap_or(default_url))?,
        api_key,
        dredgr_url,
        sync_categories: set_of(input.sync_categories.unwrap_or_else(|| default_sync.to_vec())),
        anime_categories: set_of(input.anime_sync_categories.unwrap_or_else(|| default_anime.to_vec())),
        anime_standard_format_search: sonarr && input.anime_standard_format_search.unwrap_or(true),
        reject_blocklisted: input.reject_blocklisted_torrent_hashes.unwrap_or(false),
        tags: set_of(input.tags.unwrap_or_default()),
    })
}

fn profile_from(input: SyncProfileInput, id: u32) -> Result<stored::SyncProfile, Problem> {
    let d = Profile::default();
    Ok(stored::SyncProfile {
        id,
        name: name_of(&input.name, "profile")?,
        profile: Profile {
            rss: input.enable_rss.unwrap_or(d.rss),
            automatic: input.enable_automatic_search.unwrap_or(d.automatic),
            interactive: input.enable_interactive_search.unwrap_or(d.interactive),
            minimum_seeders: input.minimum_seeders.unwrap_or(d.minimum_seeders),
        },
        indexers: Vec::new(),
    })
}

enum Op {
    Apps,
    App(u32),
    SaveApp(stored::App, bool),
    DeleteApp(u32),
    Profiles,
    Profile(u32),
    SaveProfile(stored::SyncProfile, bool),
    DeleteProfile(u32),
}

/// What the store gave: the apps or profiles found, made or changed (none when missing), or
/// whether a delete found its row.
enum Found {
    Apps(Vec<stored::App>),
    Profiles(Vec<stored::SyncProfile>),
    Deleted(bool),
}

/// Run `op` on the store's writer.
async fn run(call: &Call, op: Op) -> Result<Result<Found, Error>, Problem> {
    let store = match &call.state.system.store {
        Some(s) if s.running() => s.clone(),
        _ => {
            return Err(Problem::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "The store has stopped: apps and sync profiles can be neither read nor changed. dredgr's log says why; restart dredgr.",
            ));
        }
    };
    store
        .call(move |c| {
            let apps = |r: rusqlite::Result<Vec<stored::App>>| r.map(Found::Apps).map_err(Error::from);
            let profiles = |r: rusqlite::Result<Vec<stored::SyncProfile>>| r.map(Found::Profiles).map_err(Error::from);
            Ok(match op {
                Op::Apps => apps(stored::apps(c)),
                Op::App(id) => apps(stored::app(c, id).map(|a| a.into_iter().collect())),
                Op::SaveApp(a, false) => stored::add_app(c, &a).map(|a| Found::Apps(vec![a])),
                Op::SaveApp(a, true) => stored::update_app(c, &a).map(|a| Found::Apps(a.into_iter().collect())),
                Op::DeleteApp(id) => stored::delete_app(c, id).map(Found::Deleted).map_err(Error::from),
                Op::Profiles => profiles(stored::profiles(c)),
                Op::Profile(id) => profiles(stored::profile(c, id).map(|p| p.into_iter().collect())),
                Op::SaveProfile(p, false) => stored::add_profile(c, &p).map(|p| Found::Profiles(vec![p])),
                Op::SaveProfile(p, true) => {
                    stored::update_profile(c, &p).map(|p| Found::Profiles(p.into_iter().collect()))
                }
                Op::DeleteProfile(id) => stored::delete_profile(c, id).map(Found::Deleted),
            })
        })
        .await
        .map_err(failed)
}

fn failed(e: impl std::fmt::Display) -> Problem {
    crate::log!(Error, "apps or sync profiles in the store: {e}");
    Problem::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "The store refused the work; dredgr's log says why. Nothing was changed.",
    )
}

/// The id the path names; 404 when it cannot be one.
fn id_of(call: &Call, what: &str) -> Result<u32, Problem> {
    let raw = call.param("id");
    raw.parse::<u32>().ok().filter(|_| !raw.starts_with('+')).ok_or_else(|| missing(what, raw))
}

fn missing(what: &str, raw: impl std::fmt::Display) -> Problem {
    Problem::new(StatusCode::NOT_FOUND, format!("No {what} has the id {raw}."))
}

/// The store's answer as the API gives it; its refusals as 400 or 409 (`what` names the kind
/// of row in a taken name's detail).
fn answer(found: Result<Found, Error>, what: &str) -> Result<Found, Problem> {
    let ids = |ids: &[u32]| ids.iter().map(u32::to_string).collect::<Vec<_>>().join(", ");
    match found {
        Ok(f) => Ok(f),
        Err(Error::NameTaken(other)) => {
            Err(Problem::new(StatusCode::CONFLICT, format!("name: {what} {other} has this name.")))
        }
        Err(Error::UnknownTag(tag)) => Err(bad(format!("tags: no tag has the id {tag}; `/tags` lists them."))),
        Err(Error::InUse(held)) => Err(Problem::new(
            StatusCode::CONFLICT,
            format!("Indexer(s) {} hold this profile: give them another first.", ids(&held)),
        )),
        Err(Error::Default) => Err(Problem::new(
            StatusCode::CONFLICT,
            "The default profile (1) is never deleted: indexers that name no profile have it. Change it instead.",
        )),
        Err(e) => Err(failed(e)),
    }
}

async fn apps(call: &Call, op: Op, id: u32) -> Result<Vec<App>, Problem> {
    let missing_ok = matches!(op, Op::Apps);
    match answer(run(call, op).await?, "app")? {
        Found::Apps(a) if !a.is_empty() || missing_ok => {
            let health = sync::run::health(&call.state);
            let now = crate::indexer::unix_now();
            Ok(a.into_iter().map(|a| app_of(a, &health, now)).collect())
        }
        _ => Err(missing("app", id)),
    }
}

async fn profiles(call: &Call, op: Op, id: u32) -> Result<Vec<SyncProfile>, Problem> {
    let missing_ok = matches!(op, Op::Profiles);
    match answer(run(call, op).await?, "profile")? {
        Found::Profiles(p) if !p.is_empty() || missing_ok => Ok(p.into_iter().map(profile_of).collect()),
        _ => Err(missing("sync profile", id)),
    }
}

fn one<T>(mut v: Vec<T>) -> T {
    v.pop().expect("a route of one gives one")
}

pub(super) async fn list_apps(call: Call) -> Result<Vec<App>, Problem> {
    apps(&call, Op::Apps, 0).await
}

pub(super) async fn get_app(call: Call) -> Result<App, Problem> {
    let id = id_of(&call, "app")?;
    apps(&call, Op::App(id), id).await.map(one)
}

pub(super) async fn create_app(call: Call, input: AppInput) -> Result<App, Problem> {
    save_app(call, input, false).await
}

pub(super) async fn update_app(call: Call, input: AppInput) -> Result<App, Problem> {
    save_app(call, input, true).await
}

/// Add an app, or change the one the path names. Unless the app is disabled or the request says
/// `forceSave`, the app is tested first (as Prowlarr does), outside the edit lock: a test may
/// take as long as the app's own test of dredgr's feed. Saved only if the app it changes is
/// still as it was read (else 409); then synced in the background.
async fn save_app(call: Call, input: AppInput, change: bool) -> Result<App, Problem> {
    let force = call.flag("forceSave")?;
    let edit = call.state.system.edit.lock().await;
    let current = if change { Some(current_app(&call).await?) } else { None };
    let app = configure(input, current.as_ref(), &|| {
        format!("http://localhost:{}{}", call.state.system.listen.port(), call.state.url_base)
    })?;
    let mut passed_at = None;
    let edit = if force || app.level == sync::Level::Disabled {
        edit
    } else {
        drop(edit);
        let tested = sync::run::test(&call.state, &app).await;
        passed_at = tested.is_ok().then(crate::indexer::unix_now);
        if let Err(why) = tested {
            crate::log!(
                Warn,
                "app {} not {} through the API: its test failed: {why}",
                app.name,
                if change { "changed" } else { "added" }
            );
            return Err(Problem::typed(
                ProblemType::TestFailed,
                format!(
                    "The app's test failed, so it was not saved: {why}. Correct it, or send the request again with ?forceSave=true to save it as it is."
                ),
                why,
            ));
        }
        let edit = call.state.system.edit.lock().await;
        if change && Some(current_app(&call).await?) != current {
            return Err(Problem::new(
                StatusCode::CONFLICT,
                "The app was changed by another request while this one tested it: nothing was saved. Send the change again.",
            ));
        }
        edit
    };
    let id = app.id;
    let mut saved = apps(&call, Op::SaveApp(app, change), id).await.map(one)?;
    {
        let mut health = sync::run::health(&call.state);
        health.forget(saved.id);
        if let Some(t) = passed_at {
            health.worked(saved.id, t, false);
        }
        saved.status =
            status_of(&health, saved.id, saved.sync_level == SyncLevel::Disabled, crate::indexer::unix_now());
    }
    drop(edit);
    crate::log!(Info, "app {} ({}) {} through the API", saved.id, saved.name, if change { "changed" } else { "added" });
    if saved.sync_level != SyncLevel::Disabled {
        sync::run::soon(&call.state, sync::run::Which::App(saved.id));
    }
    Ok(saved)
}

/// The stored app the path names; 404 when there is none.
async fn current_app(call: &Call) -> Result<stored::App, Problem> {
    let id = id_of(call, "app")?;
    match answer(run(call, Op::App(id)).await?, "app")? {
        Found::Apps(mut a) if !a.is_empty() => Ok(a.remove(0)),
        _ => Err(missing("app", id)),
    }
}

pub(super) async fn delete_app(call: Call) -> Result<NoContent, Problem> {
    let id = id_of(&call, "app")?;
    match answer(run(&call, Op::DeleteApp(id)).await?, "app")? {
        Found::Deleted(true) => {
            sync::run::health(&call.state).forget(id);
            crate::log!(Info, "app {id} deleted through the API (its indexer entries stay in the app)");
            Ok(NoContent)
        }
        _ => Err(missing("app", id)),
    }
}

fn stopped() -> Problem {
    Problem::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "The store has stopped: apps and sync profiles can be neither read nor changed. dredgr's log says why; restart dredgr.",
    )
}

pub(super) async fn test_app(call: Call) -> Result<AppTest, Problem> {
    let id = id_of(&call, "app")?;
    let test = match sync::run::test_stored(&call.state, id).await {
        Ok(Ok(version)) => AppTest { ok: true, version: Some(version), reason: None },
        Ok(Err(why)) | Err(sync::run::Failed::App(why)) => AppTest { ok: false, version: None, reason: Some(why) },
        Err(sync::run::Failed::NoApp) => return Err(missing("app", id)),
        Err(sync::run::Failed::Store(e)) => {
            crate::log!(Error, "app {id} not tested: the store: {e}");
            return Err(stopped());
        }
    };
    crate::log!(Info, "app {id} tested through the API: {}", if test.ok { "works" } else { "does not work" });
    Ok(test)
}

pub(super) async fn test_apps(call: Call) -> Result<Vec<AppTested>, Problem> {
    let tested = match sync::run::test_all(&call.state).await {
        Ok(t) => t,
        Err(e) => {
            crate::log!(Error, "the apps not tested: {e}");
            return Err(stopped());
        }
    };
    let failing = tested.iter().filter(|(_, o)| o.is_err()).count();
    crate::log!(Info, "{} app(s) tested through the API, {failing} not working", tested.len());
    Ok(tested
        .into_iter()
        .map(|(a, o)| {
            let (ok, version, reason) = match o {
                Ok(v) => (true, Some(v), None),
                Err(why) => (false, None, Some(why)),
            };
            AppTested { id: a.id, name: a.name, ok, version, reason }
        })
        .collect())
}

pub(super) async fn sync_app(call: Call) -> Result<SyncReport, Problem> {
    let id = id_of(&call, "app")?;
    match sync::run::sync(&call.state, id).await {
        Ok(r) => {
            sync::run::log(id, "through the API", &r);
            Ok(SyncReport::from(r))
        }
        Err(sync::run::Failed::NoApp) => Err(missing("app", id)),
        Err(sync::run::Failed::Store(e)) => {
            crate::log!(Error, "app {id} not synced: the store: {e}");
            Err(stopped())
        }
        Err(sync::run::Failed::App(why)) => {
            crate::log!(Warn, "app {id} not synced: {why}");
            Err(Problem::new(
                StatusCode::BAD_GATEWAY,
                format!("The app could not be synced, nothing was written: {why}"),
            ))
        }
    }
}

/// Where a sync sends each indexer (`GET /sync/targets`): by indexer id, the apps.
pub struct SyncTargets(Vec<(u32, Vec<u32>)>);

impl serde::Serialize for SyncTargets {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut m = s.serialize_map(Some(self.0.len()))?;
        for (id, apps) in &self.0 {
            m.serialize_entry(id, apps)?;
        }
        m.end()
    }
}

impl crate::openapi::Schema for SyncTargets {
    fn schema(c: &mut crate::openapi::Components) -> serde_json::Value {
        let apps = <Vec<u32> as crate::openapi::Schema>::schema(c);
        c.component("SyncTargets", |_| {
            serde_json::json!({
                "type": "object",
                "description": "By indexer id (each name an indexer's id), the ids of the apps a sync gives an entry for it that searches, sorted; empty when it goes to none.",
                "propertyNames": { "pattern": "^[0-9]+$" },
                "additionalProperties": apps,
            })
        })
    }
}

impl super::Body for SyncTargets {
    fn into_answer(self, status: u16) -> super::Answer {
        super::json_success(status, &self)
    }
}

pub(super) async fn sync_targets(call: Call) -> Result<SyncTargets, Problem> {
    match sync::run::targets(&call.state).await {
        Ok(t) => Ok(SyncTargets(t.of)),
        Err(e) => {
            crate::log!(Error, "sync targets not read: {e:?}");
            Err(stopped())
        }
    }
}

pub(super) async fn list_sync_profiles(call: Call) -> Result<Vec<SyncProfile>, Problem> {
    profiles(&call, Op::Profiles, 0).await
}

pub(super) async fn get_sync_profile(call: Call) -> Result<SyncProfile, Problem> {
    let id = id_of(&call, "sync profile")?;
    profiles(&call, Op::Profile(id), id).await.map(one)
}

pub(super) async fn create_sync_profile(call: Call, input: SyncProfileInput) -> Result<SyncProfile, Problem> {
    let p = profile_from(input, 0)?;
    profiles(&call, Op::SaveProfile(p, false), 0).await.map(one)
}

pub(super) async fn update_sync_profile(call: Call, input: SyncProfileInput) -> Result<SyncProfile, Problem> {
    let id = id_of(&call, "sync profile")?;
    let p = profile_from(input, id)?;
    let saved = profiles(&call, Op::SaveProfile(p, true), id).await.map(one)?;
    if !saved.indexer_ids.is_empty() {
        sync::run::soon(&call.state, sync::run::Which::All);
    }
    Ok(saved)
}

pub(super) async fn delete_sync_profile(call: Call) -> Result<NoContent, Problem> {
    let id = id_of(&call, "sync profile")?;
    match answer(run(&call, Op::DeleteProfile(id)).await?, "profile")? {
        Found::Deleted(true) => Ok(NoContent),
        _ => Err(missing("sync profile", id)),
    }
}
