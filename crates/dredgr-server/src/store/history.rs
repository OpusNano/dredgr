//! The history of queries and grabs in the store (`crate::history`, D-257): table `history`.
//!
//! - Written off the request path, many entries in one transaction ([`write`]) by the
//!   [`Saver`](super::Saver): with its next job, queued by the idle sweep every 15 s or as soon
//!   as 256 entries wait. A crash loses at most those; a clean stop writes them. An entry of an
//!   indexer no longer in the store is skipped.
//! - Read newest first ([`list`]), pruned by age ([`prune_old`], from the idle sweep).

use rusqlite::{Connection, params, params_from_iter};

use crate::history::{Entry, Event, Route, Upstream, What, query_text};

/// Write `entries` (in the order they ended) in one transaction.
pub fn write(conn: &mut Connection, entries: &[Entry]) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    {
        let mut insert = tx.prepare(
            "INSERT INTO history (at_ms, indexer, event, route, source, query, successful, results, elapsed_ms, upstream, error, status, content_type, bytes, excerpt)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15 WHERE EXISTS (SELECT 1 FROM indexer WHERE id = ?2)",
        )?;
        for e in entries {
            let query = match &e.what {
                What::Query(q) => query_text(q),
                What::Title(t) => t.clone(),
            };
            let answer = e.answer.as_deref();
            insert.execute(params![
                e.at_ms,
                e.indexer,
                e.event.word(),
                e.route.word(),
                e.source,
                query,
                e.successful,
                e.results,
                e.elapsed_ms,
                e.upstream.word(),
                e.error,
                e.status.or(answer.map(|a| a.status)),
                answer.map(|a| a.content_type.as_str()),
                answer.map(|a| a.bytes as i64),
                answer.map(crate::history::Glimpse::text),
            ])?;
        }
    }
    tx.commit()
}

/// How often the idle sweep prunes the history.
pub const PRUNE_EVERY: std::time::Duration = std::time::Duration::from_secs(3600);

/// Queue the pruning of the entries more than `days` days before `now_ms` (none with 0 days);
/// never waits for the store.
pub fn prune_old(store: &super::Store, days: u32, now_ms: i64) {
    if days == 0 {
        return;
    }
    let before = now_ms - i64::from(days) * 86_400_000;
    store.submit(move |c| {
        if let Err(e) = prune(c, before) {
            eprintln!("dredgr: pruning the history: {e}");
        }
    });
}

/// Drop the entries that ended before `before_ms` (Unix milliseconds); how many.
pub fn prune(conn: &Connection, before_ms: i64) -> rusqlite::Result<usize> {
    conn.execute("DELETE FROM history WHERE at_ms < ?1", [before_ms])
}

/// What [`list`] picks.
#[derive(Clone, Debug, Default)]
pub struct Filter {
    /// These indexers only; all when empty.
    pub indexers: Vec<u32>,
    /// These events only; all when empty.
    pub events: Vec<Event>,
    pub successful: Option<bool>,
    /// Entries older than this one (by id) only: the next page.
    pub before: Option<i64>,
    /// Entries that ended at or after this time (Unix milliseconds) only.
    pub since_ms: Option<i64>,
    pub limit: u32,
}

/// An entry as stored.
#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub id: i64,
    pub at_ms: i64,
    pub indexer: u32,
    pub event: Event,
    pub route: Route,
    pub source: String,
    pub query: String,
    pub successful: bool,
    pub results: Option<u32>,
    pub elapsed_ms: u32,
    pub upstream: Upstream,
    pub error: Option<String>,
    pub status: Option<u16>,
    pub content_type: Option<String>,
    pub bytes: Option<u64>,
    pub excerpt: Option<String>,
}

fn word<T: Copy>(all: &[T], word: fn(T) -> &'static str, text: &str) -> rusqlite::Result<T> {
    all.iter().copied().find(|&v| word(v) == text).ok_or_else(|| rusqlite::Error::InvalidColumnType(0, text.to_string(), rusqlite::types::Type::Text))
}

/// The entries `filter` picks, newest first, at most `filter.limit`.
pub fn list(conn: &Connection, filter: &Filter) -> rusqlite::Result<Vec<Listed>> {
    let mut sql = String::from("SELECT id, at_ms, indexer, event, route, source, query, successful, results, elapsed_ms, upstream, error, status, content_type, bytes, excerpt FROM history WHERE 1");
    let mut values: Vec<rusqlite::types::Value> = Vec::new();
    let mut list_of = |sql: &mut String, column: &str, items: Vec<rusqlite::types::Value>| {
        if !items.is_empty() {
            sql.push_str(&format!(" AND {column} IN ({})", vec!["?"; items.len()].join(",")));
            values.extend(items);
        }
    };
    list_of(&mut sql, "indexer", filter.indexers.iter().map(|&i| i64::from(i).into()).collect());
    list_of(&mut sql, "event", filter.events.iter().map(|e| e.word().to_string().into()).collect());
    if let Some(s) = filter.successful {
        sql.push_str(" AND successful = ?");
        values.push(i64::from(s).into());
    }
    if let Some(b) = filter.before {
        sql.push_str(" AND id < ?");
        values.push(b.into());
    }
    if let Some(s) = filter.since_ms {
        sql.push_str(" AND at_ms >= ?");
        values.push(s.into());
    }
    sql.push_str(" ORDER BY id DESC LIMIT ?");
    values.push(i64::from(filter.limit).into());
    let mut q = conn.prepare(&sql)?;
    let rows = q.query_map(params_from_iter(values), |r| {
        Ok(Listed {
            id: r.get(0)?,
            at_ms: r.get(1)?,
            indexer: r.get(2)?,
            event: word(&[Event::Query, Event::Rss, Event::Grab], Event::word, &r.get::<_, String>(3)?)?,
            route: word(&[Route::Feed, Route::Search], Route::word, &r.get::<_, String>(4)?)?,
            source: r.get(5)?,
            query: r.get(6)?,
            successful: r.get(7)?,
            results: r.get(8)?,
            elapsed_ms: r.get(9)?,
            upstream: word(&[Upstream::Asked, Upstream::Shared, Upstream::NotAsked], Upstream::word, &r.get::<_, String>(10)?)?,
            error: r.get(11)?,
            status: r.get(12)?,
            content_type: r.get(13)?,
            bytes: r.get::<_, Option<i64>>(14)?.map(|b| b as u64),
            excerpt: r.get(15)?,
        })
    })?;
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::IndexerConfig;
    use crate::history::Glimpse;
    use crate::store::indexers::sync_file;
    use crate::store::{Saver, Store};
    use dredgr_engine::search::{Query, SearchType};

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("dredgr-store-history-{}-{name}", std::process::id()));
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

    fn entry(indexer: u32, at_ms: i64) -> Entry {
        Entry {
            at_ms,
            indexer,
            event: Event::Query,
            route: Route::Feed,
            source: "Sonarr".into(),
            what: What::Query(Box::new(Query { kind: SearchType::Tv, q: Some("show".into()), season: Some("1".into()), ..Query::default() })),
            successful: true,
            results: Some(12),
            elapsed_ms: 340,
            upstream: Upstream::Asked,
            error: None,
            status: None,
            answer: None,
        }
    }

    /// Entries reach the store through the saver, every field as given; read back newest first,
    /// filtered and paged; an unknown indexer's skipped; a deleted indexer's go with it; pruned
    /// by age, none with 0 days.
    #[test]
    fn entries_are_written_listed_and_pruned() {
        let d = dir("roundtrip");
        let rt = rt();
        let store = Store::open(&d).expect("open");
        rt.block_on(store.call(|c| {
            sync_file(c, &[generic(1), generic(2)]).expect("sync");
            Ok(())
        }))
        .expect("indexers");
        let saver = Saver::new(store.clone());
        let mut failed = entry(2, 2_000);
        failed.successful = false;
        failed.results = None;
        failed.error = Some("the site answered 503".into());
        failed.status = Some(503);
        failed.upstream = Upstream::Shared;
        let mut empty = entry(1, 3_000);
        empty.results = Some(0);
        empty.answer = Some(Box::new(Glimpse { status: 200, content_type: "text/html".into(), bytes: 5_000, head: b"<title>Login</title>".to_vec() }));
        let mut grab = entry(1, 4_000);
        grab.event = Event::Grab;
        grab.what = What::Title("Show.S01E01.1080p".into());
        grab.results = None;
        for e in [entry(1, 1_000), failed, empty, grab, entry(9, 5_000)] {
            saver.save_history(e);
        }
        rt.block_on(saver.flush());
        let all = |f: Filter| rt.block_on(store.call(move |c| list(c, &f))).expect("list");
        let got = all(Filter { limit: 10, ..Filter::default() });
        assert_eq!(got.iter().map(|l| (l.indexer, l.at_ms)).collect::<Vec<_>>(), [(1, 4_000), (1, 3_000), (2, 2_000), (1, 1_000)], "newest first, indexer 9's skipped");
        assert_eq!(
            (got[3].event, got[3].route, got[3].source.as_str(), got[3].query.as_str(), got[3].successful, got[3].results, got[3].elapsed_ms, got[3].upstream),
            (Event::Query, Route::Feed, "Sonarr", "t=tvsearch&q=show&season=1", true, Some(12), 340, Upstream::Asked)
        );
        assert_eq!((got[2].successful, got[2].error.as_deref(), got[2].status, got[2].upstream, got[2].excerpt.as_deref()), (false, Some("the site answered 503"), Some(503), Upstream::Shared, None));
        assert_eq!((got[1].results, got[1].status, got[1].content_type.as_deref(), got[1].bytes, got[1].excerpt.as_deref()), (Some(0), Some(200), Some("text/html"), Some(5_000), Some("<title>Login</title>")));
        assert_eq!((got[0].event, got[0].query.as_str(), got[0].results), (Event::Grab, "Show.S01E01.1080p", None));
        // Filters and paging.
        let ids = |f: Filter| all(f).iter().map(|l| l.at_ms).collect::<Vec<_>>();
        assert_eq!(ids(Filter { indexers: vec![2], limit: 10, ..Filter::default() }), [2_000]);
        assert_eq!(ids(Filter { events: vec![Event::Grab, Event::Rss], limit: 10, ..Filter::default() }), [4_000]);
        assert_eq!(ids(Filter { successful: Some(false), limit: 10, ..Filter::default() }), [2_000]);
        assert_eq!(ids(Filter { since_ms: Some(3_000), limit: 10, ..Filter::default() }), [4_000, 3_000]);
        let first = all(Filter { limit: 2, ..Filter::default() });
        assert_eq!(ids(Filter { before: Some(first[1].id), limit: 2, ..Filter::default() }), [2_000, 1_000], "the next page");
        // Pruned by age (0 days keeps everything); a deleted indexer's entries go with it.
        prune_old(&store, 0, 1_000 + 86_400_000);
        assert_eq!(ids(Filter { limit: 10, ..Filter::default() }).len(), 4, "0 days: none pruned");
        prune_old(&store, 1, 2_000 + 86_400_000);
        assert_eq!(ids(Filter { limit: 10, ..Filter::default() }), [4_000, 3_000, 2_000], "older than a day");
        rt.block_on(store.call(|c| c.execute("DELETE FROM indexer WHERE id = 2", []))).expect("delete");
        assert_eq!(ids(Filter { limit: 10, ..Filter::default() }), [4_000, 3_000]);
        rt.block_on(store.close());
    }
}
