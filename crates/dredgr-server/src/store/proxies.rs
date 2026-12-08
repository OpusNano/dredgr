//! Proxies in the store (FlareSolverr among them): the config file's,
//! written from it at each start (it stays their authority, as for indexers), and the
//! API's. Which indexers a proxy
//! carries is `crate::proxy::Proxies::carrying`: by the tags it holds (`proxy_tag`), or for a
//! file's proxy by the indexers it names (`proxy.indexers`).

use rusqlite::{Connection, OptionalExtension as _, Row, params};

use crate::config::Source;
use crate::proxy::{Configured, Kind, Proxy, Via};

/// Why proxies could not be written; nothing was changed.
#[derive(Debug)]
pub enum Error {
    Sqlite(rusqlite::Error),
    /// The config file lists a proxy under the id of one added through the API.
    TakenByApi {
        id: u32,
        name: String,
    },
    /// Another proxy has the name (its id).
    NameTaken(u32),
    UnknownTag(u32),
    /// The proxy is the config file's: changed only there.
    File(u32),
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
            Error::TakenByApi { id, name } => write!(
                f,
                "the config file lists proxy {id}, but that id is the proxy {name:?} added through the API: give the file's proxy another id"
            ),
            Error::NameTaken(id) => write!(f, "proxy {id} has this name"),
            Error::UnknownTag(id) => write!(f, "no tag has the id {id}"),
            Error::File(id) => write!(f, "proxy {id} is the config file's"),
        }
    }
}

const COLUMNS: &str = "id, name, kind, host, port, username, password, indexers, source, url, timeout";

fn read(r: &Row<'_>) -> rusqlite::Result<Configured> {
    let kind: String = r.get(2)?;
    let indexers: Option<String> = r.get(7)?;
    let source: String = r.get(8)?;
    let bad =
        |i: usize, what: &str| rusqlite::Error::FromSqlConversionFailure(i, rusqlite::types::Type::Text, what.into());
    let via = if kind == crate::proxy::SOLVER_WORD {
        Via::Solver(crate::solver::Solver {
            url: r.get(9)?,
            timeout: std::time::Duration::from_secs(r.get::<_, u32>(10)?.into()),
        })
    } else {
        Via::Proxy(Proxy {
            kind: Kind::from_word(&kind).ok_or_else(|| bad(2, "not a proxy kind"))?,
            host: r.get(3)?,
            port: r.get(4)?,
            username: r.get(5)?,
            password: r.get(6)?,
        })
    };
    Ok(Configured {
        id: r.get(0)?,
        name: r.get(1)?,
        via,
        tags: Vec::new(),
        indexers: match indexers {
            Some(text) => serde_json::from_str(&text).map_err(|_| bad(7, "not a list of indexer ids"))?,
            None => Vec::new(),
        },
        source: if source == "file" { Source::File } else { Source::Api },
    })
}

/// Every proxy, by id, with its tags.
pub fn load(conn: &Connection) -> rusqlite::Result<Vec<Configured>> {
    let mut all: Vec<Configured> = {
        let mut q = conn.prepare(&format!("SELECT {COLUMNS} FROM proxy ORDER BY id"))?;
        q.query_map([], read)?.collect::<rusqlite::Result<_>>()?
    };
    let mut q = conn.prepare("SELECT proxy, tag FROM proxy_tag ORDER BY proxy, tag")?;
    for pair in q.query_map([], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, u32>(1)?)))? {
        let (proxy, tag) = pair?;
        if let Ok(i) = all.binary_search_by_key(&proxy, |p| p.id) {
            all[i].tags.push(tag);
        }
    }
    Ok(all)
}

pub fn get(conn: &Connection, id: u32) -> rusqlite::Result<Option<Configured>> {
    let Some(mut p) = conn.query_row(&format!("SELECT {COLUMNS} FROM proxy WHERE id = ?1"), [id], read).optional()?
    else {
        return Ok(None);
    };
    let mut q = conn.prepare("SELECT tag FROM proxy_tag WHERE proxy = ?1 ORDER BY tag")?;
    p.tags = q.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    Ok(Some(p))
}

/// The proxy of `name` (letter case aside) other than `id`, if any.
fn named(conn: &Connection, name: &str, id: u32) -> rusqlite::Result<Option<u32>> {
    conn.query_row("SELECT id FROM proxy WHERE name = ?1 COLLATE NOCASE AND id <> ?2", params![name, id], |r| r.get(0))
        .optional()
}

fn write_tags(conn: &Connection, id: u32, tags: &[u32]) -> Result<(), Error> {
    if let Some(t) = crate::store::tags::unknown(conn, tags)? {
        return Err(Error::UnknownTag(t));
    }
    conn.execute("DELETE FROM proxy_tag WHERE proxy = ?1", [id])?;
    let mut q = conn.prepare("INSERT INTO proxy_tag (proxy, tag) VALUES (?1, ?2)")?;
    for t in tags {
        q.execute(params![id, t])?;
    }
    Ok(())
}

/// The row's values: `?1` the id, then the columns of [`COLUMNS`] but the source, in order.
fn write(conn: &Connection, sql: &str, p: &Configured) -> rusqlite::Result<usize> {
    let indexers = (p.source == Source::File).then(|| serde_json::to_string(&p.indexers).expect("ids"));
    match &p.via {
        Via::Proxy(x) => conn.execute(
            sql,
            params![
                p.id,
                p.name,
                x.kind.word(),
                x.host,
                x.port,
                x.username,
                x.password,
                indexers,
                None::<String>,
                None::<u32>
            ],
        ),
        Via::Solver(s) => conn.execute(
            sql,
            params![
                p.id,
                p.name,
                crate::proxy::SOLVER_WORD,
                None::<String>,
                None::<u16>,
                "",
                "",
                indexers,
                s.url,
                u32::try_from(s.timeout.as_secs()).unwrap_or(u32::MAX)
            ],
        ),
    }
}

const UPDATE: &str = "UPDATE proxy SET name = ?2, kind = ?3, host = ?4, port = ?5, username = ?6, password = ?7, indexers = ?8, url = ?9, timeout = ?10 WHERE id = ?1";

/// What writing the config file's proxies changed.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct FileSync {
    pub added: usize,
    pub changed: usize,
    pub removed: usize,
}

/// Write the config file's proxies (checked by `ServiceConfig::load`) to the store: added,
/// changed or removed to match the file; the API's left alone. Then every proxy, by id.
pub fn sync_file(conn: &mut Connection, file: &[Configured]) -> Result<(Vec<Configured>, FileSync), Error> {
    let tx = conn.transaction()?;
    let mut done = FileSync::default();
    for p in file {
        let held = tx.query_row(&format!("SELECT {COLUMNS} FROM proxy WHERE id = ?1"), [p.id], read).optional()?;
        match held {
            Some(other) if other.source != Source::File => {
                return Err(Error::TakenByApi { id: p.id, name: other.name });
            }
            Some(other) if other == *p => {}
            held => {
                if let Some(other) = named(&tx, &p.name, p.id)? {
                    return Err(Error::NameTaken(other));
                }
                if held.is_some() {
                    write(&tx, UPDATE, p)?;
                    done.changed += 1;
                } else {
                    write(
                        &tx,
                        "INSERT INTO proxy (id, name, kind, host, port, username, password, indexers, url, timeout, source) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'file')",
                        p,
                    )?;
                    done.added += 1;
                }
            }
        }
    }
    let gone: Vec<u32> = {
        let mut q = tx.prepare("SELECT id FROM proxy WHERE source = 'file'")?;
        q.query_map([], |r| r.get(0))?
            .filter(|id| !id.as_ref().is_ok_and(|id| file.iter().any(|p| p.id == *id)))
            .collect::<rusqlite::Result<_>>()?
    };
    for id in &gone {
        tx.execute("DELETE FROM proxy WHERE id = ?1", [id])?;
    }
    done.removed = gone.len();
    let all = load(&tx)?;
    tx.commit()?;
    Ok((all, done))
}

/// What [`add`] (`p.id` 0) or [`update`] would refuse `p` for, its name taken or a tag
/// unknown, checked without writing (before the proxy's test).
pub fn check(conn: &Connection, p: &Configured) -> Result<(), Error> {
    if let Some(other) = named(conn, &p.name, p.id)? {
        return Err(Error::NameTaken(other));
    }
    match crate::store::tags::unknown(conn, &p.tags)? {
        Some(t) => Err(Error::UnknownTag(t)),
        None => Ok(()),
    }
}

/// Add a proxy made through the API; `p.id` is not read: the store gives one above every id it
/// ever held. The proxy as stored.
pub fn add(conn: &mut Connection, p: &Configured) -> Result<Configured, Error> {
    let tx = conn.transaction()?;
    if let Some(other) = named(&tx, &p.name, 0)? {
        return Err(Error::NameTaken(other));
    }
    let row = Configured { source: Source::Api, ..p.clone() };
    write(
        &tx,
        "INSERT INTO proxy (id, name, kind, host, port, username, password, indexers, url, timeout, source) VALUES (NULLIF(?1, 0), ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'api')",
        &Configured { id: 0, ..row },
    )?;
    // The table's CHECK keeps ids within u32; past the last one the insert fails instead.
    let id = u32::try_from(tx.last_insert_rowid())
        .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(0, tx.last_insert_rowid()))?;
    write_tags(&tx, id, &p.tags)?;
    let stored = get(&tx, id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
    tx.commit()?;
    Ok(stored)
}

/// Add an imported proxy with the id it has (Prowlarr's: the one of lowest id
/// carries an indexer) as the API's, inside the caller's transaction. AUTOINCREMENT's counter
/// moves past it, so a proxy added later gets a higher id.
pub(crate) fn import(conn: &Connection, p: &Configured) -> Result<(), Error> {
    if let Some(other) = named(conn, &p.name, p.id)? {
        return Err(Error::NameTaken(other));
    }
    let row = Configured { source: Source::Api, ..p.clone() };
    write(
        conn,
        "INSERT INTO proxy (id, name, kind, host, port, username, password, indexers, url, timeout, source) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'api')",
        &row,
    )?;
    write_tags(conn, p.id, &p.tags)
}

/// Change the API's proxy `p.id`; None when there is none.
pub fn update(conn: &mut Connection, p: &Configured) -> Result<Option<Configured>, Error> {
    let tx = conn.transaction()?;
    match get(&tx, p.id)? {
        None => return Ok(None),
        Some(held) if held.source == Source::File => return Err(Error::File(p.id)),
        Some(_) => {}
    }
    if let Some(other) = named(&tx, &p.name, p.id)? {
        return Err(Error::NameTaken(other));
    }
    write(&tx, UPDATE, &Configured { source: Source::Api, ..p.clone() })?;
    write_tags(&tx, p.id, &p.tags)?;
    let stored = get(&tx, p.id)?;
    tx.commit()?;
    Ok(stored)
}

/// Delete the API's proxy `id`. False when there is none.
pub fn delete(conn: &mut Connection, id: u32) -> Result<bool, Error> {
    let tx = conn.transaction()?;
    match get(&tx, id)? {
        None => return Ok(false),
        Some(held) if held.source == Source::File => return Err(Error::File(id)),
        Some(_) => {}
    }
    tx.execute("DELETE FROM proxy WHERE id = ?1", [id])?;
    tx.commit()?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;

    fn proxy(id: u32, name: &str, source: Source, indexers: &[u32]) -> Configured {
        Configured {
            id,
            name: name.into(),
            via: Via::Proxy(Proxy {
                kind: Kind::Socks5,
                host: "127.0.21.1".into(),
                port: 1080,
                username: "u".into(),
                password: "p".into(),
            }),
            tags: Vec::new(),
            indexers: indexers.to_vec(),
            source,
        }
    }

    fn solver(id: u32, name: &str, source: Source, indexers: &[u32]) -> Configured {
        let s =
            crate::solver::Solver { url: "http://127.0.22.1:8191/".into(), timeout: std::time::Duration::from_secs(5) };
        Configured { via: Via::Solver(s), ..proxy(id, name, source, indexers) }
    }

    /// A FlareSolverr is kept as a proxy: from the file and the API, its URL and
    /// timeout as written, changed to a proxy and back; the table refuses a solver with a
    /// host or without its URL, and a proxy with a URL.
    #[test]
    fn solvers_are_kept_among_the_proxies() {
        let d = std::env::temp_dir().join(format!("dredgr-proxies-solvers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let store = Store::open(&d).expect("store");
        let rt = tokio::runtime::Builder::new_current_thread().build().expect("rt");
        rt.block_on(store.call(|c| {
            let file = [solver(2, "Fs", Source::File, &[1]), proxy(3, "Three", Source::File, &[])];
            let (all, _) = sync_file(c, &file).expect("sync");
            assert_eq!(all, file.to_vec());
            let added = add(c, &solver(0, "Api", Source::Api, &[])).expect("add");
            assert_eq!((added.id, &added.via), (4, &solver(0, "", Source::Api, &[]).via));
            let changed = update(c, &Configured { name: "Api".into(), ..proxy(4, "", Source::Api, &[]) }).expect("update").expect("there");
            assert_eq!(changed.via, proxy(0, "", Source::Api, &[]).via);
            let back = update(c, &Configured { name: "Api".into(), ..solver(4, "", Source::Api, &[]) }).expect("update").expect("there");
            assert_eq!(back.via, solver(0, "", Source::Api, &[]).via);
            assert_eq!(load(c).expect("load").len(), 3);
            let insert = |values: &str| c.execute(&format!("INSERT INTO proxy (name, kind, host, port, username, password, url, timeout, source) VALUES ({values}, 'api')"), []);
            assert!(insert("'a', 'flaresolverr', NULL, NULL, '', '', 'http://s/', 60").is_ok());
            assert!(insert("'b', 'flaresolverr', 'h', 1, '', '', 'http://s/', 60").is_err(), "a host");
            assert!(insert("'c', 'flaresolverr', NULL, NULL, '', '', NULL, 60").is_err(), "no URL");
            assert!(insert("'d', 'flaresolverr', NULL, NULL, '', '', 'http://s/', 0").is_err(), "no timeout");
            assert!(insert("'e', 'http', 'h', 1, '', '', 'http://s/', NULL").is_err(), "a proxy with a URL");
            assert!(insert("'f', 'http', NULL, 1, '', '', NULL, NULL").is_err(), "a proxy without a host");
            Ok(())
        }))
        .expect("store work");
        rt.block_on(store.close());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A store from before migration 11 keeps its proxies, the tags they hold and the ids it
    /// gave (a deleted proxy's id is not given again).
    #[test]
    fn proxies_from_before_solvers_are_kept() {
        let d = std::env::temp_dir().join(format!("dredgr-proxies-migrate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let rt = tokio::runtime::Builder::new_current_thread().build().expect("rt");
        let old = Store::open_with(&d.join(crate::store::FILE_NAME), &crate::store::MIGRATIONS[..10]).expect("v10");
        rt.block_on(old.call(|c| {
            // As that version wrote it (today's `tags::add` reads tables it did not have).
            c.execute("INSERT INTO tag (label) VALUES ('vpn')", [])?;
            let tag = c.last_insert_rowid();
            c.execute("INSERT INTO proxy (name, kind, host, port, username, password, source) VALUES ('a', 'http', 'h', 1, '', '', 'api')", [])?;
            c.execute("INSERT INTO proxy (name, kind, host, port, username, password, source) VALUES ('b', 'socks5', 'h', 2, 'u', 'p', 'api')", [])?;
            c.execute("INSERT INTO proxy_tag (proxy, tag) VALUES (1, ?1)", [tag])?;
            c.execute("DELETE FROM proxy WHERE id = 2", [])
        }))
        .expect("v10 rows");
        rt.block_on(old.close());
        let store = Store::open(&d).expect("v11");
        rt.block_on(store.call(|c| {
            let all = load(c).expect("load");
            assert_eq!(all.iter().map(|p| (p.id, p.name.as_str(), p.tags.len())).collect::<Vec<_>>(), [(1, "a", 1)]);
            assert!(
                matches!(
                    crate::store::tags::delete(c, all[0].tags[0]),
                    Err(crate::store::tags::TagError::InUse { .. })
                ),
                "the tag still held"
            );
            assert_eq!(add(c, &solver(0, "s", Source::Api, &[])).expect("add").id, 3, "id 2 not given again");
            c.execute("DELETE FROM proxy WHERE id = 1", [])?;
            assert_eq!(
                c.query_row("SELECT count(*) FROM proxy_tag", [], |r| r.get::<_, i64>(0))?,
                0,
                "tags go with their proxy"
            );
            Ok(())
        }))
        .expect("v11 work");
        rt.block_on(store.close());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The file's proxies are written, changed and removed to match it, the API's left alone;
    /// API proxies get ids never given again, cannot take a file's id or name, and the file's
    /// are not changed or deleted through the API; tags must exist and keep a held tag.
    #[test]
    fn proxies_are_kept_from_the_file_and_the_api() {
        let d = std::env::temp_dir().join(format!("dredgr-proxies-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let store = Store::open(&d).expect("store");
        let rt = tokio::runtime::Builder::new_current_thread().build().expect("rt");
        rt.block_on(store.call(|c| {
            let file = [proxy(3, "Three", Source::File, &[1, 2]), proxy(7, "Seven", Source::File, &[])];
            let (all, done) = sync_file(c, &file).expect("sync");
            assert_eq!((all, done), (file.to_vec(), FileSync { added: 2, changed: 0, removed: 0 }));
            let (_, again) = sync_file(c, &file).expect("again");
            assert_eq!(again, FileSync::default(), "unchanged");
            let tag = crate::store::tags::add(c, "vpn").expect("tag");
            let mut api = proxy(0, "Api", Source::Api, &[]);
            api.tags = vec![tag.id];
            let added = add(c, &api).expect("add");
            assert_eq!((added.id, added.tags.clone(), added.source), (8, vec![tag.id], Source::Api), "above every id held");
            assert!(matches!(add(c, &proxy(0, "three", Source::Api, &[])), Err(Error::NameTaken(3))), "names are unique, letter case aside");
            assert!(matches!(add(c, &Configured { tags: vec![99], ..proxy(0, "x", Source::Api, &[]) }), Err(Error::UnknownTag(99))));
            assert!(matches!(check(c, &proxy(0, "THREE", Source::Api, &[])), Err(Error::NameTaken(3))), "checked as add does");
            assert!(matches!(check(c, &Configured { tags: vec![99], ..proxy(0, "x", Source::Api, &[]) }), Err(Error::UnknownTag(99))));
            assert!(check(c, &proxy(3, "Three", Source::Api, &[])).is_ok(), "its own name is not taken");
            assert!(matches!(update(c, &proxy(3, "Three", Source::Api, &[])), Err(Error::File(3))));
            assert!(matches!(delete(c, 7), Err(Error::File(7))));
            assert!(matches!(crate::store::tags::delete(c, tag.id), Err(crate::store::tags::TagError::InUse { ref proxies, .. }) if proxies == &[8]));
            let changed = update(c, &Configured { name: "Renamed".into(), tags: vec![], ..added.clone() }).expect("update").expect("there");
            assert_eq!((changed.name.as_str(), changed.tags.len()), ("Renamed", 0));
            assert!(update(c, &proxy(42, "x", Source::Api, &[])).expect("none").is_none());
            assert!(matches!(sync_file(c, &[proxy(8, "Eight", Source::File, &[])]), Err(Error::TakenByApi { id: 8, .. })));
            let (all, done) = sync_file(c, &[proxy(3, "Three", Source::File, &[2])]).expect("sync");
            assert_eq!(done, FileSync { added: 0, changed: 1, removed: 1 }, "the file drops 7 and changes 3");
            assert_eq!(all.iter().map(|p| (p.id, p.indexers.clone())).collect::<Vec<_>>(), [(3, vec![2]), (8, vec![])]);
            assert!(delete(c, 8).expect("delete"));
            assert!(!delete(c, 8).expect("gone"));
            assert_eq!(add(c, &proxy(0, "Later", Source::Api, &[])).expect("later").id, 9, "a deleted id is not given again");
            assert!(c.execute("INSERT INTO proxy (name, kind, host, port, username, password, source) VALUES ('y', 'socks6', 'h', 1, '', '', 'api')", []).is_err(), "an unknown kind");
            assert!(c.execute("INSERT INTO proxy (name, kind, host, port, username, password, source) VALUES ('y', 'http', 'h', NULL, '', '', 'api')", []).is_err(), "no port");
            assert!(c.execute("INSERT INTO proxy (name, kind, host, port, username, password, source) VALUES ('y', 'http', 'h', 0, '', '', 'api')", []).is_err(), "port 0");
            assert!(c.execute("INSERT INTO proxy (name, kind, host, port, username, password, source) VALUES ('y', 'http', 'h', 1, '', '', 'file')", []).is_err(), "a file's proxy names its indexers");
            Ok(())
        }))
        .expect("store work");
        rt.block_on(store.close());
        let _ = std::fs::remove_dir_all(&d);
    }
}
