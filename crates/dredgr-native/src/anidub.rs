//! Anidub, whose protocol Prowlarr 2.7.0.5723's `Indexers/Definitions/Anidub.cs` speaks
//! (read as data, the custom-code rule); no page of the site could be read without an account.
//! Checked against Prowlarr in the mock: goldens `native/anidub.json` and `anidub-clock.json`
//! (`cargo xt compare native anidub`), replayed by `compare_native::replay`.
//!
//! - Login: `GET <base>` for the site's cookies, then `POST <base>index.php` with `login_name`,
//!   `login_password`, `login=submit` and those cookies, redirects followed; an answer without
//!   `index.php?action=logout` is refused with the page's `#content .berror .berror_c` text.
//! - Search: the latest releases `GET <base>`, a term `POST <base>index.php?do=search` (DLE's
//!   form, the term's trailing season, episode or number cut), with the session's cookies. A
//!   list without the logout link logs in and asks once more.
//! - Answer: the list's links (`.searchitem > h3 > a`,
//!   `#dle-content > .story > .story_h > .lcol > h2 > a`), each release's page fetched (no
//!   cookies, `Referer` the base, redirects followed); one release per tab
//!   (`#tabs .torrent_c > div`): the page's `#news-title` and the block's quality, the tab's size
//!   and peers, the page's date (Moscow time) and category (its path).
//! - Grab: `<base>engine/download.php?id=<id>` with the session's cookies.

use crate::shared::{accept, form, net_trim};
use std::time::Duration;

use dredgr_engine::css::Selector;
use dredgr_engine::date::{Clock, DateFormat, Timestamp, UTC};
use dredgr_engine::definition::Privacy;
use dredgr_engine::html::{DOCUMENT, Document, Kind, NodeId};
use dredgr_engine::login::Session;
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::Release;
use dredgr_engine::search::{Method, Query, Request, Response, SearchError, SearchType};

use crate::forumlogin::{self, Forum, ForumLogin, Linked, ListRedirects, Reading};
use crate::{Rows, Setting, Spec, Tracker, TrackerRun, push_pair, term};

const SETTINGS: &[Setting] = &[Setting::USERNAME, Setting::PASSWORD];

pub const SPEC: Spec = Spec {
    id: "anidub",
    name: "Anidub",
    implementation: "Anidub",
    description: "Anidub is RUSSIAN anime voiceover group and eponymous anime tracker.",
    language: "ru-RU",
    links: &["https://tr.anidub.com/"],
    privacy: Privacy::SemiPrivate,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-login-first",
        "native-5xx-asked-again",
        "native-force-save",
        "native-add-empty",
        "rows-left-out",
        "anidub-relative-link",
        "anidub-page-redirect",
        "anidub-failing-list-no-login",
    ],
    ..Spec::DEFAULT
};

const FORUM: Forum = Forum {
    name: "Anidub",
    encoding: "utf-8",
    guest: Some(""),
    login: "index.php",
    login_referer: false,
    logged_in: |_, _, page| page.contains(LOGGED_IN),
    login_2xx: false,
    redirect_300: true,
    list_redirects: ListRedirects::Follow,
    relogin_failing: false,
    asks_5xx: ASKS_5XX,
    list_cookies: false,
    newest_first: false,
};

/// Least time between two requests: Prowlarr's default (Anidub sets none of its own), the
/// release pages' included.
pub const SPACING: Duration = Duration::from_secs(2);

/// What the caps offer.
const PAGE: u32 = 100;

/// The site's categories: its id, the standard category and its name, in Prowlarr's order.
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("2", 5070, "Аниме TV"),
    ("3", 2000, "Аниме Фильмы"),
    ("4", 5070, "Аниме OVA"),
    ("5", 5070, "Аниме OVA |- Аниме ONA"),
    ("6", 5000, "Дорамы / Японские Сериалы и Фильмы"),
    ("7", 5000, "Дорамы / Корейские Сериалы и Фильмы"),
    ("8", 5000, "Дорамы / Китайские Сериалы и Фильмы"),
    ("9", 5000, "Дорамы"),
    ("10", 5070, "Аниме TV / Аниме Ongoing"),
    ("11", 5070, "Аниме TV / Многосерийный сёнэн"),
    ("12", 8000, "Аниме Ongoing Анонсы"),
    ("13", 6000, "18+"),
    ("14", 5070, "Аниме TV / Законченные сериалы"),
    ("15", 7030, "Манга"),
    ("16", 3000, "OST"),
    ("17", 3000, "Подкасты"),
];

/// A release page's category by the start of its path, the first that matches (Prowlarr's
/// order); none: the release is not given.
const PATHS: &[(&str, &str)] = &[
    ("/anime_tv/full", "14"),
    ("/anime_tv/anime_ongoing", "10"),
    ("/anime_tv/shonen", "11"),
    ("/anime_tv", "2"),
    ("/xxx", "13"),
    ("/manga", "15"),
    ("/ost", "16"),
    ("/podcast", "17"),
    ("/anime_movie", "3"),
    ("/anime_ova/anime_ona", "5"),
    ("/anime_ova", "4"),
    ("/dorama/japan_dorama", "6"),
    ("/dorama/korea_dorama", "7"),
    ("/dorama/china_dorama", "8"),
    ("/dorama", "9"),
    ("/anons_ongoing", "12"),
];

/// What an answer holds when the session is the site's.
const LOGGED_IN: &str = "index.php?action=logout";

/// Moscow's offset (Prowlarr's, without summer time).
const MOSCOW: i64 = 3 * 3600;

/// Times the search's form is asked when the site answers 5xx (observed `c-503`: Prowlarr asks
/// it three times, where the transport asks a POST once; a `GET` the transport asks again).
const ASKS_5XX: u32 = 3;

#[derive(Debug)]
pub struct Anidub {
    pub(crate) base: String,
    username: String,
    password: String,
    pub(crate) caps: Caps,
}

impl Anidub {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> Anidub {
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
        Anidub { base, username: get("username").to_string(), password: get("password").to_string(), caps }
    }

    /// The search's request without the session; none when the site is not asked (a parameter
    /// the caps lack). A blank term is the latest releases.
    pub fn search_request(&self, q: &Query) -> Option<Request> {
        if self.caps.answers_empty(q) {
            return None;
        }
        let mut words = term::sanitized(q.q.as_deref().unwrap_or(""));
        if q.kind == SearchType::Tv {
            words.push(' ');
            words.push_str(&crate::avistaz::episode_term(q, false));
        }
        let words = net_trim(&words);
        if words.is_empty() {
            return Some(Request { method: Method::Get, url: self.base.clone(), headers: vec![accept()], body: None });
        }
        let mut body = String::new();
        for (k, v) in [
            ("do", "search"),
            ("subaction", "search"),
            ("search_start", "1"),
            ("full_search", "1"),
            ("result_from", "1"),
        ] {
            push_pair(&mut body, k, v);
        }
        push_pair(&mut body, "story", &story(words));
        for (k, v) in [
            ("titleonly", "3"),
            ("searchuser", ""),
            ("replyless", "0"),
            ("replylimit", "0"),
            ("searchdate", "0"),
            ("beforeafter", "after"),
            ("sortby", ""),
            ("resorder", "desc"),
            ("showposts", "1"),
            ("catlist[]", "0"),
        ] {
            push_pair(&mut body, k, v);
        }
        let url = format!("{}/index.php?do=search", self.base.trim_end_matches('/'));
        Some(Request { method: Method::Post, url, headers: vec![accept(), form()], body: Some(body) })
    }
}

impl Tracker for Anidub {
    caps_and_base!();
    fn search<'a>(&'a self, session: &'a mut Session, query: &'a Query, clock: Clock<'a>) -> TrackerRun<'a> {
        forumlogin::search(self, &FORUM, session, query, clock)
    }
    fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> Option<TrackerRun<'a>> {
        Some(TrackerRun::no_login(forumlogin::grab(session, link), session))
    }
}

impl ForumLogin for Anidub {
    fn search_requests(&self, q: &Query) -> Vec<Request> {
        self.search_request(q).into_iter().collect()
    }
    fn login_fields(&self, _: &str) -> Vec<(&'static str, String)> {
        [("login_name", self.username.as_str()), ("login_password", self.password.as_str()), ("login", "submit")]
            .map(|(k, v)| (k, v.to_string()))
            .into()
    }
    fn rejected(&self, page: &str) -> String {
        let doc = Document::parse(page);
        let message = selectors().error.select_first(&doc, DOCUMENT).map(|n| net_trim(&doc.text(n)).to_string());
        message.unwrap_or_else(|| "Unknown error message, please report.".into())
    }
    /// The release pages the list links, in its order, asked without cookies.
    fn read(&self, r: Reading<'_, '_>) -> Result<(), SearchError> {
        let doc = Document::parse(r.page);
        for n in selectors().links.select_all(&doc, DOCUMENT) {
            let href = net_trim(doc.attr(n, "href").unwrap_or(""));
            // Not asked: the list's own page (Prowlarr fails the search on it).
            if href.is_empty() {
                r.linked.push(Err(SearchError::Row("a release's link without its address".into())));
                continue;
            }
            // A link read against the list's address (EXPLAINED `anidub-relative-link`:
            // Prowlarr fails the search on one that is not absolute).
            let url = dredgr_engine::release::resolve_url(r.url, href);
            let headers = vec![("Referer".to_string(), self.base.clone()), accept()];
            r.linked.push(Ok(Request { method: Method::Get, url, headers, body: None }));
        }
        Ok(())
    }
    /// A moved page followed, read at its new address (EXPLAINED `anidub-page-redirect`:
    /// Prowlarr reads the redirect's empty page).
    fn linked(&self, url: &str, resp: &Response, _: &str) -> Linked {
        if let Some(to) = forumlogin::redirect(url, resp, true) {
            return Linked::Follow(to);
        }
        match resp.status {
            429 | 500..=599 => Linked::Fail(SearchError::Status(resp.status)),
            400..=499 => Linked::Skip(SearchError::Row(format!("the release's page answered HTTP {}", resp.status))),
            _ => Linked::Read,
        }
    }
    fn read_linked(&self, r: Reading<'_, '_>) -> Result<(), SearchError> {
        read_page(self, r.page, r.url, r.clock, r.tally, r.out)
    }
}

/// The term DLE is sent: a trailing season, episode or number cut (Prowlarr's
/// `(?:[SsEe]?\d{1,4}){1,2}$` replaced, `\d` of every script, `$` also before a last line
/// break), then white space at its end.
fn story(term: &str) -> String {
    static TAIL: std::sync::OnceLock<dredgr_engine::regex::Regex> = std::sync::OnceLock::new();
    let tail = TAIL
        .get_or_init(|| dredgr_engine::regex::Regex::new(r"(?:[SsEe]?\d{1,4}){1,2}$").expect("the pattern compiles"));
    let none = dredgr_engine::regex::Replacement::new("", tail);
    let cut = tail.replace_all(term, &none).map_or_else(|_| term.to_string(), |c| c.into_owned());
    cut.trim_end_matches(char::is_whitespace).to_string()
}

selectors!("Anidub's";
    links: ".searchitem > h3 > a[href], #dle-content > .story > .story_h > .lcol > h2 > a[href]",
    title: "#news-title",
    date: ".story_inf > li:nth-child(2)",
    tabs: "#tabs .torrent_c > div",
    size: ".list.down > .red",
    seeders: ".list.down > .li_distribute_m",
    leechers: ".list.down > .li_swing_m",
    grabs: ".list.down > .li_download_m",
    error: "#content .berror .berror_c",
);

/// .NET's `int.TryParse`: 0 when it would fail.
fn count(doc: &Document, tab: NodeId, sel: &Selector, what: &str) -> Result<i64, SearchError> {
    let n = sel.select_first(doc, tab).ok_or_else(|| SearchError::Row(format!("a torrent without its {what}")))?;
    Ok(crate::lenient::parse_int32(&doc.text(n)).map_or(0, i64::from))
}

/// A release page's releases, one a tab, each counted as a torrent read or left out.
fn read_page(
    t: &Anidub,
    text: &str,
    url: &str,
    clock: &Clock<'_>,
    tally: &mut Rows,
    out: &mut Vec<(Release, u64)>,
) -> Result<(), SearchError> {
    let sel = selectors();
    let doc = Document::parse(text);
    let tabs = sel.tabs.select_all(&doc, DOCUMENT);
    if tabs.is_empty() {
        return Ok(());
    }
    let categories = categories(t, url);
    let title = sel.title.select_first(&doc, DOCUMENT).map(|n| net_trim(&doc.text(n)).to_string());
    let published = date(&doc, clock);
    for tab in tabs {
        let made = tab_release(t, &doc, tab, title.as_deref(), published.clone(), url, &categories);
        out.extend(tally.count(made)?);
    }
    Ok(())
}

fn tab_release(
    t: &Anidub,
    doc: &Document,
    tab: NodeId,
    title: Option<&str>,
    published: Result<Timestamp, SearchError>,
    url: &str,
    categories: &[u32],
) -> Result<(Release, u64), SearchError> {
    let sel = selectors();
    let bad = |m: &str| SearchError::Row(m.to_string());
    let title = title.ok_or_else(|| bad("a page without its title (#news-title)"))?;
    let title = match doc.parent(tab).and_then(|p| doc.attr(p, "id")).map(net_trim).filter(|q| !q.is_empty()) {
        Some(q) => format!("{title} [{}]", quality(q)),
        None => title.to_string(),
    };
    let id = doc.attr(tab, "id").ok_or_else(|| bad("a torrent's tab without its id"))?;
    let seeders = count(doc, tab, &sel.seeders, "seeders")?;
    let leechers = count(doc, tab, &sel.leechers, "leechers")?;
    let grabs = count(doc, tab, &sel.grabs, "grabs")?;
    let published = published?;
    let size = sel.size.select_first(doc, tab).ok_or_else(|| bad("a torrent without its size"))?;
    let size = dredgr_engine::release::parse_size(&doc.text(size)).map_err(|e| SearchError::Row(e.to_string()))?;
    let release = Release {
        title,
        guid: Some(format!("{url}{id}")),
        details: Some(url.to_string()),
        download: Some(format!("{}engine/download.php?id={}", t.base, id.replace("torrent_", "").replace("_info", ""))),
        categories: categories.to_vec(),
        size: Some(size),
        grabs: Some(u64::try_from(grabs).unwrap_or(0)),
        seeders: Some(u64::try_from(seeders).unwrap_or(0)),
        published,
        download_volume_factor: Some(0.0),
        upload_volume_factor: Some(1.0),
        ..Release::default()
    };
    Ok((release, u64::try_from(seeders + leechers).unwrap_or(0)))
}

/// A block's quality as Prowlarr names it.
fn quality(id: &str) -> String {
    match id.to_lowercase().as_str() {
        "tv720" => "HDTV 720p".into(),
        "tv1080" => "HDTV 1080p".into(),
        "bd720" => "BDRip 720p".into(),
        "bd1080" => "BDRip 1080p".into(),
        "hwp" => "SDTV".into(),
        _ => id.to_uppercase(),
    }
}

/// The categories of a release page at `url`: the first path start that matches; none when
/// none does, and the page is not given (Prowlarr's "No categories provided").
fn categories(t: &Anidub, url: &str) -> Vec<u32> {
    let path = path_of(url);
    PATHS
        .iter()
        .find(|(start, _)| path.starts_with(start))
        .map(|(_, id)| t.caps.map.release_categories(id))
        .unwrap_or_default()
}

/// The path of an absolute URL (`/` when it has none), without its query and fragment.
fn path_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    rest.find('/').map_or("/", |i| &rest[i..])
}

/// A page's date: the second `.story_inf` item's last text, `d-MM-yyyy, HH:mm` Moscow time,
/// `Сегодня` and `Вчера` today's and yesterday's date there; now when it cannot be read.
fn date(doc: &Document, clock: &Clock<'_>) -> Result<Timestamp, SearchError> {
    static FORMAT: std::sync::OnceLock<DateFormat> = std::sync::OnceLock::new();
    let li = selectors()
        .date
        .select_first(doc, DOCUMENT)
        .ok_or_else(|| SearchError::Row("a page without its date".into()))?;
    let text = match doc.last_child(li).map(|c| doc.kind(c)) {
        Some(Kind::Text(s)) => net_trim(s).to_string(),
        _ => String::new(),
    };
    let day = |offset: i64| {
        let local = clock.now.0 + MOSCOW + offset;
        let (y, m, d) = dredgr_engine::date::civil_from_days(local.div_euclid(86_400));
        format!("{d}-{m:02}-{y:04}")
    };
    let text = text.replace("Вчера", &day(-86_400)).replace("Сегодня", &day(0));
    let f = FORMAT.get_or_init(|| DateFormat::new("d-MM-yyyy, HH:mm").expect("the format compiles"));
    let utc = Clock { now: clock.now, zone: &UTC };
    Ok(f.parse(&text, &utc).map_or(clock.now, |t| Timestamp(t.0 - MOSCOW)))
}
