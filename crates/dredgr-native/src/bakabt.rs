//! BakaBT, whose protocol Prowlarr 2.7.0.5723's `Indexers/Definitions/BakaBT.cs` speaks
//! (read as data, the custom-code rule); no page of the site could be read without an account.
//! Checked against Prowlarr in the mock: goldens `native/bakabt.json` and `bakabt-clock.json`
//! (`cargo xt compare native bakabt`), replayed by `compare_native::replay`.
//!
//! - Login: `GET login.php` for the form's `loginKey` and the page's cookies, then `POST
//!   login.php` with `loginKey` (when the page has one), `username`, `password`,
//!   `returnto=/index.php` and those cookies, redirects followed; an answer holding `loginForm`
//!   is refused with the page's `#loginError` or `.error` text.
//! - Search: `GET browse.php?only=0[&hentai=1]&incomplete=1&lossless=1&hd=1&multiaudio=1&bonus=1
//!   &reorder=1&q=<term>` with the session's cookies; the term cleaned, a trailing episode
//!   number (` 12`, ` E12`) cut. A page holding `loginForm` logs in and asks once more.
//! - Answer: `.torrents tr.torrent, .torrents tr.torrent_alt`; a row's category by its icon's
//!   `title` (a row without one keeps the one above it); one release per name of the title's
//!   `Romaji | English` part (the Romaji one only with `addRomajiTitle`), `Season 1` added with
//!   `appendSeason`; dates `dd MMM 'yy`, `Today`, `Yesterday`.
//! - Grab: the release's page with the session, then its `.download_link`.

use crate::shared::{net_trim, request_url};
use std::time::Duration;

use dredgr_engine::date::{Clock, DateFormat, Timestamp};
use dredgr_engine::html::{DOCUMENT, Document, Kind, NodeId};
use dredgr_engine::login::Session;
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Grabbed, Method, Outcome, Query, Request, Response, SearchError, Step};

use crate::forumlogin::{self, Forum, ForumLogin, ListRedirects, MAX_REDIRECTS, Reading};
use crate::{Rows, Setting, Spec, Steps, Tracker, TrackerRun, push_pair, term};

const SETTINGS: &[Setting] = &[
    Setting::USERNAME,
    Setting::PASSWORD,
    Setting::checkbox("freeleechOnly", "Freeleech Only", "Show freeleech torrents only"),
    Setting::checkbox("addRomajiTitle", "Add Romaji Title", "Add releases for Romaji Title"),
    Setting::checkbox("appendSeason", "Append Season", "Append Season for Sonarr Compatibility"),
    Setting::checkbox("adultContent", "Adult Content", "Allow Adult Content (Must be enabled in BakaBT settings)"),
];

pub const SPEC: Spec = Spec {
    id: "bakabt",
    name: "BakaBT",
    implementation: "BakaBT",
    description: "Anime Community",
    links: &["https://bakabt.me/"],
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-login-first",
        "native-5xx-asked-again",
        "native-force-save",
        "native-add-empty",
        "rows-left-out",
        "bakabt-out-of-range",
    ],
    ..Spec::DEFAULT
};

const FORUM: Forum = Forum {
    name: "BakaBT",
    encoding: "utf-8",
    guest: Some("login.php"),
    login: "login.php",
    login_referer: false,
    logged_in: |_, _, page| !page.contains("loginForm"),
    login_2xx: true,
    redirect_300: false,
    list_redirects: ListRedirects::Follow,
    relogin_failing: true,
    asks_5xx: 1,
    list_cookies: false,
    newest_first: false,
};

/// Least time between two requests: Prowlarr's default (BakaBT sets none of its own).
pub const SPACING: Duration = Duration::from_secs(2);

/// What the caps offer.
const PAGE: u32 = 100;

/// The site's categories: its id, the standard category and its name, in Prowlarr's order.
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("1", 5070, "Anime Series"),
    ("2", 5070, "OVA"),
    ("3", 3050, "Soundtrack"),
    ("4", 7030, "Manga"),
    ("5", 2000, "Anime Movie"),
    ("6", 5050, "Live Action"),
    ("7", 7050, "Artbook"),
    ("8", 3020, "Music Video"),
    ("9", 7020, "Light Novel"),
];

/// A row's category when its icon names none Prowlarr maps: TV/Anime.
const DEFAULT_CATEGORY: u32 = 5070;

/// The torrent's minimum seed time Prowlarr states (48 hours), with a ratio of 1.
const SEED_TIME: u64 = 172_800;

#[derive(Debug)]
pub struct BakaBt {
    pub(crate) base: String,
    username: String,
    password: String,
    freeleech_only: bool,
    romaji: bool,
    append_season: bool,
    adult: bool,
    pub(crate) caps: Caps,
}

impl BakaBt {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> BakaBt {
        let caps = Caps {
            limits: Some((PAGE, PAGE)),
            search: Mode { params: vec!["q"] },
            tv: Mode { params: vec!["q", "season", "ep"] },
            movie: Mode { params: vec!["q"] },
            music: Mode { params: vec!["q"] },
            book: Mode { params: vec!["q"] },
            map: crate::category_map(CATEGORIES),
            ..Caps::default()
        };
        let on = |n: &str| get(n) == "true";
        BakaBt {
            base,
            username: get("username").to_string(),
            password: get("password").to_string(),
            freeleech_only: on("freeleechOnly"),
            romaji: on("addRomajiTitle"),
            append_season: on("appendSeason"),
            adult: on("adultContent"),
            caps,
        }
    }

    /// The search's address; none when the site is not asked (a parameter the caps lack).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        let words = term::sanitized(q.q.as_deref().unwrap_or(""));
        let term = cut_episode(words.trim());
        let mut url = format!("{}browse.php?only=0", self.base);
        if self.adult {
            url.push_str("&hentai=1");
        }
        url.push_str("&incomplete=1&lossless=1&hd=1&multiaudio=1&bonus=1&reorder=1");
        push_pair(&mut url, "q", term);
        Some(url)
    }

    /// A link of the page as Prowlarr makes it: the base and the `href` as written.
    fn link(&self, href: &str) -> String {
        format!("{}{href}", self.base)
    }
}

impl Tracker for BakaBt {
    caps_and_base!();
    fn search<'a>(&'a self, session: &'a mut Session, query: &'a Query, clock: Clock<'a>) -> TrackerRun<'a> {
        forumlogin::search(self, &FORUM, session, query, clock)
    }
    // The release's page with the session, then its file (observed `rows`).
    fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> Option<TrackerRun<'a>> {
        Some(TrackerRun::no_login(
            GrabRun { t: self, url: request_url(link), hops: 0, page: true, waiting: false, result: None },
            session,
        ))
    }
}

/// The term without a trailing episode number: the first match of Prowlarr's
/// `.*(?=\s(?:[Ee]\d+|\d+)$)` (.NET's: `\d` and `\s` of every script, `$` also before a last
/// line break, `.` not across one), or the term when none.
fn cut_episode(term: &str) -> &str {
    static EP: std::sync::OnceLock<dredgr_engine::regex::Regex> = std::sync::OnceLock::new();
    let ep =
        EP.get_or_init(|| dredgr_engine::regex::Regex::new(r".*(?=\s(?:[Ee]\d+|\d+)$)").expect("the pattern compiles"));
    match ep.captures(term) {
        Ok(Some(c)) => c.get(0).unwrap_or(term),
        _ => term,
    }
}

impl ForumLogin for BakaBt {
    fn search_requests(&self, q: &Query) -> Vec<Request> {
        let url = self.search_url(q);
        url.into_iter().map(|url| Request { method: Method::Get, url, headers: Vec::new(), body: None }).collect()
    }
    /// The login page's key when it has one, the credentials as given.
    fn login_fields(&self, guest: &str) -> Vec<(&'static str, String)> {
        let doc = Document::parse(guest);
        let key = selectors().key.select_first(&doc, DOCUMENT).map(|n| doc.attr(n, "value").unwrap_or("").to_string());
        let mut fields: Vec<_> = key.map(|k| ("loginKey", k)).into_iter().collect();
        fields.push(("username", self.username.clone()));
        fields.push(("password", self.password.clone()));
        fields.push(("returnto", "/index.php".into()));
        fields
    }
    fn rejected(&self, page: &str) -> String {
        let doc = Document::parse(page);
        let message = selectors().error.select_first(&doc, DOCUMENT).map(|n| doc.text(n).trim().to_string());
        message.unwrap_or_else(|| "Unknown error message, please report.".into())
    }
    fn read(&self, r: Reading<'_, '_>) -> Result<(), SearchError> {
        read(self, r.page, r.clock, r.tally, r.out)
    }
}

selectors!("BakaBT's";
    rows: ".torrents tr.torrent, .torrents tr.torrent_alt",
    title: "a.title, a.alt_title",
    cat: "td.category span",
    tags: "span.tags",
    free: "span.freeleech",
    peers: ".peers",
    peer_links: ".peers a",
    size: ".size",
    added: ".added",
    key: "input[name=\"loginKey\"]",
    error: "#loginError, .error",
    download: ".download_link",
);

/// .NET's `int.Parse` (spaces around, a sign); none when it would throw.
fn int(text: &str) -> Option<i64> {
    crate::lenient::parse_int32(text).map(i64::from)
}

/// The page's rows (one per name of each), in the site's order.
fn read(
    t: &BakaBt,
    text: &str,
    clock: &Clock<'_>,
    tally: &mut Rows,
    out: &mut Vec<(Release, u64)>,
) -> Result<(), SearchError> {
    let sel = selectors();
    let doc = Document::parse(text);
    let mut current = vec![DEFAULT_CATEGORY];
    for row in sel.rows.select_all(&doc, DOCUMENT) {
        let free = sel.free.select_first(&doc, row).is_some();
        if t.freeleech_only && !free {
            continue;
        }
        let Some(title_link) = sel.title.select_first(&doc, row) else { continue };
        if let Some(cat) =
            sel.cat.select_first(&doc, row).and_then(|c| doc.attr(c, "title")).filter(|c| !c.trim().is_empty())
        {
            let mut out = Vec::new();
            t.caps.map.desc_categories_repeated(cat, &mut out);
            current = if out.is_empty() { vec![DEFAULT_CATEGORY] } else { out };
        }
        let made = row_releases(t, &doc, row, title_link, free, &current, clock);
        out.extend(tally.count(made)?.into_iter().flatten());
    }
    Ok(())
}

/// A row's releases (one per name) and their peers.
fn row_releases(
    t: &BakaBt,
    doc: &Document,
    row: NodeId,
    title_link: NodeId,
    free: bool,
    categories: &[u32],
    clock: &Clock<'_>,
) -> Result<Vec<(Release, u64)>, SearchError> {
    let sel = selectors();
    let bad = |m: &str| SearchError::Row(m.to_string());
    let title = doc.text(title_link);
    let title = net_trim(&title);
    let split = title.find(['(', '[']).unwrap_or(title.len());
    let (series, info) = title.split_at(split);
    let mut names: Vec<&str> = series.split(" | ").filter(|n| !n.is_empty()).collect();
    if names.len() > 1 && !t.romaji {
        names.remove(0);
    }
    let description = sel.tags.select_first(doc, row).map(|n| doc.text(n));
    let guid = t.link(doc.attr(title_link, "href").unwrap_or(""));
    let links = sel.peer_links.select_all(doc, row);
    let first_link = links.first().ok_or_else(|| bad("a row without its peers' link"))?;
    let download = t.link(doc.attr(*first_link, "href").unwrap_or(""));
    let peers_cell = sel.peers.select_first(doc, row).ok_or_else(|| bad("a row without its peers"))?;
    let grabs_text = match doc.first_child(peers_cell).map(|c| doc.kind(c)) {
        Some(Kind::Text(s)) => s.to_string(),
        _ => return Err(bad("a row whose peers do not start with the grabs")),
    };
    let grabs_text = grabs_text.trim_end().trim_end_matches('/').trim_end().replace('k', "000");
    let grabs = int(&grabs_text).ok_or_else(|| bad(&format!("grabs {grabs_text:?} are not a number")))?;
    let seeders = int(&doc.text(*first_link)).ok_or_else(|| bad("seeders are not a number"))?;
    let leechers = links.get(1).map(|l| doc.text(*l)).ok_or_else(|| bad("a row without its leechers"))?;
    let leechers = int(&leechers).ok_or_else(|| bad("leechers are not a number"))?;
    let size = sel.size.select_first(doc, row).ok_or_else(|| bad("a row without its size"))?;
    let size = dredgr_engine::release::parse_size(&doc.text(size)).map_err(|e| SearchError::Row(e.to_string()))?;
    let added = sel.added.select_first(doc, row).ok_or_else(|| bad("a row without its date"))?;
    let published = date(&doc.text(added), clock)?;
    let mut out = Vec::with_capacity(names.len());
    for name in names {
        let mut title = net_trim(&format!("{name}{info}")).to_string();
        if t.append_season && !title.contains("Season") {
            let at = title.find(['(', '[']).unwrap_or(title.len());
            title.insert_str(at, " Season 1 ");
        }
        let release = Release {
            title,
            guid: Some(guid.clone()),
            details: Some(guid.clone()),
            download: Some(download.clone()),
            categories: categories.to_vec(),
            size: Some(size),
            grabs: Some(u64::try_from(grabs).unwrap_or(0)),
            seeders: Some(u64::try_from(seeders).unwrap_or(0)),
            published,
            download_volume_factor: Some(if free { 0.0 } else { 1.0 }),
            upload_volume_factor: Some(1.0),
            minimum_ratio: Some(1.0),
            minimum_seed_time: Some(SEED_TIME),
            description: description.clone(),
            ..Release::default()
        };
        out.push((release, u64::try_from(seeders + leechers).unwrap_or(0)));
    }
    Ok(out)
}

/// A row's date as Prowlarr reads it: `'` dropped, a one-digit day given its `0`; `today` and
/// `yesterday` (any case) now and a day before; else `dd MMM yy` exactly, at local midnight.
fn date(text: &str, clock: &Clock<'_>) -> Result<Timestamp, SearchError> {
    static FORMAT: std::sync::OnceLock<DateFormat> = std::sync::OnceLock::new();
    let mut t = text.replace('\'', "");
    if t.split(' ').next().is_some_and(|w| w.chars().count() == 1) {
        t.insert(0, '0');
    }
    if t.eq_ignore_ascii_case("yesterday") {
        return Ok(Timestamp(clock.now.0 - 86_400));
    }
    if t.eq_ignore_ascii_case("today") {
        return Ok(clock.now);
    }
    let f = FORMAT.get_or_init(|| DateFormat::new("dd MMM yy").expect("the format compiles"));
    f.parse(&t, clock).map_err(|e| SearchError::Row(e.to_string()))
}

/// A BakaBT grab: the release's page with the session, then the file its `.download_link`
/// names, redirects followed.
pub struct GrabRun<'a> {
    t: &'a BakaBt,
    url: String,
    hops: u32,
    /// The release's page is asked now (not yet the file).
    page: bool,
    waiting: bool,
    result: Option<Result<Grabbed, SearchError>>,
}

impl Steps for GrabRun<'_> {
    fn step(&mut self, session: &mut Session) -> Step {
        assert!(!self.waiting, "BakaBT: stepped while an answer is owed");
        match self.result.take() {
            None => {
                self.waiting = true;
                let headers = session.header().map(|c| vec![("Cookie".to_string(), c)]).unwrap_or_default();
                Step::Request(Request { method: Method::Get, url: self.url.clone(), headers, body: None })
            }
            Some(Ok(g)) => Step::Done(Ok(Outcome { releases: Releases::default(), grabbed: Some(g), unread: None })),
            Some(Err(e)) => Step::Done(Err(e)),
        }
    }

    fn feed(&mut self, _: &mut Session, resp: Response) {
        assert!(self.waiting, "BakaBT: an answer nobody asked for");
        self.waiting = false;
        if self.page {
            // The release's page: read only when 2xx, redirects not followed; none of its
            // failures backs the indexer off (observed `grab-details-*`, `login-grab`).
            let no_link = |why: String| Some(Err(SearchError::NoLink(why)));
            if !(200..=299).contains(&resp.status) {
                self.result = no_link(format!("the release's page answered HTTP {}", resp.status));
                return;
            }
            let page = String::from_utf8_lossy(&resp.body);
            let doc = Document::parse(&page);
            let href = selectors()
                .download
                .select_first(&doc, DOCUMENT)
                .and_then(|n| doc.attr(n, "href"))
                .filter(|h| !h.trim().is_empty());
            match href {
                Some(h) => {
                    self.url = request_url(&self.t.link(h));
                    self.page = false;
                }
                None => self.result = no_link("Unable to find download link.".into()),
            }
            return;
        }
        self.result = Some(match resp.status {
            300..=399 => {
                let Some(location) =
                    resp.header("location").map(str::trim).filter(|l| !l.is_empty()).map(str::to_string)
                else {
                    self.result = Some(Err(SearchError::Status(resp.status)));
                    return;
                };
                if location.len() > 7 && location[..7].eq_ignore_ascii_case("magnet:") {
                    // Not taken (observed `grab-file-magnet`: Prowlarr fails the grab and backs off).
                    Err(SearchError::Response("the site sent a magnet link where the torrent file was expected".into()))
                } else if self.hops >= MAX_REDIRECTS {
                    Err(SearchError::Redirects(format!("the site redirected the grab more than {MAX_REDIRECTS} times")))
                } else {
                    self.hops += 1;
                    self.url = dredgr_engine::release::resolve_url(&self.url, &location);
                    return;
                }
            }
            200..=299 => Ok(Grabbed::File(resp)),
            s => Err(SearchError::Status(s)),
        });
    }

    fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}
