//! The history of queries and grabs in the store (`crate::history`): table `history`.
//!
//! - Written off the request path, many entries in one transaction ([`write`]) by the
//!   [`Saver`](super::Saver): with its next job, queued by the idle sweep every 15 s or as soon
//!   as 256 entries wait. A crash loses at most those; a clean stop writes them. An entry of an
//!   indexer no longer in the store is skipped.
//! - Read newest first ([`list`]), pruned by age ([`prune_old`], from the idle sweep).

use rusqlite::{Connection, params, params_from_iter};

use crate::history::{Entry, Event, Route, Upstream, What};

/// History entries waiting for the store, packed: each one's fixed fields a [`Row`],
/// its texts one after another in one buffer. The [`Saver`](super::Saver) keeps two and reuses
/// them from write to write, so an entry waiting holds no allocation of its own: the request's
/// query and strings are freed with the request, not up to 15 s later amid the heap the next
/// searches reuse.
#[derive(Debug, Default)]
pub struct Packed {
    rows: Vec<Row>,
    text: String,
}

/// An entry's fixed fields; its texts are in [`Packed`]'s buffer.
#[derive(Debug)]
pub struct Row {
    pub at_ms: i64,
    pub indexer: u32,
    pub event: Event,
    pub route: Route,
    pub successful: bool,
    pub results: Option<u32>,
    pub elapsed_ms: u32,
    pub upstream: Upstream,
    status: Option<u16>,
    error: bool,
    /// The glimpse's status and size, when there is one.
    answer: Option<(u16, u64)>,
    /// Where its source, query, error, content type and excerpt end in the buffer, each
    /// starting where the one before ended (the first where the row before ended).
    ends: [usize; 5],
}

/// An entry's texts: source, query (or grab title), error, content type, excerpt; those it does
/// not have are empty.
pub type Texts<'a> = [&'a str; 5];

impl Packed {
    /// Add `e` at the end: its texts copied in, the query's put together.
    pub fn push(&mut self, e: &Entry) {
        let t = &mut self.text;
        let mut ends = [0; 5];
        t.push_str(&e.source);
        ends[0] = t.len();
        match &e.what {
            What::Query(q) => crate::history::push_query_text(q, t),
            What::Title(title) => t.push_str(title),
        }
        ends[1] = t.len();
        t.push_str(e.error.as_deref().unwrap_or(""));
        ends[2] = t.len();
        let answer = e.answer.as_deref();
        t.push_str(answer.map_or("", |a| a.content_type.as_str()));
        ends[3] = t.len();
        if let Some(a) = answer {
            a.push_text(t);
        }
        ends[4] = t.len();
        self.rows.push(Row {
            at_ms: e.at_ms,
            indexer: e.indexer,
            event: e.event,
            route: e.route,
            successful: e.successful,
            results: e.results,
            elapsed_ms: e.elapsed_ms,
            upstream: e.upstream,
            status: e.status,
            error: e.error.is_some(),
            answer: answer.map(|a| (a.status, a.bytes)),
            ends,
        });
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Empty, its buffers kept for the next entries.
    pub fn clear(&mut self) {
        self.rows.clear();
        self.text.clear();
    }

    /// The entries in the order added.
    pub fn iter(&self) -> impl Iterator<Item = (&Row, Texts<'_>)> {
        let mut from = 0;
        self.rows.iter().map(move |r| {
            let mut texts = [""; 5];
            for (t, &end) in texts.iter_mut().zip(&r.ends) {
                *t = &self.text[from..end];
                from = end;
            }
            (r, texts)
        })
    }

    /// Where the buffers are and what they hold room for (a test of their reuse).
    #[cfg(test)]
    pub(crate) fn buffers(&self) -> ((*const Row, usize), (*const u8, usize)) {
        ((self.rows.as_ptr(), self.rows.capacity()), (self.text.as_ptr(), self.text.capacity()))
    }
}

/// Write `entries` (in the order they ended) in one transaction.
pub fn write(conn: &mut Connection, entries: &Packed) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    {
        let mut insert = tx.prepare(
            "INSERT INTO history (at_ms, indexer, event, route, source, query, successful, results, elapsed_ms, upstream, error, status, content_type, bytes, excerpt)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15 WHERE EXISTS (SELECT 1 FROM indexer WHERE id = ?2)",
        )?;
        for (r, [source, query, error, content_type, excerpt]) in entries.iter() {
            insert.execute(params![
                r.at_ms,
                r.indexer,
                r.event.word(),
                r.route.word(),
                source,
                query,
                r.successful,
                r.results,
                r.elapsed_ms,
                r.upstream.word(),
                r.error.then_some(error),
                r.status.or(r.answer.map(|a| a.0)),
                r.answer.map(|_| content_type),
                r.answer.map(|a| a.1 as i64),
                r.answer.map(|_| excerpt),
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
            crate::log!(Error, "pruning the history: {e}");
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
    /// These sources only (the `User-Agent`'s product; `""` the entries that had none); all
    /// when empty.
    pub sources: Vec<String>,
    /// Entries older than this one (by id) only: the next page.
    pub before: Option<i64>,
    /// Entries newer than this one (by id) only: the page before. Alone (no `before`), the
    /// `limit` entries just after it, not the newest.
    pub after: Option<i64>,
    /// Entries that ended at or after this time (Unix milliseconds) only.
    pub since_ms: Option<i64>,
    pub limit: u32,
}

impl Filter {
    /// The filters but `before`, `after` and `limit`, as `AND ...` with their values.
    fn picks(&self) -> (String, Vec<rusqlite::types::Value>) {
        let (mut sql, mut values) = (String::new(), Vec::new());
        let mut list_of = |sql: &mut String, column: &str, items: Vec<rusqlite::types::Value>| {
            if !items.is_empty() {
                sql.push_str(&format!(" AND {column} IN ({})", vec!["?"; items.len()].join(",")));
                values.extend(items);
            }
        };
        list_of(&mut sql, "indexer", self.indexers.iter().map(|&i| i64::from(i).into()).collect());
        list_of(&mut sql, "event", self.events.iter().map(|e| e.word().to_string().into()).collect());
        list_of(&mut sql, "source", self.sources.iter().map(|s| s.clone().into()).collect());
        if let Some(s) = self.successful {
            sql.push_str(" AND successful = ?");
            values.push(i64::from(s).into());
        }
        if let Some(s) = self.since_ms {
            sql.push_str(" AND at_ms >= ?");
            values.push(s.into());
        }
        (sql, values)
    }

    /// Whether the page runs up from `after` (only `after` given).
    fn upward(&self) -> bool {
        self.after.is_some() && self.before.is_none()
    }
}

/// A page of [`list`] and where it stands among all the entries the filter picks.
#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    /// Newest first.
    pub entries: Vec<Listed>,
    /// The `before` that asks for the older entries; None when no older one is picked.
    pub older: Option<i64>,
    /// The `after` that asks for the newer entries; None when no newer one is picked (a page
    /// asked without `before` or `after` is the newest).
    pub newer: Option<i64>,
    /// Every entry the filter picks, without `before`, `after` and `limit`.
    pub total: u64,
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
    all.iter()
        .copied()
        .find(|&v| word(v) == text)
        .ok_or_else(|| rusqlite::Error::InvalidColumnType(0, text.to_string(), rusqlite::types::Type::Text))
}

/// The entries `filter` picks, newest first, at most `filter.limit`.
pub fn list(conn: &Connection, filter: &Filter) -> rusqlite::Result<Vec<Listed>> {
    let (picks, mut values) = filter.picks();
    let mut sql = format!(
        "SELECT id, at_ms, indexer, event, route, source, query, successful, results, elapsed_ms, upstream, error, status, content_type, bytes, excerpt FROM history WHERE 1{picks}"
    );
    if let Some(b) = filter.before {
        sql.push_str(" AND id < ?");
        values.push(b.into());
    }
    if let Some(a) = filter.after {
        sql.push_str(" AND id > ?");
        values.push(a.into());
    }
    sql.push_str(if filter.upward() { " ORDER BY id ASC LIMIT ?" } else { " ORDER BY id DESC LIMIT ?" });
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
            upstream: word(
                &[Upstream::Asked, Upstream::Shared, Upstream::NotAsked],
                Upstream::word,
                &r.get::<_, String>(10)?,
            )?,
            error: r.get(11)?,
            status: r.get(12)?,
            content_type: r.get(13)?,
            bytes: r.get::<_, Option<i64>>(14)?.map(|b| b as u64),
            excerpt: r.get(15)?,
        })
    })?;
    let mut rows = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    if filter.upward() {
        rows.reverse();
    }
    Ok(rows)
}

/// The page `filter` picks ([`list`]), with whether older and newer entries are picked and how
/// many are in all: one entry more than the page is read in the direction it runs, the other
/// way is asked, so neither link leads to an empty page.
pub fn page(conn: &Connection, filter: &Filter) -> rusqlite::Result<Page> {
    let limit = filter.limit as usize;
    let mut entries = list(conn, &Filter { limit: filter.limit.saturating_add(1), ..filter.clone() })?;
    let more = entries.len() > limit;
    let (picks, values) = filter.picks();
    let any = |cmp: &str, id: i64| -> rusqlite::Result<bool> {
        let mut v = values.clone();
        v.push(id.into());
        conn.query_row(
            &format!("SELECT EXISTS (SELECT 1 FROM history WHERE 1{picks} AND id {cmp} ?)"),
            params_from_iter(v),
            |r| r.get(0),
        )
    };
    let (older, newer) = if filter.upward() {
        if more {
            entries.remove(0);
        }
        let after = filter.after.unwrap_or_default();
        let bound = entries.last().map_or(after.saturating_add(1), |l| l.id);
        (any("<", bound)?.then_some(bound), more.then(|| entries.first().map(|l| l.id)).flatten())
    } else {
        entries.truncate(limit);
        let newer = match filter.before {
            None => None,
            Some(before) => {
                let bound = entries.first().map_or(before.saturating_sub(1), |l| l.id);
                any(">", bound)?.then_some(bound)
            }
        };
        (more.then(|| entries.last().map(|l| l.id)).flatten(), newer)
    };
    let total = conn.query_row(
        &format!("SELECT COUNT(*) FROM history WHERE 1{picks}"),
        params_from_iter(values.clone()),
        |r| r.get::<_, i64>(0),
    )? as u64;
    Ok(Page { entries, older, newer, total })
}

/// One kind of entry's counts and times.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tally {
    pub count: u64,
    pub failed: u64,
    /// The elapsed milliseconds of those that worked, in no order until [`Tally::p95_ms`].
    times: Vec<u32>,
}

impl Tally {
    fn add(&mut self, successful: bool, elapsed_ms: u32) {
        self.count += 1;
        if successful {
            self.times.push(elapsed_ms);
        } else {
            self.failed += 1;
        }
    }

    /// The mean time of those that worked, rounded to the millisecond; none when none worked.
    pub fn average_ms(&self) -> Option<u32> {
        let n = self.times.len() as u64;
        (n > 0).then(|| ((self.times.iter().map(|&t| u64::from(t)).sum::<u64>() + n / 2) / n) as u32)
    }

    /// How many worked, and their times summed in milliseconds (to average several tallies).
    pub fn worked_ms(&self) -> (u64, u64) {
        (self.times.len() as u64, self.times.iter().map(|&t| u64::from(t)).sum())
    }

    /// The 95th percentile time of those that worked (nearest rank: the smallest time at or
    /// above 95% of them); none when none worked.
    pub fn p95_ms(&mut self) -> Option<u32> {
        if self.times.is_empty() {
            return None;
        }
        let rank = (self.times.len() * 95).div_ceil(100).max(1);
        let (_, t, _) = self.times.select_nth_unstable(rank - 1);
        Some(*t)
    }
}

/// Queries, RSS searches and grabs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Events {
    pub query: Tally,
    pub rss: Tally,
    pub grab: Tally,
}

impl Events {
    fn of(&mut self, e: Event) -> &mut Tally {
        match e {
            Event::Query => &mut self.query,
            Event::Rss => &mut self.rss,
            Event::Grab => &mut self.grab,
        }
    }
}

/// The history summed by indexer, by indexer and source, and by source.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    /// By indexer id: its totals, and the same by source.
    pub indexers: std::collections::BTreeMap<u32, (Events, std::collections::BTreeMap<String, Events>)>,
    /// By source, over every indexer summed.
    pub sources: std::collections::BTreeMap<String, Events>,
}

/// The entries that ended from `since_ms` (all kept when none) to before `until_ms`, of
/// `indexers` (every one when empty), summed.
pub fn summary(conn: &Connection, since_ms: Option<i64>, until_ms: i64, indexers: &[u32]) -> rusqlite::Result<Summary> {
    let mut sql = String::from(
        "SELECT indexer, source, event, successful, elapsed_ms FROM history WHERE at_ms >= ? AND at_ms < ?",
    );
    let mut values: Vec<rusqlite::types::Value> = vec![since_ms.unwrap_or(i64::MIN).into(), until_ms.into()];
    if !indexers.is_empty() {
        sql.push_str(&format!(" AND indexer IN ({})", vec!["?"; indexers.len()].join(",")));
        values.extend(indexers.iter().map(|&i| i64::from(i).into()));
    }
    let mut q = conn.prepare(&sql)?;
    let mut rows = q.query(params_from_iter(values))?;
    let mut out = Summary::default();
    while let Some(r) = rows.next()? {
        let (indexer, event, successful, elapsed): (u32, Event, bool, u32) = (
            r.get(0)?,
            word(&[Event::Query, Event::Rss, Event::Grab], Event::word, r.get_ref(2)?.as_str()?)?,
            r.get(3)?,
            r.get(4)?,
        );
        let source = r.get_ref(1)?.as_str()?;
        let (all, by_source) = out.indexers.entry(indexer).or_default();
        all.of(event).add(successful, elapsed);
        match by_source.get_mut(source) {
            Some(e) => e.of(event).add(successful, elapsed),
            None => by_source.entry(source.to_string()).or_default().of(event).add(successful, elapsed),
        }
        match out.sources.get_mut(source) {
            Some(e) => e.of(event).add(successful, elapsed),
            None => out.sources.entry(source.to_string()).or_default().of(event).add(successful, elapsed),
        }
    }
    Ok(out)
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
        IndexerConfig {
            id,
            name: format!("site {id}"),
            definition: None,
            torznab: Some(Default::default()),
            native: None,
            newznab: None,
            base_url: "http://x/".into(),
            settings: Vec::new(),
            request_timeout_s: None,
            tags: Vec::new(),
            sync_profile: crate::store::apps::DEFAULT_PROFILE,
            options: Default::default(),
            source: Default::default(),
        }
    }

    fn entry(indexer: u32, at_ms: i64) -> Entry {
        Entry {
            at_ms,
            indexer,
            event: Event::Query,
            route: Route::Feed,
            source: "Sonarr".into(),
            what: What::Query(Box::new(Query {
                kind: SearchType::Tv,
                q: Some("show".into()),
                season: Some("1".into()),
                ..Query::default()
            })),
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
        empty.answer = Some(Box::new(Glimpse {
            status: 200,
            content_type: "text/html".into(),
            bytes: 5_000,
            head: b"<title>Login</title>".to_vec(),
        }));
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
        assert_eq!(
            got.iter().map(|l| (l.indexer, l.at_ms)).collect::<Vec<_>>(),
            [(1, 4_000), (1, 3_000), (2, 2_000), (1, 1_000)],
            "newest first, indexer 9's skipped"
        );
        assert_eq!(
            (
                got[3].event,
                got[3].route,
                got[3].source.as_str(),
                got[3].query.as_str(),
                got[3].successful,
                got[3].results,
                got[3].elapsed_ms,
                got[3].upstream
            ),
            (Event::Query, Route::Feed, "Sonarr", "t=tvsearch&q=show&season=1", true, Some(12), 340, Upstream::Asked)
        );
        assert_eq!(
            (got[2].successful, got[2].error.as_deref(), got[2].status, got[2].upstream, got[2].excerpt.as_deref()),
            (false, Some("the site answered 503"), Some(503), Upstream::Shared, None)
        );
        assert_eq!(
            (got[1].results, got[1].status, got[1].content_type.as_deref(), got[1].bytes, got[1].excerpt.as_deref()),
            (Some(0), Some(200), Some("text/html"), Some(5_000), Some("<title>Login</title>"))
        );
        assert_eq!((got[0].event, got[0].query.as_str(), got[0].results), (Event::Grab, "Show.S01E01.1080p", None));
        let ids = |f: Filter| all(f).iter().map(|l| l.at_ms).collect::<Vec<_>>();
        assert_eq!(ids(Filter { indexers: vec![2], limit: 10, ..Filter::default() }), [2_000]);
        assert_eq!(ids(Filter { events: vec![Event::Grab, Event::Rss], limit: 10, ..Filter::default() }), [4_000]);
        assert_eq!(ids(Filter { successful: Some(false), limit: 10, ..Filter::default() }), [2_000]);
        assert_eq!(ids(Filter { since_ms: Some(3_000), limit: 10, ..Filter::default() }), [4_000, 3_000]);
        let first = all(Filter { limit: 2, ..Filter::default() });
        assert_eq!(
            ids(Filter { before: Some(first[1].id), limit: 2, ..Filter::default() }),
            [2_000, 1_000],
            "the next page"
        );
        let pages = |f: Filter| {
            let p = rt.block_on(store.call(move |c| page(c, &f))).expect("page");
            (p.entries.iter().map(|l| l.at_ms).collect::<Vec<_>>(), p.older, p.newer, p.total)
        };
        let id = |at: i64| got.iter().find(|l| l.at_ms == at).expect("entry").id;
        let f = |before: Option<i64>, after: Option<i64>| Filter { before, after, limit: 2, ..Filter::default() };
        assert_eq!(pages(f(None, None)), (vec![4_000, 3_000], Some(id(3_000)), None, 4), "the newest");
        assert_eq!(
            pages(f(Some(id(3_000)), None)),
            (vec![2_000, 1_000], None, Some(id(2_000)), 4),
            "a full last page has no older"
        );
        assert_eq!(
            pages(f(None, Some(id(1_000)))),
            (vec![3_000, 2_000], Some(id(2_000)), Some(id(3_000)), 4),
            "up from the oldest: the two just after it"
        );
        assert_eq!(pages(f(None, Some(id(2_000)))), (vec![4_000, 3_000], Some(id(3_000)), None, 4), "up to the newest");
        assert_eq!(
            pages(f(None, Some(id(4_000)))),
            (vec![], Some(id(4_000) + 1), None, 4),
            "nothing newer: older leads to the newest"
        );
        assert_eq!(
            pages(f(Some(id(1_000)), None)),
            (vec![], None, Some(id(1_000) - 1), 4),
            "nothing older: newer leads to the oldest"
        );
        assert_eq!(
            pages(Filter { indexers: vec![1], ..f(Some(id(3_000)), None) }),
            (vec![1_000], None, Some(id(1_000)), 3),
            "filtered: the indexer's count"
        );
        assert_eq!(pages(Filter { sources: vec!["Sonarr".into()], ..f(None, None) }).3, 4);
        assert_eq!(
            pages(Filter { sources: vec!["Radarr".into(), String::new()], ..f(None, None) }),
            (vec![], None, None, 0),
            "another app, or none"
        );
        prune_old(&store, 0, 1_000 + 86_400_000);
        assert_eq!(ids(Filter { limit: 10, ..Filter::default() }).len(), 4, "0 days: none pruned");
        prune_old(&store, 1, 2_000 + 86_400_000);
        assert_eq!(ids(Filter { limit: 10, ..Filter::default() }), [4_000, 3_000, 2_000], "older than a day");
        rt.block_on(store.call(|c| c.execute("DELETE FROM indexer WHERE id = 2", []))).expect("delete");
        assert_eq!(
            ids(Filter { limit: 10, ..Filter::default() }),
            [4_000, 3_000],
            "a deleted indexer's entries go with it"
        );
        rt.block_on(store.close());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Entries waiting hold no allocation of their own: they are packed into two sets
    /// of buffers the saver swaps at each write and reuses, so after the first two batches every
    /// batch of the same entries lands in the same two buffers without growing them, and every
    /// entry is written.
    #[test]
    fn waiting_entries_reuse_two_sets_of_buffers() {
        let d = dir("reuse");
        let rt = rt();
        let store = Store::open(&d).expect("open");
        rt.block_on(store.call(|c| {
            sync_file(c, &[generic(1)]).expect("sync");
            Ok(())
        }))
        .expect("indexers");
        let saver = Saver::new(store.clone());
        let mut seen = Vec::new();
        for round in 0..6 {
            for i in 0..100 {
                let mut e = entry(1, round * 1_000 + i);
                e.error = Some(format!("the site answered {i}"));
                saver.save_history(e);
            }
            seen.push(saver.history_buffers());
            rt.block_on(saver.flush());
        }
        assert!(seen[0].0.1 >= 100 && seen[0].1.1 > 0, "the first batch's buffers: {seen:?}");
        assert_ne!(seen[0], seen[1], "the second batch fills the other set while the first is written");
        for (i, b) in seen.iter().enumerate().skip(2) {
            assert_eq!(*b, seen[i % 2], "batch {i} in the buffers of batch {}: {seen:?}", i % 2);
        }
        let n: i64 = rt
            .block_on(store.call(|c| {
                c.query_row("SELECT count(*) FROM history WHERE error LIKE 'the site answered %'", [], |r| r.get(0))
            }))
            .expect("count");
        assert_eq!(n, 600);
        rt.block_on(store.close());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The 95th percentile by nearest rank, the mean rounded; failures counted but not timed.
    #[test]
    fn a_tally_times_only_what_worked() {
        let mut t = Tally::default();
        assert_eq!((t.average_ms(), t.p95_ms()), (None, None));
        t.add(false, 90_000);
        assert_eq!((t.count, t.failed, t.average_ms(), t.p95_ms()), (1, 1, None, None));
        for ms in (1..=100).rev() {
            t.add(true, ms);
        }
        assert_eq!((t.count, t.failed, t.average_ms(), t.p95_ms()), (101, 1, Some(51), Some(95)), "50.5 rounds up");
        let mut one = Tally::default();
        one.add(true, 7);
        assert_eq!((one.average_ms(), one.p95_ms()), (Some(7), Some(7)));
        let mut twenty = Tally::default();
        (1..=20).for_each(|ms| twenty.add(true, ms));
        assert_eq!(twenty.p95_ms(), Some(19), "rank 19 of 20");
    }

    /// Summed by indexer, by indexer and source, and by source, within the times and indexers
    /// asked.
    #[test]
    fn the_history_summed_by_indexer_and_source() {
        let d = dir("summary");
        let rt = rt();
        let store = Store::open(&d).expect("open");
        rt.block_on(store.call(|c| {
            sync_file(c, &[generic(1), generic(2)]).expect("sync");
            Ok(())
        }))
        .expect("indexers");
        let e = |indexer: u32, at_ms: i64, source: &str, event: Event, successful: bool, elapsed_ms: u32| Entry {
            source: source.into(),
            event,
            successful,
            elapsed_ms,
            ..entry(indexer, at_ms)
        };
        let entries = [
            e(1, 1_000, "Sonarr", Event::Query, true, 100),
            e(1, 2_000, "Sonarr", Event::Query, false, 30_000),
            e(1, 3_000, "Radarr", Event::Query, true, 300),
            e(1, 4_000, "Sonarr", Event::Rss, true, 50),
            e(2, 5_000, "Sonarr", Event::Grab, true, 20),
            e(2, 6_000, "", Event::Query, true, 900),
            e(1, 9_000, "Sonarr", Event::Query, true, 1),
        ];
        let mut packed = Packed::default();
        entries.iter().for_each(|e| packed.push(e));
        rt.block_on(store.call(move |c| write(c, &packed))).expect("write");
        let sum = |since: Option<i64>, until: i64, ids: Vec<u32>| {
            rt.block_on(store.call(move |c| summary(c, since, until, &ids))).expect("summary")
        };
        let mut s = sum(None, 9_000, Vec::new());
        assert_eq!(s.indexers.keys().copied().collect::<Vec<_>>(), [1, 2]);
        let (one, by_source) = s.indexers.get_mut(&1).expect("indexer 1");
        assert_eq!(
            (one.query.count, one.query.failed, one.query.average_ms(), one.query.p95_ms()),
            (3, 1, Some(200), Some(300)),
            "the one at 9,000 is not before until"
        );
        assert_eq!((one.rss.count, one.grab.count), (1, 0));
        assert_eq!(by_source.keys().map(String::as_str).collect::<Vec<_>>(), ["Radarr", "Sonarr"]);
        assert_eq!(
            (
                by_source["Sonarr"].query.count,
                by_source["Sonarr"].query.failed,
                by_source["Sonarr"].rss.count,
                by_source["Radarr"].query.count
            ),
            (2, 1, 1, 1)
        );
        assert_eq!(s.sources.keys().map(String::as_str).collect::<Vec<_>>(), ["", "Radarr", "Sonarr"]);
        assert_eq!(
            (s.sources["Sonarr"].query.count, s.sources["Sonarr"].grab.count, s.sources[""].query.count),
            (2, 1, 1)
        );
        let s = sum(Some(4_000), 10_000, vec![1]);
        assert_eq!(s.indexers.keys().copied().collect::<Vec<_>>(), [1]);
        assert_eq!((s.indexers[&1].0.query.count, s.indexers[&1].0.rss.count), (1, 1));
        assert_eq!(sum(Some(20_000), 30_000, Vec::new()), Summary::default());
        rt.block_on(store.close());
        let _ = std::fs::remove_dir_all(&d);
    }
}
