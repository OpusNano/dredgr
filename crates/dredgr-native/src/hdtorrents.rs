//! HD-Torrents, an HD movie and TV tracker, whose protocol Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/HDTorrents.cs` speaks (read as data, the custom-code rule); no page of
//! the site could be read without an account. Checked against Prowlarr in the mock: goldens
//! `native/hdtorrents.json` and `hdtorrents-clock.json` (`cargo xt compare native hdtorrents`),
//! replayed by `compare_native::replay`.
//!
//! - Login: `POST <base>login.php` with `uid` and `pwd`; the session is the cookies, taken when
//!   the answer holds `If your browser doesn't have javascript enabled` (any case); otherwise
//!   the text of `div > font[color="#FF0000"]` is the error.
//! - Search: `GET <base>torrents.php?` a `category[]=<id>&` per site category, `search` (a
//!   movie's or show's IMDb id, then the term), `active=0&options=0`; `(` and `)` sent escaped
//!   and `.` as a space (Prowlarr's, against the site's "hacking" check). One page, no paging.
//!   A page holding `Error:You're not authorized` is a session ended: log in, ask once more.
//! - Answer ([`read`]): the rows of `table.mainblockcontenttt` with a `td.mainblockcontent` but
//!   the first, cells by position; the date is the attribute names of the seventh cell's first
//!   element (the site's broken markup), seeders, leechers and snatches counted from the end.
//!   The user's rank (`table.navus`) VIP, Uploader or staff makes everything free.
//! - Differences: a page neither holding the table nor logged in, "not authorized" right after
//!   a login, or a redirect fails (EXPLAINED `hdtorrents-not-a-results-page`; Prowlarr: no
//!   releases); a user bar without the rank's cell and a row without the poster's `onmouseover`
//!   are read without them (`hdtorrents-missing-parts`; Prowlarr fails the search); a row whose
//!   download cell has no link is left out (`hdtorrents-no-download-link`; Prowlarr links the
//!   site's root); other rows Prowlarr fails on are left out (`rows-left-out`).

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::css::Selector;
use dredgr_engine::date::{Clock, DateFormat};
use dredgr_engine::definition::Privacy;
use dredgr_engine::html::{DOCUMENT, Document, NodeId};
use dredgr_engine::login::{LoginError, Session};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases, tags};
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
    id: "hdtorrents",
    name: "HD-Torrents",
    implementation: "HDTorrents",
    description: "HD-Torrents is a private torrent website with HD torrents and strict rules on their content.",
    language: "en-US",
    links: &["https://hdts.ru/", "https://hd-torrents.org/", "https://hd-torrents.net/", "https://hd-torrents.me/"],
    legacy: &[],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-login-first",
        "native-force-save",
        "rows-left-out",
        "hdtorrents-not-a-results-page",
        "hdtorrents-missing-parts",
        "hdtorrents-no-download-link",
    ],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Prowlarr's spacing between requests to the site.
pub const SPACING: Duration = Duration::from_secs(2);

/// Redirects a file's link may take (Prowlarr's: the fifth ends it).
const MAX_REDIRECTS: u32 = 4;

/// The seeding rules Prowlarr writes for every torrent (48 hours, ratio 1).
const SEED_TIME: u64 = 172_800;

/// The site's categories: its id, the standard category, its name.
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("70", 2050, "Movie/UHD/Blu-Ray"),
    ("1", 2050, "Movie/Blu-Ray"),
    ("71", 2045, "Movie/UHD/Remux"),
    ("2", 2040, "Movie/Remux"),
    ("5", 2040, "Movie/1080p/i"),
    ("3", 2040, "Movie/720p"),
    ("64", 2045, "Movie/2160p"),
    ("63", 3000, "Movie/Audio Track"),
    ("72", 5045, "TV Show/UHD/Blu-ray"),
    ("59", 5040, "TV Show/Blu-ray"),
    ("73", 5045, "TV Show/UHD/Remux"),
    ("60", 5040, "TV Show/Remux"),
    ("30", 5040, "TV Show/1080p/i"),
    ("38", 5040, "TV Show/720p"),
    ("65", 5045, "TV Show/2160p"),
    ("44", 3000, "Music/Album"),
    ("61", 3020, "Music/Blu-Ray"),
    ("62", 3020, "Music/Remux"),
    ("57", 3020, "Music/1080p/i"),
    ("45", 3020, "Music/720p"),
    ("66", 3020, "Music/2160p"),
    ("58", 6000, "XXX/Blu-ray"),
    ("74", 6000, "XXX/UHD/Blu-ray"),
    ("48", 6000, "XXX/1080p/i"),
    ("47", 6000, "XXX/720p"),
    ("67", 6000, "XXX/2160p"),
];

/// The text of the page the login answers when it took the credentials.
const WELCOME: &str = "if your browser doesn't have javascript enabled";
/// The text of a page asked without a session.
const NOT_AUTHORIZED: &[u8] = b"Error:You're not authorized";
/// What a search says of a page that is not its answer (neither the results table nor a
/// logged-in page).
const NOT_RESULTS: &str =
    "HD-Torrents answered the search with a page that is neither logged in nor a list of torrents";
/// What a search says when the site refuses the session it just gave.
const STILL_REFUSED: &str = "HD-Torrents answered \"not authorized\" right after logging in";
/// What the login says when the page names no reason.
const UNKNOWN: &str = "Couldn't login";

/// The ranks whose every download is free.
const FREE_RANKS: &[&str] = &["vip", "uploader", "hd internal", "moderator", "administrator", "owner"];

#[derive(Debug)]
pub struct HdTorrents {
    pub(crate) base: String,
    username: String,
    password: String,
    pub(crate) caps: Caps,
}

impl HdTorrents {
    /// Both credentials required (Prowlarr's validator, `UserPassTorrentBaseSettings`: checked
    /// by the [`Spec`]).
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> HdTorrents {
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
            tv: Mode { params: vec!["q", "season", "ep", "imdbid"] },
            movie: Mode { params: vec!["q", "imdbid"] },
            music: Mode { params: vec!["q"] },
            map: CategoryMap { mappings },
            tags: vec![("internal", "Uploader is an internal release group")],
            ..Caps::default()
        };
        HdTorrents { base, username: get("username").to_string(), password: get("password").to_string(), caps }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        let mut s = vec![self.username.as_str(), self.password.as_str()];
        s.retain(|x| !x.trim().is_empty());
        s
    }

    /// The search's address; none when the site is not asked (a mode the caps lack, a category
    /// it does not have).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        let words = term::sanitized(q.q.as_deref().unwrap_or(""));
        let (term, imdb) = match q.kind {
            SearchType::Movie => (q.q.as_deref().unwrap_or("").trim().to_string(), term::imdb(q)),
            SearchType::Tv => {
                (format!("{} {}", words, crate::avistaz::episode_term(q, false)).trim().to_string(), term::imdb(q))
            }
            _ => (words.trim().to_string(), None),
        };
        let mut url = format!("{}torrents.php?", self.base);
        for c in self.caps.map.tracker_categories(&q.categories) {
            url.push_str("category[]=");
            url.push_str(&c);
            url.push('&');
        }
        let search =
            [imdb.unwrap_or_default(), term].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
        let mut query = String::new();
        push_pair(&mut query, "search", &search);
        push_pair(&mut query, "active", "0");
        push_pair(&mut query, "options", "0");
        url.push_str(&query.replace('(', "%28").replace(')', "%29").replace('.', "%20"));
        Some(url)
    }

    /// The login: the form as given, without the old session's cookies.
    fn login_request(&self) -> Request {
        let mut body = String::new();
        push_pair(&mut body, "uid", &self.username);
        push_pair(&mut body, "pwd", &self.password);
        let login = format!("{}login.php", self.base);
        let headers = vec![
            ("Content-Type".into(), "application/x-www-form-urlencoded".into()),
            ("Referer".into(), login.clone()),
        ];
        Request { method: Method::Post, url: login, headers, body: Some(body) }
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

/// Whether a page says the session is gone (Prowlarr's `CheckIfLoginNeeded`, case kept).
fn not_authorized(body: &[u8]) -> bool {
    body.windows(NOT_AUTHORIZED.len()).any(|w| w == NOT_AUTHORIZED)
}

/// Whether a page is the search's answer: the results table, or a logged-in page (the
/// logout link) without one, the site's "nothing found".
fn results_page(body: &[u8]) -> bool {
    let has = |n: &[u8]| body.windows(n.len()).any(|w| w == n);
    has(b"mainblockcontenttt") || has(b"logout.php")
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    LoginDue,
    LoginWait,
    Search,
    SearchWait,
    Finished,
}

pub struct SearchRun<'a> {
    t: &'a HdTorrents,
    session: &'a mut Session,
    url: Option<String>,
    state: State,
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
                self.session.clear();
                Step::Request(self.t.login_request())
            }
            State::Search => {
                self.state = State::SearchWait;
                let mut req = self.t.get(self.url.as_deref().expect("a search with an address"), self.session);
                req.headers.push(("Accept".into(), "text/html".into()));
                Step::Request(req)
            }
            State::Finished => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::LoginWait | State::SearchWait => panic!("HD-Torrents: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        match self.state {
            State::LoginWait => self.read_login(resp),
            State::SearchWait => {
                let failed = matches!(resp.status, 429 | 500..=599);
                // The session ended: log in and ask once more (observed `login`, `renewed`).
                if !self.logged_in && !failed && not_authorized(&resp.body) {
                    self.state = State::LoginDue;
                    return;
                }
                let url = self.url.as_deref().unwrap_or("");
                let read = match resp.status {
                    s if failed => Err(SearchError::Status(s)),
                    // Prowlarr follows a search's redirect and reads where it leads (observed
                    // `redirect-login`, `redirect-other`: no releases); a page that is not the
                    // search's answer, the session still refused right after a login, fail
                    // (EXPLAINED `hdtorrents-not-a-results-page`). 4xx pages are read (`e400`).
                    s if (300..400).contains(&s) => Err(refused(url, &resp)),
                    _ if !results_page(&resp.body) => Err(SearchError::Response(
                        if not_authorized(&resp.body) { STILL_REFUSED } else { NOT_RESULTS }.into(),
                    )),
                    _ => read(self.t, &String::from_utf8_lossy(&resp.body), &self.clock, &self.categories),
                };
                self.finish(read);
            }
            _ => panic!("HD-Torrents: an answer nobody asked for"),
        }
    }

    /// A login's answer: its cookies kept when it holds the welcome text. Its redirects are not
    /// followed (observed `login-302`: an empty answer, "Couldn't login"); a 4xx or 5xx is the
    /// status's failure, whatever the page says (`login-500-welcome`).
    fn read_login(&mut self, resp: Response) {
        self.session.absorb(&resp.headers);
        let page = String::from_utf8_lossy(&resp.body);
        let err = match resp.status {
            200..=399 if page.to_lowercase().contains(WELCOME) => {
                self.logged_in = true;
                self.state = State::Search;
                return;
            }
            200..=399 => LoginError::Rejected(error_text(&page)),
            s => LoginError::Status(s),
        };
        self.session.clear();
        self.finish(Err(SearchError::Login(err)));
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
        assert_eq!(self.state, State::LoginDue, "HD-Torrents: adopt_session without a login due");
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

/// The login page's reason (`div > font[color="#FF0000"]`), or Prowlarr's words for none.
fn error_text(page: &str) -> String {
    let doc = Document::parse(page);
    selectors()
        .error
        .select_first(&doc, DOCUMENT)
        .map(|w| net_trim(&doc.text(w)).to_string())
        .unwrap_or_else(|| UNKNOWN.to_string())
}

struct Selectors {
    error: Selector,
    rank: Selector,
    rows: Selector,
    link: Selector,
    span: Selector,
    imdb: Selector,
    no_ratio: Selector,
    free: Selector,
    half: Selector,
    quarter: Selector,
    three_quarters: Selector,
    internal: Selector,
}

fn selectors() -> &'static Selectors {
    static S: std::sync::OnceLock<Selectors> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let s = |t: &str| Selector::new(t).expect("HD-Torrents' selectors compile");
        Selectors {
            error: s("div > font[color=\"#FF0000\"]"),
            rank: s("table.navus tr"),
            rows: s("table.mainblockcontenttt tr:has(td.mainblockcontent)"),
            link: s("a"),
            span: s("span"),
            imdb: s("a[href*=\"www.imdb.com/title/\"]"),
            no_ratio: s("img[src$=\"no_ratio.png\"]"),
            free: s("img[src$=\"free.png\"]"),
            half: s("img[src$=\"50.png\"]"),
            quarter: s("img[src$=\"25.png\"]"),
            three_quarters: s("img[src$=\"75.png\"]"),
            internal: s("img[src$=\"internal.png\"]"),
        }
    })
}

/// The date format of a row's date tokens (lower case: the parser lowers attribute names).
fn date_format() -> &'static DateFormat {
    static F: std::sync::OnceLock<DateFormat> = std::sync::OnceLock::new();
    F.get_or_init(|| DateFormat::new("dd MMM yyyy HH:mm:ss").expect("HD-Torrents' date format compiles"))
}

/// The value of `name` in a link's query.
fn query_value<'h>(href: &'h str, name: &str) -> Option<&'h str> {
    let query = href.split_once('?')?.1.split('#').next().unwrap_or("");
    query.split('&').find_map(|p| p.split_once('=').filter(|(k, _)| *k == name).map(|(_, v)| v))
}

/// The poster in a details link's `onmouseover`: Prowlarr's `src=\\'.\/([^']+)\\'`, any case,
/// the first place it matches (any one character before the `/`; observed `hover-any-dot`), its
/// backslashes made slashes (`hover-backslash`).
fn poster(base: &str, hover: &str) -> Option<String> {
    let lower = hover.to_ascii_lowercase();
    lower.match_indices("src=\\'").find_map(|(at, _)| {
        let rest = &hover[at + 6..];
        let mut chars = rest.char_indices();
        chars.next().filter(|&(_, c)| c != '\n')?;
        let (slash, c) = chars.next()?;
        if c != '/' {
            return None;
        }
        let path = &rest[slash + 1..];
        let path = path[..path.find('\'')?].strip_suffix('\\')?;
        (!path.is_empty()).then(|| format!("{base}{}", path.replace('\\', "/")))
    })
}

/// The page's releases, in the site's order.
fn read(t: &HdTorrents, text: &str, clock: &Clock<'_>, requested: &[u32]) -> Result<Outcome, SearchError> {
    let sel = selectors();
    let doc = Document::parse(text);
    // The rank in the user bar's second cell; a bar without one is no rank (Prowlarr fails the
    // search: EXPLAINED `hdtorrents-missing-parts`, `navus-one-cell`).
    let free = sel.rank.select_first(&doc, DOCUMENT).and_then(|tr| doc.element_children(tr).nth(1)).is_some_and(|c| {
        let rank = doc.text(c).replace("Rank:", "");
        FREE_RANKS.iter().any(|r| net_trim(&rank).eq_ignore_ascii_case(r))
    });
    let rows = sel.rows.select_all(&doc, DOCUMENT);
    let mut releases = Releases::default();
    releases.reserve(rows.len(), 256);
    let mut tally = Rows::default();
    // A torrent listed twice is one release (observed `row-twice`: the first kept).
    let mut seen = std::collections::HashSet::new();
    // The first row is the header (Prowlarr skips it whatever it holds: `header-plain`).
    for &row in rows.iter().skip(1) {
        if let Some(Some((release, peers))) = tally.count(torrent(t, &doc, row, free, clock, requested))?
            && seen.insert(release.guid.clone())
        {
            releases.push_with_peers(&release, peers);
        }
    }
    tally.end(releases)
}

/// A count as Prowlarr's `TryCoerceInt` reads it: the digits (none: 0, `Edit` too, observed
/// `edit-two`), none beyond a 32-bit count (`seeders-big`).
fn count(text: &str) -> Option<u64> {
    dredgr_engine::release::parse_count(text).ok()
}

fn torrent(
    t: &HdTorrents,
    doc: &Document,
    row: NodeId,
    free: bool,
    clock: &Clock<'_>,
    requested: &[u32],
) -> Result<Option<(Release, Option<u64>)>, SearchError> {
    let sel = selectors();
    let cells: Vec<NodeId> = doc.element_children(row).collect();
    let cell =
        |i: usize| cells.get(i).copied().ok_or_else(|| SearchError::Row(format!("a row without its cell {}", i + 1)));
    let main = sel
        .link
        .select_first(doc, cell(2)?)
        .ok_or_else(|| SearchError::Row("a row without its details link".into()))?;
    let title = doc.text(main);
    // A blank title is no release (Prowlarr drops it: `title-blank`).
    if net_trim(&title).is_empty() {
        return Ok(None);
    }
    let details = format!("{}{}", t.base, doc.attr(main, "href").unwrap_or(""));
    // A link without `onmouseover` has no poster (Prowlarr fails the search: EXPLAINED
    // `hdtorrents-missing-parts`, `hover-none`).
    let poster = doc.attr(main, "onmouseover").and_then(|h| poster(&t.base, h));
    // The fifth cell's first element's link; one without (Prowlarr links the site's root:
    // EXPLAINED `hdtorrents-no-download-link`) or no element (Prowlarr fails) is left out.
    let file = doc
        .element_children(cell(4)?)
        .next()
        .and_then(|a| doc.attr(a, "href"))
        .ok_or_else(|| SearchError::Row("a row without its download link".into()))?;
    let download = format!("{}{file}", t.base);
    let description = sel.span.select_first(doc, cell(2)?).map(|s| net_trim(&doc.text(s)).to_string());
    let size = dredgr_engine::release::parse_size(&doc.text(cell(7)?)).map_err(|e| SearchError::Row(e.to_string()))?;
    let date =
        doc.element_children(cell(6)?).next().ok_or_else(|| SearchError::Row("a row without its date".into()))?;
    let date = doc.attrs(date).map(|(name, _)| name).take(4).collect::<Vec<_>>().join(" ");
    let published = date_format()
        .parse(&date, clock)
        .map_err(|_| SearchError::Row(format!("a date that cannot be read: {date:?}")))?;
    let first = doc
        .element_children(row)
        .next()
        .and_then(|c| doc.element_children(c).next())
        .ok_or_else(|| SearchError::Row("a row without its category link".into()))?;
    let href = doc.attr(first, "href").unwrap_or("");
    // A link without a query Prowlarr fails on (`cat-no-query`); a category it does not know
    // drops the row (`cat-unknown`, `cat-text`).
    if !href.contains('?') {
        return Err(SearchError::Row("a category link without a query".into()));
    }
    let categories = t.caps.map.release_categories(query_value(href, "category").unwrap_or(""));
    if categories.is_empty() || !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    let mut end = cells.len();
    if end >= 1 && doc.text(cells[end - 1]) == "Edit" {
        end -= 1;
    } else if end >= 4 && doc.text(cells[end - 4]) == "Edit" {
        end -= 4;
    }
    let at = |back: usize| {
        end.checked_sub(back).map(|i| cells[i]).ok_or_else(|| SearchError::Row("a row without its counts".into()))
    };
    let seeders = count(&doc.text(at(3)?));
    let leechers = seeders.and(count(&doc.text(at(2)?)));
    let grabs = count(&doc.text(at(1)?));
    let has = |s: &Selector| s.select_first(doc, row).is_some();
    let (down, up) = if has(&sel.no_ratio) {
        (0.0, 0.0)
    } else if free || has(&sel.free) {
        (0.0, 1.0)
    } else if has(&sel.half) {
        (0.5, 1.0)
    } else if has(&sel.quarter) {
        (0.75, 1.0)
    } else if has(&sel.three_quarters) {
        (0.25, 1.0)
    } else {
        (1.0, 1.0)
    };
    let imdb = sel
        .imdb
        .select_first(doc, row)
        .and_then(|a| doc.attr(a, "href"))
        .and_then(|h| h.trim_end_matches('/').rsplit('/').next())
        .and_then(term::imdb_number);
    let release = Release {
        title,
        guid: Some(details.clone()),
        details: Some(details),
        download: Some(download),
        categories,
        size: Some(size),
        grabs,
        seeders,
        leechers,
        published,
        download_volume_factor: Some(down),
        upload_volume_factor: Some(up),
        minimum_ratio: Some(1.0),
        minimum_seed_time: Some(SEED_TIME),
        imdb,
        poster,
        description,
        tags: if has(&sel.internal) { tags::INTERNAL } else { 0 },
        ..Release::default()
    };
    let peers = seeders.zip(leechers).map(|(s, l)| s + l);
    Ok(Some((release, peers)))
}

/// An HD-Torrents grab: the file at its link with the session's cookies, redirects followed (a
/// magnet given as it is).
pub struct GrabRun<'a> {
    t: &'a HdTorrents,
    session: &'a mut Session,
    url: String,
    hops: u32,
    waiting: bool,
    result: Option<Result<Grabbed, SearchError>>,
}

impl GrabRun<'_> {
    pub fn step(&mut self) -> Step {
        assert!(!self.waiting, "HD-Torrents: stepped while an answer is owed");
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
        assert!(self.waiting, "HD-Torrents: an answer nobody asked for");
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
    use super::poster;

    #[test]
    fn posters_are_read_from_the_hover_text_or_not() {
        let rows = [
            (r"<img src=\'./torrents\images\1.jpg\'>", Some("B/torrents/images/1.jpg")),
            (r"<IMG SRC=\'./a.jpg\'>", Some("B/a.jpg")),
            (r"<img src=\'", None),
            ("<img src=\\'\n/a.jpg\\'>", None),
            (r"<img src=\'a.jpg\'>", None),
            (r"<img src=\'./a.jpg>", None),
            (r"<img src=\'./a.jpg'>", None),
            (r"<img src=\'.\'>", None),
        ];
        for (hover, want) in rows {
            assert_eq!(poster("B/", hover).as_deref(), want, "{hover}");
        }
    }
}
