//! UniOtaku, a Brazilian semi-private anime tracker, whose protocol Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/Uniotaku.cs` speaks (read as data, the custom-code rule); no
//! page of the site could be read without an account. Checked against Prowlarr in the mock:
//! goldens `native/uniotaku.json` and `uniotaku-clock.json` (`cargo xt compare native uniotaku`),
//! replayed by `compare_native::replay`.
//!
//! - Login: `POST <base>account-login.php` with `username`, `password` and `manter=1`; the
//!   session is the answer's cookies, taken when it sets both `uid` and `pass`; otherwise the
//!   text of `.login-content span.text-red` is the error.
//! - Search: `GET <base>torrents_.php?categoria=<c>&grupo=0&status=<0|1>&ordenar=0&start=0&
//!   length=100&search[value]=<%term%>&search[regex]=false`; `<c>` the one site category asked,
//!   `0` for none or several; the term's runs of ` ` to `.` and `_` a `%`, one before and after.
//!   One page of 100. An answer that is not the site's JSON is a session ended: log in, ask once
//!   more (EXPLAINED `uniotaku-session-ended`: Prowlarr does not).
//! - Answer ([`read`]): DataTables' `{"data": [[cell, ..], ..]}`, the cells HTML: the details
//!   link (its text the title, the group's link after it in brackets), the category's image
//!   (its `alt` the category's name), seeders, leechers, snatches, the size. No date: the n-th
//!   row was published n minutes ago (Prowlarr's).
//! - Grab: the details page, then its `download.php?id=..` link.
//! - Differences: see `SPEC.declared` and `verify/EXPLAINED.toml` (`uniotaku-*`).

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::css::Selector;
use dredgr_engine::date::{Clock, Timestamp};
use dredgr_engine::definition::Privacy;
use dredgr_engine::html::{DOCUMENT, Document};
use dredgr_engine::login::{LoginError, Session};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Grabbed, Method, Outcome, Query, Request, Response, SearchError, Step};
use serde::de::MapAccess;

use crate::shape::{self, Field, List, Obj, Object, next, skip};
use crate::xspeeds::session_get;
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
    Setting {
        name: "freeleechOnly",
        label: "Freeleech Only",
        kind: SettingKind::Checkbox,
        help: "Search Freeleech torrents only",
        required: false,
        default: "false",
    },
];

pub const SPEC: Spec = Spec {
    id: "uniotaku",
    name: "UniOtaku",
    implementation: "Uniotaku",
    description: "UniOtaku is a BRAZILIAN Semi-Private Torrent Tracker for ANIME",
    language: "pt-BR",
    links: &["https://tracker.uniotaku.com/"],
    legacy: &[],
    privacy: Privacy::SemiPrivate,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-login-first",
        "native-force-save",
        "rows-left-out",
        "uniotaku-session-ended",
        "uniotaku-no-name",
        "uniotaku-out-of-range",
        "uniotaku-magnet",
    ],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Prowlarr's spacing between requests to the site.
pub const SPACING: Duration = Duration::from_secs(2);

/// Redirects a grab may take (Prowlarr's: the fifth ends it).
const MAX_REDIRECTS: u32 = 4;

/// The ratio Prowlarr writes for every torrent (no seed time).
const MINIMUM_RATIO: f64 = 0.7;

/// The site's categories: its id, the standard category, its name (Prowlarr's mapping, in its
/// order; a row's category is found by its name).
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("28", 5070, "Anime"),
    ("47", 2020, "Filme"),
    ("48", 5070, "OVA"),
    ("49", 7030, "Mangá"),
    ("50", 5050, "Dorama"),
    ("51", 3000, "OST"),
    ("52", 5070, "Anime Completo"),
    ("53", 7030, "Mangá Completo"),
    ("54", 5050, "Dorama Completo"),
    ("55", 6000, "Hentai"),
    ("56", 6070, "H Doujinshi"),
    ("57", 5050, "Tokusatsu"),
    ("58", 5050, "Live Action"),
];

/// The category of a row without a category image (Prowlarr's default).
const DEFAULT_CATEGORY: &str = "Anime";

/// What the login says when the page names no reason (Prowlarr's words).
const UNKNOWN: &str = "Unknown error message, please report.";
/// What a search says of an answer that is not the site's JSON right after a login.
const NOT_RESULTS: &str =
    "UniOtaku answered the search right after logging in with something that is not its list of torrents";

#[derive(Debug)]
pub struct Uniotaku {
    pub(crate) base: String,
    username: String,
    password: String,
    freeleech: bool,
    pub(crate) caps: Caps,
}

impl Uniotaku {
    /// Both credentials required (Prowlarr's validator, `UserPassTorrentBaseSettings`: checked
    /// by the [`Spec`]).
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> Uniotaku {
        let mappings = CATEGORIES
            .iter()
            .map(|&(tracker, standard, desc)| Mapping {
                tracker: tracker.into(),
                standard,
                custom: Some(custom_id(tracker)),
                desc: Some(desc.into()),
                default: false,
            })
            .collect();
        let caps = Caps {
            search: Mode { params: vec!["q"] },
            tv: Mode { params: vec!["q", "season", "ep"] },
            movie: Mode { params: vec!["q"] },
            music: Mode { params: vec!["q"] },
            book: Mode { params: vec!["q"] },
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        Uniotaku {
            base,
            username: get("username").to_string(),
            password: get("password").to_string(),
            freeleech: get("freeleechOnly") == "true",
            caps,
        }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        let mut s = vec![self.username.as_str(), self.password.as_str()];
        s.retain(|x| !x.trim().is_empty());
        s
    }

    /// The search's address; none when the site is not asked (a category it does not have).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        // The term alone, a show's season and episode not sent (observed `tv-ep`, `tv-date`).
        let term = wildcards(term::sanitized(q.q.as_deref().unwrap_or("")).trim());
        // One site category is asked as it is; none or several as `0` (the site takes one).
        let cats = self.caps.map.tracker_categories(&q.categories);
        let category = match cats.as_slice() {
            [one] => one.as_str(),
            _ => "0",
        };
        let mut query = String::new();
        push_pair(&mut query, "categoria", category);
        push_pair(&mut query, "grupo", "0");
        push_pair(&mut query, "status", if self.freeleech { "1" } else { "0" });
        push_pair(&mut query, "ordenar", "0");
        push_pair(&mut query, "start", "0");
        push_pair(&mut query, "length", "100");
        push_pair(&mut query, "search[value]", &term);
        push_pair(&mut query, "search[regex]", "false");
        Some(format!("{}torrents_.php?{query}", self.base))
    }

    fn login_request(&self) -> Request {
        let mut body = String::new();
        push_pair(&mut body, "username", &self.username);
        push_pair(&mut body, "password", &self.password);
        push_pair(&mut body, "manter", "1");
        let headers = vec![
            ("Content-Type".into(), "application/x-www-form-urlencoded".into()),
            ("Referer".into(), self.base.clone()),
        ];
        Request { method: Method::Post, url: format!("{}account-login.php", self.base), headers, body: Some(body) }
    }

    pub(crate) fn search<'a>(&'a self, session: &'a mut Session, query: &Query, clock: Clock<'a>) -> SearchRun<'a> {
        let url = self.search_url(query);
        let state = match &url {
            None => State::Finished,
            Some(_) if session.is_empty() => State::LoginDue,
            Some(_) => State::Search,
        };
        SearchRun {
            t: self,
            session,
            url,
            state,
            logged_in: false,
            at: String::new(),
            hops: 0,
            result: None,
            categories: query.categories.clone(),
            clock,
        }
    }

    pub(crate) fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> GrabRun<'a> {
        GrabRun {
            base: &self.base,
            session,
            url: link.to_string(),
            details: true,
            hops: 0,
            waiting: false,
            result: None,
        }
    }
}

/// Prowlarr's term: runs of ` ` to `.` (``!"#$%&'()*+,-.``) and `_` each a `%`, and a `%`
/// before and after; no term, none.
fn wildcards(term: &str) -> String {
    if term.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(term.len() + 2);
    out.push('%');
    let mut gap = false;
    for c in term.chars() {
        if matches!(c, ' '..='.' | '_') {
            if !gap {
                out.push('%');
            }
            gap = true;
        } else {
            gap = false;
            out.push(c);
        }
    }
    out.push('%');
    out
}

/// Where an answer sends the client: its redirect's `Location`, or a `Refresh` header's `url=`,
/// resolved against `from`.
fn next_page(from: &str, resp: &Response) -> Option<String> {
    let to = if (300..400).contains(&resp.status) {
        resp.header("location")?
    } else {
        let refresh = resp.header("refresh")?;
        let (_, rest) = refresh.split_once(';')?;
        let rest = rest.trim_start();
        if rest.len() < 4 || !rest[..4].eq_ignore_ascii_case("url=") {
            return None;
        }
        rest[4..].trim_matches(|c: char| c.is_whitespace() || c == '\'' || c == '"')
    };
    let to = to.trim();
    (!to.is_empty()).then(|| dredgr_engine::release::resolve_url(from, to))
}

fn has_cookie(session: &Session, name: &str) -> bool {
    session.cookies().iter().any(|(n, _)| n == name)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    LoginDue,
    LoginWait,
    Search,
    SearchWait,
    Finished,
}

pub struct SearchRun<'a> {
    t: &'a Uniotaku,
    session: &'a mut Session,
    url: Option<String>,
    state: State,
    /// A login ran (or was adopted) in this search: the next answer is read as it is.
    logged_in: bool,
    /// Where the search's redirect leads (empty: the search's own address).
    at: String,
    hops: u32,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
    clock: Clock<'a>,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::LoginDue => {
                self.state = State::LoginWait;
                self.session.clear();
                self.at.clear();
                self.hops = 0;
                Step::Request(self.t.login_request())
            }
            State::Search => {
                self.state = State::SearchWait;
                let url = if self.at.is_empty() {
                    self.url.as_deref().expect("a search with an address")
                } else {
                    self.at.as_str()
                };
                let mut req = session_get(&self.t.base, url, self.session);
                req.headers.push(("Accept".into(), "text/html".into()));
                Step::Request(req)
            }
            State::Finished => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::LoginWait | State::SearchWait => panic!("UniOtaku: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        match self.state {
            State::LoginWait => self.read_login(resp),
            State::SearchWait => self.read_search(resp),
            _ => panic!("UniOtaku: an answer nobody asked for"),
        }
    }

    /// The form's answer, not followed: logged in when it is no error and sets both `uid` and
    /// `pass` (observed `login`, `login-200`; `login-500-cookies` fails, `login-no-uid`,
    /// `login-uid-only` are refused).
    fn read_login(&mut self, resp: Response) {
        let mut cookies = Session::new();
        cookies.absorb(&resp.headers);
        if resp.status >= 400 {
            self.session.clear();
            return self.finish(Err(SearchError::Login(LoginError::Status(resp.status))));
        }
        if has_cookie(&cookies, "uid") && has_cookie(&cookies, "pass") {
            *self.session = cookies;
            self.logged_in = true;
            self.state = State::Search;
            return;
        }
        self.session.clear();
        self.finish(Err(SearchError::Login(LoginError::Rejected(error_text(&String::from_utf8_lossy(&resp.body))))));
    }

    fn read_search(&mut self, resp: Response) {
        self.session.absorb(&resp.headers);
        let from = if self.at.is_empty() { self.url.clone().unwrap_or_default() } else { std::mem::take(&mut self.at) };
        // A redirect, or a page that sends the browser on (`Refresh: 0; url=..`): before a login
        // in this search the session ended, log in and ask once more (EXPLAINED
        // `uniotaku-session-ended`); after one it is followed and what it leads to read, as
        // Prowlarr's client does (observed `redirect-login`, `redirect-other`, `refresh-login`).
        if resp.status != 429
            && resp.status < 500
            && let Some(to) = next_page(&from, &resp)
        {
            if !self.logged_in {
                self.state = State::LoginDue;
                return;
            }
            if self.hops >= MAX_REDIRECTS {
                return self.finish(Err(SearchError::Redirects(format!(
                    "UniOtaku redirected the search more than {MAX_REDIRECTS} times"
                ))));
            }
            self.hops += 1;
            self.at = to;
            self.state = State::Search;
            return;
        }
        self.hops = 0;
        let read = match resp.status {
            s @ (429 | 500..=599) => Err(SearchError::Status(s)),
            300..=399 => Err(SearchError::Status(resp.status)),
            // Any other answer is read, 4xx too (observed `e400`, `e404`: rows read).
            _ => match read(self.t, &resp.body, &self.clock, &self.categories) {
                // Not the site's JSON (the login page a redirect led to, an empty answer): the
                // session ended, log in and ask once more (EXPLAINED `uniotaku-session-ended`:
                // Prowlarr reads it as the answer while it holds the cookies).
                Err(SearchError::Response(_)) if !self.logged_in => {
                    self.state = State::LoginDue;
                    return;
                }
                Err(SearchError::Response(why)) => Err(SearchError::Response(format!("{NOT_RESULTS}: {why}"))),
                r => r,
            },
        };
        self.finish(read);
    }

    fn finish(&mut self, r: Result<Outcome, SearchError>) {
        self.result = Some(r);
        self.state = State::Finished;
    }

    pub fn login_due(&self) -> bool {
        self.state == State::LoginDue
    }

    pub fn logging_in(&self) -> bool {
        matches!(self.state, State::LoginDue | State::LoginWait)
    }

    pub fn adopt_session(&mut self, session: Session) {
        assert_eq!(self.state, State::LoginDue, "UniOtaku: adopt_session without a login due");
        *self.session = session;
        self.logged_in = true;
        self.state = State::Search;
    }

    pub fn session(&self) -> &Session {
        self.session
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// The login page's reason, trimmed, or Prowlarr's words for none.
fn error_text(page: &str) -> String {
    let doc = Document::parse(page);
    selectors()
        .error
        .select_first(&doc, DOCUMENT)
        .map(|e| net_trim(&doc.text(e)).to_string())
        .filter(|e| !e.is_empty())
        .unwrap_or_else(|| UNKNOWN.to_string())
}

/// .NET's `string.Trim()`: white space as .NET has it, both ends.
fn net_trim(s: &str) -> &str {
    s.trim_matches(char::is_whitespace)
}

struct Selectors {
    error: Selector,
    details: Selector,
    group: Selector,
    category: Selector,
    free: Selector,
    silver: Selector,
    download: Selector,
}

fn selectors() -> &'static Selectors {
    static S: std::sync::OnceLock<Selectors> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let s = |t: &str| Selector::new(t).expect("UniOtaku's selectors compile");
        Selectors {
            error: s(".login-content span.text-red"),
            details: s("a[href^=\"torrents-details.php?id=\"]"),
            group: s("a[href*=\"teams-view.php?id=\"]"),
            category: s("img[alt]"),
            free: s("img[src*=\"images/free.gif\"]"),
            silver: s("img[src*=\"images/silverdownload.gif\"]"),
            download: s("a[href^=\"download.php?id=\"]"),
        }
    })
}

/// The answer: its last `data` (a key given twice, as a `JObject` keeps it).
#[derive(Default)]
struct Page<'a> {
    data: Option<List<List<Field<'a>>>>,
}

impl<'de> Object<'de> for Page<'de> {
    fn field<A: MapAccess<'de>>(&mut self, key: &str, a: &mut A) -> Result<(), A::Error> {
        match key {
            "data" => self.data = Some(next(a)?),
            _ => skip(a)?,
        }
        Ok(())
    }
}

/// The answer's releases, in the site's order: the body read as UTF-8 and as JSON as
/// Newtonsoft's `JObject.Parse` reads it (comments, trailing commas); an object whose `data` is
/// a list; anything else fails.
fn read(t: &Uniotaku, body: &[u8], clock: &Clock<'_>, requested: &[u32]) -> Result<Outcome, SearchError> {
    let body = String::from_utf8_lossy(body);
    let text = crate::torrentday::relaxed(&body);
    let fixed = crate::strict::without_trailing_commas(text.as_bytes());
    let doc = shape::from_slice::<Obj<Page>>(fixed.as_deref().unwrap_or(text.as_bytes()))
        .map_err(|e| SearchError::Response(format!("not the site's JSON: {e}")))?;
    let rows = match doc {
        Obj::Is(Page { data: Some(List::Items(rows)) }) => rows,
        Obj::Is(Page { data: Some(List::Other(_)) }) => {
            return Err(SearchError::Response("the answer's `data` is not a list".into()));
        }
        Obj::Is(Page { data: Some(List::Null) | None }) => {
            return Err(SearchError::Response("the answer has no `data`".into()));
        }
        Obj::Other(_) => return Err(SearchError::Response("the answer is not an object".into())),
    };
    let mut releases = Releases::default();
    releases.reserve(rows.len(), 256);
    let mut tally = Rows::default();
    let mut seen = std::collections::HashSet::new();
    for (i, row) in rows.iter().enumerate() {
        // The n-th row published n minutes before now (Prowlarr's; the site gives no date).
        let published = Timestamp(clock.now.0 - 60 * (i as i64 + 1));
        if let Some(Some((release, peers))) = tally.count(torrent(t, row, published, requested))?
            && seen.insert(release.guid.clone())
        {
            releases.push_with_peers(&release, peers);
        }
    }
    tally.end(releases)
}

/// A cell's HTML: a cell that is not a text holds none (observed `details-null`, `cat-null`,
/// `group-number`); a missing cell fails the row (`group-missing`, `cells-seven`).
fn html<'r>(row: &'r [Field<'_>], i: usize, what: &str) -> Result<&'r str, SearchError> {
    match row.get(i) {
        Some(Field::Text(t)) => Ok(t),
        Some(_) => Ok(""),
        None => Err(SearchError::Row(format!("a row without its {what}"))),
    }
}

/// `Value<int>`, within 32 bits; below 0 written as 0 (EXPLAINED `uniotaku-out-of-range`).
fn count(row: &[Field<'_>], i: usize, what: &str) -> Result<u64, SearchError> {
    let n = crate::scenehd::whole(
        Some(row.get(i).ok_or_else(|| SearchError::Row(format!("a row without its {what}")))?),
        what,
        |n| i32::try_from(n).is_ok(),
    )?;
    Ok(n.max(0) as u64)
}

/// The size: `Value<string>` (a number as its digits), read as Prowlarr reads sizes; null or
/// missing fails the row (observed `size-null`, `size-number`).
fn size(row: &[Field<'_>]) -> Result<i64, SearchError> {
    let text = match row.get(6) {
        Some(Field::Text(t)) => t.to_string(),
        Some(Field::Int(n)) => n.to_string(),
        _ => return Err(SearchError::Row("a row without its size".into())),
    };
    dredgr_engine::release::parse_size(&text).map_err(|e| SearchError::Row(e.to_string()))
}

fn torrent(
    t: &Uniotaku,
    row: &List<Field<'_>>,
    published: Timestamp,
    requested: &[u32],
) -> Result<Option<(Release, Option<u64>)>, SearchError> {
    let List::Items(row) = row else {
        return Err(SearchError::Row("a row that is not a list".into()));
    };
    let sel = selectors();
    let missing = |what: &str| SearchError::Row(format!("a row without its {what}"));
    let cell = Document::parse(html(row, 0, "details")?);
    // No details link, or one without a name, is no release (EXPLAINED `uniotaku-no-name`:
    // Prowlarr writes the group alone, the site's address its link).
    let link = sel.details.select_first(&cell, DOCUMENT).ok_or_else(|| missing("details link"))?;
    let mut title = net_trim(&cell.text(link)).to_string();
    if title.is_empty() {
        return Err(missing("name"));
    }
    let group_cell = Document::parse(html(row, 7, "group")?);
    if let Some(g) = sel.group.select_first(&group_cell, DOCUMENT) {
        let group = cell_text(&group_cell, g);
        if !group.is_empty() {
            title = format!("{title} [{group}]");
        }
    }
    let details = format!("{}{}", t.base, cell.attr(link, "href").unwrap_or(""));
    let category_cell = Document::parse(html(row, 1, "category")?);
    let name = sel
        .category
        .select_first(&category_cell, DOCUMENT)
        .and_then(|i| category_cell.attr(i, "alt"))
        .map_or(DEFAULT_CATEGORY, net_trim);
    let categories = categories(name);
    if !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    let seeders = count(row, 3, "seeders")?;
    let leechers = count(row, 4, "leechers")?;
    let grabs = count(row, 5, "snatches")?;
    let size = size(row)?;
    let download_volume_factor = if sel.free.select_first(&cell, DOCUMENT).is_some() {
        0.0
    } else if sel.silver.select_first(&cell, DOCUMENT).is_some() {
        0.5
    } else {
        1.0
    };
    let release = Release {
        title,
        guid: Some(details.clone()),
        details: Some(details.clone()),
        download: Some(details),
        categories,
        size: Some(size),
        grabs: Some(grabs),
        seeders: Some(seeders),
        leechers: Some(leechers),
        published,
        download_volume_factor: Some(download_volume_factor),
        upload_volume_factor: Some(1.0),
        minimum_ratio: Some(MINIMUM_RATIO),
        ..Release::default()
    };
    Ok(Some((release, Some(seeders + leechers))))
}

fn cell_text(doc: &Document, id: dredgr_engine::html::NodeId) -> String {
    net_trim(&doc.text(id)).to_string()
}

/// A site category's standard and custom categories, found by its name in any case.
fn categories(name: &str) -> Vec<u32> {
    CATEGORIES
        .iter()
        .filter(|(.., desc)| desc.to_lowercase() == name.to_lowercase())
        .flat_map(|&(tracker, standard, _)| [standard, custom_id(tracker)])
        .collect()
}

/// A UniOtaku grab: the details page with the session's cookies, then the file at its download
/// link, redirects followed (a magnet given as it is).
pub struct GrabRun<'a> {
    base: &'a str,
    session: &'a mut Session,
    url: String,
    /// The details page is asked (not the file yet).
    details: bool,
    hops: u32,
    waiting: bool,
    result: Option<Result<Grabbed, SearchError>>,
}

impl GrabRun<'_> {
    pub fn step(&mut self) -> Step {
        assert!(!self.waiting, "stepped while an answer is owed");
        match self.result.take() {
            None => {
                self.waiting = true;
                let mut req = session_get(self.base, &self.url, self.session);
                if self.details {
                    req.headers.push(("Accept".into(), "text/html".into()));
                }
                Step::Request(req)
            }
            Some(Ok(g)) => Step::Done(Ok(Outcome { releases: Releases::default(), grabbed: Some(g), unread: None })),
            Some(Err(e)) => Step::Done(Err(e)),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert!(self.waiting, "an answer nobody asked for");
        self.waiting = false;
        if self.details {
            self.result = match resp.status {
                200..=299 => {
                    let page = Document::parse(&String::from_utf8_lossy(&resp.body));
                    match selectors().download.select_first(&page, DOCUMENT).and_then(|a| page.attr(a, "href")) {
                        Some(href) => {
                            self.details = false;
                            self.url = format!("{}{}", self.base, net_trim(href));
                            None
                        }
                        None => {
                            Some(Err(SearchError::NoLink(format!("no download link on the details page {}", self.url))))
                        }
                    }
                }
                // The details page's failure is the release's, not the site's: no back-off
                // (observed `grab-details-404`, `grab-details-500`, `grab-details-redirect`).
                s => Some(Err(SearchError::NoLink(format!("the details page {} answered {s}", self.url)))),
            };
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
    use dredgr_engine::date::{Clock, FixedZone, Timestamp};
    use dredgr_engine::login::{LoginError, Session};
    use dredgr_engine::search::{Grabbed, Method, Query, Response, SearchError, SearchType};

    use super::{NOT_RESULTS, UNKNOWN, Uniotaku, read, wildcards};
    use crate::{Inner, NativeRun, run_blocking};

    const BASE: &str = "https://tracker.uniotaku.com/";
    const NOW: Timestamp = Timestamp(1_795_000_000);
    const LOCAL: FixedZone = FixedZone(3600);

    fn uo(free: &str) -> Uniotaku {
        Uniotaku::new(BASE.into(), |n| match n {
            "username" => " a&b ",
            "password" => "p é-fake",
            "freeleechOnly" => free,
            _ => "",
        })
    }

    fn q(kind: SearchType, text: &str, season: &str, ep: &str, categories: Vec<u32>) -> Query {
        let some = |v: &str| (!v.is_empty()).then(|| v.to_string());
        Query { kind, q: some(text), season: some(season), ep: some(ep), categories, ..Query::default() }
    }

    /// The requests as Prowlarr's (golden `native/uniotaku.json`, `modes-*`, `cats-*`,
    /// `freeleech`): the term's runs of ` ` to `.` and `_` a `%`, one at each end; a show's
    /// season and episode not sent; one site category as it is, none or several `0`.
    #[test]
    fn requests_are_prowlarrs() {
        let t = uo("false");
        let at = |cat: &str, term: &str| {
            Some(format!(
                "{BASE}torrents_.php?categoria={cat}&grupo=0&status=0&ordenar=0&start=0&length=100&search[value]={term}&search[regex]=false"
            ))
        };
        assert_eq!(t.search_url(&q(SearchType::Search, "", "", "", vec![])), at("0", ""));
        assert_eq!(
            t.search_url(&q(SearchType::Search, "Some.Anime.2020", "", "", vec![])),
            at("0", "%25Some%25Anime%252020%25")
        );
        assert_eq!(
            t.search_url(&q(SearchType::Search, "  lead  and   trail  ", "", "", vec![])),
            at("0", "%25lead%25and%25trail%25")
        );
        assert_eq!(
            t.search_url(&q(
                SearchType::Search,
                "Some Anime (2020) [x] a_b c-d e,f g!h #1 $2 'q' \"r\" *s+ t/u ~v :w",
                "",
                "",
                vec![]
            )),
            at(
                "0",
                "%25Some%25Anime%252020%25%5Bx%5D%25a%25b%25c%25d%25ef%25gh%251%252%25q%25r%25s%25t%2Fu%25v%25w%25"
            )
        );
        assert_eq!(t.search_url(&q(SearchType::Search, " -._ ", "", "", vec![])), at("0", "%25%25%25"));
        assert_eq!(t.search_url(&q(SearchType::Tv, "Some Anime", "1", "2", vec![])), at("0", "%25Some%25Anime%25"));
        assert_eq!(t.search_url(&q(SearchType::Tv, "", "1", "", vec![])), at("0", ""));
        assert_eq!(t.search_url(&q(SearchType::Search, "", "", "", vec![2000])), at("47", ""));
        assert_eq!(t.search_url(&q(SearchType::Search, "", "", "", vec![5070])), at("0", ""));
        assert_eq!(t.search_url(&q(SearchType::Search, "", "", "", vec![100_028])), at("28", ""));
        assert_eq!(t.search_url(&q(SearchType::Search, "", "", "", vec![100_047, 2000])), at("47", ""));
        assert_eq!(t.search_url(&q(SearchType::Search, "", "", "", vec![100_028, 100_048])), at("0", ""));
        assert_eq!(t.search_url(&q(SearchType::Search, "", "", "", vec![2040])), None);
        assert!(
            uo("true").search_url(&q(SearchType::Search, "", "", "", vec![])).expect("asked").contains("&status=1&")
        );
        assert_eq!((wildcards(""), wildcards("a"), wildcards("a -b")), (String::new(), "%a%".into(), "%a%b%".into()));
    }

    fn row(details: &str, cat: &str, counts: [&str; 3], size: &str, group: &str) -> String {
        format!("[{details:?},{cat:?},\"x\",{},{},{},{size},{group:?}]", counts[0], counts[1], counts[2])
    }

    fn link(id: u32, name: &str) -> String {
        format!("<a href=\"torrents-details.php?id={id}\"><b>{name}</b></a>")
    }

    fn read_rows(rows: &[String], requested: &[u32]) -> Result<Vec<dredgr_engine::release::Release>, SearchError> {
        let body = format!("{{\"draw\":0,\"data\":[{}]}}", rows.join(","));
        read(&uo("false"), body.as_bytes(), &Clock { now: NOW, zone: &LOCAL }, requested)
            .map(|o| o.releases.iter().map(|r| r.to_owned()).collect())
    }

    /// Rows (observed `rows` and the variant groups): the details link's text, the group after
    /// it; the category by its image's name in any case, `Anime` without one, a row of a name
    /// not known dropped; `Value<int>` counts (a negative one 0: EXPLAINED
    /// `uniotaku-out-of-range`), a row without a name, a cell or a count left out; the n-th row
    /// n minutes old.
    #[test]
    fn rows_are_read_as_observed() {
        let grp = "<a href=\"teams-view.php?id=7\"> Sub Grp </a>";
        let img = |alt: &str| format!("<img src=\"c.png\" alt=\"{alt}\">");
        let rows = [
            row(
                &format!("{} <img src=\"images/free.gif\">", link(1, " Some  Anime - 01 ")),
                &img("ANIME COMPLETO"),
                ["\"12\"", "\" 3 \"", "40"],
                "\"1,5 GB\"",
                grp,
            ),
            row(
                &format!("{} <img src=\"images/silverdownload.gif\">", link(2, "Film")),
                "",
                ["true", "12.5", "\"-2\""],
                "1234567",
                "",
            ),
            row(&link(3, "Unknown"), &img("Música"), ["1", "1", "1"], "\"1 GB\"", ""),
            row(&link(4, "Bad Count"), "", ["\"1,234\"", "1", "1"], "\"1 GB\"", ""),
            row("<b>No Link</b>", "", ["1", "1", "1"], "\"1 GB\"", grp),
            format!("[{:?},null,\"x\",\"-3\",\"5\",\"0\",\"2 MB\",null]", link(1, "Same Link")),
            format!("[{:?},null,\"x\",\"1\",\"1\",\"1\",\"2 MB\"]", link(6, "Short")),
            format!("[{:?},null,\"x\",\"-3\",\"5\",\"0\",\"2 MB\",null]", link(7, "Negative")),
        ];
        let r = read_rows(&rows, &[]).expect("rows");
        let titles: Vec<&str> = r.iter().map(|x| x.title.as_str()).collect();
        assert_eq!(titles, ["Some  Anime - 01 [Sub Grp]", "Film", "Negative"]);
        assert_eq!(
            (r[0].categories.as_slice(), r[1].categories.as_slice()),
            (&[5070, 100_052][..], &[5070, 100_028][..])
        );
        assert_eq!(
            (r[0].download_volume_factor, r[1].download_volume_factor, r[2].download_volume_factor),
            (Some(0.0), Some(0.5), Some(1.0))
        );
        assert_eq!(
            (r[0].size, r[0].seeders, r[0].leechers, r[0].grabs),
            (Some(1_610_612_736), Some(12), Some(3), Some(40))
        );
        assert_eq!((r[1].size, r[1].seeders, r[1].leechers, r[1].grabs), (Some(1_234_567), Some(1), Some(12), Some(0)));
        assert_eq!((r[2].seeders, r[2].leechers), (Some(0), Some(5)));
        assert_eq!(r[0].details.as_deref(), Some("https://tracker.uniotaku.com/torrents-details.php?id=1"));
        assert_eq!(
            (r[0].download.as_deref(), r[0].minimum_ratio, r[0].upload_volume_factor),
            (r[0].details.as_deref(), Some(0.7), Some(1.0))
        );
        assert_eq!(
            (r[0].published, r[1].published, r[2].published),
            (Timestamp(NOW.0 - 60), Timestamp(NOW.0 - 120), Timestamp(NOW.0 - 480))
        );
        assert_eq!(read_rows(&rows, &[2000]).expect("rows").len(), 0);
        assert!(matches!(read_rows(&rows[3..5], &[]), Err(SearchError::Row(_))));
        for bad in ["", "[]", "null", "{\"data\":null}", "{\"data\":{}}", "{\"error\":\"x\"}", "\u{feff}{\"data\":[]}"]
        {
            assert!(
                matches!(
                    read(&uo("false"), bad.as_bytes(), &Clock { now: NOW, zone: &LOCAL }, &[]),
                    Err(SearchError::Response(_))
                ),
                "{bad:?}"
            );
        }
        for good in ["/* c */ {\"data\":[]}", "{\"data\":[],}", "{\"data\":null,\"data\":[]}"] {
            assert!(read(&uo("false"), good.as_bytes(), &Clock { now: NOW, zone: &LOCAL }, &[]).is_ok(), "{good:?}");
        }
    }

    fn answer(status: u16, headers: &[(&str, &str)], body: &str) -> Response {
        Response {
            status,
            headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            body: body.as_bytes().to_vec(),
        }
    }

    /// A request as sent: its method, path and query, cookie and body.
    type Sent = (Method, String, String, String);

    fn search(t: &Uniotaku, session: &mut Session, answers: Vec<Response>) -> (Vec<Sent>, Result<usize, SearchError>) {
        let mut sent = Vec::new();
        let mut left = answers.into_iter();
        let query = Query { kind: SearchType::Search, ..Query::default() };
        let out = run_blocking(
            NativeRun(Inner::Uniotaku(t.search(session, &query, Clock { now: NOW, zone: &LOCAL }))),
            |req| {
                let path = req.url.trim_start_matches(BASE).split('?').next().unwrap_or("").to_string();
                sent.push((
                    req.method,
                    path,
                    req.headers.iter().find(|(k, _)| k == "Cookie").map(|(_, v)| v.clone()).unwrap_or_default(),
                    req.body.clone().unwrap_or_default(),
                ));
                left.next().expect("an answer for every request")
            },
        );
        (sent, out.map(|o| o.releases.len()))
    }

    const ROWS: &str =
        "{\"data\":[[\"<a href=\\\"torrents-details.php?id=1\\\">A</a>\",\"\",\"\",\"1\",\"1\",\"1\",\"1 GB\",\"\"]]}";

    /// The login (golden `login`, `login-200`, `login-*`, `creds-escape`): the form, the session
    /// its answer's `uid` and `pass` cookies; a search redirected (or sent on by `Refresh`), or
    /// answered with a page that is not the site's JSON, logs in once more (EXPLAINED
    /// `uniotaku-session-ended`); after that login the redirect is followed and the search fails.
    #[test]
    fn sessions_end_and_log_in_again() {
        let t = uo("false");
        let ok = || {
            answer(
                302,
                &[("Set-Cookie", "uid=7; path=/"), ("Set-Cookie", "pass=s-1; path=/"), ("Location", "index.php")],
                "",
            )
        };
        let mut s = Session::new();
        let (sent, out) = search(&t, &mut s, vec![ok(), answer(200, &[], ROWS)]);
        assert_eq!(
            sent[0],
            (
                Method::Post,
                "account-login.php".into(),
                String::new(),
                "username=+a%26b+&password=p+%C3%A9-fake&manter=1".into()
            )
        );
        assert_eq!((sent[1].1.as_str(), sent[1].2.as_str(), out), ("torrents_.php", "uid=7; pass=s-1", Ok(1)));
        assert_eq!(search(&t, &mut s, vec![answer(200, &[], ROWS)]).0.len(), 1);
        let moved = || answer(302, &[("Location", "account-login.php?returnto=%2F")], "");
        let (sent, out) = search(&t, &mut s, vec![moved(), ok(), answer(200, &[], ROWS)]);
        assert_eq!(
            (sent.iter().map(|x| (x.0, x.1.as_str())).collect::<Vec<_>>(), out),
            (
                vec![
                    (Method::Get, "torrents_.php"),
                    (Method::Post, "account-login.php"),
                    (Method::Get, "torrents_.php")
                ],
                Ok(1)
            )
        );
        let (sent, out) = search(
            &t,
            &mut s,
            vec![answer(200, &[("Refresh", "0; url=account-login.php")], ""), ok(), answer(200, &[], ROWS)],
        );
        assert_eq!((sent.len(), sent[1].0, out), (3, Method::Post, Ok(1)));
        let (sent, out) = search(&t, &mut s, vec![answer(200, &[], "<form>"), ok(), answer(200, &[], ROWS)]);
        assert_eq!((sent.len(), out), (3, Ok(1)));
        let (sent, out) = search(&t, &mut s, vec![moved(), ok(), moved(), answer(200, &[], "<form>")]);
        assert_eq!(sent[3].1, "account-login.php");
        assert!(matches!(out, Err(SearchError::Response(ref why)) if why.starts_with(NOT_RESULTS)), "{out:?}");
        let refused = |answer: Response| search(&t, &mut Session::new(), vec![answer]).1;
        let wrong = "<div class=\"login-content\"><span class=\"text-red\"> Senha incorreta </span></div>";
        assert_eq!(
            refused(answer(200, &[], wrong)),
            Err(SearchError::Login(LoginError::Rejected("Senha incorreta".into())))
        );
        assert_eq!(
            refused(answer(302, &[("Set-Cookie", "uid=7"), ("Location", "index.php")], "")),
            Err(SearchError::Login(LoginError::Rejected(UNKNOWN.into())))
        );
        assert_eq!(
            refused(answer(500, &[("Set-Cookie", "uid=7"), ("Set-Cookie", "pass=s-1")], "")),
            Err(SearchError::Login(LoginError::Status(500)))
        );
        let held = || Session::from_cookies(vec![("uid".into(), "7".into()), ("pass".into(), "s-1".into())]);
        assert_eq!(search(&t, &mut held(), vec![answer(503, &[], "")]).1, Err(SearchError::Status(503)));
        assert_eq!(search(&t, &mut held(), vec![answer(404, &[], ROWS)]).1, Ok(1));
    }

    /// The grab (golden `rows`, `grab-*`): the details page, then the first
    /// `download.php?id=` link after the site's address; the details page failing or without
    /// the link is the release's failure (no back-off), the file's redirects followed.
    #[test]
    fn grabs_go_through_the_details_page() {
        let t = uo("false");
        let grab = |answers: Vec<Response>| {
            let mut s = Session::from_cookies(vec![("pass".into(), "s-1".into())]);
            let mut sent = Vec::new();
            let mut left = answers.into_iter();
            let out = run_blocking(
                NativeRun(Inner::UniotakuGrab(t.grab(&mut s, &format!("{BASE}torrents-details.php?id=1")))),
                |req| {
                    sent.push(req.url.clone());
                    left.next().expect("an answer for every request")
                },
            );
            (sent, out.map(|o| matches!(o.grabbed, Some(Grabbed::File(_)))))
        };
        let page = |link: &str| answer(200, &[], &format!("<html><a href=\"x.php\">x</a>{link}</html>"));
        let (sent, out) = grab(vec![
            page("<a href=\"download.php?id=1&amp;name=a.torrent\">DL</a><a href=\"download.php?id=2\">b</a>"),
            answer(302, &[("Location", "files/a.torrent")], ""),
            answer(200, &[], "d4:infoe"),
        ]);
        assert_eq!(
            (sent, out),
            (
                vec![
                    format!("{BASE}torrents-details.php?id=1"),
                    format!("{BASE}download.php?id=1&name=a.torrent"),
                    format!("{BASE}files/a.torrent")
                ],
                Ok(true)
            )
        );
        for (first, why) in [
            (page("<a href=\" download.php?id=1\">DL</a>"), "no download link"),
            (answer(404, &[], ""), "answered 404"),
            (answer(302, &[("Location", "account-login.php")], ""), "answered 302"),
        ] {
            let (sent, out) = grab(vec![first]);
            assert!(
                sent.len() == 1 && matches!(out, Err(SearchError::NoLink(ref w)) if w.contains(why)),
                "{why}: {out:?}"
            );
        }
    }
}
