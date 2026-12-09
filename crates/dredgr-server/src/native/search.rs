//! The aggregate search: one search over many indexers, as a
//! user's search page sends it. Each indexer is searched as an app's feed request would search
//! it (the same back-off, limits, sharing of identical searches and counting), all at once; each
//! indexer's part is sent the moment it is there, so one slow site holds back no other, and the
//! whole search ends at dredgr's deadline, not at a hung site's. Every indexer asked or skipped
//! is named with what became of it: "no results" from a broken indexer is never silent.
//!
//! Two framings of the same parts: JSON (`{"indexers":[...]}`, the parts in the order they
//! came), or server-sent events when the client accepts `text/event-stream` (`start` naming
//! every indexer to be searched, an `indexer` event per part, then `end`).

use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use bytes::Bytes;
use dredgr_engine::release::ReleaseRef;
use dredgr_engine::search::{Query, SearchType};
use hyper::header::{ACCEPT, CACHE_CONTROL, CONTENT_TYPE, HOST, HeaderValue};
use hyper::{Response, StatusCode};
use tokio::time::Instant;

use super::{Answer, Body, Call, Problem};
use crate::api::{Reply, State, remember_query};
use crate::history::{Route, Upstream};
use crate::indexer::{Failure, Indexer};
use crate::limits::Use;
use crate::openapi::{DateTime, Schema, api_enum, api_object};

/// The query parameters the route takes (names as documented; `Call::query` holds them in lower
/// case), and the feed's name for each that goes to the indexers as it is.
const PARAMETERS: &[(&str, Option<&str>)] = &[
    ("apikey", None),
    ("query", Some("q")),
    ("type", None),
    ("indexerIds", None),
    ("categories", None),
    ("limit", Some("limit")),
    ("offset", None),
    ("imdbId", Some("imdbid")),
    ("tmdbId", Some("tmdbid")),
    ("tvdbId", Some("tvdbid")),
    ("tvMazeId", Some("tvmazeid")),
    ("traktId", Some("traktid")),
    ("doubanId", Some("doubanid")),
    ("rId", Some("rid")),
    ("season", Some("season")),
    ("episode", Some("ep")),
    ("year", Some("year")),
    ("genre", Some("genre")),
    ("artist", Some("artist")),
    ("album", Some("album")),
    ("label", Some("label")),
    ("track", Some("track")),
    ("author", Some("author")),
    ("title", Some("title")),
    ("publisher", Some("publisher")),
];

api_enum! {
    /// What a search looks for, as a feed's `t`. Each type takes only the parameters that its
    /// feed mode can list in the capabilities' `supportedParams`; the others are refused.
    pub enum SearchMode {
        /// The term and the categories only: what a search page does.
        Search = "search",
        /// TV, by ids, season and episode.
        Tv = "tvsearch",
        /// Movies, by ids.
        Movie = "movie",
        /// Music, by artist, album, label and track.
        Music = "music",
        /// Books, by title, author and publisher.
        Book = "book",
    }
}

impl SearchMode {
    const ALL: [Self; 5] = [Self::Search, Self::Tv, Self::Movie, Self::Music, Self::Book];

    /// The feed's names of the parameters this type takes besides the categories and `limit`:
    /// the mode's `supportedParams` as the capabilities write them, `q` always among them.
    fn takes(self) -> &'static [&'static str] {
        match self {
            Self::Search => &["q"],
            Self::Tv => crate::torznab::TV_ORDER,
            Self::Movie => crate::torznab::MOVIE_ORDER,
            Self::Music => crate::torznab::MUSIC_ORDER,
            Self::Book => crate::torznab::BOOK_ORDER,
        }
    }

    fn engine(self) -> SearchType {
        match self {
            Self::Search => SearchType::Search,
            Self::Tv => SearchType::Tv,
            Self::Movie => SearchType::Movie,
            Self::Music => SearchType::Music,
            Self::Book => SearchType::Book,
        }
    }
}

/// Whether the feed parameter `feed` is taken by some search types and not by the others.
fn specific(feed: &str) -> bool {
    let n = SearchMode::ALL.iter().filter(|m| m.takes().contains(&feed)).count();
    n > 0 && n < SearchMode::ALL.len()
}

/// The types that take the feed parameter `feed`, as `tvsearch, movie or book`; empty when every
/// type takes it or none does (it is not type-specific).
fn types_taking(feed: &str) -> String {
    let words: Vec<&str> = SearchMode::ALL.iter().filter(|m| m.takes().contains(&feed)).map(|m| m.word()).collect();
    if words.len() == SearchMode::ALL.len() {
        return String::new();
    }
    match words.split_last() {
        None => String::new(),
        Some((last, [])) => (*last).to_string(),
        Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
    }
}

/// How many finished parts wait for a slow client before the indexers' tasks wait for it.
const PIECES_WAITING: usize = 8;

api_enum! {
    /// What became of the search on one indexer.
    pub enum SearchStatus {
        /// The indexer answered; its releases are listed (none when it found none).
        Ok = "ok",
        /// The search failed (the site's error, an answer dredgr could not read, a login
        /// refused, a definition dredgr cannot run); `message` says why. A failure of the site
        /// puts the indexer into back-off, as an app's search would.
        Failed = "failed",
        /// Not asked: the indexer is in back-off after recent failures; `retryAfterSeconds` says
        /// when it is asked again.
        Backoff = "backoff",
        /// Not asked: the indexer's query limit is reached; `retryAfterSeconds` says when a
        /// query is let through again.
        Limit = "limit",
        /// Not asked: the indexer is switched off (`enable` false). Only an indexer asked for by
        /// its id is listed so.
        Disabled = "disabled",
        /// No answer within dredgr's deadline (`deadlineSeconds`); the search goes on in the
        /// background and its outcome is kept as an app's would be.
        TimedOut = "timedOut",
    }
}

api_enum! {
    /// What an indexer's releases are.
    pub enum SearchProtocol {
        /// Torrents.
        Torrent = "torrent",
        /// Usenet (nzb files).
        Usenet = "usenet",
    }
}

api_object! {
    /// One release an indexer found.
    pub struct SearchRelease {
        /// The release's name, as the site gives it.
        pub title: String,
        /// The release's identity, as the feed's `guid`: the site's own id when it gives one,
        /// else its download link, its magnet link or its details page; empty when it has none.
        pub guid: String,
        /// Where to get the release through dredgr (as the apps grab it: the torrent or nzb file,
        /// or a redirect to the magnet link); null when it has neither a file nor a magnet link.
        pub download_url: Option<String>,
        /// The release's magnet link, when the site gives one.
        pub magnet_url: Option<String>,
        /// The torrent's info hash, when the site gives it.
        pub info_hash: Option<String>,
        /// The release's page on the site.
        pub info_url: Option<String>,
        /// Category ids (standard Newznab ones, and the site's own above 100000), as the feed has them.
        pub categories: Vec<u32>,
        /// Size in bytes.
        pub size: Option<i64>,
        pub files: Option<u64>,
        pub grabs: Option<u64>,
        pub seeders: Option<u64>,
        pub leechers: Option<u64>,
        /// Seeders and leechers together, as the feed's Torznab `peers` (a site may give it
        /// without `leechers`, a Torznab feed often does).
        pub peers: Option<u64>,
        /// When the release was published.
        pub publish_date: DateTime,
        /// The share of the download counted against the account's ratio (0 is freeleech).
        pub download_volume_factor: Option<f64>,
        /// The share of the upload counted.
        pub upload_volume_factor: Option<f64>,
        pub minimum_ratio: Option<f64>,
        /// Seconds the site asks the release to be seeded.
        pub minimum_seed_time: Option<u64>,
        /// The indexer flags the feed writes as `tag` attributes (`freeleech`, `internal`,
        /// `scene`, ...), in its order; none for usenet.
        pub indexer_flags: Vec<String>,
        pub imdb_id: Option<u64>,
        pub tmdb_id: Option<u64>,
        pub tvdb_id: Option<u64>,
        pub tv_rage_id: Option<u64>,
        pub tv_maze_id: Option<u64>,
        pub trakt_id: Option<u64>,
        pub douban_id: Option<u64>,
        pub poster_url: Option<String>,
        pub description: Option<String>,
        pub genre: Option<String>,
        pub year: Option<u32>,
        pub author: Option<String>,
        pub book_title: Option<String>,
        pub publisher: Option<String>,
        pub album: Option<String>,
        pub artist: Option<String>,
        pub label: Option<String>,
        pub track: Option<String>,
        /// Languages the site names.
        pub languages: Vec<String>,
        /// Subtitle languages the site names.
        pub subtitles: Vec<String>,
    }
}

api_object! {
    /// One indexer's part of an aggregate search.
    pub struct SearchIndexer {
        /// The indexer's id.
        pub id: u32,
        pub name: String,
        pub protocol: SearchProtocol,
        pub status: SearchStatus,
        /// Why, when the status is not `ok` (secrets left out).
        pub message: Option<String>,
        /// When the indexer is in back-off (after this search failed, or before it) or at its
        /// query limit: whole seconds until it is asked again.
        pub retry_after_seconds: Option<u64>,
        /// From the search's start to this part, in milliseconds.
        pub elapsed_ms: u64,
        /// The `offset` that asks this indexer for its next releases (`offset=<id>:<nextOffset>`):
        /// set when it may have more, as far as dredgr can tell (it pages, and gave a full page:
        /// `limit` releases, or any when no `limit` was asked of a Torznab or Newznab site, which
        /// page by offset; a native site pages by `limit`); null when it has no more.
        pub next_offset: Option<u32>,
        /// The releases, in the indexer's order.
        pub releases: Vec<SearchRelease>,
    }
}

api_object! {
    /// An aggregate search's answer as JSON: every indexer searched, in the order their parts
    /// came.
    pub struct SearchAnswer {
        pub indexers: Vec<SearchIndexer>,
    }
}

api_object! {
    /// The first event of an aggregate search's stream (`start`): who is searched, before any
    /// part; each sends one `indexer` event.
    pub struct SearchStart {
        /// Every indexer searched, in id order.
        pub indexers: Vec<SearchStartIndexer>,
    }
}

api_object! {
    /// An indexer an aggregate search asks (or skips, saying why in its part).
    pub struct SearchStartIndexer {
        /// The indexer's id.
        pub id: u32,
        pub name: String,
    }
}

api_object! {
    /// The last event of an aggregate search's stream (`end`): every part has been sent.
    pub struct SearchEnd {
        /// How many indexers were searched (as many `indexer` events came before).
        pub indexers: u32,
        /// How many releases they found together.
        pub releases: u32,
    }
}

/// A search ready to run: its answer starts it ([`Body::into_answer`]).
pub struct Search {
    state: Arc<State>,
    indexers: Vec<Arc<Indexer>>,
    query: Query,
    /// `http://{host}{url base}`, where the download links point.
    link_root: Arc<str>,
    events: bool,
    /// Who asked, for the history.
    source: String,
    offsets: Offsets,
}

/// The search's `offset`: one number for every indexer, or one per indexer (`3:100,7:50`), the
/// two mixed (a number for every indexer not named).
#[derive(Default)]
struct Offsets {
    all: Option<u32>,
    each: Vec<(u32, u32)>,
}

impl Offsets {
    fn read(query: &str) -> Result<Self, String> {
        let mut out = Self::default();
        for item in words(query, "offset") {
            let whole = |v: &str| {
                v.parse::<u32>().map_err(|_| {
                    format!(
                        "offset: {item:?} is not a whole number from 0, nor an indexer's id, a colon and one (`3:100`)."
                    )
                })
            };
            match item.split_once(':') {
                None if out.all.is_some() => return Err("offset: more than one number for every indexer.".into()),
                None => out.all = Some(whole(&item)?),
                Some((id, at)) => {
                    let (id, at) = (whole(id)?, whole(at)?);
                    if out.each.iter().any(|&(i, _)| i == id) {
                        return Err(format!("offset: indexer {id} is given more than once."));
                    }
                    out.each.push((id, at));
                }
            }
        }
        Ok(out)
    }

    fn of(&self, id: u32) -> Option<u32> {
        self.each.iter().find(|&&(i, _)| i == id).map(|&(_, at)| at).or(self.all)
    }
}

pub(super) async fn search(call: Call) -> Result<Search, Problem> {
    let bad = |detail: String| Problem::new(StatusCode::BAD_REQUEST, detail);
    if let Some(name) = call.query.keys().find(|k| !PARAMETERS.iter().any(|(p, _)| p.eq_ignore_ascii_case(k))) {
        return Err(bad(format!("{name}: not a parameter of the search; they are listed in the OpenAPI document.")));
    }
    let mode = match call.query.get("type").map(String::as_str) {
        None => SearchMode::Search,
        Some(word) => match SearchMode::ALL.into_iter().find(|m| m.word() == word) {
            Some(mode) => mode,
            None => return Err(bad(format!("type: {word:?} is not search, tvsearch, movie, music or book."))),
        },
    };
    let given: Vec<(&str, &str, &String)> = PARAMETERS
        .iter()
        .filter_map(|&(name, feed)| Some((name, feed?, call.query.get(&name.to_ascii_lowercase())?)))
        .collect();
    if let Some((name, feed, _)) = given.iter().find(|(_, feed, _)| !mode.takes().contains(feed) && specific(feed)) {
        return Err(bad(format!(
            "{name}: only with type={}; this search's type is {}.",
            types_taking(feed),
            mode.word()
        )));
    }
    if let Some(v) = call.query.get("limit")
        && v.parse::<u32>().is_err()
    {
        return Err(bad(format!("limit: {v:?} is not a whole number from 0.")));
    }
    let offsets = Offsets::read(&call.query_text).map_err(bad)?;
    let categories = numbers::<u32>(&call.query_text, "categories").map_err(bad)?;
    let ids = numbers::<i64>(&call.query_text, "indexerIds").map_err(bad)?;
    let mut query = Query { kind: mode.engine(), categories, ..Query::default() };
    for (_, feed, value) in given {
        crate::api::set_param(&mut query, feed, value);
    }
    let indexers = chosen(&call.state, &ids).map_err(bad)?;
    if let Some(&(id, _)) = offsets.each.iter().find(|(id, _)| !indexers.iter().any(|ix| ix.id == *id)) {
        return Err(bad(format!("offset: indexer {id} is not one this search asks.")));
    }
    let events = call
        .headers
        .get_all(ACCEPT)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|t| t.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("text/event-stream"));
    let host = call.headers.get(HOST).and_then(|v| v.to_str().ok()).unwrap_or("localhost");
    let link_root = format!("http://{host}{}", call.state.url_base).into();
    let source = crate::history::source_of(call.headers.get(hyper::header::USER_AGENT).and_then(|v| v.to_str().ok()));
    Ok(Search { state: call.state, indexers, query, link_root, events, source, offsets })
}

/// Every value of the query parameter `name` (any letter case), given once with the values
/// separated by commas or once per value (as Prowlarr's search page sends `indexerIds`).
pub(super) fn numbers<T: std::str::FromStr>(query: &str, name: &str) -> Result<Vec<T>, String> {
    words(query, name)
        .into_iter()
        .map(|item| item.parse().map_err(|_| format!("{name}: {item:?} is not a number.")))
        .collect()
}

/// [`numbers`]' values as they are.
pub(crate) fn words(query: &str, name: &str) -> Vec<String> {
    let mut out = Vec::new();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if !crate::api::form_decode(k).eq_ignore_ascii_case(name) {
            continue;
        }
        out.extend(crate::api::form_decode(v).split(',').map(str::trim).filter(|x| !x.is_empty()).map(str::to_string));
    }
    out
}

/// The indexers a search asks, by id: every one switched on when none is named; `-1` every
/// usenet one and `-2` every torrent one switched on (Prowlarr's); each once, in id order.
fn chosen(state: &State, ids: &[i64]) -> Result<Vec<Arc<Indexer>>, String> {
    let all = state.config.with(|c| c.indexers.values().cloned().collect::<Vec<_>>());
    let mut out: Vec<Arc<Indexer>> = Vec::new();
    let mut missing = Vec::new();
    for &id in ids {
        match id {
            -1 | -2 => {
                out.extend(all.iter().filter(|ix| ix.cfg.options.enable && ix.is_usenet() == (id == -1)).cloned())
            }
            _ => match u32::try_from(id).ok().and_then(|id| all.iter().find(|ix| ix.id == id)) {
                Some(ix) => out.push(Arc::clone(ix)),
                None => missing.push(id.to_string()),
            },
        }
    }
    if !missing.is_empty() {
        return Err(format!("indexerIds: no indexer has the id {}.", missing.join(", ")));
    }
    if ids.is_empty() {
        out = all.into_iter().filter(|ix| ix.cfg.options.enable).collect();
    }
    by_id(&mut out);
    Ok(out)
}

/// Indexers in id order, each once.
pub(crate) fn by_id(indexers: &mut Vec<Arc<Indexer>>) {
    indexers.sort_unstable_by_key(|ix| ix.id);
    indexers.dedup_by_key(|ix| ix.id);
}

/// Documented as the JSON answer it writes.
impl Schema for Search {
    fn schema(c: &mut crate::openapi::Components) -> serde_json::Value {
        <SearchStart as Schema>::schema(c);
        <SearchEnd as Schema>::schema(c);
        <SearchAnswer as Schema>::schema(c)
    }
}

impl Body for Search {
    fn into_answer(self, status: u16) -> Answer {
        let (tx, rx) = tokio::sync::mpsc::channel(PIECES_WAITING);
        let events = self.events;
        tokio::spawn(self.run(tx));
        let mut r = Response::new(Reply::Pieces(rx));
        *r.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
        let ct = if events { "text/event-stream" } else { "application/json" };
        r.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static(ct));
        // An answer of the moment: kept by no cache, nor held back by a proxy that buffers.
        r.headers_mut().insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
        if events {
            r.headers_mut().insert("x-accel-buffering", HeaderValue::from_static("no"));
        }
        r
    }
}

impl Search {
    /// Search every indexer at once and send each part as it is there; stop early when the
    /// client has gone (the indexers' searches go on: an app may share them).
    async fn run(self, tx: tokio::sync::mpsc::Sender<Bytes>) {
        let started = std::time::Instant::now();
        let deadline = Instant::now() + self.state.deadline.get();
        let mut parts = tokio::task::JoinSet::new();
        if self.events {
            let start = SearchStart {
                indexers: self
                    .indexers
                    .iter()
                    .map(|ix| SearchStartIndexer { id: ix.id, name: ix.name.clone() })
                    .collect(),
            };
            if tx.send(Bytes::from(framed(b"start", &serde_json::to_vec(&start).unwrap_or_default()))).await.is_err() {
                return;
            }
        }
        for ix in self.indexers {
            let query = Query { offset: self.offsets.of(ix.id), ..self.query.clone() };
            spawn(&mut parts, &self.state, ix, query, &self.link_root, &self.source, started, deadline, write_release);
        }
        let (mut count, mut releases) = (0u32, 0u32);
        if !self.events && tx.send(Bytes::from_static(b"{\"indexers\":[")).await.is_err() {
            return;
        }
        while let Some(done) = parts.join_next().await {
            let Ok(part) = done else { continue };
            let mut piece = Vec::with_capacity(part.releases.len() + 256);
            if self.events {
                piece.extend_from_slice(b"event: indexer\ndata: ");
            } else if count > 0 {
                piece.push(b',');
            }
            write_part(&part, &mut piece);
            if self.events {
                piece.extend_from_slice(b"\n\n");
            }
            count += 1;
            releases += part.count;
            if tx.send(Bytes::from(piece)).await.is_err() {
                return;
            }
        }
        let end = if self.events {
            framed(b"end", &serde_json::to_vec(&SearchEnd { indexers: count, releases }).unwrap_or_default())
        } else {
            b"]}".to_vec()
        };
        let _ = tx.send(Bytes::from(end)).await;
    }
}

/// One server-sent event: its name and its data on one line (JSON as serde_json writes it has
/// no line breaks).
fn framed(event: &[u8], data: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(data.len() + event.len() + 16);
    p.extend_from_slice(b"event: ");
    p.extend_from_slice(event);
    p.extend_from_slice(b"\ndata: ");
    p.extend_from_slice(data);
    p.extend_from_slice(b"\n\n");
    p
}

/// How a route writes one release as a JSON object (this one's [`SearchRelease`], Prowlarr's
/// ReleaseResource).
pub(crate) type Writer = fn(&ReleaseRef<'_>, &Around<'_>, &mut Vec<u8>);

/// What a release's JSON takes besides the release itself.
pub(crate) struct Around<'a> {
    /// dredgr's grab link for it, empty when it has neither a file nor a magnet link.
    pub link: &'a str,
    pub usenet: bool,
    pub id: u32,
    pub name: &'a str,
    /// When the indexer's part was written (Prowlarr's ages).
    pub now_ms: i64,
}

/// One indexer's part of a search as it is sent: [`SearchIndexer`] with its releases already
/// written by the route's [`Writer`].
pub(crate) struct Part {
    pub id: u32,
    pub name: String,
    pub usenet: bool,
    pub status: SearchStatus,
    pub message: Option<String>,
    pub retry_after_seconds: Option<u64>,
    pub elapsed_ms: u64,
    pub next_offset: Option<u32>,
    /// How many releases `releases` holds.
    pub count: u32,
    /// The releases' JSON objects, separated by commas (no brackets).
    pub releases: Vec<u8>,
}

/// Search `ix` in a task of its own, its part to `parts`.
#[allow(clippy::too_many_arguments, reason = "the search's values, moved one by one into the task")]
pub(crate) fn spawn(
    parts: &mut tokio::task::JoinSet<Part>,
    state: &Arc<State>,
    ix: Arc<Indexer>,
    query: Query,
    link_root: &Arc<str>,
    source: &str,
    started: std::time::Instant,
    deadline: Instant,
    write: Writer,
) {
    let (state, link_root, source) = (Arc::clone(state), Arc::clone(link_root), source.to_string());
    parts.spawn(async move { one(&state, &ix, &query, &link_root, source, started, deadline, write).await });
}

/// A part as [`SearchIndexer`] is written.
fn write_part(p: &Part, out: &mut Vec<u8>) {
    let mut o = Obj::new(out);
    o.u64("id", u64::from(p.id));
    o.str("name", &p.name);
    o.str("protocol", if p.usenet { SearchProtocol::Usenet.word() } else { SearchProtocol::Torrent.word() });
    o.str("status", p.status.word());
    o.opt_str("message", p.message.as_deref());
    o.opt_u64("retryAfterSeconds", p.retry_after_seconds);
    o.u64("elapsedMs", p.elapsed_ms);
    o.opt_u64("nextOffset", p.next_offset.map(u64::from));
    let out = o.key("releases");
    out.push(b'[');
    out.extend_from_slice(&p.releases);
    out.push(b']');
    o.end();
}

/// A JSON object written straight into a buffer: keys as given (camelCase, nothing to escape),
/// values as serde_json writes them; `None` is `null`.
pub(crate) struct Obj<'a> {
    out: &'a mut Vec<u8>,
    first: bool,
}

impl<'a> Obj<'a> {
    pub(crate) fn new(out: &'a mut Vec<u8>) -> Self {
        out.push(b'{');
        Self { out, first: true }
    }

    /// `"key":`, after a comma when a field came before; the buffer to write its value to.
    #[inline(never)]
    pub(crate) fn key(&mut self, key: &str) -> &mut Vec<u8> {
        if !self.first {
            self.out.push(b',');
        }
        self.first = false;
        self.out.push(b'"');
        self.out.extend_from_slice(key.as_bytes());
        self.out.extend_from_slice(b"\":");
        self.out
    }

    #[inline(never)]
    pub(crate) fn str(&mut self, key: &str, v: &str) {
        json_str(self.key(key), v);
    }

    #[inline(never)]
    pub(crate) fn opt_str(&mut self, key: &str, v: Option<&str>) {
        match v {
            Some(v) => self.str(key, v),
            None => self.key(key).extend_from_slice(b"null"),
        }
    }

    #[inline(never)]
    pub(crate) fn u64(&mut self, key: &str, v: u64) {
        let _ = serde_json::to_writer(self.key(key), &v);
    }

    #[inline(never)]
    pub(crate) fn opt_u64(&mut self, key: &str, v: Option<u64>) {
        match v {
            Some(v) => self.u64(key, v),
            None => self.key(key).extend_from_slice(b"null"),
        }
    }

    #[inline(never)]
    pub(crate) fn i64(&mut self, key: &str, v: i64) {
        let _ = serde_json::to_writer(self.key(key), &v);
    }

    #[inline(never)]
    pub(crate) fn opt_i64(&mut self, key: &str, v: Option<i64>) {
        let _ = serde_json::to_writer(self.key(key), &v);
    }

    /// A number as serde_json writes an `f64` (`null` when not finite).
    #[inline(never)]
    pub(crate) fn opt_f64(&mut self, key: &str, v: Option<f64>) {
        let _ = serde_json::to_writer(self.key(key), &v);
    }

    /// The lines of a text as a list of texts (none: an empty list).
    #[inline(never)]
    pub(crate) fn lines(&mut self, key: &str, v: Option<&str>) {
        let out = self.key(key);
        out.push(b'[');
        for (i, s) in v.into_iter().flat_map(|l| l.split('\n')).enumerate() {
            if i > 0 {
                out.push(b',');
            }
            json_str(out, s);
        }
        out.push(b']');
    }

    /// A release's text by its accessor.
    #[inline(never)]
    pub(crate) fn text<'r>(&mut self, key: &str, r: &ReleaseRef<'r>, get: fn(&ReleaseRef<'r>) -> Option<&'r str>) {
        self.opt_str(key, get(r));
    }

    pub(crate) fn end(self) {
        self.out.push(b'}');
    }
}

/// `v` as a JSON string, escaped as serde_json escapes it.
#[inline(never)]
pub(crate) fn json_str(out: &mut Vec<u8>, v: &str) {
    let _ = serde_json::to_writer(out, v);
}

/// One indexer's part, by the deadline, its releases written by `write`.
#[allow(clippy::too_many_arguments, reason = "the search's values, as `spawn` moved them")]
async fn one(
    state: &Arc<State>,
    ix: &Arc<Indexer>,
    query: &Query,
    link_root: &str,
    source: String,
    started: std::time::Instant,
    deadline: Instant,
    write: Writer,
) -> Part {
    let mut part = Part {
        id: ix.id,
        name: ix.name.clone(),
        usenet: ix.is_usenet(),
        status: SearchStatus::Ok,
        message: None,
        retry_after_seconds: None,
        elapsed_ms: 0,
        next_offset: None,
        count: 0,
        releases: Vec::new(),
    };
    match tokio::time::timeout_at(deadline, searched(state, ix, query, link_root, source, started, deadline, write))
        .await
    {
        Ok(Ok((releases, n, by))) => {
            let full = match (by, query.limit.filter(|&l| l > 0)) {
                (Paging::No, _) => false,
                (_, Some(limit)) => n >= limit,
                (Paging::Offset, None) => n > 0,
                (Paging::Page, None) => false,
            };
            part.next_offset = full.then(|| query.offset.unwrap_or(0).saturating_add(n));
            (part.count, part.releases) = (n, releases);
        }
        Ok(Err((status, message, retry))) => {
            (part.status, part.message, part.retry_after_seconds) = (status, Some(message), retry)
        }
        Err(_) => {
            part.status = SearchStatus::TimedOut;
            part.message = Some(format!("No answer within the deadline ({} s).", state.deadline.get().as_secs()));
        }
    }
    part.elapsed_ms = started.elapsed().as_millis() as u64;
    part
}

type Skipped = (SearchStatus, String, Option<u64>);

/// How an indexer pages: not at all (a page past the first answered empty), by the offset
/// itself (a Torznab or Newznab site), or by a page number from `offset` and `limit` (a native
/// site; without a `limit` it is asked for its first page again).
#[derive(Clone, Copy)]
enum Paging {
    No,
    Offset,
    Page,
}

/// The search on one indexer, as a feed request runs it (`api::handle`): the switch, the query
/// limit, then the back-off; a Generic site's caps; a page past the first answered empty where
/// the indexer does not page; the search shared with identical ones; counted as a query when let
/// through.
#[allow(clippy::too_many_arguments, reason = "the search's values, as `spawn` moved them")]
async fn searched(
    state: &Arc<State>,
    ix: &Arc<Indexer>,
    query: &Query,
    link_root: &str,
    source: String,
    started: std::time::Instant,
    deadline: Instant,
    write: Writer,
) -> Result<(Vec<u8>, u32, Paging), Skipped> {
    if !ix.cfg.options.enable {
        return Err((SearchStatus::Disabled, "The indexer is switched off.".into(), None));
    }
    let now_ms = state.now_ms();
    if let Some(refused) = ix.over_limit(Use::Query, now_ms.s()) {
        return Err((SearchStatus::Limit, refused.text(), Some(refused.retry_after)));
    }
    if let Some((left, _)) = ix.disabled(now_ms) {
        return Err((SearchStatus::Backoff, "In back-off after recent failures: not asked.".into(), Some(left.max(1))));
    }
    let generic = ix.is_generic();
    let ready = if generic {
        match ix.ready_for(state, deadline, true).await {
            Ok(r) => r,
            Err(f) => {
                ix.record(&Err(f.clone()), state.now_ms());
                if !f.local && !f.unsupported {
                    ix.count(Use::Query, state.now());
                    remember_query(state, ix, Route::Search, source, started, query.clone(), Upstream::Asked, Err(&f));
                }
                return Err(failed(state, ix, &f));
            }
        }
    } else {
        ix.ready().await.map_err(|e| {
            (SearchStatus::Failed, format!("dredgr cannot load this indexer's definition: {}", ix.redact(&e)), None)
        })?
    };
    let (pages, key) = crate::api::search_key(ix, generic, query);
    let by = match (pages, generic) {
        (false, _) => Paging::No,
        (true, true) => Paging::Offset,
        (true, false) => Paging::Page,
    };
    if !pages && query.offset.is_some_and(|o| o > 0) {
        ix.count(Use::Query, state.now());
        remember_query(state, ix, Route::Search, source, started, query.clone(), Upstream::NotAsked, Ok((0, None)));
        return Ok((Vec::new(), 0, by));
    }
    let (searched, led) = ix.search(state, query.clone(), key, deadline).await;
    if searched.result.as_ref().is_ok() || searched.result.as_ref().is_err_and(|f| !f.local && !f.unsupported) {
        ix.count(Use::Query, state.now());
        crate::api::remember_search(state, ix, Route::Search, source, started, query.clone(), led, &searched);
    }
    match &searched.result {
        Ok(found) => {
            let base = format!("{link_root}/{}/download", ix.id);
            let mut links = crate::links::FeedLinks::plain(
                &state.links,
                &base,
                ix.id,
                &ready.sitelink,
                ix.cfg.options.prefer_magnet_url,
            );
            let (mut out, mut link, mut n) = (Vec::new(), String::new(), 0u32);
            let now_ms = state.now_ms().0;
            for r in found.iter() {
                link.clear();
                links.write(&r, &mut link);
                if n > 0 {
                    out.push(b',');
                }
                write(&r, &Around { link: &link, usenet: ix.is_usenet(), id: ix.id, name: &ix.name, now_ms }, &mut out);
                n = n.saturating_add(1);
            }
            Ok((out, n, by))
        }
        Err(f) => Err(failed(state, ix, f)),
    }
}

/// A failed search's part: the reason (secrets left out), and the back-off's time left when the
/// failure put the indexer there.
fn failed(state: &State, ix: &Indexer, f: &Failure) -> Skipped {
    let message = ix.redact(&f.message).into_owned();
    if !f.unsupported {
        crate::log!(Warn, "indexer {} ({}): search failed: {message} ({})", ix.id, ix.name, ix.redact(&ix.history()));
    }
    (SearchStatus::Failed, message, ix.disabled(state.now_ms()).map(|(left, _)| left.max(1)))
}

/// A release as [`SearchRelease`] is written.
fn write_release(r: &ReleaseRef<'_>, a: &Around<'_>, out: &mut Vec<u8>) {
    let mut o = Obj::new(out);
    let num = |o: &mut Obj<'_>, key: &str, v: Option<u64>| o.opt_u64(key, v);
    o.str("title", r.title());
    o.str("guid", r.guid().or(r.download()).or(r.magnet()).or(r.details()).unwrap_or(""));
    o.opt_str("downloadUrl", (!a.link.is_empty()).then_some(a.link));
    o.text("magnetUrl", r, ReleaseRef::magnet);
    o.text("infoHash", r, ReleaseRef::infohash);
    o.text("infoUrl", r, ReleaseRef::details);
    let out = o.key("categories");
    let _ = serde_json::to_writer(out, r.categories());
    o.opt_i64("size", r.size);
    num(&mut o, "files", r.files);
    num(&mut o, "grabs", r.grabs);
    num(&mut o, "seeders", r.seeders);
    num(&mut o, "leechers", r.leechers);
    num(&mut o, "peers", r.peers());
    o.str("publishDate", &published(r));
    o.opt_f64("downloadVolumeFactor", r.download_volume_factor);
    o.opt_f64("uploadVolumeFactor", r.upload_volume_factor);
    o.opt_f64("minimumRatio", r.minimum_ratio);
    num(&mut o, "minimumSeedTime", r.minimum_seed_time);
    write_flags(&mut o, r, a.usenet);
    num(&mut o, "imdbId", r.imdb);
    num(&mut o, "tmdbId", r.tmdb);
    num(&mut o, "tvdbId", r.tvdb);
    num(&mut o, "tvRageId", r.tvrage);
    num(&mut o, "tvMazeId", r.tvmaze);
    num(&mut o, "traktId", r.trakt);
    num(&mut o, "doubanId", r.douban);
    o.text("posterUrl", r, ReleaseRef::poster);
    o.text("description", r, ReleaseRef::description);
    o.text("genre", r, ReleaseRef::genre);
    num(&mut o, "year", r.year.map(u64::from));
    o.text("author", r, ReleaseRef::author);
    o.text("bookTitle", r, ReleaseRef::book_title);
    o.text("publisher", r, ReleaseRef::publisher);
    o.text("album", r, ReleaseRef::album);
    o.text("artist", r, ReleaseRef::artist);
    o.text("label", r, ReleaseRef::label);
    o.text("track", r, ReleaseRef::track);
    o.lines("languages", r.languages());
    o.lines("subtitles", r.subs());
    o.end();
}

/// The release's publication time as the API writes a date (RFC 3339).
pub(crate) fn published(r: &ReleaseRef<'_>) -> String {
    crate::openapi::rfc3339(UNIX_EPOCH + Duration::from_secs(r.published.0.max(0) as u64))
}

/// `indexerFlags`: the flags the feed writes as `tag` attributes, in its order; none for usenet.
pub(crate) fn write_flags(o: &mut Obj<'_>, r: &ReleaseRef<'_>, usenet: bool) {
    let out = o.key("indexerFlags");
    out.push(b'[');
    if !usenet {
        let mut first = true;
        crate::torznab::each_tag(r, |t| {
            if !std::mem::take(&mut first) {
                out.push(b',');
            }
            json_str(out, t);
        });
    }
    out.push(b']');
}

/// The release as the struct the OpenAPI document describes, through serde: the oracle
/// `write_release` is held to.
#[cfg(test)]
pub(crate) fn release(r: &ReleaseRef<'_>, links: &mut crate::links::FeedLinks<'_>, usenet: bool) -> SearchRelease {
    let text = |s: Option<&str>| s.map(str::to_string);
    let lines = |s: Option<&str>| s.into_iter().flat_map(|l| l.split('\n')).map(str::to_string).collect();
    let mut link = String::new();
    links.write(r, &mut link);
    let mut flags = Vec::new();
    if !usenet {
        crate::torznab::each_tag(r, |t| flags.push(t.to_string()));
    }
    let published = UNIX_EPOCH + Duration::from_secs(r.published.0.max(0) as u64);
    SearchRelease {
        title: r.title().to_string(),
        guid: r.guid().or(r.download()).or(r.magnet()).or(r.details()).unwrap_or("").to_string(),
        download_url: (!link.is_empty()).then_some(link),
        magnet_url: text(r.magnet()),
        info_hash: text(r.infohash()),
        info_url: text(r.details()),
        categories: r.categories().to_vec(),
        size: r.size,
        files: r.files,
        grabs: r.grabs,
        seeders: r.seeders,
        leechers: r.leechers,
        peers: r.peers(),
        publish_date: DateTime(published),
        download_volume_factor: r.download_volume_factor,
        upload_volume_factor: r.upload_volume_factor,
        minimum_ratio: r.minimum_ratio,
        minimum_seed_time: r.minimum_seed_time,
        indexer_flags: flags,
        imdb_id: r.imdb,
        tmdb_id: r.tmdb,
        tvdb_id: r.tvdb,
        tv_rage_id: r.tvrage,
        tv_maze_id: r.tvmaze,
        trakt_id: r.trakt,
        douban_id: r.douban,
        poster_url: text(r.poster()),
        description: text(r.description()),
        genre: text(r.genre()),
        year: r.year,
        author: text(r.author()),
        book_title: text(r.book_title()),
        publisher: text(r.publisher()),
        album: text(r.album()),
        artist: text(r.artist()),
        label: text(r.label()),
        track: text(r.track()),
        languages: lines(r.languages()),
        subtitles: lines(r.subs()),
    }
}

/// Releases for the tests of the written JSON: every field set (texts to escape, a
/// non-finite factor, a negative size, lines of languages), none set, a magnet alone, a date
/// before 1970, flags of a native tracker.
#[cfg(test)]
pub(crate) fn samples() -> dredgr_engine::release::Releases {
    use dredgr_engine::date::Timestamp;
    use dredgr_engine::release::{Release, Releases, tags};
    let text = |s: &str| Some(s.to_string());
    let full = Release {
        title: "A \"quoted\" \\ title\u{1}\t é 😀 </script>".into(),
        guid: text("guid-1"),
        download: text("https://site.example/dl.php?id=1&key=x"),
        magnet: text("magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=A"),
        infohash: text("0123456789abcdef0123456789abcdef01234567"),
        details: text("https://site.example/t/1"),
        categories: vec![5000, 5040, 100_001],
        size: Some(-1),
        files: Some(3),
        grabs: Some(4),
        seeders: Some(5),
        leechers: Some(6),
        published: Timestamp(1_700_000_123),
        download_volume_factor: Some(0.0),
        upload_volume_factor: Some(f64::NAN),
        minimum_ratio: Some(1.25),
        minimum_seed_time: Some(3600),
        imdb: Some(111_161),
        tmdb: Some(278),
        tvdb: Some(71663),
        tvrage: Some(6190),
        tvmaze: Some(83),
        trakt: Some(1),
        douban: Some(1_292_052),
        poster: text("https://site.example/p.jpg"),
        description: text("line one\nline two \u{7f}"),
        genre: text("Drama"),
        year: Some(1994),
        author: text("Au"),
        book_title: text("Bt"),
        publisher: text("Pu"),
        album: text("Al"),
        artist: text("Ar"),
        label: text("La"),
        track: text("Tr"),
        languages: text("English\nFrench"),
        subs: text("German"),
        tags: tags::STATED | tags::FREELEECH | tags::SCENE,
    };
    let mut all = Releases::default();
    for r in [
        full.clone(),
        Release::default(),
        Release {
            title: "magnet only".into(),
            magnet: full.magnet.clone(),
            published: Timestamp(-86_400),
            ..Release::default()
        },
        Release {
            title: "Native".into(),
            download: text("/dl/2"),
            seeders: Some(2),
            tags: tags::FREELEECH,
            ..Release::default()
        },
    ] {
        all.push(&r);
    }
    all.push_with_peers(
        &Release { title: "peers".into(), download: text("/dl/3"), seeders: Some(4), ..Release::default() },
        Some(10),
    );
    all
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicU32, Ordering::SeqCst};

    use http_body_util::BodyExt as _;
    use serde_json::Value;

    use super::*;
    use crate::api::Snapshot;
    use crate::config::IndexerConfig;
    use crate::links::{LinkKey, SiteLink};
    use crate::store::Current;
    use crate::transport::HostQueue;
    use crate::tz::LocalZone;

    /// A site of the JSON bench definition: answers its search after `delay` with `status` (a
    /// row on 200), or never when `delay` is `None`; counts the searches it was sent.
    struct Site {
        base: String,
        hits: Arc<AtomicU32>,
    }

    async fn site(delay: Option<Duration>, status: u16, title: &'static str) -> Site {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let base = format!("http://{}/", listener.local_addr().expect("addr"));
        let hits = Arc::new(AtomicU32::new(0));
        let counted = Arc::clone(&hits);
        tokio::spawn(async move {
            loop {
                let (mut s, _) = listener.accept().await.expect("accept");
                let hits = Arc::clone(&counted);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        match s.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                    hits.fetch_add(1, SeqCst);
                    let Some(delay) = delay else {
                        let _ = s.read(&mut chunk).await;
                        tokio::time::sleep(Duration::from_secs(60)).await;
                        return;
                    };
                    tokio::time::sleep(delay).await;
                    let body = if status == 200 {
                        format!(
                            r#"{{"data":[{{"category_id":1,"name":"{title}","id":7,"info_hash":"0123456789abcdef0123456789abcdef01234567","size":1000,"seeders":5,"leechers":1,"completed":2,"created_unix":1763000000,"freeleech":1}}]}}"#
                        )
                    } else {
                        "{}".to_string()
                    };
                    let head = format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = s.write_all(format!("{head}{body}").as_bytes()).await;
                });
            }
        });
        Site { base, hits }
    }

    fn indexer(id: u32, base: &str, enable: bool) -> IndexerConfig {
        let definition =
            std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs/dredgrbenchjson.yml"));
        let options = crate::config::IndexerOptions { enable, ..Default::default() };
        IndexerConfig {
            id,
            name: format!("ix{id}"),
            definition: Some(definition),
            torznab: None,
            native: None,
            newznab: None,
            base_url: base.into(),
            settings: Vec::new(),
            request_timeout_s: None,
            tags: Vec::new(),
            sync_profile: 1,
            options,
            source: Default::default(),
        }
    }

    fn state(indexers: Vec<IndexerConfig>, deadline: Duration) -> Arc<State> {
        Arc::new(State {
            api_key: "k".into(),
            url_base: "/b".into(),
            deadline: deadline.into(),
            config: Current::new(Snapshot {
                indexers: indexers.into_iter().map(|c| (c.id, Arc::new(Indexer::new(c)))).collect::<HashMap<_, _>>(),
            }),
            hosts: HostQueue::default(),
            zone: LocalZone::utc(),
            links: LinkKey::from_bytes([7; crate::links::KEY_LEN]),
            system: Default::default(),
        })
    }

    /// The search's answer: status, content type, and each piece with when it came.
    async fn ask(state: &Arc<State>, query: &str, events: bool) -> (StatusCode, String, Vec<(Duration, String)>) {
        let mut req = hyper::Request::builder()
            .uri(format!("/b/dredgr/v1/search?{query}"))
            .header("host", "localhost:9696")
            .header("x-api-key", "k");
        if events {
            req = req.header("accept", "text/event-stream");
        }
        let started = std::time::Instant::now();
        let r =
            crate::api::handle(Arc::clone(state), req.body(http_body_util::Empty::<Bytes>::new()).expect("request"))
                .await;
        let status = r.status();
        let ct = r.headers().get(CONTENT_TYPE).map(|v| v.to_str().expect("text").to_string()).unwrap_or_default();
        let mut body = r.into_body();
        let mut pieces = Vec::new();
        while let Some(frame) = body.frame().await {
            if let Ok(data) = frame.expect("frame").into_data() {
                pieces.push((started.elapsed(), String::from_utf8(data.to_vec()).expect("UTF-8")));
            }
        }
        (status, ct, pieces)
    }

    fn whole(pieces: &[(Duration, String)]) -> Value {
        serde_json::from_str(&pieces.iter().map(|(_, p)| p.as_str()).collect::<String>()).expect("JSON")
    }

    /// Server-sent events, each as its name, its data and when it came.
    fn events(pieces: &[(Duration, String)]) -> Vec<(String, Value, Duration)> {
        pieces
            .iter()
            .flat_map(|(at, p)| {
                p.split("\n\n").filter(|e| !e.is_empty()).map(move |e| {
                    let name = e.lines().find_map(|l| l.strip_prefix("event: ")).expect("event name").to_string();
                    let data = e.lines().find_map(|l| l.strip_prefix("data: ")).expect("data");
                    (name, serde_json::from_str(data).expect("JSON data"), *at)
                })
            })
            .collect()
    }

    /// Streamed: the fast indexer's part comes as soon as it answered, the slow one's when it
    /// answered, the hung one's at the deadline as `timedOut`, then `end`; nothing waits for
    /// another indexer.
    #[tokio::test]
    async fn parts_come_as_each_indexer_answers() {
        let fast = site(Some(Duration::ZERO), 200, "Fast One").await;
        let slow = site(Some(Duration::from_millis(500)), 200, "Slow One").await;
        let hung = site(None, 200, "").await;
        let s = state(
            vec![indexer(1, &fast.base, true), indexer(2, &slow.base, true), indexer(3, &hung.base, true)],
            Duration::from_millis(1500),
        );
        for ix in [1, 2, 3] {
            s.indexer(ix).expect("indexer").ready().await.expect("definition");
        }
        let (status, ct, pieces) = ask(&s, "query=one", true).await;
        assert_eq!((status, ct.as_str()), (StatusCode::OK, "text/event-stream"));
        let mut ev = events(&pieces);
        let (start, data, when) = ev.remove(0);
        assert_eq!(
            (start.as_str(), data),
            (
                "start",
                serde_json::json!({ "indexers": [{ "id": 1, "name": "ix1" }, { "id": 2, "name": "ix2" }, { "id": 3, "name": "ix3" }] })
            ),
            "who is searched first"
        );
        assert!(when < Duration::from_millis(300), "the start after {when:?}");
        let names: Vec<(&str, Option<u64>, &str)> =
            ev.iter().map(|(n, d, _)| (n.as_str(), d["id"].as_u64(), d["status"].as_str().unwrap_or(""))).collect();
        assert_eq!(
            names,
            [
                ("indexer", Some(1), "ok"),
                ("indexer", Some(2), "ok"),
                ("indexer", Some(3), "timedOut"),
                ("end", None, "")
            ]
        );
        let at = |i: usize| ev[i].2;
        assert!(at(0) < Duration::from_millis(300), "the fast part after {:?}", at(0));
        assert!(
            at(1) >= Duration::from_millis(500) && at(1) < Duration::from_millis(1200),
            "the slow part after {:?}",
            at(1)
        );
        assert!(
            at(2) >= Duration::from_millis(1400) && at(2) < Duration::from_millis(2500),
            "the hung part after {:?}",
            at(2)
        );
        assert_eq!(ev[0].1["releases"][0]["title"], "Fast One");
        assert_eq!(ev[1].1["releases"][0]["title"], "Slow One");
        assert_eq!(ev[2].1["releases"], Value::Array(Vec::new()));
        assert!(ev[2].1["message"].as_str().is_some_and(|m| m.contains("deadline")), "{}", ev[2].1);
        assert_eq!(ev[3].1, serde_json::json!({ "indexers": 3, "releases": 2 }));
        assert_eq!(
            [fast.hits.load(SeqCst), slow.hits.load(SeqCst), hung.hits.load(SeqCst)],
            [1, 1, 1],
            "every site asked once, the hung one too"
        );
    }

    /// A release written straight from the engine's row is, byte for byte, the
    /// documented struct as serde writes it; so is a part.
    #[test]
    fn releases_are_written_as_the_struct_documents() {
        let key = LinkKey::from_bytes([7; crate::links::KEY_LEN]);
        let all = samples();
        for usenet in [false, true] {
            let mut links =
                crate::links::FeedLinks::plain(&key, "http://h:1/7/download", 7, "https://site.example/", false);
            let mut written = Vec::new();
            for (i, r) in all.iter().enumerate() {
                let want = serde_json::to_string(&release(&r, &mut links, usenet)).expect("json");
                let mut link = String::new();
                links.write(&r, &mut link);
                let mut got = Vec::new();
                write_release(&r, &Around { link: &link, usenet, id: 7, name: "x", now_ms: 0 }, &mut got);
                assert_eq!(String::from_utf8(got.clone()).expect("UTF-8"), want, "release {i}, usenet {usenet}");
                if i > 0 {
                    written.push(b',');
                }
                written.extend_from_slice(&got);
            }
            let releases: Vec<SearchRelease> = all.iter().map(|r| release(&r, &mut links, usenet)).collect();
            let count = releases.len() as u32;
            for (status, message, retry, next) in [
                (SearchStatus::Ok, None, None, Some(5)),
                (SearchStatus::Failed, Some("a \"bad\" site"), Some(60), None),
            ] {
                let want = SearchIndexer {
                    id: 7,
                    name: "Ix \u{2028}".into(),
                    protocol: if usenet { SearchProtocol::Usenet } else { SearchProtocol::Torrent },
                    status,
                    message: message.map(str::to_string),
                    retry_after_seconds: retry,
                    elapsed_ms: 12,
                    next_offset: next,
                    releases: releases.clone(),
                };
                let part = Part {
                    id: 7,
                    name: want.name.clone(),
                    usenet,
                    status,
                    message: want.message.clone(),
                    retry_after_seconds: retry,
                    elapsed_ms: 12,
                    next_offset: next,
                    count,
                    releases: written.clone(),
                };
                let mut got = Vec::new();
                write_part(&part, &mut got);
                assert_eq!(String::from_utf8(got).expect("UTF-8"), serde_json::to_string(&want).expect("json"));
            }
        }
    }
    /// A release as the API sends it: its link is dredgr's (as the feed's, to the same site
    /// link), its fields as the definition read them, its flags as the feed's tags.
    #[tokio::test]
    async fn releases_carry_what_the_feed_carries() {
        let fast = site(Some(Duration::ZERO), 200, "Row & One").await;
        let s = state(vec![indexer(4, &fast.base, true)], Duration::from_secs(5));
        let (status, ct, pieces) = ask(&s, "query=row&indexerIds=4", false).await;
        assert_eq!((status, ct.as_str()), (StatusCode::OK, "application/json"));
        let got = whole(&pieces);
        let doc = crate::native::document("");
        crate::native::tests::assert_valid(
            &doc,
            &serde_json::json!({ "$ref": "#/components/schemas/SearchAnswer" }),
            &got,
            "answer",
        );
        let r = &got["indexers"][0]["releases"][0];
        assert_eq!(r["title"], "Row & One");
        assert_eq!(
            (r["size"].as_i64(), r["seeders"].as_u64(), r["leechers"].as_u64(), r["grabs"].as_u64()),
            (Some(1000), Some(5), Some(1), Some(2))
        );
        assert_eq!(r["categories"], serde_json::json!([2000, 100001]));
        assert_eq!(r["publishDate"], "2025-11-13T02:13:20Z");
        assert_eq!(r["indexerFlags"], serde_json::json!(["freeleech"]));
        assert_eq!(r["infoUrl"], format!("{}details/7", fast.base));
        assert_eq!(r["guid"], format!("{}download/7.torrent", fast.base));
        let link = r["downloadUrl"].as_str().expect("link");
        let token = link
            .strip_prefix("http://localhost:9696/b/4/download?link=")
            .expect("dredgr's link")
            .split('&')
            .next()
            .expect("token");
        assert!(link.ends_with("&file=Row+%26+One"), "{link}");
        assert!(matches!(s.links.open(4, token), Some(SiteLink::AfterBase(l)) if l == "download/7.torrent"));
        let req = hyper::Request::builder()
            .uri("/b/4/api?t=search&q=row&apikey=k")
            .header("host", "localhost:9696")
            .body(http_body_util::Empty::<Bytes>::new())
            .expect("request");
        let feed = crate::api::handle(Arc::clone(&s), req).await.into_body().collect().await.expect("feed").to_bytes();
        let feed = String::from_utf8(feed.to_vec()).expect("UTF-8");
        assert!(feed.contains(&format!("<link>{}</link>", link.replace('&', "&amp;"))), "{feed}");
        assert!(feed.contains("<torznab:attr name=\"tag\" value=\"freeleech\" />"), "{feed}");
        assert_eq!(fast.hits.load(SeqCst), 1, "the feed's search shared with the API's");
    }

    /// Every indexer asked for is named with what became of it: a failing site `failed` (its
    /// back-off's time left given), then `backoff` and not asked again; one switched off
    /// `disabled` when named, left out when not.
    #[tokio::test]
    async fn failed_and_skipped_indexers_are_named() {
        let good = site(Some(Duration::ZERO), 200, "Good").await;
        let bad = site(Some(Duration::ZERO), 500, "").await;
        let off = site(Some(Duration::ZERO), 200, "Off").await;
        let s = state(
            vec![indexer(1, &good.base, true), indexer(2, &bad.base, true), indexer(3, &off.base, false)],
            Duration::from_secs(5),
        );
        let status_of = |got: &Value| -> Vec<(u64, String, Option<u64>)> {
            let mut v: Vec<_> = got["indexers"]
                .as_array()
                .expect("indexers")
                .iter()
                .map(|p| {
                    (
                        p["id"].as_u64().expect("id"),
                        p["status"].as_str().expect("status").to_string(),
                        p["retryAfterSeconds"].as_u64(),
                    )
                })
                .collect();
            v.sort();
            v
        };
        let (_, _, pieces) = ask(&s, "query=x", false).await;
        let got = whole(&pieces);
        let first = status_of(&got);
        assert_eq!(first.iter().map(|(id, st, _)| (*id, st.as_str())).collect::<Vec<_>>(), [(1, "ok"), (2, "failed")]);
        assert!(first[1].2.is_some_and(|s| s > 0), "the back-off's time left: {got}");
        let failed = got["indexers"].as_array().expect("indexers").iter().find(|p| p["id"] == 2).expect("part");
        assert!(failed["message"].as_str().is_some_and(|m| !m.is_empty()), "{failed}");
        let bad_hits = bad.hits.load(SeqCst);
        let (_, _, pieces) = ask(&s, "query=y&indexerIds=1,2&indexerIds=3", false).await;
        let second = status_of(&whole(&pieces));
        assert_eq!(
            second.iter().map(|(id, st, _)| (*id, st.as_str())).collect::<Vec<_>>(),
            [(1, "ok"), (2, "backoff"), (3, "disabled")]
        );
        assert_eq!(
            [good.hits.load(SeqCst), bad.hits.load(SeqCst), off.hits.load(SeqCst)],
            [2, bad_hits, 0],
            "the indexer in back-off and the one switched off not asked"
        );
        let (_, _, pieces) = ask(&s, "query=z&indexerIds=-2", false).await;
        assert_eq!(
            status_of(&whole(&pieces)).iter().map(|(id, _, _)| *id).collect::<Vec<_>>(),
            [1, 2],
            "-2: every torrent indexer switched on"
        );
        let (_, _, pieces) = ask(&s, "query=z&indexerIds=-1", false).await;
        assert_eq!(whole(&pieces), serde_json::json!({ "indexers": [] }));
    }

    /// On the wire: a whole answer keeps its `Content-Length` (the apps' feeds), the search's is
    /// chunked, its first event read off the connection while a slow site is still to answer.
    #[tokio::test]
    async fn the_stream_is_sent_chunked_and_whole_answers_keep_their_length() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let fast = site(Some(Duration::ZERO), 200, "Fast").await;
        let slow = site(Some(Duration::from_millis(800)), 200, "Slow").await;
        let s = state(vec![indexer(1, &fast.base, true), indexer(2, &slow.base, true)], Duration::from_secs(5));
        let listener = crate::api::listen("127.0.0.1:0".parse().expect("addr")).expect("listen");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.expect("accept");
                tokio::spawn(crate::api::serve_connection(Arc::clone(&s), stream, Duration::from_secs(5)));
            }
        });
        let mut c = tokio::net::TcpStream::connect(addr).await.expect("connect");
        c.write_all(b"GET /b/ping HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").await.expect("write");
        let mut got = String::new();
        c.read_to_string(&mut got).await.expect("read");
        assert!(got.to_ascii_lowercase().contains("content-length: 15\r\n"), "{got}");
        let mut c = tokio::net::TcpStream::connect(addr).await.expect("connect");
        let started = std::time::Instant::now();
        c.write_all(b"GET /b/dredgr/v1/search?query=a&apikey=k HTTP/1.1\r\nHost: x\r\nAccept: text/event-stream\r\nConnection: close\r\n\r\n").await.expect("write");
        let mut first = Vec::new();
        let mut buf = [0u8; 8192];
        while !String::from_utf8_lossy(&first).contains("event: indexer\n") {
            let n = c.read(&mut buf).await.expect("read");
            assert!(n > 0, "closed before the first event: {}", String::from_utf8_lossy(&first));
            first.extend_from_slice(&buf[..n]);
        }
        let took = started.elapsed();
        let first = String::from_utf8_lossy(&first).to_ascii_lowercase();
        assert!(took < Duration::from_millis(600), "the first event after {took:?}");
        assert!(first.contains("transfer-encoding: chunked\r\n") && !first.contains("content-length"), "{first}");
        let start = first
            .find("event: start\ndata: {\"indexers\":[{\"id\":1,\"name\":\"ix1\"},{\"id\":2,\"name\":\"ix2\"}]}\n\n");
        assert!(
            start.is_some_and(|at| first.find("event: indexer\ndata: {\"id\":1,").is_some_and(|part| at < part)),
            "{first}"
        );
        let mut rest = String::new();
        c.read_to_string(&mut rest).await.expect("read");
        assert!(rest.contains("\"id\":2,") && rest.contains("event: end\n"), "{rest}");
    }

    /// A Torznab site that has `total` releases and gives at most `page` a request (fewer when
    /// asked for a smaller `limit`) from the `offset` asked; every search's target is kept.
    async fn torznab(total: u32, page: u32) -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let base = format!("http://{}/", listener.local_addr().expect("addr"));
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let kept = Arc::clone(&asked);
        tokio::spawn(async move {
            loop {
                let (mut s, _) = listener.accept().await.expect("accept");
                let kept = Arc::clone(&kept);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        match s.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let target = String::from_utf8_lossy(&buf).split(' ').nth(1).unwrap_or("").to_string();
                    let number = |name: &str| {
                        target
                            .split(['?', '&'])
                            .find_map(|kv| kv.strip_prefix(name)?.strip_prefix('=')?.parse::<u32>().ok())
                    };
                    let body = if target.contains("t=caps") {
                        "<caps><searching><search available=\"yes\" supportedParams=\"q\"/></searching><categories><category id=\"2000\" name=\"Movies\"/></categories></caps>".to_string()
                    } else {
                        kept.lock().expect("lock").push(target.clone());
                        let from = number("offset").unwrap_or(0);
                        let to = total.min(from.saturating_add(number("limit").unwrap_or(page).min(page)));
                        let items: String = (from..to).map(|i| format!("<item><title>R{i}</title><guid>g{i}</guid><pubDate>Tue, 10 Nov 2026 10:00:00 +0000</pubDate><enclosure url=\"http://x/{i}.torrent\" length=\"5\" type=\"application/x-bittorrent\"/><category>2000</category></item>")).collect();
                        format!("<rss version=\"2.0\"><channel>{items}</channel></rss>")
                    };
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = s.write_all(format!("{head}{body}").as_bytes()).await;
                });
            }
        });
        (base, asked)
    }

    fn torznab_indexer(id: u32, base: &str) -> IndexerConfig {
        let tz = crate::config::TorznabConfig { api_path: "/api".into(), ..Default::default() };
        IndexerConfig { definition: None, torznab: Some(tz), base_url: base.into(), ..indexer(id, base, true) }
    }

    /// Paging per indexer: each part says where its next releases start while it may
    /// have more, and one search asks each indexer from its own offset; an indexer that does
    /// not page is offered no next page (its query limit is not spent on a page it answers
    /// empty), nor is one that gave less than the `limit` asked.
    #[tokio::test]
    async fn each_indexer_pages_from_its_own_offset() {
        let (base_a, asked_a) = torznab(130, 50).await;
        let (base_b, asked_b) = torznab(30, 25).await;
        let plain = site(Some(Duration::ZERO), 200, "Plain").await;
        let limits =
            crate::transport::Limits { spacing: Duration::from_millis(5), ..crate::transport::Limits::default() };
        let spaced = [torznab_indexer(1, &base_a), torznab_indexer(2, &base_b), indexer(3, &plain.base, true)]
            .map(|c| (c.id, Arc::new(Indexer::with_limits(c, limits))));
        let s = Arc::new(State {
            config: Current::new(Snapshot { indexers: HashMap::from(spaced) }),
            ..Arc::try_unwrap(state(Vec::new(), Duration::from_secs(5))).ok().expect("state")
        });
        let parts = |pieces: &[(Duration, String)]| {
            let mut out: Vec<(u64, usize, Value)> = whole(pieces)["indexers"]
                .as_array()
                .expect("parts")
                .iter()
                .map(|p| {
                    (
                        p["id"].as_u64().expect("id"),
                        p["releases"].as_array().expect("releases").len(),
                        p["nextOffset"].clone(),
                    )
                })
                .collect();
            out.sort_by_key(|p| p.0);
            out
        };
        let (status, _, pieces) = ask(&s, "query=x", false).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(parts(&pieces), [(1, 50, Value::from(50)), (2, 25, Value::from(25)), (3, 1, Value::Null)]);
        let (_, _, pieces) = ask(&s, "query=x&indexerIds=1,2&offset=1:50,2:25", false).await;
        assert_eq!(
            parts(&pieces),
            [(1, 50, Value::from(100)), (2, 5, Value::from(30))],
            "each indexer from where its part said"
        );
        let (_, _, pieces) = ask(&s, "query=x&indexerIds=1,2&offset=1:100,2:30", false).await;
        assert_eq!(parts(&pieces), [(1, 30, Value::from(130)), (2, 0, Value::Null)], "the last page says no more");
        let offsets = |asked: &std::sync::Mutex<Vec<String>>| {
            asked
                .lock()
                .expect("lock")
                .iter()
                .map(|t| t.split('&').find(|kv| kv.starts_with("offset=")).unwrap_or("").to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(offsets(&asked_a), ["", "offset=50", "offset=100"]);
        assert_eq!(offsets(&asked_b), ["", "offset=25", "offset=30"]);
        let (_, _, pieces) = ask(&s, "query=x&limit=20&offset=110", false).await;
        assert_eq!(
            parts(&pieces),
            [(1, 20, Value::from(130)), (2, 0, Value::Null), (3, 0, Value::Null)],
            "a full page is `limit` releases"
        );
        let (_, _, pieces) = ask(&s, "query=x&limit=40&offset=3:0,100", false).await;
        assert_eq!(
            parts(&pieces),
            [(1, 30, Value::Null), (2, 0, Value::Null), (3, 1, Value::Null)],
            "fewer than `limit` is the last page"
        );
        assert_eq!(plain.hits.load(SeqCst), 2, "the plain indexer asked at offset 0 only; its next page not sent");
        for (query, says) in [
            ("indexerIds=1&offset=2:5", "indexer 2 is not one"),
            ("offset=1:5,1:6", "more than once"),
            ("offset=5,6", "more than one number"),
            ("offset=1:x", "\"1:x\""),
        ] {
            let (status, _, pieces) = ask(&s, query, false).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
            let detail = whole(&pieces)["detail"].as_str().expect("detail").to_string();
            assert!(detail.contains(says), "{query}: {detail}");
        }
    }

    /// What the search does not take is refused, naming it, before any site is asked.
    #[tokio::test]
    async fn bad_parameters_are_refused() {
        let good = site(Some(Duration::ZERO), 200, "Good").await;
        let s = state(vec![indexer(1, &good.base, true)], Duration::from_secs(5));
        for (query, names) in [
            ("q=x", "q"),
            ("type=tv", "type"),
            ("indexerIds=1,x", "indexerIds"),
            ("indexerIds=5", "5"),
            ("categories=a", "categories"),
            ("limit=-1", "limit"),
            ("offset=x", "offset"),
        ] {
            let (status, ct, pieces) = ask(&s, query, false).await;
            assert_eq!((status, ct.as_str()), (StatusCode::BAD_REQUEST, "application/problem+json"), "{query}");
            let detail = whole(&pieces)["detail"].as_str().expect("detail").to_string();
            assert!(detail.contains(names), "{query}: {detail}");
        }
        assert_eq!(good.hits.load(SeqCst), 0);
    }

    /// Each type-specific parameter is taken with the types whose feed mode lists it and refused
    /// with every other type (none given included), naming it and the types that take it, before
    /// any site is asked.
    #[tokio::test]
    async fn type_specific_parameters_go_with_their_types() {
        let good = site(Some(Duration::ZERO), 200, "Good").await;
        let s = state(vec![indexer(1, &good.base, true)], Duration::from_secs(5));
        let mut checked = 0;
        for &(name, feed) in PARAMETERS {
            let Some(feed) = feed.filter(|f| specific(f)) else { continue };
            for mode in SearchMode::ALL.map(Some).into_iter().chain([None]) {
                let typed = mode.map(|m| format!("type={}&", m.word())).unwrap_or_default();
                let query = format!("query=x&{typed}{name}=1");
                let before = good.hits.load(SeqCst);
                let (status, _, pieces) = ask(&s, &query, false).await;
                if mode.is_some_and(|m| m.takes().contains(&feed)) {
                    assert_eq!(status, StatusCode::OK, "{query}");
                    continue;
                }
                assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
                let detail = whole(&pieces)["detail"].as_str().expect("detail").to_string();
                let word = mode.unwrap_or(SearchMode::Search).word();
                assert_eq!(
                    detail,
                    format!("{name}: only with type={}; this search's type is {word}.", types_taking(feed))
                );
                assert_eq!(good.hits.load(SeqCst), before, "{query}");
                checked += 1;
            }
        }
        assert_eq!(checked, 80);
    }

    /// The document gives `type` as the search types and says, for each parameter, the types
    /// that take it, as the route checks them.
    #[test]
    fn the_document_says_which_types_take_each_parameter() {
        let doc = super::super::document("");
        let params = doc["paths"]["/search"]["get"]["parameters"].as_array().expect("parameters");
        let names: Vec<&str> = params.iter().filter_map(|p| p["name"].as_str()).collect();
        let route: Vec<&str> = PARAMETERS.iter().map(|(n, _)| *n).filter(|n| *n != "apikey").collect();
        assert_eq!(names, route);
        let mode = params.iter().find(|p| p["name"] == "type").expect("type");
        assert_eq!(mode["schema"]["$ref"], "#/components/schemas/SearchMode");
        let words: Vec<&str> = SearchMode::ALL.iter().map(|m| m.word()).collect();
        assert_eq!(doc["components"]["schemas"]["SearchMode"]["enum"], serde_json::json!(words));
        for &(name, feed) in PARAMETERS.iter().filter(|(n, _)| *n != "apikey") {
            let said = params.iter().find(|p| p["name"] == name).expect(name)["description"].as_str().expect("text");
            match feed.filter(|f| specific(f)) {
                Some(feed) => {
                    assert!(said.ends_with(&format!(" Only with type={}.", types_taking(feed))), "{name}: {said}")
                }
                None => assert!(!said.contains("Only with type"), "{name}: {said}"),
            }
        }
    }
}
