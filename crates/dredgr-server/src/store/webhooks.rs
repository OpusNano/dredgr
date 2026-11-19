//! Webhooks in the store (D-292): where dredgr sends its health events (`crate::webhook`), set
//! through the API alone. Names are unique ignoring letter case, as the apps' are.

use rusqlite::{Connection, OptionalExtension as _, Row, params};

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
}

/// Why a webhook could not be written; nothing was changed.
#[derive(Debug)]
pub enum Error {
    Sqlite(rusqlite::Error),
    /// Another webhook has the name (its id).
    NameTaken(u32),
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
        }
    }
}

const COLUMNS: &str = "id, name, url, method, username, password, on_health_issue, include_health_warnings, on_health_restored";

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
    })
}

/// Every webhook, by id.
pub fn all(conn: &Connection) -> rusqlite::Result<Vec<Webhook>> {
    let mut q = conn.prepare(&format!("SELECT {COLUMNS} FROM webhook ORDER BY id"))?;
    q.query_map([], read)?.collect()
}

/// The webhook `id`, if there is one.
pub fn get(conn: &Connection, id: u32) -> rusqlite::Result<Option<Webhook>> {
    conn.query_row(&format!("SELECT {COLUMNS} FROM webhook WHERE id = ?1"), [id], read).optional()
}

/// Write `w`: a new one (its id not read; AUTOINCREMENT gives one never given before) unless
/// `change`, else over the webhook of its id (None when there is none). Returns it as stored.
pub fn save(conn: &mut Connection, w: &Webhook, change: bool) -> Result<Option<Webhook>, Error> {
    let tx = conn.transaction()?;
    let want = w.name.to_lowercase();
    {
        let mut q = tx.prepare("SELECT id, name FROM webhook WHERE id <> ?1")?;
        let rows = q.query_map([if change { w.id } else { 0 }], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (other, name) = row?;
            if name.to_lowercase() == want {
                return Err(Error::NameTaken(other));
            }
        }
    }
    let method = if w.put { "PUT" } else { "POST" };
    let values = params![if change { Some(w.id) } else { None }, w.name, w.url, method, w.username, w.password, w.on_health_issue, w.include_health_warnings, w.on_health_restored];
    let id = if change {
        let sql = "UPDATE webhook SET name = ?2, url = ?3, method = ?4, username = ?5, password = ?6, on_health_issue = ?7, include_health_warnings = ?8, on_health_restored = ?9 WHERE id = ?1";
        if tx.execute(sql, values)? == 0 {
            return Ok(None);
        }
        w.id
    } else {
        tx.execute(&format!("INSERT INTO webhook ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)"), values)?;
        u32::try_from(tx.last_insert_rowid()).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(0, tx.last_insert_rowid()))?
    };
    let saved = get(&tx, id)?;
    tx.commit()?;
    Ok(saved)
}

/// Write `w` with its own id (an import's, D-293: Prowlarr's); AUTOINCREMENT then gives later
/// additions higher ones.
pub(crate) fn import(conn: &Connection, w: &Webhook) -> rusqlite::Result<()> {
    let method = if w.put { "PUT" } else { "POST" };
    conn.execute(
        &format!("INSERT INTO webhook ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)"),
        params![w.id, w.name, w.url, method, w.username, w.password, w.on_health_issue, w.include_health_warnings, w.on_health_restored],
    )
    .map(drop)
}

/// Forget the webhook `id`; whether there was one.
pub fn delete(conn: &mut Connection, id: u32) -> rusqlite::Result<bool> {
    Ok(conn.execute("DELETE FROM webhook WHERE id = ?1", [id])? == 1)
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
        Webhook { id: 0, name: name.into(), url: "http://127.0.0.1:9/h".into(), put: false, username: String::new(), password: String::new(), on_health_issue: true, include_health_warnings: false, on_health_restored: true }
    }

    #[test]
    fn webhooks_are_kept_with_ids_never_given_again() {
        let mut c = conn();
        let a = save(&mut c, &hook("Ntfy"), false).expect("save").expect("saved");
        assert_eq!(a.id, 1);
        assert!(matches!(save(&mut c, &hook("NTFY"), false), Err(Error::NameTaken(1))), "names are unique, letter case aside");
        let b = save(&mut c, &Webhook { put: true, username: "u".into(), password: "p".into(), include_health_warnings: true, ..hook("Other") }, false).expect("save").expect("saved");
        assert_eq!((b.id, b.put, b.username.as_str(), b.password.as_str(), b.include_health_warnings), (2, true, "u", "p", true));
        let changed = save(&mut c, &Webhook { id: 1, on_health_restored: false, ..hook("ntfy") }, true).expect("save").expect("there");
        assert_eq!((changed.name.as_str(), changed.on_health_restored), ("ntfy", false), "its own name in another case is no clash");
        assert_eq!(save(&mut c, &Webhook { id: 9, ..hook("x") }, true).expect("save"), None);
        assert!(delete(&mut c, 2).expect("delete"));
        assert!(!delete(&mut c, 2).expect("delete"));
        let c3 = save(&mut c, &hook("Third"), false).expect("save").expect("saved");
        assert_eq!(c3.id, 3, "a deleted webhook's id is not given again");
        assert_eq!(all(&c).expect("all").iter().map(|w| w.id).collect::<Vec<_>>(), [1, 3]);
    }
}
