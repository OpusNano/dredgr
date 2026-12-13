//! BitHDTV, an HD TV and movie tracker, whose protocol Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/BitHDTV.cs` speaks (read as data, the custom-code rule); no page of the
//! site could be read without an account. Checked against Prowlarr in the mock: goldens
//! `native/bithdtv.json` and `bithdtv-clock.json` (`cargo xt compare native bithdtv`), replayed
//! by `compare_native::replay`.
//!
//! - No login: every request carries the user's browser cookie (a setting).
//! - Search: `GET <base>torrents.php?cat=<c>&search=<term>&options=0`, an IMDb id as
//!   `search=<tt..>&options=4` instead of the term; `<c>` the one site category the asked ones
//!   (a child's parent too) come to, `0` for none or several. One page, no paging.
//! - Answer ([`read`]): ISO-8859-1 pages; the element rows after the first of
//!   `table[align=center] + br + table > tbody` once every `#needseed` is gone, cells by
//!   position; the row's `bgcolor` the volume factors.
//! - Differences: a login form instead of the results is a refused cookie and fails (EXPLAINED
//!   `bithdtv-cookie-refused`; Prowlarr: no releases); rows Prowlarr fails on are left out
//!   (`rows-left-out`).

use crate::shared::{count, decode, net_trim, query_value};
use crate::single::{self, OneRequest, Urls};
use std::time::Duration;

use dredgr_engine::categories::custom_id;
use dredgr_engine::date::{Clock, DateFormat};
use dredgr_engine::html::{DOCUMENT, Document, NodeId};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Outcome, Query, Request, Response, SearchError, SearchType};

use crate::iptorrents::cookie_header;
use crate::single::GrabRun;
use crate::{Rows, Session, Setting, Spec, Tracker, TrackerRun, push_pair, term};

const SETTINGS: &[Setting] =
    &[Setting::password("cookie", "Cookie", "The site's cookie, as your browser sends it (uid=..; pass=..)", true)];

pub const SPEC: Spec = Spec {
    id: "bithdtv",
    name: "BitHDTV",
    implementation: "BitHDTV",
    description: "BIT-HDTV - Home of High Definition",
    links: &["https://www.bit-hdtv.com/"],
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-force-save",
        "native-add-empty",
        "rows-left-out",
        "bithdtv-cookie-refused",
        "bithdtv-relative-details-link",
    ],
    ..Spec::DEFAULT
};

/// Prowlarr's spacing between requests to the site (its default).
pub const SPACING: Duration = Duration::from_secs(2);

/// The ratio and seed time Prowlarr writes for every torrent.
const MINIMUM_RATIO: f64 = 1.0;
const MINIMUM_SEED_TIME: u64 = 172_800;

/// The site's categories: its id, the standard category, its name, in Prowlarr's order.
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("1", 5070, "Anime"),
    ("2", 2050, "Movies/Blu-ray"),
    ("4", 5080, "Documentaries"),
    ("6", 3040, "HQ Audio"),
    ("7", 2000, "Movies"),
    ("8", 3020, "Music Videos"),
    ("9", 8000, "Other"),
    ("5", 5060, "Sports"),
    ("10", 5000, "TV"),
    ("12", 5000, "TV/Seasonpack"),
    ("11", 6000, "XXX"),
];

/// What a search says of a login form instead of the results.
const REFUSED: &str = "BitHDTV answered with its login form: the cookie is not taken (expired or wrong)";

#[derive(Debug)]
pub struct BitHdtv {
    pub(crate) base: String,
    cookie: String,
    pub(crate) caps: Caps,
}

impl BitHdtv {
    /// The cookie required (Prowlarr's validator: checked by the [`Spec`]).
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> BitHdtv {
        let caps = Caps {
            search: Mode { params: vec!["q"] },
            tv: Mode { params: vec!["q", "season", "ep", "imdbid"] },
            movie: Mode { params: vec!["q", "imdbid"] },
            map: crate::category_map(CATEGORIES),
            ..Caps::default()
        };
        BitHdtv { base, cookie: get("cookie").to_string(), caps }
    }

    /// The search's address; none when the site is not asked (a mode the caps lack, a category
    /// it does not have).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        let imdb = match q.kind {
            SearchType::Tv | SearchType::Movie => term::imdb(q),
            _ => None,
        };
        let (search, options) = match imdb {
            Some(id) => (id, "4"),
            None => {
                let words = term::sanitized(q.q.as_deref().unwrap_or(""));
                let term = match q.kind {
                    SearchType::Tv => format!("{} {}", words.trim(), crate::avistaz::episode_term(q, false)),
                    _ => words,
                };
                (term.trim().to_string(), "0")
            }
        };
        // A child asks its parent's own site category too (observed `movies-bluray`: 2050 is `2`
        // and `7`, so `0`; `lossless`: 3040 is `6` alone, 3000 having none); one site category is
        // asked as it is, none or several as `0`.
        let mut cats = self.caps.map.tracker_categories(&q.categories);
        for &c in q.categories.iter().filter(|&&c| c < 100_000 && c % 1000 != 0) {
            let parent = dredgr_engine::categories::parent(c);
            for m in self.caps.map.mappings.iter().filter(|m| m.standard == parent) {
                if !cats.contains(&m.tracker) {
                    cats.push(m.tracker.clone());
                }
            }
        }
        let cat = match cats.as_slice() {
            [one] => one.as_str(),
            _ => "0",
        };
        let mut query = String::new();
        push_pair(&mut query, "cat", cat);
        push_pair(&mut query, "search", &search);
        push_pair(&mut query, "options", options);
        Some(format!("{}/torrents.php?{query}", self.base.trim_end_matches('/')))
    }
}

impl Tracker for BitHdtv {
    caps_and_base!();
    fn search<'a>(&'a self, session: &'a mut Session, query: &'a Query, clock: Clock<'a>) -> TrackerRun<'a> {
        single::search(self, SPEC.name, session, query, clock)
    }

    fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> Option<TrackerRun<'a>> {
        Some(TrackerRun::no_login(GrabRun::with_cookie(cookie_header(&self.cookie), link), session))
    }
}

impl OneRequest for BitHdtv {
    fn request(&self, q: &Query) -> Option<Request> {
        let mut request = single::get(self.search_url(q)?, "text/html");
        request.headers.push(("Cookie".into(), cookie_header(&self.cookie)));
        Some(request)
    }
    fn reads(&self, resp: &Response) -> bool {
        !matches!(resp.status, 429 | 500..=599)
    }
    fn read(&self, resp: Response, _: Urls<'_>, q: &Query, clock: &Clock<'_>) -> Result<Outcome, SearchError> {
        read(self, &decode(&resp.body), clock, &q.categories)
    }
}

selectors!("BitHDTV's";
    needseed: "#needseed",
    // `align`'s value in any case, as HTML has it (observed `align-upper`).
    table: "table[align=center i] + br + table > tbody",
    password: "input[type=password]",
    title: "a",
    download: "a[href^=\"download.php\"]",
);

/// A row's date, `yyyy-MM-ddHH:mm:ss` (the cell's text, its date and time run together).
fn date_format() -> &'static DateFormat {
    static F: std::sync::OnceLock<DateFormat> = std::sync::OnceLock::new();
    F.get_or_init(|| DateFormat::new("yyyy-MM-ddHH:mm:ss").expect("BitHDTV's date format compiles"))
}

/// The page's releases, in the site's order.
fn read(t: &BitHdtv, text: &str, clock: &Clock<'_>, requested: &[u32]) -> Result<Outcome, SearchError> {
    let mut doc = Document::parse(text);
    let sel = selectors();
    for n in sel.needseed.select_all(&doc, DOCUMENT) {
        doc.detach(n);
    }
    let Some(body) = sel.table.select_first(&doc, DOCUMENT) else {
        // No results table: a login form is a refused cookie (EXPLAINED `bithdtv-cookie-refused`;
        // Prowlarr: no releases); any other page has none.
        if sel.password.select_first(&doc, DOCUMENT).is_some() {
            return Err(SearchError::Response(REFUSED.into()));
        }
        return Ok(Outcome::default());
    };
    let rows: Vec<NodeId> = doc.element_children(body).skip(1).collect();
    let mut releases = Releases::default();
    releases.reserve(rows.len(), 256);
    let mut tally = Rows::default();
    let mut seen = std::collections::HashSet::new();
    for &row in &rows {
        if let Some(Some((release, peers))) = tally.count(torrent(t, &doc, row, clock, requested, &mut seen))? {
            releases.push_with_peers(&release, peers);
        }
    }
    tally.end(releases)
}

fn torrent(
    t: &BitHdtv,
    doc: &Document,
    row: NodeId,
    clock: &Clock<'_>,
    requested: &[u32],
    seen: &mut std::collections::HashSet<String>,
) -> Result<Option<(Release, Option<u64>)>, SearchError> {
    let sel = selectors();
    let missing = |what: &str| SearchError::Row(format!("a row without its {what}"));
    let cells: Vec<NodeId> = doc.element_children(row).collect();
    let cell = |i: usize| cells.get(i).copied().ok_or_else(|| missing("cells"));
    let link = sel.title.select_first(doc, cell(2)?).ok_or_else(|| missing("title link"))?;
    let href = doc.attr(link, "href").ok_or_else(|| missing("details link"))?;
    // An absolute link as written; a relative details link read against the site's address
    // (EXPLAINED `bithdtv-relative-details-link`; Prowlarr fails the search, or links
    // `file:///..`); another relative link (the download link first: `title-download-first`) is
    // no details link (Prowlarr fails the search).
    let href = net_trim(href);
    let details = if href.contains("://") {
        href.to_string()
    } else if href.contains("details.php") {
        dredgr_engine::release::resolve_url(&t.base, href)
    } else {
        return Err(SearchError::Row(format!("a title link that is not a details link: {href:?}")));
    };
    // A torrent listed twice is one release (the first kept).
    if !seen.insert(details.clone()) {
        return Ok(None);
    }
    let files = count(&doc.text(cell(3)?))?;
    let grabs = count(&doc.text(cell(7)?))?;
    let file = sel
        .download
        .select_first(doc, row)
        .and_then(|a| doc.attr(a, "href"))
        .ok_or_else(|| missing("download link"))?;
    let download = format!("{}{file}", t.base);
    let cat = doc.element_children(cell(1)?).next().ok_or_else(|| missing("category link"))?;
    let cat = doc.attr(cat, "href").ok_or_else(|| missing("category link"))?;
    let category = query_value(cat, "cat").unwrap_or("");
    let date = doc.text(cell(5)?);
    let date = net_trim(&date);
    let published = date_format()
        .parse(date, clock)
        .map_err(|_| SearchError::Row(format!("a date that cannot be read: {date:?}")))?;
    let size = dredgr_engine::release::parse_size(&doc.text(cell(6)?)).map_err(|e| SearchError::Row(e.to_string()))?;
    let seeders = count(net_trim(&doc.text(cell(8)?)))?;
    let leechers = count(net_trim(&doc.text(cell(9)?)))?;
    let (down, up) = match doc.attr(row, "bgcolor") {
        Some("#DDDDDD") => (1.0, 2.0),
        Some("#FFFF99") => (0.0, 1.0),
        Some("#CCFF99") => (0.0, 2.0),
        _ => (1.0, 1.0),
    };
    // A link without a title is no release (Prowlarr drops it).
    let Some(title) = doc.attr(link, "title").filter(|t| !t.trim().is_empty()) else {
        return Ok(None);
    };
    let categories = categories(category);
    if !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    let release = Release {
        title: title.to_string(),
        guid: Some(details.clone()),
        details: Some(details),
        download: Some(download),
        categories,
        size: Some(size),
        files: Some(files),
        grabs: Some(grabs),
        seeders: Some(seeders),
        leechers: Some(leechers),
        published,
        download_volume_factor: Some(down),
        upload_volume_factor: Some(up),
        minimum_ratio: Some(MINIMUM_RATIO),
        minimum_seed_time: Some(MINIMUM_SEED_TIME),
        ..Release::default()
    };
    Ok(Some((release, Some(seeders + leechers))))
}

/// A site category's standard and custom categories.
fn categories(id: &str) -> Vec<u32> {
    CATEGORIES
        .iter()
        .filter(|(tracker, ..)| tracker.eq_ignore_ascii_case(id))
        .flat_map(|&(tracker, standard, _)| [standard, custom_id(tracker)])
        .collect()
}
