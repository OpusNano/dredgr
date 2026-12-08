//! TorrentBytes, a general tracker, whose protocol Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/TorrentBytes.cs` speaks (read as data, the custom-code rule); no page of
//! the site could be read without an account. Checked against Prowlarr in the mock: goldens
//! `native/torrentbytes.json` and `torrentbytes-clock.json` (`cargo xt compare native
//! torrentbytes`), replayed by `compare_native::replay`.
//!
//! - Login: `POST <base>takelogin.php` with `username`, `password`, `returnto=/` and
//!   `login=Log in!` (ISO-8859-1), redirects followed; the session is the cookies, taken when the
//!   page holds `my.php`; otherwise the text of `td.embedded` is the error.
//! - Search: `GET <base>browse.php?incldead=1&search=<term>&sc=1`, an IMDb id (TV and movies)
//!   `search=<tt..>&sc=2` instead; `&c<id>=1` for every site category asked (a parent's
//!   children too). One page, no paging. A page without `my.php` is a session ended: log in, ask
//!   once more.
//! - Answer ([`read`]): ISO-8859-1 pages; the rows of `table > tbody:has(tr > td.colhead)`
//!   without a `td.colhead`, cells by position; a green `F`..`L` mark is free leech.
//! - Differences: a page neither logged in nor holding the results right after a login fails
//!   (EXPLAINED `torrentbytes-not-a-results-page`; Prowlarr: no releases); a row without a title
//!   is passed over, not the end of the page (`torrentbytes-blank-row`); links read against the
//!   site's address and the category from the link's `cat` (`torrentbytes-links`); other rows
//!   Prowlarr fails on are left out (`rows-left-out`).

use std::borrow::Cow;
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
];

pub const SPEC: Spec = Spec {
    id: "torrentbytes",
    name: "Torrent Bytes",
    implementation: "TorrentBytes",
    description: "A decade of TorrentBytes",
    language: "en-US",
    links: &["https://www.torrentbytes.net/"],
    legacy: &[],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-login-first",
        "native-force-save",
        "rows-left-out",
        "torrentbytes-not-a-results-page",
        "torrentbytes-blank-row",
        "torrentbytes-links",
    ],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Prowlarr's spacing between requests to the site.
pub const SPACING: Duration = Duration::from_secs(2);

/// Redirects a request may take (Prowlarr's: the fifth ends it).
const MAX_REDIRECTS: u32 = 4;

/// The site's categories: its id, the standard category, its name (Prowlarr's mapping, in its
/// order: a parent asked sends its children's ids in this order).
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("23", 5070, "Anime"),
    ("52", 4030, "Apple/All"),
    ("22", 4000, "Apps/misc"),
    ("1", 4000, "Apps/PC"),
    ("28", 5020, "Foreign Titles"),
    ("50", 1000, "Games/Consoles"),
    ("42", 4050, "Games/Pack"),
    ("4", 4050, "Games/PC"),
    ("51", 4000, "Linux/All"),
    ("31", 8010, "Misc"),
    ("20", 2070, "Movies/DVD-R"),
    ("12", 2050, "Movies/Full Blu-ray"),
    ("5", 2040, "Movies/HD"),
    ("40", 2000, "Movies/Pack"),
    ("19", 2030, "Movies/SD"),
    ("49", 2045, "Movies/UHD"),
    ("25", 3000, "Music/DVDR"),
    ("48", 3040, "Music/Flac"),
    ("6", 3010, "Music/MP3"),
    ("43", 3000, "Music/Pack"),
    ("34", 3020, "Music/Videos"),
    ("45", 2050, "NonScene/BRrip"),
    ("46", 2040, "NonScene/x264"),
    ("44", 2030, "NonScene/Xvid"),
    ("37", 5040, "TV/BRrip"),
    ("38", 5040, "TV/HD"),
    ("41", 5000, "TV/Pack"),
    ("33", 5030, "TV/SD"),
    ("32", 5045, "TV/UHD"),
    ("39", 6040, "XXX/HD"),
    ("24", 6060, "XXX/IMGSET"),
    ("21", 6050, "XXX/Pack"),
    ("9", 6030, "XXX/SD"),
    ("29", 6000, "XXX/Web"),
];

/// What every logged-in page holds (the menu's profile link).
const LOGGED_IN: &[u8] = b"my.php";
/// What the results table's header row is marked by.
const RESULTS: &[u8] = b"colhead";
/// What a search says of a page that is not its answer right after a login.
const NOT_RESULTS: &str = "TorrentBytes answered the search right after logging in with a page that is neither logged in nor a list of torrents";
/// What the login says when the page names no reason.
const UNKNOWN: &str = "Unknown error message, please report.";

#[derive(Debug)]
pub struct TorrentBytes {
    pub(crate) base: String,
    username: String,
    password: String,
    pub(crate) caps: Caps,
}

impl TorrentBytes {
    /// Both credentials required (Prowlarr's validator, `UserPassTorrentBaseSettings`: checked
    /// by the [`Spec`]).
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> TorrentBytes {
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
            ..Caps::default()
        };
        TorrentBytes { base, username: get("username").to_string(), password: get("password").to_string(), caps }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        let mut s = vec![self.username.as_str(), self.password.as_str()];
        s.retain(|x| !x.trim().is_empty());
        s
    }

    /// The search's address; none when the site is not asked (a mode the caps lack, a category
    /// it does not have).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        // A mode the site lacks (books) is no search (observed `book-*`: no request).
        if !self.caps.mode(q.kind).available() || self.caps.answers_empty(q) {
            return None;
        }
        let imdb = match q.kind {
            SearchType::Tv | SearchType::Movie => term::imdb(q),
            _ => None,
        };
        let (search, sc) = match imdb {
            Some(id) => (id, "2"),
            None => {
                let words = term::sanitized(q.q.as_deref().unwrap_or(""));
                let term = match q.kind {
                    SearchType::Tv => {
                        format!("{} {}", words.trim(), crate::avistaz::episode_term(q, false)).trim().to_string()
                    }
                    _ => words.trim().to_string(),
                };
                (term, "1")
            }
        };
        let mut query = String::new();
        push_pair(&mut query, "incldead", "1");
        push_pair(&mut query, "search", &search);
        push_pair(&mut query, "sc", sc);
        for c in self.caps.map.tracker_categories(&q.categories) {
            push_pair(&mut query, &format!("c{c}"), "1");
        }
        Some(format!("{}/browse.php?{query}", self.base.trim_end_matches('/')))
    }

    /// The login's form, its values in ISO-8859-1 (Prowlarr's encoding for the site).
    fn login_request(&self) -> Request {
        let latin1 = dredgr_engine::encoding::lookup("iso-8859-1").expect("ISO-8859-1 is known");
        let mut body = String::new();
        for (k, v) in [
            ("username", self.username.as_str()),
            ("password", self.password.as_str()),
            ("returnto", "/"),
            ("login", "Log in!"),
        ] {
            if !body.is_empty() {
                body.push('&');
            }
            body.push_str(k);
            body.push('=');
            latin1.push_url_encoded(v, &mut body);
        }
        let headers = vec![
            ("Content-Type".into(), "application/x-www-form-urlencoded".into()),
            ("Referer".into(), format!("{}takelogin.php", self.base)),
        ];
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
    Login,
    LoginWait,
    Search,
    SearchWait,
    Finished,
}

/// A TorrentBytes search in progress.
pub struct SearchRun<'a> {
    t: &'a TorrentBytes,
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
            State::LoginWait | State::SearchWait => panic!("TorrentBytes: stepped while an answer is owed"),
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
            let why = format!("TorrentBytes redirected more than {MAX_REDIRECTS} times");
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
            _ => panic!("TorrentBytes: an answer nobody asked for"),
        }
    }

    /// The form's answer, its redirects followed: logged in when it holds `my.php`.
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
        self.fail_login(SearchError::Login(LoginError::Rejected(error_text(&decode(&resp.body)))));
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
            // The session ended: log in and ask once more (observed `login`, `renewed`).
            _ if !has(&resp.body, LOGGED_IN) && !self.logged_in => {
                self.state = State::LoginDue;
                return;
            }
            // Right after a login, a page neither logged in nor holding the results fails
            // (EXPLAINED `torrentbytes-not-a-results-page`; Prowlarr: no releases); the results
            // without the menu are read (observed `rows-no-marker`).
            _ if !has(&resp.body, LOGGED_IN) && !has(&resp.body, RESULTS) => {
                Err(SearchError::Response(NOT_RESULTS.into()))
            }
            _ => read(self.t, &decode(&resp.body), &self.clock, &self.categories),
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
        assert_eq!(self.state, State::LoginDue, "TorrentBytes: adopt_session without a login due");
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

/// A page's text: ISO-8859-1, every byte its character (Prowlarr's encoding for the site, the
/// header's charset ignored).
fn decode(body: &[u8]) -> Cow<'_, str> {
    if body.is_ascii() {
        return String::from_utf8_lossy(body);
    }
    Cow::Owned(body.iter().map(|&b| char::from(b)).collect())
}

/// The login page's reason: the first `td.embedded`'s text, trimmed, or Prowlarr's words for
/// none.
fn error_text(page: &str) -> String {
    let doc = Document::parse(page);
    selectors()
        .error
        .select_first(&doc, DOCUMENT)
        .map_or_else(|| UNKNOWN.to_string(), |e| net_trim(&doc.text(e)).to_string())
}

/// .NET's `string.Trim()`: white space as .NET has it, both ends.
fn net_trim(s: &str) -> &str {
    s.trim_matches(char::is_whitespace)
}

struct Selectors {
    error: Selector,
    rows: Selector,
    title: Selector,
    category: Selector,
    download: Selector,
    date: Selector,
    size: Selector,
    seeders: Selector,
    leechers: Selector,
    files: Selector,
    grabs: Selector,
    free: Selector,
}

fn selectors() -> &'static Selectors {
    static S: std::sync::OnceLock<Selectors> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let s = |t: &str| Selector::new(t).expect("TorrentBytes' selectors compile");
        Selectors {
            error: s("td.embedded"),
            rows: s("table > tbody:has(tr > td.colhead) > tr:not(:has(td.colhead))"),
            title: s("td:nth-of-type(2) a:nth-of-type(2)"),
            category: s("td:nth-of-type(1) a"),
            download: s("td:nth-of-type(2) a"),
            date: s("td:nth-of-type(5)"),
            size: s("td:nth-of-type(7)"),
            seeders: s("td:nth-of-type(9)"),
            leechers: s("td:nth-of-type(10)"),
            files: s("td:nth-child(3)"),
            grabs: s("td:nth-child(8)"),
            // `color`'s value in any case, as HTML has it (observed `fl-color-upper`).
            free: s("font[color=\"green\" i]:contains(\"F\"):contains(\"L\")"),
        }
    })
}

/// A row's date, `yyyy-MM-ddHH:mm:ss` (the cell's text, its date and time run together).
fn date_format() -> &'static DateFormat {
    static F: std::sync::OnceLock<DateFormat> = std::sync::OnceLock::new();
    F.get_or_init(|| DateFormat::new("yyyy-MM-ddHH:mm:ss").expect("TorrentBytes' date format compiles"))
}

/// The page's releases, in the site's order.
fn read(t: &TorrentBytes, text: &str, clock: &Clock<'_>, requested: &[u32]) -> Result<Outcome, SearchError> {
    let doc = Document::parse(text);
    let rows = selectors().rows.select_all(&doc, DOCUMENT);
    let mut releases = Releases::default();
    releases.reserve(rows.len(), 256);
    let mut tally = Rows::default();
    let mut guids_seen = std::collections::HashSet::new();
    for &row in &rows {
        if let Some(Some((release, peers))) = tally.count(torrent(t, &doc, row, clock, requested))?
            && guids_seen.insert(release.guid.clone())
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

fn torrent(
    t: &TorrentBytes,
    doc: &Document,
    row: NodeId,
    clock: &Clock<'_>,
    requested: &[u32],
) -> Result<Option<(Release, Option<u64>)>, SearchError> {
    let sel = selectors();
    let missing = |what: &str| SearchError::Row(format!("a row without its {what}"));
    let text = |s: &Selector, what: &str| s.select_first(doc, row).map(|c| doc.text(c)).ok_or_else(|| missing(what));
    let link = sel.title.select_first(doc, row).ok_or_else(|| missing("details link"))?;
    // A link without an address is the site's address (Prowlarr's: the address and nothing).
    let href = doc.attr(link, "href").unwrap_or("");
    // The whole name in `title` when the site shortens it; otherwise the link's first child's
    // text (Prowlarr fails the page on a link without one).
    let title = match doc.attr(link, "title").filter(|t| !t.trim().is_empty()) {
        Some(t) => t.to_string(),
        None => {
            let first = doc.children(link).next().ok_or_else(|| missing("title"))?;
            net_trim(&doc.text(first)).to_string()
        }
    };
    // A row without a title is no release, the rows after it read (EXPLAINED
    // `torrentbytes-blank-row`; Prowlarr stops reading the page there).
    if title.trim().is_empty() {
        return Ok(None);
    }
    let file = sel
        .download
        .select_first(doc, row)
        .and_then(|a| doc.attr(a, "href"))
        .ok_or_else(|| missing("download link"))?;
    let date = text(&sel.date, "date")?;
    let date = net_trim(&date);
    let published = date_format()
        .parse(date, clock)
        .map_err(|_| SearchError::Row(format!("a date that cannot be read: {date:?}")))?;
    let size = dredgr_engine::release::parse_size(net_trim(&text(&sel.size, "size")?))
        .map_err(|e| SearchError::Row(e.to_string()))?;
    let seeders = count(net_trim(&text(&sel.seeders, "seeders")?))?;
    let leechers = count(net_trim(&text(&sel.leechers, "leechers")?))?;
    let files = count(&text(&sel.files, "files")?)?;
    let grabs = text(&sel.grabs, "snatches")?;
    let grabs = if grabs == "----" { None } else { Some(count(&grabs)?) };
    // The category from the link's `cat` (EXPLAINED `torrentbytes-links`: Prowlarr cuts the
    // link's first 15 characters, `browse.php?cat=`, and reads the rest as the id).
    // A category link without an address or `cat` is a row that cannot be read (Prowlarr fails
    // the page: observed `cat-no-href`, `cat-short`); no link is no category (`cat-none`).
    let category = match sel.category.select_first(doc, row) {
        Some(a) => doc.attr(a, "href").and_then(|h| query_value(h, "cat")).ok_or_else(|| missing("category"))?,
        None => "",
    };
    let categories = categories(category);
    if !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    // Links read against the site's address, as a browser on the page reads them (EXPLAINED
    // `torrentbytes-links`; Prowlarr puts the address before whatever the link is).
    let details = dredgr_engine::release::resolve_url(&t.base, net_trim(href));
    let download = dredgr_engine::release::resolve_url(&t.base, net_trim(file));
    let down = if sel.free.select_first(doc, row).is_some() { 0.0 } else { 1.0 };
    let release = Release {
        title: title.clone(),
        guid: Some(details.clone()),
        details: Some(details),
        download: Some(download),
        description: Some(title),
        categories,
        size: Some(size),
        files: Some(files),
        grabs,
        seeders: Some(seeders),
        leechers: Some(leechers),
        published,
        download_volume_factor: Some(down),
        upload_volume_factor: Some(1.0),
        ..Release::default()
    };
    Ok(Some((release, Some(seeders + leechers))))
}

/// A site category's standard and custom categories.
fn categories(id: &str) -> Vec<u32> {
    CATEGORIES
        .iter()
        .filter(|(tracker, ..)| *tracker == id)
        .flat_map(|&(tracker, standard, _)| [standard, custom_id(tracker)])
        .collect()
}

/// The value of `name` in a link's query.
fn query_value<'h>(href: &'h str, name: &str) -> Option<&'h str> {
    let query = href.split_once('?')?.1.split('#').next().unwrap_or("");
    query.split('&').find_map(|p| p.split_once('=').filter(|(k, _)| *k == name).map(|(_, v)| v))
}

#[cfg(test)]
mod tests {
    use dredgr_engine::date::{Clock, FixedZone, Timestamp};
    use dredgr_engine::login::{LoginError, Session};
    use dredgr_engine::search::{Method, Query, Response, SearchError, SearchType};

    use super::{NOT_RESULTS, TorrentBytes, UNKNOWN, read};
    use crate::{Inner, NativeRun, run_blocking};

    const BASE: &str = "https://www.torrentbytes.net/";
    const NOW: Timestamp = Timestamp(1_795_000_000);
    const LOCAL: FixedZone = FixedZone(3600);

    fn tb(user: &str, pass: &str) -> TorrentBytes {
        let (user, pass) = (user.to_string(), pass.to_string());
        TorrentBytes::new(BASE.into(), move |n| match n {
            "username" => Box::leak(user.clone().into_boxed_str()),
            "password" => Box::leak(pass.clone().into_boxed_str()),
            _ => "",
        })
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

    /// The requests as Prowlarr's (golden `native/torrentbytes.json`, `modes-*`, `cats-*`): the
    /// term cleaned and trimmed, `sc=1`; an IMDb id instead for TV and movies, `sc=2`; every site
    /// category asked, a parent's children in the mapping's order.
    #[test]
    fn requests_are_prowlarrs() {
        let t = tb("u", "p-fake");
        let at = |rest: &str| Some(format!("{BASE}browse.php?incldead=1&search={rest}"));
        let s = |kind, text: &str| t.search_url(&q(kind, text, "", "", "", vec![]));
        assert_eq!(s(SearchType::Search, ""), at("&sc=1"));
        assert_eq!(
            s(SearchType::Search, "Some Film (2020) [x] a_b c-d e,f g!h #1 $2 'q' \"r\" *s+ t/u ~v :w"),
            at("Some+Film+(2020)+%5Bx%5D+a_b+c-d+ef+gh+1+2+%27q%27+r+s%2B+t%2Fu+v+w&sc=1")
        );
        assert_eq!(
            s(SearchType::Search, "Café & co +1 a’b–c 100% 日本"),
            at("Caf%C3%A9++co+%2B1+a%27b-c+100%25+%E6%97%A5%E6%9C%AC&sc=1")
        );
        assert_eq!(s(SearchType::Search, "  lead  and   trail  "), at("lead++and+++trail&sc=1"));
        assert_eq!(s(SearchType::Search, " -._ "), at("-._&sc=1"));
        assert_eq!(t.search_url(&q(SearchType::Tv, "Some Show", "1", "2", "", vec![])), at("Some+Show+S01E02&sc=1"));
        assert_eq!(t.search_url(&q(SearchType::Tv, "Some Show", "", "2", "", vec![])), at("Some+Show&sc=1"));
        assert_eq!(
            t.search_url(&q(SearchType::Tv, "Some Show", "2026", "11/28", "", vec![])),
            at("Some+Show+2026.11.28&sc=1")
        );
        assert_eq!(t.search_url(&q(SearchType::Tv, "Some Show", "1", "2", "tt0111161", vec![])), at("tt0111161&sc=2"));
        assert_eq!(t.search_url(&q(SearchType::Movie, "Some Film", "", "", "1234", vec![])), at("tt0001234&sc=2"));
        assert_eq!(
            t.search_url(&q(SearchType::Search, "", "", "", "", vec![2000])),
            at("&sc=1&c20=1&c12=1&c5=1&c40=1&c19=1&c49=1&c45=1&c46=1&c44=1")
        );
        assert_eq!(
            t.search_url(&q(SearchType::Search, "", "", "", "", vec![100_049, 100_005])),
            at("&sc=1&c5=1&c49=1")
        );
        assert_eq!(t.search_url(&q(SearchType::Search, "", "", "", "", vec![1000])), at("&sc=1&c50=1"));
        assert_eq!(t.search_url(&q(SearchType::Search, "", "", "", "", vec![1040])), None);
        assert_eq!(t.search_url(&q(SearchType::Book, "Some Book", "", "", "", vec![])), None);
    }

    fn row(cat: &str, name: &str, files: &str, date: &str, [size, grabs, seeders, leechers]: [&str; 4]) -> String {
        format!(
            "<tr><td>{cat}</td><td>{name}</td><td>{files}</td><td>0</td><td><nobr>{date}</nobr></td><td>5<br>days</td><td>{size}</td><td>{grabs}</td><td>{seeders}</td><td>{leechers}</td><td>up</td></tr>"
        )
    }

    fn name(id: u32, shown: &str, title: &str, extra: &str) -> String {
        let t = if title.is_empty() { String::new() } else { format!(" title=\"{title}\"") };
        format!(
            "<a href=\"download.php?id={id}\"><img alt=\"DL\"></a> <a href=\"details.php?id={id}&amp;hit=1\"{t}><b>{shown}</b></a>{extra}"
        )
    }

    const CAT: &str = "<a href=\"browse.php?cat=5\"><img alt=\"c\"></a>";
    const DATE: &str = "2026-11-21<br>18:45:00";

    fn page(rows: &str) -> String {
        format!(
            "<a href=\"my.php\">Profile</a><table><tbody><tr><td class=\"colhead\">Type</td><td class=\"colhead\">Name</td></tr>{rows}</tbody></table>"
        )
    }

    /// The rows as Prowlarr reads them (golden `rows`, `title-*`, `fl-*`, `grabs-*`, `date-*`): the
    /// `title` when set, else the link's first child; links read against the site's address; a
    /// green `F`..`L` free; `----` snatches none; a row without a title passed over, the rows after
    /// it read; a torrent listed twice once; rows Prowlarr fails on left out.
    #[test]
    fn rows_are_read_as_observed() {
        let clock = Clock { now: NOW, zone: &LOCAL };
        let rows = [
            row(CAT, &name(1, "Some Film...", "Some Film 2020 1080p", " <font color=\"green\"><b>[FL]</b></font>"), "<a href=\"f\">1,024</a>", DATE, ["8.74<br>GB", "40<br>times", "<b>12</b>", "3"]),
            row(CAT, &name(2, "   ", "", ""), "1", DATE, ["1 GB", "1", "1", "1"]),
            row("<a href=\"browse.php?incldead=1&amp;cat=38\">c</a>", &name(3, "Rest <i>x</i>", "", " <font color=\"green\">FLAC</font>"), "1", DATE, ["1 GB", "----", "1", "1"]),
            row(CAT, &name(1, "Some Film...", "Some Film 2020 1080p", " <font color=\"GREEN\">[FL]</font>"), "1", DATE, ["1 GB", "1", "1", "1"]),
            row(CAT, &name(4, "Bad Date", "", ""), "1", "2026-02-30<br>10:00:00", ["1 GB", "1", "1", "1"]),
            row(CAT, "<a href=\"download.php?id=5\">DL</a>", "1", DATE, ["1 GB", "1", "1", "1"]),
            row("<a href=\"browse.php\">c</a>", &name(8, "No Cat", "", ""), "1", DATE, ["1 GB", "1", "1", "1"]),
            row("<a href=\"browse.php?cat=999\">c</a>", &name(6, "Unknown", "", ""), "1", DATE, ["1 GB", "1", "1", "1"]),
            row("<a href=\"/browse.php?cat=48\">c</a>", "<a href=\"/download.php?id=7\">DL</a> <a href=\"https://www.torrentbytes.net/details.php?id=7\">Seven</a>", "1", DATE, ["1 GB", "1", "1", "1"]),
        ]
        .concat();
        let out = read(&tb("u", "p"), &page(&rows), &clock, &[]).expect("read");
        let r: Vec<_> = out.releases.iter().map(|x| x.to_owned()).collect();
        assert_eq!(r.iter().map(|x| x.title.as_str()).collect::<Vec<_>>(), ["Some Film 2020 1080p", "Rest x", "Seven"]);
        assert_eq!(
            (r[0].published, r[0].categories.clone(), r[0].size, r[0].files),
            (Timestamp(1_795_283_100), vec![2040, 100_005], Some(9_384_503_541), Some(1024))
        );
        assert_eq!(
            (r[0].details.as_deref(), r[0].download.as_deref(), r[0].description.as_deref()),
            (
                Some("https://www.torrentbytes.net/details.php?id=1&hit=1"),
                Some("https://www.torrentbytes.net/download.php?id=1"),
                Some("Some Film 2020 1080p")
            )
        );
        assert_eq!(
            (r[0].grabs, r[0].seeders, r[0].leechers, r[0].download_volume_factor, r[0].upload_volume_factor),
            (Some(40), Some(12), Some(3), Some(0.0), Some(1.0))
        );
        assert_eq!(
            (r[1].categories.clone(), r[1].grabs, r[1].download_volume_factor),
            (vec![5040, 100_038], None, Some(0.0))
        );
        assert_eq!(
            (r[2].categories.clone(), r[2].details.as_deref(), r[2].download.as_deref()),
            (
                vec![3040, 100_048],
                Some("https://www.torrentbytes.net/details.php?id=7"),
                Some("https://www.torrentbytes.net/download.php?id=7")
            )
        );
        assert_eq!(out.unread.as_ref().map(|u| u.rows), Some(3));
        let tv = read(&tb("u", "p"), &page(&rows), &clock, &[5000]).expect("read");
        assert_eq!(tv.releases.iter().map(|x| x.to_owned().title).collect::<Vec<_>>(), ["Rest x"]);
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
        t: &TorrentBytes,
        session: &mut Session,
        answers: Vec<Response>,
    ) -> (Vec<Sent>, Result<usize, SearchError>) {
        let mut sent = Vec::new();
        let mut left = answers.into_iter();
        let query = Query { kind: SearchType::Search, q: Some("x".into()), ..Query::default() };
        let out = run_blocking(
            NativeRun(Inner::TorrentBytes(t.search(session, &query, Clock { now: NOW, zone: &LOCAL }))),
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
        search_as(&tb("u", "p-fake"), session, answers)
    }

    /// The login (golden `login`, `login-*`, `creds-*`): the form in ISO-8859-1, its redirects
    /// followed, logged in on `my.php`; a search page without it logs in once more (`renewed`);
    /// the error is `td.embedded`'s text, blank as it is.
    #[test]
    fn logins_post_the_form() {
        let rows = page(&row(CAT, &name(1, "A", "", ""), "1", DATE, ["1 GB", "1", "1", "1"]));
        let mut s = Session::new();
        let (sent, out) =
            search(&mut s, vec![moved("/", "tb=s-1"), html(200, "<a href=\"my.php\">x</a>"), html(200, &rows)]);
        assert_eq!(
            sent[0],
            (
                Method::Post,
                "takelogin.php".into(),
                String::new(),
                "username=u&password=p-fake&returnto=%2F&login=Log+in!".into()
            )
        );
        assert_eq!(
            (sent[1].1.as_str(), sent[1].2.as_str(), sent[2].1.as_str(), sent[2].2.as_str(), out),
            ("", "tb=s-1", "browse.php", "tb=s-1", Ok(1))
        );
        let (sent, out) = search(
            &mut s,
            vec![html(200, "<form>login</form>"), moved("/", "tb=s-2"), html(200, "my.php"), html(200, &rows)],
        );
        assert_eq!(
            (sent.len(), sent[0].2.as_str(), sent[1].2.as_str(), sent[3].2.as_str(), out),
            (4, "tb=s-1", "", "tb=s-2", Ok(1))
        );
        let escaped = |u: &str, p: &str| {
            search_as(&tb(u, p), &mut Session::new(), vec![html(200, "my.php"), html(200, &rows)]).0[0].3.clone()
        };
        assert_eq!(
            escaped(" a&b=c d+e ", "p%w&x=y ü é"),
            "username=+a%26b%3Dc+d%2Be+&password=p%25w%26x%3Dy+%FC+%E9&returnto=%2F&login=Log+in!"
        );
        assert_eq!(
            escaped("Łukasz–日本", "p€w😀"),
            "username=Lukasz-%3F%3F&password=p%3Fw%3F%3F&returnto=%2F&login=Log+in!"
        );
        let refused = |answer: Response| search(&mut Session::new(), vec![answer]).1;
        let rejected = |why: &str| Err(SearchError::Login(LoginError::Rejected(why.into())));
        assert_eq!(
            refused(html(
                200,
                "<table><tr><td class=\"embedded\"><h2>Login failed!</h2>\n<p>Wrong</p></td><td class=\"embedded\">Second</td></tr></table>"
            )),
            rejected("Login failed!\nWrong")
        );
        assert_eq!(refused(html(200, "<table><tr><td class=\"embedded\">   </td></tr></table>")), rejected(""));
        assert_eq!(
            refused(Response {
                status: 200,
                headers: Vec::new(),
                body: b"<table><tr><td class=\"embedded\">erron\xe9</td></tr></table>".to_vec()
            }),
            rejected("erroné")
        );
        assert_eq!(refused(html(200, "<!-- my --><p>Down</p>")), rejected(UNKNOWN));
        assert_eq!(refused(html(500, "my.php")), Err(SearchError::Login(LoginError::Status(500))));
    }

    /// A page without `my.php` or the results right after a login fails (EXPLAINED
    /// `torrentbytes-not-a-results-page`); the results without it are read (`rows-no-marker`), a
    /// logged-in page without results is none (`no-table`); a 5xx fails without a login.
    #[test]
    fn pages_that_are_not_answers_fail() {
        let held = || Session::from_cookies(vec![("tb".into(), "s-1".into())]);
        let login = |last: Response| vec![html(403, "Forbidden"), html(200, "my.php"), last];
        assert_eq!(
            search(&mut held(), login(html(403, "Forbidden"))).1,
            Err(SearchError::Response(NOT_RESULTS.into()))
        );
        let bare = page(&row(CAT, &name(1, "A", "", ""), "1", DATE, ["1 GB", "1", "1", "1"])).replace("my.php", "");
        assert_eq!(search(&mut held(), login(html(200, &bare))).1, Ok(1));
        assert_eq!(search(&mut held(), vec![html(200, "<a href=\"my.php\">x</a> Nothing found")]).1, Ok(0));
        assert_eq!(
            search(&mut held(), vec![html(503, "Down")]),
            (vec![(Method::Get, "browse.php".into(), "tb=s-1".into(), String::new())], Err(SearchError::Status(503)))
        );
    }
}
