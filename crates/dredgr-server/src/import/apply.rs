//! Applying an import's [`Plan`] to the store (IM-b2, D-192): everything in one transaction, or
//! nothing.
//!
//! - Only into a store without indexers, apps, tags, profiles or proxies of its own (the default
//!   profile aside, which Prowlarr's profile 1 replaces): an import makes dredgr what Prowlarr
//!   was, and Prowlarr's ids (which the apps' feed URLs and entries hold, and which choose the
//!   proxy that carries an indexer) cannot share a store with others. A store holding any is refused with what it holds; nothing is deleted.
//! - Every row keeps Prowlarr's id; indexers are the API's (`source` `api`), so the API can
//!   change them; the tables' AUTOINCREMENT counters move past the ids, so later additions get
//!   higher ones.
//! - Settings and the API key go into the store's `setting` table: the config file wins over
//!   them where it sets the same ([`file_wins`] says so in the report).

use rusqlite::Connection;

use super::plan::{Note, Outcome, Plan};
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
            Refused::NotEmpty(held) => write!(f, "dredgr already holds {held}; an import goes into a dredgr without any (a new data directory, or delete them first). Nothing was imported."),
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
    ] {
        let found = names(sql)?;
        if !found.is_empty() {
            parts.push(format!("{what} {}", found.join(", ")));
        }
    }
    Ok((!parts.is_empty()).then(|| parts.join("; ")))
}

/// Write `plan` into the store, in one transaction; `now` (unix seconds) bounds the uses kept.
/// Refused, with nothing written, when the store already holds indexers, apps, tags, profiles or
/// proxies of its own, or when a row is refused.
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
        crate::store::apps::import_profile(&tx, p).map_err(|e| sqlite(&format!("sync profile {} ({})", p.id, p.name), &e))?;
    }
    for p in &plan.proxies {
        crate::store::proxies::import(&tx, p).map_err(|e| sqlite(&format!("proxy {} ({})", p.id, p.name), &e))?;
    }
    for ix in &plan.indexers {
        crate::store::indexers::import(&tx, ix).map_err(|e| sqlite(&format!("indexer {} ({})", ix.id, ix.name), &e))?;
    }
    for a in &plan.apps {
        crate::store::apps::import_app(&tx, a).map_err(|e| sqlite(&format!("app {} ({})", a.id, a.name), &e))?;
    }
    for (app, entries) in &plan.entries {
        crate::store::apps::set_entries_in(&tx, *app, entries).map_err(|e| sqlite(&format!("app {app}'s entries"), &e))?;
    }
    crate::store::uses::write_in(&tx, &plan.uses, now).map_err(|e| sqlite("the last day's queries and grabs", &e))?;
    let mut settings: Vec<(&str, Option<String>)> = plan.settings.iter().map(|(n, v)| (n.key(), Some(v.clone()))).collect();
    if let Some(key) = &plan.api_key {
        settings.push((crate::store::settings::API_KEY, Some(key.clone())));
    }
    crate::store::settings::save_in(&tx, &settings).map_err(|e| sqlite("the settings", &e))?;
    tx.commit().map_err(|e| sqlite("committing", &e))
}

/// The report's lines for what the config file sets over the import: `file` the settings it
/// sets (name and value), `file_key` its `api_key`.
pub fn file_wins(plan: &Plan, file: &[(Name, String)], file_key: Option<&str>) -> Vec<Note> {
    let mut out = Vec::new();
    for (name, value) in &plan.settings {
        if let Some((_, theirs)) = file.iter().find(|(n, _)| n == name).filter(|(_, v)| v != value) {
            let (value, theirs) = (name.shown(value), name.shown(theirs));
            out.push(Note { subject: format!("setting {}", name.key()), outcome: Outcome::Changed, why: format!("Prowlarr's {value:?} is stored, but the config file's {} {theirs:?} wins over it while the file sets it", name.file_key()) });
        }
    }
    if let (Some(prowlarrs), Some(files)) = (plan.api_key.as_deref(), file_key)
        && prowlarrs != files
    {
        out.push(Note { subject: "API key".into(), outcome: Outcome::Changed, why: "Prowlarr's is stored, but the config file's api_key wins over it while the file sets it: the apps must send that one, and dredgr writes it into their entries at each app's first sync".into() });
    }
    out
}

/// The report as printed: what was imported, then each note.
pub fn report(plan: &Plan, notes: &[Note]) -> String {
    let entries: usize = plan.entries.iter().map(|(_, e)| e.len()).sum();
    let mut out = format!(
        "Imported: {} indexer(s), {} app(s) with {entries} indexer entr{} in them, {} tag(s), {} sync profile(s), {} prox{} (a FlareSolverr counts as one), {} query and grab use(s) of the last day, {} setting(s){}.\n",
        plan.indexers.len(),
        plan.apps.len(),
        if entries == 1 { "y" } else { "ies" },
        plan.tags.len(),
        plan.profiles.len(),
        plan.proxies.len(),
        if plan.proxies.len() == 1 { "y" } else { "ies" },
        plan.uses.len(),
        plan.settings.len(),
        if plan.api_key.is_some() { " and Prowlarr's API key" } else { "" },
    );
    for (name, value) in &plan.settings {
        let later = if name.live() { "" } else { " (from dredgr's next start)" };
        out.push_str(&format!("  {} = {}{later}\n", name.key(), name.shown(value)));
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

/// `dredgr import <backup.zip> --config <file>`: read the backup, plan it against the
/// definitions `config` offers, write it into the store of `config`'s data directory (dredgr
/// stopped: a running one holds the store) and give the report. `now`: unix seconds.
pub async fn command(config: &crate::config::ServiceConfig, backup: &std::path::Path, now: i64) -> Result<String, String> {
    if !config.indexers.is_empty() || !config.proxies.is_empty() {
        let what = if config.indexers.is_empty() { "proxies" } else { "indexers" };
        return Err(format!("the config file lists {what}; an import goes into a dredgr without any: remove them from the file (or use another config file), then import again. Nothing was imported."));
    }
    let bytes = std::fs::read(backup).map_err(|e| format!("{}: {e}", backup.display()))?;
    std::fs::create_dir_all(&config.data_dir).map_err(|e| format!("{}: {e}", config.data_dir.display()))?;
    let read = super::read(&bytes, &config.data_dir.join("prowlarr-import.db")).map_err(|e| format!("{}: {e}", backup.display()))?;
    let store = crate::store::Store::open(&config.data_dir).map_err(|e| e.to_string())?;
    let catalogue = crate::catalogue::Catalogue::new(config.definition_dirs());
    let plan = super::plan::plan(&read, |id| catalogue.find(id), now);
    let mut notes = plan.notes.clone();
    notes.extend(file_wins(&plan, &config.settings(), config.api_key.as_deref()));
    let text = report(&plan, &notes);
    let applied = store.call(move |c| Ok(apply(c, &plan, now))).await;
    store.close().await;
    applied.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{IndexerConfig, Source};
    use crate::limits::Use;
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
        let text = format!(r#"{{"id": {id}, "name": "{name}", "base_url": "https://{name}.example/", "torznab": {{"api_key": "k{id}"}}}}"#);
        let mut c: IndexerConfig = serde_json::from_str(&text).expect("config");
        c.source = Source::Api;
        c.tags = tags;
        c.sync_profile = profile;
        c
    }

    fn app(id: u32, name: &str, tags: Vec<u32>) -> App {
        App { id, name: name.into(), kind: crate::sync::AppKind::Sonarr, level: crate::sync::Level::Full, base_url: "http://sonarr:8989".into(), api_key: "sk".into(), dredgr_url: "http://dredgr:9696".into(), sync_categories: vec![5000], anime_categories: vec![], anime_standard_format_search: false, reject_blocklisted: true, tags }
    }

    fn profile(id: u32, name: &str) -> SyncProfile {
        SyncProfile { id, name: name.into(), profile: crate::sync::Profile { rss: true, automatic: id.is_multiple_of(2), interactive: true, minimum_seeders: id }, indexers: Vec::new() }
    }

    const GLOBAL: &str = r#"{"kind":"socks5","host":"10.0.0.9","port":1080,"username":"gu","password":"globalsecret","bypass":["*.lan"],"bypass_local":true}"#;

    fn http_proxy(id: u32, name: &str, tags: Vec<u32>) -> crate::proxy::Configured {
        let via = crate::proxy::Via::Proxy(crate::proxy::Proxy { kind: crate::proxy::Kind::Http, host: "proxy.lan".into(), port: 3128, username: "u".into(), password: "proxysecret".into() });
        crate::proxy::Configured { id, name: name.into(), via, tags, indexers: Vec::new(), source: Source::Api }
    }

    fn plan() -> Plan {
        Plan {
            api_key: Some("prowlarrkey".into()),
            settings: vec![(Name::Listen, "0.0.0.0:9797".into()), (Name::CertificateValidation, "disabled".into()), (Name::GlobalProxy, GLOBAL.into())],
            proxies: vec![http_proxy(6, "P", vec![3])],
            tags: vec![(3, "tv".into()), (7, "movies".into())],
            profiles: vec![profile(1, "Standard"), profile(4, "Interactive")],
            indexers: vec![torznab(2, "a", vec![3], 4), torznab(9, "b", vec![], 1)],
            apps: vec![app(5, "Sonarr", vec![7])],
            entries: vec![(5, vec![Entry { entry: 40, indexer: 2, key: key_digest("prowlarrkey") }])],
            uses: vec![(2, Use::Query, 99_000), (9, Use::Grab, 99_500)],
            notes: Vec::new(),
        }
    }

    #[test]
    fn a_plan_written_with_its_ids() {
        let d = dir("ids");
        let store = Store::open(&d).expect("open");
        let p = plan();
        let rt = rt();
        let q = p.clone();
        rt.block_on(store.call(move |c| Ok(apply(c, &q, 100_000)))).expect("call").expect("applied");
        let (indexers, tags, profiles, apps, entries, uses, settings, key, later, proxies) = rt
            .block_on(store.call(|c| {
                let later = crate::store::indexers::insert(c, &torznab(0, "c", vec![], 1)).map_err(|e| rusqlite::Error::ToSqlConversionFailure(e.to_string().into()))?;
                let later_tag = crate::store::tags::add(c, "anime")?.id;
                let later_app = crate::store::apps::add_app(c, &app(0, "Other", vec![])).map_err(|e| rusqlite::Error::ToSqlConversionFailure(e.to_string().into()))?.id;
                let later_profile = crate::store::apps::add_profile(c, &profile(0, "More")).map_err(|e| rusqlite::Error::ToSqlConversionFailure(e.to_string().into()))?.id;
                let later_proxy = crate::store::proxies::add(c, &http_proxy(0, "Q", vec![])).map_err(|e| rusqlite::Error::ToSqlConversionFailure(e.to_string().into()))?.id;
                Ok((
                    crate::store::indexers::load(c)?,
                    crate::store::tags::list(c)?,
                    crate::store::apps::profiles(c)?,
                    crate::store::apps::apps(c)?,
                    crate::store::apps::entries(c, 5)?,
                    crate::store::uses::load(c, 100_000)?,
                    crate::store::settings::load(c)?,
                    crate::store::settings::api_key(c)?,
                    (later, later_tag, later_app, later_profile, later_proxy),
                    crate::store::proxies::load(c)?,
                ))
            }))
            .expect("read back");
        // Every row with Prowlarr's id; what is added afterwards gets an id past them.
        assert_eq!(indexers[..2], p.indexers[..]);
        assert_eq!(later, (10, 8, 6, 5, 7));
        assert_eq!(proxies[..1], p.proxies[..]);
        assert_eq!(tags.iter().map(|t| (t.id, t.label.as_str(), t.indexers.clone(), t.apps.clone())).take(2).collect::<Vec<_>>(), [(3, "tv", vec![2], vec![]), (7, "movies", vec![], vec![5])]);
        // Profile 1 replaced the default; the indexers hold theirs.
        assert_eq!(profiles.iter().map(|p| (p.id, p.name.as_str(), p.profile, p.indexers.clone())).take(2).collect::<Vec<_>>(), [(1, "Standard", plan().profiles[0].profile, vec![9, 10]), (4, "Interactive", plan().profiles[1].profile, vec![2])]);
        assert_eq!(apps[0], p.apps[0]);
        assert_eq!(entries, p.entries[0].1);
        assert_eq!((uses.get(&2).map(|u| (u.queries.clone(), u.grabs.len())), uses.get(&9).map(|u| (u.queries.len(), u.grabs.clone()))), (Some(([99_000].into(), 0)), Some((0, [99_500].into()))));
        assert_eq!(settings, [("certificateValidation".to_string(), "disabled".to_string()), ("globalProxy".into(), GLOBAL.into()), ("listen".into(), "0.0.0.0:9797".into())]);
        assert_eq!(key.as_deref(), Some("prowlarrkey"));
        // A second import is refused: the store holds the first's rows; nothing changes.
        let q = p.clone();
        let again = rt.block_on(store.call(move |c| Ok(apply(c, &q, 100_000)))).expect("call");
        let Err(Refused::NotEmpty(held)) = again else { panic!("{again:?}") };
        assert!(held.starts_with("indexers 2 (a), 9 (b), 10 (c); apps 5 (Sonarr), 6 (Other); tags 3 (tv), 7 (movies), 8 (anime); sync profiles 4 (Interactive), 5 (More); proxies 6 (P), 7 (Q)"), "{held}");
        rt.block_on(store.close());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn nothing_is_written_when_a_row_is_refused() {
        let d = dir("atomic");
        let store = Store::open(&d).expect("open");
        let rt = rt();
        // The app holds a tag the plan does not bring: refused after the indexers were written.
        let mut p = plan();
        p.apps[0].tags = vec![99];
        let r = rt.block_on(store.call(move |c| Ok(apply(c, &p, 100_000)))).expect("call");
        let Err(Refused::Store(why)) = r else { panic!("{r:?}") };
        assert!(why.starts_with("app 5 (Sonarr): no tag has the id 99"), "{why}");
        let left = rt.block_on(store.call(|c| Ok((held(c)?, crate::store::settings::api_key(c)?, crate::store::settings::load(c)?, crate::store::apps::profiles(c)?)))).expect("read");
        assert_eq!((left.0, left.1, left.2), (None, None, vec![]));
        assert_eq!(left.3.iter().map(|p| (p.id, p.name.as_str())).collect::<Vec<_>>(), [(1, "Standard")]);
        assert_eq!(left.3[0].profile, crate::sync::Profile { rss: true, automatic: true, interactive: true, minimum_seeders: 1 });
        rt.block_on(store.close());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_file_wins_and_the_report_says_so() {
        let p = plan();
        let file_global = r#"{"kind":"http","host":"p","port":8080,"username":"f","password":"filesecret"}"#;
        let notes = file_wins(&p, &[(Name::Listen, "127.0.0.1:9696".into()), (Name::CertificateValidation, "disabled".into()), (Name::GlobalProxy, file_global.into())], Some("mine"));
        assert_eq!(notes.iter().map(|n| n.subject.as_str()).collect::<Vec<_>>(), ["setting listen", "setting globalProxy", "API key"]);
        assert!(file_wins(&p, &[], Some("prowlarrkey")).is_empty());
        let text = report(&p, &notes);
        assert!(text.starts_with("Imported: 2 indexer(s), 1 app(s) with 1 indexer entry in them, 2 tag(s), 2 sync profile(s), 1 proxy (a FlareSolverr counts as one), 2 query and grab use(s) of the last day, 3 setting(s) and Prowlarr's API key.\n  listen = 0.0.0.0:9797 (from dredgr's next start)\n  certificateValidation = disabled\n  globalProxy = {\"kind\":\"socks5\",\"host\":\"10.0.0.9\",\"port\":1080,\"username\":\"gu\",\"password\":\"********\",\"bypass\":[\"*.lan\"],\"bypass_local\":true}\nImported with a difference:\n  setting listen: "), "{text}");
        // No password or key in the report.
        for secret in ["prowlarrkey", "globalsecret", "filesecret", "proxysecret"] {
            assert!(!text.contains(secret), "{secret} in {text}");
        }
    }
}
