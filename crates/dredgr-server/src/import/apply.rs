//! Applying an import's [`Plan`] to the store: everything in one transaction, or
//! nothing.
//!
//! - Only into a store without indexers, apps, tags, profiles, proxies or webhooks of its own
//!   (the default profile aside, which Prowlarr's profile 1 replaces): Prowlarr's ids, which the
//!   apps' feed URLs and entries hold, cannot share a store with others. A store holding any is
//!   refused with what it holds; nothing is deleted.
//! - Every row keeps Prowlarr's id; indexers are the API's (`source` `api`), so the API can
//!   change them; the tables' AUTOINCREMENT counters move past the ids, so later additions get
//!   higher ones.
//! - Settings and the API key go into the store's `setting` table: the config file wins over
//!   them where it sets the same ([`file_wins`] says so in the report).
//! - Indexers whose definition dredgr lacks (none downloaded yet) have the definitions sources
//!   asked first; a failed ask refuses the import when some still lack theirs
//!   ([`lacking_outcome`]).

use rusqlite::Connection;

use super::plan::{Lacking, Note, Outcome, Plan};
use crate::settings::Name;

/// Why a plan was not applied; nothing was written.
#[derive(Debug)]
pub enum Refused {
    /// The store holds things of its own (what, in words).
    NotEmpty(String),
    /// The store refused a row (which, and why).
    Store(String),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::NotEmpty(held) => write!(
                f,
                "dredgr already holds {held}; an import goes into a dredgr without any (a new data directory, or delete them first). Nothing was imported."
            ),
            Refused::Store(why) => write!(f, "the store refused the import ({why}). Nothing was imported."),
        }
    }
}

/// What the store holds that an import would mix with Prowlarr's rows, in words; None when it
/// holds nothing of the kind.
pub fn held(conn: &Connection) -> rusqlite::Result<Option<String>> {
    let names = |sql: &str| -> rusqlite::Result<Vec<String>> {
        let mut q = conn.prepare(sql)?;
        q.query_map([], |r| Ok(format!("{} ({})", r.get::<_, u32>(0)?, r.get::<_, String>(1)?)))?.collect()
    };
    let mut parts = Vec::new();
    for (what, sql) in [
        ("indexers", "SELECT id, name FROM indexer ORDER BY id"),
        ("apps", "SELECT id, name FROM app ORDER BY id"),
        ("tags", "SELECT id, label FROM tag ORDER BY id"),
        ("sync profiles", "SELECT id, name FROM sync_profile WHERE id <> 1 ORDER BY id"),
        ("proxies", "SELECT id, name FROM proxy ORDER BY id"),
        ("webhooks", "SELECT id, name FROM webhook ORDER BY id"),
    ] {
        let found = names(sql)?;
        if !found.is_empty() {
            parts.push(format!("{what} {}", found.join(", ")));
        }
    }
    Ok((!parts.is_empty()).then(|| parts.join("; ")))
}

/// Write `plan` into the store, in one transaction; `now` (unix seconds) bounds the uses kept.
/// Refused, with nothing written, when the store already holds indexers, apps, tags, profiles,
/// proxies or webhooks of its own, or when a row is refused.
pub fn apply(conn: &mut Connection, plan: &Plan, now: i64) -> Result<(), Refused> {
    let sqlite = |what: &str, e: &dyn std::fmt::Display| Refused::Store(format!("{what}: {e}"));
    let tx = conn.transaction().map_err(|e| sqlite("opening a transaction", &e))?;
    if let Some(held) = held(&tx).map_err(|e| sqlite("reading what it holds", &e))? {
        return Err(Refused::NotEmpty(held));
    }
    for (id, label) in &plan.tags {
        crate::store::tags::import(&tx, *id, label).map_err(|e| sqlite(&format!("tag {id} ({label})"), &e))?;
    }
    for p in &plan.profiles {
        crate::store::apps::import_profile(&tx, p)
            .map_err(|e| sqlite(&format!("sync profile {} ({})", p.id, p.name), &e))?;
    }
    for p in &plan.proxies {
        crate::store::proxies::import(&tx, p).map_err(|e| sqlite(&format!("proxy {} ({})", p.id, p.name), &e))?;
    }
    for w in &plan.webhooks {
        crate::store::webhooks::import(&tx, w).map_err(|e| sqlite(&format!("webhook {} ({})", w.id, w.name), &e))?;
    }
    for ix in &plan.indexers {
        crate::store::indexers::import(&tx, ix).map_err(|e| sqlite(&format!("indexer {} ({})", ix.id, ix.name), &e))?;
    }
    for a in &plan.apps {
        crate::store::apps::import_app(&tx, a).map_err(|e| sqlite(&format!("app {} ({})", a.id, a.name), &e))?;
    }
    for (app, entries) in &plan.entries {
        crate::store::apps::set_entries_in(&tx, *app, entries)
            .map_err(|e| sqlite(&format!("app {app}'s entries"), &e))?;
    }
    crate::store::uses::write_in(&tx, &plan.uses, now).map_err(|e| sqlite("the last day's queries and grabs", &e))?;
    crate::store::sessions::import_in(&tx, &plan.sessions, now).map_err(|e| sqlite("the login sessions", &e))?;
    let mut settings: Vec<(&str, Option<String>)> =
        plan.settings.iter().map(|(n, v)| (n.key(), Some(v.clone()))).collect();
    if let Some(key) = &plan.api_key {
        settings.push((crate::store::settings::API_KEY, Some(key.clone())));
    }
    if let Some(key) = &plan.prowlarr_link_key {
        settings.push((crate::store::settings::PROWLARR_LINK_KEY, Some(key.clone())));
    }
    if let Some(user) = &plan.user {
        settings.extend(crate::store::settings::user_rows(Some((user.username.clone(), user.hash.text()))));
    }
    crate::store::settings::save_in(&tx, &settings).map_err(|e| sqlite("the settings", &e))?;
    crate::store::logins::clear(&tx).map_err(|e| sqlite("the login sessions", &e))?;
    tx.commit().map_err(|e| sqlite("committing", &e))
}

/// The report's lines for what is given at start over the import (the config file, the
/// environment, the flags): `given` the settings (name, value, source; a later one wins),
/// `given_key` the API key and where it was given.
pub fn file_wins(
    plan: &Plan,
    given: &[(Name, String, crate::settings::Source)],
    given_key: Option<(&str, crate::settings::Source)>,
) -> Vec<Note> {
    let mut out = Vec::new();
    for (name, value) in &plan.settings {
        if let Some((_, theirs, source)) = given.iter().rev().find(|(n, _, _)| n == name).filter(|(_, v, _)| v != value)
        {
            let (value, theirs) = (name.shown(value), name.shown(theirs));
            out.push(Note {
                subject: format!("setting {}", name.key()),
                outcome: Outcome::Changed,
                why: format!(
                    "Prowlarr's {value:?} is stored, but {} {theirs:?} wins over it while it is set",
                    name.given_as(*source)
                ),
            });
        }
    }
    if let (Some(prowlarrs), Some((given, source))) = (plan.api_key.as_deref(), given_key)
        && prowlarrs != given
    {
        out.push(Note { subject: "API key".into(), outcome: Outcome::Changed, why: format!("Prowlarr's is stored, but {} wins over it while it is set: the apps must send that one, and dredgr writes it into their entries at each app's first sync; the download links they still hold from Prowlarr carry Prowlarr's and answer 404", crate::settings::api_key_given_as(source)) });
    }
    out
}

/// The report as printed: what was imported, then each note.
pub fn report(plan: &Plan, notes: &[Note]) -> String {
    let entries: usize = plan.entries.iter().map(|(_, e)| e.len()).sum();
    let mut out = format!(
        "Imported: {} indexer(s), {} app(s) with {entries} indexer entr{} in them, {} tag(s), {} sync profile(s), {} prox{} (a FlareSolverr counts as one), {} webhook(s), {} query and grab use(s) of the last day, {} login session(s), {} setting(s){}.\n",
        plan.indexers.len(),
        plan.apps.len(),
        if entries == 1 { "y" } else { "ies" },
        plan.tags.len(),
        plan.profiles.len(),
        plan.proxies.len(),
        if plan.proxies.len() == 1 { "y" } else { "ies" },
        plan.webhooks.len(),
        plan.uses.len(),
        plan.sessions.len(),
        plan.settings.len(),
        match (plan.api_key.is_some(), plan.prowlarr_link_key.is_some()) {
            (true, true) => " and Prowlarr's API key and download-link key",
            (true, false) => " and Prowlarr's API key",
            (false, true) => " and Prowlarr's download-link key",
            (false, false) => "",
        },
    );
    for (name, value) in &plan.settings {
        let later = if name.live() { "" } else { " (from dredgr's next start)" };
        out.push_str(&format!("  {} = {}{later}\n", name.key(), name.shown(value)));
    }
    if plan.user.is_some() {
        out.push_str("  the web interface's user: Prowlarr's, signing in with the same password (rehashed at the first sign-in)\n");
    }
    let mut lines = |outcome: Outcome, head: &str| {
        let of: Vec<&Note> = notes.iter().filter(|n| n.outcome == outcome).collect();
        if !of.is_empty() {
            out.push_str(head);
            for n in of {
                out.push_str(&format!("  {}: {}\n", n.subject, n.why));
            }
        }
    };
    lines(Outcome::Changed, "Imported with a difference:\n");
    lines(Outcome::NotImported, "Not imported:\n");
    out
}

/// Where an import's indexers that lack their definition send it for them: the
/// source (`definitionsUrl`; empty: none) and the transport, as [`values_after`] says.
pub fn source_for(current: &crate::settings::Settings, plan: &Plan) -> (String, crate::transport::Transport) {
    let v = values_after(current, plan);
    let via = crate::transport::Transport::default()
        .validating(v.certificate_validation)
        .globally(crate::proxy::Shared::from(v.global_proxy));
    (v.definitions_url, via)
}

/// The settings dredgr runs with once `plan` is in: those given at start where they are set,
/// else the backup's, else `current`'s (also where the settings refuse the backup's value).
pub fn values_after(current: &crate::settings::Settings, plan: &Plan) -> crate::settings::Values {
    let mut s = current.clone();
    for (name, value) in &plan.settings {
        if !s.source(*name).fixed() {
            let _ = s.set(*name, value, crate::settings::Source::Api);
        }
    }
    s.values
}

/// What the import does about the backup's indexers that lacked their definition once the
/// sources were asked: `asked` the sources that failed, each with why (None: no source set),
/// `still` the indexers lacking theirs after, `setting` how the user names the sources, `custom`
/// the custom folder. A failed download while some still lack theirs refuses the whole import
/// (Err, saying which indexers and how to go on): imported without them, they could not be
/// imported later, as an import goes only into an empty dredgr. Else the report's note on those
/// still lacking, if any (the plan notes each).
pub fn lacking_outcome(
    still: &[Lacking],
    url: &str,
    asked: Option<Vec<String>>,
    setting: &str,
    custom: &std::path::Path,
) -> Result<Option<Note>, String> {
    let add = format!("put their files into {} and add those indexers through the API", custom.display());
    let why = match asked {
        Some(failed) if !failed.is_empty() && !still.is_empty() => {
            let why = failed.join("; ");
            let list: Vec<String> =
                still.iter().map(|l| format!("indexer {} ({}): {}", l.indexer, l.name, l.definition)).collect();
            return Err(format!(
                "{} indexer(s) of the backup run on definitions dredgr does not have yet ({}), and downloading the definitions failed: {why}. Nothing was imported: import again once the source answers, or set {setting} to \"\" to import without those indexers.",
                still.len(),
                list.join(", ")
            ));
        }
        _ if still.is_empty() => return Ok(None),
        None => format!(
            "no source of definitions is set ({setting} is empty), so none were downloaded for the {} indexer(s) that lack theirs: {add}, or set a source before importing",
            still.len()
        ),
        Some(_) => format!(
            "{url}, asked just now, holds none for the {} indexer(s) that lack theirs (Prowlarr ran a definition its source has since dropped, or one of its own): {add}",
            still.len()
        ),
    };
    Ok(Some(Note { subject: "definitions".into(), outcome: Outcome::NotImported, why }))
}

/// `dredgr import <backup.zip> --config <file>`: read the backup, plan it against the
/// definitions `config` offers (downloaded first when its indexers lack some and a source is set),
/// write it into the store of `config`'s data directory (dredgr stopped: a running one
/// holds the store) and give the report. `now`: unix seconds.
pub async fn command(
    config: &crate::config::ServiceConfig,
    backup: &std::path::Path,
    now: i64,
) -> Result<String, String> {
    if !config.indexers.is_empty() || !config.proxies.is_empty() {
        let what = if config.indexers.is_empty() { "proxies" } else { "indexers" };
        return Err(format!(
            "the config file lists {what}; an import goes into a dredgr without any: remove them from the file (or use another config file), then import again. Nothing was imported."
        ));
    }
    let bytes = std::fs::read(backup).map_err(|e| format!("{}: {e}", backup.display()))?;
    std::fs::create_dir_all(&config.data_dir).map_err(|e| format!("{}: {e}", config.data_dir.display()))?;
    let read = super::read(&bytes, &config.data_dir.join("prowlarr-import.db"))
        .map_err(|e| format!("{}: {e}", backup.display()))?;
    drop(bytes);
    let store = crate::store::Store::open(&config.data_dir).map_err(|e| e.to_string())?;
    let done = imported(config, &read, &store, now).await;
    store.close().await;
    done
}

async fn imported(
    config: &crate::config::ServiceConfig,
    read: &super::Backup,
    store: &crate::store::Store,
    now: i64,
) -> Result<String, String> {
    let (held, stored) =
        store.call(|c| Ok((held(c)?, crate::store::settings::load(c)?))).await.map_err(|e| e.to_string())?;
    if let Some(held) = held {
        return Err(Refused::NotEmpty(held).to_string());
    }
    let current = crate::settings::Settings::resolve(&config.settings(), &stored)?;
    let catalogue = crate::catalogue::Catalogue::new(config.definition_dirs(&current.values.definitions_url));
    let has = |id: &str| catalogue.find(id).is_some();
    let mut plan = super::plan::plan(read, |id| catalogue.find(id), now);
    let before = super::plan::lacking(read, &has);
    let mut lacking = None;
    if !before.is_empty() {
        let (url, via) = source_for(&current, &plan);
        let asked = if url.is_empty() {
            None
        } else {
            let mut failed = Vec::new();
            for (url, got) in crate::upstream::refresh_stopped(
                &via,
                &config.data_dir,
                &url,
                current.values.offer_blocklisted_definitions,
                now,
            )
            .await
            {
                match got {
                    Ok(crate::upstream::Done::Installed(i)) => crate::log!(
                        Info,
                        "definitions: {} from {url} ({} written, {} removed)",
                        i.files,
                        i.written,
                        i.removed
                    ),
                    Ok(crate::upstream::Done::Unchanged) => {}
                    Err(why) => failed.push(format!("{url}: {why}")),
                }
            }
            plan = super::plan::plan(read, |id| catalogue.find(id), now);
            Some(failed)
        };
        let still = super::plan::lacking(read, &has);
        lacking =
            lacking_outcome(&still, &url, asked, "definitions_url", &crate::config::custom_dir(&config.data_dir))?;
    }
    let mut notes = plan.notes.clone();
    notes.extend(lacking);
    notes.extend(file_wins(&plan, &config.settings(), config.api_key_given()));
    let text = report(&plan, &notes);
    store.call(move |c| Ok(apply(c, &plan, now))).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{IndexerConfig, Source};
    use crate::limits::Use;
    use crate::settings::Source as Given;
    use crate::store::Store;
    use crate::store::apps::{App, Entry, SyncProfile, key_digest};

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("dredgr-import-apply-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("dir");
        d
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime")
    }

    fn torznab(id: u32, name: &str, tags: Vec<u32>, profile: u32) -> IndexerConfig {
        let text = format!(
            r#"{{"id": {id}, "name": "{name}", "base_url": "https://{name}.example/", "torznab": {{"api_key": "k{id}"}}}}"#
        );
        let mut c: IndexerConfig = serde_json::from_str(&text).expect("config");
        c.source = Source::Api;
        c.tags = tags;
        c.sync_profile = profile;
        c
    }

    fn app(id: u32, name: &str, tags: Vec<u32>) -> App {
        App {
            id,
            name: name.into(),
            kind: crate::sync::AppKind::Sonarr,
            level: crate::sync::Level::Full,
            base_url: "http://sonarr:8989".into(),
            api_key: "sk".into(),
            dredgr_url: "http://dredgr:9696".into(),
            sync_categories: vec![5000],
            anime_categories: vec![],
            anime_standard_format_search: false,
            reject_blocklisted: true,
            tags,
        }
    }

    fn profile(id: u32, name: &str) -> SyncProfile {
        SyncProfile {
            id,
            name: name.into(),
            profile: crate::sync::Profile {
                rss: true,
                automatic: id.is_multiple_of(2),
                interactive: true,
                minimum_seeders: id,
            },
            indexers: Vec::new(),
        }
    }

    const GLOBAL: &str = r#"{"kind":"socks5","host":"10.0.0.9","port":1080,"username":"gu","password":"globalsecret","bypass":["*.lan"],"bypass_local":true}"#;

    fn http_proxy(id: u32, name: &str, tags: Vec<u32>) -> crate::proxy::Configured {
        let via = crate::proxy::Via::Proxy(crate::proxy::Proxy {
            kind: crate::proxy::Kind::Http,
            host: "proxy.lan".into(),
            port: 3128,
            username: "u".into(),
            password: "proxysecret".into(),
        });
        crate::proxy::Configured { id, name: name.into(), via, tags, indexers: Vec::new(), source: Source::Api }
    }

    fn hook(id: u32, name: &str) -> crate::store::webhooks::Webhook {
        crate::store::webhooks::Webhook {
            id,
            name: name.into(),
            url: "http://ntfy.lan/dredgr".into(),
            put: true,
            username: "hu".into(),
            password: "hooksecret".into(),
            on_health_issue: true,
            include_health_warnings: true,
            on_health_restored: false,
            on_grab: true,
            tags: Vec::new(),
        }
    }

    fn plan() -> Plan {
        Plan {
            api_key: Some("prowlarrkey".into()),
            prowlarr_link_key: Some("0123456789abcdef0123456789abcdef".into()),
            settings: vec![
                (Name::Listen, "0.0.0.0:9797".into()),
                (Name::CertificateValidation, "disabled".into()),
                (Name::GlobalProxy, GLOBAL.into()),
            ],
            proxies: vec![http_proxy(6, "P", vec![3])],
            tags: vec![(3, "tv".into()), (7, "movies".into())],
            profiles: vec![profile(1, "Standard"), profile(4, "Interactive")],
            indexers: vec![torznab(2, "a", vec![3], 4), torznab(9, "b", vec![], 1)],
            apps: vec![app(5, "Sonarr", vec![7])],
            entries: vec![(5, vec![Entry { entry: 40, indexer: 2, key: key_digest("prowlarrkey") }])],
            uses: vec![(2, Use::Query, 99_000), (9, Use::Grab, 99_500)],
            sessions: vec![(11, vec![("uid".into(), "7".into()), ("pass".into(), "secretpass".into())])],
            webhooks: vec![hook(4, "Ntfy")],
            user: Some(crate::auth::User::from_rows("RigUser".into(), USER_HASH).expect("a hash")),
            notes: Vec::new(),
        }
    }

    /// A 10,000-iteration hash as Prowlarr's `Users` row makes one (its 16-byte salt, 32 bytes).
    const USER_HASH: &str = "pbkdf2-sha512$10000$AAECAwQFBgcICQoLDA0ODw==$9Y/Jw5Xb6OcN6G98y/cDu9LoRae83Vo3TlUlULlXzZo=";

    #[test]
    fn a_plan_written_with_its_ids() {
        let d = dir("ids");
        let store = Store::open(&d).expect("open");
        let p = plan();
        let rt = rt();
        let q = p.clone();
        rt.block_on(store.call(|c| c.execute("INSERT INTO login_session (key, created, last_used, csrf, remember) VALUES (zeroblob(32), 1, 1, 'c', 0)", []))).expect("a session");
        rt.block_on(store.call(move |c| Ok(apply(c, &q, 100_000)))).expect("call").expect("applied");
        let (user, logins) = rt
            .block_on(store.call(|c| {
                Ok((
                    crate::store::settings::user(c)?,
                    c.query_row("SELECT count(*) FROM login_session", [], |r| r.get::<_, i64>(0))?,
                ))
            }))
            .expect("user");
        assert_eq!(
            (user, logins),
            (Some(("riguser".to_string(), USER_HASH.to_string())), 0),
            "the user lower-cased, its hash as Prowlarr's; no session left"
        );
        let (indexers, tags, profiles, apps, entries, uses, settings, key, later, (proxies, webhooks)) = rt
            .block_on(store.call(|c| {
                let later = crate::store::indexers::insert(c, &torznab(0, "c", vec![], 1))
                    .map_err(|e| rusqlite::Error::ToSqlConversionFailure(e.to_string().into()))?;
                let later_tag = crate::store::tags::add(c, "anime")?.id;
                let later_app = crate::store::apps::add_app(c, &app(0, "Other", vec![]))
                    .map_err(|e| rusqlite::Error::ToSqlConversionFailure(e.to_string().into()))?
                    .id;
                let later_profile = crate::store::apps::add_profile(c, &profile(0, "More"))
                    .map_err(|e| rusqlite::Error::ToSqlConversionFailure(e.to_string().into()))?
                    .id;
                let later_proxy = crate::store::proxies::add(c, &http_proxy(0, "Q", vec![]))
                    .map_err(|e| rusqlite::Error::ToSqlConversionFailure(e.to_string().into()))?
                    .id;
                let later_hook = crate::store::webhooks::save(c, &hook(0, "Other"), false)
                    .map_err(|e| rusqlite::Error::ToSqlConversionFailure(e.to_string().into()))?
                    .map_or(0, |w| w.id);
                Ok((
                    crate::store::indexers::load(c)?,
                    crate::store::tags::list(c)?,
                    crate::store::apps::profiles(c)?,
                    crate::store::apps::apps(c)?,
                    crate::store::apps::entries(c, 5)?,
                    crate::store::uses::load(c, 100_000)?,
                    crate::store::settings::load(c)?,
                    (crate::store::settings::api_key(c)?, crate::store::settings::prowlarr_link_key(c)?),
                    (later, later_tag, later_app, later_profile, later_proxy, later_hook),
                    (crate::store::proxies::load(c)?, crate::store::webhooks::all(c)?),
                ))
            }))
            .expect("read back");
        assert_eq!(indexers[..2], p.indexers[..]);
        assert_eq!(later, (10, 8, 6, 5, 7, 5), "what is added afterwards gets an id past Prowlarr's");
        assert_eq!(proxies[..1], p.proxies[..]);
        assert_eq!(webhooks[..1], p.webhooks[..], "with its password and every flag");
        assert_eq!(
            tags.iter()
                .map(|t| (t.id, t.label.as_str(), t.indexers.clone(), t.apps.clone()))
                .take(2)
                .collect::<Vec<_>>(),
            [(3, "tv", vec![2], vec![]), (7, "movies", vec![], vec![5])]
        );
        assert_eq!(
            profiles.iter().map(|p| (p.id, p.name.as_str(), p.profile, p.indexers.clone())).take(2).collect::<Vec<_>>(),
            [
                (1, "Standard", plan().profiles[0].profile, vec![9, 10]),
                (4, "Interactive", plan().profiles[1].profile, vec![2])
            ],
            "profile 1 replaced the default"
        );
        assert_eq!(apps[0], p.apps[0]);
        assert_eq!(entries, p.entries[0].1);
        assert_eq!(
            (
                uses.get(&2).map(|u| (u.queries.clone(), u.grabs.len())),
                uses.get(&9).map(|u| (u.queries.len(), u.grabs.clone()))
            ),
            (Some(([99_000].into(), 0)), Some((0, [99_500].into())))
        );
        assert_eq!(
            settings,
            [
                ("certificateValidation".to_string(), "disabled".to_string()),
                ("globalProxy".into(), GLOBAL.into()),
                ("listen".into(), "0.0.0.0:9797".into())
            ]
        );
        assert_eq!(
            (key.0.as_deref(), key.1.as_deref()),
            (Some("prowlarrkey"), Some("0123456789abcdef0123456789abcdef")),
            "the keys in their own rows"
        );
        let q = p.clone();
        let again = rt.block_on(store.call(move |c| Ok(apply(c, &q, 100_000)))).expect("call");
        let Err(Refused::NotEmpty(held)) = again else { panic!("{again:?}") };
        assert!(held.starts_with("indexers 2 (a), 9 (b), 10 (c); apps 5 (Sonarr), 6 (Other); tags 3 (tv), 7 (movies), 8 (anime); sync profiles 4 (Interactive), 5 (More); proxies 6 (P), 7 (Q); webhooks 4 (Ntfy), 5 (Other)"), "{held}");
        rt.block_on(store.close());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// An imported definition indexer's session is loaded by the next start (and the
    /// API's import, which reads the same way) as one the indexer saved: bound to it as stored;
    /// a Generic site's is not written.
    #[test]
    fn imported_sessions_are_loaded_by_the_next_start() {
        let d = dir("sessions");
        let store = Store::open(&d).expect("open");
        let rt = rt();
        let mut p = plan();
        let mut site = torznab(11, "site", vec![], 1);
        (site.torznab, site.definition, site.settings) =
            (None, Some(d.join("site.yml")), vec![("username".into(), "me".into()), ("password".into(), "pw".into())]);
        p.indexers.push(site.clone());
        p.sessions.push((2, vec![("generic".into(), "1".into())]));
        rt.block_on(store.call(move |c| Ok(apply(c, &p, 100_000)))).expect("call").expect("applied");
        let start =
            rt.block_on(store.call(|c| crate::store::read_start(c, &[], &[], 100_000))).expect("call").expect("start");
        assert_eq!(start.sessions.dropped, 0);
        assert_eq!(
            start.sessions.sessions.into_iter().collect::<Vec<_>>(),
            [(11, vec![("uid".to_string(), "7".to_string()), ("pass".into(), "secretpass".into())])]
        );
        let rows: i64 =
            rt.block_on(store.call(|c| c.query_row("SELECT count(*) FROM session", [], |r| r.get(0)))).expect("count");
        assert_eq!(rows, 1, "none for the Generic site");
        let changed_while_stopped = "other";
        site.settings[1].1 = changed_while_stopped.into();
        rt.block_on(store.call(move |c| {
            crate::store::indexers::update(c, &site)
                .map_err(|e| rusqlite::Error::ToSqlConversionFailure(e.to_string().into()))
        }))
        .expect("updated");
        let start =
            rt.block_on(store.call(|c| crate::store::read_start(c, &[], &[], 100_000))).expect("call").expect("start");
        assert!(
            start.sessions.sessions.is_empty() && start.sessions.dropped == 1,
            "a changed password drops the session"
        );
        rt.block_on(store.close());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn nothing_is_written_when_a_row_is_refused() {
        let d = dir("atomic");
        let store = Store::open(&d).expect("open");
        let rt = rt();
        let mut p = plan();
        let tag_the_plan_lacks = 99;
        p.apps[0].tags = vec![tag_the_plan_lacks];
        let r = rt.block_on(store.call(move |c| Ok(apply(c, &p, 100_000)))).expect("call");
        let Err(Refused::Store(why)) = r else { panic!("{r:?}") };
        assert!(why.starts_with("app 5 (Sonarr): no tag has the id 99"), "{why}");
        let left = rt
            .block_on(store.call(|c| {
                Ok((
                    held(c)?,
                    crate::store::settings::api_key(c)?,
                    crate::store::settings::load(c)?,
                    crate::store::apps::profiles(c)?,
                ))
            }))
            .expect("read");
        assert_eq!((left.0, left.1, left.2), (None, None, vec![]));
        assert_eq!(left.3.iter().map(|p| (p.id, p.name.as_str())).collect::<Vec<_>>(), [(1, "Standard")]);
        assert_eq!(
            left.3[0].profile,
            crate::sync::Profile { rss: true, automatic: true, interactive: true, minimum_seeders: 1 }
        );
        rt.block_on(store.close());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_file_wins_and_the_report_says_so() {
        let p = plan();
        let file_global = r#"{"kind":"http","host":"p","port":8080,"username":"f","password":"filesecret"}"#;
        let given = [
            (Name::Listen, "0.0.0.0:9797".into(), Given::File),
            (Name::Listen, "127.0.0.1:9696".into(), Given::Flag),
            (Name::CertificateValidation, "disabled".into(), Given::File),
            (Name::GlobalProxy, file_global.into(), Given::Environment),
        ];
        let notes = file_wins(&p, &given, Some(("mine", Given::Environment)));
        assert_eq!(
            notes.iter().map(|n| n.subject.as_str()).collect::<Vec<_>>(),
            ["setting listen", "setting globalProxy", "API key"]
        );
        assert!(
            notes[0].why.ends_with("but --listen \"127.0.0.1:9696\" wins over it while it is set"),
            "the last one given wins: {}",
            notes[0].why
        );
        assert!(notes[1].why.contains("but DREDGR_GLOBAL_PROXY "), "{}", notes[1].why);
        assert!(
            notes[2].why.starts_with("Prowlarr's is stored, but DREDGR_API_KEY wins")
                && notes[2].why.ends_with("from Prowlarr carry Prowlarr's and answer 404"),
            "{}",
            notes[2].why
        );
        assert!(file_wins(&p, &[], Some(("prowlarrkey", Given::File))).is_empty());
        assert!(file_wins(&p, &given[1..2], None).iter().all(|n| n.subject != "API key"));
        let text = report(&p, &notes);
        assert!(text.starts_with("Imported: 2 indexer(s), 1 app(s) with 1 indexer entry in them, 2 tag(s), 2 sync profile(s), 1 proxy (a FlareSolverr counts as one), 1 webhook(s), 2 query and grab use(s) of the last day, 1 login session(s), 3 setting(s) and Prowlarr's API key and download-link key.\n  listen = 0.0.0.0:9797 (from dredgr's next start)\n  certificateValidation = disabled\n  globalProxy = {\"kind\":\"socks5\",\"host\":\"10.0.0.9\",\"port\":1080,\"username\":\"gu\",\"password\":\"********\",\"bypass\":[\"*.lan\"],\"bypass_local\":true}\n  the web interface's user: Prowlarr's, signing in with the same password (rehashed at the first sign-in)\nImported with a difference:\n  setting listen: "), "{text}");
        for secret in [
            "prowlarrkey",
            "0123456789abcdef0123456789abcdef",
            "globalsecret",
            "filesecret",
            "proxysecret",
            "secretpass",
            "hooksecret",
            "riguser",
            "AAECAwQFBgcICQoLDA0ODw",
            "9Y/Jw5Xb6OcN6G98",
        ] {
            assert!(!text.contains(secret), "{secret} in {text}");
        }
    }

    fn golden_backup() -> std::path::PathBuf {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        let pins = std::fs::read_to_string(format!("{root}/rig/pins.env")).expect("pins");
        let version = pins
            .lines()
            .find_map(|l| l.strip_prefix("PROWLARR_VERSION="))
            .expect("pinned")
            .trim()
            .trim_matches('"')
            .to_string();
        format!("{root}/verify/golden/prowlarr-{version}/import/backup.zip").into()
    }

    /// A Windows Prowlarr's backup, the recorded one as Prowlarr on Windows
    /// writes it: `config.xml` with CRLF lines (.NET's newline there) and a byte-order mark, a
    /// certificate and a backup folder under `C:\ProgramData\Prowlarr`. It imports exactly as the
    /// recorded one; nothing in it is a path dredgr maps (Prowlarr's folders stay Prowlarr's);
    /// the backup folder is reported as written, its `\` not doubled; the certificate's path
    /// never shown.
    #[test]
    fn a_windows_prowlarrs_backup_imports_as_the_same_on_linux() {
        let d = dir("windows-backup");
        let zip = std::fs::read(golden_backup()).expect("the recorded backup");
        let entries = super::super::zip::entries(&zip).expect("entries");
        let file = |name: &str| {
            super::super::zip::read(&zip, entries.iter().find(|e| e.name == name).expect(name), 1 << 30).expect(name)
        };
        let xml = String::from_utf8(file("config.xml")).expect("text");
        let cert = r"C:\ProgramData\Prowlarr\prowlarr-cert.pfx";
        let windows_xml = format!(
            "\u{feff}{}",
            xml.replace("<SslCertPath></SslCertPath>", &format!("<SslCertPath>{cert}</SslCertPath>"))
                .replace("<SslCertPath />", &format!("<SslCertPath>{cert}</SslCertPath>"))
                .replace('\n', "\r\n")
        );
        assert!(windows_xml.contains(cert), "the recorded config.xml has an empty SslCertPath");
        let db = d.join("prowlarr.db");
        std::fs::write(&db, file("prowlarr.db")).expect("db");
        let folder = r"C:\ProgramData\Prowlarr\Backups";
        {
            let c = crate::os::open_sqlite(&db).expect("open");
            c.execute("DELETE FROM Config WHERE Key = 'backupfolder'", []).expect("delete");
            c.execute("INSERT INTO Config (Key, Value) VALUES ('backupfolder', ?1)", [folder]).expect("insert");
        }
        let windows = super::super::zip::tests::archive(&[
            ("INFO", file("INFO")),
            ("prowlarr.db", std::fs::read(&db).expect("db")),
            ("config.xml", windows_xml.into_bytes()),
        ]);
        let read = |zip: &[u8], n: &str| super::super::read(zip, &d.join(n)).expect("read");
        let (linux, windows) = (read(&zip, "l.db"), read(&windows, "w.db"));
        assert_eq!(windows.config_xml.iter().find(|(k, _)| k == "SslCertPath").map(|(_, v)| v.as_str()), Some(cert));
        let planned = |b: &super::super::Backup| super::super::plan::plan(b, |_| None, 1_800_000_000);
        let (linux, windows) = (planned(&linux), planned(&windows));
        let (linux, windows) = (report(&linux, &linux.notes), report(&windows, &windows.notes));
        let line = format!("  backup folder: \"{folder}\" is Prowlarr's folder, its backups stay there");
        assert!(windows.lines().any(|l| l.starts_with(&line)), "{windows}");
        assert!(!windows.contains(r"\\") && !windows.contains("prowlarr-cert"), "{windows}");
        let other = |r: &str| -> Vec<String> {
            r.lines().filter(|l| !l.starts_with("  backup folder: ")).map(str::to_string).collect()
        };
        assert_eq!(other(&windows), other(&linux), "the backup folder's line the only one apart");
        assert_eq!(windows.lines().count(), linux.lines().count());
    }

    fn config_in(d: &std::path::Path, name: &str, extra: serde_json::Value) -> crate::config::ServiceConfig {
        let mut v = serde_json::json!({ "data_dir": d.join(name) });
        v.as_object_mut().expect("object").extend(extra.as_object().expect("object").clone());
        let file = d.join(format!("{name}.json"));
        std::fs::write(&file, v.to_string()).expect("config");
        crate::config::ServiceConfig::load(&file).expect("config loads")
    }

    fn stored_ids(data: &std::path::Path, rt: &tokio::runtime::Runtime) -> Vec<u32> {
        let st = Store::open(data).expect("open");
        let ids =
            rt.block_on(st.call(|c| crate::store::indexers::load(c))).expect("load").iter().map(|c| c.id).collect();
        rt.block_on(st.close());
        ids
    }

    /// `dredgr import` into a new data directory asks the source for the
    /// definitions its indexers lack first, through the config file's global proxy: a failing
    /// source refuses the import with nothing written, naming the indexers; a source serving
    /// them has them imported. With no source set, those indexers are not imported and the
    /// report says why.
    #[test]
    fn the_command_downloads_the_definitions_it_lacks_first() {
        use crate::upstream::tests::{DAY1, ok, source, status};
        let (d, rt) = (dir("lacking"), rt());
        let def = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs/dredgrbenchhtml.yml"))
            .expect("rig definition");
        let package = crate::import::zip::tests::archive(&[
            ("1337x.yml", &def),
            ("torrentleech.yml", &def),
            ("13city.yml", &def),
            ("0dayfiles-api.yml", &def),
        ]);
        let src =
            rt.block_on(source(
                move |n, _| if n == 0 { status("500 Internal Server Error", "") } else { ok(DAY1, &package) },
            ));
        let port: u16 = src
            .url
            .trim_start_matches("http://127.0.0.1:")
            .split('/')
            .next()
            .and_then(|p| p.parse().ok())
            .expect("port");
        let config = config_in(
            &d,
            "data",
            serde_json::json!({ "definitions_url": [src.url], "global_proxy": { "kind": "http", "host": "127.0.0.1", "port": port, "bypass_local": false } }),
        );
        let (backup, now) = (golden_backup(), 1_790_000_000);

        let refused = rt.block_on(command(&config, &backup, now)).expect_err("refused");
        assert!(refused.starts_with("4 indexer(s) of the backup run on definitions dredgr does not have yet (indexer 1 (1337x): 1337x, indexer 2 (TorrentLeech): torrentleech, indexer 3 (13City): 13city, indexer 4 (0DayFiles): 0dayfiles-api), and downloading the definitions failed: http://"), "{refused}");
        assert!(refused.ends_with(": answered 500. Nothing was imported: import again once the source answers, or set definitions_url to \"\" to import without those indexers."), "{refused}");
        assert_eq!(stored_ids(&config.data_dir, &rt), Vec::<u32>::new());

        let report = rt.block_on(command(&config, &backup, now)).expect("imported");
        assert!(
            !report.contains("is not among dredgr's definitions") && !report.contains("  definitions: "),
            "{report}"
        );
        let ids = stored_ids(&config.data_dir, &rt);
        assert!(ids.starts_with(&[1, 2, 3, 4]), "{ids:?}");
        let heads = src.heads.lock().expect("heads").clone();
        assert_eq!(heads.len(), 2, "{heads:?}");
        assert!(
            heads.iter().all(|h| h.starts_with(&format!("GET {} HTTP/1.1\r\n", src.url))),
            "through the proxy: {heads:?}"
        );
        assert_eq!(crate::upstream::read_meta(&config.data_dir, &src.url).map(|m| m.files), Some(4));

        let none = config_in(&d, "none", serde_json::json!({ "definitions_url": "" }));
        let report = rt.block_on(command(&none, &backup, now)).expect("imported");
        let custom = crate::config::custom_dir(&none.data_dir);
        assert!(report.contains(&format!("  definitions: no source of definitions is set (definitions_url is empty), so none were downloaded for the 4 indexer(s) that lack theirs: put their files into {} and add those indexers through the API, or set a source before importing\n", custom.display())), "{report}");
        assert!(
            report.contains("  indexer 1 (1337x): Prowlarr's definition \"1337x\" is not among dredgr's definitions\n"),
            "{report}"
        );
        assert!(!stored_ids(&none.data_dir, &rt).contains(&1));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The download an import asks for goes the way dredgr runs once the import is in: the
    /// backup's global proxy and certificate validation unless the config file sets its own.
    #[test]
    fn the_download_goes_as_after_the_import() {
        use crate::settings::{Name, Settings};
        let p = plan();
        let plain = Settings::resolve(&[], &[]).expect("defaults");
        let v = values_after(&plain, &p);
        assert_eq!(v.definitions_url, crate::upstream::DEFAULT_URL);
        assert_eq!(v.global_proxy, Some(crate::proxy::Global::from_text(GLOBAL).expect("global")));
        assert_eq!(v.certificate_validation, crate::tls::Validation::Disabled);
        let file_global = r#"{"kind":"http","host":"p","port":8080}"#;
        let file = Settings::resolve(
            &[
                (Name::GlobalProxy, file_global.into(), Given::File),
                (Name::CertificateValidation, "enabled".into(), Given::Environment),
                (Name::DefinitionsUrl, "http://mirror/p.zip".into(), Given::Flag),
            ],
            &[],
        )
        .expect("given");
        let v = values_after(&file, &p);
        assert_eq!(v.definitions_url, "http://mirror/p.zip");
        assert_eq!(v.global_proxy, Some(crate::proxy::Global::from_text(file_global).expect("global")));
        assert_eq!(v.certificate_validation, crate::tls::Validation::Enabled);
    }

    /// What is said about the indexers that lack their definition, by what the source did.
    #[test]
    fn lacking_definitions_reported_by_what_the_source_did() {
        let l = |id: u32, def: &str| Lacking { indexer: id, name: format!("n{id}"), definition: def.into() };
        let (before, custom) = (vec![l(1, "a"), l(2, "b")], std::path::Path::new("/d/definitions/custom"));
        assert_eq!(lacking_outcome(&[], "u", None, "s", custom), Ok(None));
        assert_eq!(lacking_outcome(&[], "u", Some(Vec::new()), "s", custom), Ok(None), "the source had them");
        assert_eq!(
            lacking_outcome(&[], "u", Some(vec!["u: answered 502".into()]), "s", custom),
            Ok(None),
            "another source had them"
        );
        let still = lacking_outcome(&before[1..], "http://src/p.zip", Some(Vec::new()), "s", custom)
            .expect("a note")
            .expect("noted");
        assert_eq!((still.subject.as_str(), still.outcome), ("definitions", Outcome::NotImported));
        assert!(
            still
                .why
                .starts_with("http://src/p.zip, asked just now, holds none for the 1 indexer(s) that lack theirs "),
            "{}",
            still.why
        );
        let failed = lacking_outcome(
            &before,
            "http://src/p.zip",
            Some(vec!["http://src/p.zip: answered 502".into()]),
            "s",
            custom,
        )
        .expect_err("refused");
        assert_eq!(
            failed,
            "2 indexer(s) of the backup run on definitions dredgr does not have yet (indexer 1 (n1): a, indexer 2 (n2): b), and downloading the definitions failed: http://src/p.zip: answered 502. Nothing was imported: import again once the source answers, or set s to \"\" to import without those indexers."
        );
        let none = lacking_outcome(&before, "", None, "s", custom).expect("a note").expect("noted");
        assert!(
            none.why.starts_with(
                "no source of definitions is set (s is empty), so none were downloaded for the 2 indexer(s) "
            ),
            "{}",
            none.why
        );
    }
}
