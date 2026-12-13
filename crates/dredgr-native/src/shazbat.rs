//! Shazbat, whose protocol Prowlarr 2.7.0.5723's `Indexers/Definitions/Shazbat.cs`
//! speaks (read as data, the custom-code rule); no page of the site could be read without an
//! account. Checked against Prowlarr in the mock: goldens `native/shazbat.json` and
//! `shazbat-clock.json` (`cargo xt compare native shazbat`), replayed by
//! `compare_native::replay`.
//!
//! - Login: `POST <base>login` with `referer`, `query`, `tv_timezone=0`, `username`, `password`,
//!   redirects followed; an answer that asks to sign in is refused with `div#fail .modal-body`.
//! - Search: the latest releases `GET <base>torrents`, a term `GET <base>search?search=<term>&
//!   portlet=true` (its `S01`, `E02`, trailing year or date cut, lower case), with the session's
//!   cookies. An answer redirected to the login, holding `sign in now`, or `fullRedirect` and
//!   `login`, logs in and asks once more.
//! - Answer: the page's rows (`tr.eprow`), then the first shows it lists (`div.show[data-id]`,
//!   as many as the setting `showPagesFetchLimit`, 2 when unset), each show's torrents tab
//!   fetched, `GET <base>show?id=<id>&show_mode=torrents&portlet=true&tab=true`, its rows after.
//!   A row: the third cell's first text the title, `(<bytes>) :<seeders> / :<leechers>` at the
//!   fourth's end, the fifth's `load_torrent?` and `torrent_info?` links, `data-timestamp` the
//!   date (else a minute before the row above), `label.label-tag` the genres; HD, UHD or SD by
//!   the title's resolution; every row free while the page shows `Freeleech until:`.
//! - Grab: the `load_torrent?` link with the session's cookies.

use crate::shared::{accept, net_trim};
use std::time::Duration;

use dredgr_engine::css::Selector;
use dredgr_engine::date::{Clock, Timestamp};
use dredgr_engine::html::{DOCUMENT, Document, Kind, NodeId};
use dredgr_engine::login::{LoginError, Session};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::regex::{Regex, Replacement};
use dredgr_engine::release::{Release, tags};
use dredgr_engine::search::{Method, Query, Request, Response, SearchError, SearchType};

use crate::forumlogin::{self, Forum, ForumLogin, Linked, ListRedirects, Reading};
use crate::{Rows, Setting, Spec, Tracker, TrackerRun, term};

/// The setting of how many shows a search's answer is followed to.
pub const FETCH_LIMIT: &str = "showPagesFetchLimit";

const SETTINGS: &[Setting] = &[
    Setting::USERNAME,
    Setting::PASSWORD,
    Setting::number(
        FETCH_LIMIT,
        "Show Pages Fetch Limit",
        "The number of show pages should Prowlarr fetch when searching. Default: 2.",
    ),
];

pub const SPEC: Spec = Spec {
    id: "shazbat",
    name: "Shazbat",
    implementation: "Shazbat",
    description: "Shazbat is a PRIVATE Torrent Tracker with highly curated TV content",
    links: &["https://www.shazbat.tube/"],
    legacy: &["https://www.shazbat.tv/"],
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-login-first",
        "native-5xx-asked-again",
        "native-force-save",
        "native-add-empty",
        "rows-left-out",
        "shazbat-row-links",
        "shazbat-timestamp",
    ],
    ..Spec::DEFAULT
};

// Another redirect of a list is not followed: its page read (observed `redirect-page`).
const FORUM: Forum = Forum {
    name: "Shazbat",
    encoding: "utf-8",
    guest: None,
    login: "login",
    login_referer: true,
    logged_in: |url, resp, page| !asks_login(url, resp, page, true),
    login_2xx: false,
    redirect_300: true,
    list_redirects: ListRedirects::Read,
    relogin_failing: false,
    asks_5xx: 1,
    list_cookies: true,
    newest_first: false,
};

/// Least time between two requests: Shazbat's own (5.1 s), the shows' tabs included.
pub const SPACING: Duration = Duration::from_millis(5100);

const PAGE: u32 = 100;

/// The shows followed when the setting is unset, and the setting's range.
const SHOWS_DEFAULT: i64 = 2;
const SHOWS_MAX: i64 = 5;

/// The site's categories: its id, the standard category, in Prowlarr's order (no names: no
/// custom categories).
const CATEGORIES: &[(&str, u32)] = &[("1", 5000), ("2", 5030), ("3", 5040), ("4", 5045)];

/// The resolutions a title is HD by, then UHD's (case as written).
const HD: [&str; 3] = ["1080p", "1080i", "720p"];
const UHD: &str = "2160p";

/// A release's seeding rules (Prowlarr's, for every row).
const MINIMUM_RATIO: f64 = 1.0;
const MINIMUM_SEED_TIME: u64 = 172_800;

#[derive(Debug)]
pub struct Shazbat {
    pub(crate) base: String,
    username: String,
    password: String,
    /// The shows a search follows (1 to 5).
    shows: usize,
    pub(crate) caps: Caps,
}

/// The setting's value checked: empty is the default, else a whole number from 1 to 5
/// (Prowlarr's validator).
pub(crate) fn fetch_limit(value: &str) -> Result<usize, String> {
    let v = value.trim();
    if v.is_empty() {
        return Ok(SHOWS_DEFAULT as usize);
    }
    let n: i64 = v.parse().map_err(|_| format!("Shazbat: setting {FETCH_LIMIT} is a whole number, not {value:?}"))?;
    if n <= 0 {
        return Err(format!("Shazbat: setting {FETCH_LIMIT}: Should be greater than zero"));
    }
    if n > SHOWS_MAX {
        return Err(format!("Shazbat: setting {FETCH_LIMIT}: Should be less than or equal to {SHOWS_MAX}"));
    }
    Ok(n as usize)
}

impl Shazbat {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> Result<Shazbat, String> {
        let caps = Caps {
            limits: Some((PAGE, PAGE)),
            search: Mode { params: vec!["q"] },
            tv: Mode { params: vec!["q", "season", "ep"] },
            map: crate::plain_category_map(CATEGORIES),
            tags: vec![("scene", "Uploader follows scene rules")],
            ..Caps::default()
        };
        let shows = fetch_limit(get(FETCH_LIMIT))?;
        Ok(Shazbat { base, username: get("username").to_string(), password: get("password").to_string(), shows, caps })
    }

    /// The search's request without the session; none when the site is not asked (a parameter
    /// the caps lack, a movie, music or book search). A term cut to nothing is the latest
    /// releases.
    pub fn search_request(&self, q: &Query) -> Option<Request> {
        if self.caps.answers_empty(q) || !matches!(q.kind, SearchType::Search | SearchType::Tv) {
            return None;
        }
        let words = fixed(&term::sanitized(q.q.as_deref().unwrap_or("")));
        let referer = ("Referer".to_string(), self.base.clone());
        if words.is_empty() {
            return Some(Request {
                method: Method::Get,
                url: format!("{}torrents", self.base),
                headers: vec![referer, accept()],
                body: None,
            });
        }
        let url = format!("{}search?search={}&portlet=true", self.base, escaped(&words));
        Some(Request { method: Method::Get, url, headers: vec![xhr(), referer, accept()], body: None })
    }

    /// A show's torrents tab.
    fn show_request(&self, id: &str, session: &Session) -> Request {
        let id = escaped(id);
        let url = format!("{}show?id={id}&show_mode=torrents&portlet=true&tab=true", self.base);
        let referer = format!("{}show?id={id}", self.base);
        let mut headers = vec![xhr(), ("Referer".to_string(), referer), accept()];
        headers.extend(session.header().map(|c| ("Cookie".to_string(), c)));
        Request { method: Method::Get, url, headers, body: None }
    }
}

impl Tracker for Shazbat {
    caps_and_base!();
    fn search<'a>(&'a self, session: &'a mut Session, query: &'a Query, clock: Clock<'a>) -> TrackerRun<'a> {
        forumlogin::search(self, &FORUM, session, query, clock)
    }
    // Files at `load_torrent?` with the session's cookies (observed `rows`).
    fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> Option<TrackerRun<'a>> {
        Some(TrackerRun::no_login(forumlogin::grab(session, link), session))
    }
}

impl ForumLogin for Shazbat {
    fn search_requests(&self, q: &Query) -> Vec<Request> {
        self.search_request(q).into_iter().collect()
    }
    fn login_fields(&self, _: &str) -> Vec<(&'static str, String)> {
        [
            ("referer", ""),
            ("query", ""),
            ("tv_timezone", "0"),
            ("username", &self.username),
            ("password", &self.password),
        ]
        .map(|(k, v)| (k, v.to_string()))
        .into()
    }
    fn rejected(&self, page: &str) -> String {
        let doc = Document::parse(page);
        let message = selectors().error.select_first(&doc, DOCUMENT).map(|n| net_trim(&doc.text(n)).to_string());
        message.unwrap_or_else(|| "Unknown error message, please report.".into())
    }
    /// The list's rows, then the first shows it lists, all free while it shows the banner.
    fn read(&self, r: Reading<'_, '_>) -> Result<(), SearchError> {
        let doc = Document::parse(r.page);
        *r.mark = free(&doc);
        read(self, &doc, *r.mark, r.clock, r.tally, r.out);
        let shows = selectors().shows.select_all(&doc, DOCUMENT).into_iter().take(self.shows);
        r.linked.extend(shows.map(|n| Ok(self.show_request(doc.attr(n, "data-id").unwrap_or(""), r.session))));
        Ok(())
    }
    // Another redirect is not followed: its page read (observed `tab-redirect`).
    fn linked(&self, url: &str, resp: &Response, page: &str) -> Linked {
        if asks_login(url, resp, page, false) {
            return Linked::Expired(SearchError::Login(LoginError::Rejected(
                "We are being redirected to the Shazbat login page. Most likely your session expired or was killed."
                    .into(),
            )));
        }
        if resp.status >= 400 {
            return Linked::Fail(SearchError::Status(resp.status));
        }
        Linked::Read
    }
    fn read_linked(&self, r: Reading<'_, '_>) -> Result<(), SearchError> {
        let doc = Document::parse(r.page);
        read(self, &doc, *r.mark || free(&doc), r.clock, r.tally, r.out);
        Ok(())
    }
}

fn xhr() -> (String, String) {
    ("X-Requested-With".to_string(), "XMLHttpRequest".to_string())
}

/// The term the site is sent (Prowlarr's `FixSearchTerm`): a word `S<n>` or `E<n>` cut (any
/// case; `|` too, as Prowlarr's class has it), a year or `yyyy.MM.dd` date after something cut
/// (the last), runs of dots, white space and brackets one space, lower case, trimmed.
pub(crate) fn fixed(term: &str) -> String {
    struct Rules {
        season: Regex,
        year: Regex,
        runs: Regex,
    }
    static RULES: std::sync::OnceLock<Rules> = std::sync::OnceLock::new();
    let r = RULES.get_or_init(|| Rules {
        season: Regex::new(r"(?i)\b[S|E]\d+\b").expect("the pattern compiles"),
        year: Regex::new(r"(.+)\b\d{4}(\.\d{2}\.\d{2})?\b").expect("the pattern compiles"),
        runs: Regex::new(r"[\.\s\(\)\[\]]+").expect("the pattern compiles"),
    });
    let apply = |re: &Regex, with: &str, text: String| {
        let rep = Replacement::new(with, re);
        re.replace_all(&text, &rep).map_or_else(|_| text.clone(), |c| c.into_owned())
    };
    let t = apply(&r.season, "", term.to_string());
    let t = apply(&r.year, "$1", t);
    let t = apply(&r.runs, " ", t);
    net_trim(&lower(&t)).to_string()
}

/// .NET's `ToLowerInvariant`: each character's simple lower case, none that changes the length
/// (observed `q-upper`: `İ` kept).
fn lower(text: &str) -> String {
    text.chars()
        .map(|c| {
            let mut l = c.to_lowercase();
            match (l.next(), l.next()) {
                (Some(one), None) => one,
                _ => c,
            }
        })
        .collect()
}

/// A query value as .NET's `Uri.EscapeDataString` writes it (Prowlarr's query parameters):
/// letters, digits and `-._~` kept, every other byte of the UTF-8 form `%XX` (observed: a space
/// `%20`, `'` `%27`).
pub(crate) fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for &b in text.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Whether an answer asks to sign in (Prowlarr's `CheckIfLoginNeeded`; `script` the search's
/// own check, which also takes a script's `fullRedirect` to the login).
fn asks_login(from: &str, resp: &Response, page: &str, script: bool) -> bool {
    let lower = page.to_lowercase();
    forumlogin::redirect(from, resp, true).is_some_and(|to| to.to_lowercase().contains("login"))
        || lower.contains("sign in now")
        || (script && lower.contains("fullredirect") && lower.contains("login"))
}

struct Selectors {
    rows: Selector,
    shows: Selector,
    free: Selector,
    title: Selector,
    info: Selector,
    download: Selector,
    details: Selector,
    date: Selector,
    genres: Selector,
    error: Selector,
    peers: Regex,
}

fn selectors() -> &'static Selectors {
    static S: std::sync::OnceLock<Selectors> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let s = |t: &str| Selector::new(t).expect("Shazbat's selectors compile");
        Selectors {
            rows: s("#torrent-table tr.eprow, table tr.eprow"),
            shows: s("div.show[data-id]"),
            free: s("span:contains(\"Freeleech until:\"):has(span.datetime)"),
            title: s("td:nth-of-type(3)"),
            info: s("td:nth-of-type(4)"),
            download: s("td:nth-of-type(5) a[href*=\"load_torrent?\"]"),
            details: s("td:nth-of-type(5) [href*=\"torrent_info?\"]"),
            date: s(".datetime[data-timestamp]"),
            genres: s("label.label-tag"),
            error: s("div#fail .modal-body"),
            peers: Regex::new(r"\((?<size>\d+)\)\s*:(?<seeders>\d+) \/ :(?<leechers>\d+)$")
                .expect("the pattern compiles"),
        }
    })
}

/// Whether a page shows the freeleech banner.
fn free(doc: &Document) -> bool {
    selectors().free.select_first(doc, DOCUMENT).is_some()
}

/// A page's rows, each counted as a torrent read or left out. A row without its date is a
/// minute before the one above it (the first a minute before now).
fn read(t: &Shazbat, doc: &Document, free: bool, clock: &Clock<'_>, tally: &mut Rows, out: &mut Vec<(Release, u64)>) {
    let mut published = clock.now;
    for row in selectors().rows.select_all(doc, DOCUMENT) {
        let made = row_release(t, doc, row, free, &mut published);
        if let Ok(Some(r)) = tally.count(made) {
            out.push(r);
        }
    }
}

/// A row's first text of its own that is not blank, trimmed.
fn own_text(doc: &Document, el: NodeId) -> Option<String> {
    doc.children(el).find_map(|c| match doc.kind(c) {
        Kind::Text(s) if !net_trim(s).is_empty() => Some(net_trim(s).to_string()),
        _ => None,
    })
}

/// A row's release and its peers.
fn row_release(
    t: &Shazbat,
    doc: &Document,
    row: NodeId,
    free: bool,
    published: &mut Timestamp,
) -> Result<(Release, u64), SearchError> {
    let sel = selectors();
    let bad = |m: &str| SearchError::Row(m.to_string());
    let href = |s: &Selector| s.select_first(doc, row).and_then(|n| doc.attr(n, "href")).map(str::to_string);
    let download = href(&sel.download).ok_or_else(|| bad("a torrent without its download link (load_torrent?)"))?;
    let title = sel
        .title
        .select_first(doc, row)
        .and_then(|n| own_text(doc, n))
        .ok_or_else(|| bad("a torrent without its title"))?;
    let info = sel.info.select_first(doc, row).map(|n| net_trim(&doc.text(n)).to_string()).unwrap_or_default();
    let (size, seeders, leechers) = match sel.peers.captures(&info) {
        Ok(Some(c)) => {
            let n64 = |i: usize| c.get(i).and_then(crate::lenient::parse_int64).unwrap_or(0);
            let n32 = |i: usize| c.get(i).and_then(crate::lenient::parse_int32).map_or(0, i64::from);
            (n64(1), n32(2), n32(3))
        }
        _ => (0, 0, 0),
    };
    let stamp = sel.date.select_first(doc, row).and_then(|n| doc.attr(n, "data-timestamp")).and_then(seconds);
    *published = stamp.unwrap_or(Timestamp(published.0 - 60));
    let sub = if HD.iter().any(|h| title.contains(h)) {
        5040
    } else if title.contains(UHD) {
        5045
    } else {
        5030
    };
    let genres: Vec<String> =
        sel.genres.select_all(doc, row).into_iter().map(|n| net_trim(&doc.text(n)).to_string()).collect();
    // Links read against the base (EXPLAINED `shazbat-row-links`: Prowlarr writes the base for
    // one that is absolute or missing); the file's link the GUID of a torrent without its info.
    let download = dredgr_engine::release::resolve_url(&t.base, &download);
    let details = href(&sel.details).map(|d| dredgr_engine::release::resolve_url(&t.base, &d));
    let release = Release {
        title,
        guid: Some(details.clone().unwrap_or_else(|| download.clone())),
        details,
        download: Some(download),
        categories: vec![5000, sub],
        size: Some(size),
        seeders: Some(u64::try_from(seeders).unwrap_or(0)),
        published: *published,
        download_volume_factor: Some(if free { 0.0 } else { 1.0 }),
        upload_volume_factor: Some(1.0),
        minimum_ratio: Some(MINIMUM_RATIO),
        minimum_seed_time: Some(MINIMUM_SEED_TIME),
        genre: Some(genres.join(", ")).filter(|g| !g.is_empty()),
        tags: tags::SCENE,
        ..Release::default()
    };
    Ok((release, u64::try_from(seeders + leechers).unwrap_or(0)))
}

/// A row's date: `data-timestamp` as Unix seconds, a fraction dropped; none when it is not a
/// number or past .NET's dates (EXPLAINED `shazbat-timestamp`: Prowlarr drops every character
/// but the digits, `soon` 1970 and `-86400` a day after it, and fails the search past them).
fn seconds(text: &str) -> Option<Timestamp> {
    const LAST: i64 = 253_402_300_799;
    let t = net_trim(text);
    let whole = t
        .split_once('.')
        .map_or(t, |(w, f)| if !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()) { w } else { "" });
    let digits = whole.strip_prefix('-').unwrap_or(whole);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    whole.parse::<i64>().ok().filter(|s| (-62_135_596_800..=LAST).contains(s)).map(Timestamp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fetch_limit_and_timestamps_are_checked() {
        for (text, want) in [("", Ok(2)), (" 5 ", Ok(5)), ("1", Ok(1))] {
            assert_eq!(fetch_limit(text), want, "{text:?}");
        }
        for bad in ["0", "6", "-1", "2.5", "x"] {
            assert!(fetch_limit(bad).is_err(), "{bad}");
        }
        assert_eq!(seconds(" 1715536200 "), Some(Timestamp(1_715_536_200)));
        assert_eq!(seconds("1715536200.5"), Some(Timestamp(1_715_536_200)));
        assert_eq!(seconds("-86400"), Some(Timestamp(-86_400)));
        for none in ["soon", "", "1.", ".5", "1715536200000", "1e9", "+-1", "١٢"] {
            assert_eq!(seconds(none), None, "{none:?}");
        }
    }
}
