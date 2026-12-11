//! ImmortalSeed, a general tracker, whose protocol Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/ImmortalSeed.cs` speaks (read as data, the custom-code rule); no page of
//! the site could be read without an account. Checked against Prowlarr in the mock: goldens
//! `native/immortalseed.json` and `immortalseed-clock.json` (`cargo xt compare native
//! immortalseed`), replayed by `compare_native::replay`.
//!
//! - Login: `POST <base>takelogin.php` with `username` and `password`, redirects followed; the
//!   session is the cookies, taken when the page holds `logout.php`; otherwise "ImmortalSeed Auth
//!   Failed".
//! - Search: `GET <base>browse.php?category=0&include_dead_torrents=yes&sort=added&order=desc`, a
//!   term adding `do=search&keywords=<term>&search_type=t_name` (its runs of the characters from
//!   space to `.` and `_` one space), the site categories asked `selectedcats2=<id>,<id>`. One
//!   page, no paging. A page without `logout.php` is a session ended: log in, ask once more;
//!   a 429 or 5xx fails without a login (EXPLAINED `libble-no-login-on-failure`).
//! - Answer ([`read`]): the rows of `table#sortabletable > tbody > tr` with a details link, cells
//!   by position: the title the tooltip's first `div` (the details link's text without one), the
//!   genres its second, the date the name cell's last `div` (`yyyy-MM-dd hh:mm tt`); free leech,
//!   silver and x2 from images' `title`; "Freeleech Only" leaves the other rows out; ratio 1 and
//!   24 h.
//! - Differences: see `SPEC.declared` and `verify/EXPLAINED.toml` (`immortalseed-*`).

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::css::Selector;
use dredgr_engine::date::{Clock, DateFormat};
use dredgr_engine::definition::Privacy;
use dredgr_engine::html::{DOCUMENT, Document, NodeId};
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
    Setting {
        name: "freeleechOnly",
        label: "Freeleech Only",
        kind: SettingKind::Checkbox,
        help: "Show freeleech releases only",
        required: false,
        default: "false",
    },
];

pub const SPEC: Spec = Spec {
    id: "immortalseed",
    name: "ImmortalSeed",
    implementation: "ImmortalSeed",
    description: "ImmortalSeed (iS) is a Private Torrent Tracker for MOVIES / TV / GENERAL",
    language: "en-US",
    links: &["https://immortalseed.me/"],
    legacy: &[],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-login-first",
        "native-force-save",
        "rows-left-out",
        "immortalseed-not-a-results-page",
        "immortalseed-links",
        "libble-no-login-on-failure",
    ],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Prowlarr's spacing between requests to the site (its rate limit for ImmortalSeed).
pub const SPACING: Duration = Duration::from_secs(5);

/// Redirects a request may take (Prowlarr's: the fifth ends it).
const MAX_REDIRECTS: u32 = 4;

/// The site's categories: its id, the standard category, its name (Prowlarr's mapping, in its
/// order: a parent asked sends its children's ids in this order).
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("3", 8000, "Nuked"),
    ("32", 5070, "Anime"),
    ("23", 4000, "Apps"),
    ("35", 3030, "Audiobooks"),
    ("31", 5000, "Childrens/Cartoons"),
    ("54", 5080, "Documentary - HD"),
    ("53", 5080, "Documentary - SD"),
    ("22", 7020, "Ebooks"),
    ("41", 7030, "Comics"),
    ("46", 7010, "Magazines"),
    ("25", 4050, "Games"),
    ("61", 1010, "Games Nintendo"),
    ("26", 4050, "Games-PC ISO"),
    ("28", 1180, "Games-PSx"),
    ("29", 1040, "Games Xbox"),
    ("49", 4040, "Mobile"),
    ("51", 4070, "Android"),
    ("50", 4060, "IOS"),
    ("52", 4010, "Windows"),
    ("59", 2045, "Movies-4k"),
    ("60", 2010, "Non-English 4k Movies"),
    ("16", 2040, "Movies HD"),
    ("18", 2010, "Movies HD Non-English"),
    ("17", 2030, "TS/CAM/PPV"),
    ("34", 2010, "Movies Low Def Non-English"),
    ("62", 2000, "Movies-Packs"),
    ("14", 2030, "Movies-SD"),
    ("33", 2010, "Movies SD Non-English"),
    ("30", 3050, "Music"),
    ("37", 3040, "FLAC"),
    ("36", 3010, "MP3"),
    ("39", 3050, "Music Other"),
    ("38", 3020, "Music Video"),
    ("45", 8000, "Other"),
    ("7", 5060, "Sports Tv"),
    ("44", 5060, "Sports Fitness-Instructional"),
    ("58", 5060, "Olympics"),
    ("67", 5060, "World Cup"),
    ("47", 5030, "TV - 480p"),
    ("64", 5045, "TV - 4K"),
    ("8", 5040, "TV - High Definition"),
    ("48", 5030, "TV - Standard Definition - x264"),
    ("9", 5030, "TV - Standard Definition - XviD"),
    ("63", 5045, "TV Season Packs - 4K"),
    ("4", 5040, "TV Season Packs - HD"),
    ("6", 5030, "TV Season Packs - SD"),
];

/// What every logged-in page holds (the menu's logout link).
const LOGGED_IN: &[u8] = b"logout.php";
/// What the results table is marked by.
const RESULTS: &[u8] = b"sortabletable";
/// What a search says of a page that is not its answer right after a login.
const NOT_RESULTS: &str = "ImmortalSeed answered the search right after logging in with a page that is neither logged in nor a list of torrents";
/// What the login says when the page is not logged in (Prowlarr's words).
const FAILED: &str = "ImmortalSeed Auth Failed";

#[derive(Debug)]
pub struct ImmortalSeed {
    pub(crate) base: String,
    username: String,
    password: String,
    freeleech: bool,
    pub(crate) caps: Caps,
}

impl ImmortalSeed {
    /// Both credentials required (Prowlarr's validator, `UserPassTorrentBaseSettings`: checked
    /// by the [`Spec`]).
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> ImmortalSeed {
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
        ImmortalSeed {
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
        if !self.caps.mode(q.kind).available() || self.caps.answers_empty(q) {
            return None;
        }
        let words = term::sanitized(q.q.as_deref().unwrap_or(""));
        let term = match q.kind {
            SearchType::Tv => format!("{} {}", words.trim(), crate::avistaz::episode_term(q, false)),
            _ => words,
        };
        let term = squeeze(&term);
        let mut query = String::new();
        push_pair(&mut query, "category", "0");
        push_pair(&mut query, "include_dead_torrents", "yes");
        push_pair(&mut query, "sort", "added");
        push_pair(&mut query, "order", "desc");
        if !term.is_empty() {
            push_pair(&mut query, "do", "search");
            push_pair(&mut query, "keywords", &term);
            push_pair(&mut query, "search_type", "t_name");
        }
        let cats = self.caps.map.tracker_categories(&q.categories);
        if !cats.is_empty() {
            push_pair(&mut query, "selectedcats2", &cats.join(","));
        }
        Some(format!("{}browse.php?{query}", self.base))
    }

    fn login_request(&self) -> Request {
        let mut body = String::new();
        push_pair(&mut body, "username", &self.username);
        push_pair(&mut body, "password", &self.password);
        let headers = vec![("Content-Type".into(), "application/x-www-form-urlencoded".into())];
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

/// Prowlarr's `[ -._]+` to one space, then trimmed: the class's ` -.` is the range from space to
/// `.` (`!"#$%&'()*+,-.`), so all of those go too.
fn squeeze(term: &str) -> String {
    let mut out = String::with_capacity(term.len());
    let mut gap = false;
    for c in term.chars() {
        if (' '..='.').contains(&c) || c == '_' {
            gap = true;
            continue;
        }
        if gap && !out.is_empty() {
            out.push(' ');
        }
        gap = false;
        out.push(c);
    }
    out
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
    Login,
    LoginWait,
    Search,
    SearchWait,
    Finished,
}

/// An ImmortalSeed search in progress.
pub struct SearchRun<'a> {
    t: &'a ImmortalSeed,
    session: &'a mut Session,
    url: Option<String>,
    state: State,
    /// Where a redirect leads (empty: the step's own address).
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
                self.state = State::LoginWait;
                // Prowlarr drops the old session's cookies before the form.
                self.session.clear();
                self.hops = 0;
                Step::Request(self.t.login_request())
            }
            State::Login => {
                self.state = State::LoginWait;
                Step::Request(session_get(&self.t.base, &self.at, self.session))
            }
            State::Search => {
                self.state = State::SearchWait;
                let url =
                    if follow { self.at.as_str() } else { self.url.as_deref().expect("a search with an address") };
                let mut req = session_get(&self.t.base, url, self.session);
                req.headers.push(("Accept".into(), "text/html".into()));
                Step::Request(req)
            }
            State::Finished => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::LoginWait | State::SearchWait => panic!("ImmortalSeed: stepped while an answer is owed"),
        }
    }

    /// A redirect to follow from `from`: its target kept; a redirect without one, or one too
    /// many, the error.
    fn redirect(&mut self, from: String, resp: &Response, login: bool) -> Result<(), SearchError> {
        let Some(to) = location(&from, resp) else {
            return Err(if login {
                SearchError::Login(LoginError::Status(resp.status))
            } else {
                SearchError::Status(resp.status)
            });
        };
        if self.hops >= MAX_REDIRECTS {
            let why = format!("ImmortalSeed redirected more than {MAX_REDIRECTS} times");
            return Err(if login {
                SearchError::Login(LoginError::Redirects(why))
            } else {
                SearchError::Redirects(why)
            });
        }
        self.hops += 1;
        self.at = to;
        Ok(())
    }

    pub fn feed(&mut self, resp: Response) {
        match self.state {
            State::LoginWait => self.read_login(resp),
            State::SearchWait => self.read_search(resp),
            _ => panic!("ImmortalSeed: an answer nobody asked for"),
        }
    }

    /// The form's answer, its redirects followed: logged in when it holds `logout.php`.
    fn read_login(&mut self, resp: Response) {
        self.session.absorb(&resp.headers);
        if (300..400).contains(&resp.status) {
            let from =
                if self.at.is_empty() { format!("{}takelogin.php", self.t.base) } else { std::mem::take(&mut self.at) };
            match self.redirect(from, &resp, true) {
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
        let url = if self.at.is_empty() { self.url.clone().unwrap_or_default() } else { std::mem::take(&mut self.at) };
        let read = match resp.status {
            s @ (429 | 500..=599) => Err(SearchError::Status(s)),
            // Prowlarr follows a search's redirect and reads where it leads.
            s if (300..400).contains(&s) => match self.redirect(url, &resp, false) {
                Ok(()) => {
                    self.state = State::Search;
                    return;
                }
                Err(e) => Err(e),
            },
            // The session ended: log in and ask once more.
            _ if !has(&resp.body, LOGGED_IN) && !self.logged_in => {
                self.state = State::LoginDue;
                return;
            }
            // Right after a login, a page neither logged in nor holding the results fails
            // (EXPLAINED `immortalseed-not-a-results-page`; Prowlarr: no releases).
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
        matches!(self.state, State::LoginDue | State::Login | State::LoginWait)
    }

    pub fn adopt_session(&mut self, session: Session) {
        assert_eq!(self.state, State::LoginDue, "ImmortalSeed: adopt_session without a login due");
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
    genres: Selector,
    download: Selector,
    category: Selector,
    date: Selector,
    size: Selector,
    grabs: Selector,
    seeders: Selector,
    leechers: Selector,
    free: Selector,
    silver: Selector,
    double: Selector,
}

fn selectors() -> &'static Selectors {
    static S: std::sync::OnceLock<Selectors> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let s = |t: &str| Selector::new(t).expect("ImmortalSeed's selectors compile");
        Selectors {
            rows: s("table#sortabletable > tbody > tr:has(a[href*=\"details.php?id=\"])"),
            details: s("div > a[href*=\"details.php?id=\"]"),
            title: s(".tooltip-content > div:nth-of-type(1)"),
            genres: s(".tooltip-content > div:nth-of-type(2)"),
            download: s("a[href*=\"download.php\"]"),
            category: s("td:nth-of-type(1) a"),
            date: s("td:nth-of-type(2) > div:last-child"),
            size: s("td:nth-of-type(5)"),
            grabs: s("td:nth-child(6)"),
            seeders: s("td:nth-of-type(7)"),
            leechers: s("td:nth-of-type(8)"),
            free: s("img[title^=\"Free Torrent\"], img[title^=\"Sitewide Free Torrent\"]"),
            silver: s("img[title^=\"Silver Torrent\"]"),
            double: s("img[title^=\"x2 Torrent\"]"),
        }
    })
}

fn date_format() -> &'static DateFormat {
    static F: std::sync::OnceLock<DateFormat> = std::sync::OnceLock::new();
    F.get_or_init(|| DateFormat::new("yyyy-MM-dd hh:mm tt").expect("ImmortalSeed's date format compiles"))
}

/// The first `\d{4}-\d{2}-\d{2} \d{2}:\d{2} [AaPp][Mm]` of `text` (ASCII digits, as .NET's
/// `\d` reads the site's own digits).
fn date_in(text: &str) -> Option<&str> {
    const SHAPE: &[u8] = b"dddd-dd-dd dd:dd ap";
    let b = text.as_bytes();
    let fits = |at: usize| {
        b.len() - at >= SHAPE.len()
            && SHAPE.iter().zip(&b[at..]).enumerate().all(|(i, (&s, &c))| match s {
                b'd' => c.is_ascii_digit(),
                b'a' => matches!(c, b'A' | b'a' | b'P' | b'p'),
                b'p' => matches!(c, b'M' | b'm') && i == SHAPE.len() - 1,
                s => s == c,
            })
    };
    (0..b.len()).find(|&at| fits(at)).map(|at| &text[at..at + SHAPE.len()])
}

/// The page's releases, in the site's order.
fn read(t: &ImmortalSeed, text: &str, clock: &Clock<'_>, requested: &[u32]) -> Result<Outcome, SearchError> {
    let doc = Document::parse(text);
    let rows = selectors().rows.select_all(&doc, DOCUMENT);
    let mut releases = Releases::default();
    releases.reserve(rows.len(), 256);
    let mut tally = Rows::default();
    // A torrent listed twice is one release (the first kept).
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
    dredgr_engine::release::parse_count(net_trim(text)).map_err(|e| SearchError::Row(e.to_string()))
}

fn torrent(
    t: &ImmortalSeed,
    doc: &Document,
    row: NodeId,
    clock: &Clock<'_>,
    requested: &[u32],
) -> Result<Option<(Release, Option<u64>)>, SearchError> {
    let sel = selectors();
    let missing = |what: &str| SearchError::Row(format!("a row without its {what}"));
    let text = |s: &Selector, what: &str| s.select_first(doc, row).map(|c| doc.text(c)).ok_or_else(|| missing(what));
    let down = if sel.free.select_first(doc, row).is_some() {
        0.0
    } else if sel.silver.select_first(doc, row).is_some() {
        0.5
    } else {
        1.0
    };
    // Free leech only: the others are not asked for (Prowlarr leaves them out the same).
    if t.freeleech && down != 0.0 {
        return Ok(None);
    }
    let details = sel.details.select_first(doc, row).ok_or_else(|| missing("details link"))?;
    let title = sel.title.select_first(doc, row).unwrap_or(details);
    let title = net_trim(&doc.text(title)).to_string();
    if title.is_empty() {
        return Err(missing("title"));
    }
    let href = doc.attr(details, "href").unwrap_or("");
    let file = sel
        .download
        .select_first(doc, row)
        .and_then(|a| doc.attr(a, "href"))
        .ok_or_else(|| missing("download link"))?;
    let genres = sel
        .genres
        .select_first(doc, row)
        .map(|g| net_trim(&doc.text(g).replace('|', ",").replace(' ', "")).to_string());
    let seeders = count(&text(&sel.seeders, "seeders")?)?;
    let leechers = count(&text(&sel.leechers, "leechers")?)?;
    let size = dredgr_engine::release::parse_size(net_trim(&text(&sel.size, "size")?))
        .map_err(|e| SearchError::Row(e.to_string()))?;
    let grabs = count(&text(&sel.grabs, "snatches")?)?;
    // A row without a category link, or one without `category` in it, cannot be read (Prowlarr
    // fails the page: observed `cat-none`, `cat-no-arg`, `cat-second-link`); an id the site's
    // mapping lacks is no category, the row not asked for (`cat-unknown`, as Prowlarr).
    let category = sel
        .category
        .select_first(doc, row)
        .and_then(|a| doc.attr(a, "href"))
        .and_then(|h| query_value(h, "category"))
        .ok_or_else(|| missing("category"))?;
    let categories = categories(category);
    if !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    let date = text(&sel.date, "date")?;
    let published = match date_in(net_trim(&date)) {
        Some(d) => {
            date_format().parse(d, clock).map_err(|_| SearchError::Row(format!("a date that cannot be read: {d:?}")))?
        }
        // No date in the cell: now (observed `date-words`, `date-blank`, `date-24h`: Prowlarr's
        // default, as SpeedApp's undated rows).
        None => clock.now,
    };
    // Links read against the site's address, as a browser on the page reads them (EXPLAINED
    // `immortalseed-links`; Prowlarr gives them as they are).
    let details = dredgr_engine::release::resolve_url(&t.base, net_trim(href));
    let download = dredgr_engine::release::resolve_url(&t.base, net_trim(file));
    let up = if sel.double.select_first(doc, row).is_some() { 2.0 } else { 1.0 };
    let release = Release {
        title,
        guid: Some(details.clone()),
        details: Some(details),
        download: Some(download),
        description: genres,
        categories,
        size: Some(size),
        grabs: Some(grabs),
        seeders: Some(seeders),
        leechers: Some(leechers),
        published,
        download_volume_factor: Some(down),
        upload_volume_factor: Some(up),
        minimum_ratio: Some(1.0),
        minimum_seed_time: Some(86_400),
        ..Release::default()
    };
    Ok(Some((release, Some(seeders + leechers))))
}

fn categories(id: &str) -> Vec<u32> {
    CATEGORIES
        .iter()
        .filter(|(tracker, ..)| *tracker == id)
        .flat_map(|&(tracker, standard, _)| [standard, custom_id(tracker)])
        .collect()
}

/// The value of `name` in a link's query, the name in any case (observed `cat-upper`), the first
/// of several (`cat-two`).
fn query_value<'h>(href: &'h str, name: &str) -> Option<&'h str> {
    let query = href.split_once('?')?.1.split('#').next().unwrap_or("");
    query.split('&').find_map(|p| p.split_once('=').filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v))
}
