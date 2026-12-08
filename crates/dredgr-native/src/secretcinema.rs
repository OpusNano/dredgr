//! Secret Cinema, the first tracker on the Gazelle base itself, whose protocol Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/SecretCinema.cs` and `Gazelle/*.cs` speak (read as data, the
//! custom-code rule); no API documentation could be read without an account. Checked against
//! Prowlarr in the mock: goldens `native/secretcinema.json` and `secretcinema-clock.json` (`cargo
//! xt compare native secretcinema`), replayed by `compare_native::replay`.
//!
//! It logs in and asks as GreatPosterWall does and runs on its runs ([`GreatPosterWall`] of
//! [`Kind::SecretCinema`]): the login by form (no cookie setting), a search turned away
//! (a redirect, `"bad credentials"`, a group named `wrong-creds`) logging in and asking once
//! more, files with the session's cookies. What is its own is here:
//!
//! - Search: the Gazelle base's address ([`crate::gazelle`]: `searchstr`, `filter_cat[n]`, a
//!   movie's `cataloguenumber`, a music search's `artistname`, `groupname`, `recordlabel`), as is
//!   what ends the session.
//! - Answer: Gazelle's (`GazelleApi.cs`, Redacted's readers, [`crate::redacted`]). A status other
//!   than 200 or a type other than JSON fails; a `status` other than `success` or no `response`
//!   is no releases; no `results` fails. Each torrent of a group is a row, a group without
//!   `torrents` is one; every row, newest first, no RSS cut (`limit` not applied, as Prowlarr).
//! - Rows: a torrent's time read in UTC+2 (EXPLAINED `secretcinema-time-zone`: a zone it names
//!   honoured); a one-row group's `groupTime` as seconds (`CoerceLong`'s digits, EXPLAINED
//!   `secretcinema-group-time`: a fraction dropped). Categories by name; none or one containing
//!   "Select Category" Movies. A movie's title its release name when that holds a year, else
//!   built from the group, `BDMV` and `SD` replaced in the media and edition only (EXPLAINED
//!   `secretcinema-title-name`: Prowlarr also in the film's name); a music row's
//!   `Artist - Album (Year) [Format Encoding] [Media]`; ` [Cue]` after either.
//! - Links: `torrents.php?action=download&id=<id>`, with `&useToken=1` on every one when tokens
//!   are preferred or required (Prowlarr's); with tokens "preferred" a page saying none can be
//!   spent asks again without it (EXPLAINED `secretcinema-token-retry`).

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::date::{Clock, FixedZone, Timestamp};
use dredgr_engine::definition::Privacy;
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::regex::{Regex, Replacement};
use dredgr_engine::release::{Release, Releases, tags};
use dredgr_engine::search::{Outcome, Response, SearchError};

use crate::greatposterwall::{GreatPosterWall, TOKENS, TokenUse, refused};
use crate::newton::{Item, ListOf, Newton};
use crate::redacted::{Answer, GroupInfo, Torrent, counts, details_at, group_info, in_years};
use crate::{Rows, Setting, SettingKind, Spec, term};

const SETTINGS: &[Setting] = &[
    Setting {
        name: "username",
        label: "Username",
        kind: SettingKind::Text,
        help: "Site Username",
        required: true,
        default: "",
    },
    Setting {
        name: "password",
        label: "Password",
        kind: SettingKind::Password,
        help: "Site Password",
        required: true,
        default: "",
    },
    Setting {
        name: "useFreeleechToken",
        label: "Use Freeleech Tokens",
        kind: SettingKind::Select(TOKENS),
        help: "When to use freeleech tokens",
        required: false,
        default: "0",
    },
];

pub const SPEC: Spec = Spec {
    id: "secretcinema",
    name: "Secret Cinema",
    implementation: "SecretCinema",
    description: "Secret Cinema is a Private ratioless site for rare MOVIES.",
    language: "en-US",
    links: &["https://secret-cinema.pw/"],
    legacy: &[],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-login-first",
        "native-5xx-asked-again",
        "native-force-save",
        "native-add-empty",
        "rows-left-out",
        "secretcinema-out-of-range",
        "secretcinema-time-zone",
        "secretcinema-group-time",
        "secretcinema-title-name",
        "secretcinema-token-retry",
    ],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// What the caps offer (the site takes no page size).
const PAGE: u32 = 100;

/// The zone Prowlarr reads the site's times in (it adds two hours, all year).
const SITE_ZONE: FixedZone = FixedZone(2 * 3600);

/// The site's categories: its id, the standard category, its name.
const CATEGORIES: &[(&str, u32, &str)] = &[("1", 2000, "Movies"), ("2", 3000, "Music")];

pub(crate) fn caps() -> Caps {
    let mappings = CATEGORIES
        .iter()
        .map(|&(tracker, standard, desc)| Mapping {
            tracker: tracker.into(),
            standard,
            custom: Some(custom_id(tracker)),
            desc: Some(desc.into()),
            default: false,
        })
        .collect();
    Caps {
        limits: Some((PAGE, PAGE)),
        search: Mode { params: vec!["q"] },
        movie: Mode { params: vec!["q", "imdbid"] },
        music: Mode { params: vec!["q", "artist", "album", "label", "year"] },
        map: CategoryMap { mappings },
        ..Caps::default()
    }
}

/// A search's answer read: Prowlarr's checks, then every row newest first.
pub(crate) fn read(t: &GreatPosterWall, url: &str, resp: &Response, requested: &[u32]) -> Result<Outcome, SearchError> {
    if resp.status != 200 {
        return Err(refused(url, resp));
    }
    let content_type = resp.header("content-type").unwrap_or("");
    if !content_type.contains("application/json") {
        return Err(SearchError::Response(format!(
            "Unexpected response header {content_type} from indexer request, expected application/json"
        )));
    }
    let answer: Item<Answer> = crate::strict::from_slice_newtonsoft(&resp.body, content_type)
        .map_err(|e| SearchError::Response(format!("Secret Cinema's answer is not JSON as expected: {e}")))?;
    let not_read = |why: &str| SearchError::Response(format!("Secret Cinema's answer cannot be read: {why}"));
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
                    if let Some(Some(x)) = rows.count(torrent(t, &info, r, requested))? {
                        page.push(x);
                    }
                }
            }
            // No torrents: the group is the one row (observed `rows`, `torrents-null`).
            _ => {
                if let Some(Some(x)) = rows.count(single(t, &info, requested))? {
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

/// The categories of a row named `category`: none or one containing "Select Category" is
/// Movies, another by its name without regard to case (observed `rows`: `movies`, `Select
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

/// The file's link: `useToken=1` whenever tokens are used, free or not (Prowlarr's; the site's
/// answer to a token it cannot spend is the grab's, `secretcinema-token-retry`).
fn download(t: &GreatPosterWall, id: i32) -> String {
    let mut url = format!("{}torrents.php?action=download&id={id}", t.base);
    if t.tokens != TokenUse::Never {
        url.push_str("&useToken=1");
    }
    url
}

/// A row's release with what both kinds share; counts below 0 as 0 (EXPLAINED
/// `secretcinema-out-of-range`: Prowlarr writes them as given).
#[allow(clippy::too_many_arguments, reason = "the fields both kinds of row share, each read apart")]
fn release(
    t: &GreatPosterWall,
    title: String,
    details: String,
    id: i32,
    flags: crate::redacted::Flags,
    categories: Vec<u32>,
    size: i64,
    seeders: i32,
    files: i32,
    snatches: Option<i32>,
    published: Timestamp,
) -> Release {
    let free = flags.free || flags.neutral || flags.personal;
    Release {
        title,
        guid: Some(details.clone()),
        details: Some(details),
        download: Some(download(t, id)),
        categories,
        size: Some(size),
        files: Some(u64::try_from(files).unwrap_or(0)),
        grabs: snatches.map(|g| u64::try_from(g).unwrap_or(0)),
        seeders: Some(u64::try_from(seeders).unwrap_or(0)),
        published,
        download_volume_factor: Some(if free { 0.0 } else { 1.0 }),
        upload_volume_factor: Some(if flags.neutral { 0.0 } else { 1.0 }),
        ..Release::default()
    }
}

/// A group's torrent: its date key, release and peers; none when dropped (no known category, a
/// blank title, the requested categories). One Prowlarr cannot convert ([`SearchError::Row`]) is
/// left out, the others kept (Prowlarr fails the search on it).
fn torrent(
    t: &GreatPosterWall,
    g: &GroupInfo,
    r: Item<Torrent>,
    requested: &[u32],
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
    let remaster_title = r.remaster_title.text("remasterTitle").map_err(row)?;
    let release_name = r.release_name.text("releaseName").map_err(row)?;
    let media = r.media.text("media").map_err(row)?;
    let encoding = r.encoding.text("encoding").map_err(row)?;
    let format = r.format.text("format").map_err(row)?;
    r.has_log.boolean("hasLog").map_err(row)?;
    r.log_score.int32("logScore").map_err(row)?;
    let has_cue = r.has_cue.boolean("hasCue").map_err(row)?;
    let scene = r.scene.boolean("scene").map_err(row)?;
    let files = r.files.int32("fileCount").map_err(row)?;
    let time = site_time(&r.time).map_err(row)?;
    let size = r.size.text("size").map_err(row)?;
    let snatches = r.snatches.int32_or_none("snatches").map_err(row)?;
    let seeders = r.seeders.text("seeders").map_err(row)?;
    let leechers = r.leechers.text("leechers").map_err(row)?;
    let category = r.category.text("category").map_err(row)?;
    let flags = crate::redacted::Flags::read(false, r.free, r.neutral, r.freeload, r.personal, r.token).map_err(row)?;
    let details = details_at(&t.base, g.id.as_deref(), id)?;
    let size = Newton::from(size).parsed_int64("size").map_err(row)?;
    let c = counts(Newton::from(seeders), Newton::from(leechers))?;
    let categories = categories(t, category.as_deref());
    let decode = |s: &Option<String>| s.as_deref().map(dredgr_engine::filter::html_decode);
    let o = |s: Option<&str>| s.unwrap_or_default().to_string();
    let name = decode(&g.name);
    let movie = categories.iter().any(|&c| (2000..3000).contains(&c));
    let mut title = if movie {
        movie_title(
            release_name.as_deref(),
            name.as_deref(),
            g.year.as_deref(),
            media.as_deref(),
            remaster_title.as_deref(),
        )
    } else {
        // Format and encoding as the site wrote them (observed `rows`, `m-encoding-entity`).
        format!(
            "{} - {} ({}) [{} {}] [{}]",
            o(decode(&g.artist).as_deref()),
            o(name.as_deref()),
            o(g.year.as_deref()),
            o(format.as_deref()),
            o(encoding.as_deref()),
            o(media.as_deref())
        )
    };
    if has_cue {
        title.push_str(" [Cue]");
    }
    if title.trim().is_empty() || !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    let mut release = release(t, title, details, id, flags, categories, size, c.seeders, files, snatches, time);
    if !movie {
        release.artist = decode(&g.artist);
        release.album = name;
    }
    release.tags = if scene { tags::SCENE } else { 0 };
    Ok(Some((time.0, release, c.peers)))
}

/// A movie's title: its release name, decoded and trimmed, when that holds a year 1900 to 2099
/// standing apart (Prowlarr's pattern, on the name as the site wrote it; observed `rel-*`);
/// else `Name (Year) Media`, trimmed, and ` / Edition` when there is one, `BDMV` and `SD` (as
/// words, in any case) made `COMPLETE BLURAY` and `DVDRip` in the media and edition. Prowlarr
/// replaces them in the whole title, the film's name too (EXPLAINED `secretcinema-title-name`).
fn movie_title(
    release_name: Option<&str>,
    name: Option<&str>,
    year: Option<&str>,
    media: Option<&str>,
    edition: Option<&str>,
) -> String {
    static YEAR: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let year_pattern = YEAR
        .get_or_init(|| Regex::new(r"(\b|[-._ ])((?:19|20)\d{2})(\b|[-._ ])").expect("the year's pattern compiles"));
    if let Some(r) = release_name.filter(|r| !r.trim().is_empty() && year_pattern.is_match(r).unwrap_or(false)) {
        return dredgr_engine::filter::html_decode(r).trim().to_string();
    }
    let mut title = format!(
        "{} ({}) {}",
        name.unwrap_or_default(),
        year.unwrap_or_default(),
        standard_media(media.unwrap_or_default())
    )
    .trim()
    .to_string();
    if let Some(edition) = edition.filter(|e| !e.trim().is_empty()) {
        title.push_str(" / ");
        title.push_str(&standard_media(dredgr_engine::filter::html_decode(edition).trim()));
    }
    title
}

/// `BDMV` and `SD`, as words in any case, as the apps' parsers name them (Prowlarr's: observed
/// `media-*`, `remaster`; `SDR` kept).
fn standard_media(text: &str) -> String {
    static WORDS: std::sync::OnceLock<[(Regex, Replacement); 2]> = std::sync::OnceLock::new();
    let words = WORDS.get_or_init(|| {
        let rule = |pattern: &str, to: &str| {
            let r = Regex::new(pattern).expect("the media pattern compiles");
            let to = Replacement::new(to, &r);
            (r, to)
        };
        [rule(r"(?i)\bBDMV\b", "COMPLETE BLURAY"), rule(r"(?i)\bSD\b", "DVDRip")]
    });
    let mut out = text.to_string();
    for (r, to) in words {
        if let Ok(replaced) = r.replace_all(&out, to) {
            out = replaced.into_owned();
        }
    }
    out
}

/// The one row of a group without torrents (its torrent's fields on the group), titled by the
/// group's name.
fn single(t: &GreatPosterWall, g: &GroupInfo, requested: &[u32]) -> Result<Option<(i64, Release, u64)>, SearchError> {
    let row = SearchError::Row;
    let details = details_at(&t.base, g.id.as_deref(), g.torrent_id)?;
    let size = Newton::from(g.size.clone()).parsed_int64("size").map_err(row)?;
    let c = counts(Newton::from(g.seeders.clone()), Newton::from(g.leechers.clone()))?;
    let published = group_time(g.time.as_deref()).map_err(row)?;
    let title = g.name.as_deref().map(dredgr_engine::filter::html_decode).unwrap_or_default();
    let categories = categories(t, g.category.as_deref());
    if title.trim().is_empty() || !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    let release =
        release(t, title, details, g.torrent_id, g.flags, categories, size, c.seeders, g.files, g.snatches, published);
    Ok(Some((published.0, release, c.peers)))
}

/// A torrent's `time` as Prowlarr reads it: a date and time without a zone in UTC+2 (`2026-11-10
/// 12:34:56`, a date alone at midnight, a fraction dropped; observed `rows`, `time-*`). One
/// naming its zone (`Z`, `+01:00`) is read in it, where Prowlarr ignores a `Z` and takes an
/// offset's converted time as UTC+2 again (EXPLAINED `secretcinema-time-zone`). Null, missing
/// (Prowlarr's year 1, which it cannot move by two hours), a number or a text that is no date
/// fails.
fn site_time(time: &Newton) -> Result<Timestamp, String> {
    match time {
        Newton::Text(text) => term::date(text, &Clock { now: Timestamp(0), zone: &SITE_ZONE })
            .ok_or_else(|| format!("a torrent's time {text:?} is not a date")),
        other => Err(format!("a torrent's time {} is not a date", other.shown())),
    }
}

/// A one-row group's `groupTime`, seconds since 1970 as Prowlarr's `CoerceLong` reads them: the
/// digits of the text (`-5` is 5, observed `s-gt-neg`; none, 0: `s-gt-text`), within years 1 to
/// 9999 (`s-gt-big` and a date's digits fail, `s-gt-date`); null fails (`s-gt-null`). A fraction
/// is dropped (EXPLAINED `secretcinema-group-time`: Prowlarr joins its digits, `1762900000.5`
/// the year 2528).
fn group_time(time: Option<&str>) -> Result<Timestamp, String> {
    let text = time.ok_or_else(|| "a group without its time".to_string())?;
    let bad = || format!("a group's time {text:?} is not a time");
    let seconds = match dredgr_engine::release::parse_decimal(text).map_err(|_| bad())? {
        None => 0,
        Some(v) if v.trunc().abs() < 9.2e18 => v.trunc() as i64,
        Some(_) => return Err(bad()),
    };
    in_years(seconds).ok_or_else(bad)
}

#[cfg(test)]
mod tests {
    use dredgr_engine::login::Session;
    use dredgr_engine::search::{Grabbed, Method, Query, SearchType, Unread};

    use super::*;
    use crate::gazelle::ends_session;
    use crate::greatposterwall::Kind;
    use crate::{Inner, Native, NativeRun, run_blocking};

    const BASE: &str = "https://secret-cinema.pw/";

    fn sc(extra: &[(&'static str, &'static str)]) -> GreatPosterWall {
        let settings: Vec<(&str, &str)> =
            [("username", "u"), ("password", "p-fake")].into_iter().chain(extra.iter().copied()).collect();
        GreatPosterWall::new(Kind::SecretCinema, BASE.into(), |n| {
            settings.iter().rev().find(|(k, _)| *k == n).map_or("", |(_, v)| v)
        })
        .expect("valid")
    }

    fn q(kind: SearchType, text: &str) -> Query {
        Query { kind, q: Some(text.into()), ..Query::default() }
    }

    /// The addresses Prowlarr asked (golden `native/secretcinema.json`, `modes-*`, `cats-*`,
    /// `paging`, `filter`).
    #[test]
    fn the_requests_are_prowlarrs() {
        let t = sc(&[]);
        let at = |rest: &str| Some(format!("{BASE}ajax.php?action=browse&order_by=time&order_way=desc{rest}"));
        let music =
            |artist: Option<&str>, album: Option<&str>, label: Option<&str>, year: Option<&str>, text: &str| Query {
                artist: artist.map(Into::into),
                album: album.map(Into::into),
                label: label.map(Into::into),
                year: year.map(Into::into),
                ..q(SearchType::Music, text)
            };
        let tv = |text: &str, season: Option<&str>, ep: Option<&str>| Query {
            season: season.map(Into::into),
            ep: ep.map(Into::into),
            ..q(SearchType::Tv, text)
        };
        let cases: Vec<(Query, Option<String>)> = vec![
            (q(SearchType::Search, ""), at("")),
            (q(SearchType::Search, "Some.Film.2024"), at("&searchstr=Some+Film+2024")),
            (
                q(SearchType::Search, "Café & co +1 \"quoted\" a’b–c 100% 日本"),
                at("&searchstr=Caf%C3%A9++co+%2B1+quoted+a%27b-c+100%25+%E6%97%A5%E6%9C%AC"),
            ),
            (q(SearchType::Search, "  lead  and   trail  "), at("&searchstr=lead++and+++trail")),
            (q(SearchType::Movie, "Some.Film: 2024!"), at("&searchstr=Some+Film+2024")),
            (Query { imdbid: Some("tt0111161".into()), ..q(SearchType::Movie, "") }, at("&cataloguenumber=tt0111161")),
            (
                Query { imdbid: Some("111161".into()), ..q(SearchType::Movie, "Some Film") },
                at("&searchstr=Some+Film&cataloguenumber=tt0111161"),
            ),
            (Query { tmdbid: Some("278".into()), ..q(SearchType::Movie, "") }, None),
            (Query { year: Some("2024".into()), ..q(SearchType::Movie, "Some Film") }, None),
            (music(None, None, Some("Some Label"), None, ""), at("&recordlabel=Some+Label")),
            (
                music(Some("Some & Artist"), Some("Some.Album"), Some("Lab el"), Some("2024"), "Live"),
                at("&searchstr=Live&artistname=Some+%26+Artist&groupname=Some.Album&recordlabel=Lab+el"),
            ),
            (music(Some("VA"), Some("Some Album"), None, None, ""), at("&groupname=Some+Album")),
            (music(Some("  "), None, None, Some("2024"), ""), at("")),
            (tv("Some Show", Some("1"), Some("2")), at("&searchstr=Some+Show+S01E02")),
            (Query { imdbid: Some("tt0111161".into()), ..tv("", None, None) }, None),
            (q(SearchType::Book, "Some Book"), at("&searchstr=Some+Book")),
            (Query { categories: vec![2000], ..q(SearchType::Search, "") }, at("&filter_cat[1]=1")),
            (Query { categories: vec![100_001], ..q(SearchType::Search, "") }, at("&filter_cat[1]=1")),
            (
                Query { categories: vec![2000, 3000], ..q(SearchType::Search, "") },
                at("&filter_cat[1]=1&filter_cat[2]=1"),
            ),
            (Query { categories: vec![3000, 5040], ..q(SearchType::Search, "") }, at("&filter_cat[2]=1")),
            (
                Query { categories: vec![2000], imdbid: Some("tt0111161".into()), ..q(SearchType::Movie, "x") },
                at("&searchstr=x&filter_cat[1]=1&cataloguenumber=tt0111161"),
            ),
            (Query { categories: vec![2040], ..q(SearchType::Movie, "Some Film") }, None),
            (Query { categories: vec![3010], ..q(SearchType::Music, "Some Album") }, None),
            (Query { categories: vec![5000], ..q(SearchType::Search, "") }, None),
        ];
        for (query, want) in cases {
            assert_eq!(t.search_url(&query), want, "{query:?}");
        }
    }

    /// Prowlarr's validator (observed `add-*`: both credentials required, no request), the
    /// caps, what is kept out of logs.
    #[test]
    fn settings_are_checked() {
        let made = |s: &[(&str, &str)]| {
            Native::new(
                "secretcinema",
                BASE,
                &s.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>(),
            )
        };
        for bad in [
            &[][..],
            &[("username", "u")],
            &[("username", "  "), ("password", "  ")],
            &[("username", "u"), ("password", "p"), ("cookie", "a=b")],
        ] {
            assert!(made(bad).is_err(), "{bad:?}");
        }
        let n = made(&[("username", "u"), ("password", "p-fake"), ("useFreeleechToken", "2")]).expect("valid");
        assert_eq!((n.spec().name, n.secrets()), ("Secret Cinema", vec!["u", "p-fake"]));
        assert!(crate::session_is_cookies("secretcinema"));
        let caps = n.caps();
        assert_eq!(
            (caps.movie.params.clone(), caps.music.params.clone(), caps.tv.params.is_empty()),
            (vec!["q", "imdbid"], vec!["q", "artist", "album", "label", "year"], true)
        );
    }

    fn torrent(id: u32, release: &str, media: &str, time: &str, extra: &str) -> String {
        format!(
            r#"{{"torrentId":{id},"editionId":1,"artists":[{{"id":"77","name":"Some Director","aliasid":"77"}}],"remastered":false,"remasterYear":"","remasterTitle":"","releaseName":"{release}","media":"{media}","encoding":"MKV","format":"x264","hasLog":false,"logScore":0,"hasCue":false,"scene":false,"vanityHouse":false,"fileCount":3,"time":"{time}","size":4294967296,"snatches":140,"seeders":25,"leechers":4,"isFreeleech":false,"isNeutralLeech":false,"isFreeload":false,"isPersonalFreeleech":false,"canUseToken":true{extra}}}"#
        )
    }

    fn group(id: u32, name: &str, torrents: &[String], extra: &str) -> String {
        format!(
            r#"{{"groupId":{id},"groupName":"{name}","artist":"Some &amp; Director","cover":"https://img.test/{id}.jpg","tags":["drama"],"groupYear":2024,"releaseType":"Feature Film","groupTime":"1731240000","maxSize":8589934592,"torrents":[{}]{extra}}}"#,
            torrents.join(",")
        )
    }

    fn single(id: u32, name: &str, extra: &str) -> String {
        format!(
            r#"{{"groupId":{id},"groupName":"{name}","torrentId":{},"tags":["drama"],"category":"Movies","fileCount":2,"groupTime":"1762900000","size":123456000,"snatches":10,"seeders":5,"leechers":1,"isFreeleech":false,"isNeutralLeech":false,"isFreeload":false,"isPersonalFreeleech":false,"canUseToken":true{extra}}}"#,
            id + 8600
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

    fn read_with(t: &GreatPosterWall, body: &str, requested: &[u32]) -> Result<Outcome, SearchError> {
        read(t, "https://secret-cinema.pw/ajax.php?action=browse", &json(body), requested)
    }

    fn page(body: &str) -> Vec<Release> {
        read_with(&sc(&[]), body, &[]).expect("read").releases.iter().map(|r| r.to_owned()).collect()
    }

    /// Titles (observed `rows`, `rel-*`, `media-*`, `remaster*`, `m-*`, `name-*`, `year-*`).
    #[test]
    fn titles_are_built_as_observed() {
        let movie = |rel: Option<&str>, media: &str, edition: Option<&str>| {
            movie_title(rel, Some("Some Film"), Some("2024"), Some(media), edition)
        };
        for (rel, want) in [
            ("Some.Film.2024.1080p.BluRay.x264-GRP", "Some.Film.2024.1080p.BluRay.x264-GRP"),
            ("  Spaced &amp; Film.2024.720p  ", "Spaced & Film.2024.720p"),
            ("1999", "1999"),
            ("Film_2024_1080p", "Film_2024_1080p"),
            ("Film 2024", "Film 2024"),
            ("Film&#46;2024&#46;x", "Film.2024.x"),
            ("Some Film (2024) [1080p]", "Some Film (2024) [1080p]"),
            ("A&#39;s &amp;amp; B&nbsp;C 2024 &#x41; &unknown;", "A's &amp; B\u{a0}C 2024 A &unknown;"),
            ("Film 2100 1080p", "Some Film (2024) Blu-ray"),
            ("Film 1899 1080p", "Some Film (2024) Blu-ray"),
            ("Film 20245", "Some Film (2024) Blu-ray"),
            ("Film2024.1080p", "Some Film (2024) Blu-ray"),
            ("   ", "Some Film (2024) Blu-ray"),
        ] {
            assert_eq!(movie(Some(rel), "Blu-ray", None), want, "{rel}");
        }
        assert_eq!(movie(None, "Blu-ray", Some(" Criterion &amp; Co ")), "Some Film (2024) Blu-ray / Criterion & Co");
        for (media, edition, want) in [
            ("BDMV", None, "Some Film (2024) COMPLETE BLURAY"),
            ("bdmv", Some("SD Edition"), "Some Film (2024) COMPLETE BLURAY / DVDRip Edition"),
            ("sd", None, "Some Film (2024) DVDRip"),
            ("BDMV-Remux", None, "Some Film (2024) COMPLETE BLURAY-Remux"),
            ("SDR", None, "Some Film (2024) SDR"),
            ("  WEB  ", None, "Some Film (2024)   WEB"),
            ("", None, "Some Film (2024)"),
            ("Blu-ray", Some("  Extended &amp; SD Cut "), "Some Film (2024) Blu-ray / Extended & DVDRip Cut"),
            ("Blu-ray", Some("   "), "Some Film (2024) Blu-ray"),
        ] {
            assert_eq!(movie(None, media, edition), want, "{media} {edition:?}");
        }
        // The film's name kept (EXPLAINED `secretcinema-title-name`); no name or year left blank.
        assert_eq!(
            movie_title(None, Some("SD Gundam & bdmv Story"), Some("2023"), Some("bdmv"), Some("SD Edition")),
            "SD Gundam & bdmv Story (2023) COMPLETE BLURAY / DVDRip Edition"
        );
        assert_eq!(movie_title(None, None, Some("2024"), Some("WEB"), None), "(2024) WEB");
        assert_eq!(movie_title(None, Some("Some Film"), None, Some("WEB"), None), "Some Film () WEB");
        let rows = page(&answer(&[group(
            901,
            "Caf&eacute; &lt;Live&gt;",
            &[
                torrent(1, "Some.Film.2024.x", "Blu-ray", "2026-11-10 12:34:56", r#","hasCue":1"#),
                torrent(
                    2,
                    "Some.Album.2022.WEB",
                    "Vinyl",
                    "2026-11-10 12:34:55",
                    r#","category":"Music","format":"FLAC &amp; x","encoding":null,"hasCue":true"#,
                ),
                torrent(3, "", "SD", "2026-11-10 12:34:54", r#","category":"movies""#),
            ],
            r#","groupYear":"2024.0""#,
        )]));
        let titles: Vec<&str> = rows.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Some.Film.2024.x [Cue]",
                "Some & Director - Café <Live> (2024.0) [FLAC &amp; x ] [Vinyl] [Cue]",
                "Café <Live> (2024.0) DVDRip"
            ]
        );
        assert_eq!(
            (rows[1].artist.as_deref(), rows[1].album.as_deref(), rows[1].year, rows[0].artist.as_deref()),
            (Some("Some & Director"), Some("Café <Live>"), None, None)
        );
        assert_eq!(
            (rows[0].categories.as_slice(), rows[1].categories.as_slice()),
            (&[2000, 100_001][..], &[3000, 100_002][..])
        );
    }

    /// Rows (observed `rows`, `paging`, the variant groups): Newtonsoft's conversions, the
    /// factors, links, times, order; nothing cut; what is left out.
    #[test]
    fn rows_are_read_as_observed() {
        let one = |extra: &str| {
            page(&answer(&[group(
                901,
                "Some Film",
                &[torrent(9101, "Some.Film.2024.1080p-GRP", "Blu-ray", "2026-11-10 12:34:56", extra)],
                "",
            )]))
            .remove(0)
        };
        let r = one("");
        assert_eq!(
            (r.guid.as_deref(), r.download.as_deref()),
            (
                Some("https://secret-cinema.pw/torrents.php?id=901&torrentid=9101"),
                Some("https://secret-cinema.pw/torrents.php?action=download&id=9101")
            )
        );
        assert_eq!(
            (r.files, r.grabs, r.seeders, r.size, r.published, r.imdb, r.poster.as_deref(), r.minimum_ratio, r.tags),
            (Some(3), Some(140), Some(25), Some(4_294_967_296), Timestamp(1_794_314_096 - 7200), None, None, None, 0)
        );
        assert_eq!(one(r#","scene":1"#).tags, tags::SCENE);
        let factors = |extra: &str| {
            let r = one(extra);
            (r.download_volume_factor, r.upload_volume_factor)
        };
        for (extra, want) in [
            ("", (1.0, 1.0)),
            (r#","isFreeleech":1"#, (0.0, 1.0)),
            (r#","isNeutralLeech":"true""#, (0.0, 0.0)),
            (r#","isPersonalFreeleech":true"#, (0.0, 1.0)),
            (r#","isFreeload":true"#, (1.0, 1.0)),
            (r#","isFreeleech":null"#, (1.0, 1.0)),
        ] {
            assert_eq!(factors(extra), (Some(want.0), Some(want.1)), "{extra}");
        }
        assert_eq!(
            (
                one(r#","seeders":" 30""#).seeders,
                one(r#","snatches":null"#).grabs,
                one(r#","fileCount":null"#).files,
                one(r#","size":"-5""#).size
            ),
            (Some(30), None, Some(0), Some(-5))
        );
        // Counts below 0 as 0 (EXPLAINED `secretcinema-out-of-range`).
        assert_eq!(one(r#","seeders":-3"#).seeders, Some(0));
        // Times in UTC+2; a zone named honoured (EXPLAINED `secretcinema-time-zone`).
        let at = |time: &str| {
            one("").published.0
                - page(&answer(&[group(1, "x", &[torrent(1, "Film 2024", "WEB", time, "")], "")]))[0].published.0
        };
        for (time, diff) in [
            ("2026-11-10T12:34:56", 0),
            ("2026-11-10 12:34:56.789", 0),
            ("2026-11-10T12:34:56Z", -7200),
            ("2026-11-10 12:34:56 +01:00", -3600),
            ("2026-11-10", 45_296),
        ] {
            assert_eq!(at(time), diff, "{time}");
        }
        // A group's id as written; one-row groups by `groupTime` (`CoerceLong`'s digits, a
        // fraction dropped: EXPLAINED `secretcinema-group-time`).
        assert!(
            page(&answer(&[group(
                1,
                "x",
                &[torrent(1, "Film 2024", "WEB", "2026-11-10 12:34:56", "")],
                r#","groupId":901.5"#
            )]))[0]
                .guid
                .as_deref()
                .is_some_and(|g| g.ends_with("?id=901.5&torrentid=1"))
        );
        let gt = |v: &str| group_time(Some(v)).map(|t| t.0);
        assert_eq!(
            (gt("1762900000"), gt(" 1762900000 "), gt("-5"), gt("yesterday"), gt("1762900000.5")),
            (Ok(1_762_900_000), Ok(1_762_900_000), Ok(5), Ok(0), Ok(1_762_900_000))
        );
        assert!(gt("99999999999999").is_err() && gt("2026-11-10 12:00:00").is_err() && group_time(None).is_err());
        // Order newest first (ties in the site's order), every row, categories by name.
        let body = answer(&[
            group(
                1,
                "A",
                &[
                    torrent(1, "T1 2024", "WEB", "2026-11-01 00:00:00", ""),
                    torrent(2, "T2 2024", "WEB", "2026-11-12 08:00:00", r#","category":"Select Category Please""#),
                    torrent(3, "T3 2024", "WEB", "2026-11-10 12:34:56", r#","category":"Films""#),
                    torrent(4, "T4 2024", "WEB", "2026-11-12 08:00:00", r#","category":"""#),
                ],
                "",
            ),
            group(
                2,
                "B",
                &[
                    torrent(5, "T5 2024", "WEB", "yesterday", ""),
                    torrent(6, "T6 2024", "WEB", "2026-11-11 00:00:00", r#","seeders":3.0"#),
                    torrent(7, "T7 2024", "WEB", "2026-11-12 08:00:00", ""),
                ],
                "",
            ),
            single(3, "Single &amp; Co", ""),
            single(4, "Nameless", r#","groupName":null"#),
        ]);
        let got = read_with(&sc(&[]), &body, &[]).expect("read");
        assert_eq!(
            got.releases.iter().map(|r| r.title()).collect::<Vec<_>>(),
            ["T2 2024", "T7 2024", "T1 2024", "Single & Co"]
        );
        assert_eq!(
            got.unread,
            Some(Unread { rows: 2, first: "row 4: a torrent's time \"yesterday\" is not a date".into() })
        );
        assert_eq!(read_with(&sc(&[]), &body, &[3000]).expect("read").releases.len(), 0);
        let many: Vec<String> = (0..40)
            .map(|i| {
                group(
                    i,
                    "M",
                    &[
                        torrent(i * 2, "M 2024", "WEB", "2026-11-01 00:00:00", ""),
                        torrent(i * 2 + 1, "M 2024", "WEB", "2026-11-02 00:00:00", ""),
                    ],
                    "",
                )
            })
            .collect();
        assert_eq!(read_with(&sc(&[]), &answer(&many), &[]).expect("read").releases.len(), 80);
        // Tokens: `useToken=1` on every link, free or not, usable or not.
        let tokens = read_with(
            &sc(&[("useFreeleechToken", "2")]),
            &answer(&[group(
                1,
                "x",
                &[torrent(1, "F 2024", "WEB", "2026-11-01 00:00:00", r#","isFreeleech":true,"canUseToken":false"#)],
                "",
            )]),
            &[],
        )
        .expect("read");
        assert_eq!(
            tokens.releases.iter().next().and_then(|r| r.download().map(str::to_string)).as_deref(),
            Some("https://secret-cinema.pw/torrents.php?action=download&id=1&useToken=1")
        );
        // Every row unreadable fails the search; a group that cannot be read leaves out its rows.
        for bad in [
            r#","torrentId":4000000000"#,
            r#","time":null"#,
            r#","isFreeleech":"1""#,
            r#","size":5.5"#,
            r#","releaseName":{}"#,
        ] {
            assert!(
                matches!(
                    read_with(
                        &sc(&[]),
                        &answer(&[group(1, "x", &[torrent(1, "x 2024", "WEB", "2026-11-01 00:00:00", bad)], "")]),
                        &[]
                    ),
                    Err(SearchError::Row(_))
                ),
                "{bad}"
            );
        }
        for bad in [r#","groupId":null"#, r#","maxSize":"big""#, r#","tags":"drama""#, r#","torrents":null"#] {
            assert!(
                matches!(
                    read_with(
                        &sc(&[]),
                        &answer(&[group(1, "x", &[torrent(1, "x 2024", "WEB", "2026-11-01 00:00:00", "")], bad)]),
                        &[]
                    ),
                    Err(SearchError::Row(_))
                ),
                "{bad}"
            );
        }
    }

    /// The answer's shapes (observed, the failing groups) and what ends the session.
    #[test]
    fn answers_are_told_apart() {
        let one = answer(&[group(1, "x", &[torrent(1, "x 2024", "WEB", "2026-11-10 12:34:56", "")], "")]);
        let count =
            |resp: &Response| read(&sc(&[]), "https://secret-cinema.pw/ajax.php", resp, &[]).map(|o| o.releases.len());
        for (body, n) in [
            (one.clone(), 1),
            (one.replace("\"success\"", "\"Success\""), 0),
            (one.replace("\"status\":\"success\",", ""), 0),
            (r#"{"status":"failure","error":"bad credentials"}"#.to_string(), 0),
            (r#"{"status":"success","response":null}"#.to_string(), 0),
            (r#"{"status":"success","response":{"results":[]}}"#.to_string(), 0),
            ("{}".to_string(), 0),
            (one.replace("\"pages\":1", "\"pages\":\"x\""), 1),
            (one.replacen(',', ", /* c */ ", 1), 1),
        ] {
            assert_eq!(count(&json(&body)).expect("read"), n, "{body}");
        }
        for bad in [
            r#"{"status":"success","response":[]}"#,
            r#"{"status":"success","response":{"results":null}}"#,
            r#"{"status":"success","response":{"currentPage":1,"pages":0}}"#,
            "[]",
            "",
            "{\"status\": \"success\", ",
        ] {
            assert!(count(&json(bad)).is_err(), "{bad}");
        }
        let typed = |ct: &str| Response {
            status: 200,
            headers: vec![("content-type".into(), ct.into())],
            body: one.as_bytes().to_vec(),
        };
        for ct in ["text/plain", "text/javascript", ""] {
            assert!(count(&typed(ct)).is_err() && ends_session(&typed(ct)), "{ct}");
        }
        assert!(!ends_session(&typed("application/json; charset=utf-8")));
        let status = |s: u16| Response { status: s, headers: Vec::new(), body: Vec::new() };
        for (s, ends) in
            [(400, true), (401, true), (403, true), (404, true), (302, true), (429, false), (500, false), (503, false)]
        {
            assert_eq!(ends_session(&status(s)), ends, "{s}");
        }
    }

    fn logged_in(cookie: &str) -> Response {
        Response {
            status: 302,
            headers: vec![("location".into(), "index.php".into()), ("set-cookie".into(), format!("{cookie}; path=/"))],
            body: Vec::new(),
        }
    }

    /// GreatPosterWall's runs with Secret Cinema's rules (observed `login`, `c-401`, `c-403`,
    /// `c-429`, `wrong-creds*`): logs in first without a session, again once when turned away; a
    /// failure the parser sees ends the session, a 429 not.
    #[test]
    fn searches_log_in_and_end_sessions_as_observed() {
        let t = sc(&[]);
        let ok = json(&answer(&[group(1, "x", &[torrent(1, "x 2024", "WEB", "2026-11-10 12:34:56", "")], "")]));
        let wrong =
            json(&answer(&[group(1, "wrong-creds", &[torrent(1, "x 2024", "WEB", "2026-11-10 12:34:56", "")], "")]));
        let bad = Response {
            status: 401,
            headers: vec![("content-type".into(), "application/json".into())],
            body: br#"{"status":"failure","error":"bad credentials"}"#.to_vec(),
        };
        let held = || Session::from_cookies(vec![("session".into(), "s-1".into())]);
        let search = |session: Session, answers: Vec<Response>| {
            let mut session = session;
            let mut sent = Vec::new();
            let mut left = answers.into_iter();
            let query = q(SearchType::Search, "x");
            let out = run_blocking(
                NativeRun(Inner::GreatPosterWall(t.search(
                    &mut session,
                    &query,
                    Clock { now: Timestamp(0), zone: &dredgr_engine::date::UTC },
                ))),
                |req| {
                    sent.push(req.method);
                    left.next().expect("an answer for every request")
                },
            );
            (sent, out.map(|o| o.releases.len()), session.is_empty())
        };
        assert_eq!(
            search(Session::new(), vec![logged_in("session=s-1"), ok.clone()]),
            (vec![Method::Post, Method::Get], Ok(1), false)
        );
        assert_eq!(
            search(held(), vec![wrong.clone(), logged_in("session=s-2"), wrong.clone()]),
            (vec![Method::Get, Method::Post, Method::Get], Ok(1), false)
        );
        assert_eq!(
            search(held(), vec![bad.clone(), logged_in("session=s-2"), bad.clone()]),
            (vec![Method::Get, Method::Post, Method::Get], Err(SearchError::Status(401)), true)
        );
        let status = |s: u16| Response { status: s, headers: Vec::new(), body: b"<html>x</html>".to_vec() };
        assert_eq!(search(held(), vec![status(403)]), (vec![Method::Get], Err(SearchError::Status(403)), true));
        assert_eq!(search(held(), vec![status(429)]), (vec![Method::Get], Err(SearchError::Status(429)), false));
    }

    /// Grabs (observed `rows`, `grab-*`, `token-*`): the session's cookies; tokens "preferred"
    /// asked again without `useToken` on a page saying none can be spent (EXPLAINED
    /// `secretcinema-token-retry`: Prowlarr looks for `usetoken`), "required" not.
    #[test]
    fn grabs_retry_without_a_token() {
        let link = "https://secret-cinema.pw/torrents.php?action=download&id=9101&useToken=1";
        let file = Response {
            status: 200,
            headers: vec![("content-type".into(), "application/x-bittorrent".into())],
            body: b"d4:infoe".to_vec(),
        };
        let refusal = Response {
            status: 200,
            headers: vec![("content-type".into(), "text/html".into())],
            body: b"<html><body>You do not have any freeleech tokens left.</body></html>".to_vec(),
        };
        let grab = |t: &GreatPosterWall, answers: Vec<Response>| {
            let mut session = Session::from_cookies(vec![("session".into(), "s-1".into())]);
            let mut sent: Vec<(String, Option<String>)> = Vec::new();
            let mut left = answers.into_iter();
            let out = run_blocking(NativeRun(Inner::GreatPosterWallGrab(t.grab(&mut session, link))), |req| {
                sent.push((req.url.clone(), req.headers.iter().find(|(k, _)| k == "Cookie").map(|(_, v)| v.clone())));
                left.next().expect("an answer for every request")
            });
            (sent, out.map(|o| o.grabbed))
        };
        let (sent, got) = grab(&sc(&[("useFreeleechToken", "1")]), vec![refusal.clone(), file.clone()]);
        assert_eq!(
            sent,
            [
                (link.to_string(), Some("session=s-1".to_string())),
                (
                    "https://secret-cinema.pw/torrents.php?action=download&id=9101".to_string(),
                    Some("session=s-1".to_string())
                )
            ]
        );
        assert!(matches!(got, Ok(Some(Grabbed::File(_)))));
        assert_eq!(grab(&sc(&[("useFreeleechToken", "2")]), vec![refusal]).0.len(), 1);
    }
}
