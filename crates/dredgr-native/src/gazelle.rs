//! The Gazelle base itself (Prowlarr 2.7.0.5723's `Gazelle/GazelleBase.cs`,
//! `GazelleRequestGenerator.cs` and `GazelleParser.cs`, read as data, the custom-code rule): the
//! address every site on it asks (Secret Cinema, DICMusic, BrokenStones, AlphaRatio), when a failed answer
//! ends the session, and the base's own reader, which DICMusic uses as it is
//! and BrokenStones too. The runs (login by form or a cookie, the turned-away retry, grabs) are
//! [`GreatPosterWall`]'s.
//!
//! - Search: `GET ajax.php?action=browse&order_by=time&order_way=desc[&searchstr=..]
//!   [&filter_cat[n]=1..]`, then a movie's `cataloguenumber` (its IMDb id beside the term) or a
//!   music search's `artistname` (not `VA`), `groupname` and `recordlabel` (no year). The term
//!   sanitized, dots as spaces; a mode the caps lack asks as a basic search with its term. No
//!   pages but AlphaRatio's: after the categories its `freetorrent=1`, `scene=0` and
//!   `page=offset/limit+1`.
//! - Answer ([`read`]): `GazelleApi.cs`'s types (Redacted's readers, [`crate::redacted`]). A
//!   status other than 200 or a type other than JSON fails, and ends the session but for a 429
//!   or 5xx (the parser drops its cookies); a `status` other than `success` or no `response` is
//!   no releases; no `results` fails. Each torrent of a group is a row, a group without
//!   `torrents` is one; every row, newest first (a torrent without a time last, dated by the
//!   search), no RSS cut (`limit` not applied, as Prowlarr).
//! - Rows: `Artist - Album (Year) [Format Encoding] [Media]` and ` [Cue]`, decoded once as a
//!   whole; a one-row group its name. A torrent's `time` in UTC (a zone it names honoured); a
//!   one-row group's `groupTime` seconds, else a date (Orpheus' reading, EXPLAINED
//!   `dicmusic-group-time`). Categories by name; none or one containing "Select Category" the
//!   site's first. The poster the group's `cover`, joined to the address unless it starts with
//!   `http` (in any case, spaces around dropped: EXPLAINED `dicmusic-cover`). Counts below 0 as 0
//!   (`dicmusic-out-of-range`).
//! - Links: `torrents.php?action=download&id=<id>`, `&usetoken=1` when tokens are preferred or
//!   required and the torrent can use one and is not free (free, neutral or personal); with
//!   tokens required one that can use none and is not free is left out.

use dredgr_engine::date::{Clock, Timestamp, UTC};
use dredgr_engine::newznab::Caps;
use dredgr_engine::release::{Release, Releases, tags};
use dredgr_engine::search::{Grabbed, Outcome, Query, Request, Response, SearchError, SearchType};
use serde::de::{IgnoredAny, MapAccess};

use crate::asker::Asker;
use crate::greatposterwall::{GreatPosterWall, Kind, refused};
use crate::newton::{Fields, Item, ListOf, Newton};
use crate::redacted::{Flags, GroupInfo, Torrent, counts, dated_group_time, details_at, group_info};
use crate::{Rows, push_pair, term};

/// The search's address; none when the site is not asked (a parameter or category the caps lack:
/// observed Secret Cinema's `modes-b`, `modes-d`, `cats-*`, DICMusic's `movie-imdb`,
/// `audio-mp3`). TV and book searches, and movie ones where the caps have none, ask as a basic
/// one with the term (observed `tv-q`, `book`, DICMusic's `movie-q`).
pub(crate) fn search_url(t: &GreatPosterWall, q: &Query) -> Option<String> {
    if t.caps.answers_empty(q) {
        return None;
    }
    let words = term::sanitized(q.q.as_deref().unwrap_or(""));
    let term = match q.kind {
        SearchType::Tv => format!("{} {}", words.trim(), crate::avistaz::episode_term(q, false)),
        _ => words,
    };
    let mut url = format!("{}ajax.php?action=browse&order_by=time&order_way=desc", t.base);
    let term = term.trim();
    if !term.is_empty() {
        push_pair(&mut url, "searchstr", &term.replace('.', " "));
    }
    for c in t.caps.map.tracker_categories(&q.categories) {
        push_pair(&mut url, &format!("filter_cat[{c}]"), "1");
    }
    if t.kind == Kind::AlphaRatio {
        if t.freeleech {
            push_pair(&mut url, "freetorrent", "1");
        }
        if t.exclude_scene {
            push_pair(&mut url, "scene", "0");
        }
        if let (Some(limit), Some(offset)) = (q.limit.filter(|&l| l > 0), q.offset.filter(|&o| o > 0)) {
            push_pair(&mut url, "page", &(offset / limit + 1).to_string());
        }
    }
    fn given(v: &Option<String>) -> Option<&str> {
        v.as_deref().filter(|v| !v.trim().is_empty())
    }
    match q.kind {
        SearchType::Movie => {
            if let Some(id) = term::imdb(q) {
                push_pair(&mut url, "cataloguenumber", &id);
            }
        }
        SearchType::Music => {
            // As given, dots kept; `VA` (exactly) asks for no artist (observed `music-all`,
            // `music-va`).
            if let Some(artist) = given(&q.artist).filter(|a| *a != "VA") {
                push_pair(&mut url, "artistname", artist);
            }
            if let Some(album) = given(&q.album) {
                push_pair(&mut url, "groupname", album);
            }
            if let Some(label) = given(&q.label) {
                push_pair(&mut url, "recordlabel", label);
            }
        }
        _ => {}
    }
    Some(url)
}

/// Whether a failed answer ends the session (Prowlarr's parser drops its cookies on any status
/// but 200 and on a type other than JSON; a 429 or 5xx never reaches it, observed `c-401`,
/// `c-403` against `c-429`, `c-503`).
pub(crate) fn ends_session(resp: &Response) -> bool {
    match resp.status {
        200 => !resp.header("content-type").unwrap_or("").contains("application/json"),
        429 | 500..=599 => false,
        _ => true,
    }
}

/// A search's answer read by the base's parser: Prowlarr's checks, then every row newest first
/// (observed `paging`); a group without torrents is the one row (observed `rows`).
pub(crate) fn read(
    t: &GreatPosterWall,
    url: &str,
    resp: &Response,
    requested: &[u32],
    clock: &Clock<'_>,
) -> Result<Outcome, SearchError> {
    if resp.status != 200 {
        return Err(refused(url, resp));
    }
    let how = Reading { name: t.spec().name, check: Body::pages_as_text, keep: usize::MAX };
    let info = |g: &_, ts: &_| group_info(false, g, ts).map(|i| (poster(&t.base, i.cover.as_deref()), i));
    read_answer(&how, resp, info, |(poster, info), r| match r {
        Some(r) => torrent(t, info, poster.as_deref(), r, requested, clock.now),
        None => single(t, info, poster.as_deref(), requested, clock),
    })
}

/// A row of an answer: its date key (newest first; `i64::MIN`, no time, last), release and peers.
pub(crate) type Row = (i64, Release, u64);

/// How a site uses its freeleech tokens (the `useFreeleechToken` setting).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TokenUse {
    Never,
    Preferred,
    Required,
}

impl TokenUse {
    /// The setting's value: `1` preferred, `2` required, anything else never.
    pub(crate) fn read(setting: &str) -> TokenUse {
        match setting.trim() {
            "1" => TokenUse::Preferred,
            "2" => TokenUse::Required,
            _ => TokenUse::Never,
        }
    }
}

/// The answer as Prowlarr's `GazelleResponse` holds it (`GreatPosterWallResponse` alike), of
/// groups `G`.
#[derive(Default)]
pub(crate) struct Answer<G> {
    pub(crate) status: Newton,
    pub(crate) response: Item<Body<G>>,
}

impl<G: Fields> Fields for Answer<G> {
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A) -> Result<(), A::Error> {
        match k {
            "status" => self.status = a.next_value()?,
            "response" => self.response = a.next_value()?,
            _ => {
                a.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

/// Its `response` (`GazelleBrowseResponse`: the page numbers are texts, observed `pages-text`).
#[derive(Default)]
pub(crate) struct Body<G> {
    pub(crate) current_page: Newton,
    pub(crate) pages: Newton,
    pub(crate) results: ListOf<G>,
}

impl<G: Fields> Fields for Body<G> {
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A) -> Result<(), A::Error> {
        match k {
            "currentpage" => self.current_page = a.next_value()?,
            "pages" => self.pages = a.next_value()?,
            "results" => self.results = a.next_value()?,
            _ => {
                a.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

impl<G> Body<G> {
    /// The page numbers converted as texts (Prowlarr's `GazelleBrowseResponse`).
    pub(crate) fn pages_as_text(&self) -> Result<(), String> {
        self.current_page.clone().text("currentPage").and(self.pages.clone().text("pages")).map(drop)
    }
}

/// A group of an answer, whose torrents are read one by one.
pub(crate) trait Group: Fields {
    type Torrent: Fields;
    fn take_torrents(&mut self) -> ListOf<Self::Torrent>;
}

/// How a site's answer is read by [`read_answer`].
pub(crate) struct Reading<'a, G> {
    /// The site's name in the errors.
    pub(crate) name: &'a str,
    /// Run on a `response` before its `status` is looked at (the page numbers' conversion).
    pub(crate) check: fn(&Body<G>) -> Result<(), String>,
    /// The rows kept, the newest.
    pub(crate) keep: usize,
}

/// A search's JSON answer as Prowlarr's Gazelle parsers read it: a type other than JSON fails; a
/// `status` other than `success` (as written) or no `response` is no releases (observed
/// `failure`, `status-upper`, `status-missing`, `response-null`); no `results` fails (observed
/// `results-null`, `results-missing`). Each group's `info` is read first: a group that cannot be
/// read is left out with every one of its torrents, at least one row. Then `row` reads each torrent,
/// or the group itself (`None`) when it has no list of torrents. Rows newest first, ties in the
/// site's order (a stable sort).
pub(crate) fn read_answer<G: Group, I>(
    how: &Reading<'_, G>,
    resp: &Response,
    info: impl Fn(&G, &ListOf<G::Torrent>) -> Result<I, String>,
    mut row: impl FnMut(&I, Option<Item<G::Torrent>>) -> Result<Option<Row>, SearchError>,
) -> Result<Outcome, SearchError> {
    let content_type = resp.header("content-type").unwrap_or("");
    if !content_type.contains("application/json") {
        return Err(SearchError::Response(format!(
            "Unexpected response header {content_type} from indexer request, expected application/json"
        )));
    }
    let name = how.name;
    let answer: Item<Answer<G>> = crate::strict::from_slice_newtonsoft(&resp.body, content_type)
        .map_err(|e| SearchError::Response(format!("{name}'s answer is not JSON as expected: {e}")))?;
    let not_read = |why: &str| SearchError::Response(format!("{name}'s answer cannot be read: {why}"));
    let Item::Is(answer) = answer else { return Err(not_read("it is not an object")) };
    let status = answer.status.text("status").map_err(|e| not_read(&e))?;
    let body = match answer.response {
        Item::Is(b) => Some(b),
        Item::Null => None,
        Item::Other => return Err(not_read("`response` is not an object")),
    };
    if let Some(b) = &body {
        (how.check)(b).map_err(|e| not_read(&e))?;
    }
    let Some(body) = body.filter(|_| status.as_deref() == Some("success")) else { return Ok(Outcome::default()) };
    let ListOf::Items(groups) = body.results else { return Err(not_read("`response.results` is not a list")) };
    let mut rows = Rows::default();
    let mut page: Vec<Row> = Vec::new();
    for g in groups {
        let mut g = match g {
            Item::Is(g) => g,
            Item::Null => {
                rows.count::<()>(Err(SearchError::Row("a group that is null".into())))?;
                continue;
            }
            Item::Other => {
                rows.count::<()>(Err(SearchError::Row("a group that is not an object".into())))?;
                continue;
            }
        };
        let torrents = g.take_torrents();
        let info = match info(&g, &torrents) {
            Ok(info) => info,
            Err(why) => {
                let n = match &torrents {
                    ListOf::Items(ts) => ts.len().max(1),
                    _ => 1,
                };
                for _ in 0..n {
                    rows.count::<()>(Err(SearchError::Row(why.clone())))?;
                }
                continue;
            }
        };
        match torrents {
            ListOf::Items(ts) => {
                for r in ts {
                    if let Some(Some(x)) = rows.count(row(&info, Some(r)))? {
                        page.push(x);
                    }
                }
            }
            _ => {
                if let Some(Some(x)) = rows.count(row(&info, None))? {
                    page.push(x);
                }
            }
        }
    }
    page.sort_by_key(|(at, ..)| std::cmp::Reverse(*at));
    page.truncate(how.keep);
    let mut releases = Releases::default();
    releases.reserve(page.len(), 256);
    for (_, release, peers) in &page {
        releases.push_with_peers(release, Some(*peers));
    }
    rows.end(releases)
}

/// The categories of a row named `category`: none or one containing "Select Category" is the
/// site's first, another by its name without regard to case (observed `rows`: `music`, `movies`,
/// `Select Category Please`); an unknown or empty name gives none (the row is dropped, `cat-*`).
pub(crate) fn categories(caps: &Caps, category: Option<&str>) -> Vec<u32> {
    let mut out = Vec::new();
    match category {
        None => caps.map.add_release_categories("1", &mut out, 0),
        Some(c) if c.contains("Select Category") => caps.map.add_release_categories("1", &mut out, 0),
        Some(c) => caps.map.add_desc_categories(c, &mut out, 0),
    }
    out
}

/// At most this many redirects for a file (Prowlarr's HTTP client).
const MAX_GRAB_REDIRECTS: u32 = 4;

/// What a file asked with a token says when the token cannot be spent (Prowlarr's four).
const NO_TOKEN: [&str; 4] = [
    "You do not have any freeleech tokens left.",
    "You do not have enough freeleech tokens",
    "This torrent is too large.",
    "You cannot use tokens here",
];

/// A grab's file: redirects followed (observed `grab-redirect`), a magnet one the answer
/// (`grab-magnet`); when `retry`, the site's page saying a token cannot be spent, for a link
/// asking to spend one, asks once more without `usetoken` (as Jackett's Simurg; EXPLAINED
/// `redacted-token-retry`, `orpheus-token-retry`, `greatposterwall-token-retry`: Prowlarr means
/// to, but fails the grab on the page first).
pub(crate) struct FileGrab {
    /// The address asked next.
    pub(crate) url: String,
    hops: u32,
    /// Asked once more without `usetoken`.
    asked_again: bool,
    retry: bool,
}

/// What the answer to [`FileGrab::url`] leads to.
pub(crate) enum Fed {
    /// [`FileGrab::url`] is asked: a redirect's address or the link without its token.
    Ask,
    Done(Result<Grabbed, SearchError>),
    /// A redirect to an address the caller's `ends_session` named; nothing changed.
    SessionEnded,
}

impl FileGrab {
    pub(crate) fn new(url: String, retry: bool) -> FileGrab {
        FileGrab { url, hops: 0, asked_again: false, retry }
    }

    /// What the grab got, each address asked with the request `ask` makes of it; no redirect
    /// ends a session.
    pub(crate) async fn fetch(mut self, asker: &Asker, ask: impl Fn(&str) -> Request) -> Result<Grabbed, SearchError> {
        loop {
            if let Fed::Done(r) = self.feed(asker.ask(ask(&self.url)).await, |_| false) {
                return r;
            }
        }
    }

    /// The answer to [`FileGrab::url`]; `ends_session` is asked of a redirect's address before
    /// it is followed.
    pub(crate) fn feed(&mut self, resp: Response, ends_session: impl FnOnce(&str) -> bool) -> Fed {
        Fed::Done(match resp.status {
            300..=399 => {
                let Some(location) = resp.header("location").map(str::trim).filter(|l| !l.is_empty()) else {
                    return Fed::Done(Err(SearchError::Status(resp.status)));
                };
                if location.len() > 7 && location[..7].eq_ignore_ascii_case("magnet:") {
                    Ok(Grabbed::Magnet(location.to_string()))
                } else {
                    let to = dredgr_engine::release::resolve_url(&self.url, location);
                    if ends_session(&to) {
                        return Fed::SessionEnded;
                    }
                    if self.hops >= MAX_GRAB_REDIRECTS {
                        Err(SearchError::Redirects(format!(
                            "the site redirected the grab more than {MAX_GRAB_REDIRECTS} times"
                        )))
                    } else {
                        self.hops += 1;
                        self.url = to;
                        return Fed::Ask;
                    }
                }
            }
            200..=299 if self.no_token_left(&resp) => {
                self.asked_again = true;
                self.url = without_token(&self.url);
                return Fed::Ask;
            }
            200..=299 => Ok(Grabbed::File(resp)),
            s => Err(SearchError::Status(s)),
        })
    }

    /// Asks `link` again from the start (a new session), without its token when it was asked
    /// again without one; its redirects counted afresh.
    pub(crate) fn restart(&mut self, link: &str) {
        self.url = if self.asked_again { without_token(link) } else { link.to_string() };
        self.hops = 0;
    }

    /// The site's page saying a token cannot be spent, for a link asking to spend one
    /// (Prowlarr's test: not starting as a torrent does, one of its four messages). The pair's
    /// name read without case: Secret Cinema's links say `useToken` (EXPLAINED
    /// `secretcinema-token-retry`).
    fn no_token_left(&self, resp: &Response) -> bool {
        if !self.retry
            || self.asked_again
            || resp.body.first().is_none_or(|&b| b == b'd')
            || !self
                .url
                .split_once('?')
                .is_some_and(|(_, q)| q.split('&').any(|p| p.eq_ignore_ascii_case("usetoken=1")))
        {
            return false;
        }
        let page = String::from_utf8_lossy(&resp.body);
        NO_TOKEN.iter().any(|m| page.contains(m))
    }
}

/// The link without its `usetoken` pair (named in any case).
pub(crate) fn without_token(url: &str) -> String {
    let Some((path, query)) = url.split_once('?') else { return url.to_string() };
    let kept: Vec<&str> =
        query.split('&').filter(|p| !p.split('=').next().is_some_and(|k| k.eq_ignore_ascii_case("usetoken"))).collect();
    if kept.is_empty() { path.to_string() } else { format!("{path}?{}", kept.join("&")) }
}

/// The poster of a group's `cover`: none when null or empty; as given when it starts with
/// `http`, else joined to the site's address (observed `rows`, `cover-*`). EXPLAINED
/// `dicmusic-cover`: `http` matched in any case and spaces around dropped first, where Prowlarr
/// joins `HTTPS://..` and ` https://..` to the address, a link that leads nowhere.
fn poster(base: &str, cover: Option<&str>) -> Option<String> {
    let cover = cover.map(str::trim).filter(|c| !c.is_empty())?;
    if cover.get(..4).is_some_and(|s| s.eq_ignore_ascii_case("http")) {
        return Some(cover.to_string());
    }
    Some(format!("{}/{}", base.trim_end_matches('/'), cover.trim_start_matches('/')))
}

/// Left out before it is read further: tokens required, none can be spent and it is not free
/// (observed `token-required`).
fn skipped(t: &GreatPosterWall, flags: Flags) -> bool {
    t.tokens == TokenUse::Required && !flags.token && !flags.is_free()
}

/// The file's link: `usetoken=1` when tokens are used, one can be spent and it is not free
/// (observed `token-*`).
fn download(t: &GreatPosterWall, id: i32, flags: Flags) -> String {
    let mut url = format!("{}torrents.php?action=download&id={id}", t.base);
    if t.tokens != TokenUse::Never && flags.token && !flags.is_free() {
        url.push_str("&usetoken=1");
    }
    url
}

/// A row's release with what both kinds share; counts below 0 as 0 (EXPLAINED
/// `dicmusic-out-of-range`: Prowlarr writes them as given).
#[allow(clippy::too_many_arguments, reason = "the fields both kinds of row share, each read apart")]
fn release(
    t: &GreatPosterWall,
    title: String,
    details: String,
    id: i32,
    flags: Flags,
    categories: Vec<u32>,
    size: i64,
    seeders: i32,
    files: i32,
    snatches: Option<i32>,
    published: Timestamp,
    poster: Option<&str>,
) -> Release {
    Release {
        title,
        guid: Some(details.clone()),
        details: Some(details),
        download: Some(download(t, id, flags)),
        categories,
        size: Some(size),
        files: Some(u64::try_from(files).unwrap_or(0)),
        grabs: snatches.map(|g| u64::try_from(g).unwrap_or(0)),
        seeders: Some(u64::try_from(seeders).unwrap_or(0)),
        published,
        poster: poster.map(str::to_string),
        download_volume_factor: Some(if flags.is_free() { 0.0 } else { 1.0 }),
        upload_volume_factor: Some(if flags.neutral { 0.0 } else { 1.0 }),
        ..Release::default()
    }
}

/// A group's torrent: its date key, release and peers; none when dropped (tokens required and
/// none usable, no known category, the requested categories). One Prowlarr cannot convert
/// ([`SearchError::Row`]) is left out, the others kept (Prowlarr fails the search on it).
fn torrent(
    t: &GreatPosterWall,
    g: &GroupInfo,
    poster: Option<&str>,
    r: Item<Torrent>,
    requested: &[u32],
    now: Timestamp,
) -> Result<Option<(i64, Release, u64)>, SearchError> {
    let row = SearchError::Row;
    let r = match r {
        Item::Is(r) => r,
        Item::Null => return Err(row("a torrent that is null".into())),
        Item::Other => return Err(row("a torrent that is not an object".into())),
    };
    if let Some(e) = r.unused {
        return Err(row(e));
    }
    // Every property of Prowlarr's class converted, used or not.
    let id = r.id.int32("torrentId").map_err(row)?;
    r.remaster_year.text("remasterYear").map_err(row)?;
    r.remaster_title.text("remasterTitle").map_err(row)?;
    r.release_name.text("releaseName").map_err(row)?;
    let media = r.media.text("media").map_err(row)?;
    let encoding = r.encoding.text("encoding").map_err(row)?;
    let format = r.format.text("format").map_err(row)?;
    r.has_log.boolean("hasLog").map_err(row)?;
    r.log_score.int32("logScore").map_err(row)?;
    let has_cue = r.has_cue.boolean("hasCue").map_err(row)?;
    let scene = r.scene.boolean("scene").map_err(row)?;
    let files = r.files.int32("fileCount").map_err(row)?;
    let time = utc_time(&r.time).map_err(row)?;
    let size = r.size.text("size").map_err(row)?;
    let snatches = r.snatches.int32_or_none("snatches").map_err(row)?;
    let seeders = r.seeders.text("seeders").map_err(row)?;
    let leechers = r.leechers.text("leechers").map_err(row)?;
    let category = r.category.text("category").map_err(row)?;
    let flags = Flags::read(false, r.free, r.neutral, r.freeload, r.personal, r.token).map_err(row)?;
    if skipped(t, flags) {
        return Ok(None);
    }
    let details = details_at(&t.base, g.id.as_deref(), id)?;
    let size = Newton::from(size).parsed_int64("size").map_err(row)?;
    let c = counts(Newton::from(seeders), Newton::from(leechers))?;
    let o = |s: &Option<String>| s.as_deref().unwrap_or_default().to_string();
    // Decoded once, as a whole, `[ ] []` when empty (observed `rows`, `format-entities`).
    let mut title =
        format!("{} - {} ({}) [{} {}] [{}]", o(&g.artist), o(&g.name), o(&g.year), o(&format), o(&encoding), o(&media));
    if has_cue {
        title.push_str(" [Cue]");
    }
    let title = dredgr_engine::filter::html_decode(&title);
    let categories = categories(&t.caps, category.as_deref());
    if !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    // Without a time it reads: shown as of the search, sorted last (observed `time-null`,
    // `time-empty`, `time-missing`).
    let mut release = release(
        t,
        title,
        details,
        id,
        flags,
        categories,
        size,
        c.seeders,
        files,
        snatches,
        time.unwrap_or(now),
        poster,
    );
    release.tags = if scene { tags::SCENE } else { 0 };
    Ok(Some((time.map_or(i64::MIN, |d| d.0), release, c.peers)))
}

/// The one row of a group without torrents (its torrent's fields on the group), titled by the
/// group's name; a blank one is dropped (observed `s-name-null`).
fn single(
    t: &GreatPosterWall,
    g: &GroupInfo,
    poster: Option<&str>,
    requested: &[u32],
    clock: &Clock<'_>,
) -> Result<Option<(i64, Release, u64)>, SearchError> {
    let row = SearchError::Row;
    if skipped(t, g.flags) {
        return Ok(None);
    }
    let details = details_at(&t.base, g.id.as_deref(), g.torrent_id)?;
    let size = Newton::from(g.size.clone()).parsed_int64("size").map_err(row)?;
    let c = counts(Newton::from(g.seeders.clone()), Newton::from(g.leechers.clone()))?;
    let published = dated_group_time(g.time.as_deref(), clock).map_err(row)?;
    let title = g.name.as_deref().map(dredgr_engine::filter::html_decode).unwrap_or_default();
    let categories = categories(&t.caps, g.category.as_deref());
    if title.trim().is_empty() || !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    let release = release(
        t,
        title,
        details,
        g.torrent_id,
        g.flags,
        categories,
        size,
        c.seeders,
        g.files,
        g.snatches,
        published,
        poster,
    );
    Ok(Some((published.0, release, c.peers)))
}

/// A torrent's `time` as Prowlarr reads it: a date and time in UTC whatever Prowlarr's zone
/// (`2026-11-10 12:34:56`, a date alone at midnight, a fraction dropped), one naming its zone in
/// it (observed `time-*`); null, missing or empty is none (shown as of the search). A number, or
/// a text that is no date, fails.
fn utc_time(time: &Newton) -> Result<Option<Timestamp>, String> {
    match time {
        Newton::Null => Ok(None),
        Newton::Text(text) if text.is_empty() => Ok(None),
        Newton::Text(text) => term::date(text, &Clock { now: Timestamp(0), zone: &UTC })
            .map(Some)
            .ok_or_else(|| format!("a torrent's time {text:?} is not a date")),
        other => Err(format!("a torrent's time {} is not a date", other.shown())),
    }
}

#[cfg(test)]
mod tests {
    use dredgr_engine::date::FixedZone;
    use dredgr_engine::search::Unread;

    use super::*;
    use crate::greatposterwall::Kind;

    #[test]
    fn every_row_of_an_unreadable_group_is_counted_unread() {
        let t = GreatPosterWall::new(Kind::DicMusic, "https://dicmusic.com/".into(), |n| {
            if n == "username" { "u" } else { "p-fake" }
        })
        .expect("valid");
        let torrent = r#"{"torrentId":1,"editionId":1,"artists":[],"remastered":false,"remasterYear":"","remasterTitle":"","releaseName":"","media":"CD","encoding":"Lossless","format":"FLAC","hasLog":true,"logScore":100,"hasCue":false,"scene":false,"vanityHouse":false,"fileCount":12,"time":"2026-11-01 00:00:00","size":412345678,"snatches":140,"seeders":25,"leechers":4,"category":"Music","isFreeleech":false,"isNeutralLeech":false,"isFreeload":false,"isPersonalFreeleech":false,"canUseToken":true}"#;
        let group = |torrents: &str, extra: &str| {
            format!(
                r#"{{"groupId":1,"groupName":"Some Album","artist":"Some Artist","cover":"","tags":["rock"],"groupYear":2024,"releaseType":"Album","groupTime":"1731240000","maxSize":1,"torrents":[{torrents}]{extra}}}"#
            )
        };
        let results = [group(&[torrent; 3].join(","), r#","tags":"rock""#), group(torrent, "")].join(",");
        let body = format!(r#"{{"status":"success","response":{{"currentPage":1,"pages":1,"results":[{results}]}}}}"#);
        let resp = Response {
            status: 200,
            headers: vec![("content-type".into(), "application/json".into())],
            body: body.into_bytes(),
        };
        let clock = Clock { now: Timestamp(1_795_000_000), zone: &FixedZone(3600) };
        let read = read(&t, "https://dicmusic.com/ajax.php", &resp, &[], &clock).expect("read");
        assert_eq!((read.releases.len(), read.unread.map(|Unread { rows, .. }| rows)), (1, Some(3)));
    }
}
