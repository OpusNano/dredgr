//! The service settings set through the API (API-d2, D-173), by their API name, as text;
//! `crate::settings` reads and checks them. Also the API key an import brought (D-192) and the
//! key of Prowlarr's download links (D-290) and the GUI's user (D-382), each in its own row
//! ([`API_KEY`], [`PROWLARR_LINK_KEY`], [`AUTH_USER`], [`AUTH_PASSWORD`]): never shown by the
//! API, and not among [`load`]'s settings.

use rusqlite::{Connection, OptionalExtension as _, params};

/// The row holding the API key an import brought (Prowlarr's, which the apps' entries carry);
/// the config file's `api_key` wins over it.
pub const API_KEY: &str = "apiKey";

/// The row holding the key of the download links Prowlarr minted, which an import brought
/// (`crate::links::ProwlarrLinks`).
pub const PROWLARR_LINK_KEY: &str = "prowlarrLinkKey";

/// The rows holding the GUI's one user (`crate::auth::User`): the username, and the password's
/// hash as `crate::auth::Hash::text` writes it. Both or neither.
pub const AUTH_USER: &str = "authUser";
pub const AUTH_PASSWORD: &str = "authPassword";

/// Every stored setting, by name (the keys aside).
pub fn load(conn: &Connection) -> rusqlite::Result<Vec<(String, String)>> {
    let mut q = conn.prepare("SELECT name, value FROM setting WHERE name NOT IN (?1, ?2, ?3, ?4) ORDER BY name")?;
    q.query_map([API_KEY, PROWLARR_LINK_KEY, AUTH_USER, AUTH_PASSWORD], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
}

/// The stored user's username and hash, if one is set.
pub fn user(conn: &Connection) -> rusqlite::Result<Option<(String, String)>> {
    let row = |name: &str| conn.query_row("SELECT value FROM setting WHERE name = ?1", [name], |r| r.get::<_, String>(0)).optional();
    Ok(row(AUTH_USER)?.zip(row(AUTH_PASSWORD)?))
}

/// The rows that set the user (`Some`: its username and hash text) or remove it, for [`save`].
pub fn user_rows(user: Option<(String, String)>) -> [(&'static str, Option<String>); 2] {
    let (name, hash) = user.unzip();
    [(AUTH_USER, name), (AUTH_PASSWORD, hash)]
}

/// The stored API key, if an import brought one.
pub fn api_key(conn: &Connection) -> rusqlite::Result<Option<String>> {
    conn.query_row("SELECT value FROM setting WHERE name = ?1", [API_KEY], |r| r.get(0)).optional()
}

/// The stored key of Prowlarr's download links, if an import brought one.
pub fn prowlarr_link_key(conn: &Connection) -> rusqlite::Result<Option<String>> {
    conn.query_row("SELECT value FROM setting WHERE name = ?1", [PROWLARR_LINK_KEY], |r| r.get(0)).optional()
}

/// Set (`Some`) or delete (`None`) each setting, all in one transaction.
pub fn save(conn: &mut Connection, changes: &[(&str, Option<String>)]) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    save_in(&tx, changes)?;
    tx.commit()
}

/// [`save`] inside the caller's transaction (an import's, D-192).
pub(crate) fn save_in(conn: &Connection, changes: &[(&str, Option<String>)]) -> rusqlite::Result<()> {
    for (name, value) in changes {
        match value {
            Some(v) => conn.execute("INSERT INTO setting (name, value) VALUES (?1, ?2) ON CONFLICT (name) DO UPDATE SET value = excluded.value", params![name, v])?,
            None => conn.execute("DELETE FROM setting WHERE name = ?1", [name])?,
        };
    }
    Ok(())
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
        // The user's rows are not settings.
        save(&mut c, &user_rows(Some(("me".into(), "pbkdf2-sha512$1$x$y".into())))).expect("user");
        assert_eq!((load(&c).expect("load").len(), user(&c).expect("user")), (1, Some(("me".to_string(), "pbkdf2-sha512$1$x$y".to_string()))));
        save(&mut c, &user_rows(None)).expect("no user");
        assert_eq!(user(&c).expect("user"), None);
        drop(c);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
