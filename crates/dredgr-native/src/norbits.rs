//! NorBits, a Norwegian general tracker, whose protocol Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/NorBits.cs` speaks (read as data, the custom-code rule); no page of the
//! site could be read without an account. Checked against Prowlarr in the mock: goldens
//! `native/norbits.json` and `norbits-clock.json` (`cargo xt compare native norbits`), replayed
//! by `compare_native::replay`.
//!
//! - Login: `GET <base>` and `GET <base>login.php` (the site's checks want both visits, their
//!   cookies kept), then `POST <base>takelogin.php` with `username`, `password`, `code` (the 2FA
//!   code), `logout=no` and `returnto=/`, redirects followed; logged in when the form's answers
//!   set a `uid` cookie, otherwise "Login failed".
//! - Search: `GET <base>browse.php?search=<term>&incldead=1&fullsearch=<0|1>&scenerelease=0`, an
//!   IMDb id (movies) `imdbsearch=<tt..>` instead of `search`; `&FL=1` for free leech only;
//!   `&main_cat[]=<id>` for every site category asked, the brackets as they are. One page, no
//!   paging. A page without `logout.php` is a session ended: log in, ask once more.
//! - Answer ([`read`]): the rows of `#torrentTable > tbody > tr` but the first (the header),
//!   cells by position; the title the details link's `title`, genres from `span.genres`, the
//!   IMDb id from a link to it, free leech from an image's `title`; ratio 1 and 48 h.
//! - Differences: see `SPEC.declared` and `verify/EXPLAINED.toml` (`norbits-*`).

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
        name: "twoFactorAuthCode",
        label: "2FA code",
        kind: SettingKind::Text,
        help: "Only fill in the <b>2FA code</b> box if you have enabled <b>2FA</b> on the NorBits Web Site. Otherwise just leave it empty.",
        required: false,
        default: "",
    },
    Setting {
        name: "useFullSearch",
        label: "Use Full Search",
        kind: SettingKind::Checkbox,
        help: "Use Full Search from Site",
        required: false,
        default: "false",
    },
    Setting {
        name: "freeLeechOnly",
        label: "FreeLeech Only",
        kind: SettingKind::Checkbox,
        help: "Search FreeLeech torrents only",
        required: false,
        default: "false",
    },
];

pub const SPEC: Spec = Spec {
    id: "norbits",
    name: "NorBits",
    implementation: "NorBits",
    description: "NorBits is a Norwegian Private site for MOVIES / TV / GENERAL",
    language: "nb-NO",
    links: &["https://norbits.net/"],
    legacy: &[],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-login-first",
        "native-force-save",
        "rows-left-out",
        "norbits-not-a-results-page",
        "norbits-links",
        "norbits-blank-snatches",
    ],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Prowlarr's spacing between requests to the site.
pub const SPACING: Duration = Duration::from_secs(2);

/// Redirects a request may take (Prowlarr's: the fifth ends it).
const MAX_REDIRECTS: u32 = 4;

/// The site's categories: its id (the value of `main_cat[]`), the standard category, its name
/// (Prowlarr's mapping, in its order: a parent asked sends its children's ids in this order).
/// Prowlarr's keys are the whole `main_cat[]=<id>`: the custom categories are of those.
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("1", 2000, "Filmer"),
    ("2", 5000, "TV"),
    ("3", 4000, "Programmer"),
    ("4", 1000, "Spill"),
    ("5", 3000, "Musikk"),
    ("6", 7000, "Tidsskrift"),
    ("7", 3030, "Lydbøker"),
    ("8", 3020, "Musikkvideoer"),
    ("40", 3050, "Podcasts"),
];

/// What every logged-in page holds (the menu's logout link).
const LOGGED_IN: &[u8] = b"logout.php";
/// What the results table is marked by.
const RESULTS: &[u8] = b"torrentTable";
const SESSION_COOKIE: &str = "uid";
/// What a search says of a page that is not its answer right after a login.
const NOT_RESULTS: &str =
    "NorBits answered the search right after logging in with a page that is neither logged in nor a list of torrents";
/// What the login says when no session cookie came (Prowlarr's words).
const FAILED: &str = "Login failed";

fn key(id: &str) -> String {
    format!("main_cat[]={id}")
}

#[derive(Debug)]
pub struct NorBits {
    pub(crate) base: String,
    username: String,
    password: String,
    code: String,
    full_search: bool,
    freeleech: bool,
    pub(crate) caps: Caps,
}

impl NorBits {
    /// Both credentials required (Prowlarr's validator, `UserPassTorrentBaseSettings`: checked
    /// by the [`Spec`]).
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> NorBits {
        let mappings = CATEGORIES
            .iter()
            .map(|&(id, standard, desc)| Mapping {
                tracker: id.into(),
                standard,
                custom: Some(custom_id(&key(id))),
                desc: Some(desc.into()),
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
        NorBits {
            base,
            username: get("username").to_string(),
            password: get("password").to_string(),
            code: get("twoFactorAuthCode").to_string(),
            full_search: get("useFullSearch") == "true",
            freeleech: get("freeLeechOnly") == "true",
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
        // An id of more than eight digits is not asked (observed `movie-imdb-long`: Prowlarr
        // sends the search without it).
        let imdb = match q.kind {
            SearchType::Tv | SearchType::Movie => q
                .imdbid
                .as_deref()
                .and_then(term::imdb_number)
                .filter(|&n| n < 100_000_000)
                .map(|n| format!("tt{n:07}")),
            _ => None,
        };
        let mut query = String::new();
        match imdb {
            Some(id) => {
                query.push_str("imdbsearch=");
                query.push_str(&id);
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
        push_pair(&mut query, "incldead", "1");
        push_pair(&mut query, "fullsearch", if self.full_search { "1" } else { "0" });
        push_pair(&mut query, "scenerelease", "0");
        if self.freeleech {
            push_pair(&mut query, "FL", "1");
        }
        for c in self.caps.map.tracker_categories(&q.categories) {
            query.push_str("&main_cat[]=");
            query.push_str(&c);
        }
        Some(format!("{}/browse.php?{query}", self.base.trim_end_matches('/')))
    }

    /// The login's first two steps: the home page, then the login page.
    fn landing_request(&self, step: u8, session: &Session) -> Request {
        let url = if step == 0 { self.base.clone() } else { format!("{}/login.php", self.base.trim_end_matches('/')) };
        session_get(&self.base, &url, session)
    }

    /// The login's form, the cookies so far sent.
    fn login_request(&self, session: &Session) -> Request {
        let mut body = String::new();
        push_pair(&mut body, "username", &self.username);
        push_pair(&mut body, "password", &self.password);
        push_pair(&mut body, "code", &self.code);
        push_pair(&mut body, "logout", "no");
        push_pair(&mut body, "returnto", "/");
        let root = self.base.trim_end_matches('/');
        let mut headers = vec![
            ("Content-Type".into(), "application/x-www-form-urlencoded".into()),
            ("Referer".into(), format!("{root}/login.php")),
        ];
        if let Some(c) = session.header() {
            headers.push(("Cookie".to_string(), c));
        }
        Request { method: Method::Post, url: format!("{root}/takelogin.php"), headers, body: Some(body) }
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
            landing: 0,
            uid: false,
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

/// Whether the answer sets the session cookie (a value, not a removal).
fn sets_uid(resp: &Response) -> bool {
    resp.headers.iter().filter(|(n, _)| n.eq_ignore_ascii_case("set-cookie")).any(|(_, v)| {
        v.split(';')
            .next()
            .and_then(|c| c.split_once('='))
            .is_some_and(|(n, v)| n.trim() == SESSION_COOKIE && !v.trim().is_empty())
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    LoginDue,
    /// The home page or the login page asked (or a redirect of theirs).
    Landing,
    LandingWait,
    Login,
    LoginWait,
    Search,
    SearchWait,
    Finished,
}

/// A NorBits search in progress.
pub struct SearchRun<'a> {
    t: &'a NorBits,
    session: &'a mut Session,
    url: Option<String>,
    state: State,
    /// Where a login's redirect leads (empty: the step's own address).
    at: String,
    hops: u32,
    /// The login's page being asked: 0 the home page, 1 the login page.
    landing: u8,
    /// The form's answers set the session cookie.
    uid: bool,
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
                // Prowlarr drops the old session's cookies before the login.
                self.session.clear();
                self.hops = 0;
                self.landing = 0;
                self.uid = false;
                self.state = State::LandingWait;
                Step::Request(self.t.landing_request(0, self.session))
            }
            State::Landing => {
                self.state = State::LandingWait;
                Step::Request(if follow {
                    session_get(&self.t.base, &self.at, self.session)
                } else {
                    self.t.landing_request(self.landing, self.session)
                })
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
                panic!("NorBits: stepped while an answer is owed")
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
                "NorBits redirected more than {MAX_REDIRECTS} times"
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
            _ => panic!("NorBits: an answer nobody asked for"),
        }
    }

    /// The home page's or the login page's answer: its cookies kept, its redirects followed, a
    /// 4xx or 5xx the login's failure.
    fn read_landing(&mut self, resp: Response) {
        self.session.absorb(&resp.headers);
        if (300..400).contains(&resp.status) {
            let from = if self.at.is_empty() {
                self.t.landing_request(self.landing, self.session).url
            } else {
                std::mem::take(&mut self.at)
            };
            match self.redirect(from, &resp) {
                Ok(()) => self.state = State::Landing,
                Err(e) => self.fail_login(e),
            }
            return;
        }
        self.at.clear();
        if !(200..300).contains(&resp.status) {
            return self.fail_login(SearchError::Login(LoginError::Status(resp.status)));
        }
        self.hops = 0;
        if self.landing == 0 {
            self.landing = 1;
            self.state = State::Landing;
        } else {
            self.state = State::Login;
        }
    }

    /// The form's answer, its redirects followed: logged in when one of them set `uid`.
    fn read_login(&mut self, resp: Response) {
        self.session.absorb(&resp.headers);
        self.uid |= sets_uid(&resp);
        if (300..400).contains(&resp.status) {
            let from = if self.at.is_empty() {
                format!("{}/takelogin.php", self.t.base.trim_end_matches('/'))
            } else {
                std::mem::take(&mut self.at)
            };
            match self.redirect(from, &resp) {
                Ok(()) => self.state = State::Login,
                Err(e) => self.fail_login(e),
            }
            return;
        }
        self.at.clear();
        if self.uid {
            self.logged_in = true;
            self.hops = 0;
            self.state = State::Search;
            return;
        }
        if !(200..300).contains(&resp.status) {
            return self.fail_login(SearchError::Login(LoginError::Status(resp.status)));
        }
        self.fail_login(SearchError::Login(LoginError::Rejected(FAILED.into())));
    }

    fn read_search(&mut self, resp: Response) {
        let read = match resp.status {
            s @ (429 | 500..=599) => Err(SearchError::Status(s)),
            // The session ended (a page without the logout link): log in and ask once more
            // (observed `login`, `renewed`, `logged-out`).
            _ if !has(&resp.body, LOGGED_IN) && !self.logged_in => {
                self.state = State::LoginDue;
                return;
            }
            // Right after a login, an answer neither logged in nor holding the results fails
            // (EXPLAINED `norbits-not-a-results-page`; Prowlarr: no releases).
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
        matches!(self.state, State::LoginDue | State::Landing | State::LandingWait | State::Login | State::LoginWait)
    }

    pub fn adopt_session(&mut self, session: Session) {
        assert_eq!(self.state, State::LoginDue, "NorBits: adopt_session without a login due");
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
    download: Selector,
    category: Selector,
    date: Selector,
    size: Selector,
    files: Selector,
    grabs: Selector,
    seeders: Selector,
    leechers: Selector,
    genres: Selector,
    imdb: Selector,
    free: Selector,
    half: Selector,
    ninety: Selector,
}

fn selectors() -> &'static Selectors {
    static S: std::sync::OnceLock<Selectors> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let s = |t: &str| Selector::new(t).expect("NorBits' selectors compile");
        Selectors {
            rows: s("#torrentTable > tbody > tr"),
            details: s("td:nth-of-type(2) > a[href*=\"details.php?id=\"]"),
            download: s("td:nth-of-type(2) > a[href*=\"download.php?id=\"]"),
            category: s("td:nth-of-type(1) a[href*=\"main_cat[]\"]"),
            date: s("td:nth-of-type(5)"),
            size: s("td:nth-of-type(7)"),
            files: s("td:nth-of-type(3) > a"),
            grabs: s("td:nth-of-type(8)"),
            seeders: s("td:nth-of-type(9)"),
            leechers: s("td:nth-of-type(10)"),
            genres: s("span.genres"),
            imdb: s("a[href*=\"imdb.com/title/tt\"]"),
            free: s("img[title=\"100% freeleech\"]"),
            half: s("img[title=\"Halfleech\"]"),
            ninety: s("img[title=\"90% Freeleech\"]"),
        }
    })
}

/// A row's date, `yyyy-MM-ddHH:mm:ss` (the cell's text, its date and time run together).
fn date_format() -> &'static DateFormat {
    static F: std::sync::OnceLock<DateFormat> = std::sync::OnceLock::new();
    F.get_or_init(|| DateFormat::new("yyyy-MM-ddHH:mm:ss").expect("NorBits' date format compiles"))
}

/// The page's releases, in the site's order: the table's rows but the first (its header).
fn read(t: &NorBits, text: &str, clock: &Clock<'_>, requested: &[u32]) -> Result<Outcome, SearchError> {
    let doc = Document::parse(text);
    let rows = selectors().rows.select_all(&doc, DOCUMENT);
    let mut releases = Releases::default();
    releases.reserve(rows.len(), 256);
    let mut tally = Rows::default();
    let mut guids_seen = std::collections::HashSet::new();
    for &row in rows.iter().skip(1) {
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
    t: &NorBits,
    doc: &Document,
    row: NodeId,
    clock: &Clock<'_>,
    requested: &[u32],
) -> Result<Option<(Release, Option<u64>)>, SearchError> {
    let sel = selectors();
    let missing = |what: &str| SearchError::Row(format!("a row without its {what}"));
    let text = |s: &Selector, what: &str| s.select_first(doc, row).map(|c| doc.text(c)).ok_or_else(|| missing(what));
    let details = sel.details.select_first(doc, row).ok_or_else(|| missing("details link"))?;
    let title =
        doc.attr(details, "title").map(net_trim).filter(|t| !t.is_empty()).ok_or_else(|| missing("title"))?.to_string();
    let href = doc.attr(details, "href").unwrap_or("");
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
    let files = count(net_trim(&text(&sel.files, "files")?))?;
    // The snatches: the cell's first node (`40<br>times`); an empty cell is a count not known
    // (EXPLAINED `norbits-blank-snatches`; Prowlarr fails the page).
    let grabs_cell = sel.grabs.select_first(doc, row).ok_or_else(|| missing("snatches"))?;
    let grabs = match doc.children(grabs_cell).next() {
        Some(first) => Some(count(net_trim(&doc.text(first)))?),
        None => None,
    };
    let categories = sel
        .category
        .select_first(doc, row)
        .and_then(|a| doc.attr(a, "href"))
        .and_then(main_cat)
        .map(categories)
        .unwrap_or_default();
    if !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    let genres = sel
        .genres
        .select_first(doc, row)
        .map(|g| doc.text(g))
        .filter(|g| !g.is_empty())
        .map(|g| net_trim(&g).replace('\u{a0}', " ").replace(['(', ')'], "").replace(" | ", ","));
    let genre_list: Vec<&str> =
        genres.as_deref().map(|g| g.split(',').map(str::trim).filter(|x| !x.is_empty()).collect()).unwrap_or_default();
    let imdb =
        sel.imdb.select_first(doc, row).and_then(|a| doc.attr(a, "href")).and_then(|h| {
            crate::nebulance::imdb_id(h.trim_end_matches('/').rsplit('/').next().unwrap_or("")).flatten()
        });
    let down = if sel.free.select_first(doc, row).is_some() {
        0.0
    } else if sel.half.select_first(doc, row).is_some() {
        0.5
    } else if sel.ninety.select_first(doc, row).is_some() {
        0.1
    } else {
        1.0
    };
    // Links read against the site's address, as a browser on the page reads them (EXPLAINED
    // `norbits-links`).
    let details = dredgr_engine::release::resolve_url(&t.base, net_trim(href));
    let download = dredgr_engine::release::resolve_url(&t.base, net_trim(file));
    let release = Release {
        title,
        guid: Some(details.clone()),
        details: Some(details),
        download: Some(download),
        description: genres.clone(),
        genre: (!genre_list.is_empty()).then(|| genre_list.join(", ")),
        categories,
        size: Some(size),
        files: Some(files),
        grabs,
        seeders: Some(seeders),
        leechers: Some(leechers),
        published,
        imdb,
        download_volume_factor: Some(down),
        upload_volume_factor: Some(1.0),
        minimum_ratio: Some(1.0),
        minimum_seed_time: Some(172_800),
        ..Release::default()
    };
    Ok(Some((release, Some(seeders + leechers))))
}

/// The site category of a category link: the first `main_cat[]=` of its query (the name in any
/// case, as Prowlarr reads it).
fn main_cat(href: &str) -> Option<&str> {
    let query = href.rsplit_once('?')?.1;
    query
        .split('&')
        .map(str::trim)
        .find(|p| p.len() >= 11 && p[..11].eq_ignore_ascii_case("main_cat[]="))
        .map(|p| &p[11..])
}

/// A site category's standard and custom categories.
fn categories(id: &str) -> Vec<u32> {
    CATEGORIES
        .iter()
        .filter(|(c, ..)| c.eq_ignore_ascii_case(id))
        .flat_map(|&(c, standard, _)| [standard, custom_id(&key(c))])
        .collect()
}

#[cfg(test)]
mod tests {
    use dredgr_engine::login::Session;

    use super::NorBits;

    #[test]
    fn the_login_form_sends_the_cookies_so_far() {
        let t = NorBits::new("https://norbits.net/".into(), |_| "x");
        let req = t.login_request(&Session::from_cookies(vec![("PHPSESSID".into(), "l-1".into())]));
        assert!(req.headers.contains(&("Cookie".to_string(), "PHPSESSID=l-1".to_string())));
        assert!(t.login_request(&Session::new()).headers.iter().all(|(k, _)| k != "Cookie"));
    }
}
