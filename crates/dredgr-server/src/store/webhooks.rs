//! Webhooks in the store: where dredgr sends its health and grab events
//! (`crate::webhook`), set through the API alone. Names are unique ignoring letter case, as the
//! apps' are. A webhook's tags (table `webhook_tag`) must exist; a tag a webhook holds is
//! not deleted (`store::tags`).

use std::sync::atomic::{AtomicU64, Ordering};

use rusqlite::{Connection, OptionalExtension as _, Row, params};

/// Bumped by every write to the webhook tables, on the store's writer once the write is made
/// a list read before the latest bump may be out of date ([`crate::webhook::all`] reads
/// the store again), one read after it is not. A grab or a health tick then asks the store
/// nothing while no webhook changed. One count for the process: another store's write (tests)
/// only costs a read.
static CHANGES: AtomicU64 = AtomicU64::new(0);

/// Writes to the webhook tables so far (see [`CHANGES`]).
pub fn changes() -> u64 {
    CHANGES.load(Ordering::Acquire)
}

fn changed() {
    CHANGES.fetch_add(1, Ordering::AcqRel);
}

/// A webhook as stored. `password` is never shown by the API.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Webhook {
    pub id: u32,
    pub name: String,
    /// `http://` or `https://`, sent to as it is.
    pub url: String,
    /// PUT instead of POST.
    pub put: bool,
    /// Basic authentication, sent when either is not blank (Prowlarr's rule).
    pub username: String,
    pub password: String,
    pub on_health_issue: bool,
    /// Health issues and their end at the warning level too, not only errors.
    pub include_health_warnings: bool,
    pub on_health_restored: bool,
    /// Sent a `Grab` event for each grab through dredgr's download links.
    pub on_grab: bool,
    /// Its tags, by id, ascending: with any, only grabs of indexers sharing one are sent (health
    /// events always are).
    pub tags: Vec<u32>,
}

/// Why a webhook could not be written; nothing was changed.
#[derive(Debug)]
pub enum Error {
    Sqlite(rusqlite::Error),
    /// Another webhook has the name (its id).
    NameTaken(u32),
    /// No tag has this id.
    UnknownTag(u32),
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
            Error::NameTaken(id) => write!(f, "webhook {id} has this name"),
            Error::UnknownTag(id) => write!(f, "there is no tag {id}"),
        }
    }
}

const COLUMNS: &str =
    "id, name, url, method, username, password, on_health_issue, include_health_warnings, on_health_restored, on_grab";

fn read(r: &Row<'_>) -> rusqlite::Result<Webhook> {
    Ok(Webhook {
        id: r.get(0)?,
        name: r.get(1)?,
        url: r.get(2)?,
        put: r.get::<_, String>(3)? == "PUT",
        username: r.get(4)?,
        password: r.get(5)?,
        on_health_issue: r.get(6)?,
        include_health_warnings: r.get(7)?,
        on_health_restored: r.get(8)?,
        on_grab: r.get(9)?,
        tags: Vec::new(),
    })
}

/// Every webhook, by id, with its tags.
pub fn all(conn: &Connection) -> rusqlite::Result<Vec<Webhook>> {
    let mut q = conn.prepare(&format!("SELECT {COLUMNS} FROM webhook ORDER BY id"))?;
    let mut all: Vec<Webhook> = q.query_map([], read)?.collect::<rusqlite::Result<_>>()?;
    let mut q = conn.prepare("SELECT webhook, tag FROM webhook_tag ORDER BY webhook, tag")?;
    for pair in q.query_map([], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, u32>(1)?)))? {
        let (webhook, tag) = pair?;
        if let Ok(i) = all.binary_search_by_key(&webhook, |w| w.id) {
            all[i].tags.push(tag);
        }
    }
    Ok(all)
}

pub fn get(conn: &Connection, id: u32) -> rusqlite::Result<Option<Webhook>> {
    let Some(mut w) = conn.query_row(&format!("SELECT {COLUMNS} FROM webhook WHERE id = ?1"), [id], read).optional()?
    else {
        return Ok(None);
    };
    let mut q = conn.prepare("SELECT tag FROM webhook_tag WHERE webhook = ?1 ORDER BY tag")?;
    w.tags = q.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    Ok(Some(w))
}

/// Give webhook `id` exactly `tags`.
fn write_tags(conn: &Connection, id: u32, tags: &[u32]) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM webhook_tag WHERE webhook = ?1", [id])?;
    let mut q = conn.prepare("INSERT OR IGNORE INTO webhook_tag (webhook, tag) VALUES (?1, ?2)")?;
    for &tag in tags {
        q.execute(params![id, tag])?;
    }
    Ok(())
}

/// Write `w`: a new one (its id not read; AUTOINCREMENT gives one never given before) unless
/// `change`, else over the webhook of its id (None when there is none). Returns it as stored.
pub fn save(conn: &mut Connection, w: &Webhook, change: bool) -> Result<Option<Webhook>, Error> {
    let tx = conn.transaction()?;
    let want = w.name.to_lowercase();
    {
        let mut q = tx.prepare("SELECT id, name FROM webhook WHERE id <> ?1")?;
        let rows =
            q.query_map([if change { w.id } else { 0 }], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (other, name) = row?;
            if name.to_lowercase() == want {
                return Err(Error::NameTaken(other));
            }
        }
    }
    if let Some(tag) = crate::store::tags::unknown(&tx, &w.tags)? {
        return Err(Error::UnknownTag(tag));
    }
    let method = if w.put { "PUT" } else { "POST" };
    let values = params![
        if change { Some(w.id) } else { None },
        w.name,
        w.url,
        method,
        w.username,
        w.password,
        w.on_health_issue,
        w.include_health_warnings,
        w.on_health_restored,
        w.on_grab
    ];
    let id = if change {
        let sql = "UPDATE webhook SET name = ?2, url = ?3, method = ?4, username = ?5, password = ?6, on_health_issue = ?7, include_health_warnings = ?8, on_health_restored = ?9, on_grab = ?10 WHERE id = ?1";
        if tx.execute(sql, values)? == 0 {
            return Ok(None);
        }
        w.id
    } else {
        tx.execute(
            &format!("INSERT INTO webhook ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)"),
            values,
        )?;
        u32::try_from(tx.last_insert_rowid())
            .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(0, tx.last_insert_rowid()))?
    };
    write_tags(&tx, id, &w.tags)?;
    let saved = get(&tx, id)?;
    tx.commit()?;
    changed();
    Ok(saved)
}

/// Write `w` with its own id (an import's: Prowlarr's) and its tags (the import's, written
/// before it); AUTOINCREMENT then gives later additions higher ones. Counted as a change before
/// the import's transaction ends: no read runs on the writer in between, and one rolled back
/// only costs a read.
pub(crate) fn import(conn: &Connection, w: &Webhook) -> rusqlite::Result<()> {
    changed();
    let method = if w.put { "PUT" } else { "POST" };
    conn.execute(
        &format!("INSERT INTO webhook ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)"),
        params![
            w.id,
            w.name,
            w.url,
            method,
            w.username,
            w.password,
            w.on_health_issue,
            w.include_health_warnings,
            w.on_health_restored,
            w.on_grab
        ],
    )?;
    write_tags(conn, w.id, &w.tags)
}

/// Forget the webhook `id`; whether there was one.
pub fn delete(conn: &mut Connection, id: u32) -> rusqlite::Result<bool> {
    let gone = conn.execute("DELETE FROM webhook WHERE id = ?1", [id])? == 1;
    changed();
    Ok(gone)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn() -> Connection {
        let c = Connection::open_in_memory().expect("open");
        for m in crate::store::MIGRATIONS {
            c.execute_batch(m).expect("migration");
        }
        c
    }

    fn hook(name: &str) -> Webhook {
        Webhook {
            id: 0,
            name: name.into(),
            url: "http://127.0.0.1:9/h".into(),
            put: false,
            username: String::new(),
            password: String::new(),
            on_health_issue: true,
            include_health_warnings: false,
            on_health_restored: true,
            on_grab: false,
            tags: Vec::new(),
        }
    }

    #[test]
    fn webhooks_are_kept_with_ids_never_given_again() {
        let mut c = conn();
        let a = save(&mut c, &hook("Ntfy"), false).expect("save").expect("saved");
        assert_eq!(a.id, 1);
        assert!(
            matches!(save(&mut c, &hook("NTFY"), false), Err(Error::NameTaken(1))),
            "names are unique, letter case aside"
        );
        let b = save(
            &mut c,
            &Webhook {
                put: true,
                username: "u".into(),
                password: "p".into(),
                include_health_warnings: true,
                ..hook("Other")
            },
            false,
        )
        .expect("save")
        .expect("saved");
        assert_eq!(
            (b.id, b.put, b.username.as_str(), b.password.as_str(), b.include_health_warnings),
            (2, true, "u", "p", true)
        );
        let changed = save(&mut c, &Webhook { id: 1, on_health_restored: false, ..hook("ntfy") }, true)
            .expect("save")
            .expect("there");
        assert_eq!(
            (changed.name.as_str(), changed.on_health_restored),
            ("ntfy", false),
            "its own name in another case is no clash"
        );
        assert_eq!(save(&mut c, &Webhook { id: 9, ..hook("x") }, true).expect("save"), None);
        assert!(delete(&mut c, 2).expect("delete"));
        assert!(!delete(&mut c, 2).expect("delete"));
        let c3 = save(&mut c, &hook("Third"), false).expect("save").expect("saved");
        assert_eq!(c3.id, 3, "a deleted webhook's id is not given again");
        assert_eq!(all(&c).expect("all").iter().map(|w| w.id).collect::<Vec<_>>(), [1, 3]);
    }

    /// The grab flag and the tags are kept; a tag that does not exist is refused with
    /// nothing written; a tag a webhook holds is not deleted until the webhook lets it go.
    #[test]
    fn grabs_and_tags_are_kept() {
        let mut c = conn();
        let tv = crate::store::tags::add(&mut c, "tv").expect("tag").id;
        let films = crate::store::tags::add(&mut c, "films").expect("tag").id;
        let w = save(&mut c, &Webhook { on_grab: true, tags: vec![films, tv], ..hook("Grabs") }, false)
            .expect("save")
            .expect("saved");
        assert_eq!((w.on_grab, w.tags.clone()), (true, vec![tv, films]), "ascending");
        assert!(matches!(
            save(&mut c, &Webhook { tags: vec![tv, 9], ..hook("Other") }, false),
            Err(Error::UnknownTag(9))
        ));
        assert_eq!(all(&c).expect("all").len(), 1, "nothing written");
        assert!(
            matches!(crate::store::tags::delete(&mut c, tv), Err(crate::store::tags::TagError::InUse { ref webhooks, .. }) if webhooks == &[w.id])
        );
        assert_eq!(crate::store::tags::get(&c, films).expect("get").map(|t| t.webhooks), Some(vec![w.id]));
        let changed = save(&mut c, &Webhook { id: w.id, tags: vec![films], ..hook("Grabs") }, true)
            .expect("save")
            .expect("there");
        assert_eq!((changed.on_grab, changed.tags), (false, vec![films]));
        assert!(crate::store::tags::delete(&mut c, tv).expect("delete"));
        assert!(delete(&mut c, w.id).expect("delete"));
        assert!(crate::store::tags::delete(&mut c, films).expect("delete"), "the webhook's tags go with it");
        import(&c, &Webhook { id: 7, on_grab: true, ..hook("Imported") }).expect("import");
        assert_eq!(get(&c, 7).expect("get").map(|w| w.on_grab), Some(true));
    }

    /// Every way a webhook is written moves [`changes`] (a list read before it is read
    /// again); others' writes run beside this test, so only the moves are checked.
    #[test]
    fn every_write_is_counted() {
        let mut c = conn();
        let moved = |c: &mut Connection, write: &dyn Fn(&mut Connection)| {
            let before = changes();
            write(c);
            assert!(changes() > before);
        };
        moved(&mut c, &|c| assert!(save(c, &hook("A"), false).expect("save").is_some()));
        moved(&mut c, &|c| {
            assert!(save(c, &Webhook { id: 1, on_grab: true, ..hook("A") }, true).expect("save").is_some())
        });
        moved(&mut c, &|c| import(c, &Webhook { id: 5, ..hook("B") }).expect("import"));
        moved(&mut c, &|c| assert!(delete(c, 1).expect("delete")));
    }
}
