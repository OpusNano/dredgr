//! XSpeeds, a general UK tracker, whose protocol Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/XSpeeds.cs` speaks (read as data, the custom-code rule); no page of the
//! site could be read without an account. Checked against Prowlarr in the mock: goldens
//! `native/xspeeds.json` and `xspeeds-clock.json` (`cargo xt compare native xspeeds`), replayed
//! by `compare_native::replay`.
//!
//! - Login: `GET <base>login.php` (its cookies kept), then `POST <base>takelogin.php` with
//!   `username` and `password`, redirects followed; the session is the cookies, taken when the
//!   page holds `logout.php`; otherwise the text of `.left_side table:nth-of-type(1)
//!   tr:nth-of-type(2)` or `div.notification-body` is the error.
//! - Search: `GET <base>browse.php?category=<c>&include_dead_torrents=yes&sort=added&order=desc`,
//!   `&do=search&keywords=<term>&search_type=t_name` for a term (runs of ` ` to `.` and `_` one
//!   space); `<c>` the one site category asked, `0` for none or several. One page, no paging. A
//!   page without `logout.php` is a session ended: log in, ask once more.
//! - Answer ([`torrent`]): the rows of `table#sortabletable > tbody > tr` with a details link; the
//!   icons' titles give the volume factors, the second cell's last `div` the date (`dd-MM-yyyy
//!   HH:mm`, Prowlarr's local time), cells 5 to 8 the size and counts.
//! - Differences: a page without `logout.php` right after a login fails (EXPLAINED
//!   `xspeeds-not-a-results-page`; Prowlarr: no releases); other rows Prowlarr fails on are left
//!   out (`rows-left-out`); the seeding rule and categories are the site's of 2026-12
//!   (`xspeeds-rules-2026-12`).

use crate::formlogin::{FormLogin, Site, browse_query, releases};
use crate::shared::{count, net_trim, query_value};

use dredgr_engine::css::Selector;
use dredgr_engine::date::{Clock, DateFormat};
use dredgr_engine::html::{DOCUMENT, Document, NodeId};
use dredgr_engine::login::Session;
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::Release;
use dredgr_engine::search::{Method, Outcome, Query, Request, SearchError};

use crate::{Setting, Spec, push_pair};

const SETTINGS: &[Setting] = &[
    Setting::USERNAME,
    Setting::PASSWORD,
    Setting::checkbox("freeleechOnly", "Freeleech Only", "Show freeleech releases only"),
];

pub const SPEC: Spec = Spec {
    id: "xspeeds",
    name: "XSpeeds",
    implementation: "XSpeeds",
    description: "XSpeeds (XS) is a Private Torrent Tracker for MOVIES / TV / GENERAL",
    links: &["https://www.xspeeds.eu/"],
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-login-first",
        "native-force-save",
        "rows-left-out",
        "xspeeds-not-a-results-page",
        "xspeeds-no-download-link",
        "xspeeds-relative-download-link",
    ],
    ..Spec::DEFAULT
};

/// The site's seeding rule for every torrent, as Prowlarr's commit of 2026-12-09 (08cb8e7b5e)
/// writes it: ratio 1.0 or 72 hours, in seconds.
const MINIMUM_RATIO: f64 = 1.0;
const MINIMUM_SEED_TIME: u64 = 259_200;

/// The site's categories: its id, the standard category, its name. TOTM and TOTW are under TV
/// and Movies both (Prowlarr's mapping).
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("70", 5070, "Anime"),
    ("113", 5070, "Anime Boxsets"),
    ("112", 2020, "Anime Movies"),
    ("111", 2020, "Anime TV"),
    ("150", 4000, "Apps"),
    ("166", 4030, "Apps MacOS"),
    ("153", 7000, "Books"),
    ("154", 3030, "Books Audiobooks"),
    ("155", 7000, "Books eBooks & Magazines"),
    ("68", 2020, "Cams/TS"),
    ("140", 5080, "Documentary"),
    ("10", 2070, "DVDR"),
    ("109", 2050, "DVDR Bluray Disc"),
    ("131", 5060, "Fighting"),
    ("134", 5060, "Fighting Boxing"),
    ("133", 5060, "Fighting MMA"),
    ("132", 5060, "Fighting Wrestling"),
    ("72", 2010, "Foreign"),
    ("116", 5020, "Foreign Boxsets"),
    ("114", 2010, "Foreign Movies"),
    ("115", 5020, "Foreign TV"),
    ("103", 1090, "Games Console"),
    ("105", 1090, "Games Console Nintendo"),
    ("104", 1180, "Games Console Playstation"),
    ("106", 1040, "Games Console XBOX"),
    ("6", 4050, "Games PC"),
    ("108", 4000, "Games PC Linux"),
    ("107", 4030, "Games PC Mac"),
    ("11", 2000, "Movie Boxsets"),
    ("118", 2045, "Movie Boxsets 4K"),
    ("162", 2040, "Movie Boxsets AV1"),
    ("143", 2040, "Movie Boxsets HD"),
    ("119", 2040, "Movie Boxsets HEVC"),
    ("144", 2030, "Movie Boxsets SD"),
    ("12", 2000, "Movies"),
    ("117", 2045, "Movies 4K"),
    ("163", 2040, "Movies AV1"),
    ("145", 2040, "Movies HD"),
    ("100", 2040, "Movies HEVC"),
    ("146", 2030, "Movies SD"),
    ("13", 3000, "Music"),
    ("135", 3040, "Music FLAC"),
    ("151", 3000, "Music Karaoke"),
    ("136", 3000, "Music Boxset"),
    ("148", 3020, "Music Videos"),
    ("9", 8000, "Other"),
    ("125", 8000, "Other Pictures"),
    ("54", 5050, "Other Soaps"),
    ("83", 5050, "Other Specials"),
    ("139", 5000, "TOTM (Freeleech)"),
    ("138", 5000, "TOTW (x2 upload)"),
    ("139", 2000, "TOTM (Freeleech)"),
    ("138", 2000, "TOTW (x2 upload)"),
    ("167", 2000, "Weekend Deluxe 4K pack"),
    ("20", 5060, "Sports"),
    ("88", 5060, "Sports/Football"),
    ("86", 5060, "Sports/MotorSports"),
    ("89", 5060, "Sports/Olympics"),
    ("126", 5000, "TV"),
    ("127", 5045, "TV 4K"),
    ("164", 5040, "TV AV1"),
    ("129", 5040, "TV HD"),
    ("130", 5040, "TV HEVC"),
    ("128", 5030, "TV SD"),
    ("149", 5000, "TV Specials"),
    ("21", 5030, "TV Boxsets"),
    ("120", 5045, "TV Boxset 4K"),
    ("165", 5045, "TV Boxset AV1"),
    ("76", 5040, "TV Boxset HD"),
    ("97", 5040, "TV Boxset HEVC"),
    ("147", 5030, "TV Boxset SD"),
];

const SITE: Site = Site::new("XSpeeds", b"logout.php", b"sortabletable");
const UNKNOWN: &str = "Unknown error message, please report.";

#[derive(Debug)]
pub struct XSpeeds {
    pub(crate) base: String,
    username: String,
    password: String,
    freeleech: bool,
    pub(crate) caps: Caps,
}

impl XSpeeds {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> XSpeeds {
        let caps = Caps {
            search: Mode { params: vec!["q"] },
            tv: Mode { params: vec!["q", "season", "ep"] },
            movie: Mode { params: vec!["q"] },
            music: Mode { params: vec!["q"] },
            book: Mode { params: vec!["q"] },
            map: crate::category_map(CATEGORIES),
            ..Caps::default()
        };
        XSpeeds {
            base,
            username: get("username").to_string(),
            password: get("password").to_string(),
            freeleech: get("freeleechOnly") == "true",
            caps,
        }
    }
}

impl FormLogin for XSpeeds {
    fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        // One site category is asked as it is; none or several as `0` (the site takes one).
        let cats = self.caps.map.tracker_categories(&q.categories);
        let category = match cats.as_slice() {
            [one] => one.as_str(),
            _ => "0",
        };
        Some(format!("{}browse.php?{}", self.base, browse_query(q, category)))
    }

    fn landing(&self, n: u8) -> Option<String> {
        (n == 0).then(|| format!("{}login.php", self.base))
    }

    fn form(&self, session: &Session, _: &str) -> Request {
        let mut body = String::new();
        push_pair(&mut body, "username", &self.username);
        push_pair(&mut body, "password", &self.password);
        let mut headers = vec![
            ("Content-Type".into(), "application/x-www-form-urlencoded".into()),
            ("Referer".into(), format!("{}login.php", self.base)),
        ];
        if let Some(c) = session.header() {
            headers.push(("Cookie".to_string(), c));
        }
        Request { method: Method::Post, url: format!("{}takelogin.php", self.base), headers, body: Some(body) }
    }

    fn rejected(&self, page: &str) -> String {
        error_text(page)
    }

    fn read(&self, page: &str, clock: &Clock<'_>, requested: &[u32]) -> Result<Outcome, SearchError> {
        let doc = Document::parse(page);
        releases(&doc, &selectors().rows, |row| torrent(self, &doc, row, clock, requested))
    }
}

form_login_tracker!(XSpeeds, SITE);

/// The login page's reason: the left side's first table's second row, the notification's body,
/// or Prowlarr's words for none; trimmed, a newline and tab a space.
fn error_text(page: &str) -> String {
    let doc = Document::parse(page);
    let sel = selectors();
    [&sel.error, &sel.notification]
        .into_iter()
        .filter_map(|s| s.select_first(&doc, DOCUMENT))
        .map(|e| net_trim(&doc.text(e)).replace("\n\t", " "))
        .find(|t| !t.is_empty())
        .unwrap_or_else(|| UNKNOWN.to_string())
}

selectors!("XSpeeds'";
    error: ".left_side table:nth-of-type(1) tr:nth-of-type(2)",
    notification: "div.notification-body",
    rows: "table#sortabletable > tbody > tr:has(a[href*=\"details.php?id=\"])",
    title: "div > a[href*=\"details.php?id=\"]",
    download: "a[href*=\"download.php\"]",
    genre: ".tooltip-content > div:nth-of-type(2)",
    category: "td:nth-of-type(1) a",
    date: "td:nth-of-type(2) > div:last-child",
    free: "img[title^=\"Free Torrent\"], img[title^=\"Sitewide Free Torrent\"]",
    silver: "img[title^=\"Silver Torrent\"]",
    double: "img[title^=\"x2 Torrent\"]",
    size: "td:nth-of-type(5)",
    grabs: "td:nth-child(6)",
    seeders: "td:nth-of-type(7)",
    leechers: "td:nth-of-type(8)",
);

static DATES: std::sync::LazyLock<DateFormat> =
    std::sync::LazyLock::new(|| DateFormat::new("dd-MM-yyyy HH:mm").expect("XSpeeds' date format compiles"));

fn date_text(text: &str) -> Option<&str> {
    const SHAPE: &[u8; 16] = b"00-00-0000 00:00";
    let b = text.as_bytes();
    (0..b.len().saturating_sub(SHAPE.len() - 1)).find_map(|i| {
        let ok = SHAPE
            .iter()
            .zip(&b[i..i + SHAPE.len()])
            .all(|(&s, &c)| if s == b'0' { c.is_ascii_digit() } else { c == s });
        ok.then(|| &text[i..i + SHAPE.len()])
    })
}

fn torrent(
    t: &XSpeeds,
    doc: &Document,
    row: NodeId,
    clock: &Clock<'_>,
    requested: &[u32],
) -> Result<Option<(Release, Option<u64>)>, SearchError> {
    let sel = selectors();
    let missing = |what: &str| SearchError::Row(format!("a row without its {what}"));
    let has = |s: &Selector| s.select_first(doc, row).is_some();
    let down = if has(&sel.free) {
        0.0
    } else if has(&sel.silver) {
        0.5
    } else {
        1.0
    };
    if t.freeleech && down != 0.0 {
        return Ok(None);
    }
    let cell = |s: &Selector| s.select_first(doc, row).map(|c| doc.text(c)).ok_or_else(|| missing("counts"));
    let seeders = count(&cell(&sel.seeders)?)?;
    let leechers = count(&cell(&sel.leechers)?)?;
    let size = dredgr_engine::release::parse_size(&cell(&sel.size)?).map_err(|e| SearchError::Row(e.to_string()))?;
    let grabs = count(&cell(&sel.grabs)?)?;
    // The first cell's link: none, or one with an address but no query, Prowlarr fails on
    // (observed `cat-none`, `cat-no-query`); one without an address is no category
    // (`cat-no-href`: the row dropped).
    let link = sel.category.select_first(doc, row).ok_or_else(|| missing("category link"))?;
    let href = doc.attr(link, "href");
    if href.is_some_and(|h| !h.contains('?')) {
        return Err(SearchError::Row("a category link without a query".into()));
    }
    let category = href.and_then(|h| query_value(h, "category")).unwrap_or("");
    let date = sel.date.select_first(doc, row).ok_or_else(|| missing("date"))?;
    let date = doc.text(date);
    let published = match date_text(net_trim(&date)) {
        Some(d) => DATES.parse(d, clock).map_err(|_| SearchError::Row(format!("a date that cannot be read: {d:?}")))?,
        // No date in the text is the time of the search (observed `date-none`, `date-other`).
        None => clock.now,
    };
    let Some(main) = sel.title.select_first(doc, row) else {
        return Ok(None);
    };
    let title = net_trim(&doc.text(main)).to_string();
    // A blank title is no release (Prowlarr drops it).
    if title.is_empty() {
        return Ok(None);
    }
    let categories = crate::site_categories(CATEGORIES, category);
    if categories.is_empty() || !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    // The links as the site writes them (observed `details-relative`: Prowlarr keeps them so).
    let details = doc.attr(main, "href").unwrap_or("").to_string();
    // A row without a download link is left out (Prowlarr gives it without one: EXPLAINED
    // `xspeeds-no-download-link`); a relative one is read against the site's address
    // (Prowlarr fails the search: EXPLAINED `xspeeds-relative-download-link`).
    let file = sel
        .download
        .select_first(doc, row)
        .and_then(|a| doc.attr(a, "href"))
        .ok_or_else(|| missing("download link"))?;
    let download = Some(dredgr_engine::release::resolve_url(&t.base, file));
    let description =
        sel.genre.select_first(doc, row).map(|g| net_trim(&doc.text(g).replace('|', ",").replace(' ', "")).to_string());
    let release = Release {
        title,
        guid: Some(details.clone()),
        details: Some(details),
        download,
        categories,
        size: Some(size),
        grabs: Some(grabs),
        seeders: Some(seeders),
        leechers: Some(leechers),
        published,
        download_volume_factor: Some(down),
        upload_volume_factor: Some(if has(&sel.double) { 2.0 } else { 1.0 }),
        minimum_ratio: Some(MINIMUM_RATIO),
        minimum_seed_time: Some(MINIMUM_SEED_TIME),
        description,
        ..Release::default()
    };
    Ok(Some((release, Some(seeders + leechers))))
}

#[cfg(test)]
mod tests {
    use dredgr_engine::date::{Clock, Timestamp, UTC};
    use dredgr_engine::search::Query;

    use super::XSpeeds;
    use crate::formlogin::FormLogin;

    fn row(category: &str, id: u32) -> String {
        format!(
            "<tr><td><a href=\"browse.php?category={category}\">c</a></td>\
             <td><div><a href=\"https://www.xspeeds.eu/details.php?id={id}\">Release {id}</a></div><div>01-12-2026 10:00</div></td>\
             <td><a href=\"https://www.xspeeds.eu/download.php?id={id}\">d</a></td><td></td>\
             <td>1.5 GB</td><td>3</td><td>4</td><td>5</td></tr>"
        )
    }

    #[test]
    fn the_categories_added_in_2026_12_are_asked_and_read() {
        let t = XSpeeds::new("https://www.xspeeds.eu/".into(), |_| "");
        let mac = dredgr_engine::categories::custom_id("166");
        let asked = t.search_url(&Query { categories: vec![mac], ..Query::default() }).expect("an Apps MacOS search");
        assert!(asked.contains("category=166&"), "{asked}");
        let page = format!(
            "<a href=\"logout.php\">x</a><table id=\"sortabletable\"><tbody>{}{}</tbody></table>",
            row("166", 1),
            row("167", 2)
        );
        let clock = Clock { now: Timestamp(1_800_000_000), zone: &UTC };
        let found = t.read(&page, &clock, &[]).expect("a results page").releases.to_vec();
        let cats: Vec<u32> = found.iter().map(|r| r.categories[0]).collect();
        assert_eq!(cats, [4030, 2000]);
        for r in &found {
            assert_eq!((r.minimum_ratio, r.minimum_seed_time), (Some(1.0), Some(259_200)), "{}", r.title);
        }
    }
}
