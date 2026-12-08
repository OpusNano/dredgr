//! IPTorrents, whose protocol Prowlarr 2.7.0.5723's `Indexers/Definitions/IPTorrents.cs`
//! speaks (read as data, the custom-code rule); no page of the site could be read without an
//! account. Checked against Prowlarr in the mock: goldens `native/iptorrents.json` and
//! `iptorrents-clock.json` (`cargo xt compare native iptorrents`), replayed by
//! `compare_native::replay`.
//!
//! - No login: every request carries the user's browser cookie and user agent (settings); a
//!   page without the logout link (`lout.php`) means the cookie is refused.
//! - Search: `GET <base>t?<cat>&..` with the site's categories, `free=on`, the sort order
//!   (searches only), `q=+(<imdb>)&qf=all` and `q=+(<term>)`, and the page `p`.
//! - Answer: an HTML page; rows of `table#torrents`, their cells found by the header's
//!   `Sort by ..` texts or by position; dates as time-ago texts; releases whose title lacks the
//!   term's words dropped ([`term::Words`]).

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::css::Selector;
use dredgr_engine::date::Clock;
use dredgr_engine::definition::Privacy;
use dredgr_engine::html::{DOCUMENT, Document, NodeId};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Grabbed, Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};

use crate::{Rows, Setting, SettingKind, Spec, push_pair, term};

/// The sort orders a search may ask for (Prowlarr's `IPTorrentsSort`): its value and the
/// site's `o`.
const SORTS: &[(&str, &str)] =
    &[("0", "Default"), ("1", "Seeders"), ("2", "Leechers"), ("3", "Snatches"), ("4", "Size"), ("5", "Name")];

const SETTINGS: &[Setting] = &[
    Setting {
        name: "cookie",
        label: "Cookie",
        kind: SettingKind::Password,
        help: "The site's cookie, as your browser sends it (uid=..; pass=..)",
        required: true,
        default: "",
    },
    Setting {
        name: "userAgent",
        label: "Cookie User-Agent",
        kind: SettingKind::Text,
        help: "The user agent of the browser the cookie came from",
        required: true,
        default: "",
    },
    Setting {
        name: "freeLeechOnly",
        label: "Freeleech Only",
        kind: SettingKind::Checkbox,
        help: "Search freeleech releases only",
        required: false,
        default: "false",
    },
    Setting {
        name: "searchSortBy",
        label: "Sort By",
        kind: SettingKind::Select(SORTS),
        help: "The order the site sorts a search's releases in (not RSS)",
        required: false,
        default: "0",
    },
];

pub const SPEC: Spec = Spec {
    id: "iptorrents",
    name: "IPTorrents",
    implementation: "IPTorrents",
    description: "IPTorrents (IPT) is a Private Torrent Tracker for 0DAY / GENERAL.",
    language: "en-US",
    links: &[
        "https://iptorrents.com/",
        "https://iptorrents.me/",
        "https://nemo.iptorrents.com/",
        "https://ipt.getcrazy.me/",
        "https://ipt.findnemo.net/",
        "https://ipt.beelyrics.net/",
        "https://ipt.venom.global/",
        "https://ipt.workisboring.net/",
        "https://ipt.lol/",
        "https://ipt.cool/",
        "https://ipt.world/",
        "https://ipt.octopus.town/",
    ],
    legacy: &[],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &["native-force-save", "native-add-empty", "rows-left-out", "native-select-options"],
    pages: true,
    lengths: &[],
    query_limit: None,
};

/// Least time between two requests: Prowlarr's default (IPTorrents sets none of its own).
pub const SPACING: Duration = Duration::from_secs(2);

/// What the caps offer.
const PAGE: u32 = 100;

/// The site's categories: its id, the standard category and its name, in Prowlarr's order.
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("72", 2000, "Movies"),
    ("87", 2060, "Movie/3D"),
    ("77", 2030, "Movie/480p"),
    ("101", 2045, "Movie/4K"),
    ("89", 2040, "Movie/BD-R"),
    ("90", 2030, "Movie/BD-Rip"),
    ("96", 2030, "Movie/Cam"),
    ("6", 2070, "Movie/DVD-R"),
    ("48", 2050, "Movie/HD/Bluray"),
    ("54", 2000, "Movie/Kids"),
    ("62", 2030, "Movie/MP4"),
    ("38", 2010, "Movie/Non-English"),
    ("68", 2000, "Movie/Packs"),
    ("20", 2080, "Movie/Web-DL"),
    ("7", 2030, "Movie/Xvid"),
    ("100", 2000, "Movie/x265"),
    ("73", 5000, "TV"),
    ("26", 5080, "TV/Documentaries"),
    ("55", 5060, "Sports"),
    ("78", 5030, "TV/480p"),
    ("23", 5040, "TV/BD"),
    ("24", 5030, "TV/DVD-R"),
    ("25", 5030, "TV/DVD-Rip"),
    ("66", 5030, "TV/Mobile"),
    ("82", 5020, "TV/Non-English"),
    ("65", 5000, "TV/Packs"),
    ("83", 5020, "TV/Packs/Non-English"),
    ("79", 5030, "TV/SD/x264"),
    ("22", 5010, "TV/Web-DL"),
    ("5", 5040, "TV/x264"),
    ("99", 5040, "TV/x265"),
    ("4", 5030, "TV/Xvid"),
    ("74", 1000, "Games"),
    ("2", 1090, "Games/Mixed"),
    ("47", 1010, "Games/Nintendo DS"),
    ("43", 4020, "Games/PC-ISO"),
    ("45", 4050, "Games/PC-Rip"),
    ("71", 1080, "Games/PS3"),
    ("50", 1030, "Games/Wii"),
    ("44", 1050, "Games/Xbox-360"),
    ("75", 3000, "Music"),
    ("3", 3010, "Music/Audio"),
    ("80", 3040, "Music/Flac"),
    ("93", 3000, "Music/Packs"),
    ("37", 3020, "Music/Video"),
    ("21", 3020, "Podcast"),
    ("76", 8000, "Other/Miscellaneous"),
    ("60", 5070, "Anime"),
    ("1", 4010, "Appz"),
    ("86", 4010, "Appz/Non-English"),
    ("64", 3030, "AudioBook"),
    ("35", 7000, "Books"),
    ("102", 7000, "Books/Non-English"),
    ("94", 7030, "Books/Comics"),
    ("95", 7050, "Books/Educational"),
    ("98", 8000, "Other/Fonts"),
    ("69", 4030, "Appz/Mac"),
    ("92", 7010, "Books/Magazines & Newspapers"),
    ("58", 4040, "Appz/Mobile"),
    ("36", 8000, "Other/Pics/Wallpapers"),
    ("88", 6000, "XXX"),
    ("85", 6070, "XXX/Magazines"),
    ("8", 6000, "XXX/Movie"),
    ("81", 6000, "XXX/Movie/0Day"),
    ("91", 6050, "XXX/Packs"),
    ("84", 6060, "XXX/Pics/Wallpapers"),
];

/// The torrent's minimum ratio and seed time Prowlarr states (336 hours).
const SEED_TIME: u64 = 1_209_600;

#[derive(Debug)]
pub struct IpTorrents {
    pub(crate) base: String,
    cookie: String,
    agent: String,
    freeleech_only: bool,
    /// The site's `o` for a search, none for its default.
    sort: Option<&'static str>,
    pub(crate) caps: Caps,
}

impl IpTorrents {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> IpTorrents {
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
            tv: Mode { params: vec!["q", "season", "ep", "imdbid"] },
            movie: Mode { params: vec!["q", "imdbid"] },
            music: Mode { params: vec!["q"] },
            book: Mode { params: vec!["q"] },
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        let sort = match get("searchSortBy") {
            "1" => Some("seeders"),
            "2" => Some("leechers"),
            "3" => Some("completed"),
            "4" => Some("size"),
            "5" => Some("name"),
            _ => None,
        };
        IpTorrents {
            base,
            cookie: get("cookie").to_string(),
            agent: get("userAgent").to_string(),
            freeleech_only: get("freeLeechOnly") == "true",
            sort,
            caps,
        }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        vec![self.cookie.as_str()]
    }

    /// The headers every request carries: the cookie and the agent it belongs to.
    pub(crate) fn headers(&self) -> Vec<(String, String)> {
        vec![("Cookie".into(), cookie_header(&self.cookie)), ("User-Agent".into(), self.agent.clone())]
    }

    /// The search's address, or none when the site is not asked (an id or category the caps
    /// lack).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        let words = term::sanitized(q.q.as_deref().unwrap_or(""));
        let (term, imdb) = match q.kind {
            // The term as given, not cleaned (observed `movie-q-special`).
            SearchType::Movie => (q.q.as_deref().unwrap_or("").trim().to_string(), term::imdb(q)),
            // The term cleaned, its episode, `*` after a season alone (`tv-season`, `S03*`).
            SearchType::Tv => {
                let mut t = format!("{words} {}", crate::avistaz::episode_term(q, false));
                let season = q.season.as_deref().and_then(|s| s.trim().parse::<i32>().ok()).filter(|&s| s > 0);
                if season.is_some() && q.ep.as_deref().is_none_or(|e| e.trim().is_empty()) {
                    t.push('*');
                }
                (t.trim().to_string(), term::imdb(q))
            }
            // Trimmed (observed `spaces`).
            _ => (words.trim().to_string(), None),
        };
        // The site's categories as keys without values, in the caps' order (`cats-a`).
        let mut url = format!("{}t?", self.base);
        let mut cats = self.caps.map.tracker_categories(&q.categories);
        cats.dedup();
        for c in &cats {
            push_pair(&mut url, c, "");
        }
        if self.freeleech_only {
            push_pair(&mut url, "free", "on");
        }
        // The sort order on searches, not RSS (`sort-*`).
        let has_term = !term.trim().is_empty();
        if let Some(o) = self.sort.filter(|_| has_term || imdb.is_some()) {
            push_pair(&mut url, "o", o);
        }
        // An IMDb id and a term are one `q`, joined by a comma, before `qf` (`movie-imdb-q`,
        // `tv-imdb-only`: `q=+(tt0320037),+(S01E02)&qf=all`).
        let q_value = match (&imdb, has_term) {
            (Some(id), true) => Some(format!("+({id}),+({term})")),
            (Some(id), false) => Some(format!("+({id})")),
            (None, true) => Some(format!("+({term})")),
            (None, false) => None,
        };
        if let Some(v) = q_value {
            push_pair(&mut url, "q", &v);
        }
        if imdb.is_some() {
            push_pair(&mut url, "qf", "all");
        }
        if let (Some(limit), Some(offset)) = (q.limit.filter(|&l| l > 0), q.offset.filter(|&o| o > 0)) {
            push_pair(&mut url, "p", &(offset / limit + 1).to_string());
        }
        if url.ends_with('?') {
            url.pop();
        }
        Some(url)
    }

    pub(crate) fn search<'a>(&'a self, query: &Query, clock: Clock<'a>) -> SearchRun<'a> {
        let url = self.search_url(query);
        SearchRun {
            t: self,
            clock,
            state: if url.is_some() { State::Ask } else { State::Done },
            url,
            hops: 0,
            result: None,
            categories: query.categories.clone(),
            words: term::Words::of(query),
        }
    }

    /// A torrent's file, fetched with the cookie (not the agent: observed `rows`).
    pub(crate) fn grab(&self, link: &str) -> GrabRun<'_> {
        GrabRun::with_cookie(&self.cookie, link)
    }
}

/// The cookie setting as the `Cookie` header Prowlarr sends (observed `cookie-*`): the
/// `name=value` parts between `;`, trimmed, split at the first `=`; a part without `=` dropped; a
/// name given twice takes the last value at the first one's place; a `Set-Cookie` attribute's
/// name ([`COOKIE_ATTRIBUTES`], any case) dropped (observed BitHDTV `cookie-attrs`).
pub(crate) fn cookie_header(cookie: &str) -> String {
    let mut pairs: Vec<(&str, &str)> = Vec::new();
    for part in cookie.split(';') {
        let Some((name, value)) = part.split_once('=') else { continue };
        let (name, value) = (net_trim(name), net_trim(value));
        if COOKIE_ATTRIBUTES.iter().any(|a| a.eq_ignore_ascii_case(name)) {
            continue;
        }
        match pairs.iter_mut().find(|(n, _)| *n == name) {
            Some(p) => p.1 = value,
            None => pairs.push((name, value)),
        }
    }
    pairs.iter().map(|(n, v)| format!("{n}={v}")).collect::<Vec<_>>().join("; ")
}

/// The names a pasted cookie may carry that are a `Set-Cookie`'s attributes, not cookies:
/// Prowlarr's cookie reader leaves them out (read in its `CookieUtil`).
const COOKIE_ATTRIBUTES: &[&str] = &[
    "comment",
    "commenturl",
    "discord",
    "domain",
    "expires",
    "max-age",
    "path",
    "port",
    "secure",
    "version",
    "httponly",
    "samesite",
];

/// Redirects followed for one request, as .NET's client allows.
pub(crate) const MAX_REDIRECTS: u32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ask,
    Wait,
    Done,
}

/// An IPTorrents search in progress: one request, its redirects followed with the cookie
/// (`redirect-page`, `redirect-login`); a 5xx asked three times by the transport, as any search's
/// GET (`e500`).
pub struct SearchRun<'a> {
    t: &'a IpTorrents,
    clock: Clock<'a>,
    url: Option<String>,
    hops: u32,
    state: State,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
    words: Option<term::Words>,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::Ask => {
                self.state = State::Wait;
                let mut headers = vec![("Accept".into(), "text/html".into())];
                headers.extend(self.t.headers());
                Step::Request(Request {
                    method: Method::Get,
                    url: self.url.clone().unwrap_or_default(),
                    headers,
                    body: None,
                })
            }
            State::Done => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::Wait => panic!("IPTorrents: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert_eq!(self.state, State::Wait, "IPTorrents: an answer nobody asked for");
        self.state = State::Done;
        if let (300..=399, Some(location)) =
            (resp.status, resp.header("location").map(str::trim).filter(|l| !l.is_empty()))
            && self.hops < MAX_REDIRECTS
        {
            self.hops += 1;
            self.url = Some(dredgr_engine::release::resolve_url(self.url.as_deref().unwrap_or(""), location));
            self.state = State::Ask;
            return;
        }
        self.result = Some(answer(self.t, &resp, &self.clock, &self.categories, self.words.as_ref()));
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// What an answer gives (observed `e*`, `lout-*`, `login-page`, `json`): a page without the
/// logout link, `lout.php` as written, is a refused cookie whatever its status; then 429 and 5xx
/// fail; any other page is read (a 403 or 404 with the link, a JSON answer: no rows). The page
/// is read as UTF-8 whatever its charset (`latin1`: `é` gone).
fn answer(
    t: &IpTorrents,
    resp: &Response,
    clock: &Clock<'_>,
    requested: &[u32],
    words: Option<&term::Words>,
) -> Result<Outcome, SearchError> {
    let text = String::from_utf8_lossy(&resp.body);
    if !text.contains("lout.php") {
        return Err(SearchError::Response("IPTorrents authentication with cookies failed.".into()));
    }
    match resp.status {
        429 | 500..=599 => Err(SearchError::Status(resp.status)),
        _ => read(t, &text, clock, requested, words),
    }
}

struct Selectors {
    head: Selector,
    rows: Selector,
    title: Selector,
    link: Selector,
    sub: Selector,
    cat: Selector,
    free: Selector,
}

fn selectors() -> &'static Selectors {
    static S: std::sync::OnceLock<Selectors> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let s = |t: &str| Selector::new(t).expect("IPTorrents' selectors compile");
        Selectors {
            head: s("table[id=\"torrents\"] > thead > tr > th"),
            rows: s("table[id=\"torrents\"] > tbody > tr"),
            title: s("a.hv"),
            link: s("a[href^=\"/download.php/\"]"),
            sub: s("div.sub"),
            cat: s("td:nth-of-type(1) a[href^=\"?\"]"),
            free: s("span.free"),
        }
    })
}

/// .NET's `string.Trim()`: white space as .NET has it, both ends.
fn net_trim(s: &str) -> &str {
    s.trim_matches(char::is_whitespace)
}

/// The page's releases, in the site's order.
fn read(
    t: &IpTorrents,
    text: &str,
    clock: &Clock<'_>,
    requested: &[u32],
    words: Option<&term::Words>,
) -> Result<Outcome, SearchError> {
    let sel = selectors();
    let doc = Document::parse(text);
    let head: Vec<String> =
        sel.head.select_all(&doc, DOCUMENT).into_iter().map(|th| net_trim(&doc.text(th)).to_string()).collect();
    let column = |name: &str| head.iter().position(|h| h == name);
    let size_at = column("Sort by size").unwrap_or(5);
    let files_at = column("Sort by files");
    let mut releases = Releases::default();
    let rows = sel.rows.select_all(&doc, DOCUMENT);
    releases.reserve(rows.len(), 256);
    // A row's release and peers; none when a filter drops it.
    let torrent = |row: NodeId| -> Result<Option<(Release, u64)>, SearchError> {
        let Some(title_link) = sel.title.select_first(&doc, row) else { return Ok(None) };
        let title = clean_title(&doc.text(title_link));
        let href = |id: NodeId| doc.attr(id, "href").ok_or_else(|| SearchError::Row("a link without its href".into()));
        let details = t.link(href(title_link)?)?;
        let file = sel
            .link
            .select_first(&doc, row)
            .ok_or_else(|| SearchError::Row("a row without its download link".into()))?;
        let download = t.link(href(file)?)?;
        let sub =
            sel.sub.select_first(&doc, row).ok_or_else(|| SearchError::Row("a row without its description".into()))?;
        let sub = doc.text(sub);
        let parts: Vec<&str> = sub.split('|').collect();
        let last = parts.last().copied().unwrap_or("");
        let ago = last.split(" by ").next().unwrap_or("");
        let published = time_ago(ago, clock)?;
        let description = (parts.len() > 1).then(|| format!("Tags: {}", net_trim(parts[0])));
        let cat = sel.cat.select_first(&doc, row).ok_or_else(|| SearchError::Row("Please, change the 'Torrents - Category column' option to 'Icons' in the website Settings. Wait a minute (cache) and then try again.".into()))?;
        let cat = doc.attr(cat, "href").unwrap_or("?");
        let categories = t.caps.map.release_categories(&cat[1..]);
        let cells: Vec<NodeId> = doc.element_children(row).collect();
        let cell = |i: usize| {
            cells
                .get(i)
                .map(|&c| doc.text(c))
                .ok_or_else(|| SearchError::Row(format!("a row of {} cells has no cell {i}", cells.len())))
        };
        let count =
            |text: String| dredgr_engine::release::parse_count(&text).map_err(|e| SearchError::Row(e.to_string()));
        let size = dredgr_engine::release::parse_size(&cell(size_at)?).map_err(|e| SearchError::Row(e.to_string()))?;
        let files = match files_at {
            Some(i) => Some(count(cell(i)?.replace("Go to files", ""))?),
            None => None,
        };
        let at = if cells.len() == 10 { 7 } else { 6 };
        let grabs = count(cell(column("Sort by snatches").unwrap_or(at))?)?;
        let seeders = count(cell(column("Sort by seeders").unwrap_or(at + 1))?)?;
        let leechers = count(cell(column("Sort by leechers").unwrap_or(at + 2))?)?;
        if title.is_empty()
            || categories.is_empty()
            || !dredgr_engine::categories::wanted(&categories, requested)
            || words.is_some_and(|w| !w.kept(&title))
        {
            return Ok(None);
        }
        let release = Release {
            title,
            guid: Some(details.clone()),
            details: Some(details),
            download: Some(download),
            categories,
            size: Some(size),
            files,
            grabs: Some(grabs),
            seeders: Some(seeders),
            published,
            download_volume_factor: Some(if sel.free.select_first(&doc, row).is_some() { 0.0 } else { 1.0 }),
            upload_volume_factor: Some(1.0),
            minimum_ratio: Some(1.0),
            minimum_seed_time: Some(SEED_TIME),
            description,
            ..Release::default()
        };
        Ok(Some((release, seeders + leechers)))
    };
    let mut tally = Rows::default();
    for row in rows {
        if let Some(Some((release, peers))) = tally.count(torrent(row))? {
            releases.push_with_peers(&release, Some(peers));
        }
    }
    tally.end(releases)
}

impl IpTorrents {
    /// A link of the page as Prowlarr makes it: the base and the `href` without its leading
    /// `/`s, read as .NET's `Uri`.
    fn link(&self, href: &str) -> Result<String, SearchError> {
        let joined = format!("{}{}", self.base, href.trim_start_matches('/'));
        let mut out = String::new();
        let path_at = dredgr_engine::release::UrlBase::new(&self.base)
            .resolve_link_into(&joined, &mut out)
            .ok_or_else(|| SearchError::Row(format!("{joined} is not a link")))?;
        // Escaped as .NET's `Uri` escapes (observed `href-dots`: `?x=1 2` is `?x=1%202`).
        dredgr_engine::search::uri_normalize_tail(&mut out, path_at);
        Ok(out)
    }
}

/// A title as Prowlarr cleans IPTorrents' (`CleanTitle`): characters below U+0020 but the tab and
/// from U+0100 up dropped; `(REQ)`, `[REQUEST]`, `{REQUESTED}` and the like dropped; a leading
/// `[lang]` before a release that ends in `-group` dropped; spaces, `-` and `:` trimmed.
pub(crate) fn clean_title(title: &str) -> String {
    static REQ: std::sync::OnceLock<dredgr_engine::regex::Regex> = std::sync::OnceLock::new();
    static LANG: std::sync::OnceLock<dredgr_engine::regex::Regex> = std::sync::OnceLock::new();
    let kept: String =
        title.chars().filter(|&c| !matches!(c as u32, 0..=8 | 0x0A..=0x1F) && (c as u32) < 0x100).collect();
    let req = REQ.get_or_init(|| {
        dredgr_engine::regex::Regex::new(r"(?i)[\(\[\{]REQ(UEST(ED)?)?[\)\]\}]").expect("the pattern compiles")
    });
    let none = dredgr_engine::regex::Replacement::new("", req);
    let t = req.replace_all(&kept, &none).map_or_else(|_| kept.clone(), |c| c.into_owned());
    let lang = LANG.get_or_init(|| {
        dredgr_engine::regex::Regex::new(r"(?i)^\[[a-z0-9 ._-]+\][-._ ](?<title>.*-[a-z0-9]+)$")
            .expect("the pattern compiles")
    });
    let title_only = dredgr_engine::regex::Replacement::new("${title}", lang);
    let t = lang.replace_all(&t, &title_only).map_or_else(|_| t.clone(), |c| c.into_owned());
    t.trim_matches([' ', '-', ':']).to_string()
}

/// A time-ago text as Prowlarr reads IPTorrents' (observed `rows`, `ago-*`, `sub-*`): the
/// engine's `timeago`, the same reader (a unit it does not know fails the torrent, Prowlarr the
/// search: `ago-date`).
pub(crate) fn time_ago(text: &str, clock: &Clock<'_>) -> Result<dredgr_engine::date::Timestamp, SearchError> {
    dredgr_engine::date::timeago(text, clock).map_err(|e| SearchError::Row(format!("time ago: {e}")))
}

/// An IPTorrents grab: the file at its link with the cookie, redirects followed (a magnet given
/// as it is: `grab-magnet`). TorrentDay's too (observed `rows`, `grab-*`: the same).
pub struct GrabRun<'a> {
    /// The `Cookie` header sent.
    cookie: std::borrow::Cow<'a, str>,
    url: String,
    hops: u32,
    state: State,
    result: Option<Result<Grabbed, SearchError>>,
}

impl<'a> GrabRun<'a> {
    /// The file at `link`, fetched with the user's `cookie` setting.
    pub(crate) fn with_cookie(cookie: &'a str, link: &str) -> GrabRun<'a> {
        GrabRun {
            cookie: cookie_header(cookie).into(),
            url: link.to_string(),
            hops: 0,
            state: State::Ask,
            result: None,
        }
    }

    /// The file at `link`, fetched with `header` as the `Cookie` header, owned (MyAnonamouse's
    /// `mam_id`).
    pub(crate) fn with_owned_header(header: String, link: &str) -> GrabRun<'a> {
        GrabRun { cookie: header.into(), url: link.to_string(), hops: 0, state: State::Ask, result: None }
    }

    /// The file at `link`, fetched with `header` as the `Cookie` header (Torrent RSS Feed's).
    pub(crate) fn with_header(header: &'a str, link: &str) -> GrabRun<'a> {
        GrabRun { cookie: header.into(), url: link.to_string(), hops: 0, state: State::Ask, result: None }
    }

    pub fn step(&mut self) -> Step {
        match self.state {
            State::Ask => {
                self.state = State::Wait;
                Step::Request(Request {
                    method: Method::Get,
                    url: self.url.clone(),
                    headers: vec![("Cookie".into(), self.cookie.to_string())],
                    body: None,
                })
            }
            State::Done => Step::Done(match self.result.take() {
                Some(Ok(g)) => Ok(Outcome { releases: Releases::default(), grabbed: Some(g), unread: None }),
                Some(Err(e)) => Err(e),
                None => Err(SearchError::Response("the grab ended without a file".into())),
            }),
            State::Wait => panic!("IPTorrents: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert_eq!(self.state, State::Wait, "IPTorrents: an answer nobody asked for");
        self.state = State::Done;
        match resp.status {
            300..=399 => {
                let Some(location) =
                    resp.header("location").map(str::trim).filter(|l| !l.is_empty()).map(str::to_string)
                else {
                    self.result = Some(Err(SearchError::Status(resp.status)));
                    return;
                };
                if location.len() > 7 && location[..7].eq_ignore_ascii_case("magnet:") {
                    self.result = Some(Ok(Grabbed::Magnet(location)));
                } else if self.hops >= MAX_REDIRECTS {
                    self.result = Some(Err(SearchError::Redirects(format!(
                        "the site redirected the grab more than {MAX_REDIRECTS} times"
                    ))));
                } else {
                    self.hops += 1;
                    self.url = dredgr_engine::release::resolve_url(&self.url, &location);
                    self.state = State::Ask;
                }
            }
            200..=299 => self.result = Some(Ok(Grabbed::File(resp))),
            s => self.result = Some(Err(SearchError::Status(s))),
        }
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

#[cfg(test)]
mod tests {
    use dredgr_engine::date::{FixedZone, Timestamp};

    use super::*;

    fn ipt(settings: &[(&str, &str)]) -> IpTorrents {
        let mut all = vec![("cookie", "uid=1; pass=p"), ("userAgent", "UA/1")];
        all.extend_from_slice(settings);
        IpTorrents::new("https://ipt.example/".into(), |k| all.iter().find(|(n, _)| *n == k).map_or("", |(_, v)| v))
    }

    fn q(kind: SearchType, term: Option<&str>) -> Query {
        Query { kind, q: term.map(str::to_string), ..Query::default() }
    }

    /// The searches Prowlarr sent (golden `native/iptorrents.json`, `modes-*`, `cats-*`,
    /// `paging`, `sort-*`, `freeleech`).
    #[test]
    fn searches_are_prowlarrs() {
        let t = ipt(&[]);
        let url = |q: &Query| t.search_url(q).map(|u| u.trim_start_matches("https://ipt.example/").to_string());
        assert_eq!(url(&q(SearchType::Search, None)).as_deref(), Some("t"));
        assert_eq!(
            url(&q(SearchType::Search, Some("  lead  and   trail  "))).as_deref(),
            Some("t?q=%2B(lead++and+++trail)")
        );
        assert_eq!(url(&q(SearchType::Movie, Some("Café & co +1"))).as_deref(), Some("t?q=%2B(Caf%C3%A9+%26+co+%2B1)"));
        let imdb_q = Query { imdbid: Some("tt0111161".into()), ..q(SearchType::Movie, Some("Some Film")) };
        assert_eq!(url(&imdb_q).as_deref(), Some("t?q=%2B(tt0111161)%2C%2B(Some+Film)&qf=all"));
        let season = Query { season: Some("1".into()), ..q(SearchType::Tv, Some("Some Show")) };
        assert_eq!(url(&season).as_deref(), Some("t?q=%2B(Some+Show+S01*)"));
        let imdb_ep = Query {
            imdbid: Some("tt0320037".into()),
            season: Some("1".into()),
            ep: Some("2".into()),
            ..q(SearchType::Tv, None)
        };
        assert_eq!(url(&imdb_ep).as_deref(), Some("t?q=%2B(tt0320037)%2C%2B(S01E02)&qf=all"));
        let cats = Query { categories: vec![2040], ..q(SearchType::Movie, None) };
        assert_eq!(url(&cats).as_deref(), Some("t?89="));
        let paged = Query { limit: Some(20), offset: Some(40), ..q(SearchType::Search, None) };
        assert_eq!(url(&paged).as_deref(), Some("t?p=3"));
        let tmdb = Query { tmdbid: Some("278".into()), ..q(SearchType::Movie, Some("x")) };
        assert_eq!(url(&tmdb), None);
        let sorted = ipt(&[("searchSortBy", "3"), ("freeLeechOnly", "true")]);
        assert_eq!(sorted.search_url(&q(SearchType::Search, None)).as_deref(), Some("https://ipt.example/t?free=on"));
        assert_eq!(
            sorted.search_url(&q(SearchType::Search, Some("film"))).as_deref(),
            Some("https://ipt.example/t?free=on&o=completed&q=%2B(film)")
        );
    }

    /// The cookie header (observed `cookie-*`).
    #[test]
    fn the_cookie_is_sent_as_prowlarr_sends_it() {
        assert_eq!(cookie_header("  uid=1234567 ;  pass=x ; "), "uid=1234567; pass=x");
        assert_eq!(cookie_header("cf=a=b==; pass=x; y"), "cf=a=b==; pass=x");
        assert_eq!(cookie_header("pass=old; uid=1; pass=new"), "pass=new; uid=1");
    }

    /// Titles (observed `rows`, `title-*`).
    #[test]
    fn titles_are_cleaned_as_prowlarrs() {
        assert_eq!(clean_title("[eng] Half Film 2020 1080p-GRP"), "Half Film 2020 1080p-GRP");
        assert_eq!(clean_title("[eng] Film 2019"), "[eng] Film 2019");
        assert_eq!(clean_title("[en.de_x-y 1] Film-GRP"), "Film-GRP");
        assert_eq!(clean_title("Quarter Show S02 1080p (Requested)"), "Quarter Show S02 1080p");
        assert_eq!(clean_title("Film {request} (REQUESTED) [Req] 2019"), "Film    2019");
        assert_eq!(clean_title("- Limited: Film 2018 1080p -"), "Limited: Film 2018 1080p");
        assert_eq!(clean_title("Strasse Łódź Film 2021 ☃"), "Strasse ód Film 2021");
        assert_eq!(clean_title("Film 😀 2019"), "Film  2019");
        assert_eq!(clean_title("Film\n2019"), "Film2019");
        assert_eq!(clean_title("Film\t2019"), "Film\t2019");
        assert_eq!(clean_title(" - : "), "");
    }

    /// Time-ago texts (observed `rows`, `ago-*`, `sub-*`), on a clock in a zone with DST.
    #[test]
    fn dates_are_read_as_prowlarr_reads_them() {
        let utc = FixedZone(0);
        let now = Timestamp(1_794_983_403);
        let clock = Clock { now, zone: &utc };
        let ago = |t: &str| time_ago(t, &clock).map(|d| now.0 - d.0);
        assert_eq!(ago("1.2 hours ago "), Ok(4320));
        assert_eq!(ago(" 3.5 days ago"), Ok(302_400));
        assert_eq!(ago("2 months ago"), Ok(60 * 86_400));
        assert_eq!(ago("1 year ago"), Ok(365 * 86_400));
        assert_eq!(ago("1,5 hours ago"), Ok(15 * 3600));
        assert_eq!(ago("5 min ago"), Ok(300));
        assert_eq!(ago("1 day 2 hours ago"), Ok(26 * 3600));
        assert_eq!(ago("in 2 hours"), Ok(7200));
        assert_eq!(ago("1.5 months ago"), Ok(45 * 86_400));
        for now_like in ["Just now", "yesterday", "sometime ago", "", " "] {
            assert_eq!(ago(now_like), Ok(0), "{now_like:?}");
        }
        assert!(ago("2026-11-10 12:34:56").is_err());
    }
}
