//! BitHDTV, an HD TV and movie tracker, whose protocol Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/BitHDTV.cs` speaks (read as data, the custom-code rule); no page of the
//! site could be read without an account. Checked against Prowlarr in the mock: goldens
//! `native/bithdtv.json` and `bithdtv-clock.json` (`cargo xt compare native bithdtv`), replayed
//! by `compare_native::replay`.
//!
//! - No login: every request carries the user's browser cookie (a setting).
//! - Search: `GET <base>torrents.php?cat=<c>&search=<term>&options=0`, an IMDb id as
//!   `search=<tt..>&options=4` instead of the term; `<c>` the one site category the asked ones
//!   (a child's parent too) come to, `0` for none or several. One page, no paging.
//! - Answer ([`read`]): ISO-8859-1 pages; the element rows after the first of
//!   `table[align=center] + br + table > tbody` once every `#needseed` is gone, cells by
//!   position; the row's `bgcolor` the volume factors.
//! - Differences: a login form instead of the results is a refused cookie and fails (EXPLAINED
//!   `bithdtv-cookie-refused`; Prowlarr: no releases); rows Prowlarr fails on are left out
//!   (`rows-left-out`).

use std::borrow::Cow;
use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::css::Selector;
use dredgr_engine::date::{Clock, DateFormat};
use dredgr_engine::definition::Privacy;
use dredgr_engine::html::{DOCUMENT, Document, NodeId};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};

use crate::iptorrents::{GrabRun, MAX_REDIRECTS, cookie_header};
use crate::{Rows, Setting, SettingKind, Spec, push_pair, term};

const SETTINGS: &[Setting] = &[Setting {
    name: "cookie",
    label: "Cookie",
    kind: SettingKind::Password,
    help: "The site's cookie, as your browser sends it (uid=..; pass=..)",
    required: true,
    default: "",
}];

pub const SPEC: Spec = Spec {
    id: "bithdtv",
    name: "BitHDTV",
    implementation: "BitHDTV",
    description: "BIT-HDTV - Home of High Definition",
    language: "en-US",
    links: &["https://www.bit-hdtv.com/"],
    legacy: &[],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-force-save",
        "native-add-empty",
        "rows-left-out",
        "bithdtv-cookie-refused",
        "bithdtv-relative-details-link",
    ],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Prowlarr's spacing between requests to the site (its default).
pub const SPACING: Duration = Duration::from_secs(2);

/// The ratio and seed time Prowlarr writes for every torrent.
const MINIMUM_RATIO: f64 = 1.0;
const MINIMUM_SEED_TIME: u64 = 172_800;

/// The site's categories: its id, the standard category, its name, in Prowlarr's order.
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("1", 5070, "Anime"),
    ("2", 2050, "Movies/Blu-ray"),
    ("4", 5080, "Documentaries"),
    ("6", 3040, "HQ Audio"),
    ("7", 2000, "Movies"),
    ("8", 3020, "Music Videos"),
    ("9", 8000, "Other"),
    ("5", 5060, "Sports"),
    ("10", 5000, "TV"),
    ("12", 5000, "TV/Seasonpack"),
    ("11", 6000, "XXX"),
];

/// What a search says of a login form instead of the results.
const REFUSED: &str = "BitHDTV answered with its login form: the cookie is not taken (expired or wrong)";

#[derive(Debug)]
pub struct BitHdtv {
    pub(crate) base: String,
    cookie: String,
    pub(crate) caps: Caps,
}

impl BitHdtv {
    /// The cookie required (Prowlarr's validator: checked by the [`Spec`]).
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> BitHdtv {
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
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        BitHdtv { base, cookie: get("cookie").to_string(), caps }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        vec![self.cookie.as_str()]
    }

    /// The search's address; none when the site is not asked (a mode the caps lack, a category
    /// it does not have).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        let imdb = match q.kind {
            SearchType::Tv | SearchType::Movie => term::imdb(q),
            _ => None,
        };
        let (search, options) = match imdb {
            Some(id) => (id, "4"),
            None => {
                let words = term::sanitized(q.q.as_deref().unwrap_or(""));
                let term = match q.kind {
                    SearchType::Tv => format!("{} {}", words.trim(), crate::avistaz::episode_term(q, false)),
                    _ => words,
                };
                (term.trim().to_string(), "0")
            }
        };
        // A child asks its parent's own site category too (observed `movies-bluray`: 2050 is `2`
        // and `7`, so `0`; `lossless`: 3040 is `6` alone, 3000 having none); one site category is
        // asked as it is, none or several as `0`.
        let mut cats = self.caps.map.tracker_categories(&q.categories);
        for &c in q.categories.iter().filter(|&&c| c < 100_000 && c % 1000 != 0) {
            let parent = dredgr_engine::categories::parent(c);
            for m in self.caps.map.mappings.iter().filter(|m| m.standard == parent) {
                if !cats.contains(&m.tracker) {
                    cats.push(m.tracker.clone());
                }
            }
        }
        let cat = match cats.as_slice() {
            [one] => one.as_str(),
            _ => "0",
        };
        let mut query = String::new();
        push_pair(&mut query, "cat", cat);
        push_pair(&mut query, "search", &search);
        push_pair(&mut query, "options", options);
        Some(format!("{}/torrents.php?{query}", self.base.trim_end_matches('/')))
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
        }
    }

    /// A torrent's file, fetched with the cookie.
    pub(crate) fn grab(&self, link: &str) -> GrabRun<'_> {
        GrabRun::with_cookie(&self.cookie, link)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ask,
    Wait,
    Done,
}

/// A BitHDTV search in progress: one request, its redirects followed with the cookie.
pub struct SearchRun<'a> {
    t: &'a BitHdtv,
    clock: Clock<'a>,
    url: Option<String>,
    state: State,
    hops: u32,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::Ask => {
                self.state = State::Wait;
                let headers =
                    vec![("Accept".into(), "text/html".into()), ("Cookie".into(), cookie_header(&self.t.cookie))];
                Step::Request(Request {
                    method: Method::Get,
                    url: self.url.clone().unwrap_or_default(),
                    headers,
                    body: None,
                })
            }
            State::Done => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::Wait => panic!("BitHDTV: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert_eq!(self.state, State::Wait, "BitHDTV: an answer nobody asked for");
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
        self.result = Some(match resp.status {
            s @ (429 | 500..=599) => Err(SearchError::Status(s)),
            _ => read(self.t, &decode(&resp.body), &self.clock, &self.categories),
        });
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

/// .NET's `string.Trim()`: white space as .NET has it, both ends.
fn net_trim(s: &str) -> &str {
    s.trim_matches(char::is_whitespace)
}

struct Selectors {
    needseed: Selector,
    table: Selector,
    password: Selector,
    title: Selector,
    download: Selector,
}

fn selectors() -> &'static Selectors {
    static S: std::sync::OnceLock<Selectors> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let s = |t: &str| Selector::new(t).expect("BitHDTV's selectors compile");
        Selectors {
            needseed: s("#needseed"),
            // `align`'s value in any case, as HTML has it (observed `align-upper`).
            table: s("table[align=center i] + br + table > tbody"),
            password: s("input[type=password]"),
            title: s("a"),
            download: s("a[href^=\"download.php\"]"),
        }
    })
}

/// A row's date, `yyyy-MM-ddHH:mm:ss` (the cell's text, its date and time run together).
fn date_format() -> &'static DateFormat {
    static F: std::sync::OnceLock<DateFormat> = std::sync::OnceLock::new();
    F.get_or_init(|| DateFormat::new("yyyy-MM-ddHH:mm:ss").expect("BitHDTV's date format compiles"))
}

/// The page's releases, in the site's order.
fn read(t: &BitHdtv, text: &str, clock: &Clock<'_>, requested: &[u32]) -> Result<Outcome, SearchError> {
    let mut doc = Document::parse(text);
    let sel = selectors();
    for n in sel.needseed.select_all(&doc, DOCUMENT) {
        doc.detach(n);
    }
    let Some(body) = sel.table.select_first(&doc, DOCUMENT) else {
        // No results table: a login form is a refused cookie (EXPLAINED `bithdtv-cookie-refused`;
        // Prowlarr: no releases); any other page has none.
        if sel.password.select_first(&doc, DOCUMENT).is_some() {
            return Err(SearchError::Response(REFUSED.into()));
        }
        return Ok(Outcome::default());
    };
    let rows: Vec<NodeId> = doc.element_children(body).skip(1).collect();
    let mut releases = Releases::default();
    releases.reserve(rows.len(), 256);
    let mut tally = Rows::default();
    let mut seen = std::collections::HashSet::new();
    for &row in &rows {
        if let Some(Some((release, peers))) = tally.count(torrent(t, &doc, row, clock, requested, &mut seen))? {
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
    t: &BitHdtv,
    doc: &Document,
    row: NodeId,
    clock: &Clock<'_>,
    requested: &[u32],
    seen: &mut std::collections::HashSet<String>,
) -> Result<Option<(Release, Option<u64>)>, SearchError> {
    let sel = selectors();
    let missing = |what: &str| SearchError::Row(format!("a row without its {what}"));
    let cells: Vec<NodeId> = doc.element_children(row).collect();
    let cell = |i: usize| cells.get(i).copied().ok_or_else(|| missing("cells"));
    let link = sel.title.select_first(doc, cell(2)?).ok_or_else(|| missing("title link"))?;
    let href = doc.attr(link, "href").ok_or_else(|| missing("details link"))?;
    // An absolute link as written; a relative details link read against the site's address
    // (EXPLAINED `bithdtv-relative-details-link`; Prowlarr fails the search, or links
    // `file:///..`); another relative link (the download link first: `title-download-first`) is
    // no details link (Prowlarr fails the search).
    let href = net_trim(href);
    let details = if href.contains("://") {
        href.to_string()
    } else if href.contains("details.php") {
        dredgr_engine::release::resolve_url(&t.base, href)
    } else {
        return Err(SearchError::Row(format!("a title link that is not a details link: {href:?}")));
    };
    // A torrent listed twice is one release (the first kept).
    if !seen.insert(details.clone()) {
        return Ok(None);
    }
    let files = count(&doc.text(cell(3)?))?;
    let grabs = count(&doc.text(cell(7)?))?;
    let file = sel
        .download
        .select_first(doc, row)
        .and_then(|a| doc.attr(a, "href"))
        .ok_or_else(|| missing("download link"))?;
    let download = format!("{}{file}", t.base);
    let cat = doc.element_children(cell(1)?).next().ok_or_else(|| missing("category link"))?;
    let cat = doc.attr(cat, "href").ok_or_else(|| missing("category link"))?;
    let category = query_value(cat, "cat").unwrap_or("");
    let date = doc.text(cell(5)?);
    let date = net_trim(&date);
    let published = date_format()
        .parse(date, clock)
        .map_err(|_| SearchError::Row(format!("a date that cannot be read: {date:?}")))?;
    let size = dredgr_engine::release::parse_size(&doc.text(cell(6)?)).map_err(|e| SearchError::Row(e.to_string()))?;
    let seeders = count(net_trim(&doc.text(cell(8)?)))?;
    let leechers = count(net_trim(&doc.text(cell(9)?)))?;
    let (down, up) = match doc.attr(row, "bgcolor") {
        Some("#DDDDDD") => (1.0, 2.0),
        Some("#FFFF99") => (0.0, 1.0),
        Some("#CCFF99") => (0.0, 2.0),
        _ => (1.0, 1.0),
    };
    // A link without a title is no release (Prowlarr drops it).
    let Some(title) = doc.attr(link, "title").filter(|t| !t.trim().is_empty()) else {
        return Ok(None);
    };
    let categories = categories(category);
    if !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    let release = Release {
        title: title.to_string(),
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
        download_volume_factor: Some(down),
        upload_volume_factor: Some(up),
        minimum_ratio: Some(MINIMUM_RATIO),
        minimum_seed_time: Some(MINIMUM_SEED_TIME),
        ..Release::default()
    };
    Ok(Some((release, Some(seeders + leechers))))
}

/// A site category's standard and custom categories.
fn categories(id: &str) -> Vec<u32> {
    CATEGORIES
        .iter()
        .filter(|(tracker, ..)| tracker.eq_ignore_ascii_case(id))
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
    use dredgr_engine::search::{Query, SearchError, SearchType};

    use super::{BitHdtv, REFUSED, decode, read};
    use crate::iptorrents::cookie_header;

    const BASE: &str = "https://www.bit-hdtv.com/";
    const NOW: Timestamp = Timestamp(1_795_000_000);
    const LOCAL: FixedZone = FixedZone(3600);

    fn bh() -> BitHdtv {
        BitHdtv::new(BASE.into(), |n| if n == "cookie" { "uid=1; pass=p-fake" } else { "" })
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

    /// The requests as Prowlarr's (golden `native/bithdtv.json`, `modes-*`, `cats-*`): the term
    /// cleaned but its dots and spaces kept, an episode after a show's name, an IMDb id instead of
    /// the term with `options=4`; one site category as it is, none or several `0`, a child
    /// asking its parent's own category too.
    #[test]
    fn requests_are_prowlarrs() {
        let t = bh();
        let at = |cat: &str, search: &str, options: &str| {
            Some(format!("{BASE}torrents.php?cat={cat}&search={search}&options={options}"))
        };
        let s = |text: &str| q(SearchType::Search, text, "", "", "", vec![]);
        assert_eq!(t.search_url(&s("")), at("0", "", "0"));
        assert_eq!(t.search_url(&s("Some.Film.2020")), at("0", "Some.Film.2020", "0"));
        assert_eq!(t.search_url(&s("  lead  and   trail  ")), at("0", "lead++and+++trail", "0"));
        assert_eq!(
            t.search_url(&s("Some Film (2020) [x] a_b c-d e,f g!h #1 $2 'q' \"r\" *s+ t/u ~v @w")),
            at("0", "Some+Film+(2020)+%5Bx%5D+a_b+c-d+ef+gh+1+2+%27q%27+r+s%2B+t%2Fu+v+%40w", "0")
        );
        assert_eq!(
            t.search_url(&q(SearchType::Tv, "Some Show", "1", "2", "", vec![])),
            at("0", "Some+Show+S01E02", "0")
        );
        assert_eq!(t.search_url(&q(SearchType::Tv, "", "3", "", "", vec![])), at("0", "S03", "0"));
        assert_eq!(
            t.search_url(&q(SearchType::Tv, "Some Show", "1", "2", "tt0320037", vec![])),
            at("0", "tt0320037", "4")
        );
        assert_eq!(
            t.search_url(&q(SearchType::Movie, "Some Film", "", "", "111161", vec![])),
            at("0", "tt0111161", "4")
        );
        let cat = |c: Vec<u32>| t.search_url(&q(SearchType::Search, "", "", "", "", c));
        assert_eq!(cat(vec![2050]), at("0", "", "0"));
        assert_eq!(cat(vec![3040]), at("6", "", "0"));
        assert_eq!(cat(vec![7020, 3040]), at("6", "", "0"));
        assert_eq!(cat(vec![6000]), at("11", "", "0"));
        assert_eq!(cat(vec![100_010]), at("10", "", "0"));
        assert_eq!(cat(vec![100_010, 100_012]), at("0", "", "0"));
        assert_eq!(cat(vec![7020]), None);
        assert_eq!(cat(vec![6010]), None);
    }

    /// The cookie as Prowlarr sends it: a `Set-Cookie`'s attributes left out (observed
    /// `cookie-attrs`).
    #[test]
    fn cookie_attributes_are_left_out() {
        assert_eq!(
            cookie_header(
                "uid=4321; path=/; pass=x; domain=.bit-hdtv.com; Expires=Thu, 01 Jan 2030 00:00:00 GMT; HttpOnly=1"
            ),
            "uid=4321; pass=x"
        );
    }

    fn row(bg: &str, cat: &str, name: &str, cells: &str) -> String {
        format!("<tr{bg}><td></td><td>{cat}</td><td>{name}</td>{cells}<td>up</td></tr>")
    }

    fn page(rows: &str) -> String {
        format!(
            "<html><body><div id=\"needseed\"><table align=\"center\"></table><br><table><tr><td>h</td></tr>{}</table></div><table align=\"CENTER\"><tr><td>form</td></tr></table><br><table><tr><td>header</td></tr>{rows}</table></body></html>",
            row("", CAT, &link(9, "Needs Seed"), CELLS)
        )
    }

    fn link(id: u32, title: &str) -> String {
        format!(
            "<a href=\"https://www.bit-hdtv.com/details.php?id={id}\" title=\"{title}\">x</a> <a href=\"download.php?id={id}\">dl</a>"
        )
    }

    const CAT: &str = "<a href=\"torrents.php?cat=2\">c</a>";
    const CELLS: &str =
        "<td>3</td><td>0</td><td>2026-11-21<br>18:45:00</td><td>8.74<br>GB</td><td>1,234</td><td> 7 </td><td>2</td>";

    /// Rows as Prowlarr reads them (golden `native/bithdtv.json`, `rows`, the variants): the
    /// first row and `#needseed` gone, cells by position, the title from the link's `title`,
    /// the colours' factors; rows Prowlarr fails on left out; a relative details link read
    /// against the site's address.
    #[test]
    fn rows_are_read_as_observed() {
        let clock = Clock { now: NOW, zone: &LOCAL };
        let rows = [
            row(" bgcolor=\"#CCFF99\"", CAT, &link(1, "Some Film"), CELLS),
            row(
                " bgcolor=\"#DDDDDD\"",
                "<a href=\"torrents.php?x=1&amp;cat=10\">c</a>",
                "<a href=\"details.php?id=2\" title=\"Some Show\">x</a><a href=\"download.php?id=2\">d</a>",
                CELLS,
            ),
            row(" bgcolor=\"#ffff99\"", CAT, &link(1, "Twice"), CELLS),
            row("", CAT, &link(3, "Bad Date"), &CELLS.replace("2026-11-21<br>", "2026-11-21 ")),
            row("", CAT, "<a href=\"https://www.bit-hdtv.com/details.php?id=4\" title=\"No Link\">x</a>", CELLS),
            row("", CAT, &link(5, " "), CELLS),
            "<tr><td colspan=\"11\">&nbsp;</td></tr>".to_string(),
        ]
        .concat();
        let out = read(&bh(), &page(&rows), &clock, &[]).expect("read");
        let r: Vec<_> = out.releases.iter().map(|x| x.to_owned()).collect();
        assert_eq!(r.iter().map(|x| x.title.as_str()).collect::<Vec<_>>(), ["Some Film", "Some Show"]);
        assert_eq!(
            (r[0].published, r[0].categories.clone(), r[0].size, r[0].files),
            (Timestamp(1_795_283_100), vec![2050, 100_002], Some(9_384_503_541), Some(3))
        );
        assert_eq!(
            (r[0].guid.as_deref(), r[0].download.as_deref()),
            (Some("https://www.bit-hdtv.com/details.php?id=1"), Some("https://www.bit-hdtv.com/download.php?id=1"))
        );
        assert_eq!((r[0].grabs, r[0].seeders, r[0].leechers), (Some(1234), Some(7), Some(2)));
        assert_eq!(
            (r[0].download_volume_factor, r[0].upload_volume_factor, r[0].minimum_ratio, r[0].minimum_seed_time),
            (Some(0.0), Some(2.0), Some(1.0), Some(172_800))
        );
        assert_eq!(
            (r[1].details.as_deref(), r[1].categories.clone()),
            (Some("https://www.bit-hdtv.com/details.php?id=2"), vec![5000, 100_010])
        );
        assert_eq!((r[1].download_volume_factor, r[1].upload_volume_factor), (Some(1.0), Some(2.0)));
        assert_eq!(out.unread.as_ref().map(|u| u.rows), Some(3));
        let tv = read(&bh(), &page(&rows), &clock, &[5000]).expect("read");
        assert_eq!(tv.releases.iter().map(|x| x.to_owned().title).collect::<Vec<_>>(), ["Some Show"]);
    }

    /// A login form instead of the results fails (EXPLAINED `bithdtv-cookie-refused`); any
    /// other page without the table has no releases (observed `no-table`, `maintenance`).
    #[test]
    fn a_login_form_is_a_refused_cookie() {
        let clock = Clock { now: NOW, zone: &LOCAL };
        let login = "<html><form action=\"takelogin.php\"><input name=\"username\"><input type=\"password\" name=\"password\"></form></html>";
        assert!(matches!(read(&bh(), login, &clock, &[]), Err(SearchError::Response(m)) if m == REFUSED));
        for page in [
            "<html>Site maintenance</html>",
            "",
            "<html><table align=\"center\"></table><br><p>Nothing found!</p></html>",
        ] {
            assert!(read(&bh(), page, &clock, &[]).expect("read").releases.is_empty(), "{page}");
        }
    }

    /// Pages are ISO-8859-1 whatever the header says (observed `latin1`, `utf8`).
    #[test]
    fn pages_are_latin1() {
        assert_eq!(decode(b"Caf\xe9"), "Café");
        assert_eq!(decode("Café".as_bytes()), "CafÃ©");
        assert_eq!(decode(b"plain"), "plain");
    }
}
