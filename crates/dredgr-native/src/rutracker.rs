//! RuTracker.org, whose protocol Prowlarr 2.7.0.5723's `Indexers/Definitions/RuTracker.cs`
//! speaks (read as data, the custom-code rule); no page of the site could be read without an
//! account. Checked against Prowlarr in the mock: goldens `native/rutracker.json` and
//! `rutracker-clock.json` (`cargo xt compare native rutracker`), replayed by
//! `compare_native::replay`.
//!
//! - Login: `POST <base>forum/login.php` with `login_username`, `login_password`, `login=Login`,
//!   `redirect=index.php` (windows-1251), `Referer` the login page, no cookies, redirects
//!   followed with the cookies they set; an answer without `id="logged-in-username"` is refused
//!   with the page's `h4.warnColor1.tCenter.mrg_16` or `div.msg-main` text.
//! - Search: `GET <base>forum/tracker.php?nm=<term>[&f=<ids>]`, redirects not followed: the
//!   term's runs of characters other than Latin and Russian letters and digits each one `%`, a
//!   season ` ТВ | Сезон: <n>` after it; the forums of the categories asked, at most 200 a
//!   request, one request per 200. An answer without the user's name logs in and is asked again.
//! - Answer (windows-1251): `table#tor-tbl > tbody > tr`, a row without `td.tor-size > a.tr-dl`
//!   skipped; the forum (`f=`) its category, the title through Prowlarr's title parser
//!   ([`parse_title`]), size, seeders, leechers, grabs, the date (Unix seconds); newest first.
//! - Grab: `<base>forum/dl.php?t=<id>` with the session; with `useMagnetLinks` the topic's page
//!   and its `table.attach a.magnet-link`.

#[rustfmt::skip]
mod categories;

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::css::Selector;
use dredgr_engine::date::Clock;
use dredgr_engine::definition::Privacy;
use dredgr_engine::html::{DOCUMENT, Document, NodeId};
use dredgr_engine::login::{LoginError, Session};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::regex::{Regex, Replacement};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Grabbed, Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};

use crate::{Rows, Setting, SettingKind, Spec, push_pair};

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
        name: "russianLetters",
        label: "Strip Russian letters",
        kind: SettingKind::Checkbox,
        help: "Removes russian letters",
        required: false,
        default: "false",
    },
    Setting {
        name: "useMagnetLinks",
        label: "Use Magnet Links",
        kind: SettingKind::Checkbox,
        help: "When enabled this option will disable torrent links",
        required: false,
        default: "false",
    },
    Setting {
        name: "addRussianToTitle",
        label: "Add RUS to titles",
        kind: SettingKind::Checkbox,
        help: "Add RUS to end of all titles to improve language detection by Sonarr and Radarr. Will cause English-only results to be misidentified.",
        required: false,
        default: "false",
    },
    Setting {
        name: "moveFirstTagsToEndOfReleaseTitle",
        label: "Move first tags to end of release title",
        kind: SettingKind::Checkbox,
        help: "",
        required: false,
        default: "false",
    },
    Setting {
        name: "moveAllTagsToEndOfReleaseTitle",
        label: "Move all tags to end of release title",
        kind: SettingKind::Checkbox,
        help: "",
        required: false,
        default: "false",
    },
];

pub const SPEC: Spec = Spec {
    id: "rutracker",
    name: "RuTracker.org",
    implementation: "RuTracker",
    description: "RuTracker.org is a RUSSIAN Semi-Private site with a thriving file-sharing community",
    language: "ru-RU",
    // rutracker.nl is a legacy address since Prowlarr's commit of 2026-11-28 (67d2bfd4e7, "Drop
    // .nl domain"): an indexer saved there searches at rutracker.org.
    links: &["https://rutracker.org/", "https://rutracker.net/"],
    legacy: &["https://rutracker.nl/"],
    privacy: Privacy::SemiPrivate,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-login-first",
        "native-5xx-asked-again",
        "native-force-save",
        "native-add-empty",
        "rows-left-out",
        "rutracker-failing-list-no-login",
        "rutracker-utf8-page",
        "rutracker-categories-2026-11",
    ],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Least time between two requests: Prowlarr's default (RuTracker sets none of its own).
pub const SPACING: Duration = Duration::from_secs(2);

const PAGE: u32 = 100;

/// The forums one search request names at most (the site's limit, Prowlarr's chunks).
const FORUMS_PER_REQUEST: usize = 200;

/// What a page holds when the session is the site's.
const LOGGED_IN: &str = "id=\"logged-in-username\"";

/// Redirects followed for one request, as .NET's client allows.
const MAX_REDIRECTS: u32 = 5;

#[derive(Debug)]
pub struct RuTracker {
    pub(crate) base: String,
    username: String,
    password: String,
    strip_russian: bool,
    magnets: bool,
    add_rus: bool,
    move_first: bool,
    move_all: bool,
    pub(crate) caps: Caps,
}

impl RuTracker {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> RuTracker {
        let mappings = categories::CATEGORIES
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
            raw_search: true,
            ..Caps::default()
        };
        let on = |n: &str| get(n) == "true";
        RuTracker {
            base,
            username: get("username").to_string(),
            password: get("password").to_string(),
            strip_russian: on("russianLetters"),
            magnets: on("useMagnetLinks"),
            add_rus: on("addRussianToTitle"),
            move_first: on("moveFirstTagsToEndOfReleaseTitle"),
            move_all: on("moveAllTagsToEndOfReleaseTitle"),
            caps,
        }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        let mut s = vec![self.username.as_str(), self.password.as_str()];
        s.retain(|x| !x.trim().is_empty());
        s
    }

    /// The search's addresses, one per 200 forums (one without forums when no category was
    /// asked); none when the site is not asked (a parameter the caps lack, categories the site
    /// has none of).
    pub fn search_urls(&self, q: &Query) -> Vec<String> {
        if self.caps.answers_empty(q) {
            return Vec::new();
        }
        // Trimmed, not sanitized (observed `spaces`, `q-punct-ends`: `!Show!` sent `%Show%`).
        let term = net_trim(q.q.as_deref().unwrap_or(""));
        let season = if q.kind == SearchType::Tv {
            q.season.as_deref().and_then(|s| s.trim().parse::<i32>().ok()).unwrap_or(0)
        } else {
            0
        };
        let mut nm = String::new();
        if !term.is_empty() {
            nm = wildcards(term);
            if season != 0 {
                nm.push_str(&format!(" ТВ | Сезон: {season}"));
            }
        }
        let url = |forums: Option<&[String]>| {
            let mut url = format!("{}forum/tracker.php?", self.base);
            push_pair(&mut url, "nm", &nm);
            if let Some(f) = forums {
                push_pair(&mut url, "f", &f.join(","));
            }
            url
        };
        if q.categories.is_empty() {
            return vec![url(None)];
        }
        let forums = self.caps.map.tracker_categories(&q.categories);
        forums.chunks(FORUMS_PER_REQUEST).map(|c| url(Some(c))).collect()
    }

    pub(crate) fn search<'a>(&'a self, session: &'a mut Session, query: &Query, _clock: Clock<'a>) -> SearchRun<'a> {
        let urls = self.search_urls(query);
        let state = match urls.first() {
            None => State::Finished,
            Some(_) if session.is_empty() => State::LoginDue,
            Some(_) => State::List,
        };
        SearchRun {
            t: self,
            session,
            url: urls.first().cloned().unwrap_or_default(),
            urls,
            next: 0,
            hops: 0,
            state,
            logged_in: false,
            login: Session::new(),
            rows: Vec::new(),
            tally: Rows::default(),
            result: None,
            categories: query.categories.clone(),
        }
    }

    pub(crate) fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> GrabRun<'a> {
        let topic = link.contains("viewtopic.php?t=");
        GrabRun { session, url: link.to_string(), hops: 0, topic, waiting: false, result: None }
    }

    /// The login form, in windows-1251, without cookies.
    fn login_request(&self) -> Request {
        let cp1251 = dredgr_engine::encoding::lookup("windows-1251").expect("windows-1251 is known");
        let mut body = String::new();
        for (k, v) in [
            ("login_username", self.username.as_str()),
            ("login_password", self.password.as_str()),
            ("login", "Login"),
            ("redirect", "index.php"),
        ] {
            if !body.is_empty() {
                body.push('&');
            }
            body.push_str(k);
            body.push('=');
            cp1251.push_url_encoded(v, &mut body);
        }
        let url = format!("{}forum/login.php", self.base);
        let headers = vec![
            ("Content-Type".to_string(), "application/x-www-form-urlencoded".to_string()),
            ("Referer".to_string(), url.clone()),
        ];
        Request { method: Method::Post, url, headers, body: Some(body) }
    }
}

/// The term as the site's search takes it: every run of characters other than `a-zA-Z`,
/// `а-яА-ЯёЁ` and `0-9` one `%` (Prowlarr's `[^a-zA-Zа-яА-ЯёЁ0-9]+`).
fn wildcards(term: &str) -> String {
    let kept = |c: char| {
        c.is_ascii_alphanumeric() || ('а'..='я').contains(&c) || ('А'..='Я').contains(&c) || c == 'ё' || c == 'Ё'
    };
    let mut out = String::with_capacity(term.len());
    let mut run = false;
    for c in term.chars() {
        if kept(c) {
            out.push(c);
            run = false;
        } else if !run {
            out.push('%');
            run = true;
        }
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    LoginDue,
    LoginWait,
    LoginFollow,
    List,
    ListWait,
    Finished,
}

/// A RuTracker search in progress.
pub struct SearchRun<'a> {
    t: &'a RuTracker,
    session: &'a mut Session,
    /// One per [`FORUMS_PER_REQUEST`] forums.
    urls: Vec<String>,
    /// The request asked now (an index of `urls`).
    next: usize,
    /// The address asked now (a request, the login or a redirect of it).
    url: String,
    hops: u32,
    state: State,
    /// A login ran (or was adopted) in this search: answers are read as they come.
    logged_in: bool,
    /// The login's cookies so far.
    login: Session,
    rows: Vec<(Release, u64)>,
    tally: Rows,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::LoginDue => {
                self.state = State::LoginWait;
                self.login = Session::new();
                self.hops = 0;
                let r = self.t.login_request();
                self.url = r.url.clone();
                Step::Request(r)
            }
            State::LoginFollow => {
                self.state = State::LoginWait;
                let headers = self.login.header().map(|c| vec![("Cookie".to_string(), c)]).unwrap_or_default();
                Step::Request(Request { method: Method::Get, url: self.url.clone(), headers, body: None })
            }
            State::List => {
                self.state = State::ListWait;
                let mut headers = vec![("Accept".to_string(), "text/html".to_string())];
                headers.extend(self.session.header().map(|c| ("Cookie".to_string(), c)));
                Step::Request(Request { method: Method::Get, url: self.url.clone(), headers, body: None })
            }
            State::Finished => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::LoginWait | State::ListWait => panic!("RuTracker: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        match self.state {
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
                    self.state = State::LoginFollow;
                    return;
                }
                if resp.status >= 400 {
                    return self.finish(Err(SearchError::Login(LoginError::Status(resp.status))));
                }
                let page = text(&resp);
                if !page.contains(LOGGED_IN) {
                    let doc = Document::parse(&page);
                    let message =
                        selectors().error.select_first(&doc, DOCUMENT).map(|n| net_trim(&doc.text(n)).to_string());
                    return self.finish(Err(SearchError::Login(LoginError::Rejected(
                        message.unwrap_or_else(|| "RuTracker Auth Failed".into()),
                    ))));
                }
                *self.session = std::mem::take(&mut self.login);
                self.logged_in = true;
                self.url = self.urls.get(self.next).cloned().unwrap_or_default();
                self.state = State::List;
            }
            State::ListWait => {
                let page = text(&resp);
                // An answer without the user's name: the session is gone, logged in and asked
                // again; not for a 429 or 5xx (EXPLAINED `rutracker-failing-list-no-login`).
                if !page.contains(LOGGED_IN) && !self.logged_in && !matches!(resp.status, 429 | 500..=599) {
                    self.session.clear();
                    self.state = State::LoginDue;
                    return;
                }
                if matches!(resp.status, 429 | 500..=599) {
                    return self.finish(Err(SearchError::Status(resp.status)));
                }
                // Any other answer is read; a redirect's is empty (not followed, as Prowlarr).
                if let Err(e) = read(self.t, &page, &mut self.tally, &mut self.rows) {
                    return self.finish(Err(e));
                }
                self.next += 1;
                match self.urls.get(self.next) {
                    Some(url) => {
                        self.url = url.clone();
                        self.state = State::List;
                    }
                    None => self.end(),
                }
            }
            _ => panic!("RuTracker: an answer nobody asked for"),
        }
    }

    /// The rows of every request, newest first (a stable sort, as Prowlarr's), those of the
    /// categories asked.
    fn end(&mut self) {
        let mut rows = std::mem::take(&mut self.rows);
        rows.sort_by_key(|r| std::cmp::Reverse(r.0.published.0));
        let mut releases = Releases::default();
        releases.reserve(rows.len(), 256);
        for (release, peers) in rows {
            if dredgr_engine::categories::wanted(&release.categories, &self.categories) {
                releases.push_with_peers(&release, Some(peers));
            }
        }
        // A topic listed twice is given once (observed `same-row-twice`).
        releases.dedup_by_guid();
        let tally = std::mem::take(&mut self.tally);
        let r = tally.end(releases);
        self.finish(r);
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
        assert_eq!(self.state, State::LoginDue, "RuTracker: adopt_session without a login due");
        *self.session = session;
        self.logged_in = true;
        self.url = self.urls.get(self.next).cloned().unwrap_or_default();
        self.state = State::List;
    }

    pub fn session(&self) -> &Session {
        self.session
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// A page's text: windows-1251, unless it says it is UTF-8 and is (EXPLAINED
/// `rutracker-utf8-page`: Prowlarr reads it as windows-1251 whatever it says).
fn text(resp: &Response) -> String {
    let cp1251 = dredgr_engine::encoding::lookup("windows-1251").expect("windows-1251 is known");
    cp1251.page(&resp.body, resp.header("content-type")).into_owned()
}

/// Where a redirect answer sends the request, if it is one.
pub(crate) fn redirect(from: &str, resp: &Response) -> Option<String> {
    if !matches!(resp.status, 301 | 302 | 303 | 307 | 308) {
        return None;
    }
    let location = resp.header("location").map(str::trim).filter(|l| !l.is_empty())?;
    Some(dredgr_engine::release::resolve_url(from, location))
}

struct Selectors {
    rows: Selector,
    dl: Selector,
    title: Selector,
    forum: Selector,
    size: Selector,
    seeders: Selector,
    bold: Selector,
    leechers: Selector,
    grabs: Selector,
    date: Selector,
    error: Selector,
    magnet: Selector,
}

fn selectors() -> &'static Selectors {
    static S: std::sync::OnceLock<Selectors> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let s = |t: &str| Selector::new(t).expect("RuTracker's selectors compile");
        Selectors {
            rows: s("table#tor-tbl > tbody > tr"),
            dl: s("td.tor-size > a.tr-dl"),
            title: s("td.t-title-col > div.t-title > a.tLink"),
            forum: s("td.f-name-col > div.f-name > a"),
            size: s("td.tor-size"),
            seeders: s("td:nth-child(7)"),
            bold: s("b"),
            leechers: s("td:nth-child(8)"),
            grabs: s("td:nth-child(9)"),
            date: s("td:nth-child(10)"),
            error: s("h4.warnColor1.tCenter.mrg_16, div.msg-main"),
            magnet: s("table.attach a.magnet-link[href^=\"magnet:?\"]"),
        }
    })
}

/// .NET's `string.Trim()`: white space as .NET has it, both ends.
pub(crate) fn net_trim(s: &str) -> &str {
    s.trim_matches(char::is_whitespace)
}

/// A page's rows, appended to `out` with their peers.
fn read(t: &RuTracker, text: &str, tally: &mut Rows, out: &mut Vec<(Release, u64)>) -> Result<(), SearchError> {
    let sel = selectors();
    let doc = Document::parse(text);
    for row in sel.rows.select_all(&doc, DOCUMENT) {
        // A row without its file: awaiting moderation, or the "nothing found" row.
        let Some(dl) = sel.dl.select_first(&doc, row) else { continue };
        let Some(made) = tally.count(row_release(t, &doc, row, dl))? else { continue };
        // A title the parser leaves empty is not given (Prowlarr's "No title provided").
        if made.0.title.trim().is_empty() {
            continue;
        }
        out.push(made);
    }
    Ok(())
}

/// A count as Prowlarr's `CoerceInt` reads it.
fn count(text: &str, what: &str) -> Result<i64, SearchError> {
    dredgr_engine::release::parse_count(text)
        .map(|n| n as i64)
        .map_err(|e| SearchError::Row(format!("{what} {text:?}: {e}")))
}

/// A row's release and its peers.
fn row_release(t: &RuTracker, doc: &Document, row: NodeId, dl: NodeId) -> Result<(Release, u64), SearchError> {
    let sel = selectors();
    let bad = |m: &str| SearchError::Row(m.to_string());
    let link = sel.title.select_first(doc, row).ok_or_else(|| bad("a row without its title link (a.tLink)"))?;
    let details = format!("{}forum/{}", t.base, doc.attr(link, "href").unwrap_or(""));
    let download = format!("{}forum/{}", t.base, doc.attr(dl, "href").unwrap_or(""));
    let title = net_trim(&doc.text(link)).to_string();
    // A forum link without `f=` cannot be read (Prowlarr fails the search, `forum-no-f`); a row
    // without a forum link has no category and is not given (`forum-no-href`, `forum-no-cell`).
    let categories = match sel.forum.select_first(doc, row).and_then(|a| doc.attr(a, "href")) {
        Some(href) => {
            let forum = query_argument(href, "f").ok_or_else(|| bad("a row whose forum link has no f="))?;
            t.caps.map.release_categories(&forum)
        }
        None => Vec::new(),
    };
    let size = sel
        .size
        .select_first(doc, row)
        .and_then(|n| doc.attr(n, "data-ts_text"))
        .ok_or_else(|| bad("a row without its size (data-ts_text)"))?;
    let size = dredgr_engine::release::parse_size(size).map_err(|e| SearchError::Row(e.to_string()))?;
    let seeders = match sel.seeders.select_first(doc, row) {
        Some(cell) if !doc.text(cell).contains("дн") => {
            let b = sel.bold.select_first(doc, cell).ok_or_else(|| bad("a row whose seeders are not in a b"))?;
            let text = doc.text(b);
            if text.trim().is_empty() { 0 } else { count(&text, "seeders")? }
        }
        _ => 0,
    };
    let leechers = sel.leechers.select_first(doc, row).ok_or_else(|| bad("a row without its leechers"))?;
    let leechers = count(&doc.text(leechers), "leechers")?;
    let grabs = sel.grabs.select_first(doc, row).ok_or_else(|| bad("a row without its grabs"))?;
    let grabs = count(&doc.text(grabs), "grabs")?;
    let date = sel
        .date
        .select_first(doc, row)
        .and_then(|n| doc.attr(n, "data-ts_text"))
        .ok_or_else(|| bad("a row without its date (data-ts_text)"))?;
    let published = crate::lenient::parse_int64(date)
        .and_then(crate::redacted::in_years)
        .ok_or_else(|| bad(&format!("the date {date:?} is not seconds since 1970")))?;
    let title_parsed = parse_title(&title, &categories, t.strip_russian, t.move_first, t.move_all, t.add_rus)
        .map_err(|e| SearchError::Row(format!("the title {title:?}: {e}")))?;
    let release = Release {
        title: title_parsed,
        guid: Some(details.clone()),
        details: Some(details.clone()),
        download: Some(if t.magnets { details } else { download }),
        categories,
        size: Some(size),
        grabs: Some(u64::try_from(grabs).unwrap_or(0)),
        seeders: Some(u64::try_from(seeders).unwrap_or(0)),
        published,
        download_volume_factor: Some(1.0),
        upload_volume_factor: Some(1.0),
        minimum_ratio: Some(1.0),
        minimum_seed_time: Some(0),
        description: Some(title),
        ..Release::default()
    };
    Ok((release, u64::try_from(seeders + leechers).unwrap_or(0)))
}

/// A query argument of a link (`tracker.php?f=189`): the first value of `name` in the query
/// (observed `forum-second-f`: `f=189&f=33` is 189); none when the link has no query or no such
/// argument.
pub(crate) fn query_argument(href: &str, name: &str) -> Option<String> {
    let query = href.split_once('?')?.1.split('#').next().unwrap_or("");
    query
        .split('&')
        .map(|p| p.split_once('=').unwrap_or((p, "")))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| dredgr_engine::filter::url_decode(v).into_owned())
}

/// The title parser's regular expressions and their replacements, in order.
struct TitleRules {
    dashes: (Regex, Replacement),
    double_4k: (Regex, Replacement),
    tv: Vec<(Regex, Replacement)>,
    blu_ray: (Regex, Replacement),
    video: Vec<(Regex, Replacement)>,
    strip_russian: (Regex, Replacement),
    always: Vec<(Regex, Replacement)>,
    spaces: (Regex, Replacement),
}

fn rules() -> &'static TitleRules {
    static R: std::sync::OnceLock<TitleRules> = std::sync::OnceLock::new();
    R.get_or_init(|| {
        let r = |p: &str, with: &str| {
            let re = Regex::new(p).unwrap_or_else(|e| panic!("RuTracker's title rule: {e}"));
            let rep = Replacement::new(with, &re);
            (re, rep)
        };
        TitleRules {
            dashes: r(r"\p{Pd}", "-"),
            double_4k: r(r"(?i)\b(2160p), 4K\b", "$1"),
            tv: vec![
                r(r"\s(\d+),(\d+)", " $1-$2"),
                r(r"(?i)([\s-])Х+([\s\)\]])", "$1XX$2"),
                r(r"(?i)Сезон\s*[:]*\s+(\d+).+(?:Серии|Эпизод|Выпуски)+\s*[:]*\s+(\d+(?:-\d+)?)\s*из\s*([\w?])", "S$1E$2 of $3"),
                r(r"(?i)Сезон\s*[:]*\s+(\d+).+(?:Серии|Эпизод|Выпуски)+\s*[:]*\s+(\d+(?:-\d+)?)", "S$1E$2"),
                r(r"(?i)Сезон\s*[:]*\s+(\d+(?:-\d+)?)", "S$1"),
                r(r"(?i)(?:Серии|Эпизод|Выпуски)+\s*[:]*\s+(\d+(?:-\d+)?)\s*из\s*([\w?])", "E$1 of $2"),
                r(r"(?i)(?:Серии|Эпизод|Выпуски)+\s*[:]*\s+(\d+(?:-\d+)?)", "E$1"),
                r(r"(?i)ТВ[-]*(?:(\d+))", "S$1"),
                r(r"(?i)\[(\d+(\+\d+)?)\s+из\s+(\d+(\+\d+)?)\]", "E$1 of $3"),
            ],
            blu_ray: r(r"(?i)\bBlu-ray Disc\b", "BR-DISK"),
            video: vec![
                r(r"(?i)(\([\p{IsCyrillic}\W]+)(?:\s/\s(.+?))?\)", ""),
                r(r"((?:\dx\s)?(?:[A-Z])?VO\s\(.+?\))", ""),
                r(r"(.*)(.R5.)(.*)", "$1"),
                r(r"(\bSub\b[^+]*\b|\b[\+]*Sub[\+]*\b)", ""),
            ],
            strip_russian: r(r"(?i)(\([\p{IsCyrillic}\W]+\))|(^[\p{IsCyrillic}\W\d]+\/ )|([\p{IsCyrillic} \-]+,+)|([\p{IsCyrillic}]+)", ""),
            always: vec![
                r(r"(?i)\b-Rip\b", "Rip"),
                r(r"(?i)\bHDTVRip\b", "HDTV"),
                r(r"(?i)\bWEB-DLRip\b", "WEB-DL"),
                r(r"(?i)\bWEBDLRip\b", "WEB-DL"),
                r(r"(?i)\bWEBDL\b", "WEB-DL"),
                r(r"(?i)\bКураж-Бамбей\b", "kurazh"),
                r(r"\(\s*\/\s*", "("),
                r(r"\s*\/\s*\)", ")"),
                r(r"[\[\(]\s*[\)\]]", ""),
                r(r"\s+\+(?:\s+\+)+\s+", " + "),
            ],
            spaces: r(r"\s+", " "),
        }
    })
}

pub(crate) fn apply(title: String, rule: &(Regex, Replacement)) -> Result<String, String> {
    match rule.0.replace_all(&title, &rule.1) {
        Ok(std::borrow::Cow::Borrowed(_)) => Ok(title),
        Ok(std::borrow::Cow::Owned(s)) => Ok(s),
        Err(e) => Err(e.to_string()),
    }
}

/// A title as Prowlarr's `RuTrackerTitleParser` makes it, for a release of `categories`: dashes
/// as `-`; for TV the Russian season and episode words as `S..E.. of ..`; for movies
/// `Blu-ray Disc` as `BR-DISK`; for both the director, voice-over credits, `R5` and the subtitles'
/// languages cut; ` RUS` added for both with `add_rus` (always: Prowlarr's test for a `RUS`
/// already there never matches, its `\b` being a backspace); the Russian letters stripped; the
/// tags moved; the rip names and the punctuation tidied.
pub fn parse_title(
    title: &str,
    categories: &[u32],
    strip_russian: bool,
    move_first: bool,
    move_all: bool,
    add_rus: bool,
) -> Result<String, String> {
    let r = rules();
    let tv = categories.iter().any(|&c| (5000..6000).contains(&c));
    let movie = categories.iter().any(|&c| (2000..3000).contains(&c));
    let mut t = apply(title.to_string(), &r.dashes)?;
    t = apply(t, &r.double_4k)?;
    if tv {
        for rule in &r.tv {
            t = apply(t, rule)?;
        }
    } else if movie {
        t = apply(t, &r.blu_ray)?;
    }
    if tv || movie {
        for rule in &r.video {
            t = apply(t, rule)?;
        }
        if add_rus {
            t.push_str(" RUS");
        }
    }
    if strip_russian {
        t = apply(t, &r.strip_russian)?;
        t = t.trim_matches([' ', '-']).to_string();
    }
    if move_all {
        t = move_all_tags(&t);
    } else if move_first {
        t = move_first_tags(&t)?;
    }
    for rule in &r.always {
        t = apply(t, rule)?;
    }
    t = t.trim_matches([' ', '&', ',', '.', '!', '?', '+', '-', '_', '|', '/', '\\', ':']).to_string();
    t = apply(t, &r.spaces)?;
    Ok(net_trim(&t).to_string())
}

/// The tags of `text` opened by `open` and closed by `close`, nested ones inside: from each
/// opener left to right, the first closer at its own depth ends the tag; an opener never closed
/// is skipped (Prowlarr's balancing-group patterns). Each tag with its start in UTF-16 units.
fn tags(text: &str, open: char, close: char) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].1 != open {
            i += 1;
            continue;
        }
        let mut depth = 0usize;
        let mut end = None;
        for (j, &(_, c)) in chars.iter().enumerate().skip(i + 1) {
            if c == open {
                depth += 1;
            } else if c == close {
                if depth == 0 {
                    end = Some(j);
                    break;
                }
                depth -= 1;
            }
        }
        match end {
            Some(j) => {
                let from = chars[i].0;
                let to = chars[j].0 + close.len_utf8();
                out.push((utf16_len(&text[..from]), &text[from..to]));
                i = j + 1;
            }
            None => i += 1,
        }
    }
    out
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// .NET's `string.Trim()` of an owned text.
fn trimmed(s: String) -> String {
    net_trim(&s).to_string()
}

/// Prowlarr's `MoveAllTagsToEndOfReleaseTitle`: every `(..)` tag of the title, then every `[..]`
/// tag (both found in the title as given), each removed wherever it occurs and put at the end.
fn move_all_tags(input: &str) -> String {
    let mut output = input.to_string();
    for (open, close) in [('(', ')'), ('[', ']')] {
        for (_, tag) in tags(input, open, close) {
            output = trimmed(format!("{} {tag}", output.replace(tag, "")));
        }
    }
    trimmed(output)
}

/// Prowlarr's `MoveFirstTagsToEndOfReleaseTitle`: the `(..)` tags, then the `[..]` tags, that
/// start the title (white space between them allowed) moved to its end in order; as Prowlarr, the
/// tags are found in the title as it was before the pass and the text between them is read from
/// the title as it is now. Fails where Prowlarr's `Substring` throws.
pub(crate) fn move_first_tags(input: &str) -> Result<String, String> {
    let mut output = input.to_string();
    for (open, close) in [('(', ')'), ('[', ']')] {
        let before = output.clone();
        let mut expected = 0usize;
        for (index, tag) in tags(&before, open, close) {
            if index > expected {
                let units: Vec<u16> = output.encode_utf16().collect();
                let between = units
                    .get(expected..index)
                    .ok_or_else(|| "a tag beyond the title's end (Prowlarr's Substring throws)".to_string())?;
                if String::from_utf16_lossy(between).chars().all(char::is_whitespace) {
                    expected = index;
                } else {
                    break;
                }
            }
            output = trimmed(format!("{} {tag}", output.replacen(tag, "", 1)));
            expected += utf16_len(tag);
        }
    }
    Ok(trimmed(output))
}

/// A RuTracker grab: the file with the session's cookies, redirects followed; with magnet links
/// the topic's page and its magnet link.
pub struct GrabRun<'a> {
    session: &'a mut Session,
    url: String,
    hops: u32,
    /// The topic's page is asked now (magnet links).
    topic: bool,
    waiting: bool,
    result: Option<Result<Grabbed, SearchError>>,
}

impl GrabRun<'_> {
    pub fn step(&mut self) -> Step {
        assert!(!self.waiting, "RuTracker: stepped while an answer is owed");
        match self.result.take() {
            None => {
                self.waiting = true;
                let mut headers = self.session.header().map(|c| vec![("Cookie".to_string(), c)]).unwrap_or_default();
                if self.topic {
                    headers.push(("Accept".to_string(), "text/html".to_string()));
                }
                Step::Request(Request { method: Method::Get, url: self.url.clone(), headers, body: None })
            }
            Some(Ok(g)) => Step::Done(Ok(Outcome { releases: Releases::default(), grabbed: Some(g), unread: None })),
            Some(Err(e)) => Step::Done(Err(e)),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert!(self.waiting, "RuTracker: an answer nobody asked for");
        self.waiting = false;
        if self.topic {
            if let Some(to) = redirect(&self.url, &resp)
                && self.hops < MAX_REDIRECTS
            {
                self.hops += 1;
                self.url = to;
                return;
            }
            // None of the topic page's failures backs the indexer off (observed `magnet-404`,
            // `magnet-500`, `magnet-none`).
            if !(200..=299).contains(&resp.status) {
                self.result = Some(Err(SearchError::NoLink(format!("the topic's page answered HTTP {}", resp.status))));
                return;
            }
            let page = text(&resp);
            let doc = Document::parse(&page);
            let magnet = selectors().magnet.select_first(&doc, DOCUMENT).and_then(|n| doc.attr(n, "href"));
            self.result = Some(match magnet {
                Some(m) => Ok(Grabbed::Magnet(m.to_string())),
                None => Err(SearchError::NoLink(format!("Failed to fetch magnet link from {}", self.url))),
            });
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
    use super::*;

    fn rt(settings: &[(&str, &str)]) -> RuTracker {
        RuTracker::new("https://rutracker.org/".into(), |n| {
            settings.iter().find(|(k, _)| *k == n).map_or("", |(_, v)| v)
        })
    }

    fn q(kind: SearchType, term: Option<&str>) -> Query {
        Query { kind, q: term.map(str::to_string), ..Query::default() }
    }

    /// The terms as Prowlarr sent them (golden `native/rutracker.json`, `modes-*`, `cats-b`).
    #[test]
    fn searches_are_prowlarrs() {
        let t = rt(&[]);
        let nm = |kind: SearchType, term: &str, season: Option<&str>| {
            let mut query = q(kind, Some(term));
            query.season = season.map(str::to_string);
            t.search_urls(&query).remove(0).split_once("?nm=").expect("nm").1.to_string()
        };
        assert_eq!(nm(SearchType::Search, "  lead  and   trail  ", None), "lead%25and%25trail");
        assert_eq!(nm(SearchType::Search, "!Show!", None), "%25Show%25");
        assert_eq!(
            nm(SearchType::Search, "Café & co +1 \"quoted\" a’b–c 100% (x) [y]", None),
            "Caf%25co%251%25quoted%25a%25b%25c%25100%25x%25y%25"
        );
        assert_eq!(
            nm(SearchType::Search, "Україна їжак ґ", None),
            "%D0%A3%D0%BA%D1%80%D0%B0%25%D0%BD%D0%B0%25%D0%B6%D0%B0%D0%BA%25"
        );
        assert_eq!(
            nm(SearchType::Tv, "Breaking Bad", Some("2")),
            "Breaking%25Bad+%D0%A2%D0%92+%7C+%D0%A1%D0%B5%D0%B7%D0%BE%D0%BD%3A+2"
        );
        assert_eq!(nm(SearchType::Tv, "Show", Some("0")), "Show");
        assert_eq!(nm(SearchType::Tv, " ", Some("3")), "");
        let mut audio = q(SearchType::Music, Some("Verdi"));
        audio.categories = vec![3000];
        assert_eq!(t.search_urls(&audio).len(), 3, "423 forums, 200 a request");
        let mut two = q(SearchType::Search, Some("x"));
        two.categories = vec![100_189, 2045];
        assert_eq!(
            t.search_urls(&two),
            vec![
                "https://rutracker.org/forum/tracker.php?nm=x&f=718%2C775%2C1457%2C1940%2C272%2C271%2C84%2C189"
                    .to_string()
            ]
        );
        two.categories = vec![6000];
        assert!(t.search_urls(&two).is_empty(), "no forum of the category: not asked");
    }

    /// Forums whose ids the site gave to new forums, as Prowlarr's commit of 2026-11-29 maps
    /// them (EXPLAINED `rutracker-categories-2026-11`), and the legacy address.
    #[test]
    fn forums_are_the_sites_current_ones() {
        let t = rt(&[]);
        let cats = |forum: &str| t.caps.map.release_categories(forum);
        // 1171 was a show's forum (TV/SD), now series in UHD; 1311 an Olympics' forum (TV/Sport),
        // now the 2022 games' biathlon (TV/Other); 2147 the 2026 football World Cup's final tournament.
        assert_eq!(cats("1171"), [5045, custom_id("1171")]);
        assert_eq!(cats("1311"), [5050, custom_id("1311")]);
        assert_eq!(cats("2147"), [5060, custom_id("2147")]);
        assert_eq!(cats("1396"), [3000, custom_id("1396")]);
        // Gone from the site: 893 (Japanese cartoons), 2406, 2315.
        for gone in ["893", "2406", "2315"] {
            assert_eq!(cats(gone), Vec::<u32>::new(), "{gone}");
        }
        assert_eq!(categories::CATEGORIES.len(), 1325);
        let mut ids: Vec<&str> = categories::CATEGORIES.iter().map(|c| c.0).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 1325, "a forum id twice");
        assert!(
            categories::CATEGORIES.iter().all(|c| c.2.starts_with("|- ") || !c.2.contains('|')),
            "a name with a stray prefix"
        );
        assert_eq!(
            dredgr_engine::definition::current_link("https://rutracker.nl/", SPEC.links, SPEC.legacy),
            "https://rutracker.org/"
        );
    }

    /// Titles as Prowlarr made them (golden `native/rutracker.json`, `rows`, `russian-letters`,
    /// `add-rus`, `tags-move-*`).
    #[test]
    fn titles_are_prowlarrs() {
        let tv = [5020, 100_189];
        let anime = [5070, 100_033];
        let movie = [2010, 100_007];
        let p = |title: &str, cats: &[u32]| parse_title(title, cats, false, false, false, false).expect("parses");
        assert_eq!(
            p(
                "Во все тяжкие / Breaking Bad / Сезон: 1-5 / Серии: 1-62 из 62 (Винс Гиллиган / Vince Gilligan) [2008, США, драма, BDRip 1080p] MVO (Кураж-Бамбей) + Original + Sub (Rus, Eng)",
                &tv
            ),
            "Во все тяжкие / Breaking Bad / S1E1-62 of 62 [2008, США, драма, BDRip 1080p] MVO + Original + )"
        );
        assert_eq!(
            p(
                "Игра престолов / Game of Thrones / Сезон: 8 / Серии: 1-6 из 6 (Дэвид Наттер) [2019, США, WEB-DLRip] Dub",
                &tv
            ),
            "Игра престолов / Game of Thrones / S8E1-6 of 6 [2019, США, WEB-DL] Dub"
        );
        assert_eq!(p("Офис / The Office / ТВ-3 [2007, США, HDTVRip]", &tv), "Офис / The Office / S3 [2007, США, HDTV]");
        assert_eq!(
            p("Сериал (Режиссёр-постановщик / Director Name) / Сезон: 2 / Серии: 1-10 из ? [2020, США]", &tv),
            "Сериал / S2E1-10 of ? [2020, США]"
        );
        assert_eq!(
            p("Наруто / Naruto [ТВ-1] [220 из 220] [2002, Япония, DVDRip]", &anime),
            "Наруто / Naruto [S1] E220 of 220 [2002, Япония, DVDRip]"
        );
        let inception = "Начало / Inception (Кристофер Нолан / Christopher Nolan) [2010, США, Blu-ray Disc 1080p] Dub + Sub Rus, Eng";
        assert_eq!(p(inception, &movie), "Начало / Inception [2010, США, BR-DISK 1080p] Dub");
        assert_eq!(
            parse_title(inception, &movie, true, false, false, false).expect("parses"),
            "Inception [2010, BR-DISK 1080p] Dub"
        );
        assert_eq!(
            parse_title("Ёлки / Yolki [2010, Россія, і, WEBRip]", &movie, true, false, false, false).expect("parses"),
            "Yolki [2010, WEBRip]"
        );
        assert_eq!(
            parse_title("Фильм / Movie [2005, DVD9] AVO (Гаврилов)", &[2070, 100_093], false, false, false, true)
                .expect("parses"),
            "Фильм / Movie [2005, DVD9] AVO RUS"
        );
    }

    /// The tags moved as Prowlarr moved them (golden `tags-move-first`, `tags-move-all`).
    #[test]
    fn tags_move_as_prowlarrs() {
        let movie = [2010, 100_007];
        assert_eq!(tags("a (b (c)) (d", '(', ')'), vec![(2, "(b (c))")]);
        let first = |title: &str, cats: &[u32]| parse_title(title, cats, false, true, false, false).expect("parses");
        assert_eq!(
            first("[Фильм] (Старое) Кино / Movie (Режиссёр / Director) [2001, (США), WEB-DL 1080p] [Extended]", &movie),
            "[2001, , WEB-DL 1080p] [Extended] [Фильм]"
        );
        assert_eq!(
            first("[A] [B] Show (x) / Сезон: 2 [2021] [A]", &[5020, 100_189]),
            "Show (x) / S2 [2021] [A] [A] [B]"
        );
        let all = parse_title(
            "Кино / Movie [2002, [вложенные] теги, BDRip] (Дубляж (студия)) [Rus]",
            &movie,
            false,
            false,
            true,
            false,
        )
        .expect("parses");
        assert_eq!(all, "Кино / Movie [2002, [вложенные] теги, BDRip] [Rus]");
    }
}
