//! The queries and grabs counted against indexers' limits (`crate::limits`, D-186), so a
//! restart does not hand a day's quota out twice: Prowlarr's count survives a restart
//! (observed, D-185).
//!
//! - Written off the request path: a counted use waits in the [`Saver`](super::Saver) and goes
//!   with its next write job, which the idle sweep queues every 15 s (a use alone queues none:
//!   a search adds no store job of its own). A crash loses at most the last sweep's uses; a
//!   clean stop writes them.
//! - Each write drops the uses older than [`KEPT_S`]. Loaded at start ([`load`]), the last
//!   day's, oldest first. An indexer's rows go with it (`ON DELETE CASCADE`); a use of an
//!   indexer no longer in the store is skipped.

use std::collections::HashMap;

use rusqlite::{Connection, params};

use crate::limits::{KEPT_S, Use, Uses};

/// Every indexer's uses of the day before `now`, by indexer id.
pub fn load(conn: &Connection, now: i64) -> rusqlite::Result<HashMap<u32, Uses>> {
    let mut q = conn.prepare("SELECT indexer, grab, at FROM indexer_use WHERE at > ?1 ORDER BY at")?;
    let mut all: HashMap<u32, Uses> = HashMap::new();
    let rows = q.query_map([now - KEPT_S], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, bool>(1)?, r.get::<_, i64>(2)?)))?;
    for row in rows {
        let (id, grab, at) = row?;
        all.entry(id).or_default().note(if grab { Use::Grab } else { Use::Query }, at);
    }
    Ok(all)
}

/// Write the uses counted since the last write and drop those older than a day before `now`.
pub fn write(conn: &mut Connection, uses: &[(u32, Use, i64)], now: i64) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    write_in(&tx, uses, now)?;
    tx.commit()
}

/// [`write`] inside the caller's transaction (an import's, D-192).
pub(crate) fn write_in(conn: &Connection, uses: &[(u32, Use, i64)], now: i64) -> rusqlite::Result<()> {
    let mut insert = conn.prepare("INSERT INTO indexer_use (indexer, grab, at) SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM indexer WHERE id = ?1)")?;
    for (id, kind, at) in uses {
        insert.execute(params![id, *kind == Use::Grab, at])?;
    }
    conn.execute("DELETE FROM indexer_use WHERE at <= ?1", [now - KEPT_S])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::IndexerConfig;
    use crate::store::indexers::sync_file;
    use crate::store::{Saver, Store};

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("dredgr-store-uses-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("dir");
        d
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime")
    }

    fn generic(id: u32) -> IndexerConfig {
        IndexerConfig { id, name: format!("site {id}"), definition: None, torznab: Some(Default::default()), native: None, newznab: None, base_url: "http://x/".into(), settings: Vec::new(), request_timeout_s: None, tags: Vec::new(), sync_profile: crate::store::apps::DEFAULT_PROFILE, options: Default::default(), source: Default::default() }
    }

    /// Uses counted by an indexer reach the store with the saver's next job (none of their
    /// own), and come back at the next start: the last day's only, per indexer and kind; a
    /// removed indexer's go with it.
    #[test]
    fn uses_are_kept_through_a_restart_for_a_day() {
        let d = dir("restart");
        let rt = rt();
        // The saver's job drops what is a day older than the real time.
        let now = crate::indexer::unix_now();
        {
            let store = Store::open(&d).expect("open");
            rt.block_on(store.call(|c| {
                sync_file(c, &[generic(1), generic(2)]).expect("sync");
                Ok(())
            }))
            .expect("store");
            let saver = Saver::new(store.clone());
            let ix = crate::indexer::Indexer::new(generic(1)).saving(&saver, None, None, None);
            let other = crate::indexer::Indexer::new(generic(2)).saving(&saver, None, None, None);
            ix.count(Use::Query, now - KEPT_S - 5);
            ix.count(Use::Query, now - 100);
            ix.count(Use::Grab, now - 50);
            other.count(Use::Grab, now - 10);
            let gone = crate::indexer::Indexer::new(generic(9)).saving(&saver, None, None, None);
            gone.count(Use::Query, now - 1);
            let stored = rt.block_on(store.call(|c| c.query_row("SELECT count(*) FROM indexer_use", [], |r| r.get::<_, i64>(0)))).expect("count");
            assert_eq!(stored, 0, "a use queues no write of its own");
            saver.queue();
            rt.block_on(saver.flush());
            let loaded = rt.block_on(store.call(move |c| load(c, now))).expect("load");
            assert_eq!(loaded.get(&1).map(|u| (u.queries.iter().copied().collect::<Vec<_>>(), u.grabs.iter().copied().collect::<Vec<_>>())), Some((vec![now - 100], vec![now - 50])), "the day-old one is not loaded");
            assert_eq!(loaded.get(&2).map(|u| u.grabs.len()), Some(1));
            assert!(!loaded.contains_key(&9), "an indexer not in the store");
            // Nearly a day later the write drops what is older.
            let later = now + KEPT_S - 20;
            rt.block_on(store.call(move |c| write(c, &[], later))).expect("write");
            assert_eq!(rt.block_on(store.call(|c| c.query_row("SELECT count(*) FROM indexer_use", [], |r| r.get::<_, i64>(0)))).expect("count"), 1, "only the grab at now - 10 is left");
            rt.block_on(store.call(|c| {
                sync_file(c, &[generic(1)]).expect("sync");
                Ok(())
            }))
            .expect("store");
            let loaded = rt.block_on(store.call(move |c| load(c, later))).expect("load");
            assert!(loaded.is_empty(), "indexer 1's are a day old; the removed indexer 2's went with it");
            rt.block_on(store.close());
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The day of uses is state meant to fill for a day and no longer (I1e, D-211): at the
    /// soak's rate (7,568 uses in 8 h over 16 indexers, written in batches) SQLite's page cache
    /// and the indexers' in-memory lists grow for a day, then settle while the day's oldest are
    /// dropped as new ones come: five days simulated. Measured, not assumed: the page cache by
    /// `SQLITE_DBSTATUS_CACHE_USED` on the writer's connection, the lists by their capacity.
    #[test]
    fn a_day_of_uses_fills_then_levels_off() {
        let d = dir("level");
        let rt = rt();
        let store = Store::open(&d).expect("open");
        let ids: Vec<u32> = (1..=16).collect();
        let configs: Vec<IndexerConfig> = ids.iter().map(|&i| generic(i)).collect();
        let at = rt
            .block_on(store.call(move |c| {
                sync_file(c, &configs).expect("sync");
                // One use every 3.8 s (946 an hour), the indexers in turn, written every 5 min.
                const STEP_S: i64 = 3_805;
                const BATCH_S: i64 = 300;
                let start = 1_800_000_000_i64;
                let mut lists: HashMap<u32, Uses> = HashMap::new();
                let (mut t_ms, mut n) = (0_i64, 0_usize);
                let mut at = Vec::new();
                for batch in 1..=(120 * 3600 / BATCH_S) {
                    let end = start + batch * BATCH_S;
                    let mut uses = Vec::new();
                    while start + t_ms / 1000 < end {
                        let (id, t) = (ids[n % ids.len()], start + t_ms / 1000);
                        let kind = if n % 15 == 0 { Use::Grab } else { Use::Query };
                        lists.entry(id).or_default().note(kind, t);
                        uses.push((id, kind, t));
                        t_ms += STEP_S;
                        n += 1;
                    }
                    write(c, &uses, end)?;
                    if (end - start) % (12 * 3600) == 0 || end - start == 8 * 3600 {
                        let (mut cur, mut high) = (0, 0);
                        // SAFETY: the handle is this open connection's; the call only reads a counter.
                        let rc = unsafe { rusqlite::ffi::sqlite3_db_status(c.handle(), rusqlite::ffi::SQLITE_DBSTATUS_CACHE_USED, &mut cur, &mut high, 0) };
                        assert_eq!(rc, 0, "sqlite3_db_status");
                        let rows: i64 = c.query_row("SELECT count(*) FROM indexer_use", [], |r| r.get(0))?;
                        let pages: i64 = c.query_row("PRAGMA page_count", [], |r| r.get(0))?;
                        let held: usize = lists.values().map(|u| (u.queries.capacity() + u.grabs.capacity()) * 8).sum();
                        at.push(((end - start) / 3600, rows, pages, cur as i64, held));
                    }
                }
                Ok(at)
            }))
            .expect("simulate");
        for (h, rows, pages, cache, held) in &at {
            eprintln!("after {h} h: {rows} uses stored in {pages} pages, page cache {} kB, lists {} kB", cache / 1024, held / 1024);
        }
        let by = |h: i64| at.iter().find(|a| a.0 == h).copied().expect("sampled");
        let (day, three) = (by(24), by(72));
        assert!(by(8).3 < by(12).3 && by(12).3 < day.3, "the cache fills during the first day");
        // The first days after leave the tables' pages a little emptier (inserts at one end,
        // deletes at the other, per indexer): measured +76 kB of cache by 72 h, nothing after.
        assert!(three.3 <= day.3 + day.3 / 10, "the page cache settles near a day's fill: {three:?} against {day:?}");
        for h in [84, 96, 108, 120] {
            let next = by(h);
            assert!((next.1 - day.1).abs() <= 2, "a day's uses stored, no more: {next:?} against {day:?}");
            assert_eq!((next.2, next.3, next.4), (three.2, three.3, three.4), "level after 72 h: {next:?} against {three:?}");
        }
        rt.block_on(store.close());
        let _ = std::fs::remove_dir_all(&d);
    }
}
