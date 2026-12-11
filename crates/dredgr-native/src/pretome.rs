//! PreToMe, a ratioless 0day and general tracker, whose protocol Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/PreToMe.cs` speaks (read as data, the custom-code rule); no
//! page of the site could be read without an account. Checked against Prowlarr in the mock:
//! goldens `native/pretome.json` and `pretome-clock.json` (`cargo xt compare native pretome`),
//! replayed by `compare_native::replay`.
//!
//! - Login: `GET <base>login.php` for its cookies, then `POST <base>takelogin.php` with
//!   `username`, `password`, `login_pin`, `returnto` and `login` (ISO-8859-1), redirects followed;
//!   the session is the cookies, taken when the page holds `logout.php`; otherwise the red text
//!   of `table.body_table` is the error.
//! - Search: `GET <base>browse.php?st=1&search=<term>` (an IMDb id: `search=<tt..>&sd=1`), a
//!   `cat[]=<n>` for every site category asked, and with fewer than 7 tags `tags=<a,b>&tf=any`
//!   (none: `tags=&tf=all`). One page, no paging. A redirect or a page without `logout.php` is a
//!   session ended: log in, ask once more.
//! - Answer ([`read`]): ISO-8859-1 pages; the rows `table > tbody > tr.browse`, cells by
//!   position; the title the details link's `title`, the date an age (`3 hours<br>ago`); every
//!   release free (ratioless), ratio 0.75 and 60 h.
//! - Differences: see `SPEC.declared` and `verify/EXPLAINED.toml` (`pretome-*`).

use std::borrow::Cow;
use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::css::Selector;
use dredgr_engine::date::Clock;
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
    Setting { name: "pin", label: "Pin", kind: SettingKind::Password, help: "Site Pin", required: true, default: "" },
];

pub const SPEC: Spec = Spec {
    id: "pretome",
    name: "PreToMe",
    implementation: "PreToMe",
    description: "PreToMe is a ratioless 0Day/General tracker.",
    language: "en-US",
    links: &["https://pretome.info/"],
    legacy: &[],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-login-first",
        "native-force-save",
        "rows-left-out",
        "pretome-not-a-results-page",
        "pretome-links",
        "libble-no-login-on-failure",
    ],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Prowlarr's spacing between requests to the site (its rate limit for PreToMe).
pub const SPACING: Duration = Duration::from_secs(2);

/// Redirects the login may take (Prowlarr's: the fifth ends it).
const MAX_REDIRECTS: u32 = 4;

/// Tags asked at most: with more, none is sent (Prowlarr's limit, to spare the site).
const MAX_TAGS: usize = 6;

/// The site's categories: `cat[]=<n>` and its tag, the standard category, its name (Prowlarr's
/// mapping, in its order).
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("cat[]=22", 4000, "Applications"),
    ("cat[]=22&tags=Windows", 4010, "Applications/Windows"),
    ("cat[]=22&tags=MAC", 4030, "Applications/MAC"),
    ("cat[]=22&tags=Linux", 4000, "Applications/Linux"),
    ("cat[]=27", 7020, "Ebooks"),
    ("cat[]=4", 1000, "Games"),
    ("cat[]=4&tags=PC", 4050, "Games/PC"),
    ("cat[]=4&tags=RIP", 4050, "Games/RIP"),
    ("cat[]=4&tags=ISO", 4050, "Games/ISO"),
    ("cat[]=4&tags=XBOX360", 1050, "Games/XBOX360"),
    ("cat[]=4&tags=PS3", 1080, "Games/PS3"),
    ("cat[]=4&tags=Wii", 1030, "Games/Wii"),
    ("cat[]=4&tags=PSP", 1020, "Games/PSP"),
    ("cat[]=4&tags=GAMES-NSW", 1090, "Games/NSW"),
    ("cat[]=4&tags=NDS", 1010, "Games/NDS"),
    ("cat[]=4&tags=Xbox", 1040, "Games/Xbox"),
    ("cat[]=4&tags=NSW", 1090, "Games/NSW"),
    ("cat[]=4&tags=PS2", 1090, "Games/PS2"),
    ("cat[]=31", 8000, "Miscellaneous"),
    ("cat[]=31&tags=Ebook", 7020, "Miscellaneous/Ebook"),
    ("cat[]=31&tags=RARFiX", 8000, "Miscellaneous/RARFiX"),
    ("cat[]=19", 2000, "Movies"),
    ("cat[]=19&tags=x264", 2040, "Movies/x264"),
    ("cat[]=19&tags=720p", 2040, "Movies/720p"),
    ("cat[]=19&tags=XviD", 2030, "Movies/XviD"),
    ("cat[]=19&tags=BluRay", 2040, "Movies/BluRay"),
    ("cat[]=19&tags=DVDRiP", 2030, "Movies/DVDRiP"),
    ("cat[]=19&tags=1080p", 2040, "Movies/1080p"),
    ("cat[]=19&tags=DVD", 2030, "Movies/DVD"),
    ("cat[]=19&tags=DVDR", 2030, "Movies/DVDR"),
    ("cat[]=19&tags=WMV", 2000, "Movies/WMV"),
    ("cat[]=19&tags=CAM", 2000, "Movies/CAM"),
    ("cat[]=19&tags=2160p", 2045, "Movies/2160p"),
    ("cat[]=19&tags=DolbyVision", 2000, "Movies/DolbyVision"),
    ("cat[]=19&tags=x265", 2040, "Movies/x265"),
    ("cat[]=6", 3000, "Music"),
    ("cat[]=6&tags=MP3", 3010, "Music/MP3"),
    ("cat[]=6&tags=V2", 3010, "Music/V2"),
    ("cat[]=6&tags=FLAC", 3040, "Music/FLAC"),
    ("cat[]=6&tags=320kbps", 3010, "Music/320kbps"),
    ("cat[]=52", 5060, "Sport"),
    ("cat[]=52&tags=1080p", 5060, "Sport/1080p"),
    ("cat[]=52&tags=720p", 5060, "Sport/720p"),
    ("cat[]=52&tags=2160p", 5060, "Sport/2160p"),
    ("cat[]=7", 5000, "TV"),
    ("cat[]=7&tags=x264", 5040, "TV/x264"),
    ("cat[]=7&tags=720p", 5040, "TV/720p"),
    ("cat[]=7&tags=HDTV", 5040, "TV/HDTV"),
    ("cat[]=7&tags=XviD", 5030, "TV/XviD"),
    ("cat[]=7&tags=BluRay", 5040, "TV/BluRay"),
    ("cat[]=7&tags=DVDRiP", 5030, "TV/DVDRiP"),
    ("cat[]=7&tags=DVD", 5030, "TV/DVD"),
    ("cat[]=7&tags=Documentary", 5080, "TV/Documentary"),
    ("cat[]=7&tags=PDTV", 5030, "TV/PDTV"),
    ("cat[]=7&tags=HD-DVD", 5030, "TV/HD-DVD"),
    ("cat[]=7&tags=1080p", 5040, "TV/1080p"),
    ("cat[]=7&tags=2160p", 5045, "TV/2160p"),
    ("cat[]=7&tags=DolbyVision", 5045, "TV/DolbyVision"),
    ("cat[]=7&tags=x265", 5040, "TV/x265"),
    ("cat[]=51", 6000, "XXX"),
    ("cat[]=51&tags=XviD", 6030, "XXX/XviD"),
    ("cat[]=51&tags=DVDRiP", 6010, "XXX/DVDRiP"),
    ("cat[]=51&tags=1080p", 6040, "XXX/1080p"),
    ("cat[]=51&tags=2160p", 6045, "XXX/2160p"),
    ("cat[]=51&tags=720p", 6040, "XXX/720p"),
    ("cat[]=51&tags=VR180", 6070, "XXX/VR180"),
    ("cat[]=51&tags=x264", 6040, "XXX/x264"),
    ("cat[]=51&tags=x265", 6040, "XXX/x265"),
    ("cat[]=51&tags=XXX-VR180", 6070, "XXX/VR180"),
];

/// What every logged-in page holds (the menu's logout link).
const LOGGED_IN: &[u8] = b"logout.php";
/// What a search says of a page that is not its answer right after a login.
const NOT_RESULTS: &str =
    "PreToMe answered the search right after logging in with a page that is neither logged in nor a list of torrents";
/// What the login says without a reason on the page (Prowlarr's words).
const UNKNOWN: &str = "Unknown error message, please report.";

#[derive(Debug)]
pub struct PreToMe {
    pub(crate) base: String,
    username: String,
    password: String,
    pin: String,
    pub(crate) caps: Caps,
}

impl PreToMe {
    /// The three settings required (Prowlarr's validator: checked by the [`Spec`]).
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> PreToMe {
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
            book: Mode { params: vec!["q"] },
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        PreToMe {
            base,
            username: get("username").to_string(),
            password: get("password").to_string(),
            pin: get("pin").to_string(),
            caps,
        }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        let mut s = vec![self.username.as_str(), self.password.as_str(), self.pin.as_str()];
        s.retain(|x| !x.trim().is_empty());
        s
    }

    /// The search's address; none when the site is not asked (a category it does not have).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if !self.caps.mode(q.kind).available() || self.caps.answers_empty(q) {
            return None;
        }
        let imdb = match q.kind {
            SearchType::Tv | SearchType::Movie => term::imdb(q),
            _ => None,
        };
        let mut query = String::new();
        push_pair(&mut query, "st", "1");
        match imdb {
            Some(id) => {
                push_pair(&mut query, "search", &id);
                push_pair(&mut query, "sd", "1");
            }
            None => {
                let words = term::sanitized(q.q.as_deref().unwrap_or(""));
                let term = match q.kind {
                    SearchType::Tv => {
                        format!("{} {}", words.trim(), crate::avistaz::episode_term(q, false)).trim().to_string()
                    }
                    _ => words.trim().to_string(),
                };
                push_pair(&mut query, "search", &term);
            }
        }
        // Each mapping asked is `cat[]=<n>` and maybe `&tags=<tag>`: the site categories once
        // each in the mapping's order, the tags likewise.
        let asked = self.caps.map.tracker_categories(&q.categories);
        let (mut cats, mut tags): (Vec<&str>, Vec<&str>) = (Vec::new(), Vec::new());
        for tracker in &asked {
            let mut parts = tracker.split('&').map(|p| p.split_once('=').map_or("", |(_, v)| v));
            if let Some(cat) = parts.next()
                && !cats.contains(&cat)
            {
                cats.push(cat);
            }
            if let Some(tag) = parts.next()
                && !tags.contains(&tag)
            {
                tags.push(tag);
            }
        }
        for cat in cats {
            push_pair(&mut query, "cat[]", cat);
        }
        if tags.len() <= MAX_TAGS {
            push_pair(&mut query, "tags", &tags.join(","));
            push_pair(&mut query, "tf", if tags.is_empty() { "all" } else { "any" });
        }
        Some(format!("{}browse.php?{query}", self.base))
    }

    /// The login page, asked for its cookies.
    fn login_page(&self) -> Request {
        Request { method: Method::Get, url: format!("{}login.php", self.base), headers: Vec::new(), body: None }
    }

    /// The login's form, its values in ISO-8859-1 (Prowlarr's encoding for the site), with the
    /// login page's cookies.
    fn login_request(&self, session: &Session) -> Request {
        let latin1 = dredgr_engine::encoding::lookup("iso-8859-1").expect("ISO-8859-1 is known");
        let mut body = String::new();
        for (k, v) in [
            ("username", self.username.as_str()),
            ("password", self.password.as_str()),
            ("login_pin", self.pin.as_str()),
            ("returnto", "%2F"),
            ("login", "Login"),
        ] {
            if !body.is_empty() {
                body.push('&');
            }
            body.push_str(k);
            body.push('=');
            latin1.push_url_encoded(v, &mut body);
        }
        let mut headers = vec![("Content-Type".into(), "application/x-www-form-urlencoded".into())];
        if let Some(c) = session.header() {
            headers.push(("Cookie".into(), c));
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
    LoginPageWait,
    Post,
    Follow,
    LoginWait,
    Search,
    SearchWait,
    Finished,
}

/// A PreToMe search in progress.
pub struct SearchRun<'a> {
    t: &'a PreToMe,
    session: &'a mut Session,
    url: Option<String>,
    state: State,
    /// Where the login's redirect leads.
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
        match self.state {
            State::LoginDue => {
                self.state = State::LoginPageWait;
                // Prowlarr drops the old session's cookies before the login page.
                self.session.clear();
                self.hops = 0;
                Step::Request(self.t.login_page())
            }
            State::Post => {
                self.state = State::LoginWait;
                Step::Request(self.t.login_request(self.session))
            }
            State::Follow => {
                self.state = State::LoginWait;
                Step::Request(session_get(&self.t.base, &self.at, self.session))
            }
            State::Search => {
                self.state = State::SearchWait;
                let mut req =
                    session_get(&self.t.base, self.url.as_deref().expect("a search with an address"), self.session);
                req.headers.push(("Accept".into(), "text/html".into()));
                Step::Request(req)
            }
            State::Finished => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::LoginPageWait | State::LoginWait | State::SearchWait => {
                panic!("PreToMe: stepped while an answer is owed")
            }
        }
    }

    pub fn feed(&mut self, resp: Response) {
        match self.state {
            State::LoginPageWait => {
                // Only its cookies are wanted; what it says is not read.
                self.session.absorb(&resp.headers);
                self.state = State::Post;
            }
            State::LoginWait => self.read_login(resp),
            State::SearchWait => self.read_search(resp),
            _ => panic!("PreToMe: an answer nobody asked for"),
        }
    }

    /// The form's answer, its redirects followed: logged in when it holds `logout.php`.
    fn read_login(&mut self, resp: Response) {
        self.session.absorb(&resp.headers);
        if (300..400).contains(&resp.status) {
            let from =
                if self.at.is_empty() { format!("{}takelogin.php", self.t.base) } else { std::mem::take(&mut self.at) };
            let Some(to) = location(&from, &resp) else {
                return self.fail_login(SearchError::Login(LoginError::Status(resp.status)));
            };
            if self.hops >= MAX_REDIRECTS {
                return self.fail_login(SearchError::Login(LoginError::Redirects(format!(
                    "PreToMe redirected more than {MAX_REDIRECTS} times"
                ))));
            }
            self.hops += 1;
            self.at = to;
            self.state = State::Follow;
            return;
        }
        self.at.clear();
        if !(200..300).contains(&resp.status) {
            return self.fail_login(SearchError::Login(LoginError::Status(resp.status)));
        }
        if has(&resp.body, LOGGED_IN) {
            self.logged_in = true;
            self.state = State::Search;
            return;
        }
        self.fail_login(SearchError::Login(LoginError::Rejected(error_text(&decode(&resp.body)))));
    }

    fn read_search(&mut self, resp: Response) {
        let ended = (300..400).contains(&resp.status) || !has(&resp.body, LOGGED_IN);
        let read = match resp.status {
            s @ (429 | 500..=599) => Err(SearchError::Status(s)),
            // A redirect (the login page's) or a page without the menu: the session ended, log
            // in and ask once more.
            _ if ended && !self.logged_in => {
                self.state = State::LoginDue;
                return;
            }
            // Right after a login, a redirect or a page neither logged in nor holding the
            // results fails (EXPLAINED `pretome-not-a-results-page`; Prowlarr: no releases).
            s if (300..400).contains(&s) => Err(SearchError::Response(NOT_RESULTS.into())),
            _ => {
                let text = decode(&resp.body);
                let doc = Document::parse(&text);
                if ended && selectors().rows.select_first(&doc, DOCUMENT).is_none() {
                    Err(SearchError::Response(NOT_RESULTS.into()))
                } else {
                    read(self.t, &doc, &self.clock, &self.categories)
                }
            }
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
        matches!(self.state, State::LoginDue | State::LoginPageWait | State::Post | State::Follow | State::LoginWait)
    }

    pub fn adopt_session(&mut self, session: Session) {
        assert_eq!(self.state, State::LoginDue, "PreToMe: adopt_session without a login due");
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

/// A page's text: ISO-8859-1, every byte its character (Prowlarr's encoding for the site, the
/// header's charset ignored).
fn decode(body: &[u8]) -> Cow<'_, str> {
    if body.is_ascii() {
        return String::from_utf8_lossy(body);
    }
    Cow::Owned(body.iter().map(|&b| char::from(b)).collect())
}

/// The login page's reason: the red text of `table.body_table`, trimmed, or Prowlarr's words for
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
    details: Selector,
    download: Selector,
    category: Selector,
    files: Selector,
    date: Selector,
    size: Selector,
    grabs: Selector,
    seeders: Selector,
    leechers: Selector,
}

fn selectors() -> &'static Selectors {
    static S: std::sync::OnceLock<Selectors> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let s = |t: &str| Selector::new(t).expect("PreToMe's selectors compile");
        Selectors {
            error: s("table.body_table font[color~=\"red\"]"),
            rows: s("table > tbody > tr.browse"),
            details: s("a[href^=\"details.php?id=\"]"),
            download: s("a[href^=\"download.php\"]"),
            category: s("td:nth-of-type(1) a[href^=\"browse.php\"]"),
            files: s("td:nth-of-type(4)"),
            date: s("td:nth-of-type(6)"),
            size: s("td:nth-of-type(8)"),
            grabs: s("td:nth-of-type(9)"),
            seeders: s("td:nth-of-type(10)"),
            leechers: s("td:nth-of-type(11)"),
        }
    })
}

/// The page's releases, in the site's order.
fn read(t: &PreToMe, doc: &Document, clock: &Clock<'_>, requested: &[u32]) -> Result<Outcome, SearchError> {
    let rows = selectors().rows.select_all(doc, DOCUMENT);
    let mut releases = Releases::default();
    releases.reserve(rows.len(), 256);
    let mut tally = Rows::default();
    let mut guids_seen = std::collections::HashSet::new();
    for &row in &rows {
        if let Some(Some((release, peers))) = tally.count(torrent(t, doc, row, clock, requested))?
            && guids_seen.insert(release.guid.clone())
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

/// An element's inside as HTML, the way Prowlarr's `InnerHtml` writes it: text with `&`, `<`,
/// `>` and no-break spaces escaped, elements with their attributes (`"`, `&`, `<`, `>` and
/// no-break spaces escaped: AngleSharp 1.8.6 and later), void elements without an end tag.
fn inner_html(doc: &Document, id: NodeId, out: &mut String) {
    const VOID: &[&str] =
        &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr"];
    for child in doc.children(id) {
        match doc.kind(child) {
            Kind::Text(text) => {
                for c in text.chars() {
                    match c {
                        '&' => out.push_str("&amp;"),
                        '<' => out.push_str("&lt;"),
                        '>' => out.push_str("&gt;"),
                        '\u{a0}' => out.push_str("&nbsp;"),
                        c => out.push(c),
                    }
                }
            }
            Kind::Comment(text) => {
                out.push_str("<!--");
                out.push_str(text);
                out.push_str("-->");
            }
            Kind::Element => {
                let name = doc.name(child);
                out.push('<');
                out.push_str(name);
                for (k, v) in doc.attrs(child) {
                    out.push(' ');
                    out.push_str(k);
                    out.push_str("=\"");
                    for c in v.chars() {
                        match c {
                            '&' => out.push_str("&amp;"),
                            '"' => out.push_str("&quot;"),
                            '<' => out.push_str("&lt;"),
                            '>' => out.push_str("&gt;"),
                            '\u{a0}' => out.push_str("&nbsp;"),
                            c => out.push(c),
                        }
                    }
                    out.push('"');
                }
                out.push('>');
                if !VOID.contains(&name) {
                    inner_html(doc, child, out);
                    out.push_str("</");
                    out.push_str(name);
                    out.push('>');
                }
            }
            _ => {}
        }
    }
}

/// The age cell as Prowlarr reads it: its inside as HTML, each `<br>`, `<br/>` and `<br />` a
/// space (`\<br[\s]{0,1}[\/]{0,1}\>`), trimmed.
fn age(doc: &Document, cell: NodeId) -> String {
    let mut html = String::new();
    inner_html(doc, cell, &mut html);
    let html = html.replace("<br>", " ");
    net_trim(&html).to_string()
}

fn torrent(
    t: &PreToMe,
    doc: &Document,
    row: NodeId,
    clock: &Clock<'_>,
    requested: &[u32],
) -> Result<Option<(Release, Option<u64>)>, SearchError> {
    let sel = selectors();
    let missing = |what: &str| SearchError::Row(format!("a row without its {what}"));
    let text = |s: &Selector, what: &str| s.select_first(doc, row).map(|c| doc.text(c)).ok_or_else(|| missing(what));
    let details = sel.details.select_first(doc, row).ok_or_else(|| missing("details link"))?;
    // The `title` as it is (observed `title-spaces`: Prowlarr keeps its spaces); none or a
    // blank one is no release (`title-none`, `title-blank`: Prowlarr drops the row).
    let title = doc.attr(details, "title").unwrap_or("").to_string();
    if net_trim(&title).is_empty() {
        return Err(missing("title"));
    }
    let href = doc.attr(details, "href").unwrap_or("");
    let file = sel
        .download
        .select_first(doc, row)
        .and_then(|a| doc.attr(a, "href"))
        .ok_or_else(|| missing("download link"))?;
    let files = count(&text(&sel.files, "files")?)?;
    let size = dredgr_engine::release::parse_size(net_trim(&text(&sel.size, "size")?))
        .map_err(|e| SearchError::Row(e.to_string()))?;
    let grabs = count(&text(&sel.grabs, "snatches")?)?;
    let seeders = count(&text(&sel.seeders, "seeders")?)?;
    let leechers = count(&text(&sel.leechers, "leechers")?)?;
    // The category link's query after its last `?`, matched against the site's in any case
    // (observed `cat-upper`, `cat-two-marks`); none, or one the mapping lacks, is no category,
    // the row not asked for (`cat-none`, `cat-absolute`, `cat-encoded`: Prowlarr the same).
    let category = sel
        .category
        .select_first(doc, row)
        .and_then(|a| doc.attr(a, "href"))
        .and_then(|h| h.rsplit_once('?'))
        .map_or("", |(_, q)| q);
    let categories = categories(category);
    if !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    let cell = sel.date.select_first(doc, row).ok_or_else(|| missing("date"))?;
    let age = age(doc, cell);
    let published = dredgr_engine::date::timeago(&age, clock)
        .map_err(|_| SearchError::Row(format!("an age that cannot be read: {age:?}")))?;
    // Links read against the site's address, as a browser on the page reads them (EXPLAINED
    // `pretome-links`; Prowlarr puts the site's address before them as they are).
    let details = dredgr_engine::release::resolve_url(&t.base, net_trim(href));
    let download = dredgr_engine::release::resolve_url(&t.base, net_trim(file));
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
        // Ratioless: nothing downloaded counts.
        download_volume_factor: Some(0.0),
        upload_volume_factor: Some(1.0),
        minimum_ratio: Some(0.75),
        minimum_seed_time: Some(216_000),
        ..Release::default()
    };
    Ok(Some((release, Some(seeders + leechers))))
}

/// A site category's standard and custom categories, its query matched in any case.
fn categories(query: &str) -> Vec<u32> {
    CATEGORIES
        .iter()
        .filter(|(tracker, ..)| tracker.eq_ignore_ascii_case(query))
        .flat_map(|&(tracker, standard, _)| [standard, custom_id(tracker)])
        .collect()
}

#[cfg(test)]
mod tests {
    use dredgr_engine::html::Document;
    use dredgr_engine::login::Session;

    use super::{PreToMe, age};

    #[test]
    fn the_login_form_sends_the_cookies_so_far() {
        let t = PreToMe::new("https://pretome.info/".into(), |_| "x");
        let req = t.login_request(&Session::from_cookies(vec![("PHPSESSID".into(), "l-1".into())]));
        assert!(req.headers.contains(&("Cookie".to_string(), "PHPSESSID=l-1".to_string())));
        assert!(t.login_request(&Session::new()).headers.iter().all(|(k, _)| k != "Cookie"));
    }

    #[test]
    fn the_age_is_the_cells_inside_as_html() {
        let doc = Document::parse(
            "<table><tr><td><span title=\"a<b>c &amp; d\">5&nbsp;hours</span><br>ago <i>1 < 2</i> &amp;</td></tr></table>",
        );
        let cell =
            dredgr_engine::css::Selector::new("td").unwrap().select_first(&doc, doc.root_element().unwrap()).unwrap();
        assert_eq!(
            age(&doc, cell),
            "<span title=\"a&lt;b&gt;c &amp; d\">5&nbsp;hours</span> ago <i>1 &lt; 2</i> &amp;"
        );
    }
}
