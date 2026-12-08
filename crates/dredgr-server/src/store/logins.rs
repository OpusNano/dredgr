//! The GUI's login sessions: one row per session, keyed by the SHA-256 of
//! its cookie (the cookie itself is never stored), with its times, its CSRF token and whether
//! it was a "remember me" login. `crate::auth::logins` holds them in memory and writes through.

use rusqlite::{Connection, params};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// The SHA-256 of the cookie's 32 bytes.
    pub key: [u8; 32],
    /// Unix seconds of the login, and of its last use as the store has it.
    pub created: i64,
    pub last_used: i64,
    pub csrf: String,
    pub remember: bool,
}

/// The sessions not yet ended at `now` (`idle` seconds unused, `lifetime` after the login);
/// the ended ones are deleted.
pub fn load(c: &Connection, now: i64, idle: i64, lifetime: i64) -> rusqlite::Result<Vec<Row>> {
    c.execute("DELETE FROM login_session WHERE last_used <= ?1 OR created <= ?2", params![now - idle, now - lifetime])?;
    let mut q = c.prepare("SELECT key, created, last_used, csrf, remember FROM login_session")?;
    let rows = q.query_map([], |r| {
        let key: Vec<u8> = r.get(0)?;
        Ok(Row {
            key: key.try_into().unwrap_or([0; 32]),
            created: r.get(1)?,
            last_used: r.get(2)?,
            csrf: r.get(3)?,
            remember: r.get::<_, i64>(4)? == 1,
        })
    })?;
    rows.collect()
}

pub fn insert(c: &Connection, row: &Row) -> rusqlite::Result<()> {
    c.execute(
        "INSERT OR REPLACE INTO login_session (key, created, last_used, csrf, remember) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![&row.key[..], row.created, row.last_used, row.csrf, row.remember as i64],
    )?;
    Ok(())
}

pub fn touch(c: &Connection, key: &[u8; 32], last_used: i64) -> rusqlite::Result<()> {
    c.execute("UPDATE login_session SET last_used = ?2 WHERE key = ?1", params![&key[..], last_used])?;
    Ok(())
}

pub fn delete(c: &Connection, keys: &[[u8; 32]]) -> rusqlite::Result<()> {
    for key in keys {
        c.execute("DELETE FROM login_session WHERE key = ?1", [&key[..]])?;
    }
    Ok(())
}

pub fn clear(c: &Connection) -> rusqlite::Result<()> {
    c.execute("DELETE FROM login_session", [])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_are_kept_touched_and_ended() {
        let mut c = Connection::open_in_memory().expect("open");
        for step in crate::store::MIGRATIONS {
            c.execute_batch(step).expect("migration");
        }
        let row = |k: u8, created: i64, last_used: i64| Row {
            key: [k; 32],
            created,
            last_used,
            csrf: format!("t{k}"),
            remember: k.is_multiple_of(2),
        };
        for r in [row(1, 100, 100), row(2, 100, 905), row(3, 10, 990)] {
            insert(&c, &r).expect("insert");
        }
        touch(&c, &[1; 32], 950).expect("touch");
        let mut kept = load(&c, 1000, 100, 950).expect("load");
        kept.sort_by_key(|r| r.key);
        assert_eq!(
            kept,
            vec![row(1, 100, 950), row(2, 100, 905)],
            "at 1000: the login at 10 ended, the touched one kept"
        );
        delete(&c, &[[1; 32]]).expect("delete");
        assert_eq!(load(&c, 1000, 100, 950).expect("load"), vec![row(2, 100, 905)]);
        let tx = c.transaction().expect("tx");
        clear(&tx).expect("clear");
        tx.commit().expect("commit");
        assert_eq!(load(&c, 1000, 100, 950).expect("load"), vec![]);
        assert!(insert(&c, &Row { csrf: String::new(), ..row(4, 1, 1) }).is_err(), "a session has a CSRF token");
    }
}
