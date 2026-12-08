//! Indexers' back-off and status in the store: a site that asked to be left
//! alone for an hour is not asked again because dredgr restarted, and the status the API shows
//! (failing since, the last failure and why) is the same after a restart. Prowlarr keeps both
//! across a restart (observed, `cargo xtask compare restart`, `verify/golden/<prowlarr>/test/
//! restart.json`).
//!
//! - Saved off the request path through the [`Saver`](super::Saver), whenever the back-off or
//!   the status changes (a failure; a success that steps the ladder down or ends a failing
//!   spell). A success on a healthy indexer changes nothing and writes nothing.
//! - Loaded at start ([`load`]), before the socket answers.
//! - An indexer's row goes with it (`ON DELETE CASCADE`); a save for an indexer no longer in the
//!   store is skipped. A row back at the ladder's foot with nothing to show is deleted.
//! - The reason is stored as the status holds it, already redacted: no secret is
//!   written.

use std::collections::HashMap;

use rusqlite::{Connection, params};

use crate::indexer::{Backoff, LADDER, UnixMs};

/// The stored back-off and status of every indexer that has one, by indexer id. A row that
/// cannot be read as one (a level past this build's ladder) is read at the ladder's top.
pub fn load(conn: &Connection) -> rusqlite::Result<HashMap<u32, Backoff>> {
    let mut q = conn.prepare(
        "SELECT indexer, level, disabled_until_ms, failing_since, last_failure, last_reason FROM indexer_status",
    )?;
    q.query_map([], |r| {
        let level: i64 = r.get(1)?;
        let last = match (r.get::<_, Option<i64>>(4)?, r.get::<_, Option<String>>(5)?) {
            (Some(at), Some(why)) => Some((at, why)),
            _ => None,
        };
        Ok((
            r.get(0)?,
            Backoff {
                level: (level.max(0) as usize).min(LADDER.len() - 1),
                until: r.get::<_, Option<i64>>(2)?.map(UnixMs),
                failing_since: r.get(3)?,
                last,
            },
        ))
    })?
    .collect()
}

/// Write back-offs and statuses, newest copy per indexer: one with nothing to keep deletes the
/// row. One of an indexer the store no longer holds is skipped.
pub fn write(conn: &mut Connection, statuses: &[(u32, Backoff)]) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    for (id, b) in statuses {
        if *b == Backoff::default() {
            tx.execute("DELETE FROM indexer_status WHERE indexer = ?1", [id])?;
            continue;
        }
        let (at, why) = b.last.as_ref().map(|(at, why)| (*at, why.as_str())).unzip();
        tx.execute(
            "INSERT INTO indexer_status (indexer, level, disabled_until_ms, failing_since, last_failure, last_reason)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6 WHERE EXISTS (SELECT 1 FROM indexer WHERE id = ?1)
             ON CONFLICT (indexer) DO UPDATE SET level = excluded.level, disabled_until_ms = excluded.disabled_until_ms,
               failing_since = excluded.failing_since, last_failure = excluded.last_failure, last_reason = excluded.last_reason",
            params![id, b.level as i64, b.until.map(|u| u.0), b.failing_since, at, why],
        )?;
    }
    tx.commit()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::IndexerConfig;
    use crate::store::indexers::sync_file;
    use crate::store::{Saver, Store};

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("dredgr-store-status-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("dir");
        d
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime")
    }

    fn generic(id: u32) -> IndexerConfig {
        IndexerConfig {
            id,
            name: format!("site {id}"),
            definition: None,
            torznab: Some(crate::config::TorznabConfig {
                api_path: "/api".into(),
                api_key: None,
                additional_parameters: None,
            }),
            native: None,
            newznab: None,
            base_url: format!("https://site{id}.example/"),
            settings: Vec::new(),
            request_timeout_s: None,
            tags: Vec::new(),
            sync_profile: 1,
            options: Default::default(),
            source: Default::default(),
        }
    }

    fn start(store: &Store, file: Vec<IndexerConfig>) -> HashMap<u32, Backoff> {
        rt().block_on(store.call(move |c| {
            sync_file(c, &file).expect("sync");
            load(c)
        }))
        .expect("store")
    }

    fn backoff(level: usize, until: i64) -> Backoff {
        Backoff {
            level,
            until: Some(UnixMs(until * 1000 + 250)),
            failing_since: Some(until - 60),
            last: Some((until - 60, "HTTP 500 for /api?apikey=<redacted>".into())),
        }
    }

    /// A success: the indexer list told on the first since the start, then on the first in each
    /// new minute (a site in steady use too); never saved, so not kept across starts (a failure
    /// ending is: its status).
    #[test]
    fn a_success_is_told_not_saved() {
        use crate::events::List;
        let d = dir("success");
        let store = Store::open(&d).expect("open");
        assert!(start(&store, vec![generic(1)]).is_empty());
        let saver = Saver::new(store.clone());
        let mut watch = saver.events().watch();
        let ix = crate::indexer::Indexer::new(generic(1)).saving(&saver, None, None, None);
        let told = |watch: &mut crate::events::Watch| List::of(watch.moved()).contains(&List::Indexers);
        let ok = |t: i64| ix.record(&Ok(Default::default()), UnixMs::from_s(t));
        ok(1_000);
        assert!(told(&mut watch), "the first success");
        assert_eq!(ix.status(UnixMs::from_s(1_001)).last_success, Some(1_000));
        ok(1_019);
        assert!(!told(&mut watch), "within the minute");
        assert_eq!(ix.status(UnixMs::from_s(1_019)).last_success, Some(1_019));
        for t in (1_020..1_200).step_by(30) {
            ok(t);
            assert_eq!(told(&mut watch), t % 60 == 0, "{t}: the first in each new minute only");
        }
        rt().block_on(saver.flush());
        assert!(start(&store, vec![generic(1)]).is_empty(), "nothing saved");
    }

    /// Saved statuses come back at the next start as saved; the newest copy wins; one back at
    /// the foot deletes its row; a removed indexer's goes with it, a late save for it is skipped.
    #[test]
    fn statuses_survive_a_restart() {
        let d = dir("restart");
        let store = Store::open(&d).expect("open");
        let file = vec![generic(1), generic(2), generic(3)];
        assert!(start(&store, file.clone()).is_empty());
        let saver = Saver::new(store.clone());
        saver.save_status(1, backoff(1, 1_000));
        saver.save_status(1, backoff(2, 2_000));
        saver.save_status(2, backoff(5, 3_600));
        saver.save_status(3, Backoff { last: Some((5, "timed out".into())), ..Backoff::default() });
        rt().block_on(saver.flush());
        let loaded = start(&store, file.clone());
        assert_eq!(loaded.len(), 3);
        assert_eq!(loaded[&1], backoff(2, 2_000), "the newest copy");
        assert_eq!(loaded[&2], backoff(5, 3_600));
        assert_eq!(
            loaded[&3],
            Backoff { last: Some((5, "timed out".into())), ..Backoff::default() },
            "the last failure alone is kept"
        );

        saver.save_status(1, Backoff::default());
        rt().block_on(saver.flush());
        let loaded = start(&store, vec![generic(1), generic(3)]);
        assert_eq!(loaded.keys().copied().collect::<Vec<_>>(), vec![3], "1 healthy again, 2 removed with its row");
        saver.save_status(2, backoff(3, 9_000));
        rt().block_on(saver.flush());
        let loaded = start(&store, vec![generic(1), generic(3)]);
        assert_eq!(loaded.keys().copied().collect::<Vec<_>>(), vec![3], "a late save for a removed indexer is skipped");
        rt().block_on(store.close());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The table's checks hold, and a level past the ladder is read at its top.
    #[test]
    fn the_table_keeps_its_rules() {
        let d = dir("rules");
        let store = Store::open(&d).expect("open");
        start(&store, vec![generic(1)]);
        let bad = |sql: &'static str| rt().block_on(store.call(move |c| c.execute(sql, []))).is_err();
        assert!(bad("INSERT INTO indexer_status (indexer, level) VALUES (1, -1)"), "negative level");
        assert!(
            bad("INSERT INTO indexer_status (indexer, level, last_failure) VALUES (1, 0, 5)"),
            "a failure without its reason"
        );
        assert!(bad("INSERT INTO indexer_status (indexer, level) VALUES (2, 0)"), "an indexer the store does not hold");
        assert!(bad("INSERT INTO indexer_status (indexer, level, disabled_until_ms) VALUES (1, 0, 'soon')"), "STRICT");
        assert!(!bad("INSERT INTO indexer_status (indexer, level) VALUES (1, 99)"));
        assert_eq!(start(&store, vec![generic(1)])[&1].level, LADDER.len() - 1);
        rt().block_on(store.close());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Migration 13: a back-off stored in whole seconds comes back ending at the start
    /// of that second, the rest of the row as it was.
    #[test]
    fn migration_13_takes_whole_seconds_to_milliseconds() {
        let d = dir("migrate13");
        let old = Store::open_with(&d.join(crate::store::FILE_NAME), &crate::store::MIGRATIONS[..12]).expect("v12");
        rt().block_on(old.call(|c| {
            c.execute_batch(
                "INSERT INTO indexer (id, name, kind, base_url, api_path, source) VALUES (1, 'a', 'torznab', 'https://site1.example/', '/api', 'file'), (2, 'b', 'torznab', 'https://site2.example/', '/api', 'file');
                 INSERT INTO indexer_status (indexer, level, disabled_until, failing_since, last_failure, last_reason) VALUES (1, 2, 5000, 4700, 4700, 'down'), (2, 1, NULL, NULL, 10, 'x');",
            )
        }))
        .expect("rows");
        rt().block_on(old.close());
        let store = Store::open(&d).expect("v13");
        let loaded = rt().block_on(store.call(|c| load(c))).expect("load");
        assert_eq!(
            loaded[&1],
            Backoff {
                level: 2,
                until: Some(UnixMs::from_s(5_000)),
                failing_since: Some(4_700),
                last: Some((4_700, "down".into()))
            }
        );
        assert_eq!(loaded[&2], Backoff { level: 1, until: None, failing_since: None, last: Some((10, "x".into())) });
        rt().block_on(store.close());
        let _ = std::fs::remove_dir_all(&d);
    }
}
