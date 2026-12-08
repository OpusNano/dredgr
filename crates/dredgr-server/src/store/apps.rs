//! Apps and sync profiles in the store: the apps dredgr keeps in step with its
//! indexers (Sonarr, Radarr), and the profiles that say which of an app's searches an indexer
//! serves (Prowlarr's "app profiles"). The sync itself is `crate::sync`; these are what it reads.
//!
//! Rules: names are unique ignoring letter case (Unicode's, checked here; the table's `NOCASE`
//! backs the ASCII part); the default profile (1) is never deleted, and an indexer that names
//! no profile has it; a profile an indexer holds is not deleted; an app's tags must exist, and a
//! tag an app holds is not deleted (`store::tags`). Deleting an app forgets its entries
//! (`app_entry`) but leaves them in the app, as Prowlarr does.

use rusqlite::{Connection, OptionalExtension as _, Row, params};

use crate::sync::{AppKind, Level, Profile};

/// The profile an indexer has unless it names another: Prowlarr's "Standard", made by the
/// migration and never deleted.
pub const DEFAULT_PROFILE: u32 = 1;

/// A sync profile and the indexers that hold it.
#[derive(Clone, Debug, PartialEq)]
pub struct SyncProfile {
    pub id: u32,
    pub name: String,
    pub profile: Profile,
    /// The indexers that hold it, by id (read only; not written).
    pub indexers: Vec<u32>,
}

/// An app as stored. `api_key` is the app's own (dredgr's requests to the app carry it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    pub id: u32,
    pub name: String,
    pub kind: AppKind,
    pub level: Level,
    pub base_url: String,
    pub api_key: String,
    /// dredgr's address as the app reaches it, without a trailing `/`.
    pub dredgr_url: String,
    pub sync_categories: Vec<u32>,
    /// Sonarr's anime categories; empty for Radarr.
    pub anime_categories: Vec<u32>,
    pub anime_standard_format_search: bool,
    pub reject_blocklisted: bool,
    /// Tag ids, ascending, each once.
    pub tags: Vec<u32>,
}

/// Why an app or a profile could not be written or deleted; nothing was changed.
#[derive(Debug)]
pub enum Error {
    Sqlite(rusqlite::Error),
    /// Another app, or another profile, has the name (its id).
    NameTaken(u32),
    /// No tag has this id.
    UnknownTag(u32),
    /// Indexers hold the profile (their ids).
    InUse(Vec<u32>),
    /// The default profile is never deleted.
    Default,
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Error {
        Error::Sqlite(e)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Sqlite(e) => write!(f, "{e}"),
            Error::NameTaken(id) => write!(f, "{id} has this name"),
            Error::UnknownTag(id) => write!(f, "no tag has the id {id}"),
            Error::InUse(ids) => write!(f, "indexers {ids:?} hold the profile"),
            Error::Default => write!(f, "the default profile is never deleted"),
        }
    }
}

/// The id of a row of `table` other than `id` named `name`, ignoring letter case.
fn taken(conn: &Connection, table: &str, id: u32, name: &str) -> rusqlite::Result<Option<u32>> {
    let want = name.to_lowercase();
    let mut q = conn.prepare(&format!("SELECT id, name FROM {table} WHERE id <> ?1"))?;
    let rows = q.query_map([id], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, String>(1)?)))?;
    for row in rows {
        let (other, name) = row?;
        if name.to_lowercase() == want {
            return Ok(Some(other));
        }
    }
    Ok(None)
}

/// The id the last insert gave, within `u32` (the tables' CHECKs keep it so).
fn last_id(conn: &Connection) -> rusqlite::Result<u32> {
    u32::try_from(conn.last_insert_rowid())
        .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(0, conn.last_insert_rowid()))
}

const PROFILE_COLUMNS: &str = "id, name, rss, automatic, interactive, minimum_seeders";

fn read_profile(r: &Row<'_>) -> rusqlite::Result<SyncProfile> {
    Ok(SyncProfile {
        id: r.get(0)?,
        name: r.get(1)?,
        profile: Profile { rss: r.get(2)?, automatic: r.get(3)?, interactive: r.get(4)?, minimum_seeders: r.get(5)? },
        indexers: Vec::new(),
    })
}

/// Every profile, by id, with the indexers that hold it (an indexer naming none holds the
/// default).
pub fn profiles(conn: &Connection) -> rusqlite::Result<Vec<SyncProfile>> {
    let mut all: Vec<SyncProfile> = {
        let mut q = conn.prepare(&format!("SELECT {PROFILE_COLUMNS} FROM sync_profile ORDER BY id"))?;
        q.query_map([], read_profile)?.collect::<rusqlite::Result<_>>()?
    };
    let mut q = conn.prepare("SELECT id, coalesce(sync_profile, ?1) FROM indexer ORDER BY id")?;
    for pair in q.query_map([DEFAULT_PROFILE], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, u32>(1)?)))? {
        let (indexer, profile) = pair?;
        if let Ok(i) = all.binary_search_by_key(&profile, |p| p.id) {
            all[i].indexers.push(indexer);
        }
    }
    Ok(all)
}

pub fn profile(conn: &Connection, id: u32) -> rusqlite::Result<Option<SyncProfile>> {
    let Some(mut p) = conn
        .query_row(&format!("SELECT {PROFILE_COLUMNS} FROM sync_profile WHERE id = ?1"), [id], read_profile)
        .optional()?
    else {
        return Ok(None);
    };
    let mut q = conn.prepare("SELECT id FROM indexer WHERE coalesce(sync_profile, ?2) = ?1 ORDER BY id")?;
    p.indexers = q.query_map([id, DEFAULT_PROFILE], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    Ok(Some(p))
}

/// Add `p` (its id and indexers are not read) and return it as stored.
pub fn add_profile(conn: &mut Connection, p: &SyncProfile) -> Result<SyncProfile, Error> {
    let tx = conn.transaction()?;
    if let Some(other) = taken(&tx, "sync_profile", 0, &p.name)? {
        return Err(Error::NameTaken(other));
    }
    let f = &p.profile;
    tx.execute(
        "INSERT INTO sync_profile (name, rss, automatic, interactive, minimum_seeders) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![p.name, f.rss, f.automatic, f.interactive, f.minimum_seeders],
    )?;
    let id = last_id(&tx)?;
    let stored = profile(&tx, id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
    tx.commit()?;
    Ok(stored)
}

/// Write `p` over the profile of its id; None when there is none.
pub fn update_profile(conn: &mut Connection, p: &SyncProfile) -> Result<Option<SyncProfile>, Error> {
    let tx = conn.transaction()?;
    if !profile_exists(&tx, p.id)? {
        return Ok(None);
    }
    if let Some(other) = taken(&tx, "sync_profile", p.id, &p.name)? {
        return Err(Error::NameTaken(other));
    }
    let f = &p.profile;
    if tx.execute("UPDATE sync_profile SET name = ?2, rss = ?3, automatic = ?4, interactive = ?5, minimum_seeders = ?6 WHERE id = ?1", params![p.id, p.name, f.rss, f.automatic, f.interactive, f.minimum_seeders])? == 0 {
        return Ok(None);
    }
    let stored = profile(&tx, p.id)?;
    tx.commit()?;
    Ok(stored)
}

/// Delete the profile `id` if it is not the default and no indexer holds it. False when there
/// is no profile `id`.
pub fn delete_profile(conn: &mut Connection, id: u32) -> Result<bool, Error> {
    let tx = conn.transaction()?;
    let Some(p) = profile(&tx, id)? else { return Ok(false) };
    if id == DEFAULT_PROFILE {
        return Err(Error::Default);
    }
    if !p.indexers.is_empty() {
        return Err(Error::InUse(p.indexers));
    }
    tx.execute("DELETE FROM sync_profile WHERE id = ?1", [id])?;
    tx.commit()?;
    Ok(true)
}

pub(crate) fn profile_exists(conn: &Connection, id: u32) -> rusqlite::Result<bool> {
    conn.prepare("SELECT 1 FROM sync_profile WHERE id = ?1")?.exists([id])
}

const APP_COLUMNS: &str = "id, name, kind, level, base_url, api_key, dredgr_url, sync_categories, anime_categories, anime_standard_format_search, reject_blocklisted";

fn read_app(r: &Row<'_>) -> rusqlite::Result<App> {
    let bad =
        |i: usize, why: &str| rusqlite::Error::FromSqlConversionFailure(i, rusqlite::types::Type::Text, why.into());
    let kind: String = r.get(2)?;
    let kind = AppKind::ALL.into_iter().find(|k| k.word() == kind).ok_or_else(|| bad(2, "unknown app kind"))?;
    let level: String = r.get(3)?;
    let level = Level::ALL.into_iter().find(|l| l.word() == level).ok_or_else(|| bad(3, "unknown sync level"))?;
    let numbers = |i: usize| -> rusqlite::Result<Vec<u32>> {
        serde_json::from_str(&r.get::<_, String>(i)?).map_err(|_| bad(i, "not a JSON array of category numbers"))
    };
    Ok(App {
        id: r.get(0)?,
        name: r.get(1)?,
        kind,
        level,
        base_url: r.get(4)?,
        api_key: r.get(5)?,
        dredgr_url: r.get(6)?,
        sync_categories: numbers(7)?,
        anime_categories: numbers(8)?,
        anime_standard_format_search: r.get(9)?,
        reject_blocklisted: r.get(10)?,
        tags: Vec::new(),
    })
}

/// Every app, by id, with its tags.
pub fn apps(conn: &Connection) -> rusqlite::Result<Vec<App>> {
    let mut all: Vec<App> = {
        let mut q = conn.prepare(&format!("SELECT {APP_COLUMNS} FROM app ORDER BY id"))?;
        q.query_map([], read_app)?.collect::<rusqlite::Result<_>>()?
    };
    let mut q = conn.prepare("SELECT app, tag FROM app_tag ORDER BY app, tag")?;
    for pair in q.query_map([], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, u32>(1)?)))? {
        let (app, tag) = pair?;
        if let Ok(i) = all.binary_search_by_key(&app, |a| a.id) {
            all[i].tags.push(tag);
        }
    }
    Ok(all)
}

pub fn app(conn: &Connection, id: u32) -> rusqlite::Result<Option<App>> {
    let Some(mut a) =
        conn.query_row(&format!("SELECT {APP_COLUMNS} FROM app WHERE id = ?1"), [id], read_app).optional()?
    else {
        return Ok(None);
    };
    let mut q = conn.prepare("SELECT tag FROM app_tag WHERE app = ?1 ORDER BY tag")?;
    a.tags = q.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    Ok(Some(a))
}

/// Add `a` (its id is not read) and return it as stored.
pub fn add_app(conn: &mut Connection, a: &App) -> Result<App, Error> {
    write_app(conn, a, false).map(|stored| stored.expect("an insert gives the app"))
}

/// Write `a` over the app of its id; None when there is none.
pub fn update_app(conn: &mut Connection, a: &App) -> Result<Option<App>, Error> {
    write_app(conn, a, true)
}

fn write_app(conn: &mut Connection, a: &App, change: bool) -> Result<Option<App>, Error> {
    let tx = conn.transaction()?;
    if change && !tx.prepare("SELECT 1 FROM app WHERE id = ?1")?.exists([a.id])? {
        return Ok(None);
    }
    if let Some(other) = taken(&tx, "app", if change { a.id } else { 0 }, &a.name)? {
        return Err(Error::NameTaken(other));
    }
    if let Some(tag) = crate::store::tags::unknown(&tx, &a.tags)? {
        return Err(Error::UnknownTag(tag));
    }
    let json = |v: &[u32]| serde_json::to_string(v).expect("numbers are JSON");
    let values = params![
        a.id,
        a.name,
        a.kind.word(),
        a.level.word(),
        a.base_url,
        a.api_key,
        a.dredgr_url,
        json(&a.sync_categories),
        json(&a.anime_categories),
        a.anime_standard_format_search,
        a.reject_blocklisted
    ];
    let id = if change {
        let sql = "UPDATE app SET name = ?2, kind = ?3, level = ?4, base_url = ?5, api_key = ?6, dredgr_url = ?7, sync_categories = ?8, anime_categories = ?9, anime_standard_format_search = ?10, reject_blocklisted = ?11 WHERE id = ?1";
        if tx.execute(sql, values)? == 0 {
            return Ok(None);
        }
        tx.execute("DELETE FROM app_tag WHERE app = ?1", [a.id])?;
        a.id
    } else {
        // The id is NULL in the statement (`?1` unused), so AUTOINCREMENT picks it: an id is never
        // given again.
        tx.execute(
            &format!("INSERT INTO app ({APP_COLUMNS}) VALUES (NULL, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)"),
            values,
        )?;
        last_id(&tx)?
    };
    let mut q = tx.prepare("INSERT OR IGNORE INTO app_tag (app, tag) VALUES (?1, ?2)")?;
    for tag in &a.tags {
        q.execute([id, *tag])?;
    }
    drop(q);
    let stored = app(&tx, id)?;
    tx.commit()?;
    Ok(stored)
}

/// Delete the app `id` and what dredgr knows of its entries (the entries stay in the app).
/// False when there is no app `id`.
pub fn delete_app(conn: &mut Connection, id: u32) -> rusqlite::Result<bool> {
    Ok(conn.execute("DELETE FROM app WHERE id = ?1", [id])? == 1)
}

/// An indexer entry dredgr made or adopted in an app, as `app_entry` keeps it: the planner's
/// `known` pair and what dredgr last wrote as the entry's key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The entry's id in the app.
    pub entry: u64,
    pub indexer: u32,
    /// The SHA-256 of dredgr's API key last written into the entry ([`key_digest`]).
    pub key: [u8; 32],
}

/// The digest `app_entry` keeps of the key dredgr wrote into an entry (the key itself stays out
/// of the table).
pub fn key_digest(key: &str) -> [u8; 32] {
    let d = ring::digest::digest(&ring::digest::SHA256, key.as_bytes());
    d.as_ref().try_into().expect("SHA-256 is 32 bytes")
}

/// The entries dredgr knows in the app `app`, by entry id.
pub fn entries(conn: &Connection, app: u32) -> rusqlite::Result<Vec<Entry>> {
    let mut q = conn.prepare("SELECT entry, indexer, key FROM app_entry WHERE app = ?1 ORDER BY entry")?;
    q.query_map([app], |r| {
        let key: Vec<u8> = r.get(2)?;
        let key = key.try_into().map_err(|_| {
            rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Blob, "not 32 bytes".into())
        })?;
        // The table's CHECK keeps the entry id positive.
        Ok(Entry { entry: r.get::<_, i64>(0)?.unsigned_abs(), indexer: r.get(1)?, key })
    })?
    .collect()
}

/// Make `entries` what dredgr knows of the app `app`'s entries (each entry once); false, and
/// nothing written, when the app is gone (deleted while it was synced).
pub fn set_entries(conn: &mut Connection, app: u32, entries: &[Entry]) -> rusqlite::Result<bool> {
    let tx = conn.transaction()?;
    if !set_entries_in(&tx, app, entries)? {
        return Ok(false);
    }
    tx.commit()?;
    Ok(true)
}

/// [`set_entries`] inside the caller's transaction (an import's).
pub(crate) fn set_entries_in(conn: &Connection, app: u32, entries: &[Entry]) -> rusqlite::Result<bool> {
    if !conn.prepare("SELECT 1 FROM app WHERE id = ?1")?.exists([app])? {
        return Ok(false);
    }
    conn.execute("DELETE FROM app_entry WHERE app = ?1", [app])?;
    let mut q = conn.prepare("INSERT OR REPLACE INTO app_entry (app, entry, indexer, key) VALUES (?1, ?2, ?3, ?4)")?;
    for e in entries {
        let entry = i64::try_from(e.entry)
            .map_err(|_| rusqlite::Error::ToSqlConversionFailure("an entry id above 2^63".into()))?;
        q.execute(params![app, entry, e.indexer, &e.key[..]])?;
    }
    Ok(true)
}

/// Write an imported profile with its id, inside the caller's transaction:
/// Prowlarr's profile 1 over the default, the others added.
pub(crate) fn import_profile(conn: &Connection, p: &SyncProfile) -> Result<(), Error> {
    if let Some(other) = taken(conn, "sync_profile", p.id, &p.name)? {
        return Err(Error::NameTaken(other));
    }
    let f = &p.profile;
    let sql = if p.id == DEFAULT_PROFILE {
        "UPDATE sync_profile SET name = ?2, rss = ?3, automatic = ?4, interactive = ?5, minimum_seeders = ?6 WHERE id = ?1"
    } else {
        "INSERT INTO sync_profile (id, name, rss, automatic, interactive, minimum_seeders) VALUES (?1, ?2, ?3, ?4, ?5, ?6)"
    };
    conn.execute(sql, params![p.id, p.name, f.rss, f.automatic, f.interactive, f.minimum_seeders])?;
    Ok(())
}

/// Add an imported app with the id it has, inside the caller's transaction.
pub(crate) fn import_app(conn: &Connection, a: &App) -> Result<(), Error> {
    if let Some(other) = taken(conn, "app", a.id, &a.name)? {
        return Err(Error::NameTaken(other));
    }
    if let Some(tag) = crate::store::tags::unknown(conn, &a.tags)? {
        return Err(Error::UnknownTag(tag));
    }
    let json = |v: &[u32]| serde_json::to_string(v).expect("numbers are JSON");
    conn.execute(
        &format!("INSERT INTO app ({APP_COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)"),
        params![
            a.id,
            a.name,
            a.kind.word(),
            a.level.word(),
            a.base_url,
            a.api_key,
            a.dredgr_url,
            json(&a.sync_categories),
            json(&a.anime_categories),
            a.anime_standard_format_search,
            a.reject_blocklisted
        ],
    )?;
    let mut q = conn.prepare("INSERT OR IGNORE INTO app_tag (app, tag) VALUES (?1, ?2)")?;
    for tag in &a.tags {
        q.execute([a.id, *tag])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("dredgr-apps-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn sonarr(name: &str, tags: Vec<u32>) -> App {
        let (base, sync, anime) = AppKind::Sonarr.defaults();
        App {
            id: 0,
            name: name.into(),
            kind: AppKind::Sonarr,
            level: Level::Full,
            base_url: base.into(),
            api_key: "sonarr-k3y".into(),
            dredgr_url: "http://localhost:9696".into(),
            sync_categories: sync.to_vec(),
            anime_categories: anime.to_vec(),
            anime_standard_format_search: true,
            reject_blocklisted: false,
            tags,
        }
    }

    fn with_store(name: &str, work: impl FnOnce(&mut Connection) -> rusqlite::Result<()> + Send + 'static) {
        let d = dir(name);
        let store = Store::open(&d).expect("store");
        let rt = tokio::runtime::Builder::new_current_thread().build().expect("rt");
        rt.block_on(store.call(work)).expect("store work");
        rt.block_on(store.close());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The default profile is there from the migration, held by every indexer naming none, and
    /// never deleted; names are unique ignoring case (Unicode's too); a held profile is kept;
    /// ids are never given again.
    #[test]
    fn profiles_are_kept_by_their_rules() {
        with_store("profiles", |c| {
            let standard =
                SyncProfile { id: 1, name: "Standard".into(), profile: Profile::default(), indexers: vec![] };
            assert_eq!(profiles(c)?, std::slice::from_ref(&standard));
            c.execute("INSERT INTO indexer (id, name, kind, base_url, api_path, source) VALUES (5, 'a', 'torznab', 'http://x/', '/api', 'api')", [])?;
            assert_eq!(profile(c, 1)?.map(|p| p.indexers), Some(vec![5]));
            assert!(matches!(delete_profile(c, 1), Err(Error::Default)));
            let mut p = SyncProfile {
                id: 0,
                name: "Interactive".into(),
                profile: Profile { rss: false, automatic: false, interactive: true, minimum_seeders: 7 },
                indexers: vec![],
            };
            let made = add_profile(c, &p).expect("add");
            assert_eq!((made.id, &made.profile, &made.indexers), (2, &p.profile, &vec![]));
            p.name = "STANDARD".into();
            assert!(matches!(add_profile(c, &p), Err(Error::NameTaken(1))));
            p.name = "Ärger".into();
            add_profile(c, &p).expect("third");
            p.name = "ärger".into();
            assert!(matches!(add_profile(c, &p), Err(Error::NameTaken(3))), "Unicode case");
            p.id = 2;
            p.name = "Interactive only".into();
            assert_eq!(update_profile(c, &p).expect("update").map(|p| p.name), Some("Interactive only".into()));
            p.id = 9;
            assert!(update_profile(c, &p).expect("missing").is_none());
            c.execute("UPDATE indexer SET sync_profile = 2 WHERE id = 5", [])?;
            assert!(matches!(delete_profile(c, 2), Err(Error::InUse(ref ids)) if ids == &[5]));
            assert_eq!(
                profiles(c)?.iter().map(|p| (p.id, p.indexers.clone())).collect::<Vec<_>>(),
                [(1, vec![]), (2, vec![5]), (3, vec![])]
            );
            assert!(c.execute("DELETE FROM sync_profile WHERE id = 2", []).is_err(), "the table keeps a held profile");
            assert!(
                c.execute("UPDATE indexer SET sync_profile = 99 WHERE id = 5", []).is_err(),
                "the table refuses a missing profile"
            );
            assert!(profile_exists(c, 2)? && !profile_exists(c, 99)?);
            c.execute("DELETE FROM indexer WHERE id = 5", [])?;
            assert!(profile(c, 1)?.is_some_and(|p| p.indexers.is_empty()));
            assert!(matches!(delete_profile(c, 1), Err(Error::Default)), "not even when nothing holds it");
            assert!(delete_profile(c, 3).expect("free"));
            assert!(!delete_profile(c, 3).expect("gone"));
            p.name = "after".into();
            assert_eq!(add_profile(c, &p).expect("after").id, 4);
            Ok(())
        });
    }

    /// A store from before migration 6: its indexers have the default profile afterwards.
    #[test]
    fn indexers_from_before_have_the_default_profile() {
        let d = dir("migrate");
        let path = d.join(crate::store::FILE_NAME);
        let rt = tokio::runtime::Builder::new_current_thread().build().expect("rt");
        let old = Store::open_with(&path, &crate::store::MIGRATIONS[..5]).expect("v5");
        rt.block_on(old.call(|c| c.execute("INSERT INTO indexer (id, name, kind, base_url, api_path, source) VALUES (3, 'a', 'torznab', 'http://x/', '/api', 'api')", []))).expect("row");
        rt.block_on(old.close());
        let store = Store::open(&d).expect("v6");
        let (indexers, profiles) =
            rt.block_on(store.call(|c| Ok((crate::store::indexers::load(c)?, profiles(c)?)))).expect("read");
        assert_eq!(indexers.iter().map(|i| (i.id, i.sync_profile)).collect::<Vec<_>>(), [(3, DEFAULT_PROFILE)]);
        assert_eq!(profiles.iter().map(|p| (p.id, p.indexers.clone())).collect::<Vec<_>>(), [(1, vec![3])]);
        rt.block_on(store.close());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Migration 15: the app table made anew for Lidarr and Whisparr keeps its rows,
    /// its id counter and its apps' tags and entries; both kinds are stored and read back.
    #[test]
    fn migration_15_keeps_the_apps_and_takes_lidarr_and_whisparr() {
        let d = dir("migrate15");
        let path = d.join(crate::store::FILE_NAME);
        let rt = tokio::runtime::Builder::new_current_thread().build().expect("rt");
        let old = Store::open_with(&path, &crate::store::MIGRATIONS[..14]).expect("v14");
        rt.block_on(old.call(|c| {
            c.execute_batch("INSERT INTO tag (id, label) VALUES (1, 'tv');")?;
            add_app(c, &sonarr("Sonarr", vec![1])).expect("sonarr");
            add_app(c, &sonarr("Gone", vec![])).expect("gone");
            assert!(delete_app(c, 2)?);
            c.execute("INSERT INTO app_entry (app, entry, indexer, key) VALUES (1, 12, 5, zeroblob(32))", [])?;
            assert!(c.execute("INSERT INTO app (name, kind, level, base_url, api_key, dredgr_url, sync_categories, anime_categories, anime_standard_format_search, reject_blocklisted) VALUES ('L', 'lidarr', 'fullSync', 'u', 'k', 'u', '[]', '[]', 0, 0)", []).is_err());
            Ok(())
        }))
        .expect("rows");
        rt.block_on(old.close());
        let store = Store::open(&d).expect("v15");
        rt.block_on(store.call(|c| {
            let mut want = sonarr("Sonarr", vec![1]);
            want.id = 1;
            assert_eq!(apps(c)?, std::slice::from_ref(&want));
            assert_eq!(entries(c, 1)?.iter().map(|e| (e.entry, e.indexer)).collect::<Vec<_>>(), [(12, 5)]);
            assert!(matches!(crate::store::tags::delete(c, 1), Err(crate::store::tags::TagError::InUse { ref apps, .. }) if apps == &[1]), "the app's tag kept");
            for (n, kind) in [AppKind::Lidarr, AppKind::Whisparr].into_iter().enumerate() {
                let (base, sync, _) = kind.defaults();
                let a = App { kind, name: kind.name().into(), base_url: base.into(), sync_categories: sync.to_vec(), anime_categories: vec![], anime_standard_format_search: false, ..sonarr("x", vec![]) };
                let made = add_app(c, &a).expect("add");
                assert_eq!(made.id, 3 + n as u32, "the counter kept: 2 is never given again");
                assert_eq!(app(c, made.id)?, Some(made));
            }
            assert!(c.execute("UPDATE app SET kind = 'readarr' WHERE id = 1", []).is_err());
            assert!(delete_app(c, 1)?);
            let left: i64 = c.query_row("SELECT count(*) FROM app_entry", [], |r| r.get(0))?;
            assert_eq!(left, 0, "the entries still go with their app");
            Ok(())
        }))
        .expect("v15 work");
        rt.block_on(store.close());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Apps come back as written (categories, flags, tags sorted); names are unique; tags must
    /// exist and an app's tag is not deleted; deleting an app forgets its entries.
    #[test]
    fn apps_are_kept_with_their_tags_and_entries() {
        with_store("apps", |c| {
            c.execute_batch("INSERT INTO tag (id, label) VALUES (1, 'tv'), (2, 'anime');")?;
            let made = add_app(c, &sonarr("Sonarr", vec![2, 1])).expect("add");
            let mut want = sonarr("Sonarr", vec![1, 2]);
            want.id = 1;
            assert_eq!(made, want);
            assert!(matches!(add_app(c, &sonarr("SONARR", vec![])), Err(Error::NameTaken(1))));
            assert!(matches!(add_app(c, &sonarr("Other", vec![9])), Err(Error::UnknownTag(9))));
            let mut radarr = sonarr("Radarr", vec![]);
            radarr.kind = AppKind::Radarr;
            radarr.level = Level::AddOnly;
            radarr.anime_categories = vec![];
            radarr.sync_categories = vec![2000, 2040];
            radarr.reject_blocklisted = true;
            let radarr = add_app(c, &radarr).expect("radarr");
            assert_eq!(radarr.id, 2, "the failed adds took no id");
            assert_eq!(apps(c)?, [want.clone(), radarr.clone()]);
            assert!(
                matches!(crate::store::tags::delete(c, 2), Err(crate::store::tags::TagError::InUse { ref apps, .. }) if apps == &[1])
            );
            want.tags = vec![1];
            want.level = Level::Disabled;
            assert_eq!(update_app(c, &want).expect("update"), Some(want.clone()));
            assert!(crate::store::tags::delete(c, 2).expect("free now"));
            want.name = "Radarr".into();
            assert!(matches!(update_app(c, &want), Err(Error::NameTaken(2))));
            want.id = 9;
            assert!(update_app(c, &want).expect("missing, its name taken").is_none());
            c.execute("INSERT INTO app_entry (app, entry, indexer, key) VALUES (1, 12, 5, zeroblob(32))", [])?;
            assert!(
                c.execute("INSERT INTO app_entry (app, entry, indexer, key) VALUES (1, 13, 5, zeroblob(31))", [])
                    .is_err()
            );
            assert!(c.execute("UPDATE app SET kind = 'readarr' WHERE id = 1", []).is_err());
            assert!(delete_app(c, 1)?);
            assert!(!delete_app(c, 1)?);
            let entries: i64 = c.query_row("SELECT count(*) FROM app_entry", [], |r| r.get(0))?;
            assert_eq!(entries, 0);
            assert_eq!(app(c, 2)?, Some(radarr));
            Ok(())
        });
    }
}
