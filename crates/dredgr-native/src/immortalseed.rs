//! ImmortalSeed, a general tracker, whose protocol Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/ImmortalSeed.cs` speaks (read as data, the custom-code rule); no page of
//! the site could be read without an account. Checked against Prowlarr in the mock: goldens
//! `native/immortalseed.json` and `immortalseed-clock.json` (`cargo xt compare native
//! immortalseed`), replayed by `compare_native::replay`.
//!
//! - Login: `POST <base>takelogin.php` with `username` and `password`, redirects followed; the
//!   session is the cookies, taken when the page holds `logout.php`; otherwise "ImmortalSeed Auth
//!   Failed".
//! - Search: `GET <base>browse.php?category=0&include_dead_torrents=yes&sort=added&order=desc`, a
//!   term adding `do=search&keywords=<term>&search_type=t_name` (its runs of the characters from
//!   space to `.` and `_` one space), the site categories asked `selectedcats2=<id>,<id>`. One
//!   page, no paging. A page without `logout.php` is a session ended: log in, ask once more;
//!   a 429 or 5xx fails without a login (EXPLAINED `libble-no-login-on-failure`).
//! - Answer ([`torrent`]): the rows of `table#sortabletable > tbody > tr` with a details link, cells
//!   by position: the title the tooltip's first `div` (the details link's text without one), the
//!   genres its second, the date the name cell's last `div` (`yyyy-MM-dd hh:mm tt`); free leech,
//!   silver and x2 from images' `title`; "Freeleech Only" leaves the other rows out; ratio 1 and
//!   24 h.
//! - Differences: see `SPEC.declared` and `verify/EXPLAINED.toml` (`immortalseed-*`).

use crate::formlogin::{self, FormLogin, Site, browse_query, releases};
use crate::shared::{count_trimmed, net_trim};
use std::time::Duration;

use dredgr_engine::css::Selector;
use dredgr_engine::date::{Clock, DateFormat};
use dredgr_engine::html::{Document, NodeId};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::Release;
use dredgr_engine::search::{Method, Outcome, Query, Request, SearchError};

use crate::{Session, Setting, Spec, Tracker, TrackerRun, push_pair};

const SETTINGS: &[Setting] = &[
    Setting::USERNAME,
    Setting::PASSWORD,
    Setting::checkbox("freeleechOnly", "Freeleech Only", "Show freeleech releases only"),
];

pub const SPEC: Spec = Spec {
    id: "immortalseed",
    name: "ImmortalSeed",
    implementation: "ImmortalSeed",
    description: "ImmortalSeed (iS) is a Private Torrent Tracker for MOVIES / TV / GENERAL",
    links: &["https://immortalseed.me/"],
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-login-first",
        "native-force-save",
        "rows-left-out",
        "immortalseed-not-a-results-page",
        "immortalseed-links",
        "libble-no-login-on-failure",
    ],
    ..Spec::DEFAULT
};

/// Prowlarr's spacing between requests to the site (its rate limit for ImmortalSeed).
pub const SPACING: Duration = Duration::from_secs(5);

/// The site's categories: its id, the standard category, its name (Prowlarr's mapping, in its
/// order: a parent asked sends its children's ids in this order).
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("3", 8000, "Nuked"),
    ("32", 5070, "Anime"),
    ("23", 4000, "Apps"),
    ("35", 3030, "Audiobooks"),
    ("31", 5000, "Childrens/Cartoons"),
    ("54", 5080, "Documentary - HD"),
    ("53", 5080, "Documentary - SD"),
    ("22", 7020, "Ebooks"),
    ("41", 7030, "Comics"),
    ("46", 7010, "Magazines"),
    ("25", 4050, "Games"),
    ("61", 1010, "Games Nintendo"),
    ("26", 4050, "Games-PC ISO"),
    ("28", 1180, "Games-PSx"),
    ("29", 1040, "Games Xbox"),
    ("49", 4040, "Mobile"),
    ("51", 4070, "Android"),
    ("50", 4060, "IOS"),
    ("52", 4010, "Windows"),
    ("59", 2045, "Movies-4k"),
    ("60", 2010, "Non-English 4k Movies"),
    ("16", 2040, "Movies HD"),
    ("18", 2010, "Movies HD Non-English"),
    ("17", 2030, "TS/CAM/PPV"),
    ("34", 2010, "Movies Low Def Non-English"),
    ("62", 2000, "Movies-Packs"),
    ("14", 2030, "Movies-SD"),
    ("33", 2010, "Movies SD Non-English"),
    ("30", 3050, "Music"),
    ("37", 3040, "FLAC"),
    ("36", 3010, "MP3"),
    ("39", 3050, "Music Other"),
    ("38", 3020, "Music Video"),
    ("45", 8000, "Other"),
    ("7", 5060, "Sports Tv"),
    ("44", 5060, "Sports Fitness-Instructional"),
    ("58", 5060, "Olympics"),
    ("67", 5060, "World Cup"),
    ("47", 5030, "TV - 480p"),
    ("64", 5045, "TV - 4K"),
    ("8", 5040, "TV - High Definition"),
    ("48", 5030, "TV - Standard Definition - x264"),
    ("9", 5030, "TV - Standard Definition - XviD"),
    ("63", 5045, "TV Season Packs - 4K"),
    ("4", 5040, "TV Season Packs - HD"),
    ("6", 5030, "TV Season Packs - SD"),
];

const SITE: Site = Site { name: "ImmortalSeed", logged_in: b"logout.php", results: b"sortabletable" };
/// What the login says when the page is not logged in (Prowlarr's words).
const FAILED: &str = "ImmortalSeed Auth Failed";

#[derive(Debug)]
pub struct ImmortalSeed {
    pub(crate) base: String,
    username: String,
    password: String,
    freeleech: bool,
    pub(crate) caps: Caps,
}

impl ImmortalSeed {
    /// Both credentials required (Prowlarr's validator, `UserPassTorrentBaseSettings`: checked
    /// by the [`Spec`]).
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> ImmortalSeed {
        let caps = Caps {
            search: Mode { params: vec!["q"] },
            tv: Mode { params: vec!["q", "season", "ep"] },
            movie: Mode { params: vec!["q"] },
            music: Mode { params: vec!["q"] },
            book: Mode { params: vec!["q"] },
            map: crate::category_map(CATEGORIES),
            ..Caps::default()
        };
        ImmortalSeed {
            base,
            username: get("username").to_string(),
            password: get("password").to_string(),
            freeleech: get("freeleechOnly") == "true",
            caps,
        }
    }
}

impl FormLogin for ImmortalSeed {
    /// The search's address; none when the site is not asked (a category it does not have).
    fn search_url(&self, q: &Query) -> Option<String> {
        if !self.caps.mode(q.kind).available() || self.caps.answers_empty(q) {
            return None;
        }
        let mut query = browse_query(q, "0");
        let cats = self.caps.map.tracker_categories(&q.categories);
        if !cats.is_empty() {
            push_pair(&mut query, "selectedcats2", &cats.join(","));
        }
        Some(format!("{}browse.php?{query}", self.base))
    }

    fn form(&self, _: &Session) -> Request {
        let mut body = String::new();
        push_pair(&mut body, "username", &self.username);
        push_pair(&mut body, "password", &self.password);
        let headers = vec![("Content-Type".into(), "application/x-www-form-urlencoded".into())];
        Request { method: Method::Post, url: format!("{}takelogin.php", self.base), headers, body: Some(body) }
    }

    fn rejected(&self, _: &str) -> String {
        FAILED.into()
    }

    fn read(&self, page: &str, clock: &Clock<'_>, requested: &[u32]) -> Result<Outcome, SearchError> {
        let doc = Document::parse(page);
        releases(&doc, &selectors().rows, |row| torrent(self, &doc, row, clock, requested))
    }
}

impl Tracker for ImmortalSeed {
    caps_and_base!();
    fn search<'a>(&'a self, session: &'a mut Session, query: &'a Query, clock: Clock<'a>) -> TrackerRun<'a> {
        formlogin::search(self, &SITE, session, query, clock)
    }

    fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> Option<TrackerRun<'a>> {
        Some(TrackerRun::no_login(formlogin::grab(&self.base, link), session))
    }
}

selectors!("ImmortalSeed's";
    rows: "table#sortabletable > tbody > tr:has(a[href*=\"details.php?id=\"])",
    details: "div > a[href*=\"details.php?id=\"]",
    title: ".tooltip-content > div:nth-of-type(1)",
    genres: ".tooltip-content > div:nth-of-type(2)",
    download: "a[href*=\"download.php\"]",
    category: "td:nth-of-type(1) a",
    date: "td:nth-of-type(2) > div:last-child",
    size: "td:nth-of-type(5)",
    grabs: "td:nth-child(6)",
    seeders: "td:nth-of-type(7)",
    leechers: "td:nth-of-type(8)",
    free: "img[title^=\"Free Torrent\"], img[title^=\"Sitewide Free Torrent\"]",
    silver: "img[title^=\"Silver Torrent\"]",
    double: "img[title^=\"x2 Torrent\"]",
);

fn date_format() -> &'static DateFormat {
    static F: std::sync::OnceLock<DateFormat> = std::sync::OnceLock::new();
    F.get_or_init(|| DateFormat::new("yyyy-MM-dd hh:mm tt").expect("ImmortalSeed's date format compiles"))
}

/// The first `\d{4}-\d{2}-\d{2} \d{2}:\d{2} [AaPp][Mm]` of `text` (ASCII digits, as .NET's
/// `\d` reads the site's own digits).
fn date_in(text: &str) -> Option<&str> {
    const SHAPE: &[u8] = b"dddd-dd-dd dd:dd ap";
    let b = text.as_bytes();
    let fits = |at: usize| {
        b.len() - at >= SHAPE.len()
            && SHAPE.iter().zip(&b[at..]).enumerate().all(|(i, (&s, &c))| match s {
                b'd' => c.is_ascii_digit(),
                b'a' => matches!(c, b'A' | b'a' | b'P' | b'p'),
                b'p' => matches!(c, b'M' | b'm') && i == SHAPE.len() - 1,
                s => s == c,
            })
    };
    (0..b.len()).find(|&at| fits(at)).map(|at| &text[at..at + SHAPE.len()])
}

fn torrent(
    t: &ImmortalSeed,
    doc: &Document,
    row: NodeId,
    clock: &Clock<'_>,
    requested: &[u32],
) -> Result<Option<(Release, Option<u64>)>, SearchError> {
    let sel = selectors();
    let missing = |what: &str| SearchError::Row(format!("a row without its {what}"));
    let text = |s: &Selector, what: &str| s.select_first(doc, row).map(|c| doc.text(c)).ok_or_else(|| missing(what));
    let down = if sel.free.select_first(doc, row).is_some() {
        0.0
    } else if sel.silver.select_first(doc, row).is_some() {
        0.5
    } else {
        1.0
    };
    // Free leech only: the others are not asked for (Prowlarr leaves them out the same).
    if t.freeleech && down != 0.0 {
        return Ok(None);
    }
    let details = sel.details.select_first(doc, row).ok_or_else(|| missing("details link"))?;
    let title = sel.title.select_first(doc, row).unwrap_or(details);
    let title = net_trim(&doc.text(title)).to_string();
    if title.is_empty() {
        return Err(missing("title"));
    }
    let href = doc.attr(details, "href").unwrap_or("");
    let file = sel
        .download
        .select_first(doc, row)
        .and_then(|a| doc.attr(a, "href"))
        .ok_or_else(|| missing("download link"))?;
    let genres = sel
        .genres
        .select_first(doc, row)
        .map(|g| net_trim(&doc.text(g).replace('|', ",").replace(' ', "")).to_string());
    let seeders = count_trimmed(&text(&sel.seeders, "seeders")?)?;
    let leechers = count_trimmed(&text(&sel.leechers, "leechers")?)?;
    let size = dredgr_engine::release::parse_size(net_trim(&text(&sel.size, "size")?))
        .map_err(|e| SearchError::Row(e.to_string()))?;
    let grabs = count_trimmed(&text(&sel.grabs, "snatches")?)?;
    // A row without a category link, or one without `category` in it, cannot be read (Prowlarr
    // fails the page: observed `cat-none`, `cat-no-arg`, `cat-second-link`); an id the site's
    // mapping lacks is no category, the row not asked for (`cat-unknown`, as Prowlarr).
    let category = sel
        .category
        .select_first(doc, row)
        .and_then(|a| doc.attr(a, "href"))
        .and_then(|h| query_value(h, "category"))
        .ok_or_else(|| missing("category"))?;
    let categories = crate::site_categories(CATEGORIES, category);
    if !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    let date = text(&sel.date, "date")?;
    let published = match date_in(net_trim(&date)) {
        Some(d) => {
            date_format().parse(d, clock).map_err(|_| SearchError::Row(format!("a date that cannot be read: {d:?}")))?
        }
        // No date in the cell: now (observed `date-words`, `date-blank`, `date-24h`: Prowlarr's
        // default, as SpeedApp's undated rows).
        None => clock.now,
    };
    // Links read against the site's address, as a browser on the page reads them (EXPLAINED
    // `immortalseed-links`; Prowlarr gives them as they are).
    let details = dredgr_engine::release::resolve_url(&t.base, net_trim(href));
    let download = dredgr_engine::release::resolve_url(&t.base, net_trim(file));
    let up = if sel.double.select_first(doc, row).is_some() { 2.0 } else { 1.0 };
    let release = Release {
        title,
        guid: Some(details.clone()),
        details: Some(details),
        download: Some(download),
        description: genres,
        categories,
        size: Some(size),
        grabs: Some(grabs),
        seeders: Some(seeders),
        leechers: Some(leechers),
        published,
        download_volume_factor: Some(down),
        upload_volume_factor: Some(up),
        minimum_ratio: Some(1.0),
        minimum_seed_time: Some(86_400),
        ..Release::default()
    };
    Ok(Some((release, Some(seeders + leechers))))
}

/// The value of `name` in a link's query, the name in any case (observed `cat-upper`), the first
/// of several (`cat-two`).
fn query_value<'h>(href: &'h str, name: &str) -> Option<&'h str> {
    let query = href.split_once('?')?.1.split('#').next().unwrap_or("");
    query.split('&').find_map(|p| p.split_once('=').filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v))
}
