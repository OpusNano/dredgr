//! The history of queries and grabs (HI-a1, D-257; FEATURES "History of queries and grabs",
//! P9): what each indexer was asked, by whom, and what came of it.
//!
//! - One [`Entry`] for every query and grab counted against an indexer's limits
//!   (`crate::limits`: the same requests, at the same places), so the history and the limits
//!   never disagree: searches of every kind, RSS, paging, both feed paths and dredgr's own
//!   search, failed ones too; grabs of files and magnets. Not caps, not the indexer's test, not
//!   a request refused (limit, back-off, switched off).
//! - Off the request path: the handler builds the entry from what it holds anyway and hands it
//!   to the [`Saver`](crate::store::Saver), which packs it (the query's text put together then,
//!   the entry freed with the request, D-319) and writes many in one transaction on the store's
//!   writer thread ([`crate::store::history`]).
//! - P9: a search that found nothing keeps a glimpse of the site's last answer ([`Glimpse`]:
//!   status, content type, size and its first [`GLIMPSE_BYTES`] bytes), so a "no results" that
//!   was a login page or a changed layout can be told apart later.
//! - Kept for `historyDays` (Prowlarr's 30 by default; 0 keeps everything), pruned by the idle
//!   sweep once an hour.

use std::fmt::Write as _;

use dredgr_engine::search::{Query, SearchType};

/// How much of an empty answer's body is kept: enough for an HTML page's head and title or a
/// JSON answer's start, little enough that a day of empty searches costs little.
pub const GLIMPSE_BYTES: usize = 1024;

/// The longest `source` kept (a User-Agent's product name).
const SOURCE_MAX: usize = 40;

crate::openapi::api_enum! {
    /// What the indexer was asked.
    pub enum Event {
        /// A search with something to search for: a term, an id, a season, an artist.
        Query = "query",
        /// A search with nothing to search for but categories: the latest releases, as an app's
        /// RSS sync asks.
        Rss = "rss",
        /// A release's file or magnet link, through its download link.
        Grab = "grab",
    }
}

crate::openapi::api_enum! {
    /// Which of dredgr's routes asked.
    pub enum Route {
        /// The indexer's feed (`/{id}/api`, `/api/v1/indexer/{id}/newznab`) or its download link:
        /// what the apps use.
        Feed = "feed",
        /// dredgr's own search over many indexers (`/dredgr/v1/search`).
        Search = "search",
    }
}

crate::openapi::api_enum! {
    /// Whether the site was asked for this entry.
    pub enum Upstream {
        /// The site was asked.
        Asked = "asked",
        /// An identical search under way or just finished answered it: the site was asked once
        /// for both.
        Shared = "shared",
        /// Answered without asking the site: a page past the first of an indexer that does not
        /// page; a grab handed out as the release's magnet link or as a redirect to the site's
        /// link (counted as Prowlarr counts them).
        NotAsked = "none",
    }
}

/// What a query asked, or a grab's release.
#[derive(Clone, Debug, PartialEq)]
pub enum What {
    Query(Box<Query>),
    /// The release's title, as the app sent it in the link (`file`); empty when it sent none.
    Title(String),
}

/// A glimpse of the site's last answer to a search that found nothing (P9).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Glimpse {
    pub status: u16,
    /// Its `Content-Type`, empty when it sent none.
    pub content_type: String,
    /// The body's size in bytes (after content decoding).
    pub bytes: u64,
    /// The body's first [`GLIMPSE_BYTES`] bytes.
    pub head: Vec<u8>,
}

impl Glimpse {
    /// Take `resp` in, reusing this glimpse's buffers (a run keeps one for its last answer).
    pub fn take(&mut self, resp: &dredgr_engine::search::Response) {
        self.status = resp.status;
        self.content_type.clear();
        self.content_type.push_str(resp.header("content-type").unwrap_or(""));
        self.bytes = resp.body.len() as u64;
        self.head.clear();
        self.head.extend_from_slice(&resp.body[..resp.body.len().min(GLIMPSE_BYTES)]);
    }

    /// The head as text: invalid UTF-8 replaced, a character the cut split dropped.
    pub fn text(&self) -> String {
        let mut out = String::new();
        self.push_text(&mut out);
        out
    }

    /// [`Glimpse::text`] written at the end of `out`.
    pub fn push_text(&self, out: &mut String) {
        let mut end = self.head.len();
        if self.bytes > self.head.len() as u64 {
            // At most three bytes of a character cut at the end.
            if let Err(e) = std::str::from_utf8(&self.head)
                && e.error_len().is_none()
            {
                end = e.valid_up_to();
            }
        }
        out.push_str(&String::from_utf8_lossy(&self.head[..end]));
    }
}

/// One query or grab, as the history keeps it.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// When it ended, unix milliseconds.
    pub at_ms: i64,
    pub indexer: u32,
    pub event: Event,
    pub route: Route,
    /// Who asked: the product name of the request's `User-Agent` (`Sonarr`), empty without one.
    pub source: String,
    pub what: What,
    /// Whether it worked: a search's answer read (releases or none), a grab's file or link
    /// handed out.
    pub successful: bool,
    /// A search's releases (before the app's paging); none for a grab or a failure.
    pub results: Option<u32>,
    /// From the request's arrival to its end.
    pub elapsed_ms: u32,
    pub upstream: Upstream,
    /// Why it failed (secrets left out); none when it worked.
    pub error: Option<String>,
    /// The site's status in the answer that failed it, when one did.
    pub status: Option<u16>,
    /// A search that found nothing: the site's last answer (P9), secrets left out.
    pub answer: Option<Box<Glimpse>>,
}

/// The event of a search: RSS when it has nothing to search for but categories (an app's RSS
/// sync asks with no term and no ids; Prowlarr's history has a kind of its own for it, D-188 (2)).
pub fn event_of(q: &Query) -> Event {
    let blank = |v: &Option<String>| v.as_deref().is_none_or(|s| s.trim().is_empty());
    let fields = [&q.q, &q.season, &q.ep, &q.imdbid, &q.tvdbid, &q.tmdbid, &q.rid, &q.tvmazeid, &q.traktid, &q.doubanid, &q.year, &q.genre, &q.album, &q.artist, &q.label, &q.track, &q.author, &q.title, &q.publisher];
    if fields.into_iter().all(blank) { Event::Rss } else { Event::Query }
}

/// Who asked: the first product name of a `User-Agent` (`Sonarr/4.0.9 (...)` is `Sonarr`),
/// printable ASCII, at most [`SOURCE_MAX`] characters.
pub fn source_of(user_agent: Option<&str>) -> String {
    let ua = user_agent.unwrap_or("").trim_start();
    let name = ua.split(['/', ' ', '(']).next().unwrap_or("");
    name.chars().filter(|c| c.is_ascii_graphic()).take(SOURCE_MAX).collect()
}

/// A query as Torznab parameters (`t=tvsearch&q=...&cat=5000,5030&season=1&ep=2`), in a fixed
/// order, values form-encoded as in a feed URL (a space as `+`): what the history shows.
pub fn query_text(q: &Query) -> String {
    let mut out = String::with_capacity(64);
    push_query_text(q, &mut out);
    out
}

/// [`query_text`] written at the end of `out`.
pub fn push_query_text(q: &Query, out: &mut String) {
    out.push_str("t=");
    out.push_str(match q.kind {
        SearchType::Search => "search",
        SearchType::Tv => "tvsearch",
        SearchType::Movie => "movie",
        SearchType::Music => "music",
        SearchType::Book => "book",
    });
    if let Some(v) = &q.q {
        out.push_str("&q=");
        dredgr_engine::filter::push_url_encoded(v, out);
    }
    // Digits and commas, as the apps send them.
    for (i, c) in q.categories.iter().enumerate() {
        out.push_str(if i == 0 { "&cat=" } else { "," });
        let _ = write!(out, "{c}");
    }
    let mut put = |name: &str, value: &str| {
        out.push('&');
        out.push_str(name);
        out.push('=');
        dredgr_engine::filter::push_url_encoded(value, out);
    };
    let named = [
        ("imdbid", &q.imdbid),
        ("tvdbid", &q.tvdbid),
        ("tmdbid", &q.tmdbid),
        ("rid", &q.rid),
        ("tvmazeid", &q.tvmazeid),
        ("traktid", &q.traktid),
        ("doubanid", &q.doubanid),
        ("season", &q.season),
        ("ep", &q.ep),
        ("year", &q.year),
        ("genre", &q.genre),
        ("artist", &q.artist),
        ("album", &q.album),
        ("label", &q.label),
        ("track", &q.track),
        ("author", &q.author),
        ("title", &q.title),
        ("publisher", &q.publisher),
    ];
    for (name, v) in named {
        if let Some(v) = v {
            put(name, v);
        }
    }
    let numbers = [("limit", q.limit.map(u64::from)), ("offset", q.offset.map(u64::from)), ("minage", q.minage.map(u64::from)), ("maxage", q.maxage.map(u64::from)), ("minsize", q.minsize), ("maxsize", q.maxsize)];
    for (name, v) in numbers {
        if let Some(v) = v {
            // Digits only: nothing to encode.
            let _ = write!(out, "&{name}={v}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(kind: SearchType) -> Query {
        Query { kind, ..Query::default() }
    }

    #[test]
    fn rss_is_a_search_with_nothing_to_search_for() {
        let mut q = query(SearchType::Tv);
        q.categories = vec![5000];
        q.limit = Some(100);
        q.offset = Some(100);
        assert_eq!(event_of(&q), Event::Rss, "categories and paging only");
        q.q = Some("  ".into());
        assert_eq!(event_of(&q), Event::Rss, "a blank term");
        q.tvdbid = Some("81189".into());
        assert_eq!(event_of(&q), Event::Query, "an id");
        let mut q = query(SearchType::Search);
        q.q = Some("ubuntu".into());
        assert_eq!(event_of(&q), Event::Query);
        let mut q = query(SearchType::Music);
        q.artist = Some("Muse".into());
        assert_eq!(event_of(&q), Event::Query);
    }

    #[test]
    fn the_source_is_the_user_agents_product() {
        assert_eq!(source_of(Some("Sonarr/4.0.9.2244 (ubuntu 24.04)")), "Sonarr");
        assert_eq!(source_of(Some("Radarr/5.2 (linux)")), "Radarr");
        assert_eq!(source_of(Some("  curl/8.5.0")), "curl");
        assert_eq!(source_of(Some("Mozilla (X11)")), "Mozilla");
        assert_eq!(source_of(Some("a\u{7}b\u{e9}c/1")), "abc", "printable ASCII only");
        assert_eq!(source_of(Some(&"x".repeat(100))).len(), SOURCE_MAX);
        assert_eq!(source_of(None), "");
    }

    #[test]
    fn a_query_as_feed_parameters_in_a_fixed_order() {
        let mut q = query(SearchType::Tv);
        q.q = Some("The Office & Co".into());
        q.categories = vec![5000, 5030];
        q.season = Some("1".into());
        q.ep = Some("2".into());
        q.tvdbid = Some("73244".into());
        q.limit = Some(100);
        q.offset = Some(0);
        assert_eq!(query_text(&q), "t=tvsearch&q=The+Office+%26+Co&cat=5000,5030&tvdbid=73244&season=1&ep=2&limit=100&offset=0");
        assert_eq!(query_text(&query(SearchType::Movie)), "t=movie");
    }

    #[test]
    fn a_glimpse_keeps_the_start_and_cuts_on_a_character() {
        let mut body = "<html><title>Login</title>".to_string().into_bytes();
        body.resize(GLIMPSE_BYTES - 1, b' ');
        body.extend_from_slice("é and more".as_bytes());
        let resp = dredgr_engine::search::Response { status: 200, headers: vec![("Content-Type".into(), "text/html".into())], body };
        let mut g = Glimpse { head: vec![1, 2, 3], ..Glimpse::default() };
        g.take(&resp);
        assert_eq!((g.status, g.content_type.as_str(), g.bytes, g.head.len()), (200, "text/html", resp.body.len() as u64, GLIMPSE_BYTES));
        let text = g.text();
        assert!(text.starts_with("<html><title>Login</title>"));
        assert_eq!(text.len(), GLIMPSE_BYTES - 1, "the cut é dropped, not replaced");
        // A whole body that is not UTF-8 is kept, invalid bytes replaced.
        let resp = dredgr_engine::search::Response { status: 500, headers: Vec::new(), body: vec![b'a', 0xff, b'b'] };
        g.take(&resp);
        assert_eq!((g.text(), g.content_type.as_str()), ("a\u{fffd}b".to_string(), ""));
    }
}
