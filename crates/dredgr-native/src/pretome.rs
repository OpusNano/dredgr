//! PreToMe, a ratioless 0day and general tracker, whose protocol Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/PreToMe.cs` speaks (read as data, the custom-code rule); no
//! page of the site could be read without an account. Checked against Prowlarr in the mock:
//! goldens `native/pretome.json` and `pretome-clock.json` (`cargo xt compare native pretome`),
//! replayed by `compare_native::replay`.
//!
//! - Login: `GET <base>login.php` for its cookies, then `POST <base>takelogin.php` with
//!   `username`, `password`, `login_pin`, `returnto` and `login` (ISO-8859-1), redirects followed;
//!   the session is the cookies, taken when the page holds `logout.php`; otherwise the red text
//!   of `table.body_table` is the error.
//! - Search: `GET <base>browse.php?st=1&search=<term>` (an IMDb id: `search=<tt..>&sd=1`), a
//!   `cat[]=<n>` for every site category asked, and with fewer than 7 tags `tags=<a,b>&tf=any`
//!   (none: `tags=&tf=all`). One page, no paging. A redirect or a page without `logout.php` is a
//!   session ended: log in, ask once more.
//! - Answer ([`read`]): ISO-8859-1 pages; the rows `table > tbody > tr.browse`, cells by
//!   position; the title the details link's `title`, the date an age (`3 hours<br>ago`); every
//!   release free (ratioless), ratio 0.75 and 60 h.
//! - Differences: see `SPEC.declared` and `verify/EXPLAINED.toml` (`pretome-*`).

use crate::formlogin::{self, FormLogin, SearchRedirect, Site, releases};
use crate::shared::{count_trimmed, decode, net_trim};
use std::borrow::Cow;
use std::time::Duration;

use dredgr_engine::css::Selector;
use dredgr_engine::date::Clock;
use dredgr_engine::html::{DOCUMENT, Document, Kind, NodeId};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::Release;
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError, SearchType};

use crate::{Session, Setting, Spec, Tracker, TrackerRun, push_pair, term};

const SETTINGS: &[Setting] = &[Setting::USERNAME, Setting::PASSWORD, Setting::password("pin", "Pin", "Site Pin", true)];

pub const SPEC: Spec = Spec {
    id: "pretome",
    name: "PreToMe",
    implementation: "PreToMe",
    description: "PreToMe is a ratioless 0Day/General tracker.",
    links: &["https://pretome.info/"],
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-login-first",
        "native-force-save",
        "rows-left-out",
        "pretome-not-a-results-page",
        "pretome-links",
        "libble-no-login-on-failure",
    ],
    ..Spec::DEFAULT
};

/// Prowlarr's spacing between requests to the site (its rate limit for PreToMe).
pub const SPACING: Duration = Duration::from_secs(2);

/// Tags asked at most: with more, none is sent (Prowlarr's limit, to spare the site).
const MAX_TAGS: usize = 6;

/// The site's categories: `cat[]=<n>` and its tag, the standard category, its name (Prowlarr's
/// mapping, in its order).
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("cat[]=22", 4000, "Applications"),
    ("cat[]=22&tags=Windows", 4010, "Applications/Windows"),
    ("cat[]=22&tags=MAC", 4030, "Applications/MAC"),
    ("cat[]=22&tags=Linux", 4000, "Applications/Linux"),
    ("cat[]=27", 7020, "Ebooks"),
    ("cat[]=4", 1000, "Games"),
    ("cat[]=4&tags=PC", 4050, "Games/PC"),
    ("cat[]=4&tags=RIP", 4050, "Games/RIP"),
    ("cat[]=4&tags=ISO", 4050, "Games/ISO"),
    ("cat[]=4&tags=XBOX360", 1050, "Games/XBOX360"),
    ("cat[]=4&tags=PS3", 1080, "Games/PS3"),
    ("cat[]=4&tags=Wii", 1030, "Games/Wii"),
    ("cat[]=4&tags=PSP", 1020, "Games/PSP"),
    ("cat[]=4&tags=GAMES-NSW", 1090, "Games/NSW"),
    ("cat[]=4&tags=NDS", 1010, "Games/NDS"),
    ("cat[]=4&tags=Xbox", 1040, "Games/Xbox"),
    ("cat[]=4&tags=NSW", 1090, "Games/NSW"),
    ("cat[]=4&tags=PS2", 1090, "Games/PS2"),
    ("cat[]=31", 8000, "Miscellaneous"),
    ("cat[]=31&tags=Ebook", 7020, "Miscellaneous/Ebook"),
    ("cat[]=31&tags=RARFiX", 8000, "Miscellaneous/RARFiX"),
    ("cat[]=19", 2000, "Movies"),
    ("cat[]=19&tags=x264", 2040, "Movies/x264"),
    ("cat[]=19&tags=720p", 2040, "Movies/720p"),
    ("cat[]=19&tags=XviD", 2030, "Movies/XviD"),
    ("cat[]=19&tags=BluRay", 2040, "Movies/BluRay"),
    ("cat[]=19&tags=DVDRiP", 2030, "Movies/DVDRiP"),
    ("cat[]=19&tags=1080p", 2040, "Movies/1080p"),
    ("cat[]=19&tags=DVD", 2030, "Movies/DVD"),
    ("cat[]=19&tags=DVDR", 2030, "Movies/DVDR"),
    ("cat[]=19&tags=WMV", 2000, "Movies/WMV"),
    ("cat[]=19&tags=CAM", 2000, "Movies/CAM"),
    ("cat[]=19&tags=2160p", 2045, "Movies/2160p"),
    ("cat[]=19&tags=DolbyVision", 2000, "Movies/DolbyVision"),
    ("cat[]=19&tags=x265", 2040, "Movies/x265"),
    ("cat[]=6", 3000, "Music"),
    ("cat[]=6&tags=MP3", 3010, "Music/MP3"),
    ("cat[]=6&tags=V2", 3010, "Music/V2"),
    ("cat[]=6&tags=FLAC", 3040, "Music/FLAC"),
    ("cat[]=6&tags=320kbps", 3010, "Music/320kbps"),
    ("cat[]=52", 5060, "Sport"),
    ("cat[]=52&tags=1080p", 5060, "Sport/1080p"),
    ("cat[]=52&tags=720p", 5060, "Sport/720p"),
    ("cat[]=52&tags=2160p", 5060, "Sport/2160p"),
    ("cat[]=7", 5000, "TV"),
    ("cat[]=7&tags=x264", 5040, "TV/x264"),
    ("cat[]=7&tags=720p", 5040, "TV/720p"),
    ("cat[]=7&tags=HDTV", 5040, "TV/HDTV"),
    ("cat[]=7&tags=XviD", 5030, "TV/XviD"),
    ("cat[]=7&tags=BluRay", 5040, "TV/BluRay"),
    ("cat[]=7&tags=DVDRiP", 5030, "TV/DVDRiP"),
    ("cat[]=7&tags=DVD", 5030, "TV/DVD"),
    ("cat[]=7&tags=Documentary", 5080, "TV/Documentary"),
    ("cat[]=7&tags=PDTV", 5030, "TV/PDTV"),
    ("cat[]=7&tags=HD-DVD", 5030, "TV/HD-DVD"),
    ("cat[]=7&tags=1080p", 5040, "TV/1080p"),
    ("cat[]=7&tags=2160p", 5045, "TV/2160p"),
    ("cat[]=7&tags=DolbyVision", 5045, "TV/DolbyVision"),
    ("cat[]=7&tags=x265", 5040, "TV/x265"),
    ("cat[]=51", 6000, "XXX"),
    ("cat[]=51&tags=XviD", 6030, "XXX/XviD"),
    ("cat[]=51&tags=DVDRiP", 6010, "XXX/DVDRiP"),
    ("cat[]=51&tags=1080p", 6040, "XXX/1080p"),
    ("cat[]=51&tags=2160p", 6045, "XXX/2160p"),
    ("cat[]=51&tags=720p", 6040, "XXX/720p"),
    ("cat[]=51&tags=VR180", 6070, "XXX/VR180"),
    ("cat[]=51&tags=x264", 6040, "XXX/x264"),
    ("cat[]=51&tags=x265", 6040, "XXX/x265"),
    ("cat[]=51&tags=XXX-VR180", 6070, "XXX/VR180"),
];

/// The login page's answer is not read, only its cookies kept. A redirect or a page without the
/// menu's logout link answering a search is a session ended; right after a login, a redirect or a
/// page neither logged in nor holding the results fails (EXPLAINED `pretome-not-a-results-page`;
/// Prowlarr: no releases).
const SITE: Site = Site {
    landing_checked: false,
    search_redirect: SearchRedirect::SessionEnded,
    results: None,
    ..Site::new("PreToMe", b"logout.php", b"")
};
/// What the login says without a reason on the page (Prowlarr's words).
const UNKNOWN: &str = "Unknown error message, please report.";

#[derive(Debug)]
pub struct PreToMe {
    pub(crate) base: String,
    username: String,
    password: String,
    pin: String,
    pub(crate) caps: Caps,
}

impl PreToMe {
    /// The three settings required (Prowlarr's validator: checked by the [`Spec`]).
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> PreToMe {
        let caps = Caps {
            search: Mode { params: vec!["q"] },
            tv: Mode { params: vec!["q", "season", "ep", "imdbid"] },
            movie: Mode { params: vec!["q", "imdbid"] },
            music: Mode { params: vec!["q"] },
            book: Mode { params: vec!["q"] },
            map: crate::category_map(CATEGORIES),
            ..Caps::default()
        };
        PreToMe {
            base,
            username: get("username").to_string(),
            password: get("password").to_string(),
            pin: get("pin").to_string(),
            caps,
        }
    }
}

impl FormLogin for PreToMe {
    /// The search's address; none when the site is not asked (a category it does not have).
    fn search_url(&self, q: &Query) -> Option<String> {
        if !self.caps.mode(q.kind).available() || self.caps.answers_empty(q) {
            return None;
        }
        let imdb = match q.kind {
            SearchType::Tv | SearchType::Movie => term::imdb(q),
            _ => None,
        };
        let mut query = String::new();
        push_pair(&mut query, "st", "1");
        match imdb {
            Some(id) => {
                push_pair(&mut query, "search", &id);
                push_pair(&mut query, "sd", "1");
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
        // Each mapping asked is `cat[]=<n>` and maybe `&tags=<tag>`: the site categories once
        // each in the mapping's order, the tags likewise.
        let asked = self.caps.map.tracker_categories(&q.categories);
        let (mut cats, mut tags): (Vec<&str>, Vec<&str>) = (Vec::new(), Vec::new());
        for tracker in &asked {
            let mut parts = tracker.split('&').map(|p| p.split_once('=').map_or("", |(_, v)| v));
            if let Some(cat) = parts.next()
                && !cats.contains(&cat)
            {
                cats.push(cat);
            }
            if let Some(tag) = parts.next()
                && !tags.contains(&tag)
            {
                tags.push(tag);
            }
        }
        for cat in cats {
            push_pair(&mut query, "cat[]", cat);
        }
        if tags.len() <= MAX_TAGS {
            push_pair(&mut query, "tags", &tags.join(","));
            push_pair(&mut query, "tf", if tags.is_empty() { "all" } else { "any" });
        }
        Some(format!("{}browse.php?{query}", self.base))
    }

    fn landing(&self, n: u8) -> Option<String> {
        (n == 0).then(|| format!("{}login.php", self.base))
    }

    /// The login's form, its values in ISO-8859-1 (Prowlarr's encoding for the site), with the
    /// login page's cookies.
    fn form(&self, session: &Session, _: &str) -> Request {
        let latin1 = dredgr_engine::encoding::lookup("iso-8859-1").expect("ISO-8859-1 is known");
        let mut body = String::new();
        for (k, v) in [
            ("username", self.username.as_str()),
            ("password", self.password.as_str()),
            ("login_pin", self.pin.as_str()),
            ("returnto", "%2F"),
            ("login", "Login"),
        ] {
            if !body.is_empty() {
                body.push('&');
            }
            body.push_str(k);
            body.push('=');
            latin1.push_url_encoded(v, &mut body);
        }
        let mut headers = vec![("Content-Type".into(), "application/x-www-form-urlencoded".into())];
        if let Some(c) = session.header() {
            headers.push(("Cookie".into(), c));
        }
        Request { method: Method::Post, url: format!("{}takelogin.php", self.base), headers, body: Some(body) }
    }

    fn text<'b>(&self, body: &'b [u8]) -> Cow<'b, str> {
        decode(body)
    }

    fn rejected(&self, page: &str) -> String {
        error_text(page)
    }

    /// Not a redirect, and a logged-in page or one with rows.
    fn is_answer(&self, resp: &Response, menu: bool, _: &Site) -> bool {
        !(300..400).contains(&resp.status)
            && (menu || selectors().rows.select_first(&Document::parse(&decode(&resp.body)), DOCUMENT).is_some())
    }

    fn read(&self, page: &str, clock: &Clock<'_>, requested: &[u32]) -> Result<Outcome, SearchError> {
        let doc = Document::parse(page);
        releases(&doc, &selectors().rows, |row| torrent(self, &doc, row, clock, requested))
    }
}

impl Tracker for PreToMe {
    caps_and_base!();
    fn search<'a>(&'a self, session: &'a mut Session, query: &'a Query, clock: Clock<'a>) -> TrackerRun<'a> {
        formlogin::search(self, &SITE, session, query, clock)
    }

    fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> Option<TrackerRun<'a>> {
        Some(TrackerRun::no_login(formlogin::grab(&self.base, link), session))
    }
}

selectors!("PreToMe's";
    error: "table.body_table font[color~=\"red\"]",
    rows: "table > tbody > tr.browse",
    details: "a[href^=\"details.php?id=\"]",
    download: "a[href^=\"download.php\"]",
    category: "td:nth-of-type(1) a[href^=\"browse.php\"]",
    files: "td:nth-of-type(4)",
    date: "td:nth-of-type(6)",
    size: "td:nth-of-type(8)",
    grabs: "td:nth-of-type(9)",
    seeders: "td:nth-of-type(10)",
    leechers: "td:nth-of-type(11)",
);

/// An element's inside as HTML, the way Prowlarr's `InnerHtml` writes it: text with `&`, `<`,
/// `>` and no-break spaces escaped, elements with their attributes (`"`, `&`, `<`, `>` and
/// no-break spaces escaped: AngleSharp 1.8.6 and later), void elements without an end tag.
fn inner_html(doc: &Document, id: NodeId, out: &mut String) {
    const VOID: &[&str] =
        &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr"];
    for child in doc.children(id) {
        match doc.kind(child) {
            Kind::Text(text) => {
                for c in text.chars() {
                    match c {
                        '&' => out.push_str("&amp;"),
                        '<' => out.push_str("&lt;"),
                        '>' => out.push_str("&gt;"),
                        '\u{a0}' => out.push_str("&nbsp;"),
                        c => out.push(c),
                    }
                }
            }
            Kind::Comment(text) => {
                out.push_str("<!--");
                out.push_str(text);
                out.push_str("-->");
            }
            Kind::Element => {
                let name = doc.name(child);
                out.push('<');
                out.push_str(name);
                for (k, v) in doc.attrs(child) {
                    out.push(' ');
                    out.push_str(k);
                    out.push_str("=\"");
                    for c in v.chars() {
                        match c {
                            '&' => out.push_str("&amp;"),
                            '"' => out.push_str("&quot;"),
                            '<' => out.push_str("&lt;"),
                            '>' => out.push_str("&gt;"),
                            '\u{a0}' => out.push_str("&nbsp;"),
                            c => out.push(c),
                        }
                    }
                    out.push('"');
                }
                out.push('>');
                if !VOID.contains(&name) {
                    inner_html(doc, child, out);
                    out.push_str("</");
                    out.push_str(name);
                    out.push('>');
                }
            }
            _ => {}
        }
    }
}

/// The age cell as Prowlarr reads it: its inside as HTML, each `<br>`, `<br/>` and `<br />` a
/// space (`\<br[\s]{0,1}[\/]{0,1}\>`), trimmed.
fn age(doc: &Document, cell: NodeId) -> String {
    let mut html = String::new();
    inner_html(doc, cell, &mut html);
    let html = html.replace("<br>", " ");
    net_trim(&html).to_string()
}

fn torrent(
    t: &PreToMe,
    doc: &Document,
    row: NodeId,
    clock: &Clock<'_>,
    requested: &[u32],
) -> Result<Option<(Release, Option<u64>)>, SearchError> {
    let sel = selectors();
    let missing = |what: &str| SearchError::Row(format!("a row without its {what}"));
    let text = |s: &Selector, what: &str| s.select_first(doc, row).map(|c| doc.text(c)).ok_or_else(|| missing(what));
    let details = sel.details.select_first(doc, row).ok_or_else(|| missing("details link"))?;
    // The `title` as it is (observed `title-spaces`: Prowlarr keeps its spaces); none or a
    // blank one is no release (`title-none`, `title-blank`: Prowlarr drops the row).
    let title = doc.attr(details, "title").unwrap_or("").to_string();
    if net_trim(&title).is_empty() {
        return Err(missing("title"));
    }
    let href = doc.attr(details, "href").unwrap_or("");
    let file = sel
        .download
        .select_first(doc, row)
        .and_then(|a| doc.attr(a, "href"))
        .ok_or_else(|| missing("download link"))?;
    let files = count_trimmed(&text(&sel.files, "files")?)?;
    let size = dredgr_engine::release::parse_size(net_trim(&text(&sel.size, "size")?))
        .map_err(|e| SearchError::Row(e.to_string()))?;
    let grabs = count_trimmed(&text(&sel.grabs, "snatches")?)?;
    let seeders = count_trimmed(&text(&sel.seeders, "seeders")?)?;
    let leechers = count_trimmed(&text(&sel.leechers, "leechers")?)?;
    // The category link's query after its last `?`, matched against the site's in any case
    // (observed `cat-upper`, `cat-two-marks`); none, or one the mapping lacks, is no category,
    // the row not asked for (`cat-none`, `cat-absolute`, `cat-encoded`: Prowlarr the same).
    let category = sel
        .category
        .select_first(doc, row)
        .and_then(|a| doc.attr(a, "href"))
        .and_then(|h| h.rsplit_once('?'))
        .map_or("", |(_, q)| q);
    let categories = crate::site_categories(CATEGORIES, category);
    if !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    let cell = sel.date.select_first(doc, row).ok_or_else(|| missing("date"))?;
    let age = age(doc, cell);
    let published = dredgr_engine::date::timeago(&age, clock)
        .map_err(|_| SearchError::Row(format!("an age that cannot be read: {age:?}")))?;
    // Links read against the site's address, as a browser on the page reads them (EXPLAINED
    // `pretome-links`; Prowlarr puts the site's address before them as they are).
    let details = dredgr_engine::release::resolve_url(&t.base, net_trim(href));
    let download = dredgr_engine::release::resolve_url(&t.base, net_trim(file));
    let release = Release {
        title,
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
        // Ratioless: nothing downloaded counts.
        download_volume_factor: Some(0.0),
        upload_volume_factor: Some(1.0),
        minimum_ratio: Some(0.75),
        minimum_seed_time: Some(216_000),
        ..Release::default()
    };
    Ok(Some((release, Some(seeders + leechers))))
}

/// The login page's reason: the red text of `table.body_table`, trimmed, or Prowlarr's words for
/// none.
fn error_text(page: &str) -> String {
    let doc = Document::parse(page);
    selectors()
        .error
        .select_first(&doc, DOCUMENT)
        .map_or_else(|| UNKNOWN.to_string(), |e| net_trim(&doc.text(e)).to_string())
}

#[cfg(test)]
mod tests {
    use dredgr_engine::html::Document;
    use dredgr_engine::login::Session;

    use super::{PreToMe, age};
    use crate::formlogin::FormLogin;

    #[test]
    fn the_login_form_sends_the_cookies_so_far() {
        let t = PreToMe::new("https://pretome.info/".into(), |_| "x");
        let req = t.form(&Session::from_cookies(vec![("PHPSESSID".into(), "l-1".into())]), "");
        assert!(req.headers.contains(&("Cookie".to_string(), "PHPSESSID=l-1".to_string())));
        assert!(t.form(&Session::new(), "").headers.iter().all(|(k, _)| k != "Cookie"));
    }

    #[test]
    fn the_age_is_the_cells_inside_as_html() {
        let doc = Document::parse(
            "<table><tr><td><span title=\"a<b>c &amp; d\">5&nbsp;hours</span><br>ago <i>1 < 2</i> &amp;</td></tr></table>",
        );
        let cell =
            dredgr_engine::css::Selector::new("td").unwrap().select_first(&doc, doc.root_element().unwrap()).unwrap();
        assert_eq!(
            age(&doc, cell),
            "<span title=\"a&lt;b&gt;c &amp; d\">5&nbsp;hours</span> ago <i>1 &lt; 2</i> &amp;"
        );
    }
}
