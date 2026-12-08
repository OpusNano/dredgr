//! BakaBT, whose protocol Prowlarr 2.7.0.5723's `Indexers/Definitions/BakaBT.cs` speaks
//! (read as data, the custom-code rule); no page of the site could be read without an account.
//! Checked against Prowlarr in the mock: goldens `native/bakabt.json` and `bakabt-clock.json`
//! (`cargo xt compare native bakabt`), replayed by `compare_native::replay`.
//!
//! - Login: `GET login.php` for the form's `loginKey` and the page's cookies, then `POST
//!   login.php` with `loginKey` (when the page has one), `username`, `password`,
//!   `returnto=/index.php` and those cookies, redirects followed; an answer holding `loginForm`
//!   is refused with the page's `#loginError` or `.error` text.
//! - Search: `GET browse.php?only=0[&hentai=1]&incomplete=1&lossless=1&hd=1&multiaudio=1&bonus=1
//!   &reorder=1&q=<term>` with the session's cookies; the term cleaned, a trailing episode
//!   number (` 12`, ` E12`) cut. A page holding `loginForm` logs in and asks once more.
//! - Answer: `.torrents tr.torrent, .torrents tr.torrent_alt`; a row's category by its icon's
//!   `title` (a row without one keeps the one above it); one release per name of the title's
//!   `Romaji | English` part (the Romaji one only with `addRomajiTitle`), `Season 1` added with
//!   `appendSeason`; dates `dd MMM 'yy`, `Today`, `Yesterday`.
//! - Grab: the release's page with the session, then its `.download_link`.

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::css::Selector;
use dredgr_engine::date::{Clock, DateFormat, Timestamp};
use dredgr_engine::definition::Privacy;
use dredgr_engine::html::{DOCUMENT, Document, Kind, NodeId};
use dredgr_engine::login::{LoginError, Session};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Grabbed, Method, Outcome, Query, Request, Response, SearchError, Step};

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
        help: "Show freeleech torrents only",
        required: false,
        default: "false",
    },
    Setting {
        name: "addRomajiTitle",
        label: "Add Romaji Title",
        kind: SettingKind::Checkbox,
        help: "Add releases for Romaji Title",
        required: false,
        default: "false",
    },
    Setting {
        name: "appendSeason",
        label: "Append Season",
        kind: SettingKind::Checkbox,
        help: "Append Season for Sonarr Compatibility",
        required: false,
        default: "false",
    },
    Setting {
        name: "adultContent",
        label: "Adult Content",
        kind: SettingKind::Checkbox,
        help: "Allow Adult Content (Must be enabled in BakaBT settings)",
        required: false,
        default: "false",
    },
];

pub const SPEC: Spec = Spec {
    id: "bakabt",
    name: "BakaBT",
    implementation: "BakaBT",
    description: "Anime Community",
    language: "en-US",
    links: &["https://bakabt.me/"],
    legacy: &[],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-login-first",
        "native-5xx-asked-again",
        "native-force-save",
        "native-add-empty",
        "rows-left-out",
        "bakabt-out-of-range",
    ],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Least time between two requests: Prowlarr's default (BakaBT sets none of its own).
pub const SPACING: Duration = Duration::from_secs(2);

/// What the caps offer.
const PAGE: u32 = 100;

/// The site's categories: its id, the standard category and its name, in Prowlarr's order.
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("1", 5070, "Anime Series"),
    ("2", 5070, "OVA"),
    ("3", 3050, "Soundtrack"),
    ("4", 7030, "Manga"),
    ("5", 2000, "Anime Movie"),
    ("6", 5050, "Live Action"),
    ("7", 7050, "Artbook"),
    ("8", 3020, "Music Video"),
    ("9", 7020, "Light Novel"),
];

/// A row's category when its icon names none Prowlarr maps: TV/Anime.
const DEFAULT_CATEGORY: u32 = 5070;

/// The torrent's minimum seed time Prowlarr states (48 hours), with a ratio of 1.
const SEED_TIME: u64 = 172_800;

/// Redirects followed for one request, as .NET's client allows.
const MAX_REDIRECTS: u32 = 5;

#[derive(Debug)]
pub struct BakaBt {
    pub(crate) base: String,
    username: String,
    password: String,
    freeleech_only: bool,
    romaji: bool,
    append_season: bool,
    adult: bool,
    pub(crate) caps: Caps,
}

impl BakaBt {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> BakaBt {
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
        let on = |n: &str| get(n) == "true";
        BakaBt {
            base,
            username: get("username").to_string(),
            password: get("password").to_string(),
            freeleech_only: on("freeleechOnly"),
            romaji: on("addRomajiTitle"),
            append_season: on("appendSeason"),
            adult: on("adultContent"),
            caps,
        }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        let mut s = vec![self.username.as_str(), self.password.as_str()];
        s.retain(|x| !x.trim().is_empty());
        s
    }

    /// The search's address; none when the site is not asked (a parameter the caps lack).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        let words = term::sanitized(q.q.as_deref().unwrap_or(""));
        let term = cut_episode(words.trim());
        let mut url = format!("{}browse.php?only=0", self.base);
        if self.adult {
            url.push_str("&hentai=1");
        }
        url.push_str("&incomplete=1&lossless=1&hd=1&multiaudio=1&bonus=1&reorder=1");
        push_pair(&mut url, "q", term);
        Some(url)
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
            search_url: url.clone(),
            url: url.unwrap_or_default(),
            hops: 0,
            state,
            logged_in: false,
            login: Session::new(),
            login_key: None,
            result: None,
            categories: query.categories.clone(),
            clock,
        }
    }

    pub(crate) fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> GrabRun<'a> {
        GrabRun { t: self, session, url: request_url(link), hops: 0, page: true, waiting: false, result: None }
    }

    /// The login page, without the old session's cookies.
    fn login_page_request(&self) -> Request {
        Request { method: Method::Get, url: format!("{}login.php", self.base), headers: Vec::new(), body: None }
    }

    /// The login form: the page's key when it has one, the credentials as given.
    fn login_request(&self, key: Option<&str>, cookies: Option<String>) -> Request {
        let mut body = String::new();
        if let Some(k) = key {
            push_pair(&mut body, "loginKey", k);
        }
        push_pair(&mut body, "username", &self.username);
        push_pair(&mut body, "password", &self.password);
        push_pair(&mut body, "returnto", "/index.php");
        let mut headers = vec![("Content-Type".to_string(), "application/x-www-form-urlencoded".to_string())];
        headers.extend(cookies.map(|c| ("Cookie".to_string(), c)));
        Request { method: Method::Post, url: format!("{}login.php", self.base), headers, body: Some(body) }
    }

    /// A link of the page as Prowlarr makes it: the base and the `href` as written.
    fn link(&self, href: &str) -> String {
        format!("{}{href}", self.base)
    }
}

/// The term without a trailing episode number: the first match of Prowlarr's
/// `.*(?=\s(?:[Ee]\d+|\d+)$)` (.NET's: `\d` and `\s` of every script, `$` also before a last
/// line break, `.` not across one), or the term when none.
fn cut_episode(term: &str) -> &str {
    static EP: std::sync::OnceLock<dredgr_engine::regex::Regex> = std::sync::OnceLock::new();
    let ep =
        EP.get_or_init(|| dredgr_engine::regex::Regex::new(r".*(?=\s(?:[Ee]\d+|\d+)$)").expect("the pattern compiles"));
    match ep.captures(term) {
        Ok(Some(c)) => c.get(0).unwrap_or(term),
        _ => term,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    LoginDue,
    LoginPageWait,
    LoginPost,
    LoginWait,
    Search,
    SearchWait,
    Finished,
}

/// A BakaBT search in progress.
pub struct SearchRun<'a> {
    t: &'a BakaBt,
    session: &'a mut Session,
    search_url: Option<String>,
    /// The address asked now (the search, the login page or form, or a redirect of them).
    url: String,
    hops: u32,
    state: State,
    /// A login ran (or was adopted) in this search: the next refusal fails it.
    logged_in: bool,
    /// The login's cookies so far (the login page's, then the form's answers').
    login: Session,
    /// The login page's `loginKey`, when it has one.
    login_key: Option<String>,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
    clock: Clock<'a>,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::LoginDue => {
                self.state = State::LoginPageWait;
                self.login = Session::new();
                let r = self.t.login_page_request();
                self.url = r.url.clone();
                Step::Request(r)
            }
            State::LoginPost => {
                self.state = State::LoginWait;
                Step::Request(self.login_follow())
            }
            State::Search => {
                self.state = State::SearchWait;
                let headers = self.session.header().map(|c| vec![("Cookie".to_string(), c)]).unwrap_or_default();
                Step::Request(Request { method: Method::Get, url: self.url.clone(), headers, body: None })
            }
            State::Finished => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::LoginPageWait | State::LoginWait | State::SearchWait => {
                panic!("BakaBT: stepped while an answer is owed")
            }
        }
    }

    /// The login's next request: the form, or a redirect after it (a `GET` with the login's
    /// cookies).
    fn login_follow(&mut self) -> Request {
        if self.hops == 0 {
            let key = self.login_key.take();
            let r = self.t.login_request(key.as_deref(), self.login.header());
            self.url = r.url.clone();
            return r;
        }
        let headers = self.login.header().map(|c| vec![("Cookie".to_string(), c)]).unwrap_or_default();
        Request { method: Method::Get, url: self.url.clone(), headers, body: None }
    }

    pub fn feed(&mut self, resp: Response) {
        match self.state {
            State::LoginPageWait => {
                if !(200..=299).contains(&resp.status) {
                    return self.finish(Err(SearchError::Login(LoginError::Status(resp.status))));
                }
                self.login.absorb(&resp.headers);
                let page = String::from_utf8_lossy(&resp.body);
                let doc = Document::parse(&page);
                self.login_key = selectors()
                    .key
                    .select_first(&doc, DOCUMENT)
                    .map(|n| doc.attr(n, "value").unwrap_or("").to_string());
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
                if !(200..=299).contains(&resp.status) {
                    return self.finish(Err(SearchError::Login(LoginError::Status(resp.status))));
                }
                let page = String::from_utf8_lossy(&resp.body);
                if page.contains("loginForm") {
                    let doc = Document::parse(&page);
                    let message =
                        selectors().error.select_first(&doc, DOCUMENT).map(|n| doc.text(n).trim().to_string());
                    return self.finish(Err(SearchError::Login(LoginError::Rejected(
                        message.unwrap_or_else(|| "Unknown error message, please report.".into()),
                    ))));
                }
                *self.session = std::mem::take(&mut self.login);
                self.logged_in = true;
                self.hops = 0;
                self.url = self.search_url.clone().unwrap_or_default();
                self.state = State::Search;
            }
            State::SearchWait => {
                if let Some(to) = redirect(&self.url, &resp)
                    && self.hops < MAX_REDIRECTS
                {
                    self.hops += 1;
                    self.url = to;
                    self.state = State::Search;
                    return;
                }
                let page = String::from_utf8_lossy(&resp.body);
                if page.contains("loginForm") && !self.logged_in {
                    self.session.clear();
                    self.hops = 0;
                    self.state = State::LoginDue;
                    return;
                }
                let r = answer(&resp, self.t, &page, &self.clock, &self.categories);
                self.finish(r);
            }
            _ => panic!("BakaBT: an answer nobody asked for"),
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
        matches!(self.state, State::LoginDue | State::LoginPageWait | State::LoginPost | State::LoginWait)
    }

    pub fn adopt_session(&mut self, session: Session) {
        assert_eq!(self.state, State::LoginDue, "BakaBT: adopt_session without a login due");
        *self.session = session;
        self.logged_in = true;
        self.url = self.search_url.clone().unwrap_or_default();
        self.state = State::Search;
    }

    pub fn session(&self) -> &Session {
        self.session
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

fn redirect(from: &str, resp: &Response) -> Option<String> {
    if !matches!(resp.status, 301 | 302 | 303 | 307 | 308) {
        return None;
    }
    let location = resp.header("location").map(str::trim).filter(|l| !l.is_empty())?;
    Some(dredgr_engine::release::resolve_url(from, location))
}

/// What a search's answer gives: 429 and 5xx fail; any other page is read.
fn answer(
    resp: &Response,
    t: &BakaBt,
    page: &str,
    clock: &Clock<'_>,
    requested: &[u32],
) -> Result<Outcome, SearchError> {
    match resp.status {
        429 | 500..=599 => Err(SearchError::Status(resp.status)),
        _ => read(t, page, clock, requested),
    }
}

struct Selectors {
    rows: Selector,
    title: Selector,
    cat: Selector,
    tags: Selector,
    free: Selector,
    peers: Selector,
    peer_links: Selector,
    size: Selector,
    added: Selector,
    key: Selector,
    error: Selector,
    download: Selector,
}

fn selectors() -> &'static Selectors {
    static S: std::sync::OnceLock<Selectors> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let s = |t: &str| Selector::new(t).expect("BakaBT's selectors compile");
        Selectors {
            rows: s(".torrents tr.torrent, .torrents tr.torrent_alt"),
            title: s("a.title, a.alt_title"),
            cat: s("td.category span"),
            tags: s("span.tags"),
            free: s("span.freeleech"),
            peers: s(".peers"),
            peer_links: s(".peers a"),
            size: s(".size"),
            added: s(".added"),
            key: s("input[name=\"loginKey\"]"),
            error: s("#loginError, .error"),
            download: s(".download_link"),
        }
    })
}

/// .NET's `string.Trim()`: white space as .NET has it, both ends.
fn net_trim(s: &str) -> &str {
    s.trim_matches(char::is_whitespace)
}

/// .NET's `int.Parse` (spaces around, a sign); none when it would throw.
fn int(text: &str) -> Option<i64> {
    crate::lenient::parse_int32(text).map(i64::from)
}

/// The page's releases, in the site's order.
fn read(t: &BakaBt, text: &str, clock: &Clock<'_>, requested: &[u32]) -> Result<Outcome, SearchError> {
    let sel = selectors();
    let doc = Document::parse(text);
    let rows = sel.rows.select_all(&doc, DOCUMENT);
    let mut releases = Releases::default();
    releases.reserve(rows.len(), 256);
    let mut current = vec![DEFAULT_CATEGORY];
    let mut tally = Rows::default();
    for row in rows {
        let free = sel.free.select_first(&doc, row).is_some();
        if t.freeleech_only && !free {
            continue;
        }
        let Some(title_link) = sel.title.select_first(&doc, row) else { continue };
        if let Some(cat) =
            sel.cat.select_first(&doc, row).and_then(|c| doc.attr(c, "title")).filter(|c| !c.trim().is_empty())
        {
            let mut out = Vec::new();
            t.caps.map.desc_categories_repeated(cat, &mut out);
            current = if out.is_empty() { vec![DEFAULT_CATEGORY] } else { out };
        }
        let made = row_releases(t, &doc, row, title_link, free, &current, clock);
        let Some(made) = tally.count(made)? else { continue };
        for (release, peers) in made {
            if !dredgr_engine::categories::wanted(&release.categories, requested) {
                continue;
            }
            releases.push_with_peers(&release, Some(peers));
        }
    }
    // A row's names share its link: the first is kept (observed `romaji`: Prowlarr's).
    releases.dedup_by_guid();
    tally.end(releases)
}

/// A row's releases (one per name) and their peers.
fn row_releases(
    t: &BakaBt,
    doc: &Document,
    row: NodeId,
    title_link: NodeId,
    free: bool,
    categories: &[u32],
    clock: &Clock<'_>,
) -> Result<Vec<(Release, u64)>, SearchError> {
    let sel = selectors();
    let bad = |m: &str| SearchError::Row(m.to_string());
    let title = doc.text(title_link);
    let title = net_trim(&title);
    let split = title.find(['(', '[']).unwrap_or(title.len());
    let (series, info) = title.split_at(split);
    let mut names: Vec<&str> = series.split(" | ").filter(|n| !n.is_empty()).collect();
    if names.len() > 1 && !t.romaji {
        names.remove(0);
    }
    let description = sel.tags.select_first(doc, row).map(|n| doc.text(n));
    let guid = t.link(doc.attr(title_link, "href").unwrap_or(""));
    let links = sel.peer_links.select_all(doc, row);
    let first_link = links.first().ok_or_else(|| bad("a row without its peers' link"))?;
    let download = t.link(doc.attr(*first_link, "href").unwrap_or(""));
    let peers_cell = sel.peers.select_first(doc, row).ok_or_else(|| bad("a row without its peers"))?;
    let grabs_text = match doc.first_child(peers_cell).map(|c| doc.kind(c)) {
        Some(Kind::Text(s)) => s.to_string(),
        _ => return Err(bad("a row whose peers do not start with the grabs")),
    };
    let grabs_text = grabs_text.trim_end().trim_end_matches('/').trim_end().replace('k', "000");
    let grabs = int(&grabs_text).ok_or_else(|| bad(&format!("grabs {grabs_text:?} are not a number")))?;
    let seeders = int(&doc.text(*first_link)).ok_or_else(|| bad("seeders are not a number"))?;
    let leechers = links.get(1).map(|l| doc.text(*l)).ok_or_else(|| bad("a row without its leechers"))?;
    let leechers = int(&leechers).ok_or_else(|| bad("leechers are not a number"))?;
    let size = sel.size.select_first(doc, row).ok_or_else(|| bad("a row without its size"))?;
    let size = dredgr_engine::release::parse_size(&doc.text(size)).map_err(|e| SearchError::Row(e.to_string()))?;
    let added = sel.added.select_first(doc, row).ok_or_else(|| bad("a row without its date"))?;
    let published = date(&doc.text(added), clock)?;
    let mut out = Vec::with_capacity(names.len());
    for name in names {
        let mut title = net_trim(&format!("{name}{info}")).to_string();
        if t.append_season && !title.contains("Season") {
            let at = title.find(['(', '[']).unwrap_or(title.len());
            title.insert_str(at, " Season 1 ");
        }
        let release = Release {
            title,
            guid: Some(guid.clone()),
            details: Some(guid.clone()),
            download: Some(download.clone()),
            categories: categories.to_vec(),
            size: Some(size),
            grabs: Some(u64::try_from(grabs).unwrap_or(0)),
            seeders: Some(u64::try_from(seeders).unwrap_or(0)),
            published,
            download_volume_factor: Some(if free { 0.0 } else { 1.0 }),
            upload_volume_factor: Some(1.0),
            minimum_ratio: Some(1.0),
            minimum_seed_time: Some(SEED_TIME),
            description: description.clone(),
            ..Release::default()
        };
        out.push((release, u64::try_from(seeders + leechers).unwrap_or(0)));
    }
    Ok(out)
}

/// A row's date as Prowlarr reads it: `'` dropped, a one-digit day given its `0`; `today` and
/// `yesterday` (any case) now and a day before; else `dd MMM yy` exactly, at local midnight.
fn date(text: &str, clock: &Clock<'_>) -> Result<Timestamp, SearchError> {
    static FORMAT: std::sync::OnceLock<DateFormat> = std::sync::OnceLock::new();
    let mut t = text.replace('\'', "");
    if t.split(' ').next().is_some_and(|w| w.chars().count() == 1) {
        t.insert(0, '0');
    }
    if t.eq_ignore_ascii_case("yesterday") {
        return Ok(Timestamp(clock.now.0 - 86_400));
    }
    if t.eq_ignore_ascii_case("today") {
        return Ok(clock.now);
    }
    let f = FORMAT.get_or_init(|| DateFormat::new("dd MMM yy").expect("the format compiles"));
    f.parse(&t, clock).map_err(|e| SearchError::Row(e.to_string()))
}

/// An address as Prowlarr's client asks it: the slashes that start its path as one (observed
/// `grab-link-slash`: the link `<base>/download/..` asked as `/download/..`).
fn request_url(url: &str) -> String {
    let Some(at) = url.find("://").map(|i| i + 3) else { return url.to_string() };
    let Some(path) = url[at..].find('/').map(|i| at + i) else { return url.to_string() };
    let rest = url[path..].trim_start_matches('/');
    format!("{}/{rest}", &url[..path])
}

/// A BakaBT grab: the release's page with the session, then the file its `.download_link`
/// names, redirects followed.
pub struct GrabRun<'a> {
    t: &'a BakaBt,
    session: &'a mut Session,
    url: String,
    hops: u32,
    /// The release's page is asked now (not yet the file).
    page: bool,
    waiting: bool,
    result: Option<Result<Grabbed, SearchError>>,
}

impl GrabRun<'_> {
    pub fn step(&mut self) -> Step {
        assert!(!self.waiting, "BakaBT: stepped while an answer is owed");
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
        assert!(self.waiting, "BakaBT: an answer nobody asked for");
        self.waiting = false;
        if self.page {
            // The release's page: read only when 2xx, redirects not followed; none of its
            // failures backs the indexer off (observed `grab-details-*`, `login-grab`).
            let no_link = |why: String| Some(Err(SearchError::NoLink(why)));
            if !(200..=299).contains(&resp.status) {
                self.result = no_link(format!("the release's page answered HTTP {}", resp.status));
                return;
            }
            let page = String::from_utf8_lossy(&resp.body);
            let doc = Document::parse(&page);
            let href = selectors()
                .download
                .select_first(&doc, DOCUMENT)
                .and_then(|n| doc.attr(n, "href"))
                .filter(|h| !h.trim().is_empty());
            match href {
                Some(h) => {
                    self.url = request_url(&self.t.link(h));
                    self.page = false;
                }
                None => self.result = no_link("Unable to find download link.".into()),
            }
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
                    // Not taken (observed `grab-file-magnet`: Prowlarr fails the grab and backs off).
                    Err(SearchError::Response("the site sent a magnet link where the torrent file was expected".into()))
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
    use dredgr_engine::search::SearchType;

    use super::*;

    fn bbt(settings: &[(&str, &str)]) -> BakaBt {
        let mut all = vec![("username", "u"), ("password", "p")];
        all.extend_from_slice(settings);
        BakaBt::new("https://bakabt.example/".into(), |k| all.iter().find(|(n, _)| *n == k).map_or("", |(_, v)| v))
    }

    fn q(kind: SearchType, term: Option<&str>) -> Query {
        Query { kind, q: term.map(str::to_string), ..Query::default() }
    }

    const UTC: FixedZone = FixedZone(0);

    fn clock() -> Clock<'static> {
        Clock { now: Timestamp(1_795_872_377), zone: &UTC }
    }

    /// The searches Prowlarr sent (golden `native/bakabt.json`, `modes-*`, `adult`): the term
    /// cleaned and trimmed, a trailing episode number cut (Unicode digits too), what is left not
    /// trimmed again; season and episode not sent; ids the caps lack not asked.
    #[test]
    fn searches_are_prowlarrs() {
        let t = bbt(&[]);
        let base =
            "https://bakabt.example/browse.php?only=0&incomplete=1&lossless=1&hd=1&multiaudio=1&bonus=1&reorder=1&q=";
        let url = |q: &Query| t.search_url(q).map(|u| u.trim_start_matches(base).to_string());
        assert_eq!(url(&q(SearchType::Search, None)).as_deref(), Some(""));
        assert_eq!(url(&q(SearchType::Search, Some("  lead  and   trail  "))).as_deref(), Some("lead++and+++trail"));
        for (term, sent) in [
            ("Some Show 12", "Some+Show"),
            ("Some Show E12", "Some+Show"),
            ("Some Show e05", "Some+Show"),
            ("Show 2 12", "Show+2"),
            ("12", "12"),
            ("Some Show E12a", "Some+Show+E12a"),
            ("Some Show 12 ", "Some+Show"),
            ("Some Show ١٢", "Some+Show"),
            ("Some  Show  12", "Some++Show+"),
        ] {
            assert_eq!(url(&q(SearchType::Search, Some(term))).as_deref(), Some(sent), "{term:?}");
        }
        let tv = Query { season: Some("1".into()), ep: Some("2".into()), ..q(SearchType::Tv, Some("Some Show")) };
        assert_eq!(url(&tv).as_deref(), Some("Some+Show"));
        assert_eq!(
            url(&q(SearchType::Movie, Some("Your Name: The Movie (2016)"))).as_deref(),
            Some("Your+Name+The+Movie+(2016)")
        );
        let imdb = Query { imdbid: Some("tt5311514".into()), ..q(SearchType::Movie, None) };
        assert_eq!(url(&imdb), None);
        let adult = bbt(&[("adultContent", "true")]);
        assert_eq!(
            adult.search_url(&q(SearchType::Search, None)).as_deref(),
            Some(
                "https://bakabt.example/browse.php?only=0&hentai=1&incomplete=1&lossless=1&hd=1&multiaudio=1&bonus=1&reorder=1&q="
            )
        );
    }

    fn row(title: &str, cat: &str, added: &str, peers: &str) -> String {
        let cat = if cat.is_empty() {
            "<td class=\"category\"></td>".to_string()
        } else {
            format!("<td class=\"category\"><span title=\"{cat}\"></span></td>")
        };
        format!(
            "<tr class=\"torrent\">{cat}<td><a class=\"title\" href=\"torrent/{}\">{title}</a> <span class=\"tags\">BD</span></td><td class=\"added\">{added}</td><td class=\"size\">1.5 GB</td><td class=\"peers\">{peers}</td></tr>",
            title.bytes().map(u32::from).sum::<u32>()
        )
    }

    fn page(rows: &[String]) -> String {
        format!("<html><body><table class=\"torrents\">{}</table></body></html>", rows.concat())
    }

    fn titles(t: &BakaBt, html: &str) -> Vec<String> {
        let o = read(t, html, &clock(), &[]).expect("read");
        o.releases.iter().map(|r| r.title().to_string()).collect()
    }

    /// Titles (observed `rows`, `romaji`, `season`, `title-*`): one release per name after the
    /// Romaji one, the names sharing a link so only the first is kept; `Season 1` before the
    /// release information unless `Season` is there.
    #[test]
    fn titles_are_prowlarrs() {
        let r = |title: &str| {
            page(&[row(
                title,
                "Anime Series",
                "22 Jul '15",
                "140 / <a href=\"torrent/1/x\">25</a> / <a href=\"torrent/1/x\">4</a>",
            )])
        };
        let plain = bbt(&[]);
        assert_eq!(
            titles(&plain, &r("Shingeki no Kyojin | Attack on Titan [BD 1080p] (2013)")),
            ["Attack on Titan [BD 1080p] (2013)"]
        );
        assert_eq!(titles(&plain, &r("Ichi | Ni | San (2001) [DVD]")), ["Ni(2001) [DVD]"]);
        assert!(titles(&plain, &r("(Paren First) Title [x]")).is_empty());
        assert_eq!(titles(&plain, &r("Romaji | | English [x]")), ["| English [x]"]);
        assert_eq!(
            titles(&bbt(&[("addRomajiTitle", "true")]), &r("Shingeki no Kyojin | Attack on Titan [BD 1080p] (2013)")),
            ["Shingeki no Kyojin[BD 1080p] (2013)"]
        );
        let season = bbt(&[("appendSeason", "true")]);
        assert_eq!(
            titles(&season, &r("Attack on Titan (2013) [DVD 480p]")),
            ["Attack on Titan  Season 1 (2013) [DVD 480p]"]
        );
        assert_eq!(titles(&season, &r("No Info Title")), ["No Info Title Season 1 "]);
        assert_eq!(titles(&season, &r("Cafe Season 2 (2020)")), ["Cafe Season 2 (2020)"]);
        assert_eq!(titles(&season, &r("Show season 2 [x]")), ["Show season 2  Season 1 [x]"]);
    }

    /// Rows (observed `rows`, `cat-*`, `grabs-*`, `added-*`, `peers-*`): categories by the
    /// icon's title without case, kept for the rows below, TV/Anime when unknown; `k` grabs;
    /// dates `dd MMM 'yy` at local midnight, `Today` and `Yesterday` from now; a row Prowlarr
    /// cannot read is left out.
    #[test]
    fn rows_are_read_as_prowlarr_reads_them() {
        let t = bbt(&[]);
        let peers = "2k / <a href=\"torrent/1/x\">25</a> / <a href=\"torrent/1/x\">4</a>";
        let html = page(&[
            row("A [x]", "ANIME MOVIE", "3 Nov '16", peers),
            row("B [x]", "", "Today", peers),
            row("C [x]", "Something Else", "yesterday", peers),
            row("D [x]", "OVA", "22 Jul 2015", peers),
        ]);
        let o = read(&t, &html, &clock(), &[]).expect("read");
        let rs: Vec<_> = o.releases.iter().collect();
        assert_eq!(rs.len(), 3);
        assert_eq!(rs[0].categories().to_vec(), [2000, custom_id("5")]);
        assert_eq!(rs[1].categories().to_vec(), [2000, custom_id("5")]);
        assert_eq!(rs[2].categories().to_vec(), [5070]);
        assert_eq!(rs[0].published, Timestamp(1_478_131_200));
        assert_eq!(rs[1].published, clock().now);
        assert_eq!(rs[2].published, Timestamp(clock().now.0 - 86_400));
        assert_eq!((rs[0].grabs, rs[0].seeders), (Some(2000), Some(25)));
        assert_eq!(o.unread.map(|u| u.rows), Some(1));
        for (added, ok) in [
            (" 22 Jul '15 ", false),
            ("22  Jul '15", false),
            ("22 jul 15", true),
            ("22 July '15", false),
            ("31 Feb '15", false),
            (" Today", false),
            ("TODAY", true),
        ] {
            assert_eq!(date(added, &clock()).is_ok(), ok, "{added:?}");
        }
        for (grabs, ok) in
            [("1,234 / ", false), ("1.2k / ", false), ("  140  // / ", false), ("2K / ", false), ("-3 / ", true)]
        {
            let html = page(&[row(
                "A [x]",
                "OVA",
                "22 Jul '15",
                &format!("{grabs}<a href=\"torrent/1/x\">25</a> / <a href=\"torrent/1/x\">4</a>"),
            )]);
            assert_eq!(read(&t, &html, &clock(), &[]).is_ok(), ok, "{grabs:?}");
        }
    }

    /// Grabs (observed `rows`, `grab-*`): the release's page, then its `.download_link` at the
    /// base, a path's leading slashes as one; a page that is not 2xx or has no link fails without
    /// a back-off; a magnet in place of the file fails.
    #[test]
    fn grabs_are_prowlarrs() {
        let t = bbt(&[]);
        let mut session = Session::new();
        session.set("bbt_session", "s");
        let page = |status: u16, body: &str| Response { status, headers: Vec::new(), body: body.as_bytes().to_vec() };
        let mut asked = Vec::new();
        let run =
            crate::NativeRun(crate::Inner::BakaBtGrab(t.grab(&mut session, "https://bakabt.example//torrent/1/x")));
        let out = crate::run_blocking(run, |r| {
            asked.push((r.url.clone(), r.headers.clone()));
            if asked.len() == 1 {
                page(200, "<a class=\"download_link\" href=\"/download/1/k/x.torrent\">dl</a>")
            } else {
                page(200, "d8:announce")
            }
        });
        assert!(matches!(out.expect("grabbed").grabbed, Some(Grabbed::File(_))));
        assert_eq!(
            asked.iter().map(|(u, _)| u.as_str()).collect::<Vec<_>>(),
            ["https://bakabt.example/torrent/1/x", "https://bakabt.example/download/1/k/x.torrent"]
        );
        assert!(asked.iter().all(|(_, h)| h.contains(&("Cookie".to_string(), "bbt_session=s".to_string()))));
        for (status, body) in [
            (302, ""),
            (404, "<a class=\"download_link\" href=\"d\">x</a>"),
            (200, "<a class=\"download_link\" href=\"\">x</a>"),
            (200, "<form id=\"loginForm\"></form>"),
        ] {
            let run =
                crate::NativeRun(crate::Inner::BakaBtGrab(t.grab(&mut session, "https://bakabt.example/torrent/1/x")));
            assert!(
                matches!(crate::run_blocking(run, |_| page(status, body)), Err(SearchError::NoLink(_))),
                "{status} {body}"
            );
        }
        let mut n = 0;
        let run =
            crate::NativeRun(crate::Inner::BakaBtGrab(t.grab(&mut session, "https://bakabt.example/torrent/1/x")));
        let magnet = crate::run_blocking(run, |_| {
            n += 1;
            if n == 1 {
                page(200, "<a class=\"download_link\" href=\"d\">x</a>")
            } else {
                Response {
                    status: 302,
                    headers: vec![("Location".into(), "magnet:?xt=urn:btih:00".into())],
                    body: Vec::new(),
                }
            }
        });
        assert!(matches!(magnet, Err(SearchError::Response(_))));
    }

    /// The login (observed `login`, `login-no-key`, `login-wrong`, `login-no-cookie`): the page's
    /// key and cookies sent with the form, the redirect followed with every cookie so far, which
    /// are the session; a page holding the login form refused with its message.
    #[test]
    fn the_login_is_prowlarrs() {
        let t = bbt(&[]);
        let mut session = Session::new();
        let query = q(SearchType::Search, None);
        let mut asked = Vec::new();
        let answers = |n: usize| -> Response {
            let cookie = |c: &str| vec![("Set-Cookie".to_string(), format!("{c}; path=/"))];
            match n {
                0 => Response {
                    status: 200,
                    headers: cookie("pre=1"),
                    body: b"<form id=\"loginForm\"><input name=\"loginKey\" value=\"K\"></form>".to_vec(),
                },
                1 => Response {
                    status: 302,
                    headers: [cookie("s=2"), vec![("Location".into(), "index.php".into())]].concat(),
                    body: Vec::new(),
                },
                2 => Response { status: 200, headers: Vec::new(), body: b"welcome".to_vec() },
                _ => {
                    Response { status: 200, headers: Vec::new(), body: b"<table class=\"torrents\"></table>".to_vec() }
                }
            }
        };
        let run = crate::NativeRun(crate::Inner::BakaBt(t.search(&mut session, &query, clock())));
        crate::run_blocking(run, |r| {
            asked.push(r.clone());
            answers(asked.len() - 1)
        })
        .expect("searched");
        assert_eq!(asked[1].body.as_deref(), Some("loginKey=K&username=u&password=p&returnto=%2Findex.php"));
        assert!(asked[1].headers.contains(&("Cookie".into(), "pre=1".into())));
        assert_eq!(asked[2].url, "https://bakabt.example/index.php");
        assert!(asked[3].headers.contains(&("Cookie".into(), "pre=1; s=2".into())));
        assert_eq!(session.header().as_deref(), Some("pre=1; s=2"));

        let mut fresh = Session::new();
        let run = crate::NativeRun(crate::Inner::BakaBt(t.search(&mut fresh, &query, clock())));
        let refused = crate::run_blocking(run, |r| {
            if r.method == Method::Post {
                Response {
                    status: 200,
                    headers: Vec::new(),
                    body: b"<p class=\"error\">  You are banned  </p><form id=\"loginForm\"></form>".to_vec(),
                }
            } else {
                answers(0)
            }
        });
        assert!(matches!(refused, Err(SearchError::Login(LoginError::Rejected(m))) if m == "You are banned"));
    }
}
