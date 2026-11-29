//! Per-indexer statistics from the history (HI-a2, D-258): `GET /stats`; and the metrics
//! endpoint, `GET /metrics` (`crate::metrics`).

use hyper::StatusCode;
use hyper::header::{CONTENT_TYPE, HeaderValue};
use serde_json::{Value, json};

use super::{Body, Call, Problem};
use crate::openapi::{Components, DateTime, Schema, api_object};
use crate::store::history::{Events, Tally};

api_object! {
    /// The history summed: by indexer, by indexer and app, and by app, over the time asked.
    pub struct Stats {
        /// The start of the time summed; null when every entry kept is summed.
        pub since: Option<DateTime>,
        /// The end of the time summed (not included); when not asked, just after now.
        pub until: DateTime,
        /// Every indexer with an entry in that time, by id.
        pub indexers: Vec<IndexerStats>,
        /// Every app (by its `User-Agent`'s product, as the history's `source`) with an entry in
        /// that time, over the indexers summed, by name.
        pub sources: Vec<SourceStats>,
    }
}

api_object! {
    /// One indexer's entries, summed.
    pub struct IndexerStats {
        pub indexer_id: u32,
        /// The indexer's name now.
        pub name: String,
        pub queries: EventStats,
        pub rss: EventStats,
        pub grabs: EventStats,
        /// The same, by app, by name.
        pub sources: Vec<SourceStats>,
    }
}

api_object! {
    /// One app's entries, summed.
    pub struct SourceStats {
        /// The product name of the app's `User-Agent` (`Sonarr`); empty for requests that sent
        /// none.
        pub source: String,
        pub queries: EventStats,
        pub rss: EventStats,
        pub grabs: EventStats,
    }
}

api_object! {
    /// The entries of one event (`query`, `rss` or `grab`, as the history names them).
    pub struct EventStats {
        /// Every one, whether it worked or not.
        pub count: u64,
        /// Those that failed.
        pub failed: u64,
        /// The mean time of those that worked, from the request's arrival to its end, in
        /// milliseconds; null when none worked.
        pub average_ms: Option<u32>,
        /// The 95th percentile time of those that worked (the smallest time at or above 95% of
        /// them), in milliseconds; null when none worked.
        pub p95_ms: Option<u32>,
    }
}

fn event(mut t: Tally) -> EventStats {
    EventStats { count: t.count, failed: t.failed, average_ms: t.average_ms(), p95_ms: t.p95_ms() }
}

fn source((source, e): (String, Events)) -> SourceStats {
    SourceStats { source, queries: event(e.query), rss: event(e.rss), grabs: event(e.grab) }
}

/// The query parameter `name` as RFC 3339, in unix milliseconds.
fn moment(call: &Call, name: &str) -> Result<Option<i64>, Problem> {
    let Some(v) = call.query.get(&name.to_ascii_lowercase()) else { return Ok(None) };
    crate::openapi::parse_rfc3339(v).map(Some).ok_or_else(|| Problem::new(StatusCode::BAD_REQUEST, format!("{name}: {v:?} is not an RFC 3339 time (2026-11-16T15:04:05Z).")))
}

fn time_of(ms: i64) -> DateTime {
    DateTime(std::time::UNIX_EPOCH + std::time::Duration::from_millis(ms.max(0) as u64))
}

pub(super) async fn stats(call: Call) -> Result<Stats, Problem> {
    let bad = |detail: String| Problem::new(StatusCode::BAD_REQUEST, detail);
    let indexers = super::search::numbers::<u32>(&call.query_text, "indexerIds").map_err(bad)?;
    let since = moment(&call, "since")?;
    // Without one, every entry until now, one that ended in this millisecond too (V12-a4).
    let until = moment(&call, "until")?.unwrap_or_else(|| call.state.now_ms().0 + 1);
    if since.is_some_and(|s| s >= until) {
        return Err(Problem::new(StatusCode::BAD_REQUEST, "since: it must be before until (now when left out)."));
    }
    let store = super::indexers::store_of(&call)?;
    // The entries still waiting for the store first, so every one that ended is summed.
    if let Some(saver) = &call.state.system.saver {
        saver.flush().await;
    }
    let summary = store.call(move |c| crate::store::history::summary(c, since, until, &indexers)).await.map_err(|e| {
        crate::log!(Error, "summing the history: {e}");
        Problem::new(StatusCode::INTERNAL_SERVER_ERROR, "The store could not read the history; dredgr's log says why.")
    })?;
    let indexers = summary
        .indexers
        .into_iter()
        .map(|(id, (all, by_source))| IndexerStats {
            indexer_id: id,
            name: call.state.indexer(id).map(|ix| ix.name.clone()).unwrap_or_default(),
            queries: event(all.query),
            rss: event(all.rss),
            grabs: event(all.grab),
            sources: by_source.into_iter().map(source).collect(),
        })
        .collect();
    Ok(Stats { since: since.map(time_of), until: time_of(until), indexers, sources: summary.sources.into_iter().map(source).collect() })
}

/// A scrape's text (`crate::metrics`).
pub struct MetricsText(String);

/// The text format's content type, as Prometheus asks for it.
const METRICS_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

impl Body for MetricsText {
    fn into_answer(self, status: u16) -> crate::api::Answer {
        let mut r = hyper::Response::new(crate::api::Reply::whole(self.0));
        *r.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
        r.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static(METRICS_TYPE));
        r
    }
}

impl Schema for MetricsText {
    const CONTENT_TYPE: &'static str = METRICS_TYPE;

    fn schema(_: &mut Components) -> Value {
        json!({ "type": "string", "description": "Prometheus's text exposition format, version 0.0.4." })
    }
}

pub(super) async fn metrics(call: Call) -> Result<MetricsText, Problem> {
    let s = &call.state;
    let counts = match &s.system.saver {
        Some(saver) => {
            // What is waiting for the store is counted as it is written.
            saver.flush().await;
            Some(saver)
        }
        None => None,
    };
    let now = s.now_ms();
    let gauges: Vec<crate::metrics::IndexerGauges> = super::indexers::by_id(&call)
        .iter()
        .map(|ix| {
            let status = ix.status(now);
            crate::metrics::IndexerGauges { id: ix.id, name: ix.name.clone(), enabled: ix.cfg.options.enable, backoff_s: ix.disabled(now).map_or(0, |(s, _)| s), failing: status.failing_since.is_some() }
        })
        .collect();
    let (begun, ended) = crate::alloc::requests();
    let heap = crate::metrics::heap_bytes();
    let store_cache_bytes = match &s.system.store {
        Some(store) => store.call(|c| Ok(crate::store::cache_bytes(c))).await.ok(),
        None => None,
    };
    let process = crate::metrics::Process {
        start_s: s.system.started.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()),
        requests_begun: begun,
        requests_ended: ended,
        resident_bytes: crate::metrics::resident_bytes(),
        heap_in_use_bytes: heap.map(|h| h.0),
        heap_free_bytes: heap.map(|h| h.1),
        store_cache_bytes,
    };
    let text = match counts {
        Some(saver) => saver.metrics().render(&gauges, &process),
        None => crate::metrics::Metrics::default().render(&gauges, &process),
    };
    Ok(MetricsText(text))
}
