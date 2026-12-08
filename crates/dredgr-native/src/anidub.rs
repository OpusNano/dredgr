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

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::css::Selector;
use dredgr_engine::date::{Clock, DateFormat, Timestamp, UTC};
use dredgr_engine::definition::Privacy;
use dredgr_engine::html::{DOCUMENT, Document, Kind, NodeId};
use dredgr_engine::login::{LoginError, Session};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Grabbed, Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};

use crate::{Rows, Setting, SettingKind, Spec, push_pair, term};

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
];

pub const SPEC: Spec = Spec {
    id: "anidub",
    name: "Anidub",
    implementation: "Anidub",
    description: "Anidub is RUSSIAN anime voiceover group and eponymous anime tracker.",
    language: "ru-RU",
    links: &["https://tr.anidub.com/"],
    legacy: &[],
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
    pages: false,
    lengths: &[],
    query_limit: None,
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

/// Redirects followed for one request, as .NET's client allows.
const MAX_REDIRECTS: u32 = 5;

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
        let mappings = CATEGORIES
            .iter()
            .map(|&(tracker, standard, desc)| Mapping {
                tracker: tracker.to_string(),
                standard,
                custom: Some(custom_id(tracker)),
                desc: Some(desc.to_string()),
                default: false,
            })
            .collect();
        let caps = Caps {
            limits: Some((PAGE, PAGE)),
            search: Mode { params: vec!["q"] },
            tv: Mode { params: vec!["q", "season", "ep"] },
            movie: Mode { params: vec!["q"] },
            music: Mode { params: vec!["q"] },
            book: Mode { params: vec!["q"] },
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        Anidub { base, username: get("username").to_string(), password: get("password").to_string(), caps }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        let mut s = vec![self.username.as_str(), self.password.as_str()];
        s.retain(|x| !x.trim().is_empty());
        s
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

    pub(crate) fn search<'a>(&'a self, session: &'a mut Session, query: &Query, clock: Clock<'a>) -> SearchRun<'a> {
        let request = self.search_request(query);
        let state = match &request {
            None => State::Finished,
            Some(_) if session.is_empty() => State::LoginDue,
            Some(_) => State::List,
        };
        SearchRun {
            t: self,
            session,
            url: request.as_ref().map(|r| r.url.clone()).unwrap_or_default(),
            search: request,
            hops: 0,
            asked: 0,
            state,
            logged_in: false,
            login: Session::new(),
            pages: Vec::new(),
            next: 0,
            releases: Releases::default(),
            tally: Rows::default(),
            result: None,
            categories: query.categories.clone(),
            clock,
        }
    }

    pub(crate) fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> GrabRun<'a> {
        GrabRun { session, url: link.to_string(), hops: 0, waiting: false, result: None }
    }

    /// The login form, with the guest page's cookies.
    fn login_request(&self, cookies: Option<String>) -> Request {
        let mut body = String::new();
        push_pair(&mut body, "login_name", &self.username);
        push_pair(&mut body, "login_password", &self.password);
        push_pair(&mut body, "login", "submit");
        let mut headers = vec![form()];
        headers.extend(cookies.map(|c| ("Cookie".to_string(), c)));
        Request { method: Method::Post, url: format!("{}index.php", self.base), headers, body: Some(body) }
    }
}

fn accept() -> (String, String) {
    ("Accept".to_string(), "text/html".to_string())
}

fn form() -> (String, String) {
    ("Content-Type".to_string(), "application/x-www-form-urlencoded".to_string())
}

/// .NET's `string.Trim()`: white space as .NET has it, both ends.
fn net_trim(s: &str) -> &str {
    s.trim_matches(char::is_whitespace)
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    LoginDue,
    GuestWait,
    LoginPost,
    LoginWait,
    List,
    ListWait,
    Page,
    PageWait,
    Finished,
}

/// An Anidub search in progress.
pub struct SearchRun<'a> {
    t: &'a Anidub,
    session: &'a mut Session,
    /// The search's request without the session (none: the site is not asked).
    search: Option<Request>,
    /// The address asked now (the list, the login, a release's page, or a redirect of them).
    url: String,
    hops: u32,
    /// Times the list was asked since the last login.
    asked: u32,
    state: State,
    /// A login ran (or was adopted) in this search: the list is read as it comes.
    logged_in: bool,
    /// The login's cookies so far (the guest page's, then the form's answers').
    login: Session,
    /// The release pages the list links, in its order.
    pages: Vec<String>,
    next: usize,
    releases: Releases,
    tally: Rows,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
    clock: Clock<'a>,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::LoginDue => {
                self.state = State::GuestWait;
                self.login = Session::new();
                self.url = self.t.base.clone();
                Step::Request(Request { method: Method::Get, url: self.url.clone(), headers: Vec::new(), body: None })
            }
            State::LoginPost => {
                self.state = State::LoginWait;
                if self.hops == 0 {
                    let r = self.t.login_request(self.login.header());
                    self.url = r.url.clone();
                    return Step::Request(r);
                }
                let headers = self.login.header().map(|c| vec![("Cookie".to_string(), c)]).unwrap_or_default();
                Step::Request(Request { method: Method::Get, url: self.url.clone(), headers, body: None })
            }
            State::List => {
                self.state = State::ListWait;
                self.asked += 1;
                let mut r = self.search.clone().unwrap_or_else(|| Request {
                    method: Method::Get,
                    url: self.url.clone(),
                    headers: Vec::new(),
                    body: None,
                });
                if self.hops > 0 {
                    // A redirect of the list: asked with `GET`, as .NET's client does.
                    r = Request { method: Method::Get, url: self.url.clone(), headers: vec![accept()], body: None };
                }
                r.headers.extend(self.session.header().map(|c| ("Cookie".to_string(), c)));
                Step::Request(r)
            }
            State::Page => {
                self.state = State::PageWait;
                let headers = vec![("Referer".to_string(), self.t.base.clone()), accept()];
                Step::Request(Request { method: Method::Get, url: self.url.clone(), headers, body: None })
            }
            State::Finished => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::GuestWait | State::LoginWait | State::ListWait | State::PageWait => {
                panic!("Anidub: stepped while an answer is owed")
            }
        }
    }

    pub fn feed(&mut self, resp: Response) {
        match self.state {
            State::GuestWait => {
                if resp.status >= 400 {
                    return self.finish(Err(SearchError::Login(LoginError::Status(resp.status))));
                }
                self.login.absorb(&resp.headers);
                self.hops = 0;
                self.state = State::LoginPost;
            }
            State::LoginWait => {
                self.login.absorb(&resp.headers);
                if let Some(to) = redirect(&self.url, &resp) {
                    if self.hops >= MAX_REDIRECTS {
                        return self.finish(Err(SearchError::Login(LoginError::Redirects(format!(
                            "more than {MAX_REDIRECTS}"
                        )))));
                    }
                    self.hops += 1;
                    self.url = to;
                    self.state = State::LoginPost;
                    return;
                }
                if resp.status >= 400 {
                    return self.finish(Err(SearchError::Login(LoginError::Status(resp.status))));
                }
                let page = String::from_utf8_lossy(&resp.body);
                if !page.contains(LOGGED_IN) {
                    let doc = Document::parse(&page);
                    let message =
                        selectors().error.select_first(&doc, DOCUMENT).map(|n| net_trim(&doc.text(n)).to_string());
                    return self.finish(Err(SearchError::Login(LoginError::Rejected(
                        message.unwrap_or_else(|| "Unknown error message, please report.".into()),
                    ))));
                }
                *self.session = std::mem::take(&mut self.login);
                self.logged_in = true;
                self.ask_list();
            }
            State::ListWait => {
                if let Some(to) = redirect(&self.url, &resp)
                    && self.hops < MAX_REDIRECTS
                {
                    self.hops += 1;
                    self.url = to;
                    self.state = State::List;
                    return;
                }
                let page = String::from_utf8_lossy(&resp.body);
                // A list without the logout link: the session is gone, logged in and asked
                // again; not for a 429 or 5xx (EXPLAINED `anidub-failing-list-no-login`).
                if !page.contains(LOGGED_IN) && !self.logged_in && !matches!(resp.status, 429 | 500..=599) {
                    self.session.clear();
                    self.hops = 0;
                    self.state = State::LoginDue;
                    return;
                }
                let form = self.hops == 0 && self.search.as_ref().is_some_and(|r| r.method == Method::Post);
                if form && (500..=599).contains(&resp.status) && self.asked < ASKS_5XX {
                    self.state = State::List;
                    return;
                }
                if matches!(resp.status, 429 | 500..=599) {
                    return self.finish(Err(SearchError::Status(resp.status)));
                }
                let doc = Document::parse(&page);
                // A link read against the list's address (EXPLAINED `anidub-relative-link`:
                // Prowlarr fails the search on one that is not absolute).
                let list = self.url.clone();
                self.pages = selectors()
                    .links
                    .select_all(&doc, DOCUMENT)
                    .into_iter()
                    .map(|n| net_trim(doc.attr(n, "href").unwrap_or("")).to_string())
                    .map(|h| if h.is_empty() { h } else { dredgr_engine::release::resolve_url(&list, &h) })
                    .collect();
                self.next = 0;
                self.next_page();
            }
            State::PageWait => {
                // A moved page followed, read at its new address (EXPLAINED
                // `anidub-page-redirect`: Prowlarr reads the redirect's empty page).
                if let Some(to) = redirect(&self.url, &resp)
                    && self.hops < MAX_REDIRECTS
                {
                    self.hops += 1;
                    self.url = to;
                    self.state = State::Page;
                    return;
                }
                let read = match resp.status {
                    429 | 500..=599 => return self.finish(Err(SearchError::Status(resp.status))),
                    400..=499 => Err(SearchError::Row(format!("the release's page answered HTTP {}", resp.status))),
                    _ => Ok(String::from_utf8_lossy(&resp.body)),
                };
                match read {
                    Ok(page) => {
                        let url = self.url.clone();
                        if let Err(e) = read_page(
                            self.t,
                            &page,
                            &url,
                            &self.clock,
                            &self.categories,
                            &mut self.tally,
                            &mut self.releases,
                        ) {
                            return self.finish(Err(e));
                        }
                    }
                    Err(e) => {
                        if let Err(e) = self.tally.count::<()>(Err(e)) {
                            return self.finish(Err(e));
                        }
                    }
                }
                self.next_page();
            }
            _ => panic!("Anidub: an answer nobody asked for"),
        }
    }

    fn ask_list(&mut self) {
        self.hops = 0;
        self.asked = 0;
        self.url = self.search.as_ref().map(|r| r.url.clone()).unwrap_or_default();
        self.state = State::List;
    }

    /// The next release page asked, or the search ended when none is left.
    fn next_page(&mut self) {
        while let Some(href) = self.pages.get(self.next) {
            self.next += 1;
            if href.is_empty() {
                // Not asked: the list's own page (Prowlarr fails the search on it).
                if let Err(e) =
                    self.tally.count::<()>(Err(SearchError::Row("a release's link without its address".into())))
                {
                    return self.finish(Err(e));
                }
                continue;
            }
            self.hops = 0;
            self.url = href.clone();
            self.state = State::Page;
            return;
        }
        let mut releases = std::mem::take(&mut self.releases);
        // A page linked twice gives its releases once (observed `link-twice`).
        releases.dedup_by_guid();
        let tally = std::mem::take(&mut self.tally);
        self.finish(tally.end(releases));
    }

    fn finish(&mut self, r: Result<Outcome, SearchError>) {
        self.result = Some(r);
        self.state = State::Finished;
    }

    pub fn login_due(&self) -> bool {
        self.state == State::LoginDue
    }

    pub fn logging_in(&self) -> bool {
        matches!(self.state, State::LoginDue | State::GuestWait | State::LoginPost | State::LoginWait)
    }

    pub fn adopt_session(&mut self, session: Session) {
        assert_eq!(self.state, State::LoginDue, "Anidub: adopt_session without a login due");
        *self.session = session;
        self.logged_in = true;
        self.ask_list();
    }

    pub fn session(&self) -> &Session {
        self.session
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

fn redirect(from: &str, resp: &Response) -> Option<String> {
    if !matches!(resp.status, 300..=303 | 307 | 308) {
        return None;
    }
    let location = resp.header("location").map(str::trim).filter(|l| !l.is_empty())?;
    Some(dredgr_engine::release::resolve_url(from, location))
}

struct Selectors {
    links: Selector,
    title: Selector,
    date: Selector,
    tabs: Selector,
    size: Selector,
    seeders: Selector,
    leechers: Selector,
    grabs: Selector,
    error: Selector,
}

fn selectors() -> &'static Selectors {
    static S: std::sync::OnceLock<Selectors> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let s = |t: &str| Selector::new(t).expect("Anidub's selectors compile");
        Selectors {
            links: s(".searchitem > h3 > a[href], #dle-content > .story > .story_h > .lcol > h2 > a[href]"),
            title: s("#news-title"),
            date: s(".story_inf > li:nth-child(2)"),
            tabs: s("#tabs .torrent_c > div"),
            size: s(".list.down > .red"),
            seeders: s(".list.down > .li_distribute_m"),
            leechers: s(".list.down > .li_swing_m"),
            grabs: s(".list.down > .li_download_m"),
            error: s("#content .berror .berror_c"),
        }
    })
}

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
    requested: &[u32],
    tally: &mut Rows,
    out: &mut Releases,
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
        let Some((release, peers)) = tally.count(made)? else { continue };
        // A page whose path names no category is not given (Prowlarr's "No categories
        // provided").
        if !dredgr_engine::categories::wanted(&release.categories, requested) {
            continue;
        }
        out.push_with_peers(&release, Some(peers));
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

/// The categories of a release page at `url`: the first path start that matches.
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

/// An Anidub grab: the file with the session's cookies, redirects followed.
pub struct GrabRun<'a> {
    session: &'a mut Session,
    url: String,
    hops: u32,
    waiting: bool,
    result: Option<Result<Grabbed, SearchError>>,
}

impl GrabRun<'_> {
    pub fn step(&mut self) -> Step {
        assert!(!self.waiting, "Anidub: stepped while an answer is owed");
        match self.result.take() {
            None => {
                self.waiting = true;
                let headers = self.session.header().map(|c| vec![("Cookie".to_string(), c)]).unwrap_or_default();
                Step::Request(Request { method: Method::Get, url: self.url.clone(), headers, body: None })
            }
            Some(Ok(g)) => Step::Done(Ok(Outcome { releases: Releases::default(), grabbed: Some(g), unread: None })),
            Some(Err(e)) => Step::Done(Err(e)),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert!(self.waiting, "Anidub: an answer nobody asked for");
        self.waiting = false;
        self.result = Some(match resp.status {
            300..=399 => {
                let Some(location) =
                    resp.header("location").map(str::trim).filter(|l| !l.is_empty()).map(str::to_string)
                else {
                    self.result = Some(Err(SearchError::Status(resp.status)));
                    return;
                };
                if location.len() > 7 && location[..7].eq_ignore_ascii_case("magnet:") {
                    Ok(Grabbed::Magnet(location))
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

    pub fn session(&self) -> &Session {
        self.session
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

#[cfg(test)]
mod tests {
    use dredgr_engine::date::FixedZone;

    use super::*;

    fn anidub() -> Anidub {
        Anidub::new("https://tr.anidub.example/".into(), |k| match k {
            "username" => "u",
            "password" => "p",
            _ => "",
        })
    }

    fn q(kind: SearchType, term: Option<&str>) -> Query {
        Query { kind, q: term.map(str::to_string), ..Query::default() }
    }

    const ZONE: FixedZone = FixedZone(3600);

    /// 2026-11-28 14:50:02 UTC (17:50 in Moscow).
    fn clock() -> Clock<'static> {
        Clock { now: Timestamp(1_795_877_402), zone: &ZONE }
    }

    /// The term sent as `story` (golden `native/anidub.json`, `modes-*`), or none for the front
    /// page.
    fn story_of(query: &Query) -> Option<String> {
        let r = anidub().search_request(query).expect("asked");
        if r.method == Method::Get {
            assert_eq!(r.url, "https://tr.anidub.example/");
            return None;
        }
        assert_eq!(r.url, "https://tr.anidub.example/index.php?do=search");
        let body = r.body.expect("a form");
        assert!(
            body.starts_with("do=search&subaction=search&search_start=1&full_search=1&result_from=1&story="),
            "{body}"
        );
        assert!(body.ends_with("&titleonly=3&searchuser=&replyless=0&replylimit=0&searchdate=0&beforeafter=after&sortby=&resorder=desc&showposts=1&catlist[]=0"), "{body}");
        Some(body.split("story=").nth(1).and_then(|s| s.split('&').next()).unwrap_or("").to_string())
    }

    /// The searches Prowlarr sent: the front page for no term, else the form with the term
    /// cleaned and its trailing season, episode or number cut (Unicode digits too).
    #[test]
    fn searches_are_prowlarrs() {
        assert_eq!(story_of(&q(SearchType::Search, None)), None);
        assert_eq!(story_of(&q(SearchType::Tv, Some("  "))), None);
        for (term, sent) in [
            ("Attack on Titan", "Attack+on+Titan"),
            ("  lead  and   trail  ", "lead++and+++trail"),
            ("Some Show 12", "Some+Show"),
            ("Mob Psycho 100", "Mob+Psycho"),
            ("86", ""),
            ("Gintama2", "Gintama"),
            ("Some Show S01E02", "Some+Show"),
            ("Some Show s1e2", "Some+Show"),
            ("Show 123456789", "Show+1"),
            ("Some12", "Som"),
            ("Show 2 12", "Show+2"),
            ("Some Show ١٢", "Some+Show"),
            ("Re—Zero – Starting", "Re-Zero+-+Starting"),
            ("a--b ‐—c ´d‘e", "a-b+-c+%27d%27e"),
            ("Атака титанов", "%D0%90%D1%82%D0%B0%D0%BA%D0%B0+%D1%82%D0%B8%D1%82%D0%B0%D0%BD%D0%BE%D0%B2"),
        ] {
            assert_eq!(story_of(&q(SearchType::Search, Some(term))).as_deref(), Some(sent), "{term:?}");
        }
        let tv = |season: Option<&str>, ep: Option<&str>, term: Option<&str>| Query {
            season: season.map(str::to_string),
            ep: ep.map(str::to_string),
            ..q(SearchType::Tv, term)
        };
        assert_eq!(story_of(&tv(Some("1"), Some("2"), Some("Some Show"))).as_deref(), Some("Some+Show"));
        assert_eq!(story_of(&tv(Some("3"), None, None)).as_deref(), Some(""));
        assert_eq!(
            story_of(&tv(Some("2024"), Some("11/05"), Some("Some Show"))).as_deref(),
            Some("Some+Show+2024.11.")
        );
        let imdb = Query { imdbid: Some("tt5311514".into()), ..q(SearchType::Movie, None) };
        assert!(anidub().search_request(&imdb).is_none());
    }

    fn page(date: &str, blocks: &str) -> String {
        format!(
            "<html><body><h1 id=\"news-title\"> Шоу / Show </h1><ul class=\"story_inf\"><li>a</li><li><a href=\"x\">c</a> {date}</li></ul><div id=\"tabs\">{blocks}</div></body></html>"
        )
    }

    fn tab(id: &str, size: &str) -> String {
        format!(
            "<div id=\"{id}\"><ul class=\"list down\"><li class=\"red\">{size}</li><li class=\"li_distribute_m\">5</li><li class=\"li_swing_m\">2</li><li class=\"li_download_m\">9</li></ul></div>"
        )
    }

    fn read(url: &str, html: &str) -> (Releases, Rows) {
        let mut out = Releases::default();
        let mut tally = Rows::default();
        read_page(&anidub(), html, url, &clock(), &[], &mut tally, &mut out).expect("read");
        (out, tally)
    }

    /// Releases (observed `rows`, `quality-*`, `tab-*`, `path-*`): one per tab, the block's
    /// quality named, the guid the page's address and the tab's id, the category by the path.
    #[test]
    fn releases_are_prowlarrs() {
        let html = page(
            "12-05-2024, 18:30",
            &format!(
                "<div class=\"torrent_c\" id=\" tv720 \">{}</div><div class=\"torrent_c\">{}</div><div class=\"torrent_c\" id=\"web-x\">{}</div>",
                tab("torrent_1011_info", "8.75 GB"),
                tab("torrent_1012_info", "8,75 ГБ"),
                tab("t9", "1 KB")
            ),
        );
        let (r, _) = read("https://tr.anidub.example/anime_tv/full/101-x.html?p=2", &html);
        let titles: Vec<&str> = r.iter().map(|x| x.title()).collect();
        assert_eq!(titles, ["Шоу / Show [HDTV 720p]", "Шоу / Show", "Шоу / Show [WEB-X]"]);
        let all: Vec<Release> = r.iter().map(|x| x.to_owned()).collect();
        assert_eq!(
            all[0].guid.as_deref(),
            Some("https://tr.anidub.example/anime_tv/full/101-x.html?p=2torrent_1011_info")
        );
        assert_eq!(all[0].download.as_deref(), Some("https://tr.anidub.example/engine/download.php?id=1011"));
        assert_eq!(all[0].categories, [5070, custom_id("14")]);
        assert_eq!(all[1].size, Some(8));
        assert_eq!(all[2].download.as_deref(), Some("https://tr.anidub.example/engine/download.php?id=t9"));
        assert_eq!(
            read("https://tr.anidub.example/Anime_TV/x.html", &html).0.len(),
            0,
            "a path naming no category: not given"
        );
        let (r, tally) =
            read("https://tr.anidub.example/anime_tvx/1.html", &html.replace("<li class=\"red\">8.75 GB</li>", ""));
        assert_eq!(
            (r.len(), tally.finish().expect("some read").map(|u| u.rows)),
            (2, Some(1)),
            "a tab without its size: left out"
        );
    }

    /// Dates (observed `date-*`): `d-MM-yyyy, HH:mm` Moscow time exactly, `Сегодня` and `Вчера`
    /// (that case only) Moscow's day; anything else now.
    #[test]
    fn dates_are_prowlarrs() {
        let at = |date: &str| {
            let html = page(date, &format!("<div class=\"torrent_c\">{}</div>", tab("torrent_1_info", "1 GB")));
            let (r, _) = read("https://tr.anidub.example/anime_tv/1.html", &html);
            r.iter().next().expect("a release").to_owned().published.0
        };
        let now = clock().now.0;
        assert_eq!(at("12-05-2024, 18:30"), 1_715_527_800);
        assert_eq!(at("5-05-2024, 18:30"), 1_714_923_000);
        assert_eq!(at("29-02-2024, 01:30"), 1_709_159_400);
        assert_eq!(at("Вчера, 00:00"), 1_795_726_800);
        assert_eq!(at("Сегодня, 23:59"), 1_795_899_540);
        for bad in [
            "15-5-2024, 18:30",
            "15-05-2024, 8:30",
            "15-05-2024, 18:30:15",
            "15-05-2024 18:30",
            "15-05-2024,  18:30",
            "31-02-2024, 18:30",
            "давно",
            "сегодня, 10:15",
            "",
        ] {
            assert_eq!(at(bad), now, "{bad:?}");
        }
    }
}
