//! The service settings set through the API (API-d2, D-173), by their API name, as text;
//! `crate::settings` reads and checks them.

use rusqlite::{Connection, params};

/// Every stored setting, by name.
pub fn load(conn: &Connection) -> rusqlite::Result<Vec<(String, String)>> {
    let mut q = conn.prepare("SELECT name, value FROM setting ORDER BY name")?;
    q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
}

/// Set (`Some`) or delete (`None`) each setting, all in one transaction.
pub fn save(conn: &mut Connection, changes: &[(&str, Option<String>)]) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    for (name, value) in changes {
        match value {
            Some(v) => tx.execute("INSERT INTO setting (name, value) VALUES (?1, ?2) ON CONFLICT (name) DO UPDATE SET value = excluded.value", params![name, v])?,
            None => tx.execute("DELETE FROM setting WHERE name = ?1", [name])?,
        };
    }
    tx.commit()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_set_replaced_and_deleted_together() {
        let dir = std::env::temp_dir().join(format!("dredgr-store-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let mut c = Connection::open(dir.join("s.db")).expect("open");
        for step in crate::store::MIGRATIONS {
            c.execute_batch(step).expect("migration");
        }
        assert_eq!(load(&c).expect("load"), Vec::new());
        save(&mut c, &[("urlBase", Some("/x".into())), ("deadlineSeconds", Some("30".into()))]).expect("save");
        save(&mut c, &[("deadlineSeconds", Some("60".into())), ("urlBase", None), ("listen", None)]).expect("save");
        assert_eq!(load(&c).expect("load"), vec![("deadlineSeconds".to_string(), "60".to_string())]);
        // One refused change leaves the others unwritten.
        assert!(save(&mut c, &[("listen", Some("[::]:1".into())), ("", Some("x".into()))]).is_err());
        assert_eq!(load(&c).expect("load").len(), 1);
        drop(c);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
