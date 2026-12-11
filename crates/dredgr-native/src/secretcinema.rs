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
    use dredgr_engine::search::{Response, SearchError};

    use super::*;
    use crate::greatposterwall::Kind;

    #[test]
    fn a_torrent_whose_release_name_is_no_text_is_left_out() {
        let t = GreatPosterWall::new(Kind::SecretCinema, "https://secret-cinema.pw/".into(), |_| "x").expect("valid");
        let torrent = |id: u32, release: &str| {
            format!(
                r#"{{"torrentId":{id},"editionId":1,"remastered":false,"remasterYear":"","remasterTitle":"","releaseName":{release},"media":"WEB","encoding":"MKV","format":"x264","hasLog":false,"logScore":0,"hasCue":false,"scene":false,"vanityHouse":false,"fileCount":3,"time":"2026-11-10 12:34:56","size":4294967296,"snatches":140,"seeders":25,"leechers":4,"isFreeleech":false,"isNeutralLeech":false,"isFreeload":false,"isPersonalFreeleech":false,"canUseToken":true}}"#
            )
        };
        let body = format!(
            r#"{{"status":"success","response":{{"currentPage":1,"pages":1,"results":[{{"groupId":1,"groupName":"Some Film","artist":"A","cover":"","tags":[],"groupYear":2024,"releaseType":"Feature Film","groupTime":"1731240000","maxSize":1,"torrents":[{},{}]}}]}}}}"#,
            torrent(1, "[1]"),
            torrent(2, r#""Some.Film.2024.1080p-GRP""#)
        );
        let resp = Response {
            status: 200,
            headers: vec![("content-type".into(), "application/json".into())],
            body: body.into_bytes(),
        };
        let got = read(&t, "https://secret-cinema.pw/ajax.php", &resp, &[]).map_err(|e: SearchError| e).expect("read");
        assert_eq!((got.releases.len(), got.unread.map(|u| u.rows)), (1, Some(1)));
    }
}
