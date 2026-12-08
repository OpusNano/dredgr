//! Health checks: what keeps dredgr, an indexer, an app or a definition from
//! working, as a list of issues, empty when nothing does. Worked out when asked, from what dredgr
//! already holds (the back-offs, the apps' health, the store's writer) and the definition folders
//! (read as the definitions list reads them: the first answer after a start reads every file,
//! later ones a stat each). An app's failure is reported as soon as a sync or test of it fails,
//! and cleared as soon as one works (Prowlarr waits for the back-off and lags an event).

use std::sync::Arc;

use super::indexers::{blocking, indexers_by_id as by_id};
use super::{Call, Problem};
use crate::api::State;
use crate::openapi::{api_enum, api_object};

/// How long an indexer or an app fails before its failure is an error, not a warning: as long as
/// the *arr apps' own check waits ("for more than 6 hours", the message Sonarr and Prowlarr
/// show).
pub const FAILING_LONG_S: i64 = 6 * 3600;

api_enum! {
    /// Which check found the issue.
    pub enum HealthCheck {
        /// dredgr's store has stopped: nothing that changes is saved (indexers, sessions).
        StoreStopped = "storeStopped",
        /// Indexers whose definition file is missing or refused by dredgr's loader: they cannot
        /// search at all.
        IndexerDefinitionUnusable = "indexerDefinitionUnusable",
        /// Every indexer is switched off (`enable` false): searches find nothing.
        NoIndexersEnabled = "noIndexersEnabled",
        /// Indexers failing for 6 hours or more: their last request to the site failed, and none
        /// has worked since. Indexers switched off are left out (their back-off is kept, and
        /// still holds when they are switched on again).
        IndexersFailingLong = "indexersFailingLong",
        /// Indexers failing: their last request to the site failed, and none has worked since.
        /// While one is in back-off, its searches are answered at once with the back-off notice
        /// the apps understand; its `status` says why it failed.
        IndexersFailing = "indexersFailing",
        /// Proxies failing: the last connection dredgr made through each failed
        /// at the proxy (no connection to it, no answer in time, credentials refused, an answer
        /// that is not its protocol), and none has worked through it since. The global proxy is
        /// named too. A site a working proxy cannot reach is that indexer's failure, not the
        /// proxy's. Seen on the connections the indexers and apps make anyway, never tested
        /// for the check; nothing is known of a proxy after a start until dredgr uses it.
        /// A FlareSolverr: its last call or test found it failing (not asked,
        /// no answer in its own time, an answer that is not FlareSolverr's, or an error to its
        /// test), and it has not answered as FlareSolverr since; a challenge it answered it
        /// cannot pass is that indexer's failure.
        ProxiesFailing = "proxiesFailing",
        /// Indexers whose VIP (`vipExpiration`) has expired: the day it expires is today or
        /// before, in dredgr's host's zone. Searches may find less, or
        /// the site may limit the account. Indexers switched off are left out.
        IndexersVipExpired = "indexersVipExpired",
        /// Indexers whose VIP expires within a week: the day it expires is one of the next 7.
        IndexersVipExpiring = "indexersVipExpiring",
        /// Indexers whose last search that worked left out rows of the site's answer that
        /// could not be read (a field that is not optional found nothing, a value that cannot
        /// be read), answering the rest; a page none of whose rows can be read fails the search
        /// instead. Often the definition (for a native tracker, dredgr's reader of the site's
        /// answer) no longer fits part of the site; dredgr's log names the row and why. Cleared
        /// by a search that reads every row; not kept across starts.
        IndexersLeavingRowsOut = "indexersLeavingRowsOut",
        /// Apps failing for 6 hours or more: their last sync or test failed, and none has
        /// worked since.
        AppsFailingLong = "appsFailingLong",
        /// Apps failing: their last sync or test failed, and none has worked since (each app
        /// that syncs is tested once at start). While one is in back-off, the automatic syncs leave it alone; its `status` says why it failed.
        AppsFailing = "appsFailing",
        /// Indexers switched on that no app is sent: while an app syncs, every
        /// app that syncs leaves them out by its tags or sync categories (`/sync/targets`), so
        /// the apps never search them. Indexers whose categories cannot be known without
        /// asking the site are left out.
        IndexersNotSynced = "indexersNotSynced",
        /// Webhooks failing: the last sending of an event or test to each failed (no
        /// connection, no answer in time, an answer other than 2xx), and none has worked since;
        /// the events that failed are not sent again. An error when every webhook that wants
        /// events is failing. Not kept across starts.
        WebhooksFailing = "webhooksFailing",
        /// The last scheduled backup failed: it could not be made or written to
        /// the folder in use, or expired ones could not be removed; the message says why. dredgr
        /// tries again within the hour; cleared once a check or a backup made on request
        /// (`POST /backups`) works. Not kept across starts.
        BackupFailing = "backupFailing",
        /// Settings saved that wait for a restart: the address dredgr listens on
        /// or the URL base differs from the one in use (`listen` and `listenInUse`, `urlBase`
        /// and `urlBaseInUse` of `/settings`).
        RestartPending = "restartPending",
        /// Files in the definition folders that dredgr's loader refuses: not offered
        /// (`/definition-files` says why). A warning when the custom folder (the user's own
        /// files) holds one, a notice when only downloaded ones or ones in a folder the config
        /// lists are refused.
        DefinitionsRefused = "definitionsRefused",
    }
}

api_enum! {
    /// How much the issue matters.
    pub enum HealthLevel {
        /// Worth knowing; nothing a user relies on is affected.
        Notice = "notice",
        /// Something works less well than it should.
        Warning = "warning",
        /// Something does not work.
        Error = "error",
    }
}

api_object! {
    /// Something that keeps dredgr, an indexer or a definition from working.
    pub struct HealthIssue {
        pub check: HealthCheck,
        pub level: HealthLevel,
        /// What is wrong, in a sentence that names what it concerns.
        pub message: String,
        /// The indexers it concerns, by id; empty when it concerns none.
        pub indexers: Vec<u32>,
        /// The definitions it concerns, by id; empty when it concerns none.
        pub definitions: Vec<String>,
        /// The apps it concerns, by id; empty when it concerns none.
        pub apps: Vec<u32>,
        /// The proxies it concerns, by id (`/proxies`; the global proxy has none); empty when
        /// it concerns none.
        pub proxies: Vec<u32>,
        /// The webhooks it concerns, by id (`/webhooks`); empty when it concerns none.
        pub webhooks: Vec<u32>,
    }
}

fn issue(
    check: HealthCheck,
    level: HealthLevel,
    message: String,
    indexers: Vec<u32>,
    definitions: Vec<String>,
) -> HealthIssue {
    HealthIssue {
        check,
        level,
        message,
        indexers,
        definitions,
        apps: Vec::new(),
        proxies: Vec::new(),
        webhooks: Vec::new(),
    }
}

fn app_issue(check: HealthCheck, level: HealthLevel, message: String, apps: &[(u32, String)]) -> HealthIssue {
    HealthIssue { apps: apps.iter().map(|a| a.0).collect(), ..issue(check, level, message, Vec::new(), Vec::new()) }
}

fn names(of: &[(u32, String)]) -> String {
    of.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>().join(", ")
}

pub(super) async fn health_checks(call: Call) -> Result<Vec<HealthIssue>, Problem> {
    issues(&call.state).await
}

/// The issues as they stand: what `GET /health/checks` answers, and what the webhooks watch
/// (`crate::webhook`).
pub(crate) fn issues(
    state: &State,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<HealthIssue>, Problem>> + Send + '_>> {
    Box::pin(worked_out(state))
}

async fn worked_out(state: &State) -> Result<Vec<HealthIssue>, Problem> {
    let mut issues = Vec::new();
    if state.system.store.as_ref().is_some_and(|s| !s.running()) {
        issues.push(issue(
            HealthCheck::StoreStopped,
            HealthLevel::Error,
            "The store has stopped: changes are not saved. dredgr's log says why; restart dredgr.".into(),
            Vec::new(),
            Vec::new(),
        ));
    }
    let all = by_id(state);
    let catalogue = Arc::clone(&state.system.catalogue);
    let paths: Vec<(u32, std::path::PathBuf)> =
        all.iter().filter_map(|ix| ix.cfg.definition.clone().map(|p| (ix.id, p))).collect();
    let data_dir = state.system.data_dir.clone();
    let (unusable, refused) = blocking(move || {
        let unusable: Vec<u32> =
            paths.iter().filter(|(_, p)| catalogue.describe(p).is_err()).map(|(id, _)| *id).collect();
        let custom = crate::config::custom_dir(&data_dir);
        let refused: Vec<(String, Origin)> = catalogue
            .files()
            .into_iter()
            .filter(|f| matches!(f.state, crate::catalogue::FileState::Refused(_)))
            .map(|f| {
                let origin = if f.path.parent() == Some(custom.as_path()) {
                    Origin::Custom
                } else if crate::upstream::downloaded(&data_dir, &f.path) {
                    Origin::Downloaded
                } else {
                    Origin::Listed
                };
                (f.id, origin)
            })
            .collect();
        (unusable, refused)
    })
    .await?;

    let named = |ids: &mut dyn Iterator<Item = &Arc<crate::indexer::Indexer>>| -> Vec<(u32, String)> {
        ids.map(|ix| (ix.id, ix.name.clone())).collect()
    };
    let broken = named(&mut all.iter().filter(|ix| unusable.contains(&ix.id)));
    if !broken.is_empty() {
        let message =
            format!("Indexers that cannot search, their definition file missing or refused: {}.", names(&broken));
        issues.push(issue(
            HealthCheck::IndexerDefinitionUnusable,
            HealthLevel::Error,
            message,
            broken.iter().map(|b| b.0).collect(),
            Vec::new(),
        ));
    }
    // Prowlarr's error when every indexer is switched off (observed with one).
    let enabled = all.iter().filter(|ix| ix.cfg.options.enable).count();
    if enabled == 0 && !all.is_empty() {
        issues.push(issue(
            HealthCheck::NoIndexersEnabled,
            HealthLevel::Error,
            "No indexer is enabled: searches find nothing.".into(),
            Vec::new(),
            Vec::new(),
        ));
    }
    let now = state.now();
    let since = |ix: &crate::indexer::Indexer| {
        if unusable.contains(&ix.id) || !ix.cfg.options.enable { None } else { ix.status(state.now_ms()).failing_since }
    };
    let long = named(&mut all.iter().filter(|ix| since(ix).is_some_and(|t| now - t >= FAILING_LONG_S)));
    let failing = named(&mut all.iter().filter(|ix| since(ix).is_some_and(|t| now - t < FAILING_LONG_S)));
    if !long.is_empty() {
        let message = format!("Indexers failing for 6 hours or more: {}.", names(&long));
        issues.push(issue(
            HealthCheck::IndexersFailingLong,
            HealthLevel::Error,
            message,
            long.iter().map(|b| b.0).collect(),
            Vec::new(),
        ));
    }
    if !failing.is_empty() {
        let broken_on = all.iter().filter(|ix| ix.cfg.options.enable && unusable.contains(&ix.id)).count();
        let none_works = failing.len() + long.len() + broken_on == enabled;
        let (level, message) = if none_works {
            (HealthLevel::Error, format!("Indexers failing: {}; no indexer works.", names(&failing)))
        } else {
            (HealthLevel::Warning, format!("Indexers failing: {}.", names(&failing)))
        };
        issues.push(issue(
            HealthCheck::IndexersFailing,
            level,
            message,
            failing.iter().map(|b| b.0).collect(),
            Vec::new(),
        ));
    }
    let partial =
        named(&mut all.iter().filter(|ix| ix.left_out_rows() && ix.cfg.options.enable && since(ix).is_none()));
    if !partial.is_empty() {
        let message = format!(
            "Indexers leaving out rows of the site's answer they could not read: {}; the log says which and why.",
            names(&partial)
        );
        issues.push(issue(
            HealthCheck::IndexersLeavingRowsOut,
            HealthLevel::Warning,
            message,
            partial.iter().map(|b| b.0).collect(),
            Vec::new(),
        ));
    }
    vip(state, &all, &mut issues);
    proxies(state, &mut issues);
    apps(state, &mut issues).await;
    not_synced(state, &all, &mut issues).await;
    webhooks(state, &mut issues).await;
    if let Some((_, why)) = state.system.backups.runs().failed {
        let message = format!("The last scheduled backup failed: {why}. dredgr tries again within the hour.");
        issues.push(issue(HealthCheck::BackupFailing, HealthLevel::Warning, message, Vec::new(), Vec::new()));
    }
    restart(state, &mut issues);
    if !refused.is_empty() {
        let list = |origin: Origin| {
            refused.iter().filter(|r| r.1 == origin).map(|r| r.0.as_str()).collect::<Vec<_>>().join(", ")
        };
        let (own, got, listed) = (list(Origin::Custom), list(Origin::Downloaded), list(Origin::Listed));
        let mut said = Vec::new();
        if !own.is_empty() {
            said.push(format!("Definition files of your own dredgr cannot load, so they are not offered: {own}. Settings, Definitions says why for each: correct the file (dredgr reads it again) or remove it."));
        }
        if !got.is_empty() {
            said.push(format!("Downloaded definition files dredgr cannot load, so their sites cannot be added: {got}. Nothing to do on your side: a later download or dredgr version may load them (Settings, Definitions says why)."));
        }
        if !listed.is_empty() {
            said.push(format!("Definition files dredgr cannot load in the folders its config lists, so their sites cannot be added: {listed}. Settings, Definitions says why for each."));
        }
        let level = if own.is_empty() { HealthLevel::Notice } else { HealthLevel::Warning };
        issues.push(issue(
            HealthCheck::DefinitionsRefused,
            level,
            said.join(" "),
            Vec::new(),
            refused.into_iter().map(|r| r.0).collect(),
        ));
    }
    Ok(most_severe_first(issues))
}

/// Where a refused definition file lies, which sets who can act on it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Origin {
    /// The custom folder: the user's own files.
    Custom,
    /// A folder dredgr downloads definitions into.
    Downloaded,
    /// A folder the config's `definitions` lists.
    Listed,
}

/// Stable: each level keeps the order the issues were found in.
fn most_severe_first(mut issues: Vec<HealthIssue>) -> Vec<HealthIssue> {
    let mut sorted = Vec::with_capacity(issues.len());
    for level in [HealthLevel::Error, HealthLevel::Warning, HealthLevel::Notice] {
        let (now, later): (Vec<_>, Vec<_>) = issues.into_iter().partition(|i| i.level == level);
        sorted.extend(now);
        issues = later;
    }
    sorted
}

/// The address or URL base saved for the next start, when it is not the one in use
/// ([`HealthCheck::RestartPending`]).
fn restart(state: &State, issues: &mut Vec<HealthIssue>) {
    let said = {
        let s = state.system.settings.lock().expect("settings lock");
        let v = &s.values;
        let shown = |b: &str| if b.is_empty() { "none".to_string() } else { b.to_string() };
        let mut said = Vec::new();
        if v.listen != state.system.listen {
            said.push(format!("listen on {} (now {})", v.listen, state.system.listen));
        }
        if v.url_base != state.url_base {
            said.push(format!("URL base {} (now {})", shown(&v.url_base), shown(&state.url_base)));
        }
        said
    };
    if !said.is_empty() {
        let message = format!(
            "Saved settings wait for a restart: {}. Restart dredgr to use them; if the apps then reach dredgr at another address, change each app's dredgr address in Apps.",
            said.join(", ")
        );
        issues.push(issue(HealthCheck::RestartPending, HealthLevel::Notice, message, Vec::new(), Vec::new()));
    }
}

/// Where a VIP that expires on the day `day` stands on the day `today` (both days since
/// 1970-01-01, dates in the host's zone), as Prowlarr's checks put it (golden
/// `vip/vip.json`): expired from that day on, expiring in the 7 days before.
pub fn vip_standing(day: i64, today: i64) -> Option<HealthCheck> {
    if day <= today {
        Some(HealthCheck::IndexersVipExpired)
    } else if day <= today + 7 {
        Some(HealthCheck::IndexersVipExpiring)
    } else {
        None
    }
}

/// The indexers switched on whose VIP has expired or expires within a week, each with its date.
fn vip(state: &State, all: &[Arc<crate::indexer::Indexer>], issues: &mut Vec<HealthIssue>) {
    use dredgr_engine::date::Zone;
    let now = state.now();
    let today = (now + i64::from(state.zone.offset_at(now))).div_euclid(86_400);
    for (check, level, what) in [
        (HealthCheck::IndexersVipExpired, HealthLevel::Error, "Indexers whose VIP has expired"),
        (HealthCheck::IndexersVipExpiring, HealthLevel::Warning, "Indexers whose VIP expires within a week"),
    ] {
        let hit: Vec<(u32, String)> = all
            .iter()
            .filter(|ix| ix.cfg.options.enable)
            .filter_map(|ix| {
                let date = ix.cfg.options.vip_expiration.as_deref()?;
                (vip_standing(crate::config::vip_day(date)?, today) == Some(check))
                    .then(|| (ix.id, format!("{} ({date})", ix.name)))
            })
            .collect();
        if !hit.is_empty() {
            issues.push(issue(
                check,
                level,
                format!("{what}: {}.", names(&hit)),
                hit.iter().map(|h| h.0).collect(),
                Vec::new(),
            ));
        }
    }
}

/// The proxies failing, FlareSolverrs among them, the global one last, each with why
/// ([`crate::proxy::Shared::seen`], [`crate::proxy::Shared::solver_seen`]).
fn proxies(state: &State, issues: &mut Vec<HealthIssue>) {
    let sys = &state.system;
    let all = sys.proxies.lock().expect("proxies lock").clone();
    let shared = &sys.global_proxy;
    let seen = |via: &crate::proxy::Via| match via {
        crate::proxy::Via::Proxy(p) => shared.seen(p),
        crate::proxy::Via::Solver(s) => shared.solver_seen(s),
    };
    let named = all.all().iter().map(|c| (Some(c.id), c.name.clone(), seen(&c.via)));
    let global = shared.get().map(|g| shared.seen(&g.proxy));
    let failing: Vec<(Option<u32>, String, String)> = named
        .chain(global.map(|g| (None, "the global proxy".to_string(), g)))
        .filter_map(|(id, name, seen)| {
            seen.failing_since?;
            Some((id, name, seen.last_failure.map(|f| f.1).unwrap_or_default()))
        })
        .collect();
    if !failing.is_empty() {
        let list = failing.iter().map(|(_, name, why)| format!("{name} ({why})")).collect::<Vec<_>>().join(", ");
        let ids = failing.iter().filter_map(|f| f.0).collect();
        issues.push(HealthIssue {
            proxies: ids,
            ..issue(
                HealthCheck::ProxiesFailing,
                HealthLevel::Warning,
                format!("Proxies failing: {list}."),
                Vec::new(),
                Vec::new(),
            )
        });
    }
}

/// The apps not disabled that are failing (none when the store has stopped: that is an issue of
/// its own).
async fn apps(state: &State, issues: &mut Vec<HealthIssue>) {
    let Some(store) = state.system.store.as_ref().filter(|s| s.running()) else { return };
    let Ok(all) = store.call(|c| crate::store::apps::apps(c)).await else { return };
    let all: Vec<_> = all.into_iter().filter(|a| a.level != crate::sync::Level::Disabled).collect();
    let now = crate::indexer::unix_now();
    let (mut long, mut failing) = (Vec::new(), Vec::new());
    {
        let health = crate::sync::run::health(state);
        for a in &all {
            match health.get(a.id).failing_since {
                Some(t) if now - t >= FAILING_LONG_S => long.push((a.id, a.name.clone())),
                Some(_) => failing.push((a.id, a.name.clone())),
                None => {}
            }
        }
    }
    if !long.is_empty() {
        let message = format!("Apps failing for 6 hours or more: {}.", names(&long));
        issues.push(app_issue(HealthCheck::AppsFailingLong, HealthLevel::Error, message, &long));
    }
    if !failing.is_empty() {
        let every = failing.len() + long.len() == all.len();
        let (level, message) = if every {
            (HealthLevel::Error, format!("Apps failing: {}; dredgr reaches no app.", names(&failing)))
        } else {
            (HealthLevel::Warning, format!("Apps failing: {}.", names(&failing)))
        };
        issues.push(app_issue(HealthCheck::AppsFailing, level, message, &failing));
    }
}

/// The indexers switched on that no app is sent, while an app syncs ([`HealthCheck::IndexersNotSynced`]).
async fn not_synced(state: &State, all: &[Arc<crate::indexer::Indexer>], issues: &mut Vec<HealthIssue>) {
    let Ok(t) = crate::sync::run::targets(state).await else { return };
    let none: Vec<(u32, String)> =
        t.of.iter()
            .filter(|(_, apps)| t.syncing && apps.is_empty())
            .filter_map(|(id, _)| all.iter().find(|ix| ix.id == *id && ix.cfg.options.enable))
            .map(|ix| (ix.id, ix.name.clone()))
            .collect();
    if !none.is_empty() {
        let message = format!(
            "Indexers sent to no app: {}. Every app that syncs leaves them out by its tags or sync categories; an indexer's details say which apps get it.",
            names(&none)
        );
        issues.push(issue(
            HealthCheck::IndexersNotSynced,
            HealthLevel::Notice,
            message,
            none.iter().map(|n| n.0).collect(),
            Vec::new(),
        ));
    }
}

/// The webhooks failing ([`crate::webhook::record`]), each named with why, by id; none when the
/// store has stopped before the webhooks were read (an issue of its own). Prowlarr's levels
/// (`NotificationStatusCheck`): an error when every webhook is failing, else a warning.
async fn webhooks(state: &State, issues: &mut Vec<HealthIssue>) {
    let failing = crate::webhook::failing(state);
    if failing.is_empty() {
        return;
    }
    let Some(all) = crate::webhook::all(state).await else { return };
    let why = |id: u32| failing.iter().find(|f| f.0 == id).map(|f| f.1.as_str());
    let hit: Vec<(u32, String)> =
        all.iter().filter_map(|w| Some((w.id, format!("{} ({})", w.name, why(w.id)?)))).collect();
    if hit.is_empty() {
        return;
    }
    let mut wanting = all.iter().filter(|w| w.on_health_issue || w.on_health_restored || w.on_grab).peekable();
    let none_receives = wanting.peek().is_some() && wanting.all(|w| why(w.id).is_some());
    let (level, end) = if none_receives {
        (HealthLevel::Error, "no webhook receives dredgr's events")
    } else {
        (HealthLevel::Warning, "the events that failed are not sent again")
    };
    let message = format!("Webhooks failing: {}; {end}.", names(&hit));
    issues.push(HealthIssue {
        webhooks: hit.iter().map(|h| h.0).collect(),
        ..issue(HealthCheck::WebhooksFailing, level, message, Vec::new(), Vec::new())
    });
}
