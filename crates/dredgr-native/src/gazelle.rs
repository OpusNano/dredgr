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
use dredgr_engine::release::{Release, Releases, tags};
use dredgr_engine::search::{Outcome, Query, Response, SearchError, SearchType};

use crate::greatposterwall::{GreatPosterWall, Kind, TokenUse, refused};
use crate::newton::{Item, ListOf, Newton};
use crate::redacted::{Answer, Flags, GroupInfo, Torrent, counts, dated_group_time, details_at, group_info};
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

/// A search's answer read by the base's parser: Prowlarr's checks, then every row newest first.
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
    let content_type = resp.header("content-type").unwrap_or("");
    if !content_type.contains("application/json") {
        return Err(SearchError::Response(format!(
            "Unexpected response header {content_type} from indexer request, expected application/json"
        )));
    }
    let name = t.spec().name;
    let answer: Item<Answer> = crate::strict::from_slice_newtonsoft(&resp.body, content_type)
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
        b.current_page.clone().text("currentPage").and(b.pages.clone().text("pages")).map_err(|e| not_read(&e))?;
    }
    // Not `success` (as written), or no `response`: no releases (observed `failure`,
    // `status-upper`, `status-missing`, `response-null`, `object`).
    let Some(body) = body.filter(|_| status.as_deref() == Some("success")) else { return Ok(Outcome::default()) };
    let groups = match body.results {
        ListOf::Items(groups) => groups,
        // Observed `results-null`, `results-missing`.
        _ => return Err(not_read("`response.results` is not a list")),
    };
    let mut rows = Rows::default();
    let mut page: Vec<(i64, Release, u64)> = Vec::new();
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
        let torrents = std::mem::take(&mut g.torrents);
        let info = match group_info(false, &g, &torrents) {
            Ok(info) => info,
            Err(why) => {
                // Every row of a group that cannot be read is left out with it.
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
        let poster = poster(&t.base, info.cover.as_deref());
        match torrents {
            ListOf::Items(ts) => {
                for r in ts {
                    if let Some(Some(x)) = rows.count(torrent(t, &info, poster.as_deref(), r, requested, clock.now))? {
                        page.push(x);
                    }
                }
            }
            // No torrents: the group is the one row (observed `rows`).
            _ => {
                if let Some(Some(x)) = rows.count(single(t, &info, poster.as_deref(), requested, clock))? {
                    page.push(x);
                }
            }
        }
    }
    // Newest first, ties in the site's order (a stable sort); every row (observed `paging`).
    page.sort_by_key(|(at, ..)| std::cmp::Reverse(*at));
    let mut releases = Releases::default();
    releases.reserve(page.len(), 256);
    for (_, release, peers) in &page {
        releases.push_with_peers(release, Some(*peers));
    }
    rows.end(releases)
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

/// The categories of a row named `category`: none or one containing "Select Category" is the
/// site's first, another by its name without regard to case (observed `rows`: `music`, `Select
/// Category Please`); an unknown or empty name gives none (the row is dropped, `cat-*`).
fn categories(t: &GreatPosterWall, category: Option<&str>) -> Vec<u32> {
    let mut out = Vec::new();
    match category {
        None => t.caps.map.add_release_categories("1", &mut out, 0),
        Some(c) if c.contains("Select Category") => t.caps.map.add_release_categories("1", &mut out, 0),
        Some(c) => t.caps.map.add_desc_categories(c, &mut out, 0),
    }
    out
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
    let categories = categories(t, category.as_deref());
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
    let categories = categories(t, g.category.as_deref());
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
    use dredgr_engine::login::Session;
    use dredgr_engine::search::{Grabbed, Method, Unread};

    use super::*;
    use crate::greatposterwall::Kind;
    use crate::{Inner, Native, NativeRun, run_blocking};

    const BASE: &str = "https://dicmusic.com/";

    fn dic(extra: &[(&'static str, &'static str)]) -> GreatPosterWall {
        let settings: Vec<(&str, &str)> =
            [("username", "u"), ("password", "p-fake")].into_iter().chain(extra.iter().copied()).collect();
        GreatPosterWall::new(Kind::DicMusic, BASE.into(), |n| {
            settings.iter().rev().find(|(k, _)| *k == n).map_or("", |(_, v)| v)
        })
        .expect("valid")
    }

    fn q(kind: SearchType, text: &str) -> Query {
        Query { kind, q: Some(text.into()), ..Query::default() }
    }

    /// The addresses Prowlarr asked (golden `native/dicmusic.json`, `modes-*`, `cats-*`).
    #[test]
    fn the_requests_are_prowlarrs() {
        let t = dic(&[]);
        let at = |rest: &str| Some(format!("{BASE}ajax.php?action=browse&order_by=time&order_way=desc{rest}"));
        let music =
            |artist: Option<&str>, album: Option<&str>, label: Option<&str>, year: Option<&str>, text: &str| Query {
                artist: artist.map(Into::into),
                album: album.map(Into::into),
                label: label.map(Into::into),
                year: year.map(Into::into),
                ..q(SearchType::Music, text)
            };
        let cases: Vec<(Query, Option<String>)> = vec![
            (q(SearchType::Search, ""), at("")),
            (q(SearchType::Search, "Some.Album.2024"), at("&searchstr=Some+Album+2024")),
            (
                q(SearchType::Search, "Café & co +1 \"quoted\" a’b–c 100% 日本"),
                at("&searchstr=Caf%C3%A9++co+%2B1+quoted+a%27b-c+100%25+%E6%97%A5%E6%9C%AC"),
            ),
            (q(SearchType::Search, "  lead  and   trail  "), at("&searchstr=lead++and+++trail")),
            (music(Some("Some Artist"), None, None, None, ""), at("&artistname=Some+Artist")),
            (music(None, None, Some("Some Label"), None, ""), at("&recordlabel=Some+Label")),
            (
                music(Some("Some & Artist"), Some("Some.Album"), Some("Lab el"), Some("2024"), "Live"),
                at("&searchstr=Live&artistname=Some+%26+Artist&groupname=Some.Album&recordlabel=Lab+el"),
            ),
            (music(Some("VA"), Some("Some Album"), None, None, ""), at("&groupname=Some+Album")),
            (music(None, None, None, Some("2024"), ""), at("")),
            // Modes the caps lack ask as a basic search; an id asks nothing.
            (q(SearchType::Movie, "Some Film"), at("&searchstr=Some+Film")),
            (Query { imdbid: Some("tt0111161".into()), ..q(SearchType::Movie, "") }, None),
            (
                Query { season: Some("1".into()), ep: Some("2".into()), ..q(SearchType::Tv, "Some Show") },
                at("&searchstr=Some+Show+S01E02"),
            ),
            (Query { imdbid: Some("tt0111161".into()), ..q(SearchType::Tv, "") }, None),
            (q(SearchType::Book, "Some Book"), at("&searchstr=Some+Book")),
            (Query { categories: vec![3000], ..q(SearchType::Search, "") }, at("&filter_cat[1]=1")),
            (Query { categories: vec![3010], ..q(SearchType::Music, "Some Album") }, None),
            (Query { categories: vec![4000], ..q(SearchType::Search, "") }, at("&filter_cat[2]=1")),
            (Query { categories: vec![4050], ..q(SearchType::Search, "") }, None),
            (
                Query { categories: vec![3000, 4000], ..q(SearchType::Search, "") },
                at("&filter_cat[1]=1&filter_cat[2]=1"),
            ),
            (Query { categories: vec![100_002], ..q(SearchType::Search, "") }, at("&filter_cat[2]=1")),
            (Query { categories: vec![2000], ..q(SearchType::Search, "") }, None),
            (Query { categories: vec![3000, 5040], ..q(SearchType::Search, "") }, at("&filter_cat[1]=1")),
        ];
        for (query, want) in cases {
            assert_eq!(t.search_url(&query), want, "{query:?}");
        }
    }

    /// Prowlarr's validator (observed `add-*`: credentials or a cookie, no request), the caps,
    /// what is kept out of logs.
    #[test]
    fn settings_are_checked() {
        let made = |s: &[(&str, &str)]| {
            Native::new("dicmusic", BASE, &s.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>())
        };
        for bad in [
            &[][..],
            &[("username", "u")],
            &[("username", "  "), ("password", "  ")],
            &[("cookie", "  ")],
            &[("username", "u"), ("password", "p"), ("freeleechOnly", "true")],
        ] {
            assert!(made(bad).is_err(), "{bad:?}");
        }
        assert!(made(&[]).err().is_some_and(|e| e.starts_with("DICMusic: ")));
        let n =
            made(&[("cookie", " session=c-9 ;  other=x ; "), ("useFreeleechToken", "2")]).expect("a cookie is enough");
        assert_eq!((n.spec().name, n.secrets()), ("DICMusic", vec!["session=c-9; other=x", "c-9", "x"]));
        assert!(made(&[("username", "u"), ("password", "p-fake")]).is_ok() && crate::session_is_cookies("dicmusic"));
        let caps = n.caps();
        assert_eq!(
            (caps.music.params.clone(), caps.movie.params.is_empty(), caps.tv.params.is_empty()),
            (vec!["q", "album", "artist", "label", "year"], true, true)
        );
    }

    fn torrent(id: u32, media: &str, format: &str, encoding: &str, time: &str, extra: &str) -> String {
        format!(
            r#"{{"torrentId":{id},"editionId":1,"artists":[{{"id":"77","name":"Some Artist","aliasid":"77"}}],"remastered":false,"remasterYear":"","remasterTitle":"","releaseName":"","media":"{media}","encoding":"{encoding}","format":"{format}","hasLog":true,"logScore":100,"hasCue":false,"scene":false,"vanityHouse":false,"fileCount":12,"time":"{time}","size":412345678,"snatches":140,"seeders":25,"leechers":4,"category":"Music","isFreeleech":false,"isNeutralLeech":false,"isFreeload":false,"isPersonalFreeleech":false,"canUseToken":true{extra}}}"#
        )
    }

    fn group(id: u32, torrents: &[String], extra: &str) -> String {
        format!(
            r#"{{"groupId":{id},"groupName":"Some Album","artist":"Some Artist","cover":"https://img.test/cover/{id}.jpg","tags":["rock"],"groupYear":2024,"releaseType":"Album","groupTime":"1731240000","maxSize":1073741824,"torrents":[{}]{extra}}}"#,
            torrents.join(",")
        )
    }

    fn single(gid: u32, name: &str, extra: &str) -> String {
        format!(
            r#"{{"groupId":{gid},"groupName":"{name}","torrentId":{},"tags":["software"],"category":"Applications","fileCount":2,"cover":"","groupTime":"1762900000","size":123456000,"snatches":10,"seeders":5,"leechers":1,"isFreeleech":false,"isNeutralLeech":false,"isFreeload":false,"isPersonalFreeleech":false,"canUseToken":true{extra}}}"#,
            gid + 8600
        )
    }

    fn answer(groups: &[String]) -> String {
        format!(r#"{{"status":"success","response":{{"currentPage":1,"pages":1,"results":[{}]}}}}"#, groups.join(","))
    }

    fn json(body: &str) -> Response {
        Response {
            status: 200,
            headers: vec![("content-type".into(), "application/json; charset=utf-8".into())],
            body: body.as_bytes().to_vec(),
        }
    }

    /// The search's clock: now, the local zone +01:00 (Prowlarr's in the recordings).
    const NOW: Timestamp = Timestamp(1_795_000_000);
    const LOCAL: FixedZone = FixedZone(3600);

    fn read_with(t: &GreatPosterWall, body: &str, requested: &[u32]) -> Result<Outcome, SearchError> {
        read(
            t,
            "https://dicmusic.com/ajax.php?action=browse",
            &json(body),
            requested,
            &Clock { now: NOW, zone: &LOCAL },
        )
    }

    fn page_of(t: &GreatPosterWall, body: &str) -> Vec<Release> {
        read_with(t, body, &[]).expect("read").releases.iter().map(|r| r.to_owned()).collect()
    }

    fn page(body: &str) -> Vec<Release> {
        page_of(&dic(&[]), body)
    }

    /// Rows (observed `rows`, the variant groups): titles decoded once as a whole, times,
    /// order, categories, posters, factors, links and tokens; what is left out.
    #[test]
    fn rows_are_read_as_observed() {
        let one = |t: &str, g: &str| {
            page(&answer(&[group(901, &[torrent(9101, "CD", "FLAC", "Lossless", "2026-11-10 12:34:56", t)], g)]))
                .remove(0)
        };
        let r = one(r#","hasCue":true,"scene":1"#, "");
        assert_eq!(r.title, "Some Artist - Some Album (2024) [FLAC Lossless] [CD] [Cue]");
        assert_eq!(
            (r.guid.as_deref(), r.download.as_deref(), r.poster.as_deref()),
            (
                Some("https://dicmusic.com/torrents.php?id=901&torrentid=9101"),
                Some("https://dicmusic.com/torrents.php?action=download&id=9101"),
                Some("https://img.test/cover/901.jpg")
            )
        );
        assert_eq!(
            (r.files, r.grabs, r.seeders, r.size, r.published, r.tags, r.artist.as_deref(), r.album.as_deref(), r.year),
            (Some(12), Some(140), Some(25), Some(412_345_678), Timestamp(1_794_314_096), tags::SCENE, None, None, None)
        );
        for (t, g, want) in [
            (
                r#","format":"A&#39;s &amp;amp; B&nbsp;C &#x41; &unknown;""#,
                "",
                "Some Artist - Some Album (2024) [A's &amp; B\u{a0}C A &unknown; Lossless] [CD]",
            ),
            (
                r#","format":null,"encoding":"  24bit  ","media":"CD &lt;Promo&gt;""#,
                "",
                "Some Artist - Some Album (2024) [   24bit  ] [CD <Promo>]",
            ),
            (
                r#","format":"","encoding":"","media":"""#,
                r#","artist":null,"groupName":"  ","groupYear":2024.0"#,
                " -    (2024.0) [ ] []",
            ),
            (
                "",
                r#","artist":"Simon &amp; Garfunkel","groupYear":null"#,
                "Simon & Garfunkel - Some Album () [FLAC Lossless] [CD]",
            ),
        ] {
            assert_eq!(one(t, g).title, want, "{t} {g}");
        }
        // Times in UTC, a zone named honoured; none, null or empty: now, sorted last.
        for (time, at) in [
            ("2026-11-10T12:34:56", 1_794_314_096),
            ("2026-11-10T12:34:56Z", 1_794_314_096),
            ("2026-11-10 12:34:56 +01:00", 1_794_310_496),
            ("2026-11-10", 1_794_268_800),
            ("2026-11-10 12:34:56.789", 1_794_314_096),
        ] {
            assert_eq!(one(&format!(r#","time":"{time}""#), "").published, Timestamp(at), "{time}");
        }
        for none in [r#","time":null"#, r#","time":"""#] {
            let body = answer(&[group(
                901,
                &[
                    torrent(9101, "CD", "FLAC", "Lossless", "2026-11-10 12:34:56", none),
                    torrent(9102, "WEB", "MP3", "320", "2026-11-01 00:00:00", ""),
                ],
                "",
            )]);
            let rows = page(&body);
            assert_eq!(
                (rows[0].guid.as_deref().map(|g| &g[g.len() - 4..]), rows[1].published),
                (Some("9102"), NOW),
                "{none}"
            );
        }
        // Posters: absolute as given, paths joined to the address; `http` in any case and spaces
        // around dropped (EXPLAINED `dicmusic-cover`).
        let cover = |c: &str| one("", &format!(r#","cover":{c}"#)).poster;
        for (c, want) in [
            ("null", None),
            (r#""""#, None),
            (r#""static/covers/901.jpg""#, Some("https://dicmusic.com/static/covers/901.jpg")),
            (r#""/static/covers/901.jpg""#, Some("https://dicmusic.com/static/covers/901.jpg")),
            ("7", Some("https://dicmusic.com/7")),
            (r#""HTTPS://img.test/c.jpg""#, Some("HTTPS://img.test/c.jpg")),
            (r#"" https://img.test/a b.jpg""#, Some("https://img.test/a b.jpg")),
            (r#""https://img.test/c.php?id=1&s=2""#, Some("https://img.test/c.php?id=1&s=2")),
        ] {
            assert_eq!(cover(c).as_deref(), want, "{c}");
        }
        // Factors: free, neutral and personal free; freeload means nothing here.
        let factors = |t: &str| {
            let r = one(t, "");
            (r.download_volume_factor, r.upload_volume_factor)
        };
        for (t, want) in [
            ("", (1.0, 1.0)),
            (r#","isFreeleech":true"#, (0.0, 1.0)),
            (r#","isNeutralLeech":"true""#, (0.0, 0.0)),
            (r#","isPersonalFreeleech":1"#, (0.0, 1.0)),
            (r#","isFreeload":true"#, (1.0, 1.0)),
            (r#","isFreeleech":null"#, (1.0, 1.0)),
        ] {
            assert_eq!(factors(t), (Some(want.0), Some(want.1)), "{t}");
        }
        // Counts below 0 as 0, the peer sum unwrapped (EXPLAINED `dicmusic-out-of-range`).
        assert_eq!(
            (
                one(r#","seeders":-3"#, "").seeders,
                one(r#","seeders":" 30""#, "").seeders,
                one(r#","size":"-5""#, "").size,
                one(r#","snatches":null"#, "").grabs
            ),
            (Some(0), Some(30), Some(-5), None)
        );
        // Categories by name; none or "Select Category" Music; unknown names left out.
        let cats = |c: &str| {
            page(&answer(&[group(901, &[torrent(9101, "CD", "FLAC", "Lossless", "2026-11-10 12:34:56", c)], "")]))
                .first()
                .map(|r| r.categories.clone())
        };
        for (c, want) in [
            (r#","category":"music""#, Some(vec![3000, 100_001])),
            (r#","category":"Select Category Please""#, Some(vec![3000, 100_001])),
            (r#","category":null"#, Some(vec![3000, 100_001])),
            (r#","category":"Applications""#, Some(vec![4000, 100_002])),
            (r#","category":"Audio""#, None),
            (r#","category":"""#, None),
            (r#","category":1"#, None),
        ] {
            assert_eq!(cats(c), want, "{c}");
        }
        // One-row groups: the name decoded, `groupTime` seconds or a date in the local zone, a
        // relative time from the clock (EXPLAINED `dicmusic-group-time`); a blank name dropped.
        let s = |extra: &str| {
            read_with(&dic(&[]), &answer(&[single(951, "Single &amp; Co", extra)]), &[])
                .map(|o| o.releases.iter().next().map(|r| (r.title().to_string(), r.to_owned().published.0)))
        };
        assert_eq!(s(""), Ok(Some(("Single & Co".to_string(), 1_762_900_000))));
        for (gt, at) in [
            (" 1762900000 ", 1_762_900_000),
            ("-5", -5),
            ("2026-11-10 12:00:00", 1_794_308_400),
            ("2 hours ago", NOW.0 - 7200),
        ] {
            assert_eq!(s(&format!(r#","groupTime":"{gt}""#)).map(|r| r.map(|r| r.1)), Ok(Some(at)), "{gt}");
        }
        for gt in [r#""1762900000.5""#, r#""""#, r#""99999999999999""#, "null"] {
            assert!(matches!(s(&format!(r#","groupTime":{gt}"#)), Err(SearchError::Row(_))), "{gt}");
        }
        assert_eq!(s(r#","groupName":null"#), Ok(None));
        // Order newest first, ties in the site's order; every row, no RSS cut.
        let many: Vec<String> = (0..40)
            .map(|i| {
                group(
                    i,
                    &[
                        torrent(i * 2, "WEB", "FLAC", "Lossless", "2026-11-01 00:00:00", ""),
                        torrent(i * 2 + 1, "WEB", "FLAC", "Lossless", "2026-11-02 00:00:00", ""),
                    ],
                    "",
                )
            })
            .collect();
        let rows = page(&answer(&many));
        assert_eq!(
            (rows.len(), rows[0].guid.as_deref(), rows[40].guid.as_deref()),
            (
                80,
                Some("https://dicmusic.com/torrents.php?id=0&torrentid=1"),
                Some("https://dicmusic.com/torrents.php?id=0&torrentid=0")
            )
        );
        // Rows that cannot be read are left out; all of them fails the search.
        let body = answer(&[group(
            901,
            &[
                torrent(9101, "CD", "FLAC", "Lossless", "yesterday", ""),
                torrent(9102, "WEB", "MP3", "320", "2026-11-01 00:00:00", ""),
            ],
            "",
        )]);
        assert_eq!(
            read_with(&dic(&[]), &body, &[]).expect("read").unread,
            Some(Unread { rows: 1, first: "row 0: a torrent's time \"yesterday\" is not a date".into() })
        );
        for bad in [
            r#","torrentId":4000000000"#,
            r#","time":1762770000"#,
            r#","isFreeleech":"1""#,
            r#","size":5.5"#,
            r#","seeders":null"#,
        ] {
            assert!(
                matches!(
                    read_with(
                        &dic(&[]),
                        &answer(&[group(1, &[torrent(1, "CD", "FLAC", "Lossless", "2026-11-01 00:00:00", bad)], "")]),
                        &[]
                    ),
                    Err(SearchError::Row(_))
                ),
                "{bad}"
            );
        }
        for bad in [r#","groupId":null"#, r#","maxSize":"big""#, r#","tags":"rock""#, r#","torrents":null"#] {
            assert!(
                matches!(
                    read_with(
                        &dic(&[]),
                        &answer(&[group(1, &[torrent(1, "CD", "FLAC", "Lossless", "2026-11-01 00:00:00", "")], bad)]),
                        &[]
                    ),
                    Err(SearchError::Row(_))
                ),
                "{bad}"
            );
        }
    }

    /// Tokens (observed `token-preferred`, `token-required`): `usetoken=1` where one can be spent
    /// and the torrent is not free; with tokens required the rest that is not free left out.
    #[test]
    fn tokens_go_where_they_can_be_spent() {
        let body = answer(&[
            group(
                901,
                &[
                    torrent(1, "CD", "FLAC", "Lossless", "2026-11-10 00:00:06", ""),
                    torrent(2, "CD", "FLAC", "Lossless", "2026-11-10 00:00:05", r#","isFreeleech":true"#),
                    torrent(3, "CD", "FLAC", "Lossless", "2026-11-10 00:00:04", r#","canUseToken":false"#),
                    torrent(
                        4,
                        "CD",
                        "FLAC",
                        "Lossless",
                        "2026-11-10 00:00:03",
                        r#","canUseToken":false,"isNeutralLeech":true"#,
                    ),
                    torrent(
                        5,
                        "CD",
                        "FLAC",
                        "Lossless",
                        "2026-11-10 00:00:02",
                        r#","canUseToken":false,"isFreeload":true"#,
                    ),
                ],
                "",
            ),
            single(951, "Single", r#","canUseToken":false"#),
        ]);
        let links = |tokens: &'static str| {
            page_of(&dic(&[("useFreeleechToken", tokens)]), &body)
                .iter()
                .map(|r| {
                    r.download
                        .clone()
                        .unwrap_or_default()
                        .trim_start_matches("https://dicmusic.com/torrents.php?action=download&")
                        .to_string()
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(links("0"), ["id=1", "id=2", "id=3", "id=4", "id=5", "id=9551"]);
        assert_eq!(links("1"), ["id=1&usetoken=1", "id=2", "id=3", "id=4", "id=5", "id=9551"]);
        assert_eq!(links("2"), ["id=1&usetoken=1", "id=2", "id=4"]);
    }

    fn logged_in(cookie: &str) -> Response {
        Response {
            status: 302,
            headers: vec![("location".into(), "index.php".into()), ("set-cookie".into(), format!("{cookie}; path=/"))],
            body: Vec::new(),
        }
    }

    /// GreatPosterWall's runs with the base's rules (observed `login`, `cookie*`, `c-403`): a
    /// login first without a session, again once when turned away; a cookie setting sent as
    /// given and never logged in; a failure the parser sees ends the session.
    #[test]
    fn searches_log_in_or_send_the_cookie() {
        let ok = json(&answer(&[group(1, &[torrent(1, "CD", "FLAC", "Lossless", "2026-11-10 12:34:56", "")], "")]));
        let bad = json(r#"{"status":"failure","error":"bad credentials"}"#);
        let search = |t: &GreatPosterWall, session: Session, answers: Vec<Response>| {
            let mut session = session;
            let mut sent = Vec::new();
            let mut left = answers.into_iter();
            let query = q(SearchType::Search, "x");
            let out = run_blocking(
                NativeRun(Inner::GreatPosterWall(t.search(&mut session, &query, Clock { now: NOW, zone: &LOCAL }))),
                |req| {
                    sent.push((
                        req.method,
                        req.headers.iter().find(|(k, _)| k == "Cookie").map(|(_, v)| v.clone()).unwrap_or_default(),
                    ));
                    left.next().expect("an answer for every request")
                },
            );
            (sent, out.map(|o| o.releases.len()), session.is_empty())
        };
        let t = dic(&[]);
        let held = || Session::from_cookies(vec![("session".into(), "s-1".into())]);
        assert_eq!(
            search(&t, Session::new(), vec![logged_in("session=s-1"), ok.clone()]),
            (vec![(Method::Post, String::new()), (Method::Get, "session=s-1".into())], Ok(1), false)
        );
        assert_eq!(search(&t, held(), vec![bad.clone(), logged_in("session=s-2"), ok.clone()]).1, Ok(1));
        let status = |s: u16| Response { status: s, headers: Vec::new(), body: b"<html>x</html>".to_vec() };
        assert_eq!(
            search(&t, held(), vec![status(403)]),
            (vec![(Method::Get, "session=s-1".into())], Err(SearchError::Status(403)), true)
        );
        let c = dic(&[("username", ""), ("password", ""), ("cookie", "session=c-9; other=x")]);
        assert_eq!(
            search(&c, Session::new(), vec![bad.clone()]),
            (vec![(Method::Get, "session=c-9; other=x".into())], Ok(0), true)
        );
        assert_eq!(
            search(&dic(&[("cookie", "session=c-9")]), Session::new(), vec![ok.clone()]).0,
            [(Method::Get, "session=c-9".to_string())]
        );
    }

    /// Grabs (observed `token-*`): tokens "preferred" asked again without `usetoken` on a page
    /// saying none can be spent (EXPLAINED `dicmusic-token-retry`), "required" or another page
    /// not.
    #[test]
    fn grabs_retry_without_a_token() {
        let link = "https://dicmusic.com/torrents.php?action=download&id=9101&usetoken=1";
        let file = Response {
            status: 200,
            headers: vec![("content-type".into(), "application/x-bittorrent".into())],
            body: b"d4:infoe".to_vec(),
        };
        let page = |text: &str| Response {
            status: 200,
            headers: vec![("content-type".into(), "text/html".into())],
            body: format!("<html><body>{text}</body></html>").into_bytes(),
        };
        let grab = |t: &GreatPosterWall, answers: Vec<Response>| {
            let mut session = Session::from_cookies(vec![("session".into(), "s-1".into())]);
            let mut sent = Vec::new();
            let mut left = answers.into_iter();
            let out = run_blocking(NativeRun(Inner::GreatPosterWallGrab(t.grab(&mut session, link))), |req| {
                sent.push(req.url.clone());
                left.next().expect("an answer for every request")
            });
            (sent, out.map(|o| matches!(o.grabbed, Some(Grabbed::File(_)))))
        };
        for refusal in [
            "You do not have any freeleech tokens left.",
            "You do not have enough freeleech tokens to download this torrent.",
            "This torrent is too large. Please use the regular DL link.",
            "You cannot use tokens here (leeching disabled).",
        ] {
            assert_eq!(
                grab(&dic(&[("useFreeleechToken", "1")]), vec![page(refusal), file.clone()]),
                (
                    vec![link.to_string(), "https://dicmusic.com/torrents.php?action=download&id=9101".to_string()],
                    Ok(true)
                ),
                "{refusal}"
            );
            assert_eq!(grab(&dic(&[("useFreeleechToken", "2")]), vec![page(refusal)]).0.len(), 1, "{refusal}");
        }
        assert_eq!(grab(&dic(&[("useFreeleechToken", "1")]), vec![page("Your request is broken.")]).0.len(), 1);
    }
}
