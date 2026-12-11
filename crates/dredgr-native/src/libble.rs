//! Libble, a music tracker on Gazelle's pages, whose protocol Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/Libble.cs` speaks (read as data, the custom-code rule); no page of the
//! site could be read without an account. Checked against Prowlarr in the mock: goldens
//! `native/libble.json` and `libble-clock.json` (`cargo xt compare native libble`), replayed by
//! `compare_native::replay`.
//!
//! - Login: `POST <base>login.php` with `username`, `password`, `code` (the 2FA code, sent blank),
//!   `keeplogged=1`, `login=Login`, its redirects followed with the cookies set on the way; the
//!   session is the cookies, taken when the page it ends on links `logout.php`; otherwise the
//!   text of `#loginform > .warning` is the error.
//! - Search: `GET <base>torrents.php?` a music search's `artistname` (not `VA`), `groupname`
//!   (a trailing year dropped), `recordlabel`, `year`, `taglist` with `tags_type=0`, then
//!   `action=advanced&order_by=time&order_way=desc`, the term `searchstr`, `filter_cat[n]=1`
//!   and the page `page` (pages of the asked limit). Movie, TV and book searches ask nothing.
//!   A page without `logout.php` is a session ended: log in, ask once more; a 429 or 5xx is not
//!   (EXPLAINED `libble-no-login-on-failure`). After a fresh login a page neither logged in nor
//!   holding the table, or a redirect, fails (`libble-not-a-results-page`); 4xx pages are read.
//! - Answer ([`read`]): the group rows of `table#torrent_table`, each with its torrent rows
//!   (`tr.group_torrent.groupid_<id>`, anywhere in the table, a torrent listed twice once);
//!   `Artist - Album [Year] Tags`. A group without its icon is Other (`libble-no-category-icon`),
//!   without the year's cell has no year (Prowlarr fails the search, not recorded); a torrent
//!   without its download link or with a count past 2^31 is left out (`rows-left-out`).

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::css::Selector;
use dredgr_engine::date::{Clock, DateFormat, UTC};
use dredgr_engine::definition::Privacy;
use dredgr_engine::html::{DOCUMENT, Document, Kind as NodeKind, NodeId};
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
    Setting {
        name: "twoFactorAuthCode",
        label: "2FA code",
        kind: SettingKind::Text,
        help: "Only fill in the 2FA code box if you have enabled 2FA on the Libble Web Site. Otherwise just leave it empty.",
        required: false,
        default: "",
    },
];

pub const SPEC: Spec = Spec {
    id: "libble",
    name: "Libble",
    implementation: "Libble",
    description: "Libble is a Private Torrent Tracker for MUSIC",
    language: "en-US",
    links: &["https://libble.me/"],
    legacy: &[],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-login-first",
        "native-force-save",
        "rows-left-out",
        "dicmusic-out-of-range",
        "libble-not-a-results-page",
        "libble-no-login-on-failure",
        "libble-no-category-icon",
    ],
    pages: true,
    lengths: &[],
    query_limit: None,
};

/// Prowlarr's spacing between requests to the site.
pub const SPACING: Duration = Duration::from_secs(2);

/// The page size the caps offer (Prowlarr's caps: 100; pages are of the limit asked).
const PAGE: u32 = 100;

/// Redirects a login or a file's link may take (Prowlarr's: the fifth ends it).
const MAX_REDIRECTS: u32 = 4;

/// The seeding rules Prowlarr writes for every torrent (72 hours).
const SEED_TIME: u64 = 259_200;

/// The site's categories: its id, the standard category, its name.
const CATEGORIES: &[(&str, u32, &str)] =
    &[("1", 3000, "Music"), ("2", 3000, "Libble Mixtapes"), ("7", 3020, "Music Videos")];

/// What a search says of a page that is neither logged in nor a results page after a login.
const NOT_RESULTS: &str =
    "Libble answered the search with a page that is neither logged in nor a list of torrents, right after logging in";

/// What the login says when the page names no reason.
const UNKNOWN: &str = "Unknown error message, please report.";

#[derive(Debug)]
pub struct Libble {
    pub(crate) base: String,
    username: String,
    password: String,
    code: String,
    pub(crate) caps: Caps,
}

impl Libble {
    /// Both credentials required (Prowlarr's validator, `UserPassTorrentBaseSettings`: checked
    /// by the [`Spec`]); the 2FA code optional.
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> Libble {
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
            limits: Some((PAGE, PAGE)),
            search: Mode { params: vec!["q"] },
            music: Mode { params: vec!["q", "album", "artist", "label", "year", "genre"] },
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        Libble {
            base,
            username: get("username").to_string(),
            password: get("password").to_string(),
            code: get("twoFactorAuthCode").to_string(),
            caps,
        }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        let mut s = vec![self.username.as_str(), self.password.as_str(), self.code.as_str()];
        s.retain(|x| !x.trim().is_empty());
        s
    }

    /// The search's address; none when the site is not asked (a mode the caps lack, a category
    /// or parameter it does not have).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) || matches!(q.kind, SearchType::Movie | SearchType::Tv | SearchType::Book) {
            return None;
        }
        fn given(v: &Option<String>) -> Option<&str> {
            v.as_deref().filter(|v| !v.trim().is_empty())
        }
        let mut url = format!("{}torrents.php?", self.base);
        if q.kind == SearchType::Music {
            if let Some(a) = given(&q.artist).filter(|a| *a != "VA") {
                push_pair(&mut url, "artistname", a);
            }
            if let Some(a) = given(&q.album) {
                push_pair(&mut url, "groupname", net_trim(without_year(a)));
            }
            if let Some(l) = given(&q.label) {
                push_pair(&mut url, "recordlabel", l);
            }
            // A year that is not a number Prowlarr's API refuses (observed `music-year-text`);
            // dredgr asks without it.
            if let Some(y) = given(&q.year).map(net_trim).filter(|y| y.bytes().all(|b| b.is_ascii_digit())) {
                push_pair(&mut url, "year", y);
            }
            if let Some(g) = given(&q.genre) {
                push_pair(&mut url, "taglist", g);
                push_pair(&mut url, "tags_type", "0");
            }
        }
        push_pair(&mut url, "action", "advanced");
        push_pair(&mut url, "order_by", "time");
        push_pair(&mut url, "order_way", "desc");
        let words = term::sanitized(q.q.as_deref().unwrap_or(""));
        let words = net_trim(&words);
        if !words.is_empty() {
            push_pair(&mut url, "searchstr", words);
        }
        for c in self.caps.map.tracker_categories(&q.categories) {
            push_pair(&mut url, &format!("filter_cat[{c}]"), "1");
        }
        if let (Some(limit), Some(offset)) = (q.limit.filter(|&l| l > 0), q.offset.filter(|&o| o > 0)) {
            push_pair(&mut url, "page", &(offset / limit + 1).to_string());
        }
        Some(url.replacen("?&", "?", 1))
    }

    /// The login: the form as given, without the old session's cookies.
    fn login_request(&self) -> Request {
        let mut body = String::new();
        push_pair(&mut body, "username", &self.username);
        push_pair(&mut body, "password", &self.password);
        push_pair(&mut body, "code", &self.code);
        push_pair(&mut body, "keeplogged", "1");
        push_pair(&mut body, "login", "Login");
        let login = format!("{}login.php", self.base);
        let headers = vec![
            ("Content-Type".into(), "application/x-www-form-urlencoded".into()),
            ("Referer".into(), login.clone()),
        ];
        Request { method: Method::Post, url: login, headers, body: Some(body.trim_start_matches('&').to_string()) }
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
            hops: 0,
            follow: String::new(),
            logged_in: false,
            result: None,
            categories: query.categories.clone(),
            clock,
        }
    }

    pub(crate) fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> GrabRun<'a> {
        GrabRun { t: self, session, url: link.to_string(), hops: 0, waiting: false, result: None }
    }

    /// Whether `url` is on the site (its cookies go there only).
    fn on_site(&self, url: &str) -> bool {
        let origin = |u: &str| {
            u.split_once("://").map(|(s, rest)| {
                (s.to_ascii_lowercase(), rest.split(['/', '?', '#']).next().unwrap_or("").to_ascii_lowercase())
            })
        };
        origin(url).is_some_and(|o| Some(o) == origin(&self.base))
    }

    fn get(&self, url: &str, session: &Session) -> Request {
        let mut headers = Vec::with_capacity(2);
        if self.on_site(url)
            && let Some(c) = session.header()
        {
            headers.push(("Cookie".to_string(), c));
        }
        Request { method: Method::Get, url: url.to_string(), headers, body: None }
    }
}

/// .NET's `string.Trim()`: white space as .NET has it, both ends.
fn net_trim(s: &str) -> &str {
    s.trim_matches(char::is_whitespace)
}

/// An album's name without a year at its end (Prowlarr's `(.+)\b\d{4}$`): four digits after a
/// word boundary with something before them.
fn without_year(album: &str) -> &str {
    let b = album.as_bytes();
    let n = b.len();
    if n < 5 || !b[n - 4..].iter().all(u8::is_ascii_digit) {
        return album;
    }
    let before = album[..n - 4].chars().next_back().expect("five bytes");
    let word_before = before.is_alphanumeric() || before == '_';
    if word_before { album } else { &album[..n - 4] }
}

fn is_redirect(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

/// Whether a page is a logged-in one (Prowlarr's `CheckIfLoginNeeded`).
fn logged_in(body: &[u8]) -> bool {
    body.windows(10).any(|w| w == b"logout.php")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    LoginDue,
    LoginWait,
    /// A login's redirect to follow (its address in `follow`).
    LoginFollow,
    Search,
    SearchWait,
    Finished,
}

/// A Libble search in progress.
pub struct SearchRun<'a> {
    t: &'a Libble,
    session: &'a mut Session,
    url: Option<String>,
    state: State,
    /// The login's redirects followed so far, and the next one's address.
    hops: u32,
    follow: String,
    /// A login ran (or was adopted) in this search: the next refusal is read as it is.
    logged_in: bool,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
    clock: Clock<'a>,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::LoginDue => {
                self.state = State::LoginWait;
                self.hops = 0;
                self.follow.clear();
                self.session.clear();
                Step::Request(self.t.login_request())
            }
            State::LoginFollow => {
                self.state = State::LoginWait;
                Step::Request(self.t.get(&self.follow, self.session))
            }
            State::Search => {
                self.state = State::SearchWait;
                let mut req = self.t.get(self.url.as_deref().expect("a search with an address"), self.session);
                req.headers.push(("Accept".into(), "text/html".into()));
                Step::Request(req)
            }
            State::Finished => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::LoginWait | State::SearchWait => panic!("Libble: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        match self.state {
            State::LoginWait => self.read_login(resp),
            State::SearchWait => {
                let failed = matches!(resp.status, 429 | 500..=599);
                // Not a logged-in page (a redirect to the login page among them): log in and ask
                // once more (observed `login`, `e403`: an answer other than 429 or 5xx).
                if !self.logged_in && !failed && !logged_in(&resp.body) {
                    self.state = State::LoginDue;
                    return;
                }
                let url = self.url.as_deref().unwrap_or("");
                let read = match resp.status {
                    s if failed => Err(SearchError::Status(s)),
                    s if is_redirect(s) => Err(refused(url, &resp)),
                    // Read whatever the status, rows in a 400 or 404 page too (observed `e400`,
                    // `e404`); a page neither logged in nor holding the table even after a
                    // fresh login is not the search's answer (EXPLAINED
                    // `libble-not-a-results-page`: Prowlarr reads it as no releases).
                    _ if !logged_in(&resp.body) && !resp.body.windows(13).any(|w| w == b"torrent_table") => {
                        Err(SearchError::Response(NOT_RESULTS.into()))
                    }
                    _ => read(self.t, &String::from_utf8_lossy(&resp.body), &self.clock, &self.categories),
                };
                self.finish(read);
            }
            _ => panic!("Libble: an answer nobody asked for"),
        }
    }

    /// A login's answer: its cookies kept, its redirects followed; a page linking `logout.php`
    /// is the session.
    fn read_login(&mut self, resp: Response) {
        self.session.absorb(&resp.headers);
        match resp.status {
            s if is_redirect(s) => {
                let Some(location) = resp.header("location").map(str::trim).filter(|l| !l.is_empty()) else {
                    return self.finish(Err(SearchError::Login(LoginError::Redirects(
                        "a redirect without a Location".into(),
                    ))));
                };
                if self.hops >= MAX_REDIRECTS {
                    return self.finish(Err(SearchError::Login(LoginError::Redirects(format!(
                        "the login was redirected more than {MAX_REDIRECTS} times"
                    )))));
                }
                self.hops += 1;
                let from = if self.follow.is_empty() {
                    format!("{}login.php", self.t.base)
                } else {
                    std::mem::take(&mut self.follow)
                };
                self.follow = dredgr_engine::release::resolve_url(&from, location);
                self.state = State::LoginFollow;
            }
            200..=299 if logged_in(&resp.body) => {
                self.logged_in = true;
                self.state = State::Search;
            }
            200..=299 => {
                self.session.clear();
                self.finish(Err(SearchError::Login(LoginError::Rejected(warning(&String::from_utf8_lossy(
                    &resp.body,
                ))))));
            }
            s => {
                self.session.clear();
                self.finish(Err(SearchError::Login(LoginError::Status(s))));
            }
        }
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
        assert_eq!(self.state, State::LoginDue, "Libble: adopt_session without a login due");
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

/// The login page's reason (`#loginform > .warning`), or Prowlarr's words for none.
fn warning(page: &str) -> String {
    let doc = Document::parse(page);
    selectors()
        .warning
        .select_first(&doc, DOCUMENT)
        .map(|w| net_trim(&doc.text(w)).to_string())
        .unwrap_or_else(|| UNKNOWN.to_string())
}

/// A search's redirect as Prowlarr names it.
fn refused(url: &str, resp: &Response) -> SearchError {
    match resp.header("location").map(str::trim).filter(|l| !l.is_empty()) {
        Some(location) => SearchError::Response(format!(
            "Redirected to {} from indexer request",
            dredgr_engine::release::resolve_url(url, location)
        )),
        None => SearchError::Status(resp.status),
    }
}

struct Selectors {
    warning: Selector,
    groups: Selector,
    torrents: Selector,
    album: Selector,
    artists: Selector,
    year: Selector,
    tags: Selector,
    poster: Selector,
    cat: Selector,
    details: Selector,
    download: Selector,
    flag: Selector,
    cells: [Selector; 6],
    date: Selector,
}

fn selectors() -> &'static Selectors {
    static S: std::sync::OnceLock<Selectors> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let s = |t: &str| Selector::new(t).expect("Libble's selectors compile");
        Selectors {
            warning: s("#loginform > .warning"),
            groups: s("table#torrent_table > tbody > tr.group:has(strong > a[href*=\"torrents.php?id=\"])"),
            torrents: s("table#torrent_table > tbody > tr.group_torrent:has(a[href*=\"torrents.php?id=\"])"),
            album: s("strong > a[href*=\"torrents.php?id=\"]"),
            artists: s("strong > a[href*=\"artist.php?id=\"]"),
            year: s("td:nth-child(4) > strong"),
            tags: s("div.tags"),
            poster: s(".thumbnail"),
            cat: s("td.cats_col div.cat_icon"),
            details: s("a[href^=\"torrents.php?id=\"]"),
            download: s("a[href^=\"torrents.php?action=download&id=\"]"),
            flag: s("a[href^=\"torrents.php?id=\"] strong"),
            cells: [2, 3, 4, 5, 6, 7].map(|n| s(&format!("td:nth-child({n})"))),
            date: s("td:nth-child(3) > span[title]"),
        }
    })
}

/// The date format of a torrent's `span[title]`.
fn date_format() -> &'static DateFormat {
    static F: std::sync::OnceLock<DateFormat> = std::sync::OnceLock::new();
    F.get_or_init(|| DateFormat::new("MMM dd yyyy, HH:mm").expect("Libble's date format compiles"))
}

/// The value of `name` in a link's query.
fn query_value<'h>(href: &'h str, name: &str) -> Option<&'h str> {
    let query = href.split_once('?')?.1.split('#').next().unwrap_or("");
    query.split('&').find_map(|p| p.split_once('=').filter(|(k, _)| *k == name).map(|(_, v)| v))
}

fn has_class(doc: &Document, id: NodeId, class: &str) -> bool {
    doc.attr(id, "class").is_some_and(|c| c.split_ascii_whitespace().any(|x| x == class))
}

/// A group's category from its icon's class (`cats_<name>`; another name or none: Other).
fn category(class: &str) -> u32 {
    let name =
        class.split(|c: char| !(c.is_alphanumeric() || c == '_')).find_map(|w| w.strip_prefix("cats_")).unwrap_or("");
    match name {
        "music" | "libblemixtapes" => 3000,
        "musicvideos" => 3020,
        _ => 8000,
    }
}

/// What a group row gives each of its torrents.
struct GroupInfo {
    id: String,
    artist: String,
    album: String,
    year: String,
    description: Option<String>,
    genre: Option<String>,
    poster: Option<String>,
    category: u32,
}

fn group(doc: &Document, row: NodeId) -> GroupInfo {
    let sel = selectors();
    let album = sel.album.select_first(doc, row).expect("matched by its album link");
    let id = query_value(doc.attr(album, "href").unwrap_or(""), "id").unwrap_or("").to_string();
    let artists: Vec<String> =
        sel.artists.select_all(doc, row).into_iter().map(|a| net_trim(&doc.text(a)).to_string()).collect();
    let artist = if artists.is_empty() { "Various Artists".to_string() } else { artists.join(", ") };
    let year = sel.year.select_first(doc, row).map(|y| doc.text(y)).map_or(String::new(), |y| {
        let y = net_trim(&y);
        let b = y.as_bytes();
        let n = b.len();
        if n >= 6 && b[n - 6] == b'[' && b[n - 1] == b']' && b[n - 5..n - 1].iter().all(u8::is_ascii_digit) {
            y[n - 6..].to_string()
        } else {
            String::new()
        }
    });
    let description = sel.tags.select_first(doc, row).map(|t| net_trim(&doc.text(t)).to_string());
    let genre = description
        .as_deref()
        .map(|d| d.split(',').map(net_trim).filter(|g| !g.is_empty()).collect::<Vec<_>>().join(", "))
        .filter(|g| !g.is_empty());
    let poster = sel.poster.select_first(doc, row).and_then(|p| doc.attr(p, "title")).map(|p| net_trim(p).to_string());
    let category = sel.cat.select_first(doc, row).map_or(8000, |c| category(doc.attr(c, "class").unwrap_or("")));
    GroupInfo { id, artist, album: net_trim(&doc.text(album)).to_string(), year, description, genre, poster, category }
}

/// The text of a link's first child node.
fn first_text(doc: &Document, id: NodeId) -> String {
    match doc.first_child(id) {
        Some(c) => match doc.kind(c) {
            NodeKind::Text(t) => t.to_string(),
            _ => doc.text(c),
        },
        None => String::new(),
    }
}

/// The page's releases: each group's torrents, in the site's order.
fn read(t: &Libble, text: &str, clock: &Clock<'_>, requested: &[u32]) -> Result<Outcome, SearchError> {
    let sel = selectors();
    let doc = Document::parse(text);
    let torrents = sel.torrents.select_all(&doc, DOCUMENT);
    let mut releases = Releases::default();
    releases.reserve(torrents.len(), 256);
    let mut tally = Rows::default();
    // A torrent listed twice is one release (observed `group-twice`: the first kept).
    let mut seen = std::collections::HashSet::new();
    for row in sel.groups.select_all(&doc, DOCUMENT) {
        let g = group(&doc, row);
        let class = format!("groupid_{}", g.id);
        for &tr in torrents.iter().filter(|&&tr| has_class(&doc, tr, &class)) {
            if let Some(Some((release, peers))) = tally.count(torrent(t, &doc, tr, &g, clock, requested))?
                && seen.insert(release.guid.clone())
            {
                releases.push_with_peers(&release, Some(peers));
            }
        }
    }
    tally.end(releases)
}

fn torrent(
    t: &Libble,
    doc: &Document,
    row: NodeId,
    g: &GroupInfo,
    clock: &Clock<'_>,
    requested: &[u32],
) -> Result<Option<(Release, u64)>, SearchError> {
    let sel = selectors();
    let details = sel.details.select_first(doc, row).expect("matched by its details link");
    let info = format!("{}{}", t.base, net_trim(doc.attr(details, "href").unwrap_or("")));
    let file = sel
        .download
        .select_first(doc, row)
        .ok_or_else(|| SearchError::Row("a torrent without its download link".into()))?;
    let download = format!("{}{}", t.base, doc.attr(file, "href").unwrap_or(""));
    let tags = first_text(doc, details);
    let tags = tags.trim_matches([' ', '/']);
    let title = format!("{} - {} {} {tags}", g.artist, g.album, g.year).trim_matches([' ', '-']).to_string();
    let cell = |i: usize| {
        sel.cells[i]
            .select_first(doc, row)
            .map(|c| doc.text(c))
            .ok_or_else(|| SearchError::Row(format!("a torrent without its cell {}", i + 2)))
    };
    let count = |text: String| dredgr_engine::release::parse_count(&text).map_err(|e| SearchError::Row(e.to_string()));
    let files = count(cell(0)?)?;
    let size = dredgr_engine::release::parse_size(net_trim(&cell(2)?)).map_err(|e| SearchError::Row(e.to_string()))?;
    let grabs = count(cell(3)?)?;
    let seeders = count(cell(4)?)?;
    let leechers = count(cell(5)?)?;
    let utc = Clock { now: clock.now, zone: &UTC };
    let published = match sel
        .date
        .select_first(doc, row)
        .and_then(|d| doc.attr(d, "title"))
        .and_then(|d| date_format().parse(d, &utc).ok())
    {
        Some(at) => at,
        None => crate::iptorrents::time_ago(&cell(1)?, clock)?,
    };
    let flag = sel.flag.select_first(doc, row).map(|f| doc.text(f).to_lowercase());
    let (down, up) = match flag.as_deref().map(|f| f.trim_matches([' ', '!'])) {
        Some("neutral") => (0.0, 0.0),
        Some("freeleech") => (0.0, 1.0),
        _ => (1.0, 1.0),
    };
    let categories = vec![g.category];
    if !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    let release = Release {
        title,
        guid: Some(info.clone()),
        details: Some(info),
        download: Some(download),
        categories,
        size: Some(size),
        files: Some(files),
        grabs: Some(grabs),
        seeders: Some(seeders),
        leechers: Some(leechers),
        published,
        download_volume_factor: Some(down),
        upload_volume_factor: Some(up),
        minimum_ratio: Some(1.0),
        minimum_seed_time: Some(SEED_TIME),
        poster: g.poster.clone(),
        description: g.description.clone(),
        genre: g.genre.clone(),
        artist: Some(g.artist.clone()),
        album: Some(g.album.clone()),
        ..Release::default()
    };
    Ok(Some((release, seeders + leechers)))
}

/// A Libble grab: the file at its link with the session's cookies, redirects followed (a magnet
/// given as it is).
pub struct GrabRun<'a> {
    t: &'a Libble,
    session: &'a mut Session,
    url: String,
    hops: u32,
    waiting: bool,
    result: Option<Result<Grabbed, SearchError>>,
}

impl GrabRun<'_> {
    pub fn step(&mut self) -> Step {
        assert!(!self.waiting, "Libble: stepped while an answer is owed");
        match self.result.take() {
            None => {
                self.waiting = true;
                Step::Request(self.t.get(&self.url, self.session))
            }
            Some(Ok(g)) => Step::Done(Ok(Outcome { releases: Releases::default(), grabbed: Some(g), unread: None })),
            Some(Err(e)) => Step::Done(Err(e)),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert!(self.waiting, "Libble: an answer nobody asked for");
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
