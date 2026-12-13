//! NorBits, a Norwegian general tracker, whose protocol Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/NorBits.cs` speaks (read as data, the custom-code rule); no page of the
//! site could be read without an account. Checked against Prowlarr in the mock: goldens
//! `native/norbits.json` and `norbits-clock.json` (`cargo xt compare native norbits`), replayed
//! by `compare_native::replay`.
//!
//! - Login: `GET <base>` and `GET <base>login.php` (the site's checks want both visits, their
//!   cookies kept), then `POST <base>takelogin.php` with `username`, `password`, `code` (the 2FA
//!   code), `logout=no` and `returnto=/`, redirects followed; logged in when the form's answers
//!   set a `uid` cookie, otherwise "Login failed".
//! - Search: `GET <base>browse.php?search=<term>&incldead=1&fullsearch=<0|1>&scenerelease=0`, an
//!   IMDb id (movies) `imdbsearch=<tt..>` instead of `search`; `&FL=1` for free leech only;
//!   `&main_cat[]=<id>` for every site category asked, the brackets as they are. One page, no
//!   paging. A page without `logout.php` is a session ended: log in, ask once more.
//! - Answer ([`read`]): the rows of `#torrentTable > tbody > tr` but the first (the header),
//!   cells by position; the title the details link's `title`, genres from `span.genres`, the
//!   IMDb id from a link to it, free leech from an image's `title`; ratio 1 and 48 h.
//! - Differences: see `SPEC.declared` and `verify/EXPLAINED.toml` (`norbits-*`).

use crate::formlogin::{self, FormLogin, SearchRedirect, Site, releases_of};
use crate::shared::{count, net_trim};
use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::css::Selector;
use dredgr_engine::date::{Clock, DateFormat};
use dredgr_engine::html::{DOCUMENT, Document, NodeId};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::Release;
use dredgr_engine::search::{Method, Outcome, Query, Request, SearchError, SearchType};

use crate::{Session, Setting, Spec, Tracker, TrackerRun, push_pair, term};

const SETTINGS: &[Setting] = &[
    Setting::USERNAME,
    Setting::PASSWORD,
    Setting::text(
        "twoFactorAuthCode",
        "2FA code",
        "Only fill in the <b>2FA code</b> box if you have enabled <b>2FA</b> on the NorBits Web Site. Otherwise just leave it empty.",
        false,
    ),
    Setting::checkbox("useFullSearch", "Use Full Search", "Use Full Search from Site"),
    Setting::checkbox("freeLeechOnly", "FreeLeech Only", "Search FreeLeech torrents only"),
];

pub const SPEC: Spec = Spec {
    id: "norbits",
    name: "NorBits",
    implementation: "NorBits",
    description: "NorBits is a Norwegian Private site for MOVIES / TV / GENERAL",
    language: "nb-NO",
    links: &["https://norbits.net/"],
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-login-first",
        "native-force-save",
        "rows-left-out",
        "norbits-not-a-results-page",
        "norbits-links",
        "norbits-blank-snatches",
    ],
    ..Spec::DEFAULT
};

/// Prowlarr's spacing between requests to the site.
pub const SPACING: Duration = Duration::from_secs(2);

/// The site's categories: its id (the value of `main_cat[]`), the standard category, its name
/// (Prowlarr's mapping, in its order: a parent asked sends its children's ids in this order).
/// Prowlarr's keys are the whole `main_cat[]=<id>`: the custom categories are of those.
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("1", 2000, "Filmer"),
    ("2", 5000, "TV"),
    ("3", 4000, "Programmer"),
    ("4", 1000, "Spill"),
    ("5", 3000, "Musikk"),
    ("6", 7000, "Tidsskrift"),
    ("7", 3030, "Lydbøker"),
    ("8", 3020, "Musikkvideoer"),
    ("40", 3050, "Podcasts"),
];

/// Logged in when one of the form's answers sets a `uid` cookie. A search's redirect is read as
/// a page; one without the menu's logout link is a session ended (observed `login`, `renewed`,
/// `logged-out`), right after a login one neither logged in nor holding the results fails
/// (EXPLAINED `norbits-not-a-results-page`; Prowlarr: no releases).
const SITE: Site = Site {
    session_cookie: Some("uid"),
    search_redirect: SearchRedirect::Page,
    ..Site::new("NorBits", b"logout.php", b"torrentTable")
};
/// What the login says when no session cookie came (Prowlarr's words).
const FAILED: &str = "Login failed";

fn key(id: &str) -> String {
    format!("main_cat[]={id}")
}

#[derive(Debug)]
pub struct NorBits {
    pub(crate) base: String,
    username: String,
    password: String,
    code: String,
    full_search: bool,
    freeleech: bool,
    pub(crate) caps: Caps,
}

impl NorBits {
    /// Both credentials required (Prowlarr's validator, `UserPassTorrentBaseSettings`: checked
    /// by the [`Spec`]).
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> NorBits {
        let mappings = CATEGORIES
            .iter()
            .map(|&(id, standard, desc)| Mapping {
                tracker: id.into(),
                standard,
                custom: Some(custom_id(&key(id))),
                desc: Some(desc.into()),
                default: false,
            })
            .collect();
        let caps = Caps {
            search: Mode { params: vec!["q"] },
            tv: Mode { params: vec!["q", "season", "ep"] },
            movie: Mode { params: vec!["q", "imdbid"] },
            music: Mode { params: vec!["q"] },
            book: Mode { params: vec!["q"] },
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        NorBits {
            base,
            username: get("username").to_string(),
            password: get("password").to_string(),
            code: get("twoFactorAuthCode").to_string(),
            full_search: get("useFullSearch") == "true",
            freeleech: get("freeLeechOnly") == "true",
            caps,
        }
    }
}

impl FormLogin for NorBits {
    /// The search's address; none when the site is not asked (a category it does not have).
    fn search_url(&self, q: &Query) -> Option<String> {
        if !self.caps.mode(q.kind).available() || self.caps.answers_empty(q) {
            return None;
        }
        // An id of more than eight digits is not asked (observed `movie-imdb-long`: Prowlarr
        // sends the search without it).
        let imdb = match q.kind {
            SearchType::Tv | SearchType::Movie => q
                .imdbid
                .as_deref()
                .and_then(term::imdb_number)
                .filter(|&n| n < 100_000_000)
                .map(|n| format!("tt{n:07}")),
            _ => None,
        };
        let mut query = String::new();
        match imdb {
            Some(id) => {
                query.push_str("imdbsearch=");
                query.push_str(&id);
            }
            None => {
                let words = term::sanitized(q.q.as_deref().unwrap_or(""));
                let term = match q.kind {
                    SearchType::Tv => {
                        format!("{} {}", words.trim(), crate::avistaz::episode_term(q, false)).trim().to_string()
                    }
                    _ => words.trim().to_string(),
                };
                push_pair(&mut query, "search", &term);
            }
        }
        push_pair(&mut query, "incldead", "1");
        push_pair(&mut query, "fullsearch", if self.full_search { "1" } else { "0" });
        push_pair(&mut query, "scenerelease", "0");
        if self.freeleech {
            push_pair(&mut query, "FL", "1");
        }
        for c in self.caps.map.tracker_categories(&q.categories) {
            query.push_str("&main_cat[]=");
            query.push_str(&c);
        }
        Some(format!("{}/browse.php?{query}", self.base.trim_end_matches('/')))
    }

    /// The home page, then the login page.
    fn landing(&self, n: u8) -> Option<String> {
        match n {
            0 => Some(self.base.clone()),
            1 => Some(format!("{}/login.php", self.base.trim_end_matches('/'))),
            _ => None,
        }
    }

    /// The login's form, the cookies so far sent.
    fn form(&self, session: &Session, _: &str) -> Request {
        let mut body = String::new();
        push_pair(&mut body, "username", &self.username);
        push_pair(&mut body, "password", &self.password);
        push_pair(&mut body, "code", &self.code);
        push_pair(&mut body, "logout", "no");
        push_pair(&mut body, "returnto", "/");
        let root = self.base.trim_end_matches('/');
        let mut headers = vec![
            ("Content-Type".into(), "application/x-www-form-urlencoded".into()),
            ("Referer".into(), format!("{root}/login.php")),
        ];
        if let Some(c) = session.header() {
            headers.push(("Cookie".to_string(), c));
        }
        Request { method: Method::Post, url: format!("{root}/takelogin.php"), headers, body: Some(body) }
    }

    fn rejected(&self, _: &str) -> String {
        FAILED.into()
    }

    /// The table's rows but the first (its header).
    fn read(&self, page: &str, clock: &Clock<'_>, requested: &[u32]) -> Result<Outcome, SearchError> {
        let doc = Document::parse(page);
        let rows = selectors().rows.select_all(&doc, DOCUMENT);
        releases_of(rows.get(1..).unwrap_or_default(), |row| torrent(self, &doc, row, clock, requested))
    }
}

impl Tracker for NorBits {
    caps_and_base!();
    fn search<'a>(&'a self, session: &'a mut Session, query: &'a Query, clock: Clock<'a>) -> TrackerRun<'a> {
        formlogin::search(self, &SITE, session, query, clock)
    }

    fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> Option<TrackerRun<'a>> {
        Some(TrackerRun::no_login(formlogin::grab(&self.base, link), session))
    }
}

selectors!("NorBits'";
    rows: "#torrentTable > tbody > tr",
    details: "td:nth-of-type(2) > a[href*=\"details.php?id=\"]",
    download: "td:nth-of-type(2) > a[href*=\"download.php?id=\"]",
    category: "td:nth-of-type(1) a[href*=\"main_cat[]\"]",
    date: "td:nth-of-type(5)",
    size: "td:nth-of-type(7)",
    files: "td:nth-of-type(3) > a",
    grabs: "td:nth-of-type(8)",
    seeders: "td:nth-of-type(9)",
    leechers: "td:nth-of-type(10)",
    genres: "span.genres",
    imdb: "a[href*=\"imdb.com/title/tt\"]",
    free: "img[title=\"100% freeleech\"]",
    half: "img[title=\"Halfleech\"]",
    ninety: "img[title=\"90% Freeleech\"]",
);

/// A row's date, `yyyy-MM-ddHH:mm:ss` (the cell's text, its date and time run together).
fn date_format() -> &'static DateFormat {
    static F: std::sync::OnceLock<DateFormat> = std::sync::OnceLock::new();
    F.get_or_init(|| DateFormat::new("yyyy-MM-ddHH:mm:ss").expect("NorBits' date format compiles"))
}

fn torrent(
    t: &NorBits,
    doc: &Document,
    row: NodeId,
    clock: &Clock<'_>,
    requested: &[u32],
) -> Result<Option<(Release, Option<u64>)>, SearchError> {
    let sel = selectors();
    let missing = |what: &str| SearchError::Row(format!("a row without its {what}"));
    let text = |s: &Selector, what: &str| s.select_first(doc, row).map(|c| doc.text(c)).ok_or_else(|| missing(what));
    let details = sel.details.select_first(doc, row).ok_or_else(|| missing("details link"))?;
    let title =
        doc.attr(details, "title").map(net_trim).filter(|t| !t.is_empty()).ok_or_else(|| missing("title"))?.to_string();
    let href = doc.attr(details, "href").unwrap_or("");
    let file = sel
        .download
        .select_first(doc, row)
        .and_then(|a| doc.attr(a, "href"))
        .ok_or_else(|| missing("download link"))?;
    let date = text(&sel.date, "date")?;
    let date = net_trim(&date);
    let published = date_format()
        .parse(date, clock)
        .map_err(|_| SearchError::Row(format!("a date that cannot be read: {date:?}")))?;
    let size = dredgr_engine::release::parse_size(net_trim(&text(&sel.size, "size")?))
        .map_err(|e| SearchError::Row(e.to_string()))?;
    let seeders = count(net_trim(&text(&sel.seeders, "seeders")?))?;
    let leechers = count(net_trim(&text(&sel.leechers, "leechers")?))?;
    let files = count(net_trim(&text(&sel.files, "files")?))?;
    // The snatches: the cell's first node (`40<br>times`); an empty cell is a count not known
    // (EXPLAINED `norbits-blank-snatches`; Prowlarr fails the page).
    let grabs_cell = sel.grabs.select_first(doc, row).ok_or_else(|| missing("snatches"))?;
    let grabs = match doc.children(grabs_cell).next() {
        Some(first) => Some(count(net_trim(&doc.text(first)))?),
        None => None,
    };
    let categories = sel
        .category
        .select_first(doc, row)
        .and_then(|a| doc.attr(a, "href"))
        .and_then(main_cat)
        .map(categories)
        .unwrap_or_default();
    if !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    let genres = sel
        .genres
        .select_first(doc, row)
        .map(|g| doc.text(g))
        .filter(|g| !g.is_empty())
        .map(|g| net_trim(&g).replace('\u{a0}', " ").replace(['(', ')'], "").replace(" | ", ","));
    let genre_list: Vec<&str> =
        genres.as_deref().map(|g| g.split(',').map(str::trim).filter(|x| !x.is_empty()).collect()).unwrap_or_default();
    let imdb =
        sel.imdb.select_first(doc, row).and_then(|a| doc.attr(a, "href")).and_then(|h| {
            crate::nebulance::imdb_id(h.trim_end_matches('/').rsplit('/').next().unwrap_or("")).flatten()
        });
    let down = if sel.free.select_first(doc, row).is_some() {
        0.0
    } else if sel.half.select_first(doc, row).is_some() {
        0.5
    } else if sel.ninety.select_first(doc, row).is_some() {
        0.1
    } else {
        1.0
    };
    // Links read against the site's address, as a browser on the page reads them (EXPLAINED
    // `norbits-links`).
    let details = dredgr_engine::release::resolve_url(&t.base, net_trim(href));
    let download = dredgr_engine::release::resolve_url(&t.base, net_trim(file));
    let release = Release {
        title,
        guid: Some(details.clone()),
        details: Some(details),
        download: Some(download),
        description: genres.clone(),
        genre: (!genre_list.is_empty()).then(|| genre_list.join(", ")),
        categories,
        size: Some(size),
        files: Some(files),
        grabs,
        seeders: Some(seeders),
        leechers: Some(leechers),
        published,
        imdb,
        download_volume_factor: Some(down),
        upload_volume_factor: Some(1.0),
        minimum_ratio: Some(1.0),
        minimum_seed_time: Some(172_800),
        ..Release::default()
    };
    Ok(Some((release, Some(seeders + leechers))))
}

/// The site category of a category link: the first `main_cat[]=` of its query (the name in any
/// case, as Prowlarr reads it).
fn main_cat(href: &str) -> Option<&str> {
    let query = href.rsplit_once('?')?.1;
    query
        .split('&')
        .map(str::trim)
        .find(|p| p.len() >= 11 && p[..11].eq_ignore_ascii_case("main_cat[]="))
        .map(|p| &p[11..])
}

/// A site category's standard and custom categories.
fn categories(id: &str) -> Vec<u32> {
    CATEGORIES
        .iter()
        .filter(|(c, ..)| c.eq_ignore_ascii_case(id))
        .flat_map(|&(c, standard, _)| [standard, custom_id(&key(c))])
        .collect()
}

#[cfg(test)]
mod tests {
    use dredgr_engine::login::Session;

    use super::NorBits;
    use crate::formlogin::FormLogin;

    #[test]
    fn the_login_form_sends_the_cookies_so_far() {
        let t = NorBits::new("https://norbits.net/".into(), |_| "x");
        let req = t.form(&Session::from_cookies(vec![("PHPSESSID".into(), "l-1".into())]), "");
        assert!(req.headers.contains(&("Cookie".to_string(), "PHPSESSID=l-1".to_string())));
        assert!(t.form(&Session::new(), "").headers.iter().all(|(k, _)| k != "Cookie"));
    }
}
