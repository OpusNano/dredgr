//! The indexers in the store.
//!
//! Indexers come from two places: the config file (the bench, the rig, the tests and people who
//! keep their setup in a file) and the API. The file is the authority for the
//! indexers it lists: at each start they are written to the store where they differ from it,
//! and those the file no longer lists are removed. Indexers added through the API belong to the
//! store; the file never changes them, and an id that is in both refuses the start rather than
//! overwrite one with the other.
//!
//! The configuration snapshot is built from what [`sync_file`] returns: every indexer in the
//! store, whichever side it came from.

use rusqlite::{Connection, Row, params};

use crate::config::{IndexerConfig, Source, TorznabConfig};

/// What [`sync_file`] did to the store.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct FileSync {
    /// The config file's indexers the store did not hold.
    pub added: usize,
    /// The config file's indexers the store held with different values.
    pub changed: usize,
    /// Indexers written from the file earlier that the file no longer lists.
    pub removed: usize,
}

impl FileSync {
    pub fn is_empty(&self) -> bool {
        *self == FileSync::default()
    }
}

/// Why the file's indexers could not be written; nothing was changed.
#[derive(Debug)]
pub enum SyncError {
    Sqlite(rusqlite::Error),
    /// An id the file lists belongs to an indexer added through the API (its name).
    TakenByApi {
        id: u32,
        name: String,
    },
    /// A value the store cannot hold as given.
    Invalid {
        id: u32,
        why: &'static str,
    },
    /// The indexer holds a tag id no tag has.
    UnknownTag(u32),
    /// The indexer names a sync profile there is none of.
    UnknownProfile(u32),
}

impl std::fmt::Display for SyncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SyncError::Sqlite(e) => write!(f, "store: {e}"),
            SyncError::TakenByApi { id, name } => write!(
                f,
                "indexer id {id} in the config file belongs to an indexer added through the API ({name:?}); give the file's indexer another id or delete the other one"
            ),
            SyncError::Invalid { id, why } => write!(f, "indexer {id} in the config file: {why}"),
            SyncError::UnknownTag(tag) => write!(f, "no tag has the id {tag}"),
            SyncError::UnknownProfile(p) => write!(f, "no sync profile has the id {p}"),
        }
    }
}

impl std::error::Error for SyncError {}

impl From<rusqlite::Error> for SyncError {
    fn from(e: rusqlite::Error) -> SyncError {
        SyncError::Sqlite(e)
    }
}

/// Write the config file's indexers to the store, in one transaction (nothing is written when
/// the store already holds them as they are), and return every indexer in the store in id order.
pub fn sync_file(conn: &mut Connection, file: &[IndexerConfig]) -> Result<(Vec<IndexerConfig>, FileSync), SyncError> {
    let tx = conn.transaction()?;
    let mut done = FileSync::default();
    // The file's ids are unique (`config`), and only the API's indexers hold tags, so a file
    // indexer's row compares as it is.
    let held = load(&tx)?;
    let (mut update, mut insert) = (None, None);
    for ix in file {
        if ix.source != Source::File {
            return Err(SyncError::Invalid { id: ix.id, why: "is not the config file's" });
        }
        if !ix.tags.is_empty() {
            return Err(SyncError::Invalid { id: ix.id, why: "holds tags (only the API's indexers do)" });
        }
        if ix.sync_profile != crate::store::apps::DEFAULT_PROFILE {
            return Err(SyncError::Invalid { id: ix.id, why: "names a sync profile (only the API's indexers do)" });
        }
        let row = Stored::of(ix)?;
        match held.binary_search_by_key(&ix.id, |h| h.id).map(|i| &held[i]) {
            Ok(other) if other.source != Source::File => {
                return Err(SyncError::TakenByApi { id: ix.id, name: other.name.clone() });
            }
            Ok(other) if other == ix => {}
            Ok(_) => {
                if update.is_none() {
                    update = Some(tx.prepare(UPDATE_FILE)?);
                }
                row.write(update.as_mut().expect("prepared just above"))?;
                done.changed += 1;
            }
            Err(_) => {
                if insert.is_none() {
                    insert = Some(tx.prepare(INSERT_FILE)?);
                }
                row.write(insert.as_mut().expect("prepared just above"))?;
                done.added += 1;
            }
        }
    }
    drop((update, insert));
    let listed: std::collections::HashSet<u32> = file.iter().map(|i| i.id).collect();
    let gone: Vec<u32> =
        held.iter().filter(|h| h.source == Source::File && !listed.contains(&h.id)).map(|h| h.id).collect();
    for id in &gone {
        tx.execute("DELETE FROM indexer WHERE id = ?1", [id])?;
    }
    done.removed = gone.len();
    let all = if done.is_empty() { held } else { load(&tx)? };
    tx.commit()?;
    Ok((all, done))
}

/// Add an indexer made through the API (`source` `api`) and return the id the store gave it: one
/// above every id it ever held, so a deleted indexer's id, which an app may still hold in a feed
/// URL, never reaches another indexer. `ix.id` is not read.
pub fn insert(conn: &mut Connection, ix: &IndexerConfig) -> Result<u32, SyncError> {
    let row = Stored::of(ix)?;
    let tx = conn.transaction()?;
    known_profile(&tx, ix.sync_profile)?;
    // The id is NULL in the statement (`?1` unused), so AUTOINCREMENT picks it.
    row.write(&mut tx.prepare("INSERT INTO indexer (id, name, kind, definition, base_url, settings, api_path, api_key, additional_parameters, request_timeout_s, sync_profile, enable, priority, minimum_seeders, seed_ratio, seed_time, pack_seed_time, prefer_magnet, query_limit, grab_limit, limits_unit, redirect, native, vip_expiration, source) VALUES (NULL, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, 'api')")?)?;
    // The table's CHECK keeps ids within u32; past the last one the insert fails instead.
    let id = u32::try_from(tx.last_insert_rowid())
        .map_err(|_| SyncError::Invalid { id: 0, why: "no indexer id is left" })?;
    write_tags(&tx, id, &ix.tags)?;
    tx.commit()?;
    Ok(id)
}

/// Add an imported indexer with the id it has (`ix.id`: Prowlarr's, which the
/// apps' feed URLs hold) as the API's, inside the caller's transaction. AUTOINCREMENT's counter
/// moves past it, so an indexer added later gets a higher id.
pub(crate) fn import(conn: &Connection, ix: &IndexerConfig) -> Result<(), SyncError> {
    let row = Stored::of(ix)?;
    known_profile(conn, ix.sync_profile)?;
    row.write(&mut conn.prepare("INSERT INTO indexer (id, name, kind, definition, base_url, settings, api_path, api_key, additional_parameters, request_timeout_s, sync_profile, enable, priority, minimum_seeders, seed_ratio, seed_time, pack_seed_time, prefer_magnet, query_limit, grab_limit, limits_unit, redirect, native, vip_expiration, source) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, 'api')")?)?;
    write_tags(conn, ix.id, &ix.tags)
}

/// Write `ix` over the API's indexer of its id. False when the store holds no indexer of that id
/// that the API made (the config file's are changed only in the file): nothing was
/// written.
pub fn update(conn: &mut Connection, ix: &IndexerConfig) -> Result<bool, SyncError> {
    let row = Stored::of(ix)?;
    let tx = conn.transaction()?;
    known_profile(&tx, ix.sync_profile)?;
    let n = row.write(&mut tx.prepare("UPDATE indexer SET name = ?2, kind = ?3, definition = ?4, base_url = ?5, settings = ?6, api_path = ?7, api_key = ?8, additional_parameters = ?9, request_timeout_s = ?10, sync_profile = ?11, enable = ?12, priority = ?13, minimum_seeders = ?14, seed_ratio = ?15, seed_time = ?16, pack_seed_time = ?17, prefer_magnet = ?18, query_limit = ?19, grab_limit = ?20, limits_unit = ?21, redirect = ?22, native = ?23, vip_expiration = ?24 WHERE id = ?1 AND source = 'api'")?)?;
    if n != 1 {
        return Ok(false);
    }
    tx.execute("DELETE FROM indexer_tag WHERE indexer = ?1", [ix.id])?;
    write_tags(&tx, ix.id, &ix.tags)?;
    tx.commit()?;
    Ok(true)
}

/// `profile` names a sync profile there is.
fn known_profile(conn: &Connection, profile: u32) -> Result<(), SyncError> {
    if crate::store::apps::profile_exists(conn, profile)? { Ok(()) } else { Err(SyncError::UnknownProfile(profile)) }
}

/// The tags indexer `id` holds, each of which must exist (a tag id no tag has is refused, not
/// kept as Prowlarr keeps it).
fn write_tags(conn: &Connection, id: u32, tags: &[u32]) -> Result<(), SyncError> {
    if let Some(tag) = crate::store::tags::unknown(conn, tags)? {
        return Err(SyncError::UnknownTag(tag));
    }
    let mut q = conn.prepare("INSERT OR IGNORE INTO indexer_tag (indexer, tag) VALUES (?1, ?2)")?;
    for tag in tags {
        q.execute([id, *tag])?;
    }
    Ok(())
}

/// Delete the API's indexer `id`, and its session and status with it. False when the store holds no
/// indexer of that id that the API made: nothing was deleted.
pub fn delete(conn: &mut Connection, id: u32) -> rusqlite::Result<bool> {
    Ok(conn.execute("DELETE FROM indexer WHERE id = ?1 AND source = 'api'", [id])? == 1)
}

/// [`delete`] of each of `ids` in one transaction: all of them or, when one fails, none. Whether
/// each was deleted, in order.
pub fn delete_all(conn: &mut Connection, ids: &[u32]) -> rusqlite::Result<Vec<bool>> {
    let tx = conn.transaction()?;
    let mut q = tx.prepare("DELETE FROM indexer WHERE id = ?1 AND source = 'api'")?;
    let done = ids.iter().map(|id| q.execute([id]).map(|n| n == 1)).collect::<rusqlite::Result<Vec<bool>>>()?;
    drop(q);
    tx.commit()?;
    Ok(done)
}

/// Every indexer in the store, in id order.
pub fn load(conn: &Connection) -> rusqlite::Result<Vec<IndexerConfig>> {
    let mut q = conn.prepare(&format!("SELECT {COLUMNS} FROM indexer ORDER BY id"))?;
    let mut all: Vec<IndexerConfig> = q.query_map([], |r| read(r, 0))?.collect::<rusqlite::Result<_>>()?;
    let mut q = conn.prepare("SELECT indexer, tag FROM indexer_tag ORDER BY indexer, tag")?;
    for pair in q.query_map([], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, u32>(1)?)))? {
        let (indexer, tag) = pair?;
        if let Ok(i) = all.binary_search_by_key(&indexer, |ix| ix.id) {
            all[i].tags.push(tag);
        }
    }
    Ok(all)
}

const UPDATE_FILE: &str = "UPDATE indexer SET name = ?2, kind = ?3, definition = ?4, base_url = ?5, settings = ?6, api_path = ?7, api_key = ?8, additional_parameters = ?9, request_timeout_s = ?10, sync_profile = ?11, enable = ?12, priority = ?13, minimum_seeders = ?14, seed_ratio = ?15, seed_time = ?16, pack_seed_time = ?17, prefer_magnet = ?18, query_limit = ?19, grab_limit = ?20, limits_unit = ?21, redirect = ?22, native = ?23, vip_expiration = ?24 WHERE id = ?1";
const INSERT_FILE: &str = "INSERT INTO indexer (id, name, kind, definition, base_url, settings, api_path, api_key, additional_parameters, request_timeout_s, sync_profile, enable, priority, minimum_seeders, seed_ratio, seed_time, pack_seed_time, prefer_magnet, query_limit, grab_limit, limits_unit, redirect, native, vip_expiration, source) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, 'file')";

const COLUMNS: &str = "id, name, kind, definition, base_url, settings, api_path, api_key, additional_parameters, request_timeout_s, source, sync_profile, enable, priority, minimum_seeders, seed_ratio, seed_time, pack_seed_time, prefer_magnet, query_limit, grab_limit, limits_unit, redirect, native, vip_expiration";

/// One indexer as its columns hold it.
struct Stored<'a> {
    ix: &'a IndexerConfig,
    kind: &'static str,
    definition: Option<&'a str>,
    settings: String,
    generic: Option<&'a TorznabConfig>,
    timeout: Option<i64>,
}

impl<'a> Stored<'a> {
    fn of(ix: &'a IndexerConfig) -> Result<Stored<'a>, SyncError> {
        let invalid = |why| SyncError::Invalid { id: ix.id, why };
        let (kind, generic) = match (&ix.definition, &ix.torznab, &ix.newznab, &ix.native) {
            (Some(_), None, None, None) => ("definition", None),
            (None, Some(t), None, None) => ("torznab", Some(t)),
            (None, None, Some(n), None) => ("newznab", Some(n)),
            (None, None, None, Some(_)) => ("native", None),
            _ => return Err(invalid("needs exactly one of a definition, torznab, newznab or native settings")),
        };
        let definition = ix
            .definition
            .as_deref()
            .map(|d| d.to_str().ok_or_else(|| invalid("the definition's path is not UTF-8")))
            .transpose()?;
        let timeout = ix
            .request_timeout_s
            .map(|s| i64::try_from(s).map_err(|_| invalid("request_timeout_s is too large")))
            .transpose()?;
        let settings = serde_json::to_string(&ix.settings).map_err(|_| invalid("the settings cannot be written"))?;
        if let Some(p) = ix.options.problem(kind == "newznab") {
            return Err(invalid(p.why));
        }
        Ok(Stored { ix, kind, definition, settings, generic, timeout })
    }

    /// The row through `q`, one of the statements below compiled ([`INSERT_FILE`] and
    /// [`UPDATE_FILE`] once for all of a file's indexers).
    fn write(&self, q: &mut rusqlite::Statement<'_>) -> rusqlite::Result<usize> {
        let g = self.generic;
        let o = &self.ix.options;
        q.execute(params![
            self.ix.id,
            self.ix.name,
            self.kind,
            self.definition,
            self.ix.base_url,
            self.settings,
            g.map(|g| &g.api_path),
            g.and_then(|g| g.api_key.as_ref()),
            g.and_then(|g| g.additional_parameters.as_ref()),
            self.timeout,
            // The default as NULL, as the rows from before migration 6 hold it.
            (self.ix.sync_profile != crate::store::apps::DEFAULT_PROFILE).then_some(self.ix.sync_profile),
            o.enable,
            o.priority,
            o.minimum_seeders,
            o.seed_ratio,
            o.seed_time_minutes,
            o.pack_seed_time_minutes,
            o.prefer_magnet_url,
            o.query_limit,
            o.grab_limit,
            o.limits_unit.word(),
            o.redirect,
            self.ix.native,
            o.vip_expiration
        ])
    }
}

/// An indexer from the row's columns from `at` on ([`COLUMNS`]' order).
fn read(r: &Row<'_>, at: usize) -> rusqlite::Result<IndexerConfig> {
    let bad = |i: usize, why: &str| {
        rusqlite::Error::FromSqlConversionFailure(at + i, rusqlite::types::Type::Text, why.into())
    };
    let kind: String = r.get(at + 2)?;
    let settings: String = r.get(at + 5)?;
    let settings: Vec<(String, String)> =
        serde_json::from_str(&settings).map_err(|_| bad(5, "settings are not a JSON array of [name, value] pairs"))?;
    let timeout: Option<i64> = r.get(at + 9)?;
    let source = match r.get::<_, String>(at + 10)?.as_str() {
        "file" => Source::File,
        "api" => Source::Api,
        _ => return Err(bad(10, "unknown source")),
    };
    let generic = || -> rusqlite::Result<TorznabConfig> {
        Ok(TorznabConfig { api_path: r.get(at + 6)?, api_key: r.get(at + 7)?, additional_parameters: r.get(at + 8)? })
    };
    let (definition, torznab, newznab, native) = match kind.as_str() {
        "definition" => (Some(std::path::PathBuf::from(r.get::<_, String>(at + 3)?)), None, None, None),
        "torznab" => (None, Some(generic()?), None, None),
        "newznab" => (None, None, Some(generic()?), None),
        "native" => (None, None, None, Some(r.get::<_, String>(at + 23)?)),
        _ => return Err(bad(2, "unknown indexer kind")),
    };
    Ok(IndexerConfig {
        id: r.get(at)?,
        name: r.get(at + 1)?,
        definition,
        torznab,
        native,
        newznab,
        base_url: r.get(at + 4)?,
        settings,
        request_timeout_s: timeout.map(|t| u64::try_from(t).map_err(|_| bad(9, "negative timeout"))).transpose()?,
        tags: Vec::new(),
        sync_profile: r.get::<_, Option<u32>>(at + 11)?.unwrap_or(crate::store::apps::DEFAULT_PROFILE),
        options: crate::config::IndexerOptions {
            enable: r.get(at + 12)?,
            priority: r.get(at + 13)?,
            minimum_seeders: r.get(at + 14)?,
            seed_ratio: r.get(at + 15)?,
            seed_time_minutes: r.get(at + 16)?,
            pack_seed_time_minutes: r.get(at + 17)?,
            prefer_magnet_url: r.get(at + 18)?,
            query_limit: r.get(at + 19)?,
            grab_limit: r.get(at + 20)?,
            limits_unit: match r.get::<_, String>(at + 21)?.as_str() {
                "hour" => crate::config::LimitsUnit::Hour,
                "day" => crate::config::LimitsUnit::Day,
                _ => return Err(bad(21, "unknown limits unit")),
            },
            redirect: r.get(at + 22)?,
            vip_expiration: r.get(at + 24)?,
        },
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{MIGRATIONS, Store};

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("dredgr-store-ix-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("dir");
        d
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime")
    }

    fn definition(id: u32, name: &str, settings: &[(&str, &str)]) -> IndexerConfig {
        IndexerConfig {
            id,
            name: name.into(),
            definition: Some(format!("/defs/{name}.yml").into()),
            torznab: None,
            native: None,
            newznab: None,
            base_url: format!("https://{name}.example/"),
            settings: settings.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            request_timeout_s: None,
            tags: Vec::new(),
            sync_profile: 1,
            options: Default::default(),
            source: Default::default(),
        }
    }

    fn generic(id: u32, newznab: bool) -> IndexerConfig {
        let g = TorznabConfig {
            api_path: "/api".into(),
            api_key: Some("k3y-secret".into()),
            additional_parameters: Some("&extended=1".into()),
        };
        IndexerConfig {
            id,
            name: format!("generic {id}"),
            definition: None,
            native: None,
            torznab: (!newznab).then(|| g.clone()),
            newznab: newznab.then_some(g),
            base_url: "http://site.example/".into(),
            settings: Vec::new(),
            request_timeout_s: Some(30),
            tags: Vec::new(),
            sync_profile: 1,
            options: Default::default(),
            source: Default::default(),
        }
    }

    fn sync(store: &Store, file: Vec<IndexerConfig>) -> Result<(Vec<IndexerConfig>, FileSync), SyncError> {
        rt().block_on(store.call(move |c| Ok(sync_file(c, &file)))).expect("store")
    }

    /// Every kind and every field comes back as written: settings in their order (a name may
    /// repeat), the generic sites' key and parameters, a fixed timeout, an absent one.
    #[test]
    fn the_file_indexers_are_stored_as_written() {
        let d = dir("roundtrip");
        let store = Store::open(&d).expect("open");
        let mut seeded = generic(3, false);
        seeded.options = crate::config::IndexerOptions {
            enable: false,
            priority: 50,
            minimum_seeders: Some(0),
            seed_ratio: Some(0.75),
            seed_time_minutes: Some(1),
            pack_seed_time_minutes: Some(2_147_483_647),
            prefer_magnet_url: true,
            query_limit: Some(1),
            grab_limit: Some(2_147_483_647),
            limits_unit: crate::config::LimitsUnit::Hour,
            redirect: Some(true),
            vip_expiration: Some("2027-02-28".into()),
        };
        let mut nzb = generic(12, true);
        nzb.options.priority = 1;
        nzb.options.query_limit = Some(100);
        let mut def = definition(
            7,
            "a",
            &[("username", "me"), ("password", "p\u{e4}ss \"x\""), ("sort", "seeders"), ("sort", "time")],
        );
        def.options.redirect = Some(false);
        let file = vec![def, seeded, nzb];
        let (all, done) = sync(&store, file.clone()).expect("sync");
        assert_eq!(done, FileSync { added: 3, changed: 0, removed: 0 });
        let mut want = file.clone();
        want.sort_by_key(|i| i.id);
        assert_eq!(all, want, "every indexer, in id order");
        rt().block_on(store.close());

        let store = Store::open(&d).expect("reopen");
        let changes_before: u64 = rt().block_on(store.call(|c| Ok(c.total_changes()))).expect("changes");
        let (all, done) = sync(&store, file).expect("sync again");
        assert!(done.is_empty(), "{done:?}");
        assert_eq!(all, want);
        let changes_after: u64 = rt().block_on(store.call(|c| Ok(c.total_changes()))).expect("changes");
        assert_eq!(changes_before, changes_after, "an unchanged file writes nothing");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A changed file: the changed indexer rewritten (even into another kind), a new one added, one
    /// it no longer lists removed; an indexer added through the API is never touched.
    #[test]
    fn the_file_wins_for_its_own_indexers_only() {
        let d = dir("changes");
        let store = Store::open(&d).expect("open");
        sync(&store, vec![definition(1, "a", &[]), definition(2, "b", &[("apikey", "old")]), generic(3, false)])
            .expect("first");
        rt().block_on(store.call(|c| c.execute("INSERT INTO indexer (id, name, kind, definition, base_url, source) VALUES (9, 'by api', 'definition', '/defs/x.yml', 'https://x.example/', 'api')", []))).expect("api row");

        let mut b = definition(2, "b", &[("apikey", "new")]);
        b.request_timeout_s = Some(5);
        let (all, done) = sync(&store, vec![definition(1, "a", &[]), b.clone(), generic(4, true)]).expect("second");
        assert_eq!(done, FileSync { added: 1, changed: 1, removed: 1 });
        assert_eq!(all.iter().map(|i| i.id).collect::<Vec<_>>(), [1, 2, 4, 9]);
        assert_eq!(all[1], b);
        assert_eq!((all[3].name.as_str(), all[3].source), ("by api", Source::Api));
        assert!(all[..3].iter().all(|i| i.source == Source::File));

        let (all, done) =
            sync(&store, vec![definition(1, "a", &[]), b.clone(), definition(4, "now a definition", &[])])
                .expect("third");
        assert_eq!(done, FileSync { added: 0, changed: 1, removed: 0 });
        assert_eq!(all[2], definition(4, "now a definition", &[]), "a kind changed in place");

        let (all, done) = sync(&store, Vec::new()).expect("empty");
        assert_eq!(done, FileSync { added: 0, changed: 0, removed: 3 });
        assert_eq!(all.iter().map(|i| i.id).collect::<Vec<_>>(), [9], "an empty file removes the file's indexers only");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A start whose file changed nothing returns its first read: the same list a full
    /// read gives, the API's indexers with their tags among it.
    #[test]
    fn a_file_that_changed_nothing_gives_what_the_store_holds() {
        let d = dir("unchanged");
        let store = Store::open(&d).expect("open");
        let file = vec![definition(1, "a", &[("apikey", "k")]), generic(3, true)];
        sync(&store, file.clone()).expect("first");
        rt().block_on(store.call(|c| {
            c.execute_batch("INSERT INTO tag (id, label) VALUES (1, 'one'), (2, 'two'); INSERT INTO indexer (id, name, kind, definition, base_url, source) VALUES (2, 'by api', 'definition', '/defs/x.yml', 'https://x.example/', 'api'); INSERT INTO indexer_tag (indexer, tag) VALUES (2, 2), (2, 1);")
        }))
        .expect("api row");
        let (all, done) = sync(&store, file).expect("again");
        assert!(done.is_empty(), "{done:?}");
        let full = rt().block_on(store.call(|c| load(c))).expect("load");
        assert_eq!(all, full);
        assert_eq!(
            all.iter().map(|i| (i.id, i.tags.clone())).collect::<Vec<_>>(),
            [(1, vec![]), (2, vec![1, 2]), (3, vec![])]
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// An id the API owns refuses the file's indexers whole: nothing of the file is written.
    #[test]
    fn an_id_taken_by_the_api_refuses_the_file() {
        let d = dir("taken");
        let store = Store::open(&d).expect("open");
        sync(&store, vec![definition(1, "a", &[])]).expect("first");
        rt().block_on(store.call(|c| c.execute("INSERT INTO indexer (id, name, kind, definition, base_url, source) VALUES (5, 'mine', 'definition', '/defs/x.yml', 'https://x.example/', 'api')", []))).expect("api row");
        let err = sync(&store, vec![definition(2, "new", &[]), definition(5, "clash", &[])]).expect_err("refused");
        assert!(matches!(&err, SyncError::TakenByApi { id: 5, name } if name == "mine"), "{err}");
        let all = rt().block_on(store.call(|c| load(c))).expect("load");
        assert_eq!(
            all.iter().map(|i| (i.id, i.name.as_str())).collect::<Vec<_>>(),
            [(1, "a"), (5, "mine")],
            "indexer 2 was not added"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The table refuses rows that mix the kinds' columns, so a bad write cannot be read back as
    /// another indexer; an id deleted is not given out again.
    #[test]
    fn the_table_keeps_its_rules() {
        let d = dir("rules");
        let store = Store::open(&d).expect("open");
        let bad = [
            "INSERT INTO indexer (name, kind, base_url, source) VALUES ('no file', 'definition', 'u', 'api')",
            "INSERT INTO indexer (name, kind, definition, base_url, source) VALUES ('file on torznab', 'torznab', '/d.yml', 'u', 'api')",
            "INSERT INTO indexer (name, kind, base_url, source) VALUES ('torznab without path', 'torznab', 'u', 'api')",
            "INSERT INTO indexer (name, kind, definition, base_url, api_key, source) VALUES ('key on a definition', 'definition', '/d.yml', 'u', 'k', 'api')",
            "INSERT INTO indexer (name, kind, definition, base_url, source) VALUES ('source', 'definition', '/d.yml', 'u', 'elsewhere')",
            "INSERT INTO indexer (name, kind, definition, base_url, request_timeout_s, source) VALUES ('timeout', 'definition', '/d.yml', 'u', -1, 'api')",
            "INSERT INTO indexer (id, name, kind, definition, base_url, source) VALUES (4294967296, 'id', 'definition', '/d.yml', 'u', 'api')",
            "INSERT INTO indexer (name, kind, definition, base_url, request_timeout_s, source) VALUES ('type', 'definition', '/d.yml', 'u', 'soon', 'api')",
            "INSERT INTO indexer (name, kind, definition, base_url, source, priority) VALUES ('priority', 'definition', '/d.yml', 'u', 'api', 0)",
            "INSERT INTO indexer (name, kind, definition, base_url, source, enable) VALUES ('enable', 'definition', '/d.yml', 'u', 'api', 2)",
            "INSERT INTO indexer (name, kind, definition, base_url, source, seed_ratio) VALUES ('ratio', 'definition', '/d.yml', 'u', 'api', 0.0)",
            "INSERT INTO indexer (name, kind, definition, base_url, source, seed_time) VALUES ('time', 'definition', '/d.yml', 'u', 'api', 0)",
            "INSERT INTO indexer (name, kind, definition, base_url, source, minimum_seeders) VALUES ('seeders', 'definition', '/d.yml', 'u', 'api', 2147483648)",
            "INSERT INTO indexer (name, kind, base_url, api_path, source, seed_ratio) VALUES ('nzb ratio', 'newznab', 'u', '/api', 'api', 1.0)",
            "INSERT INTO indexer (name, kind, base_url, api_path, source, pack_seed_time) VALUES ('nzb pack', 'newznab', 'u', '/api', 'api', 5)",
            "INSERT INTO indexer (name, kind, base_url, api_path, source, prefer_magnet) VALUES ('nzb magnet', 'newznab', 'u', '/api', 'api', 1)",
            "INSERT INTO indexer (name, kind, definition, base_url, source, query_limit) VALUES ('query limit', 'definition', '/d.yml', 'u', 'api', 0)",
            "INSERT INTO indexer (name, kind, definition, base_url, source, grab_limit) VALUES ('grab limit', 'definition', '/d.yml', 'u', 'api', 2147483648)",
            "INSERT INTO indexer (name, kind, definition, base_url, source, limits_unit) VALUES ('unit', 'definition', '/d.yml', 'u', 'api', 'week')",
            "INSERT INTO indexer (name, kind, definition, base_url, source, redirect) VALUES ('redirect', 'definition', '/d.yml', 'u', 'api', 2)",
            "INSERT INTO indexer (name, kind, base_url, api_path, source, redirect) VALUES ('nzb redirect off', 'newznab', 'u', '/api', 'api', 0)",
        ];
        for sql in bad {
            assert!(rt().block_on(store.call(move |c| c.execute(sql, []))).is_err(), "{sql}");
        }
        sync(&store, vec![definition(40, "a", &[])]).expect("file");
        sync(&store, Vec::new()).expect("removed");
        let id: i64 = rt().block_on(store.call(|c| {
            c.execute("INSERT INTO indexer (name, kind, definition, base_url, source) VALUES ('next', 'definition', '/d.yml', 'u', 'api')", [])?;
            Ok(c.last_insert_rowid())
        }))
        .expect("insert");
        assert_eq!(id, 41, "id 40 is not given again");
        let version: i64 =
            rt().block_on(store.call(|c| c.pragma_query_value(None, "user_version", |r| r.get(0)))).expect("version");
        assert_eq!(version, MIGRATIONS.len() as i64);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A store from before migration 7: its indexers, Newznab ones too, come back with
    /// the default options (enabled, priority 25, nothing set, no limits, a day: migration 8
    /// too; redirect unset: migration 9), and the new columns' rules hold for the rows it had.
    #[test]
    fn indexers_from_before_have_the_default_options() {
        let d = dir("migrate7");
        let path = d.join(crate::store::FILE_NAME);
        let old = Store::open_with(&path, &MIGRATIONS[..6]).expect("v6");
        rt().block_on(old.call(|c| {
            c.execute("INSERT INTO indexer (id, name, kind, base_url, api_path, source) VALUES (3, 'tz', 'torznab', 'http://x/', '/api', 'api')", [])?;
            c.execute("INSERT INTO indexer (id, name, kind, base_url, api_path, source) VALUES (4, 'nz', 'newznab', 'http://y/', '/api', 'api')", [])
        }))
        .expect("rows");
        rt().block_on(old.close());
        let store = Store::open(&d).expect("v7");
        let all = rt().block_on(store.call(|c| load(c))).expect("load");
        assert_eq!(
            all.iter().map(|i| (i.id, i.options.clone())).collect::<Vec<_>>(),
            [(3, crate::config::IndexerOptions::default()), (4, crate::config::IndexerOptions::default())]
        );
        assert!(
            rt().block_on(store.call(|c| c.execute("UPDATE indexer SET seed_ratio = 1.0 WHERE id = 4", []))).is_err(),
            "no seeding for nzb files"
        );
        assert!(
            rt().block_on(store.call(|c| c.execute("UPDATE indexer SET redirect = 0 WHERE id = 4", []))).is_err(),
            "nzb grabs redirected"
        );
        rt().block_on(store.close());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Migration 12: the indexer table made anew for native trackers keeps its rows,
    /// its id counter, and its indexers' sessions, status, tags and uses; a native indexer is
    /// stored and read back; the new rules hold.
    #[test]
    fn native_indexers_are_stored_and_migration_12_keeps_everything() {
        let d = dir("migrate12");
        let path = d.join(crate::store::FILE_NAME);
        let old = Store::open_with(&path, &MIGRATIONS[..11]).expect("v11");
        rt().block_on(old.call(|c| {
            c.execute_batch(
                "INSERT INTO indexer (id, name, kind, definition, base_url, source, priority) VALUES (7, 'def', 'definition', '/defs/a.yml', 'http://a/', 'api', 3);
                 INSERT INTO indexer (id, name, kind, base_url, api_path, api_key, source) VALUES (9, 'tz', 'torznab', 'http://t/', '/api', 'k', 'api');
                 DELETE FROM indexer WHERE id = 9;
                 INSERT INTO session (indexer, credentials, cookies, saved) VALUES (7, zeroblob(32), '[[\"a\",\"b\"]]', 5);
                 INSERT INTO indexer_status (indexer, level, disabled_until) VALUES (7, 2, 99);
                 INSERT INTO tag (id, label) VALUES (1, 'x');
                 INSERT INTO indexer_tag (indexer, tag) VALUES (7, 1);
                 INSERT INTO indexer_use (indexer, grab, at) VALUES (7, 1, 42);",
            )
        }))
        .expect("rows");
        rt().block_on(old.close());
        let store = Store::open(&d).expect("v12");
        let counts: (i64, i64, i64, i64, i64) = rt()
            .block_on(store.call(|c| c.query_row("SELECT (SELECT priority FROM indexer WHERE id = 7), (SELECT count(*) FROM session), (SELECT level FROM indexer_status), (SELECT count(*) FROM indexer_tag), (SELECT at FROM indexer_use)", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))))
            .expect("kept");
        assert_eq!(counts, (3, 1, 2, 1, 42));
        let mut az = definition(0, "az", &[("username", "u"), ("password", "p"), ("pid", "x")]);
        az.definition = None;
        az.native = Some("avistaz".into());
        az.source = Source::Api;
        let id = rt().block_on(store.call(move |c| Ok(insert(c, &az)))).expect("store").expect("insert");
        assert_eq!(id, 10, "the counter kept: 9 is never given again");
        let all = rt().block_on(store.call(|c| load(c))).expect("load");
        assert_eq!(
            (all[1].native.as_deref(), all[1].definition.as_ref(), all[1].settings.len()),
            (Some("avistaz"), None, 3)
        );
        for bad in [
            "INSERT INTO indexer (name, kind, base_url, source) VALUES ('n', 'native', 'u', 'api')",
            "INSERT INTO indexer (name, kind, base_url, native, api_path, source) VALUES ('n', 'native', 'u', 'avistaz', '/api', 'api')",
            "INSERT INTO indexer (name, kind, definition, base_url, native, source) VALUES ('n', 'definition', '/d.yml', 'u', 'avistaz', 'api')",
        ] {
            assert!(rt().block_on(store.call(move |c| c.execute(bad, []))).is_err(), "{bad}");
        }
        rt().block_on(store.close());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The API's indexers: ids above every id the store ever held, never given again
    /// after a delete; an update or delete reaches the API's indexers only; the file's sync
    /// leaves them as they are.
    #[test]
    fn the_apis_indexers_are_added_changed_and_deleted() {
        let d = dir("api");
        let store = Store::open(&d).expect("open");
        sync(&store, vec![definition(4, "file", &[])]).expect("file");
        type Change = Box<dyn FnOnce(&mut Connection) -> Result<bool, SyncError> + Send>;
        let call = |f: Change| rt().block_on(store.call(move |c| Ok(f(c)))).expect("store").expect("change");
        let add =
            |ix: IndexerConfig| rt().block_on(store.call(move |c| Ok(insert(c, &ix)))).expect("store").expect("insert");
        let mut a = definition(0, "a", &[("username", "me")]);
        a.source = Source::Api;
        assert_eq!(add(a.clone()), 5, "above the file's 4");
        let mut g = generic(0, true);
        g.source = Source::Api;
        assert_eq!(add(g.clone()), 6);

        let mut a5 = definition(5, "a again", &[("username", "you")]);
        a5.source = Source::Api;
        assert!(call(Box::new({
            let a5 = a5.clone();
            move |c| update(c, &a5)
        })));
        let mut f4 = definition(4, "file changed", &[]);
        f4.source = Source::Api;
        assert!(!call(Box::new(move |c| update(c, &f4))), "the file's indexer");
        let mut none = a5.clone();
        none.id = 77;
        assert!(!call(Box::new(move |c| update(c, &none))), "an id the store lacks");

        assert!(!call(Box::new(|c| Ok(delete(c, 4)?))), "the file's indexer");
        assert!(call(Box::new(|c| Ok(delete(c, 6)?))));
        assert!(!call(Box::new(|c| Ok(delete(c, 6)?))), "deleted once");
        assert_eq!(add(a.clone()), 7, "6 is not given again");

        let (all, _) = sync(&store, vec![definition(4, "file", &[])]).expect("file again");
        assert_eq!(
            all.iter().map(|i| (i.id, i.name.as_str(), i.source)).collect::<Vec<_>>(),
            [(4, "file", Source::File), (5, "a again", Source::Api), (7, "a", Source::Api)]
        );
        assert_eq!(all[1], a5);
        rt().block_on(store.close());
        let store = Store::open(&d).expect("reopen");
        let all = rt().block_on(store.call(|c| load(c))).expect("load");
        assert_eq!(all[1], a5);
        let _ = std::fs::remove_dir_all(&d);
    }
}
