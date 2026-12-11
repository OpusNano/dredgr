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

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping};
use dredgr_engine::css::Selector;
use dredgr_engine::date::{Clock, Timestamp};
use dredgr_engine::definition::Privacy;
use dredgr_engine::html::{DOCUMENT, Document, Kind, NodeId};
use dredgr_engine::login::{LoginError, Session};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::regex::{Regex, Replacement};
use dredgr_engine::release::{Release, Releases, tags};
use dredgr_engine::search::{Grabbed, Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};

use crate::{Rows, Setting, SettingKind, Spec, push_pair, term};

/// The setting of how many shows a search's answer is followed to.
pub const FETCH_LIMIT: &str = "showPagesFetchLimit";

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
    Setting {
        name: FETCH_LIMIT,
        label: "Show Pages Fetch Limit",
        kind: SettingKind::Number,
        help: "The number of show pages should Prowlarr fetch when searching. Default: 2.",
        required: false,
        default: "",
    },
];

pub const SPEC: Spec = Spec {
    id: "shazbat",
    name: "Shazbat",
    implementation: "Shazbat",
    description: "Shazbat is a PRIVATE Torrent Tracker with highly curated TV content",
    language: "en-US",
    links: &["https://www.shazbat.tube/"],
    legacy: &["https://www.shazbat.tv/"],
    privacy: Privacy::Private,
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
    pages: false,
    lengths: &[],
    query_limit: None,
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

/// Redirects followed for one request, as .NET's client allows.
const MAX_REDIRECTS: u32 = 5;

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
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> Shazbat {
        let mappings = CATEGORIES
            .iter()
            .map(|&(tracker, standard)| Mapping {
                tracker: tracker.to_string(),
                standard,
                custom: None,
                desc: None,
                default: false,
            })
            .collect();
        let caps = Caps {
            limits: Some((PAGE, PAGE)),
            search: Mode { params: vec!["q"] },
            tv: Mode { params: vec!["q", "season", "ep"] },
            map: CategoryMap { mappings },
            tags: vec![("scene", "Uploader follows scene rules")],
            ..Caps::default()
        };
        let shows = fetch_limit(get(FETCH_LIMIT)).unwrap_or(SHOWS_DEFAULT as usize);
        Shazbat { base, username: get("username").to_string(), password: get("password").to_string(), shows, caps }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        let mut s = vec![self.username.as_str(), self.password.as_str()];
        s.retain(|x| !x.trim().is_empty());
        s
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
            state,
            logged_in: false,
            login: Session::new(),
            shows: Vec::new(),
            next: 0,
            free: false,
            rows: Vec::new(),
            tally: Rows::default(),
            result: None,
            categories: query.categories.clone(),
            clock,
        }
    }

    pub(crate) fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> GrabRun<'a> {
        GrabRun { session, url: link.to_string(), hops: 0, waiting: false, result: None }
    }

    fn login_request(&self) -> Request {
        let url = format!("{}login", self.base);
        let mut body = String::new();
        for (k, v) in [
            ("referer", ""),
            ("query", ""),
            ("tv_timezone", "0"),
            ("username", self.username.as_str()),
            ("password", self.password.as_str()),
        ] {
            push_pair(&mut body, k, v);
        }
        let headers = vec![
            ("Content-Type".to_string(), "application/x-www-form-urlencoded".to_string()),
            ("Referer".to_string(), url.clone()),
        ];
        Request { method: Method::Post, url, headers, body: Some(body) }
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

fn accept() -> (String, String) {
    ("Accept".to_string(), "text/html".to_string())
}

fn xhr() -> (String, String) {
    ("X-Requested-With".to_string(), "XMLHttpRequest".to_string())
}

/// .NET's `string.Trim()`: white space as .NET has it, both ends.
fn net_trim(s: &str) -> &str {
    s.trim_matches(char::is_whitespace)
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
    redirect(from, resp).is_some_and(|to| to.to_lowercase().contains("login"))
        || lower.contains("sign in now")
        || (script && lower.contains("fullredirect") && lower.contains("login"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    LoginDue,
    LoginWait,
    LoginFollow,
    List,
    ListWait,
    Show,
    ShowWait,
    Finished,
}

/// A Shazbat search in progress.
pub struct SearchRun<'a> {
    t: &'a Shazbat,
    session: &'a mut Session,
    /// The search's request without the session (none: the site is not asked).
    search: Option<Request>,
    /// The address asked now (the list, the login, a show's tab, or a redirect of them).
    url: String,
    hops: u32,
    state: State,
    /// A login ran (or was adopted) in this search: the list is read as it comes.
    logged_in: bool,
    /// The login's cookies so far.
    login: Session,
    /// The shows' ids the list links, those to follow, in its order.
    shows: Vec<String>,
    next: usize,
    /// The list's page shows the freeleech banner: every row free.
    free: bool,
    rows: Vec<(Release, u64)>,
    tally: Rows,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
    clock: Clock<'a>,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::LoginDue => {
                self.state = State::LoginWait;
                self.login = Session::new();
                self.hops = 0;
                let r = self.t.login_request();
                self.url = r.url.clone();
                Step::Request(r)
            }
            State::LoginFollow => {
                self.state = State::LoginWait;
                let headers = self.login.header().map(|c| vec![("Cookie".to_string(), c)]).unwrap_or_default();
                Step::Request(Request { method: Method::Get, url: self.url.clone(), headers, body: None })
            }
            State::List => {
                self.state = State::ListWait;
                let mut r = self.search.clone().unwrap_or_else(|| Request {
                    method: Method::Get,
                    url: self.url.clone(),
                    headers: Vec::new(),
                    body: None,
                });
                if self.hops > 0 {
                    r.url = self.url.clone();
                }
                r.headers.extend(self.session.header().map(|c| ("Cookie".to_string(), c)));
                Step::Request(r)
            }
            State::Show => {
                self.state = State::ShowWait;
                let mut r = self.t.show_request(&self.shows[self.next - 1], self.session);
                if self.hops > 0 {
                    r.url = self.url.clone();
                }
                self.url = r.url.clone();
                Step::Request(r)
            }
            State::Finished => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::LoginWait | State::ListWait | State::ShowWait => panic!("Shazbat: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        match self.state {
            State::LoginWait => {
                self.login.absorb(&resp.headers);
                let page = String::from_utf8_lossy(&resp.body).into_owned();
                if let Some(to) = redirect(&self.url, &resp) {
                    if self.hops >= MAX_REDIRECTS {
                        return self.finish(Err(SearchError::Login(LoginError::Redirects(format!(
                            "more than {MAX_REDIRECTS}"
                        )))));
                    }
                    self.hops += 1;
                    self.url = to;
                    self.state = State::LoginFollow;
                    return;
                }
                if resp.status >= 400 {
                    return self.finish(Err(SearchError::Login(LoginError::Status(resp.status))));
                }
                if asks_login(&self.url, &resp, &page, true) {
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
                let page = String::from_utf8_lossy(&resp.body).into_owned();
                if asks_login(&self.url, &resp, &page, true)
                    && !self.logged_in
                    && !matches!(resp.status, 429 | 500..=599)
                {
                    self.session.clear();
                    self.state = State::LoginDue;
                    return;
                }
                // Another redirect is not followed: its page read (observed `redirect-page`).
                if matches!(resp.status, 429 | 500..=599) {
                    return self.finish(Err(SearchError::Status(resp.status)));
                }
                self.session.absorb(&resp.headers);
                let doc = Document::parse(&page);
                self.free = free(&doc);
                read(self.t, &doc, self.free, &self.clock, &mut self.tally, &mut self.rows);
                let mut shows = Vec::new();
                for n in selectors().shows.select_all(&doc, DOCUMENT) {
                    if shows.len() == self.t.shows {
                        break;
                    }
                    shows.push(doc.attr(n, "data-id").unwrap_or("").to_string());
                }
                self.shows = shows;
                self.next = 0;
                self.next_show();
            }
            State::ShowWait => {
                let page = String::from_utf8_lossy(&resp.body).into_owned();
                if asks_login(&self.url, &resp, &page, false) {
                    self.session.clear();
                    return self.finish(Err(SearchError::Login(LoginError::Rejected("We are being redirected to the Shazbat login page. Most likely your session expired or was killed.".into()))));
                }
                // Another redirect is not followed: its page read (observed `tab-redirect`).
                if resp.status >= 400 {
                    return self.finish(Err(SearchError::Status(resp.status)));
                }
                let doc = Document::parse(&page);
                let free = self.free || free(&doc);
                read(self.t, &doc, free, &self.clock, &mut self.tally, &mut self.rows);
                self.next_show();
            }
            _ => panic!("Shazbat: an answer nobody asked for"),
        }
    }

    /// The list asked (again) with the session.
    fn ask_list(&mut self) {
        self.hops = 0;
        self.url = self.search.as_ref().map(|r| r.url.clone()).unwrap_or_default();
        self.state = State::List;
    }

    /// The next show's tab asked, or the search ended when none is left.
    fn next_show(&mut self) {
        if self.next < self.shows.len() {
            self.next += 1;
            self.hops = 0;
            self.state = State::Show;
            return;
        }
        let mut releases = Releases::default();
        releases.reserve(self.rows.len(), 256);
        for (release, peers) in std::mem::take(&mut self.rows) {
            if dredgr_engine::categories::wanted(&release.categories, &self.categories) {
                releases.push_with_peers(&release, Some(peers));
            }
        }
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
        matches!(self.state, State::LoginDue | State::LoginWait | State::LoginFollow)
    }

    pub fn adopt_session(&mut self, session: Session) {
        assert_eq!(self.state, State::LoginDue, "Shazbat: adopt_session without a login due");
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

/// Where a redirect answer sends the request, if it is one.
fn redirect(from: &str, resp: &Response) -> Option<String> {
    if !matches!(resp.status, 300..=303 | 307 | 308) {
        return None;
    }
    let location = resp.header("location").map(str::trim).filter(|l| !l.is_empty())?;
    Some(dredgr_engine::release::resolve_url(from, location))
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

/// A Shazbat grab: the file with the session's cookies, redirects followed.
pub struct GrabRun<'a> {
    session: &'a mut Session,
    url: String,
    hops: u32,
    waiting: bool,
    result: Option<Result<Grabbed, SearchError>>,
}

impl GrabRun<'_> {
    pub fn step(&mut self) -> Step {
        assert!(!self.waiting, "Shazbat: stepped while an answer is owed");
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
        assert!(self.waiting, "Shazbat: an answer nobody asked for");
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
