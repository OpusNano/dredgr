//! `POST /import` (IM-b2b, D-193): a Prowlarr backup, posted as the zip's bytes, written into
//! the store by [`crate::import::apply`] and served at once.
//!
//! Under the edit lock from the read to the swap, so no indexer, app, tag or profile is added
//! between the store's check that it holds none and the snapshot taking the imported indexers.
//! The running service then takes what a start would read from the store: the proxies (D-225),
//! the indexers (with the last day's uses counted against their limits, each carried as its
//! proxies say), the live settings (the global proxy among them) (deadline, certificate
//! validation) where the config file does not set them. Apps, tags and profiles are read from the
//! store when used. The address, the URL base and the API key are read at start only (D-192
//! (3)): the answer's settings and notes say so. No app is synced by the import (D-187 (3)).
//! Indexers whose definition dredgr lacks have the definitions source asked first (D-232).

use std::sync::Arc;

use hyper::StatusCode;

use super::indexers::{blocking, compile};
use super::{Call, Problem};
use crate::import::apply::{self, Refused};
use crate::import::plan::{Note, Outcome, Plan};
use crate::openapi::{api_enum, api_object};
use crate::settings::Source;

/// The largest backup the route takes. Prowlarr's backup is mostly its database, compressed;
/// the reader takes a database up to 1 GiB (`import::read`). A larger backup imports from the
/// command line (`dredgr import`), which reads the file instead of a request's body.
pub const BODY_LIMIT: usize = 256 << 20;

api_object! {
    /// What an import brought into dredgr, and what it did not.
    pub struct ImportReport {
        /// How many indexers were imported (`/indexers` lists them, with Prowlarr's ids).
        pub indexers: u32,
        /// How many apps were imported.
        pub apps: u32,
        /// How many indexer entries Prowlarr made in the apps dredgr now holds as its own (each
        /// app's next sync adopts them rather than adding the indexers again).
        pub app_entries: u32,
        /// How many tags were imported.
        pub tags: u32,
        /// How many sync profiles were imported (Prowlarr's profile 1 replaced dredgr's default).
        pub sync_profiles: u32,
        /// How many proxies and FlareSolverrs were imported (`/proxies` lists them, with
        /// Prowlarr's ids).
        pub proxies: u32,
        /// How many of Prowlarr's Webhook notifications were imported (`/webhooks` lists them,
        /// with Prowlarr's ids): they are sent dredgr's health events.
        pub webhooks: u32,
        /// How many queries and grabs of the last day count against the indexers' limits.
        pub uses: u32,
        /// How many login sessions Prowlarr held were taken (its definition indexers' that it
        /// did not count expired): those indexers search without a new login until the site
        /// ends the session.
        pub sessions: u32,
        /// The settings the backup set, as stored (the global proxy's password shown as
        /// `********`).
        pub settings: Vec<ImportedSetting>,
        /// Whether Prowlarr's API key was stored. dredgr takes it at its next start, unless the
        /// config file sets `api_key`: until then the key in use stays.
        pub api_key: bool,
        /// What was not imported, or imported with a difference, and why.
        pub notes: Vec<ImportNote>,
    }
}

api_object! {
    /// A setting the import stored.
    pub struct ImportedSetting {
        /// The setting's name, as `GET /settings` gives it.
        pub name: String,
        pub value: String,
        /// Whether dredgr uses the value now: false for the address and the URL base (from the
        /// next start) and for a setting the config file sets (the file's wins).
        pub in_use: bool,
    }
}

api_enum! {
    /// What became of something in the backup.
    pub enum ImportOutcome {
        /// Not taken into dredgr.
        NotImported = "notImported",
        /// Taken, with a difference the user should know of.
        Changed = "changed",
    }
}

api_object! {
    /// One line of the import's report.
    pub struct ImportNote {
        /// What it is about (`indexer 7 (FileList)`, `app 3 (Lidarr)`, `setting listen`).
        pub subject: String,
        pub outcome: ImportOutcome,
        pub why: String,
    }
}

fn note_of(n: Note) -> ImportNote {
    let outcome = match n.outcome {
        Outcome::NotImported => ImportOutcome::NotImported,
        Outcome::Changed => ImportOutcome::Changed,
    };
    ImportNote { subject: n.subject, outcome, why: n.why }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Read, plan and apply the posted backup, then serve what it brought. When its indexers lack
/// definitions and a source is set, the source is asked first (DF-a2c, D-232), outside the edit
/// lock (a refresh takes it to settle the files the source dropped).
pub(super) async fn import_backup(call: Call) -> Result<ImportReport, Problem> {
    let store = super::indexers::store_of(&call)?;
    let mut edit = call.state.system.edit.lock().await;
    let now = call.state.now();
    let sys = &call.state.system;
    // Refused before the backup is read when dredgr holds anything (`apply` checks again in its
    // transaction).
    let held = store.call(|c| apply::held(c)).await.map_err(failed)?;
    if let Some(held) = held {
        return Err(Problem::new(StatusCode::CONFLICT, Refused::NotEmpty(held).to_string()));
    }
    let (body, catalogue, scratch) = (call.body.clone(), Arc::clone(&sys.catalogue), sys.data_dir.join("prowlarr-import.db"));
    let (read, mut plan, before) = blocking(move || {
        crate::import::read(&body, &scratch).map(|read| {
            let plan = crate::import::plan::plan(&read, |id| catalogue.find(id), now);
            let before = crate::import::plan::lacking(&read, &|id| catalogue.find(id).is_some());
            (read, plan, before)
        })
    })
    .await?
    .map_err(|e| Problem::new(StatusCode::BAD_REQUEST, format!("The backup could not be read: {e}. Nothing was imported.")))?;
    let mut lacking = None;
    if !before.is_empty() {
        let (url, via) = apply::source_for(&sys.settings.lock().expect("settings lock"), &plan);
        let asked = if url.is_empty() {
            None
        } else {
            drop(edit);
            let status = crate::upstream::once_via(&call.state, &via, &url).await;
            edit = sys.edit.lock().await;
            Some(status.error.map_or(Ok(()), Err))
        };
        let still = if matches!(asked, Some(Ok(()))) {
            let catalogue = Arc::clone(&sys.catalogue);
            let (again, still) = blocking(move || {
                let plan = crate::import::plan::plan(&read, |id| catalogue.find(id), now);
                (plan, crate::import::plan::lacking(&read, &|id| catalogue.find(id).is_some()))
            })
            .await?;
            plan = again;
            still
        } else {
            before.clone()
        };
        lacking = apply::lacking_outcome(&before, &still, &url, asked, "definitionsUrl", &crate::config::custom_dir(&sys.data_dir)).map_err(|why| Problem::new(StatusCode::BAD_GATEWAY, why))?;
    }
    let mut notes = notes(&call, &plan);
    // After the plan's own notes, before what the file and the key add.
    notes.splice(plan.notes.len()..plan.notes.len(), lacking);
    let report = report(&call, &plan, notes);
    // What is put in use after the write; the plan itself goes into the store's thread.
    let (settings, apps): (Vec<(crate::settings::Name, String)>, Vec<u32>) = (plan.settings.clone(), plan.apps.iter().map(|a| a.id).collect());
    let link_key = plan.prowlarr_link_key.clone();
    let loaded = store
        .call(move |c| {
            if let Err(refused) = apply::apply(c, &plan, now) {
                return Ok(Err(refused));
            }
            let indexers = crate::store::indexers::load(c)?;
            let sessions = crate::store::sessions::load(c, &indexers)?.sessions;
            Ok(Ok((indexers, crate::store::uses::load(c, now)?, crate::store::status::load(c)?, crate::store::proxies::load(c)?, sessions)))
        })
        .await
        .map_err(failed)?
        .map_err(|refused| match refused {
            Refused::NotEmpty(_) => Problem::new(StatusCode::CONFLICT, refused.to_string()),
            Refused::Store(_) => {
                crate::log!(Warn, "import: {refused}");
                Problem::new(StatusCode::INTERNAL_SERVER_ERROR, refused.to_string())
            }
        })?;
    let made = serve(&call, loaded, &settings, &apps, link_key.as_deref());
    drop(edit);
    crate::log!(Info, "Prowlarr backup imported through the API: {} indexer(s), {} app(s), {} tag(s), {} sync profile(s), {} prox{}", report.indexers, report.apps, report.tags, report.sync_profiles, report.proxies, if report.proxies == 1 { "y" } else { "ies" });
    // Compiled now, as an indexer added through the API is, so its first search does not wait.
    for ix in &made {
        compile(ix).await;
    }
    Ok(report)
}

type Loaded = (Vec<crate::config::IndexerConfig>, std::collections::HashMap<u32, crate::limits::Uses>, std::collections::HashMap<u32, crate::indexer::Backoff>, Vec<crate::proxy::Configured>, std::collections::HashMap<u32, crate::store::sessions::Cookies>);

/// Put what the import wrote in use, as a start reads it from the store: the indexers (returned,
/// to be compiled), the live settings, the apps' health, the key of Prowlarr's download links.
/// Under the edit lock. Kept out of [`import_backup`]'s future, which it would grow (D-193).
#[inline(never)]
fn serve(call: &Call, loaded: Loaded, settings: &[(crate::settings::Name, String)], apps: &[u32], link_key: Option<&str>) -> Vec<Arc<crate::indexer::Indexer>> {
    let sys = &call.state.system;
    // The links the apps still hold from Prowlarr are served at once (D-290).
    if let Some(key) = link_key.and_then(crate::links::ProwlarrLinks::new) {
        *sys.prowlarr_links.write().expect("Prowlarr links lock") = Some(key);
    }
    let (configs, mut uses, mut statuses, proxies, mut sessions) = loaded;
    // The proxies first: each indexer is built carried as they say.
    *sys.proxies.lock().expect("proxies lock") = crate::proxy::Proxies::new(proxies);

    // The indexers as a start builds them from the store.
    let mut indexers = call.state.config.with(|c| c.indexers.clone());
    let mut made = Vec::with_capacity(configs.len());
    for cfg in configs {
        let id = cfg.id;
        if indexers.contains_key(&id) {
            continue;
        }
        let by = sys.carriage_for(&cfg);
        let mut ix = crate::indexer::Indexer::new(cfg).validating(sys.validation.clone()).globally(sys.global_proxy.clone()).by(by);
        if let Some(saver) = &sys.saver {
            // Prowlarr's session, imported (D-270): the first search needs no login.
            ix = ix.saving(saver, sessions.remove(&id), statuses.remove(&id), uses.remove(&id));
        }
        let ix = Arc::new(ix);
        indexers.insert(id, Arc::clone(&ix));
        made.push(ix);
    }
    call.state.config.replace(crate::api::Snapshot { indexers });
    // The settings not given at start, as a change through the API puts them in use.
    {
        let mut s = sys.settings.lock().expect("settings lock");
        for (name, value) in settings {
            if !s.source(*name).fixed()
                && let Err(why) = s.set(*name, value, Source::Api)
            {
                crate::log!(Warn, "import: setting {}: {why}", name.key());
            }
        }
        call.state.deadline.set(s.values.deadline());
        sys.validation.set(s.values.certificate_validation);
        sys.global_proxy.set(s.values.global_proxy.clone());
    }
    super::proxies::forget_unused(sys);
    // An imported app starts afresh, whatever an app of its id did before.
    {
        let mut health = crate::sync::run::health(&call.state);
        for &id in apps {
            health.forget(id);
        }
    }
    made
}

fn failed(e: impl std::fmt::Display) -> Problem {
    crate::log!(Error, "import: the store: {e}");
    Problem::new(StatusCode::INTERNAL_SERVER_ERROR, "The store refused the work; dredgr's log says why. Nothing was imported.")
}

/// The plan's notes, then what is given at start over the import, then the API key's wait for
/// the next start.
fn notes(call: &Call, plan: &Plan) -> Vec<Note> {
    let sys = &call.state.system;
    let given: Vec<(crate::settings::Name, String, Source)> = {
        let s = sys.settings.lock().expect("settings lock");
        crate::settings::Name::ALL.iter().filter(|&&n| s.source(n).fixed()).map(|&n| (n, s.values.text(n), s.source(n))).collect()
    };
    let given_key = sys.api_key_given.map(|source| (call.state.api_key.as_str(), source));
    let mut notes = plan.notes.clone();
    notes.extend(apply::file_wins(plan, &given, given_key));
    if plan.api_key.as_deref().is_some_and(|k| sys.api_key_given.is_none() && k != call.state.api_key) {
        notes.push(Note {
            subject: "API key".into(),
            outcome: Outcome::Changed,
            why: "Prowlarr's is stored and taken at dredgr's next start; until then dredgr takes the key in use, and the apps, which send Prowlarr's, are refused: restart dredgr".into(),
        });
    }
    notes
}

fn report(call: &Call, plan: &Plan, notes: Vec<Note>) -> ImportReport {
    let s = call.state.system.settings.lock().expect("settings lock");
    ImportReport {
        indexers: count(plan.indexers.len()),
        apps: count(plan.apps.len()),
        app_entries: count(plan.entries.iter().map(|(_, e)| e.len()).sum()),
        tags: count(plan.tags.len()),
        sync_profiles: count(plan.profiles.len()),
        proxies: count(plan.proxies.len()),
        webhooks: count(plan.webhooks.len()),
        uses: count(plan.uses.len()),
        sessions: count(plan.sessions.len()),
        settings: plan.settings.iter().map(|(n, v)| ImportedSetting { name: n.key().into(), value: n.shown(v), in_use: n.live() && !s.source(*n).fixed() }).collect(),
        api_key: plan.api_key.is_some(),
        notes: notes.into_iter().map(note_of).collect(),
    }
}
