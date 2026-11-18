//! Indexers' sessions in the store (ST-c, D-161): the cookies a definition indexer logged in
//! with, so that after a restart its first search goes out with them and needs no login while
//! the site still honours them (Prowlarr keeps its cookies across a restart too, row C2).
//!
//! - Saved off the request path: a search that changed the session hands a copy to the
//!   [`Saver`](super::Saver) and goes on; the store's writer thread writes the newest copy of each indexer's
//!   session, many changes in one transaction when they come together. Nothing on the request
//!   path waits for the store.
//! - Loaded at start ([`load`]), before the socket answers.
//! - Bound to what it was got with: each row keeps the SHA-256 of the indexer's definition file,
//!   base URL and settings ([`credentials`]). When the indexer is started with other values (new
//!   credentials, another site), its session is dropped, never sent: cookies of one account must
//!   not search as another. Any setting counts, not only the credentials: telling them apart
//!   needs the compiled definition, and a wrongly kept session costs more than one login.
//! - An indexer's row goes with it (`ON DELETE CASCADE`); a save for an indexer no longer in the
//!   store is skipped.
//! - Not kept: a login page waiting for a captcha answer (D-128): it is only good for minutes.

use std::collections::HashMap;

use rusqlite::{Connection, params};

use crate::config::IndexerConfig;

/// A session's cookies, in the order they were set.
pub type Cookies = Vec<(String, String)>;

/// The digest a session is bound to: the indexer's definition file, base URL and settings (in
/// order, names and values). `None` for an indexer that keeps no session (a Generic Torznab or
/// Newznab site, which sends its API key with every request).
pub fn credentials(ix: &IndexerConfig) -> Option<[u8; 32]> {
    // A definition by its file, a native tracker by its id (marked, so that no file name gives
    // the same bytes); a Generic site keeps no session.
    let what: Vec<u8> = match (&ix.definition, &ix.native) {
        (Some(definition), _) => definition.as_os_str().as_encoded_bytes().to_vec(),
        (None, Some(native)) => [b"\0native:".as_slice(), native.as_bytes()].concat(),
        (None, None) => return None,
    };
    let mut d = ring::digest::Context::new(&ring::digest::SHA256);
    // Each part with its length first, so that no two lists of values give the same bytes.
    let mut part = |bytes: &[u8]| {
        d.update(&(bytes.len() as u64).to_le_bytes());
        d.update(bytes);
    };
    part(&what);
    part(ix.base_url.as_bytes());
    for (name, value) in &ix.settings {
        part(name.as_bytes());
        part(value.as_bytes());
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(d.finish().as_ref());
    Some(out)
}

/// What [`load`] found.
#[derive(Debug, Default)]
pub struct Loaded {
    /// The sessions to start with, by indexer id.
    pub sessions: HashMap<u32, Cookies>,
    /// Sessions dropped because their indexer now has other values (or keeps no session).
    pub dropped: usize,
}

/// The stored sessions of `indexers` (every indexer in the store), in one transaction: those
/// got with the indexer's current values are returned, the others deleted.
pub fn load(conn: &mut Connection, indexers: &[IndexerConfig]) -> rusqlite::Result<Loaded> {
    let tx = conn.transaction()?;
    let rows: Vec<(u32, Vec<u8>, String)> = {
        let mut q = tx.prepare("SELECT indexer, credentials, cookies FROM session")?;
        q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?
    };
    let by_id: HashMap<u32, &IndexerConfig> = indexers.iter().map(|ix| (ix.id, ix)).collect();
    let mut loaded = Loaded::default();
    for (id, digest, cookies) in rows {
        let current = by_id.get(&id).and_then(|ix| credentials(ix));
        // A row that cannot be read is dropped like a stale one: the indexer logs in again.
        let cookies: Option<Cookies> = serde_json::from_str(&cookies).ok();
        match (current, cookies) {
            (Some(c), Some(cookies)) if c[..] == digest[..] && !cookies.is_empty() => {
                loaded.sessions.insert(id, cookies);
            }
            _ => {
                tx.execute("DELETE FROM session WHERE indexer = ?1", [id])?;
                loaded.dropped += 1;
            }
        }
    }
    tx.commit()?;
    Ok(loaded)
}

/// Write sessions, newest copy per indexer: an empty one deletes the row. A session of an
/// indexer the store no longer holds is skipped.
pub fn write(conn: &mut Connection, sessions: &[(u32, [u8; 32], Cookies)], now: i64) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    write_in(&tx, sessions, now)?;
    tx.commit()
}

/// The sessions an import brings (D-270), inside its transaction, after its indexers: each
/// bound to its indexer as the store now holds it, so the next start (or the API's import)
/// loads it as one that indexer saved. A session of an indexer that keeps none, or that the
/// store does not hold, is skipped.
pub fn import_in(conn: &Connection, sessions: &[(u32, Cookies)], now: i64) -> rusqlite::Result<()> {
    if sessions.is_empty() {
        return Ok(());
    }
    let indexers = crate::store::indexers::load(conn)?;
    let bound: Vec<(u32, [u8; 32], Cookies)> = sessions
        .iter()
        .filter_map(|(id, cookies)| {
            let ix = indexers.iter().find(|ix| ix.id == *id)?;
            Some((*id, credentials(ix)?, cookies.clone()))
        })
        .collect();
    write_in(conn, &bound, now)
}

fn write_in(tx: &Connection, sessions: &[(u32, [u8; 32], Cookies)], now: i64) -> rusqlite::Result<()> {
    for (id, digest, cookies) in sessions {
        if cookies.is_empty() {
            tx.execute("DELETE FROM session WHERE indexer = ?1", [id])?;
            continue;
        }
        let text = serde_json::to_string(cookies).map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        tx.execute(
            "INSERT INTO session (indexer, credentials, cookies, saved) SELECT ?1, ?2, ?3, ?4 WHERE EXISTS (SELECT 1 FROM indexer WHERE id = ?1)
             ON CONFLICT (indexer) DO UPDATE SET credentials = excluded.credentials, cookies = excluded.cookies, saved = excluded.saved",
            params![id, &digest[..], text, now],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Saver, Store};
    use crate::store::indexers::sync_file;

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("dredgr-store-sess-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("dir");
        d
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime")
    }

    fn definition(id: u32, user: &str) -> IndexerConfig {
        IndexerConfig {
            id,
            name: format!("site {id}"),
            definition: Some("/defs/site.yml".into()),
            torznab: None,
            native: None,
            newznab: None,
            base_url: format!("https://site{id}.example/"),
            settings: vec![("username".into(), user.into()), ("password".into(), "secret".into())],
            request_timeout_s: None,
            tags: Vec::new(),
            sync_profile: 1,
            options: Default::default(),
            source: Default::default(),
        }
    }

    fn cookies(v: &str) -> Cookies {
        vec![("uid".into(), "7".into()), ("pass".into(), v.into())]
    }

    /// Start as `main` does: the file's indexers synced, then the sessions loaded.
    fn start(store: &Store, file: Vec<IndexerConfig>) -> Loaded {
        rt().block_on(store.call(move |c| {
            let (all, _) = sync_file(c, &file).expect("sync");
            load(c, &all)
        }))
        .expect("store")
    }

    #[test]
    fn credentials_bind_every_value_and_their_boundaries() {
        let a = definition(1, "alice");
        let c = credentials(&a).expect("digest");
        assert_eq!(credentials(&a), Some(c), "stable");
        let mut b = a.clone();
        b.name = "renamed".into();
        b.id = 9;
        b.request_timeout_s = Some(5);
        assert_eq!(credentials(&b), Some(c), "name, id and timeout are not what a session is got with");
        let changes: [&dyn Fn(&mut IndexerConfig); 5] = [
            &|i| i.settings[0].1 = "bob".into(),
            &|i| i.base_url = "https://other.example/".into(),
            &|i| i.definition = Some("/defs/other.yml".into()),
            &|i| i.settings.push(("sort".into(), "size".into())),
            // The same bytes split differently between name and value.
            &|i| i.settings[0] = ("usernamea".into(), "lice".into()),
        ];
        for (n, change) in changes.iter().enumerate() {
            let mut d = a.clone();
            change(&mut d);
            assert_ne!(credentials(&d), Some(c), "change {n}");
        }
        let mut g = a.clone();
        g.definition = None;
        g.torznab = Some(crate::config::TorznabConfig { api_path: "/api".into(), api_key: Some("key".into()), additional_parameters: None });
        assert_eq!(credentials(&g), None, "a Generic site keeps no session");
    }

    /// Saved sessions come back at the next start; changed credentials, another site and a
    /// removed indexer drop theirs; a save for a removed indexer is skipped; an empty session
    /// deletes the row.
    #[test]
    fn sessions_survive_a_restart_unless_what_they_were_got_with_changed() {
        let d = dir("restart");
        let store = Store::open(&d).expect("open");
        let file = vec![definition(1, "alice"), definition(2, "bob"), definition(3, "carol"), definition(4, "dave")];
        assert!(start(&store, file.clone()).sessions.is_empty());
        let saver = Saver::new(store.clone());
        for ix in &file {
            saver.save_session(ix.id, credentials(ix).expect("digest"), cookies(&format!("p{}", ix.id)));
        }
        // A newer copy replaces a pending one.
        saver.save_session(4, credentials(&file[3]).expect("digest"), cookies("newer"));
        rt().block_on(saver.flush());
        let loaded = start(&store, file.clone());
        assert_eq!(loaded.dropped, 0);
        assert_eq!(loaded.sessions.len(), 4);
        assert_eq!(loaded.sessions[&1], cookies("p1"));
        assert_eq!(loaded.sessions[&4], cookies("newer"));

        // The file changes: 1 gets another user, 2 another site, 3 is removed, 4 is renamed.
        let mut next = vec![definition(1, "mallory"), definition(2, "bob"), definition(4, "dave")];
        next[1].base_url = "https://elsewhere.example/".into();
        next[2].name = "renamed".into();
        let loaded = start(&store, next.clone());
        assert_eq!(loaded.sessions.keys().copied().collect::<Vec<_>>(), vec![4], "only the renamed one keeps its session");
        assert_eq!(loaded.dropped, 2, "1 and 2 dropped (3's went with its row)");
        let rows: i64 = rt().block_on(store.call(|c| c.query_row("SELECT count(*) FROM session", [], |r| r.get(0)))).expect("count");
        assert_eq!(rows, 1, "dropped sessions are deleted, not kept");

        // A save for the removed indexer is skipped; an empty session deletes the row.
        saver.save_session(3, credentials(&file[2]).expect("digest"), cookies("late"));
        saver.save_session(4, credentials(&next[2]).expect("digest"), Vec::new());
        rt().block_on(saver.flush());
        let loaded = start(&store, next);
        assert!(loaded.sessions.is_empty() && loaded.dropped == 0, "{loaded:?}");
        rt().block_on(store.close());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Saves from many threads at once are all written without anyone waiting: the newest copy
    /// of each indexer's session is the one stored.
    #[test]
    fn saves_from_many_threads_end_with_the_newest_copy() {
        let d = dir("threads");
        let store = Store::open(&d).expect("open");
        let file: Vec<IndexerConfig> = (1..=8).map(|i| definition(i, "u")).collect();
        start(&store, file.clone());
        let saver = Saver::new(store.clone());
        std::thread::scope(|s| {
            for ix in &file {
                let saver = &saver;
                s.spawn(move || {
                    for n in 0..200 {
                        saver.save_session(ix.id, credentials(ix).expect("digest"), cookies(&format!("{}-{n}", ix.id)));
                    }
                });
            }
        });
        rt().block_on(saver.flush());
        let loaded = start(&store, file.clone());
        for ix in &file {
            assert_eq!(loaded.sessions[&ix.id], cookies(&format!("{}-199", ix.id)));
        }
        rt().block_on(store.close());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A row that is not a JSON list of pairs is dropped, not a reason to refuse the start.
    #[test]
    fn an_unreadable_row_is_dropped() {
        let d = dir("unreadable");
        let store = Store::open(&d).expect("open");
        let ix = definition(1, "u");
        start(&store, vec![ix.clone()]);
        let digest = credentials(&ix).expect("digest");
        rt().block_on(store.call(move |c| c.execute("INSERT INTO session VALUES (1, ?1, 'not json', 0)", [&digest[..]]))).expect("insert");
        let loaded = start(&store, vec![ix]);
        assert!(loaded.sessions.is_empty());
        assert_eq!(loaded.dropped, 1);
        // The table's checks hold: a digest of another length is refused.
        let bad = rt().block_on(store.call(|c| c.execute("INSERT INTO session VALUES (1, x'00', '[]', 0)", [])));
        assert!(bad.is_err());
        rt().block_on(store.close());
        let _ = std::fs::remove_dir_all(&d);
    }
}
