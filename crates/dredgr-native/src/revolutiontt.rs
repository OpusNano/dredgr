//! RevoPeers, a general tracker, whose protocol Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/RevolutionTT.cs` speaks (read as data, the custom-code rule); no page of
//! the site could be read without an account. Formerly RevolutionTT (revott.me), it took the name
//! RevoPeers at revopeers.me in 2026-07 with the same pages (Jackett 0.25.103's RevoPeers asks
//! the same paths and reads the same table). Checked against Prowlarr in the mock: goldens
//! `native/revolutiontt.json` and `revolutiontt-clock.json` (`cargo xt compare native
//! revolutiontt`), replayed by `compare_native::replay`.
//!
//! - Login: `GET <base>login.php` (its cookies kept), then `POST <base>takelogin.php` with
//!   `username` and `password`, redirects followed; the session is the cookies, taken when the
//!   page holds `/logout.php`; otherwise the login failed (the site's reason is not read).
//! - Search: `GET <base>browse.php?incldead=1&titleonly=1&search=<term>`, an IMDb id (TV and
//!   movies) `titleonly=0&search=<tt..>` instead; `&c<id>=1` for every site category asked. One
//!   page, no paging. A redirect or a page without `/logout.php` is a session ended: log in, ask
//!   once more.
//! - Answer ([`read`]): the rows of `#torrents-table > tbody > tr` with a details and a download
//!   link: the title the details link's `b` (a `[REQ] ` cut), the date the sixth cell's `nobr`,
//!   the size the seventh's text before its first tag, its link the files; ratio 1 and 48 h.
//! - Differences: see `SPEC.declared` and `verify/EXPLAINED.toml` (`revolutiontt-*`).

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping};
use dredgr_engine::css::Selector;
use dredgr_engine::date::{Clock, DateFormat};
use dredgr_engine::definition::Privacy;
use dredgr_engine::html::{DOCUMENT, Document, Kind, NodeId};
use dredgr_engine::login::{LoginError, Session};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};

use crate::xspeeds::{GrabRun, session_get};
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
    id: "revolutiontt",
    name: "RevoPeers",
    implementation: "RevolutionTT",
    description: "RevoPeers is a Private site for MOVIES / TV / GENERAL",
    language: "en-US",
    // The site renamed itself RevoPeers and took in GimmePeers; the id and implementation stay so
    // existing indexers and Prowlarr imports keep working (EXPLAINED `revolutiontt-revopeers`).
    links: &["https://revopeers.me/"],
    legacy: &["https://revott.me/", "https://revolutiontt.me/", "https://www.gimmepeers.com/"],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "revolutiontt-revopeers",
        "native-login-first",
        "native-force-save",
        "rows-left-out",
        "revolutiontt-not-a-results-page",
        "revolutiontt-rows",
        "revolutiontt-links",
        "revolutiontt-no-download-link",
        "revolutiontt-counts",
    ],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Prowlarr's spacing between requests to the site.
pub const SPACING: Duration = Duration::from_secs(2);

/// Redirects a login may take (Prowlarr's: the fifth ends it).
const MAX_REDIRECTS: u32 = 4;

/// The ratio and seed time Prowlarr writes for every torrent.
const MINIMUM_RATIO: f64 = 1.0;
const MINIMUM_SEED_TIME: u64 = 172_800;

/// The site's categories: its id and the standard category, no names (Prowlarr's mapping, in its
/// order: a parent asked sends its children's ids in this order). Books (36) is two.
const CATEGORIES: &[(&str, u32)] = &[
    ("23", 5070),
    ("22", 4010),
    ("1", 4020),
    ("36", 7000),
    ("36", 7020),
    ("4", 4050),
    ("21", 4050),
    ("16", 1080),
    ("40", 1030),
    ("39", 1050),
    ("35", 1010),
    ("34", 1020),
    ("2", 4030),
    ("10", 2050),
    ("20", 2070),
    ("12", 2040),
    ("44", 2020),
    ("11", 2030),
    ("19", 2030),
    ("6", 3000),
    ("8", 3040),
    ("46", 3050),
    ("29", 3020),
    ("43", 5050),
    ("42", 5040),
    ("45", 5050),
    ("41", 5030),
    ("7", 5030),
    ("9", 6000),
    ("49", 6000),
    ("47", 6010),
    ("48", 6000),
];

/// What every logged-in page holds (the menu's logout link).
const LOGGED_IN: &[u8] = b"/logout.php";
/// What the results table is marked by.
const RESULTS: &[u8] = b"torrents-table";
/// What a search says of a page that is not its answer right after a login.
const NOT_RESULTS: &str = "RevolutionTT answered the search right after logging in with a page that is neither logged in nor a list of torrents";
/// What the login says when it fails (Prowlarr's words; the site's reason is not read).
const FAILED: &str = "RevolutionTT authentication failed";

#[derive(Debug)]
pub struct RevolutionTt {
    pub(crate) base: String,
    username: String,
    password: String,
    pub(crate) caps: Caps,
}

impl RevolutionTt {
    /// Both credentials required (Prowlarr's validator, `UserPassTorrentBaseSettings`: checked
    /// by the [`Spec`]).
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> RevolutionTt {
        let mappings = CATEGORIES
            .iter()
            .map(|&(tracker, standard)| Mapping {
                tracker: tracker.into(),
                standard,
                custom: None,
                desc: None,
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
        RevolutionTt { base, username: get("username").to_string(), password: get("password").to_string(), caps }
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
        let imdb = match q.kind {
            SearchType::Tv | SearchType::Movie => term::imdb(q),
            _ => None,
        };
        let mut query = String::new();
        push_pair(&mut query, "incldead", "1");
        match imdb {
            Some(id) => {
                push_pair(&mut query, "titleonly", "0");
                push_pair(&mut query, "search", &id);
            }
            None => {
                let words = term::sanitized(q.q.as_deref().unwrap_or(""));
                let term = match q.kind {
                    SearchType::Tv => {
                        format!("{} {}", words.trim(), crate::avistaz::episode_term(q, false)).trim().to_string()
                    }
                    _ => words.trim().to_string(),
                };
                push_pair(&mut query, "titleonly", "1");
                push_pair(&mut query, "search", &term);
            }
        }
        for c in self.caps.map.tracker_categories(&q.categories) {
            push_pair(&mut query, &format!("c{c}"), "1");
        }
        Some(format!("{}browse.php?{query}", self.base))
    }

    /// The login's first step: the login page, for its cookies.
    fn landing_request(&self) -> Request {
        Request { method: Method::Get, url: format!("{}login.php", self.base), headers: Vec::new(), body: None }
    }

    /// The login's form, the login page's cookies sent.
    fn login_request(&self, session: &Session) -> Request {
        let mut body = String::new();
        push_pair(&mut body, "username", &self.username);
        push_pair(&mut body, "password", &self.password);
        let mut headers = vec![("Content-Type".into(), "application/x-www-form-urlencoded".into())];
        if let Some(c) = session.header() {
            headers.push(("Cookie".to_string(), c));
        }
        Request { method: Method::Post, url: format!("{}takelogin.php", self.base), headers, body: Some(body) }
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
            at: String::new(),
            hops: 0,
            logged_in: false,
            result: None,
            categories: query.categories.clone(),
            clock,
        }
    }

    pub(crate) fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> GrabRun<'a> {
        GrabRun::new(&self.base, session, link)
    }
}

fn has(body: &[u8], needle: &[u8]) -> bool {
    body.windows(needle.len()).any(|w| w == needle)
}

/// The redirect's target, resolved against `from`.
fn location(from: &str, resp: &Response) -> Option<String> {
    resp.header("location")
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| dredgr_engine::release::resolve_url(from, l))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    LoginDue,
    LandingFollow,
    LandingWait,
    Login,
    LoginWait,
    Search,
    SearchWait,
    Finished,
}

pub struct SearchRun<'a> {
    t: &'a RevolutionTt,
    session: &'a mut Session,
    url: Option<String>,
    state: State,
    /// Where a login's redirect leads (empty: the step's own address).
    at: String,
    hops: u32,
    /// A login ran (or was adopted) in this search: the next page is read as it is.
    logged_in: bool,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
    clock: Clock<'a>,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        let follow = !self.at.is_empty();
        match self.state {
            State::LoginDue => {
                self.state = State::LandingWait;
                // Prowlarr drops the old session's cookies before the login page.
                self.session.clear();
                self.hops = 0;
                Step::Request(self.t.landing_request())
            }
            State::LandingFollow => {
                self.state = State::LandingWait;
                Step::Request(session_get(&self.t.base, &self.at, self.session))
            }
            State::Login => {
                self.state = State::LoginWait;
                Step::Request(if follow {
                    session_get(&self.t.base, &self.at, self.session)
                } else {
                    self.t.login_request(self.session)
                })
            }
            State::Search => {
                self.state = State::SearchWait;
                let mut req =
                    session_get(&self.t.base, self.url.as_deref().expect("a search with an address"), self.session);
                req.headers.push(("Accept".into(), "text/html".into()));
                Step::Request(req)
            }
            State::Finished => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::LandingWait | State::LoginWait | State::SearchWait => {
                panic!("RevolutionTT: stepped while an answer is owed")
            }
        }
    }

    /// A login's redirect to follow from `from`: its target kept; a redirect without one, or one
    /// too many, the error.
    fn redirect(&mut self, from: String, resp: &Response) -> Result<(), SearchError> {
        let Some(to) = location(&from, resp) else {
            return Err(SearchError::Login(LoginError::Status(resp.status)));
        };
        if self.hops >= MAX_REDIRECTS {
            return Err(SearchError::Login(LoginError::Redirects(format!(
                "RevolutionTT redirected more than {MAX_REDIRECTS} times"
            ))));
        }
        self.hops += 1;
        self.at = to;
        Ok(())
    }

    pub fn feed(&mut self, resp: Response) {
        match self.state {
            State::LandingWait => self.read_landing(resp),
            State::LoginWait => self.read_login(resp),
            State::SearchWait => self.read_search(resp),
            _ => panic!("RevolutionTT: an answer nobody asked for"),
        }
    }

    /// The login page's answer: its cookies kept for the form, its redirects followed, a 4xx or
    /// 5xx the login's failure.
    fn read_landing(&mut self, resp: Response) {
        self.session.absorb(&resp.headers);
        if (300..400).contains(&resp.status) {
            let from =
                if self.at.is_empty() { format!("{}login.php", self.t.base) } else { std::mem::take(&mut self.at) };
            match self.redirect(from, &resp) {
                Ok(()) => self.state = State::LandingFollow,
                Err(e) => self.fail_login(e),
            }
            return;
        }
        self.at.clear();
        if !(200..300).contains(&resp.status) {
            return self.fail_login(SearchError::Login(LoginError::Status(resp.status)));
        }
        self.hops = 0;
        self.state = State::Login;
    }

    /// The form's answer, its redirects followed: logged in when it holds `/logout.php`.
    fn read_login(&mut self, resp: Response) {
        self.session.absorb(&resp.headers);
        if (300..400).contains(&resp.status) {
            let from =
                if self.at.is_empty() { format!("{}takelogin.php", self.t.base) } else { std::mem::take(&mut self.at) };
            match self.redirect(from, &resp) {
                Ok(()) => self.state = State::Login,
                Err(e) => self.fail_login(e),
            }
            return;
        }
        self.at.clear();
        if !(200..300).contains(&resp.status) {
            return self.fail_login(SearchError::Login(LoginError::Status(resp.status)));
        }
        if has(&resp.body, LOGGED_IN) {
            self.logged_in = true;
            self.hops = 0;
            self.state = State::Search;
            return;
        }
        self.fail_login(SearchError::Login(LoginError::Rejected(FAILED.into())));
    }

    fn read_search(&mut self, resp: Response) {
        let redirected = (300..400).contains(&resp.status);
        let read = match resp.status {
            s @ (429 | 500..=599) => Err(SearchError::Status(s)),
            // The session ended (a redirect, not followed, or a page without the logout link):
            // log in and ask once more (observed `login`, `renewed`, `login-page-200`).
            _ if (redirected || !has(&resp.body, LOGGED_IN)) && !self.logged_in => {
                self.state = State::LoginDue;
                return;
            }
            // Right after a login, an answer neither logged in nor holding the results fails
            // (EXPLAINED `revolutiontt-not-a-results-page`; Prowlarr: no releases); the body is
            // read whatever the status, a redirect's too (observed `e400`, `redirect-none`), the
            // results without the logout link too (`rows-no-logout`).
            _ if !has(&resp.body, LOGGED_IN) && !has(&resp.body, RESULTS) => {
                Err(SearchError::Response(NOT_RESULTS.into()))
            }
            _ => read(self.t, &String::from_utf8_lossy(&resp.body), &self.clock, &self.categories),
        };
        self.finish(read);
    }

    fn fail_login(&mut self, e: SearchError) {
        self.session.clear();
        self.at.clear();
        self.finish(Err(e));
    }

    fn finish(&mut self, r: Result<Outcome, SearchError>) {
        self.result = Some(r);
        self.state = State::Finished;
    }

    pub fn login_due(&self) -> bool {
        self.state == State::LoginDue
    }

    pub fn logging_in(&self) -> bool {
        matches!(
            self.state,
            State::LoginDue | State::LandingFollow | State::LandingWait | State::Login | State::LoginWait
        )
    }

    pub fn adopt_session(&mut self, session: Session) {
        assert_eq!(self.state, State::LoginDue, "RevolutionTT: adopt_session without a login due");
        *self.session = session;
        self.logged_in = true;
        self.hops = 0;
        self.state = State::Search;
    }

    pub fn session(&self) -> &Session {
        self.session
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// .NET's `string.Trim()`: white space as .NET has it, both ends.
fn net_trim(s: &str) -> &str {
    s.trim_matches(char::is_whitespace)
}

struct Selectors {
    rows: Selector,
    details: Selector,
    title: Selector,
    download: Selector,
    date: Selector,
    size: Selector,
    files: Selector,
    grabs: Selector,
    seeders: Selector,
    leechers: Selector,
    category: Selector,
    imdb: Selector,
}

fn selectors() -> &'static Selectors {
    static S: std::sync::OnceLock<Selectors> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let s = |t: &str| Selector::new(t).expect("RevolutionTT's selectors compile");
        Selectors {
            rows: s("#torrents-table > tbody > tr"),
            details: s(".br_right > a"),
            title: s("b"),
            download: s("td:nth-child(4) > a"),
            date: s("td:nth-child(6) nobr"),
            size: s("td:nth-child(7)"),
            files: s("td:nth-child(7) > a"),
            grabs: s("td:nth-child(8)"),
            seeders: s("td:nth-child(9)"),
            leechers: s("td:nth-child(10)"),
            category: s(".br_type > a"),
            imdb: s("a[href*=\"www.imdb.com/\"]"),
        }
    })
}

/// A row's date, `yyyy-MM-ddHH:mm:ss` (the cell's text, its date and time run together).
fn date_format() -> &'static DateFormat {
    static F: std::sync::OnceLock<DateFormat> = std::sync::OnceLock::new();
    F.get_or_init(|| DateFormat::new("yyyy-MM-ddHH:mm:ss").expect("RevolutionTT's date format compiles"))
}

/// The page's releases, in the site's order.
fn read(t: &RevolutionTt, text: &str, clock: &Clock<'_>, requested: &[u32]) -> Result<Outcome, SearchError> {
    let doc = Document::parse(text);
    let rows = selectors().rows.select_all(&doc, DOCUMENT);
    let mut releases = Releases::default();
    releases.reserve(rows.len(), 256);
    let mut tally = Rows::default();
    let mut seen = std::collections::HashSet::new();
    for &row in &rows {
        if let Some(Some((release, peers))) = tally.count(torrent(t, &doc, row, clock, requested))?
            && seen.insert(release.guid.clone())
        {
            releases.push_with_peers(&release, peers);
        }
    }
    tally.end(releases)
}

/// A count as Prowlarr's `CoerceInt` reads it.
fn count(text: &str) -> Result<u64, SearchError> {
    dredgr_engine::release::parse_count(text).map_err(|e| SearchError::Row(e.to_string()))
}

/// The files and snatches: the first number in the text (`40 times`), 0 when there is none
/// (Prowlarr's `GetLongFromString`, observed `grabs-text`, `files-none-text`), its thousands'
/// commas read as such (EXPLAINED `revolutiontt-counts`: Prowlarr stops at the comma, `12,345`
/// is 12).
fn first_number(text: &str) -> u64 {
    let Some(start) = text.find(|c: char| c.is_ascii_digit()) else { return 0 };
    let b = &text.as_bytes()[start..];
    let mut v: u64 = 0;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            d @ b'0'..=b'9' => v = v.saturating_mul(10).saturating_add(u64::from(d - b'0')),
            b',' if b.get(i + 1..i + 4).is_some_and(|g| g.iter().all(u8::is_ascii_digit))
                && b.get(i + 4).is_none_or(|c| !c.is_ascii_digit()) => {}
            _ => break,
        }
        i += 1;
    }
    v
}

/// The text of `cell` before its first tag (Prowlarr's `InnerHtml.Split('<').First()`).
fn leading_text(doc: &Document, cell: NodeId) -> String {
    match doc.children(cell).next().map(|c| doc.kind(c)) {
        Some(Kind::Text(t)) => t.to_string(),
        _ => String::new(),
    }
}

fn torrent(
    t: &RevolutionTt,
    doc: &Document,
    row: NodeId,
    clock: &Clock<'_>,
    requested: &[u32],
) -> Result<Option<(Release, Option<u64>)>, SearchError> {
    let sel = selectors();
    let missing = |what: &str| SearchError::Row(format!("a row without its {what}"));
    let first = |s: &Selector| s.select_first(doc, row);
    // A row without a download link is not a torrent: the header, a banner (Prowlarr's test;
    // it passes over the first row whatever it is and fails the page on a row without a
    // details link: EXPLAINED `revolutiontt-rows`).
    let Some(file) = first(&sel.download) else {
        return Ok(None);
    };
    // A download link without an address: no file to give (EXPLAINED
    // `revolutiontt-no-download-link`; Prowlarr links the site's home page).
    let file = doc.attr(file, "href").ok_or_else(|| missing("download link's address"))?;
    let link = first(&sel.details).ok_or_else(|| missing("details link"))?;
    let b = sel.title.select_first(doc, link).ok_or_else(|| missing("title"))?;
    // The title as it is, untrimmed (observed `title-spaces`), a fulfilled request's mark cut
    // once (`title-req`, `title-req-twice`); blank is no release (`title-blank`).
    let title = doc.text(b);
    let title = title.strip_prefix("[REQ] ").unwrap_or(&title).to_string();
    if title.trim().is_empty() {
        return Ok(None);
    }
    // A details link without an address is the site's address (Prowlarr's: the address and
    // nothing, observed `details-no-href`).
    let href = doc.attr(link, "href").unwrap_or("");
    let date = first(&sel.date).map(|c| doc.text(c)).ok_or_else(|| missing("date"))?;
    let date = net_trim(&date);
    let published = date_format()
        .parse(date, clock)
        .map_err(|_| SearchError::Row(format!("a date that cannot be read: {date:?}")))?;
    let size_cell = first(&sel.size).ok_or_else(|| missing("size"))?;
    let size = dredgr_engine::release::parse_size(net_trim(&leading_text(doc, size_cell)))
        .map_err(|e| SearchError::Row(e.to_string()))?;
    let files = first_number(&first(&sel.files).map(|c| doc.text(c)).ok_or_else(|| missing("files"))?);
    let grabs = first_number(&first(&sel.grabs).map(|c| doc.text(c)).ok_or_else(|| missing("snatches"))?);
    let seeders = count(&first(&sel.seeders).map(|c| doc.text(c)).ok_or_else(|| missing("seeders"))?)?;
    let leechers = count(&first(&sel.leechers).map(|c| doc.text(c)).ok_or_else(|| missing("leechers"))?)?;
    // The category from the link's `cat` (EXPLAINED `revolutiontt-links`: Prowlarr cuts
    // `browse.php?cat=` out of the link and reads the rest as the id, dropping other shapes); a
    // row without the link, or one without an address, cannot be read (Prowlarr fails the page:
    // observed `cat-none`, `cat-no-href`).
    let category = first(&sel.category).and_then(|a| doc.attr(a, "href")).ok_or_else(|| missing("category"))?;
    let categories = categories(query_value(category, "cat").unwrap_or(""));
    // A site category Prowlarr does not map is no release (observed `cat-unknown`, `cat-text`).
    if categories.is_empty() || !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    let imdb = first(&sel.imdb)
        .and_then(|a| doc.attr(a, "href"))
        .and_then(|h| crate::nebulance::imdb_id(h.rsplit('/').next().unwrap_or("")).flatten());
    // Links read against the site's address, as a browser on the page reads them (EXPLAINED
    // `revolutiontt-links`; Prowlarr puts the address before whatever the link is).
    let details = dredgr_engine::release::resolve_url(&t.base, href);
    let download = dredgr_engine::release::resolve_url(&t.base, file);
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
        imdb,
        download_volume_factor: Some(1.0),
        upload_volume_factor: Some(1.0),
        minimum_ratio: Some(MINIMUM_RATIO),
        minimum_seed_time: Some(MINIMUM_SEED_TIME),
        ..Release::default()
    };
    Ok(Some((release, Some(seeders + leechers))))
}

/// The value of `name` in a link's query.
fn query_value<'h>(href: &'h str, name: &str) -> Option<&'h str> {
    let query = href.split_once('?')?.1.split('#').next().unwrap_or("");
    query.split('&').find_map(|p| p.split_once('=').filter(|(k, _)| *k == name).map(|(_, v)| v))
}

/// A site category's standard categories, one per mapping (Books' two).
fn categories(id: &str) -> Vec<u32> {
    CATEGORIES.iter().filter(|(tracker, _)| *tracker == id).map(|&(_, standard)| standard).collect()
}

#[cfg(test)]
mod tests {
    use dredgr_engine::date::{Clock, FixedZone, Timestamp};
    use dredgr_engine::login::{LoginError, Session};
    use dredgr_engine::search::{Method, Query, Response, SearchError, SearchType};

    use super::{FAILED, NOT_RESULTS, RevolutionTt, read};
    use crate::{Inner, NativeRun, run_blocking};

    const BASE: &str = "https://revopeers.me/";
    const NOW: Timestamp = Timestamp(1_795_000_000);
    const LOCAL: FixedZone = FixedZone(3600);

    fn rtt(user: &str, pass: &str) -> RevolutionTt {
        let (user, pass) = (user.to_string(), pass.to_string());
        RevolutionTt::new(BASE.into(), move |n| match n {
            "username" => Box::leak(user.clone().into_boxed_str()),
            "password" => Box::leak(pass.clone().into_boxed_str()),
            _ => "",
        })
    }

    /// An indexer saved at one of the site's old addresses (RevolutionTT's, GimmePeers') is sent
    /// to RevoPeers'; one the user set elsewhere (a proxy) is kept.
    #[test]
    fn old_addresses_move_to_revopeers() {
        let link = |base| dredgr_engine::definition::current_link(base, super::SPEC.links, super::SPEC.legacy);
        for old in ["https://revott.me/", "https://revolutiontt.me/", "https://www.gimmepeers.com/", BASE] {
            assert_eq!(link(old), BASE, "{old}");
        }
        assert_eq!(link("https://rtt.example/"), "https://rtt.example/");
    }

    fn q(kind: SearchType, text: &str, season: &str, ep: &str, imdb: &str, categories: Vec<u32>) -> Query {
        let some = |v: &str| (!v.is_empty()).then(|| v.to_string());
        Query {
            kind,
            q: some(text),
            season: some(season),
            ep: some(ep),
            imdbid: some(imdb),
            categories,
            ..Query::default()
        }
    }

    /// The requests as Prowlarr's (golden `native/revolutiontt.json`, `modes-*`, `cats-*`): the
    /// term cleaned and trimmed, `titleonly=1`; an IMDb id instead for movies, `titleonly=0`;
    /// every site category asked, a parent's children in the mapping's order, Books' one id once;
    /// TV with an IMDb id answered empty (its caps lack it).
    #[test]
    fn requests_are_prowlarrs() {
        let t = rtt("u", "p-fake");
        let at = |rest: &str| Some(format!("{BASE}browse.php?incldead=1&{rest}"));
        let s = |kind, text: &str| t.search_url(&q(kind, text, "", "", "", vec![]));
        assert_eq!(s(SearchType::Search, ""), at("titleonly=1&search="));
        assert_eq!(
            s(SearchType::Search, "Some Film (2020) [x] a_b c-d e,f g!h #1 $2 'q' \"r\" *s+ t/u ~v :w"),
            at("titleonly=1&search=Some+Film+(2020)+%5Bx%5D+a_b+c-d+ef+gh+1+2+%27q%27+r+s%2B+t%2Fu+v+w")
        );
        assert_eq!(
            s(SearchType::Search, "Café & co +1 a’b–c 100% 日本"),
            at("titleonly=1&search=Caf%C3%A9++co+%2B1+a%27b-c+100%25+%E6%97%A5%E6%9C%AC")
        );
        assert_eq!(s(SearchType::Search, "  lead  and   trail  "), at("titleonly=1&search=lead++and+++trail"));
        assert_eq!(s(SearchType::Book, "Some Book"), at("titleonly=1&search=Some+Book"));
        assert_eq!(
            t.search_url(&q(SearchType::Tv, "Some Show", "1", "2", "", vec![])),
            at("titleonly=1&search=Some+Show+S01E02")
        );
        assert_eq!(
            t.search_url(&q(SearchType::Tv, "Some Show", "2026", "11/28", "", vec![])),
            at("titleonly=1&search=Some+Show+2026.11.28")
        );
        assert_eq!(t.search_url(&q(SearchType::Tv, "Some Show", "1", "2", "tt0111161", vec![])), None);
        assert_eq!(
            t.search_url(&q(SearchType::Movie, "Some Film", "", "", "1234", vec![])),
            at("titleonly=0&search=tt0001234")
        );
        assert_eq!(
            t.search_url(&q(SearchType::Search, "", "", "", "", vec![5000, 2000])),
            at("titleonly=1&search=&c23=1&c10=1&c20=1&c12=1&c44=1&c11=1&c19=1&c43=1&c42=1&c45=1&c41=1&c7=1")
        );
        assert_eq!(
            t.search_url(&q(SearchType::Search, "", "", "", "", vec![7000, 7020])),
            at("titleonly=1&search=&c36=1")
        );
        assert_eq!(t.search_url(&q(SearchType::Search, "", "", "", "", vec![100_012])), None);
        assert_eq!(t.search_url(&q(SearchType::Search, "", "", "", "", vec![8000])), None);
    }

    const DETAILS: &str = "<a href=\"details.php?id=1\"><b>A</b></a>";
    const DATE: &str = "<nobr>2026-11-21<br>18:45:12</nobr>";

    fn row(
        cat: &str,
        name: &str,
        download: &str,
        date: &str,
        size: &str,
        [grabs, seeders, leechers]: [&str; 3],
    ) -> String {
        format!(
            "<tr><td class=\"br_type\">{cat}</td><td class=\"br_right\">{name}</td><td>b</td><td>{download}</td><td>0</td><td>{date}</td><td>{size}</td><td>{grabs}</td><td>{seeders}</td><td>{leechers}</td><td>up</td></tr>"
        )
    }

    fn plain(cat: &str, name: &str) -> String {
        row(
            &format!("<a href=\"browse.php?cat={cat}\">c</a>"),
            name,
            "<a href=\"download.php/1/a.torrent\">DL</a>",
            DATE,
            "8.74 GB<br><a href=\"filelist.php?id=1\">12</a>",
            ["40", "12", "3"],
        )
    }

    const HEADER: &str = "<tr><td class=\"colhead\">Type</td><td class=\"colhead\">Name</td><td>B</td><td>DL</td></tr>";

    fn page(rows: &str) -> String {
        format!(
            "<html><body><a href=\"/logout.php\">Logout</a><table id=\"torrents-table\"><tbody>{HEADER}{rows}</tbody></table></body></html>"
        )
    }

    /// The rows as Prowlarr reads them (golden `rows`, the row variants): the title the details
    /// link's `b`, untrimmed, `[REQ] ` cut once; the date run together; the size before the
    /// first tag; the counts; the IMDb id from the link's last segment; Books' two categories.
    /// Differences (EXPLAINED `revolutiontt-*`): a first row that is a torrent read, links
    /// resolved, the category from `cat`, counts with commas whole, a download link without an
    /// address left out.
    #[test]
    fn rows_are_read_as_observed() {
        let clock = Clock { now: NOW, zone: &LOCAL };
        let t = rtt("u", "p");
        let imdb = "<a href=\"details.php?id=1\"><b>[REQ] [REQ]  Some Film </b></a> <a href=\"https://www.imdb.com/title/tt0111161\">i</a>";
        let out = read(
            &t,
            &page(&format!("{}{}", plain("36", imdb), plain("12", "<a href=\"/details.php?id=2\"><b>B</b></a>"))),
            &clock,
            &[],
        )
        .expect("read");
        let r: Vec<_> = out.releases.iter().map(|x| x.to_owned()).collect();
        assert_eq!(
            (
                r[0].title.as_str(),
                r[0].imdb,
                r[0].categories.as_slice(),
                r[0].size,
                r[0].files,
                r[0].grabs,
                r[0].seeders,
                r[0].leechers
            ),
            (
                "[REQ]  Some Film ",
                Some(111_161),
                &[7000, 7020][..],
                Some(9_384_503_541),
                Some(12),
                Some(40),
                Some(12),
                Some(3)
            )
        );
        assert_eq!(
            (r[0].minimum_ratio, r[0].minimum_seed_time, r[0].download_volume_factor, r[0].published.0),
            (Some(1.0), Some(172_800), Some(1.0), 1_795_283_112)
        );
        assert_eq!(
            (r[0].download.as_deref(), r[1].details.as_deref()),
            (Some("https://revopeers.me/download.php/1/a.torrent"), Some("https://revopeers.me/details.php?id=2"))
        );
        let rows = format!(
            "{}{}",
            plain("12", DETAILS),
            row(
                "<a href=\"/browse.php?incldead=1&amp;cat=42\">c</a>",
                "<a href=\"details.php?id=3\"><b>C</b></a>",
                "<a href=\"download.php/3/c.torrent\">DL</a>",
                DATE,
                "1 GB<br><a>1,234</a>",
                ["12,345 times", "-", "n/a"]
            )
        );
        let out = read(
            &t,
            &format!("<html><body><table id=\"torrents-table\"><tbody>{rows}</tbody></table></body></html>"),
            &clock,
            &[],
        )
        .expect("read");
        let r: Vec<_> = out.releases.iter().map(|x| x.to_owned()).collect();
        assert_eq!(
            (r.len(), r[1].categories.as_slice(), r[1].files, r[1].grabs, r[1].seeders, r[1].leechers),
            (2, &[5040][..], Some(1234), Some(12_345), Some(0), Some(0))
        );
        let banner = "<tr><td class=\"br_right\" colspan=\"11\"><a href=\"donate.php\"><b>Donate</b></a></td></tr><tr><td colspan=\"11\">Donate</td></tr>";
        let bad_date = row(
            "<a href=\"browse.php?cat=12\">c</a>",
            DETAILS,
            "<a href=\"download.php/1/a.torrent\">DL</a>",
            "<nobr>2026-11-21 18:45:12</nobr>",
            "1 GB<br><a>1</a>",
            ["1", "1", "1"],
        );
        let no_href = row(
            "<a href=\"browse.php?cat=12\">c</a>",
            DETAILS,
            "<a name=\"x\">DL</a>",
            DATE,
            "1 GB<br><a>1</a>",
            ["1", "1", "1"],
        );
        let out = read(
            &t,
            &page(&format!(
                "{banner}{bad_date}{no_href}{}{}",
                plain("999", DETAILS),
                plain("12", "<a href=\"details.php?id=4\"><b>   </b></a>")
            )),
            &clock,
            &[],
        );
        let out = out.expect("read: the unmapped and blank rows count as read");
        assert_eq!((out.releases.len(), out.unread.map(|u| u.rows)), (0, Some(2)));
        let out = read(&t, &page(&format!("{banner}{bad_date}{no_href}{}", plain("42", DETAILS))), &clock, &[])
            .expect("read");
        assert_eq!((out.releases.len(), out.unread.map(|u| u.rows)), (1, Some(2)));
        // Prowlarr's size: the text before the first tag, 0 when none.
        let span = row(
            "<a href=\"browse.php?cat=12\">c</a>",
            DETAILS,
            "<a href=\"download.php/1/a.torrent\">DL</a>",
            DATE,
            "<span>8 GB</span><br><a>1</a>",
            ["1", "1", "1"],
        );
        assert_eq!(
            read(&t, &page(&span), &clock, &[]).expect("read").releases.iter().next().map(|x| x.to_owned().size),
            Some(Some(0))
        );
        assert_eq!(read(&t, &page(&plain("12", DETAILS)), &clock, &[2050]).expect("read").releases.len(), 0);
    }

    fn html(status: u16, body: &str) -> Response {
        Response { status, headers: vec![("content-type".into(), "text/html".into())], body: body.as_bytes().to_vec() }
    }

    fn moved(to: &str, cookie: &str) -> Response {
        let mut headers = vec![("Location".into(), to.into())];
        if !cookie.is_empty() {
            headers.push(("Set-Cookie".into(), format!("{cookie}; path=/")));
        }
        Response { status: 302, headers, body: Vec::new() }
    }

    fn landing() -> Response {
        Response {
            status: 200,
            headers: vec![("Set-Cookie".into(), "PHPSESSID=l-1; path=/".into())],
            body: b"<form>login</form>".to_vec(),
        }
    }

    /// A request as sent: its method, path, cookie and body.
    type Sent = (Method, String, String, String);

    fn search_as(
        t: &RevolutionTt,
        session: &mut Session,
        answers: Vec<Response>,
    ) -> (Vec<Sent>, Result<usize, SearchError>) {
        let mut sent = Vec::new();
        let mut left = answers.into_iter();
        let query = Query { kind: SearchType::Search, q: Some("x".into()), ..Query::default() };
        let out = run_blocking(
            NativeRun(Inner::RevolutionTt(t.search(session, &query, Clock { now: NOW, zone: &LOCAL }))),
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

    fn search(session: &mut Session, answers: Vec<Response>) -> (Vec<Sent>, Result<usize, SearchError>) {
        search_as(&rtt("u", "p-fake"), session, answers)
    }

    /// The login (golden `login`, `login-*`, `landing-*`, `creds-escape`): the login page for its
    /// cookie, the form with it, its redirects followed, logged in on `/logout.php` (not
    /// `logout.php`); a search redirected, or a page without it, logs in once more (`renewed`,
    /// `login-page-200`); a failed login in Prowlarr's words.
    #[test]
    fn logins_post_the_form() {
        let rows = page(&plain("12", DETAILS));
        let mut s = Session::new();
        let (sent, out) = search(
            &mut s,
            vec![
                landing(),
                moved("/index.php", "rtt=s-1"),
                html(200, "<a href=\"/logout.php\">x</a>"),
                html(200, &rows),
            ],
        );
        assert_eq!(sent[0], (Method::Get, "login.php".into(), String::new(), String::new()));
        assert_eq!(
            sent[1],
            (Method::Post, "takelogin.php".into(), "PHPSESSID=l-1".into(), "username=u&password=p-fake".into())
        );
        assert_eq!(
            (sent[2].1.as_str(), sent[3].1.as_str(), sent[3].2.as_str(), out),
            ("index.php", "browse.php", "PHPSESSID=l-1; rtt=s-1", Ok(1))
        );
        let (sent, out) =
            search(&mut s, vec![moved("/login.php", ""), landing(), html(200, "/logout.php"), html(200, &rows)]);
        assert_eq!((sent.len(), sent[0].1.as_str(), sent[1].2.as_str(), out), (4, "browse.php", "", Ok(1)));
        let escaped = |u: &str, p: &str| {
            search_as(&rtt(u, p), &mut Session::new(), vec![landing(), html(200, "/logout.php"), html(200, &rows)]).0[1]
                .3
                .clone()
        };
        assert_eq!(
            escaped(" a&b=c d+e ", "p%w&x=y ü 日本"),
            "username=+a%26b%3Dc+d%2Be+&password=p%25w%26x%3Dy+%C3%BC+%E6%97%A5%E6%9C%AC"
        );
        let refused = |answers: Vec<Response>| search(&mut Session::new(), answers).1;
        let failed = Err(SearchError::Login(LoginError::Rejected(FAILED.into())));
        assert_eq!(refused(vec![landing(), html(200, "<a href=\"logout.php\">x</a>")]), failed);
        assert_eq!(refused(vec![landing(), html(200, "")]), failed);
        assert_eq!(
            refused(vec![landing(), html(500, "/logout.php")]),
            Err(SearchError::Login(LoginError::Status(500)))
        );
        assert_eq!(refused(vec![html(404, "Not found")]), Err(SearchError::Login(LoginError::Status(404))));
        let (sent, out) = search(
            &mut Session::new(),
            vec![moved("/welcome.php", ""), landing(), html(200, "/logout.php"), html(200, &rows)],
        );
        assert_eq!((sent[1].1.as_str(), sent[2].0, out), ("welcome.php", Method::Post, Ok(1)));
    }

    /// Right after a login, an answer without `/logout.php` or the results fails (EXPLAINED
    /// `revolutiontt-not-a-results-page`), a redirect too; one with either is read whatever its
    /// status (`e400`, `redirect-none`, `rows-no-logout`); a 5xx fails without a login.
    #[test]
    fn pages_that_are_not_answers_fail() {
        let held = || Session::from_cookies(vec![("rtt".into(), "s-1".into())]);
        let login = |last: Response| vec![moved("/login.php", ""), landing(), html(200, "/logout.php"), last];
        let not = Err(SearchError::Response(NOT_RESULTS.into()));
        assert_eq!(search(&mut held(), login(html(403, "Forbidden"))).1, not);
        assert_eq!(search(&mut held(), login(moved("/login.php", ""))).1, not);
        let bare = page(&plain("12", DETAILS)).replace("/logout.php", "");
        assert_eq!(search(&mut held(), login(html(200, &bare))).1, Ok(1));
        assert_eq!(
            search(
                &mut held(),
                login(Response { status: 302, headers: Vec::new(), body: page(&plain("12", DETAILS)).into_bytes() })
            )
            .1,
            Ok(1)
        );
        assert_eq!(search(&mut held(), vec![html(400, &page(&plain("12", DETAILS)))]).1, Ok(1));
        assert_eq!(search(&mut held(), vec![html(200, "<a href=\"/logout.php\">x</a> Nothing found")]).1, Ok(0));
        assert_eq!(
            search(&mut held(), vec![html(503, "Down")]),
            (vec![(Method::Get, "browse.php".into(), "rtt=s-1".into(), String::new())], Err(SearchError::Status(503)))
        );
    }
}
