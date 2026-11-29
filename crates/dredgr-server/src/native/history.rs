//! The history of queries and grabs in dredgr's own API (HI-a1, D-257): `GET /history`, newest
//! first, filtered and paged. What is kept: `crate::history`.

use hyper::StatusCode;

use super::{Call, Problem};
use crate::history::{Event, Route, Upstream};
use crate::openapi::{DateTime, api_object};
use crate::store::history::{Filter, Listed};

/// Entries in one answer when `limit` is left out, and the most taken.
const LIMIT_DEFAULT: u32 = 100;
const LIMIT_MOST: u32 = 1000;

api_object! {
    /// A page of the history, newest first.
    pub struct History {
        pub entries: Vec<HistoryEntry>,
        /// The `before` that asks for the next (older) page; null when no older entry matches.
        pub next: Option<i64>,
        /// The `after` that asks for the page before (newer); null when no newer entry matches
        /// (a page asked without `before` or `after` is the newest).
        pub prev: Option<i64>,
        /// The entries that match the filters, on every page.
        pub total: u64,
    }
}

api_object! {
    /// One query or grab: each that counts against the indexer's query or grab limit is here
    /// (every search of every kind, RSS, paging, a failed one too; every grab of a file or a
    /// magnet link), none refused before the site was due (limit, back-off, switched off), no
    /// caps request and no test.
    pub struct HistoryEntry {
        /// Grows with every entry: newer entries have larger ids.
        pub id: i64,
        /// When it ended.
        pub at: DateTime,
        pub indexer_id: u32,
        pub event: Event,
        pub route: Route,
        /// Who asked: the product name of the request's `User-Agent` (`Sonarr`, `Radarr`);
        /// empty when it sent none.
        pub source: String,
        /// A query's parameters as an app's feed request names them
        /// (`t=tvsearch&q=...&cat=5000&season=1&ep=2`, values form-encoded: a space is `+`); a
        /// grab's release title, as the app gave it in the link (empty when it gave none).
        pub query: String,
        /// Whether it worked: the site's answer read (releases or none), the file or link
        /// handed out.
        pub successful: bool,
        /// The releases a query found (all of them, before the app's paging); null for a grab
        /// or a failure.
        pub results: Option<u32>,
        /// From the request's arrival to its end, in milliseconds.
        pub elapsed_ms: u32,
        pub upstream: Upstream,
        /// Why it failed, the indexer's secrets left out; null when it worked.
        pub error: Option<String>,
        /// The site's HTTP status in the answer that failed it, when one did; null otherwise.
        pub status: Option<u16>,
        /// A query that found nothing: the site's last answer, to tell a true "nothing found"
        /// from a page that was not a results page (a login form, a changed layout); null
        /// otherwise, and when the site was not asked.
        pub answer: Option<HistoryAnswer>,
    }
}

api_object! {
    /// The site's last answer to a query that found nothing.
    pub struct HistoryAnswer {
        pub status: u16,
        /// Its `Content-Type`; empty when it sent none.
        pub content_type: String,
        /// The body's size in bytes, after content decoding.
        pub bytes: u64,
        /// The body's first 1024 bytes as text (bytes that are not UTF-8 replaced by U+FFFD),
        /// the indexer's secrets left out.
        pub excerpt: String,
    }
}

fn entry(l: Listed) -> HistoryEntry {
    let answer = match (l.successful, l.status, l.content_type, l.bytes, l.excerpt) {
        (true, Some(status), Some(content_type), Some(bytes), Some(excerpt)) => Some(HistoryAnswer { status, content_type, bytes, excerpt }),
        _ => None,
    };
    HistoryEntry {
        id: l.id,
        at: DateTime(std::time::UNIX_EPOCH + std::time::Duration::from_millis(l.at_ms.max(0) as u64)),
        indexer_id: l.indexer,
        event: l.event,
        route: l.route,
        source: l.source,
        query: l.query,
        successful: l.successful,
        results: l.results,
        elapsed_ms: l.elapsed_ms,
        upstream: l.upstream,
        error: l.error,
        status: if l.successful { None } else { l.status },
        answer,
    }
}

pub(super) async fn list_history(call: Call) -> Result<History, Problem> {
    let bad = |detail: String| Problem::new(StatusCode::BAD_REQUEST, detail);
    let indexers = super::search::numbers::<u32>(&call.query_text, "indexerIds").map_err(bad)?;
    let mut events = Vec::new();
    for word in super::search::words(&call.query_text, "events") {
        events.push(match word.as_str() {
            "query" => Event::Query,
            "rss" => Event::Rss,
            "grab" => Event::Grab,
            other => return Err(bad(format!("events: {other:?} is not query, rss or grab."))),
        });
    }
    let successful = match call.query.get("successful") {
        None => None,
        Some(_) => Some(call.flag("successful")?),
    };
    let id = |name: &str| match call.query.get(name) {
        None => Ok(None),
        Some(v) => v.parse::<i64>().map(Some).map_err(|_| bad(format!("{name}: {v:?} is not an entry's id."))),
    };
    let (before, after) = (id("before")?, id("after")?);
    if before.is_some() && after.is_some() {
        return Err(bad("before and after: one or the other, not both.".into()));
    }
    let sources = sources(&call.query_text);
    let limit = match call.query.get("limit") {
        None => LIMIT_DEFAULT,
        Some(v) => v.parse::<u32>().ok().filter(|n| (1..=LIMIT_MOST).contains(n)).ok_or_else(|| bad(format!("limit: {v:?} is not a whole number from 1 to {LIMIT_MOST}.")))?,
    };
    let store = super::indexers::store_of(&call)?;
    // The entries still waiting for the store first, so the answer has every one that ended.
    if let Some(saver) = &call.state.system.saver {
        saver.flush().await;
    }
    let filter = Filter { indexers, events, sources, successful, before, after, since_ms: None, limit };
    let page = store.call(move |c| crate::store::history::page(c, &filter)).await.map_err(|e| {
        crate::log!(Error, "reading the history: {e}");
        Problem::new(StatusCode::INTERNAL_SERVER_ERROR, "The store could not read the history; dredgr's log says why.")
    })?;
    Ok(History { entries: page.entries.into_iter().map(entry).collect(), next: page.older, prev: page.newer, total: page.total })
}

/// The `source` parameters: products separated by commas or one per parameter; an empty one
/// (`source=`) the entries that had none.
fn sources(query: &str) -> Vec<String> {
    let mut out = Vec::new();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if !crate::api::form_decode(k).eq_ignore_ascii_case("source") {
            continue;
        }
        let v = crate::api::form_decode(v);
        let v = v.trim();
        if v.is_empty() {
            out.push(String::new());
        } else {
            out.extend(v.split(',').map(str::trim).filter(|x| !x.is_empty()).map(str::to_string));
        }
    }
    out.dedup();
    out
}
