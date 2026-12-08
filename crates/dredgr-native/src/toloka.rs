//! Toloka.to, whose protocol Prowlarr 2.7.0.5723's `Indexers/Definitions/Toloka.cs`
//! speaks (read as data, the custom-code rule); no page of the site could be read without an
//! account. Checked against Prowlarr in the mock: goldens `native/toloka.json` and
//! `toloka-clock.json` (`cargo xt compare native toloka`), replayed by
//! `compare_native::replay`.
//!
//! - Login: `POST <base>login.php` with `username`, `password`, `autologin=on`, `ssl=on`,
//!   `redirect=`, `login=Вхід`, `Referer` the login page, no cookies, redirects followed with the
//!   cookies they set; an answer without `logout=true` is refused with the first text of the
//!   page's `table.forumline table span.gen`.
//! - Search: `GET <base>tracker.php?o=1&s=2&nm=<term>[&sds=1][&f[]=<id>...]`, redirects not
//!   followed: the term sanitized, a TV season ` Сезон <n>` after it, each `-` a space; the
//!   forums of the categories asked. An answer without `logout=true` logs in and is asked again.
//! - Answer (UTF-8): `table.forumline > tbody > tr[class*=prow]` read by column, a row without
//!   its file link skipped; the forum (`f=`) its category, the title through Prowlarr's Toloka
//!   title parser ([`parse_title`]), size, seeders, leechers, grabs, the date's text; a gold,
//!   authors', silver or bronze image the download factor; in the page's order.
//! - Grab: the list's `download.php?id=<n>` with the session.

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

use crate::rutracker::{apply, move_first_tags, net_trim, query_argument, redirect};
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
        help: "Search Freeleech torrents only",
        required: false,
        default: "false",
    },
    Setting {
        name: "stripCyrillicLetters",
        label: "Strip Cyrillic Letters",
        kind: SettingKind::Checkbox,
        help: "",
        required: false,
        default: "true",
    },
];

pub const SPEC: Spec = Spec {
    id: "toloka",
    name: "Toloka.to",
    implementation: "Toloka",
    description: "Toloka.to is a Semi-Private Ukrainian torrent site with a thriving file-sharing community",
    language: "uk-UA",
    links: &["https://toloka.to/"],
    legacy: &[],
    privacy: Privacy::SemiPrivate,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-login-first",
        "native-5xx-asked-again",
        "native-force-save",
        "native-add-empty",
        "rows-left-out",
        "toloka-failing-list-no-login",
        "toloka-fuzzy-dates",
    ],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Least time between two requests: Prowlarr's default (Toloka sets none of its own).
pub const SPACING: Duration = Duration::from_secs(2);

const PAGE: u32 = 100;

/// What a page holds when the session is the site's.
const LOGGED_IN: &str = "logout=true";

/// Redirects followed for one request, as .NET's client allows.
const MAX_REDIRECTS: u32 = 5;

#[derive(Debug)]
pub struct Toloka {
    pub(crate) base: String,
    username: String,
    password: String,
    freeleech: bool,
    strip_cyrillic: bool,
    pub(crate) caps: Caps,
}

impl Toloka {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> Toloka {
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
        Toloka {
            base,
            username: get("username").to_string(),
            password: get("password").to_string(),
            freeleech: get("freeleechOnly") == "true",
            // On unless set off (Prowlarr's default).
            strip_cyrillic: get("stripCyrillicLetters") != "false",
            caps,
        }
    }

    /// The categories of a release in `forum`: for every mapping of it, its standard category
    /// and its custom one, as Prowlarr's `MapTrackerCatToNewznab` gives them (observed `rows`:
    /// 137, mapped twice, is `2070,100137,5000,100137`; Cardigann's mapping gives each once).
    fn forum_categories(&self, forum: &str) -> Vec<u32> {
        self.caps
            .map
            .mappings
            .iter()
            .filter(|m| m.tracker == forum)
            .flat_map(|m| [Some(m.standard), m.custom])
            .flatten()
            .collect()
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        let mut s = vec![self.username.as_str(), self.password.as_str()];
        s.retain(|x| !x.trim().is_empty());
        s
    }

    /// The search's address; none when the site is not asked (a parameter the caps lack,
    /// categories the site has none of).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        // Prowlarr's standard dashes and quotes, sanitized, trimmed (observed `q-dashes`,
        // `spaces`); the season after it, the whole not trimmed again (`tv-season-only` sends
        // ` Сезон 3`).
        let mut term = net_trim(&term::sanitized(q.q.as_deref().unwrap_or(""))).to_string();
        if q.kind == SearchType::Tv
            && let Some(season) = q.season.as_deref().and_then(|s| s.trim().parse::<i32>().ok()).filter(|&s| s > 0)
        {
            term.push_str(&format!(" Сезон {season}"));
        }
        let nm = if term.trim().is_empty() { String::new() } else { term.replace('-', " ") };
        let mut url = format!("{}tracker.php?", self.base);
        push_pair(&mut url, "o", "1");
        push_pair(&mut url, "s", "2");
        push_pair(&mut url, "nm", &nm);
        if self.freeleech {
            push_pair(&mut url, "sds", "1");
        }
        for forum in self.caps.map.tracker_categories(&q.categories) {
            push_pair(&mut url, "f[]", &forum);
        }
        Some(url)
    }

    pub(crate) fn search<'a>(&'a self, session: &'a mut Session, query: &Query, clock: Clock<'a>) -> SearchRun<'a> {
        let url = self.search_url(query);
        let state = match url {
            None => State::Finished,
            Some(_) if session.is_empty() => State::LoginDue,
            Some(_) => State::List,
        };
        SearchRun {
            t: self,
            session,
            clock,
            list: url.clone().unwrap_or_default(),
            url: url.unwrap_or_default(),
            hops: 0,
            state,
            logged_in: false,
            login: Session::new(),
            result: None,
            categories: query.categories.clone(),
        }
    }

    pub(crate) fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> GrabRun<'a> {
        GrabRun { session, url: link.to_string(), hops: 0, waiting: false, result: None }
    }

    /// The login form, in UTF-8, without cookies.
    fn login_request(&self) -> Request {
        let mut body = String::new();
        for (k, v) in [
            ("username", self.username.as_str()),
            ("password", self.password.as_str()),
            ("autologin", "on"),
            ("ssl", "on"),
            ("redirect", ""),
            ("login", "Вхід"),
        ] {
            push_pair(&mut body, k, v);
        }
        let url = format!("{}login.php", self.base);
        let headers = vec![
            ("Content-Type".to_string(), "application/x-www-form-urlencoded".to_string()),
            ("Referer".to_string(), url.clone()),
        ];
        Request { method: Method::Post, url, headers, body: Some(body) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    LoginDue,
    LoginWait,
    LoginFollow,
    List,
    ListFollow,
    ListWait,
    Finished,
}

pub struct SearchRun<'a> {
    t: &'a Toloka,
    session: &'a mut Session,
    clock: Clock<'a>,
    /// The search's request.
    list: String,
    /// The address asked now (the search, the login or a redirect of either).
    url: String,
    hops: u32,
    state: State,
    /// A login ran (or was adopted) in this search: the answer is read as it comes.
    logged_in: bool,
    /// The login's cookies so far.
    login: Session,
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
                self.url = self.list.clone();
                self.hops = 0;
                self.list_request()
            }
            State::ListFollow => {
                self.state = State::ListWait;
                self.list_request()
            }
            State::Finished => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::LoginWait | State::ListWait => panic!("Toloka: stepped while an answer is owed"),
        }
    }

    /// The search's request (or a redirect of it) with the session.
    fn list_request(&self) -> Step {
        let mut headers = vec![("Accept".to_string(), "text/html".to_string())];
        headers.extend(self.session.header().map(|c| ("Cookie".to_string(), c)));
        Step::Request(Request { method: Method::Get, url: self.url.clone(), headers, body: None })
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
                    return self.finish(Err(SearchError::Login(LoginError::Rejected(login_message(&page)))));
                }
                *self.session = std::mem::take(&mut self.login);
                self.logged_in = true;
                self.state = State::List;
            }
            State::ListWait => {
                // A redirect is followed (observed `to-elsewhere-logged`: the page it lands on read).
                if let Some(to) = redirect(&self.url, &resp) {
                    if self.hops >= MAX_REDIRECTS {
                        return self.finish(Err(SearchError::Redirects(format!(
                            "the site redirected the search more than {MAX_REDIRECTS} times"
                        ))));
                    }
                    self.hops += 1;
                    self.url = to;
                    self.state = State::ListFollow;
                    return;
                }
                let page = text(&resp);
                // An answer without the logout link: the session is gone, logged in and asked
                // again; not for a 429 or 5xx (EXPLAINED `toloka-failing-list-no-login`).
                if !page.contains(LOGGED_IN) && !self.logged_in && !matches!(resp.status, 429 | 500..=599) {
                    self.session.clear();
                    self.state = State::LoginDue;
                    return;
                }
                if matches!(resp.status, 429 | 500..=599) {
                    return self.finish(Err(SearchError::Status(resp.status)));
                }
                let mut tally = Rows::default();
                let mut rows = Vec::new();
                read(self.t, &page, &self.clock, &mut tally, &mut rows);
                self.end(rows, tally);
            }
            _ => panic!("Toloka: an answer nobody asked for"),
        }
    }

    /// The rows in the page's order (observed `rows`: not sorted), those of the categories asked.
    fn end(&mut self, rows: Vec<(Release, u64)>, tally: Rows) {
        let mut releases = Releases::default();
        releases.reserve(rows.len(), 256);
        for (release, peers) in rows {
            if dredgr_engine::categories::wanted(&release.categories, &self.categories) {
                releases.push_with_peers(&release, Some(peers));
            }
        }
        releases.dedup_by_guid();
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
        assert_eq!(self.state, State::LoginDue, "Toloka: adopt_session without a login due");
        *self.session = session;
        self.logged_in = true;
        self.state = State::List;
    }

    pub fn session(&self) -> &Session {
        self.session
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// A page's text (UTF-8, as Prowlarr reads the site).
fn text(resp: &Response) -> String {
    let utf8 = dredgr_engine::encoding::lookup("utf-8").expect("UTF-8 is known");
    utf8.page(&resp.body, resp.header("content-type")).into_owned()
}

/// A refused login's message: the first text of the site's message box, as Prowlarr reads it.
fn login_message(page: &str) -> String {
    let doc = Document::parse(page);
    selectors()
        .error
        .select_first(&doc, DOCUMENT)
        .and_then(|n| doc.first_child(n))
        .map(|n| doc.text(n))
        .unwrap_or_else(|| "Unknown error message, please report.".into())
}

struct Selectors {
    rows: Selector,
    dl: Selector,
    title: Selector,
    forum: Selector,
    size: Selector,
    seeders: Selector,
    leechers: Selector,
    grabs: Selector,
    date: Selector,
    gold: Selector,
    silver: Selector,
    bronze: Selector,
    error: Selector,
}

fn selectors() -> &'static Selectors {
    static S: std::sync::OnceLock<Selectors> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let s = |t: &str| Selector::new(t).expect("Toloka's selectors compile");
        Selectors {
            rows: s("table.forumline > tbody > tr[class*=prow]"),
            dl: s("td:nth-child(6) > a"),
            title: s("td:nth-child(3) > a"),
            forum: s("td:nth-child(2) > a"),
            size: s("td:nth-child(7)"),
            seeders: s("td:nth-child(10) > b"),
            leechers: s("td:nth-child(11) > b"),
            grabs: s("td:nth-child(9)"),
            date: s("td:nth-child(13)"),
            gold: s("img[src=\"images/gold.gif\"], img[src=\"images/authors.gif\"]"),
            silver: s("img[src=\"images/silver.gif\"]"),
            bronze: s("img[src=\"images/bronze.gif\"]"),
            error: s("table.forumline table span.gen"),
        }
    })
}

/// A page's rows, appended to `out` with their peers.
fn read(t: &Toloka, text: &str, clock: &Clock<'_>, tally: &mut Rows, out: &mut Vec<(Release, u64)>) {
    let sel = selectors();
    let doc = Document::parse(text);
    for row in sel.rows.select_all(&doc, DOCUMENT) {
        // A row without its file: awaiting moderation.
        let Some(dl) = sel.dl.select_first(&doc, row).and_then(|a| doc.attr(a, "href")) else { continue };
        let Ok(Some(made)) = tally.count(row_release(t, &doc, row, dl, clock)) else { continue };
        // A title the parser leaves empty is not given (Prowlarr's "No title provided").
        if made.0.title.trim().is_empty() {
            continue;
        }
        out.push(made);
    }
}

/// A count as Prowlarr's `CoerceInt` reads it.
fn count(text: &str, what: &str) -> Result<i64, SearchError> {
    dredgr_engine::release::parse_count(text)
        .map(|n| n as i64)
        .map_err(|e| SearchError::Row(format!("{what} {text:?}: {e}")))
}

/// A row's release and its peers.
fn row_release(
    t: &Toloka,
    doc: &Document,
    row: NodeId,
    dl: &str,
    clock: &Clock<'_>,
) -> Result<(Release, u64), SearchError> {
    let sel = selectors();
    let bad = |m: &str| SearchError::Row(m.to_string());
    let link = sel.title.select_first(doc, row);
    let details = format!("{}{}", t.base, link.and_then(|a| doc.attr(a, "href")).unwrap_or(""));
    let title = link.map(|a| net_trim(&doc.text(a)).to_string()).unwrap_or_default();
    // A row whose forum cannot be read is not read (Prowlarr fails the search: `forum-no-link`,
    // `forum-no-href`, `forum-no-f`).
    let forum = sel
        .forum
        .select_first(doc, row)
        .and_then(|a| doc.attr(a, "href"))
        .and_then(|href| query_argument(href, "f"))
        .ok_or_else(|| bad("a row without its forum (f=)"))?;
    let categories = t.forum_categories(&forum);
    let seeders = sel
        .seeders
        .select_first(doc, row)
        .map(|b| doc.text(b))
        .ok_or_else(|| bad("a row whose seeders are not in a b"))?;
    let seeders = count(&seeders, "seeders")?;
    let leechers = sel
        .leechers
        .select_first(doc, row)
        .map(|b| doc.text(b))
        .ok_or_else(|| bad("a row whose leechers are not in a b"))?;
    let leechers = count(net_trim(&leechers), "leechers")?;
    let size = sel.size.select_first(doc, row).map(|n| doc.text(n)).ok_or_else(|| bad("a row without its size"))?;
    let size = dredgr_engine::release::parse_size(net_trim(&size))
        .map_err(|e| SearchError::Row(format!("the size {size:?}: {e}")))?;
    let grabs = sel.grabs.select_first(doc, row).map(|n| doc.text(n)).ok_or_else(|| bad("a row without its grabs"))?;
    let grabs = count(&grabs, "grabs")?;
    let date = sel.date.select_first(doc, row).map(|n| net_trim(&doc.text(n)).to_string()).unwrap_or_default();
    let published =
        dredgr_engine::date::fuzzytime(&date, clock).map_err(|_| bad(&format!("the date {date:?} cannot be read")))?;
    let title_parsed = parse_title(&title, &categories, t.strip_cyrillic)
        .map_err(|e| SearchError::Row(format!("the title {title:?}: {e}")))?;
    let factor = if sel.gold.select_first(doc, row).is_some() {
        0.0
    } else if sel.silver.select_first(doc, row).is_some() {
        0.5
    } else if sel.bronze.select_first(doc, row).is_some() {
        0.75
    } else {
        1.0
    };
    let release = Release {
        title: title_parsed,
        guid: Some(details.clone()),
        details: Some(details),
        download: Some(format!("{}{dl}", t.base)),
        categories,
        size: Some(size),
        grabs: Some(u64::try_from(grabs).unwrap_or(0)),
        seeders: Some(u64::try_from(seeders).unwrap_or(0)),
        published,
        download_volume_factor: Some(factor),
        upload_volume_factor: Some(1.0),
        minimum_ratio: Some(1.0),
        minimum_seed_time: Some(0),
        description: Some(title),
        ..Release::default()
    };
    Ok((release, u64::try_from(seeders + leechers).unwrap_or(0)))
}

/// The title parser's regular expressions and their replacements, in order.
struct TitleRules {
    dashes: (Regex, Replacement),
    tv: Vec<(Regex, Replacement)>,
    strip_cyrillic: (Regex, Replacement),
    rips: Vec<(Regex, Replacement)>,
    tidy: Vec<(Regex, Replacement)>,
    spaces: (Regex, Replacement),
}

fn rules() -> &'static TitleRules {
    static R: std::sync::OnceLock<TitleRules> = std::sync::OnceLock::new();
    R.get_or_init(|| {
        let r = |p: &str, with: &str| {
            let re = Regex::new(p).unwrap_or_else(|e| panic!("Toloka's title rule: {e}"));
            let rep = Replacement::new(with, &re);
            (re, rep)
        };
        const EPISODES: &str = r"(?:Серії|Серія|Серій|Епізоди?)+";
        TitleRules {
            dashes: r(r"(?i)\p{Pd}", "-"),
            tv: vec![
                r(r"\s(\d+),(\d+)", " $1-$2"),
                r(r"(?i)([\s-])Х+([\)\]])", "$1XX$2"),
                r(r"(?i)(?:Сезон|Seasons?)\s*[:]*\s+(\d+-\d+)", "S$1"),
                r(&format!(r"(?i)Сезон\s*[:]*\s+(\d+).+{EPISODES}\s*[:]*\s+(\d+(?:-\d+)?)\s*з\s*([\w?])"), "S$1E$2 of $3"),
                r(&format!(r"(?i)Сезон\s*[:]*\s+(\d+).+{EPISODES}\s*[:]*\s+(\d+(?:-\d+)?)"), "S$1E$2"),
                r(r"(?i)Сезон\s*[:]*\s+(\d+)", "S$1"),
                r(&format!(r"(?i){EPISODES}\s*[:]*\s+(\d+(?:-\d+)?)\s*з\s*([\w?])"), "E$1 of $2"),
                r(&format!(r"(?i){EPISODES}\s*[:]*\s+(\d+(?:-\d+)?)"), "E$1"),
                r(r"(?i)Season\s*[:]*\s+(\d+).+(?:Episodes?)+\s*[:]*\s+(\d+(?:-\d+)?)\s*of\s*([\w?])", "S$1E$2 of $3"),
                r(r"(?i)Season\s*[:]*\s+(\d+).+(?:Episodes?)+\s*[:]*\s+(\d+(?:-\d+)?)", "S$1E$2"),
                r(r"(?i)Season\s*[:]*\s+(\d+(?:-\d+)?)", "S$1"),
                r(r"(?i)(?:Episodes?)+\s*[:]*\s+(\d+(?:-\d+)?)\s*of\s*([\w?])", "E$1 of $2"),
                r(r"(?i)(?:Episodes?)+\s*[:]+\s*[:]*\s+(\d+(?:-\d+)?)", "E$1"),
            ],
            strip_cyrillic: r(r"(?i)(\([\p{IsCyrillic}\W]+\))|(^[\p{IsCyrillic}\W\d]+\/ )|([\p{IsCyrillic} \-]+,+)|([\p{IsCyrillic}]+)", ""),
            rips: vec![
                r(r"(?i)\b-Rip\b", "Rip"),
                r(r"(?i)\bHDTVRip\b", "HDTV"),
                r(r"(?i)\bWEB-DLRip\b", "WEB-DL"),
                r(r"(?i)\bWEBDLRip\b", "WEB-DL"),
                r(r"(?i)\bWEBDL\b", "WEB-DL"),
            ],
            tidy: vec![r(r"\(\s*\/\s*", "("), r(r"\s*\/\s*\)", ")"), r(r"[\[\(]\s*[\)\]]", "")],
            spaces: r(r"\s+", " "),
        }
    })
}

/// The characters Prowlarr's Toloka parser trims from a title's ends.
const TRIMMED: [char; 16] = [' ', '&', ',', '.', '!', '?', '+', '-', '_', '|', '/', '\\', ':', ';', 'ʼ', '`'];

/// A title as Prowlarr's `TolokaTitleParser` makes it, for a release of `categories`: dashes as
/// `-`; for TV the Ukrainian and English season and episode words as `S..E.. of ..`; the
/// Cyrillic letters stripped (the default); the rip names tidied; the tags that start it moved
/// to its end; empty brackets and punctuation at its ends cut.
pub fn parse_title(title: &str, categories: &[u32], strip_cyrillic: bool) -> Result<String, String> {
    let r = rules();
    let tv = categories.iter().any(|&c| (5000..6000).contains(&c));
    let mut t = apply(title.to_string(), &r.dashes)?;
    if tv {
        for rule in &r.tv {
            t = apply(t, rule)?;
        }
    }
    if strip_cyrillic {
        t = apply(t, &r.strip_cyrillic)?;
        t = t.trim_matches([' ', '-']).to_string();
    }
    for rule in &r.rips {
        t = apply(t, rule)?;
    }
    t = move_first_tags(t.trim_matches(TRIMMED))?;
    for rule in &r.tidy {
        t = apply(t, rule)?;
    }
    t = t.trim_matches(TRIMMED).to_string();
    t = apply(t, &r.spaces)?;
    Ok(net_trim(&t).to_string())
}

/// A Toloka grab: the file with the session's cookies, redirects followed.
pub struct GrabRun<'a> {
    session: &'a mut Session,
    url: String,
    hops: u32,
    waiting: bool,
    result: Option<Result<Grabbed, SearchError>>,
}

impl GrabRun<'_> {
    pub fn step(&mut self) -> Step {
        assert!(!self.waiting, "Toloka: stepped while an answer is owed");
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
        assert!(self.waiting, "Toloka: an answer nobody asked for");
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
    use super::*;

    fn tl(settings: &[(&str, &str)]) -> Toloka {
        Toloka::new("https://toloka.to/".into(), |n| settings.iter().find(|(k, _)| *k == n).map_or("", |(_, v)| v))
    }

    /// Titles as Prowlarr gave them (golden `native/toloka.json`, `rows` and `strip-off`).
    #[test]
    fn titles_are_prowlarrs() {
        let cases: &[(&str, &[u32], bool, &str)] = &[
            (
                "Пуститися берега / Breaking Bad (Сезон 1-5) (2008-2013) BDRip 1080p Ukr/Eng | Sub Eng",
                &[5000],
                true,
                "Breaking Bad (S1-5) (2008-2013) BDRip 1080p Ukr/Eng | Sub Eng",
            ),
            (
                "Пуститися берега / Breaking Bad (Сезон 1-5) (2008-2013) BDRip 1080p Ukr/Eng | Sub Eng",
                &[5000],
                false,
                "Пуститися берега / Breaking Bad (S1-5) (2008-2013) BDRip 1080p Ukr/Eng | Sub Eng",
            ),
            ("Наруто / Naruto (Сезон 1, Епізод 12) [2002] [Ukr]", &[5070], true, "Naruto (S1E12) [2002] [Ukr]"),
            ("Фільм — Movie – Part (2019) WEB-DL", &[2000], true, "Movie - Part (2019) WEB-DL"),
            ("Тіні забутих предків (1964) DVDRip", &[2000], true, "DVDRip (1964)"),
            ("Тіні забутих предків (1964) DVDRip", &[2000], false, "Тіні забутих предків (1964) DVDRip"),
            ("[Ukr] Серіал / Show (Сезон 1) (2020)", &[5000], true, "Show (S1) (2020) [Ukr]"),
            ("(2020) [Ukr] Фільм / Movie (Режисер) [Extended]", &[2000], true, "Movie [Extended] (2020) [Ukr]"),
            ("  [A] [B] Movie (x) [A] (y)", &[2000], true, "Movie (x) [A] (y) [A] [B]"),
            ("Unclosed (tag [one] title [2003, BDRip", &[2000], true, "Unclosed (tag [one] title [2003, BDRip"),
            ("(Fan) Movie )odd( [2004, WEBRip]", &[2000], true, "Movie )odd( [2004, WEBRip] (Fan)"),
            ("Тест", &[4040], true, ""),
        ];
        for &(raw, cats, strip, want) in cases {
            assert_eq!(parse_title(raw, cats, strip).unwrap(), want, "{raw}");
        }
    }

    /// The search's address as Prowlarr sent it (golden `freeleech`, `cats`; `modes-*`).
    #[test]
    fn searches_are_prowlarrs() {
        let q = |kind, term: &str, season: Option<&str>, cats: Vec<u32>| Query {
            kind,
            q: Some(term.into()),
            season: season.map(str::to_string),
            categories: cats,
            ..Query::default()
        };
        let url = tl(&[("freeleechOnly", "true")]).search_url(&q(SearchType::Search, "x", None, vec![2000])).unwrap();
        assert!(url.starts_with("https://toloka.to/tracker.php?o=1&s=2&nm=x&sds=1&f[]=117&f[]=84&f[]=42&"), "{url}");
        let url = tl(&[]).search_url(&q(SearchType::Search, "Re—Zero – Starting", None, vec![])).unwrap();
        assert_eq!(url, "https://toloka.to/tracker.php?o=1&s=2&nm=Re+Zero+++Starting");
        let url = tl(&[]).search_url(&q(SearchType::Tv, "", Some("3"), vec![])).unwrap();
        assert_eq!(url, "https://toloka.to/tracker.php?o=1&s=2&nm=+%D0%A1%D0%B5%D0%B7%D0%BE%D0%BD+3");
        assert_eq!(tl(&[]).forum_categories("137"), vec![2070, custom_id("137"), 5000, custom_id("137")]);
    }
}
