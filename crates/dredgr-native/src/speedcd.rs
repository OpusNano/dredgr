//! Speed.CD, a general tracker, whose protocol Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/SpeedCD.cs` speaks (read as data, the custom-code rule); no page of the
//! site could be read without an account. Checked against Prowlarr in the mock: goldens
//! `native/speedcd.json` and `speedcd-clock.json` (`cargo xt compare native speedcd`), replayed
//! by `compare_native::replay`.
//!
//! - Login, two steps, redirects followed: `POST <base>checkpoint/API` with `username`, answered
//!   with JSON whose escaped HTML holds the form's token (`name=\"a\" value=\"<token>\"`, taken
//!   as it is); then `POST <base>checkpoint/` with `pwd` and `a`, the first step's cookies sent.
//!   Logged in when the answer holds `/browse.php`; otherwise `Wrong Captcha!` or the first
//!   `h5` is the error.
//! - Search: `GET <base>browse/` and path segments: the site's category ids (in the table's
//!   order), `freeleech`, `norar`, `deep` (a movie's or show's IMDb id), `q/<term>`, `p/<page>`
//!   past the first page. A page without `/browse.php` is a session ended: log in, ask once more.
//! - Answer ([`read`]): the rows of `div.boxContent > table > tbody > tr`, fields by
//!   `td:nth-child(n)`; the date the span's `title`, `dddd, MMMM d, yyyy at h:mmtt` in UTC;
//!   `[Freeleech]` in a span of the name's cell makes it free.
//! - Differences: a page without `/browse.php` and without the results right after a login, or
//!   a redirect loop, fails (EXPLAINED `speedcd-not-a-results-page`; Prowlarr: no releases); a
//!   row without its download link is left out (`speedcd-no-download-link`; Prowlarr links the
//!   site's root); other rows Prowlarr fails on are left out (`rows-left-out`).

use crate::formlogin::{self, FormLogin, Site, releases};
use crate::shared::count;
use std::time::Duration;

use dredgr_engine::css::Selector;
use dredgr_engine::date::{Clock, DateFormat, UTC};
use dredgr_engine::html::{DOCUMENT, Document, NodeId};
use dredgr_engine::login::Session;
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::Release;
use dredgr_engine::search::{Method, Outcome, Query, Request, SearchError, SearchType};

use crate::{Setting, Spec, Tracker, TrackerRun, push_pair, term};

const SETTINGS: &[Setting] = &[
    Setting::USERNAME,
    Setting::PASSWORD,
    Setting::checkbox("freeleechOnly", "Freeleech Only", "Search freeleech torrents only"),
    Setting::checkbox("excludeArchives", "Exclude Archives", "Exclude torrents containing RAR files from results"),
];

pub const SPEC: Spec = Spec {
    id: "speedcd",
    name: "SpeedCD",
    implementation: "SpeedCD",
    description: "Your home now!",
    links: &["https://speed.cd/", "https://speed.click/", "https://speeders.me/"],
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-login-first",
        "native-force-save",
        "rows-left-out",
        "speedcd-not-a-results-page",
        "speedcd-no-download-link",
    ],
    pages: true,
    ..Spec::DEFAULT
};

/// Prowlarr's spacing between requests to the site.
pub const SPACING: Duration = Duration::from_secs(2);

/// The seeding rules Prowlarr writes for every torrent (72 hours, ratio 1).
const SEED_TIME: u64 = 259_200;

/// The site's categories: its id, the standard category, its name.
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("1", 2020, "Movies/XviD"),
    ("42", 2000, "Movies/Packs"),
    ("32", 2000, "Movies/Kids"),
    ("43", 2040, "Movies/HD"),
    ("47", 2000, "Movies/DiVERSiTY"),
    ("28", 2050, "Movies/B-Ray"),
    ("48", 2060, "Movies/3D"),
    ("40", 2070, "Movies/DVD-R"),
    ("56", 2000, "Movies/Anime"),
    ("50", 5060, "TV/Sports"),
    ("52", 5040, "TV/B-Ray"),
    ("53", 5030, "TV/DVD-R"),
    ("41", 5000, "TV/Packs"),
    ("55", 5000, "TV/Kids"),
    ("57", 5000, "TV/DiVERSiTY"),
    ("49", 5040, "TV/HD"),
    ("2", 5030, "TV/Episodes"),
    ("30", 5070, "TV/Anime"),
    ("25", 4020, "Games/PC ISO"),
    ("39", 1030, "Games/Wii"),
    ("45", 1080, "Games/PS3"),
    ("35", 1000, "Games/Nintendo"),
    ("33", 1050, "Games/XboX360"),
    ("46", 4040, "Mobile"),
    ("24", 4010, "Apps/0DAY"),
    ("51", 4030, "Mac"),
    ("54", 7000, "Educational"),
    ("27", 7000, "Books-Mags"),
    ("26", 3000, "Music/Audio"),
    ("3", 3000, "Music/Flac"),
    ("44", 3000, "Music/Pack"),
    ("29", 3020, "Music/Video"),
];

/// Every logged-in page holds `/browse.php`; a results page `boxContent` (EXPLAINED
/// `speedcd-not-a-results-page`).
const SITE: Site = Site::new("Speed.CD", b"/browse.php", b"boxContent");
/// What comes before the token in the first step's answer (its HTML escaped in JSON).
const TOKEN_BEFORE: &str = "name=\\\"a\\\" value=\\\"";
const NO_TOKEN: &str = "Error parsing the login form";
const CAPTCHA: &str = "Captcha required due to a failed login attempt. Login via a browser to whitelist your IP and then reconfigure Prowlarr.";
/// What the login says when the page names no reason.
const UNKNOWN: &str = "Unknown error message, please report.";

#[derive(Debug)]
pub struct SpeedCd {
    pub(crate) base: String,
    username: String,
    password: String,
    freeleech: bool,
    no_rar: bool,
    pub(crate) caps: Caps,
}

impl SpeedCd {
    /// Both credentials required (Prowlarr's validator, `UserPassTorrentBaseSettings`: checked
    /// by the [`Spec`]).
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> SpeedCd {
        let caps = Caps {
            search: Mode { params: vec!["q"] },
            tv: Mode { params: vec!["q", "season", "ep", "imdbid"] },
            movie: Mode { params: vec!["q", "imdbid"] },
            music: Mode { params: vec!["q"] },
            book: Mode { params: vec!["q"] },
            map: crate::category_map(CATEGORIES),
            ..Caps::default()
        };
        SpeedCd {
            base,
            username: get("username").to_string(),
            password: get("password").to_string(),
            freeleech: get("freeleechOnly") == "true",
            no_rar: get("excludeArchives") == "true",
            caps,
        }
    }

    /// The site's address without its trailing slash (Prowlarr's requests' base).
    fn root(&self) -> &str {
        self.base.trim_end_matches('/')
    }

    fn post(&self, path: &str, body: String, session: &Session) -> Request {
        let url = format!("{}/{path}", self.root());
        let mut headers = vec![("Content-Type".into(), "application/x-www-form-urlencoded".into())];
        if let Some(c) = session.header() {
            headers.push(("Cookie".to_string(), c));
        }
        Request { method: Method::Post, url, headers, body: Some(body) }
    }
}

impl FormLogin for SpeedCd {
    fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        let words = term::sanitized(q.q.as_deref().unwrap_or(""));
        let imdb = matches!(q.kind, SearchType::Movie | SearchType::Tv).then(|| term::imdb(q)).flatten();
        let term = match (q.kind, imdb) {
            (SearchType::Movie, Some(id)) => id,
            (SearchType::Movie, None) => words.trim().to_string(),
            (SearchType::Tv, Some(mut id)) => {
                let episode = crate::avistaz::episode_term(q, false);
                if !episode.is_empty() {
                    id.push(' ');
                    id.push_str(&episode);
                    // A season without an episode: every episode of it (Prowlarr's `*`).
                    if q.ep.as_deref().is_none_or(|e| e.trim().is_empty()) {
                        id.push('*');
                    }
                }
                id
            }
            (SearchType::Tv, None) => {
                format!("{} {}", words, crate::avistaz::episode_term(q, false)).trim().to_string()
            }
            _ => words.trim().to_string(),
        };
        let mut url = format!("{}/browse/", self.root());
        let mut segments: Vec<String> = self.caps.map.tracker_categories(&q.categories);
        if self.freeleech {
            segments.push("freeleech".into());
        }
        if self.no_rar {
            segments.push("norar".into());
        }
        if matches!(q.kind, SearchType::Movie | SearchType::Tv) && term::imdb(q).is_some() {
            segments.push("deep".into());
        }
        if !term.trim().is_empty() {
            segments.push("q".into());
            segments.push(dredgr_engine::filter::url_encode(&term));
        }
        if let (Some(limit), Some(offset)) = (q.limit.filter(|&l| l > 0), q.offset.filter(|&o| o > 0)) {
            segments.push("p".into());
            segments.push((offset / limit + 1).to_string());
        }
        url.push_str(&segments.join("/"));
        Some(url)
    }

    /// The login's first step: the user name.
    fn landing_request(&self, n: u8, _: &Session) -> Option<Request> {
        (n == 0).then(|| {
            let mut body = String::new();
            push_pair(&mut body, "username", &self.username);
            self.post("checkpoint/API", body, &Session::default())
        })
    }

    fn token(&self, body: &[u8]) -> Result<String, String> {
        token(&String::from_utf8_lossy(body)).map(str::to_string).ok_or_else(|| NO_TOKEN.to_string())
    }

    /// The login's second step: the password and the first step's token, its cookies sent.
    fn form(&self, session: &Session, token: &str) -> Request {
        let mut body = String::new();
        push_pair(&mut body, "pwd", &self.password);
        push_pair(&mut body, "a", token);
        self.post("checkpoint/", body, session)
    }

    fn rejected(&self, page: &str) -> String {
        error_text(page)
    }

    fn read(&self, page: &str, clock: &Clock<'_>, requested: &[u32]) -> Result<Outcome, SearchError> {
        let doc = Document::parse(page);
        let utc = Clock { now: clock.now, zone: &UTC };
        releases(&doc, &selectors().rows, |row| torrent(self, &doc, row, &utc, requested))
    }
}

impl Tracker for SpeedCd {
    caps_and_base!();
    fn search<'a>(&'a self, session: &'a mut Session, query: &'a Query, clock: Clock<'a>) -> TrackerRun<'a> {
        formlogin::search(self, &SITE, session, query, clock)
    }
    fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> Option<TrackerRun<'a>> {
        Some(TrackerRun::no_login(formlogin::grab(&self.base, link), session))
    }
}

/// The token in the first step's answer: Prowlarr's `name=\\"a\\" value=\\"([^"]+)\\"`, the
/// first place it matches, taken as it is (its JSON escapes kept).
fn token(body: &str) -> Option<&str> {
    body.match_indices(TOKEN_BEFORE).find_map(|(at, _)| {
        let rest = &body[at + TOKEN_BEFORE.len()..];
        let value = rest[..rest.find('"')?].strip_suffix('\\')?;
        (!value.is_empty()).then_some(value)
    })
}

/// The login page's reason: the captcha's, the first `h5`'s, or Prowlarr's words for none.
fn error_text(page: &str) -> String {
    if page.contains("Wrong Captcha!") {
        return CAPTCHA.into();
    }
    let doc = Document::parse(page);
    selectors()
        .error
        .select_first(&doc, DOCUMENT)
        .map(|h| doc.text(h).trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| UNKNOWN.to_string())
}

selectors!("Speed.CD's";
    error: "h5",
    rows: "div.boxContent > table > tbody > tr",
    title: "td:nth-child(2) > div > a[href^=\"/t/\"]",
    download: "td:nth-child(4) a[href^=\"/download/\"]",
    category: "td:nth-child(1) a",
    date: "td:nth-child(2) span[class^=\"elapsedDate\"]",
    free: "td:nth-child(2) span:contains(\"[Freeleech]\")",
    size: "td:nth-child(6)",
    grabs: "td:nth-child(7)",
    seeders: "td:nth-child(8)",
    leechers: "td:nth-child(9)",
);

/// The date of a row's span (`at` taken out): .NET's `dddd, MMMM d, yyyy h:mmtt`, its weekday
/// checked.
fn date_format() -> &'static DateFormat {
    static F: std::sync::OnceLock<DateFormat> = std::sync::OnceLock::new();
    F.get_or_init(|| DateFormat::new("dddd, MMMM d, yyyy h:mmtt").expect("Speed.CD's date format compiles"))
}

/// A title as Prowlarr cleans it: `[REQ]` and `[REQUEST]` (any case) taken out, spaces and dots
/// trimmed from both ends.
fn clean_title(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('[') {
        out.push_str(&rest[..at]);
        let after = &rest[at..];
        let skip = ["[request]", "[req]"]
            .into_iter()
            .find(|tag| after.get(..tag.len()).is_some_and(|t| t.eq_ignore_ascii_case(tag)))
            .map_or(1, str::len);
        if skip == 1 {
            out.push('[');
        }
        rest = &after[skip..];
    }
    out.push_str(rest);
    out.trim_matches([' ', '.']).to_string()
}

fn torrent(
    t: &SpeedCd,
    doc: &Document,
    row: NodeId,
    clock: &Clock<'_>,
    requested: &[u32],
) -> Result<Option<(Release, Option<u64>)>, SearchError> {
    let sel = selectors();
    let missing = |what: &str| SearchError::Row(format!("a row without its {what}"));
    let main = sel.title.select_first(doc, row).ok_or_else(|| missing("title link"))?;
    let date = sel.date.select_first(doc, row).and_then(|d| doc.attr(d, "title")).ok_or_else(|| missing("date"))?;
    let date = date.replace(" at", "");
    let published = date_format()
        .parse(&date, clock)
        .map_err(|_| SearchError::Row(format!("a date that cannot be read: {date:?}")))?;
    let cell = |s: &Selector| s.select_first(doc, row).map(|c| doc.text(c)).ok_or_else(|| missing("counts"));
    let size = dredgr_engine::release::parse_size(&cell(&sel.size)?).map_err(|e| SearchError::Row(e.to_string()))?;
    let grabs = count(&cell(&sel.grabs)?)?;
    let seeders = count(&cell(&sel.seeders)?)?;
    let leechers = count(&cell(&sel.leechers)?)?;
    // A row without its download link is left out (Prowlarr links the site's root: EXPLAINED
    // `speedcd-no-download-link`).
    let file = sel
        .download
        .select_first(doc, row)
        .and_then(|a| doc.attr(a, "href"))
        .ok_or_else(|| missing("download link"))?;
    let title = clean_title(&doc.text(main));
    // A blank title is no release (Prowlarr drops it).
    if title.is_empty() {
        return Ok(None);
    }
    let category = sel
        .category
        .select_first(doc, row)
        .and_then(|a| doc.attr(a, "href"))
        .map_or("", |h| h.rsplit('/').next().unwrap_or(""));
    let categories = t.caps.map.release_categories(category);
    if categories.is_empty() || !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    let details = format!("{}{}", t.base, doc.attr(main, "href").unwrap_or("").trim_start_matches('/'));
    let free = sel.free.select_first(doc, row).is_some();
    let release = Release {
        title,
        guid: Some(details.clone()),
        details: Some(details),
        download: Some(format!("{}{}", t.base, file.trim_start_matches('/'))),
        categories,
        size: Some(size),
        grabs: Some(grabs),
        seeders: Some(seeders),
        leechers: Some(leechers),
        published,
        download_volume_factor: Some(if free { 0.0 } else { 1.0 }),
        upload_volume_factor: Some(1.0),
        minimum_ratio: Some(1.0),
        minimum_seed_time: Some(SEED_TIME),
        ..Release::default()
    };
    Ok(Some((release, Some(seeders + leechers))))
}
