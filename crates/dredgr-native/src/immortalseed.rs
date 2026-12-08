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

#[cfg(test)]
mod tests {
    use dredgr_engine::date::{Clock, FixedZone, Timestamp};
    use dredgr_engine::login::{LoginError, Session};
    use dredgr_engine::search::{Method, Query, Response, SearchError, SearchType};

    use super::{FAILED, ImmortalSeed, NOT_RESULTS, read, squeeze};
    use crate::{Inner, NativeRun, run_blocking};

    const BASE: &str = "https://immortalseed.me/";
    const NOW: Timestamp = Timestamp(1_795_000_000);
    const LOCAL: FixedZone = FixedZone(3600);

    fn is_with(user: &str, pass: &str, freeleech: bool) -> ImmortalSeed {
        let (user, pass) = (user.to_string(), pass.to_string());
        ImmortalSeed::new(BASE.into(), move |n| match n {
            "username" => Box::leak(user.clone().into_boxed_str()),
            "password" => Box::leak(pass.clone().into_boxed_str()),
            "freeleechOnly" => {
                if freeleech {
                    "true"
                } else {
                    "false"
                }
            }
            _ => "",
        })
    }

    fn is(user: &str, pass: &str) -> ImmortalSeed {
        is_with(user, pass, false)
    }

    fn q(kind: SearchType, text: &str, season: &str, ep: &str, categories: Vec<u32>) -> Query {
        let some = |v: &str| (!v.is_empty()).then(|| v.to_string());
        Query { kind, q: some(text), season: some(season), ep: some(ep), categories, ..Query::default() }
    }

    #[test]
    fn terms_lose_the_range_from_space_to_dot() {
        assert_eq!(squeeze("  a!b\"c#d$e%f&g'h(i)j*k+l,m-n.o/p_q  "), "a b c d e f g h i j k l m n o/p q");
        assert_eq!(squeeze(" -._ "), "");
        assert_eq!(squeeze("Café 日本"), "Café 日本");
    }

    /// The requests as Prowlarr's (golden `native/immortalseed.json`, `modes-*`, `cats-*`).
    #[test]
    fn requests_are_prowlarrs() {
        let t = is("u", "p-fake");
        let at = |rest: &str| {
            Some(format!("{BASE}browse.php?category=0&include_dead_torrents=yes&sort=added&order=desc{rest}"))
        };
        let s = |kind, text: &str| t.search_url(&q(kind, text, "", "", vec![]));
        assert_eq!(s(SearchType::Search, ""), at(""));
        assert_eq!(
            s(SearchType::Search, "Some.Film.2020"),
            at("&do=search&keywords=Some+Film+2020&search_type=t_name")
        );
        assert_eq!(s(SearchType::Search, " -._ "), at(""));
        assert_eq!(
            t.search_url(&q(SearchType::Tv, "Some Show", "1", "2", vec![])),
            at("&do=search&keywords=Some+Show+S01E02&search_type=t_name")
        );
        assert_eq!(
            t.search_url(&q(SearchType::Tv, "Some Show", "2026", "11/28", vec![])),
            at("&do=search&keywords=Some+Show+2026+11+28&search_type=t_name")
        );
        assert_eq!(
            s(SearchType::Search, "Café & co +1 a’b–c 100% 日本"),
            at("&do=search&keywords=Caf%C3%A9+co+1+a+b+c+100+%E6%97%A5%E6%9C%AC&search_type=t_name")
        );
        assert_eq!(t.search_url(&q(SearchType::Search, "", "", "", vec![2045])), at("&selectedcats2=59"));
        assert_eq!(
            t.search_url(&q(SearchType::Search, "", "", "", vec![2000])),
            at("&selectedcats2=59%2C60%2C16%2C18%2C17%2C34%2C62%2C14%2C33")
        );
        assert_eq!(t.search_url(&q(SearchType::Search, "", "", "", vec![6000])), None);
    }

    fn row(cat: &str, name: &str, [size, grabs, seeders, leechers]: [&str; 4]) -> String {
        format!(
            "<tr><td>{cat}</td><td>{name}</td><td><a href=\"https://immortalseed.me/download.php?id=1\">DL</a></td><td>0</td><td>{size}</td><td>{grabs}</td><td>{seeders}</td><td>{leechers}</td></tr>"
        )
    }

    fn name(id: u32, title: &str, extra: &str, date: &str) -> String {
        format!(
            "<div><a href=\"details.php?id={id}\">Short</a></div><div class=\"tooltip-content\"><div>{title}</div><div>Drama | Sci Fi</div></div><div>{extra}</div><div>{date} by x</div>"
        )
    }

    const CAT: &str = "<a href=\"browse.php?category=16\"><img alt=\"c\"></a>";
    const DATE: &str = "2026-11-21 06:45 PM";

    fn page(rows: &str) -> String {
        format!(
            "<a href=\"logout.php\">Logout</a><table id=\"sortabletable\"><tbody><tr><td>Type</td><td>Name</td></tr>{rows}</tbody></table>"
        )
    }

    /// The rows as Prowlarr reads them (golden `rows`, `title-*`, `fl-*`, `date-*`).
    #[test]
    fn rows_are_read_as_observed() {
        let clock = Clock { now: NOW, zone: &LOCAL };
        let free = "<img title=\"Free Torrent\"><img title=\"x2 Torrent\">";
        let rows = [
            row(CAT, &name(1, " Some Film 2020 1080p ", free, DATE), ["8.74 GB", "40", "12", " 3 "]),
            row(
                "<a href=\"browse.php?sort=added&amp;category=8\">c</a>",
                &name(2, "Some Show S01E02", "<img title=\"Silver Torrent\">", "2026-11-21 12:30 AM"),
                ["1 GB", "0", "1", "1"],
            ),
            row(CAT, &name(3, "Bad Date", "", "2026-02-30 10:00 AM"), ["1 GB", "1", "1", "1"]),
            row(CAT, &name(1, "Twice", "", DATE), ["1 GB", "1", "1", "1"]),
            row(CAT, &name(4, "No Date", "", "Today"), ["1 GB", "1", "1", "1"]),
            row("<a href=\"browse.php?CATEGORY=8\">c</a>", &name(5, "Upper", "", DATE), ["1 GB", "1", "1", "1"]),
        ]
        .concat();
        let out = read(&is("u", "p"), &page(&rows), &clock, &[]).expect("read");
        let r: Vec<_> = out.releases.iter().map(|x| x.to_owned()).collect();
        assert_eq!(
            r.iter().map(|x| x.title.as_str()).collect::<Vec<_>>(),
            ["Some Film 2020 1080p", "Some Show S01E02", "No Date", "Upper"]
        );
        assert_eq!(
            (r[0].published, r[0].categories.clone(), r[0].size, r[0].description.as_deref()),
            (Timestamp(1_795_283_100), vec![2040, 100_016], Some(9_384_503_541), Some("Drama,SciFi"))
        );
        assert_eq!(
            (r[0].details.as_deref(), r[0].download.as_deref()),
            (Some("https://immortalseed.me/details.php?id=1"), Some("https://immortalseed.me/download.php?id=1"))
        );
        assert_eq!(
            (r[0].grabs, r[0].seeders, r[0].leechers, r[0].download_volume_factor, r[0].upload_volume_factor),
            (Some(40), Some(12), Some(3), Some(0.0), Some(2.0))
        );
        assert_eq!((r[0].minimum_ratio, r[0].minimum_seed_time), (Some(1.0), Some(86_400)));
        assert_eq!(
            (r[1].published, r[1].categories.clone(), r[1].download_volume_factor, r[1].upload_volume_factor),
            (Timestamp(1_795_217_400), vec![5040, 100_008], Some(0.5), Some(1.0))
        );
        assert_eq!(r[2].published, NOW);
        assert_eq!(out.unread.as_ref().map(|u| u.rows), Some(1));
        let free_only = read(&is_with("u", "p", true), &page(&rows), &clock, &[]).expect("read");
        assert_eq!(free_only.releases.iter().map(|x| x.to_owned().title).collect::<Vec<_>>(), ["Some Film 2020 1080p"]);
        let tv = read(&is("u", "p"), &page(&rows), &clock, &[5000]).expect("read");
        assert_eq!(tv.releases.iter().map(|x| x.to_owned().title).collect::<Vec<_>>(), ["Some Show S01E02", "Upper"]);
    }

    fn html(status: u16, body: &str) -> Response {
        Response { status, headers: vec![("content-type".into(), "text/html".into())], body: body.as_bytes().to_vec() }
    }

    fn moved(to: &str, cookie: &str) -> Response {
        Response {
            status: 302,
            headers: vec![("Location".into(), to.into()), ("Set-Cookie".into(), format!("{cookie}; path=/"))],
            body: Vec::new(),
        }
    }

    /// A request as sent: its method, path, cookie and body.
    type Sent = (Method, String, String, String);

    fn search_as(
        t: &ImmortalSeed,
        session: &mut Session,
        answers: Vec<Response>,
    ) -> (Vec<Sent>, Result<usize, SearchError>) {
        let mut sent = Vec::new();
        let mut left = answers.into_iter();
        let query = Query { kind: SearchType::Search, q: Some("x".into()), ..Query::default() };
        let out = run_blocking(
            NativeRun(Inner::ImmortalSeed(t.search(session, &query, Clock { now: NOW, zone: &LOCAL }))),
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
        search_as(&is("u", "p-fake"), session, answers)
    }

    /// The login (golden `login`, `login-*`, `creds-escape`): the form, its redirects followed,
    /// logged in on `logout.php`; a search page without it logs in once more (`renewed`).
    #[test]
    fn logins_post_the_form() {
        let rows = page(&row(CAT, &name(1, "A", "", DATE), ["1 GB", "1", "1", "1"]));
        let mut s = Session::new();
        let (sent, out) = search(
            &mut s,
            vec![moved("index.php", "m=s-1"), html(200, "<a href=\"logout.php\">x</a>"), html(200, &rows)],
        );
        assert_eq!(sent[0], (Method::Post, "takelogin.php".into(), String::new(), "username=u&password=p-fake".into()));
        assert_eq!(
            (sent[1].1.as_str(), sent[1].2.as_str(), sent[2].1.as_str(), sent[2].2.as_str(), out),
            ("index.php", "m=s-1", "browse.php", "m=s-1", Ok(1))
        );
        let (sent, out) = search(
            &mut s,
            vec![
                html(200, "<form>login</form>"),
                moved("index.php", "m=s-2"),
                html(200, "logout.php"),
                html(200, &rows),
            ],
        );
        assert_eq!(
            (sent.len(), sent[0].2.as_str(), sent[1].2.as_str(), sent[3].2.as_str(), out),
            (4, "m=s-1", "", "m=s-2", Ok(1))
        );
        let refused = |answer: Response| search(&mut Session::new(), vec![answer]).1;
        assert_eq!(
            refused(html(200, "<p>Invalid username or password!</p>")),
            Err(SearchError::Login(LoginError::Rejected(FAILED.into())))
        );
        assert_eq!(refused(html(500, "logout.php")), Err(SearchError::Login(LoginError::Status(500))));
    }

    /// A page without `logout.php` or the results right after a login fails (EXPLAINED
    /// `immortalseed-not-a-results-page`); a 5xx fails without a login.
    #[test]
    fn pages_that_are_not_answers_fail() {
        let held = || Session::from_cookies(vec![("m".into(), "s-1".into())]);
        let login = |last: Response| vec![html(403, "Forbidden"), html(200, "logout.php"), last];
        assert_eq!(
            search(&mut held(), login(html(403, "Forbidden"))).1,
            Err(SearchError::Response(NOT_RESULTS.into()))
        );
        assert_eq!(search(&mut held(), vec![html(200, "<a href=\"logout.php\">x</a> Nothing found")]).1, Ok(0));
        assert_eq!(
            search(&mut held(), vec![html(503, "Down")]),
            (vec![(Method::Get, "browse.php".into(), "m=s-1".into(), String::new())], Err(SearchError::Status(503)))
        );
    }
}
