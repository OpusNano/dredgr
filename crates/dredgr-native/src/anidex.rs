//! Anidex, whose protocol Prowlarr 2.7.0.5723's `Indexers/Definitions/Anidex.cs` speaks
//! (read as data, the custom-code rule); a public site, no login. Checked against Prowlarr in the
//! mock: goldens `native/anidex.json` and `anidex-clock.json` (`cargo xt compare native anidex`),
//! replayed by `compare_native::replay`.
//!
//! - Search: `GET <base>?page=search&s=upload_timestamp&o=desc&group_id=0&q=<term>[&a=1]
//!   [&id=<categories>][&lang_id=<languages>]`, `Accept: text/html`; the term cleaned and
//!   trimmed, a TV search's `S01E02` added; the categories only when some are asked and not all;
//!   redirects followed. Any answer but 200 fails.
//! - Answer: `div#content table > tbody > tr`; the first cell's link's `id` argument is the
//!   category (a release in none Prowlarr maps is left out), its first image's `title` the
//!   language (` [English]` added to the name); the third cell's `span[title]` the name, its link
//!   the details page (the GUID); size, date (`yyyy-MM-dd HH:mm:ss UTC`), seeders, leechers and
//!   completed in cells 7 to 11; everything free.
//! - Grab: the `/dl/` link, fetched as linked; a row without one gives its magnet (EXPLAINED
//!   `anidex-magnet-only`).

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::css::Selector;
use dredgr_engine::date::{Clock, DateFormat, FixedZone, Timestamp};
use dredgr_engine::definition::Privacy;
use dredgr_engine::html::{DOCUMENT, Document, NodeId};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};

use crate::{Rows, Setting, SettingKind, Spec, push_pair, term};

/// The languages a search can be held to: the site's id and the language, in Prowlarr's order.
const LANGUAGES: &[(&str, &str)] = &[
    ("1", "English"),
    ("2", "Japanese"),
    ("3", "Polish"),
    ("4", "Serbo-Croatian"),
    ("5", "Dutch"),
    ("6", "Italian"),
    ("7", "Russian"),
    ("8", "German"),
    ("9", "Hungarian"),
    ("10", "French"),
    ("11", "Finnish"),
    ("12", "Vietnamese"),
    ("13", "Greek"),
    ("14", "Bulgarian"),
    ("15", "Spanish (Spain)"),
    ("16", "Portuguese (Brazil)"),
    ("17", "Portuguese (Portugal)"),
    ("18", "Swedish"),
    ("19", "Arabic"),
    ("20", "Danish"),
    ("21", "Chinese (Simplified)"),
    ("22", "Bengali"),
    ("23", "Romanian"),
    ("24", "Czech"),
    ("25", "Mongolian"),
    ("26", "Turkish"),
    ("27", "Indonesian"),
    ("28", "Korean"),
    ("29", "Spanish (LATAM)"),
    ("30", "Persian"),
    ("31", "Malaysian"),
];

const SETTINGS: &[Setting] = &[
    Setting {
        name: "authorisedOnly",
        label: "Authorised Only",
        kind: SettingKind::Checkbox,
        help: "Search authorised torrents only",
        required: false,
        default: "false",
    },
    Setting {
        name: "languagesOnly",
        label: "Languages Only",
        kind: SettingKind::MultiSelect(LANGUAGES),
        help: "Search selected languages only. None ticked = ALL.",
        required: false,
        default: "",
    },
];

pub const SPEC: Spec = Spec {
    id: "anidex",
    name: "Anidex",
    implementation: "Anidex",
    description: "Anidex is a Public torrent tracker and indexer, primarily for English fansub groups of anime",
    language: "en-US",
    links: &["https://anidex.info/"],
    legacy: &[],
    privacy: Privacy::Public,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &["native-5xx-asked-again", "native-add-empty", "rows-left-out", "anidex-magnet-only"],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Least time between two requests: Prowlarr's default (Anidex sets none of its own).
pub const SPACING: Duration = Duration::from_secs(2);

const PAGE: u32 = 100;

/// The site's categories: its id, the standard category and its name, in Prowlarr's order.
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("1", 5070, "Anime - Sub"),
    ("2", 5070, "Anime - Raw"),
    ("3", 5070, "Anime - Dub"),
    ("4", 5070, "LA - Sub"),
    ("5", 5070, "LA - Raw"),
    ("6", 7020, "Light Novel"),
    ("7", 7030, "Manga - TLed"),
    ("8", 7030, "Manga - Raw"),
    ("9", 3010, "♫ - Lossy"),
    ("10", 3040, "♫ - Lossless"),
    ("11", 3020, "♫ - Video"),
    ("12", 4050, "Games"),
    ("13", 4010, "Applications"),
    ("14", 6060, "Pictures"),
    ("15", 6000, "Adult Video"),
    ("16", 8000, "Other"),
];

/// Redirects followed for one request, as the other trackers' clients allow.
const MAX_REDIRECTS: u32 = 5;

static UTC: FixedZone = FixedZone(0);

#[derive(Debug)]
pub struct Anidex {
    pub(crate) base: String,
    authorised_only: bool,
    /// The languages chosen, as the user ordered them (`lang_id=30,2,1`, observed `lang-many`).
    languages: Vec<String>,
    pub(crate) caps: Caps,
}

impl Anidex {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> Anidex {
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
            music: Mode { params: vec!["q"] },
            book: Mode { params: vec!["q"] },
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        Anidex {
            base,
            authorised_only: get("authorisedOnly") == "true",
            languages: crate::multi_values(get("languagesOnly")).map(str::to_string).collect(),
            caps,
        }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        Vec::new()
    }

    /// The search's address; none when the site is not asked (a mode or parameter the caps
    /// lack: observed `modes-c`'s movie searches, `tv-imdb`, `music-artist`; a page past the
    /// first, `paging`).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        // Movie searches are not asked: Prowlarr's caps have none (observed `modes-c`).
        if self.caps.answers_empty(q) || self.caps.mode(q.kind).params.is_empty() {
            return None;
        }
        let words = term::sanitized(q.q.as_deref().unwrap_or(""));
        let term = match q.kind {
            SearchType::Tv => format!("{} {}", words.trim(), crate::avistaz::episode_term(q, false)),
            _ => words,
        };
        let mut url = format!("{}?page=search&s=upload_timestamp&o=desc&group_id=0", self.base);
        push_pair(&mut url, "q", term.trim());
        if self.authorised_only {
            url.push_str("&a=1");
        }
        // The categories asked, when they are not all of the site's (observed `cats-*`).
        let cats = self.caps.map.tracker_categories(&q.categories);
        if !cats.is_empty() && CATEGORIES.iter().any(|(id, _, _)| !cats.iter().any(|c| c == id)) {
            url.push_str("&id=");
            url.push_str(&cats.join(","));
        }
        if !self.languages.is_empty() {
            url.push_str("&lang_id=");
            url.push_str(&self.languages.join(","));
        }
        Some(url)
    }

    pub(crate) fn search<'a>(&'a self, query: &Query, clock: Clock<'a>) -> SearchRun<'a> {
        let url = self.search_url(query);
        let state = if url.is_some() { State::Ask } else { State::Done };
        SearchRun {
            t: self,
            url: url.unwrap_or_default(),
            hops: 0,
            state,
            result: None,
            categories: query.categories.clone(),
            clock,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ask,
    Wait,
    Done,
}

pub struct SearchRun<'a> {
    t: &'a Anidex,
    url: String,
    hops: u32,
    state: State,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
    clock: Clock<'a>,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::Ask => {
                self.state = State::Wait;
                Step::Request(Request {
                    method: Method::Get,
                    url: self.url.clone(),
                    headers: vec![("Accept".into(), "text/html".into())],
                    body: None,
                })
            }
            State::Done => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::Wait => panic!("Anidex: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert_eq!(self.state, State::Wait, "Anidex: an answer nobody asked for");
        self.state = State::Done;
        // Redirects followed (observed `redirect-away`).
        if let (300..=399, Some(location)) =
            (resp.status, resp.header("location").map(str::trim).filter(|l| !l.is_empty()))
            && self.hops < MAX_REDIRECTS
        {
            self.hops += 1;
            self.url = dredgr_engine::release::resolve_url(&self.url, location);
            self.state = State::Ask;
            return;
        }
        // Any answer but 200 fails, 204 and 4xx too (observed `e204`, `e403-rows`).
        self.result = Some(match resp.status {
            200 => read(self.t, &String::from_utf8_lossy(&resp.body), &self.clock, &self.categories),
            s => Err(SearchError::Status(s)),
        });
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

struct Selectors {
    rows: Selector,
    dl: Selector,
    magnet: Selector,
    details: Selector,
    title: Selector,
    lang: Selector,
    cat: Selector,
    seeders: Selector,
    leechers: Selector,
    size: Selector,
    added: Selector,
    grabs: Selector,
}

fn selectors() -> &'static Selectors {
    static S: std::sync::OnceLock<Selectors> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let s = |t: &str| Selector::new(t).expect("Anidex's selectors compile");
        Selectors {
            rows: s("div#content table > tbody > tr"),
            dl: s("a[href^=\"/dl/\"]"),
            magnet: s("a[href^=\"magnet:?\"]"),
            details: s("td:nth-child(3) a"),
            title: s("td:nth-child(3) span"),
            lang: s("td:nth-child(1) img"),
            cat: s("td:nth-child(1) a"),
            seeders: s("td:nth-child(9)"),
            leechers: s("td:nth-child(10)"),
            size: s("td:nth-child(7)"),
            added: s("td:nth-child(8)"),
            grabs: s("td:nth-child(11)"),
        }
    })
}

/// .NET's `string.Trim()`: white space as .NET has it, both ends.
fn net_trim(s: &str) -> &str {
    s.trim_matches(char::is_whitespace)
}

/// The page's releases, in the site's order. No term filter (observed `paging`: `zzz` answers
/// every row).
fn read(t: &Anidex, text: &str, clock: &Clock<'_>, requested: &[u32]) -> Result<Outcome, SearchError> {
    let sel = selectors();
    let doc = Document::parse(text);
    let rows = sel.rows.select_all(&doc, DOCUMENT);
    let mut releases = Releases::default();
    releases.reserve(rows.len(), 256);
    let mut tally = Rows::default();
    for row in rows {
        let Some((release, peers)) = tally.count(row_release(t, &doc, row, clock))?.flatten() else { continue };
        if dredgr_engine::categories::wanted(&release.categories, requested) {
            releases.push_with_peers(&release, Some(peers));
        }
    }
    // A row seen twice (a table inside the table) is one release (observed `table-in-table`).
    releases.dedup_by_guid();
    tally.end(releases)
}

/// A row's release and its peers; none for a row Prowlarr leaves out (no name, a category it does
/// not map: observed `title-empty-no-lang`, `cat-unknown`).
fn row_release(
    t: &Anidex,
    doc: &Document,
    row: NodeId,
    clock: &Clock<'_>,
) -> Result<Option<(Release, u64)>, SearchError> {
    let sel = selectors();
    let bad = |m: String| SearchError::Row(m);
    let cell =
        |s: &Selector, what: &str| s.select_first(doc, row).ok_or_else(|| bad(format!("a row without its {what}")));
    // The category: the `id` argument of the first cell's link (a link without one cannot be
    // read: observed `cat-none`, `cat-no-query`, where Prowlarr fails the search).
    let cat_link = cell(&sel.cat, "category link")?;
    let cat = dredgr_engine::filter::query_value(doc.attr(cat_link, "href").unwrap_or(""), "id")
        .ok_or_else(|| bad("a category link without its id".into()))?;
    let categories = t.caps.map.release_categories(&cat);
    let mut title = sel
        .title
        .select_first(doc, row)
        .and_then(|n| doc.attr(n, "title"))
        .map(|v| net_trim(v).to_string())
        .unwrap_or_default();
    if let Some(lang) =
        sel.lang.select_first(doc, row).and_then(|n| doc.attr(n, "title")).map(net_trim).filter(|l| !l.is_empty())
    {
        title.push_str(" [");
        title.push_str(lang);
        title.push(']');
    }
    let details =
        format!("{}{}", t.base, sel.details.select_first(doc, row).and_then(|n| doc.attr(n, "href")).unwrap_or(""));
    let dl = sel.dl.select_first(doc, row).and_then(|n| doc.attr(n, "href"));
    let magnet = sel.magnet.select_first(doc, row).and_then(|n| doc.attr(n, "href"));
    // The file at the `/dl/` link, asked as Prowlarr's client asks it (the base's slash and the
    // link's as one, observed `rows`); a row without one gives its magnet (EXPLAINED
    // `anidex-magnet-only`), one without either the site's address (Prowlarr's).
    let (download, magnet) = match (dl, magnet) {
        (Some(href), _) => (Some(request_url(&format!("{}{href}", t.base))), None),
        (None, Some(m)) => (None, Some(m.to_string())),
        (None, None) => (Some(t.base.clone()), None),
    };
    let count = |s: &Selector, what: &str| -> Result<u64, SearchError> {
        let text = doc.text(cell(s, what)?);
        dredgr_engine::release::parse_count(&text).map_err(|e| bad(format!("{what} {text:?}: {e}")))
    };
    let seeders = count(&sel.seeders, "seeders")?;
    let leechers = count(&sel.leechers, "leechers")?;
    let size_text = doc.text(cell(&sel.size, "size")?);
    let size = dredgr_engine::release::parse_size(net_trim(&size_text))
        .map_err(|e| bad(format!("size {size_text:?}: {e}")))?;
    let grabs = count(&sel.grabs, "completed")?;
    let added =
        doc.attr(cell(&sel.added, "date")?, "title").ok_or_else(|| bad("a date cell without its title".into()))?;
    let published = date(net_trim(added), clock)?;
    if title.is_empty() || categories.is_empty() {
        return Ok(None);
    }
    let release = Release {
        title,
        guid: Some(details.clone()),
        details: Some(details),
        download,
        magnet,
        categories,
        size: Some(size),
        grabs: Some(grabs),
        seeders: Some(seeders),
        published,
        download_volume_factor: Some(0.0),
        upload_volume_factor: Some(1.0),
        ..Release::default()
    };
    Ok(Some((release, seeders + leechers)))
}

/// A row's date as Prowlarr reads it: `yyyy-MM-dd HH:mm:ss UTC` exactly (`UTC` as written,
/// observed `added-lower-utc`, `added-gmt`), in UTC.
fn date(text: &str, clock: &Clock<'_>) -> Result<Timestamp, SearchError> {
    static FORMAT: std::sync::OnceLock<DateFormat> = std::sync::OnceLock::new();
    let bad = || SearchError::Row(format!("date {text:?} is not yyyy-MM-dd HH:mm:ss UTC"));
    let at = text.strip_suffix(" UTC").ok_or_else(bad)?;
    let f = FORMAT.get_or_init(|| DateFormat::new("yyyy-MM-dd HH:mm:ss").expect("the format compiles"));
    f.parse(at, &Clock { now: clock.now, zone: &UTC }).map_err(|_| bad())
}

/// An address as Prowlarr's client asks it: the slashes that start its path as one (observed
/// `rows`: the link `<base>/dl/5101` asked as `/dl/5101`).
fn request_url(url: &str) -> String {
    let Some(at) = url.find("://").map(|i| i + 3) else { return url.to_string() };
    let Some(path) = url[at..].find('/').map(|i| at + i) else { return url.to_string() };
    let rest = url[path..].trim_start_matches('/');
    format!("{}/{rest}", &url[..path])
}

#[cfg(test)]
mod tests {
    use dredgr_engine::search::{Query, SearchType};

    use super::*;

    fn anidex(settings: &[(&str, &str)]) -> Anidex {
        Anidex::new("https://anidex.info/".into(), |n| settings.iter().find(|(k, _)| *k == n).map_or("", |(_, v)| v))
    }

    fn q(kind: SearchType, term: Option<&str>, cats: &[u32]) -> Query {
        Query { kind, q: term.map(str::to_string), categories: cats.to_vec(), ..Query::default() }
    }

    fn clock() -> Clock<'static> {
        Clock { now: Timestamp(1_800_000_000), zone: &UTC }
    }

    const S: &str = "https://anidex.info/?page=search&s=upload_timestamp&o=desc&group_id=0&q=";

    /// The searches as Prowlarr sends them (observed `modes-*`, `cats-*`, `authorised`,
    /// `lang-many`).
    #[test]
    fn searches_are_prowlarrs() {
        let a = anidex(&[]);
        assert_eq!(
            a.search_url(&q(SearchType::Search, Some("  lead  and   trail  "), &[])).unwrap(),
            format!("{S}lead++and+++trail")
        );
        let mut tv = q(SearchType::Tv, Some("Some Show"), &[5070]);
        tv.season = Some("1".into());
        tv.ep = Some("2".into());
        assert_eq!(a.search_url(&tv).unwrap(), format!("{S}Some+Show+S01E02&id=1,2,3,4,5"));
        assert_eq!(a.search_url(&q(SearchType::Search, None, &[7000])).unwrap(), format!("{S}&id=6,7,8"));
        assert_eq!(a.search_url(&q(SearchType::Search, None, &[100003])).unwrap(), format!("{S}&id=3"));
        let all = [5070, 7020, 7030, 3010, 3040, 3020, 4050, 4010, 6060, 6000, 8000];
        assert_eq!(a.search_url(&q(SearchType::Search, None, &all)).unwrap(), S, "every category is none");
        assert_eq!(
            a.search_url(&q(SearchType::Search, None, &[2000])),
            None,
            "only a category the site lacks: not asked (observed `cats-a` `movies`)"
        );
        assert_eq!(a.search_url(&q(SearchType::Movie, Some("x"), &[])), None, "no movie searches");
        let both = anidex(&[("authorisedOnly", "true"), ("languagesOnly", "30,2,1")]);
        assert_eq!(
            both.search_url(&q(SearchType::Search, Some("x y"), &[5070, 7020])).unwrap(),
            format!("{S}x+y&a=1&id=1,2,3,4,5,6&lang_id=30,2,1")
        );
    }

    fn row(cells: &str) -> String {
        format!(
            "<html><body><div id=\"content\"><table><thead><tr><th>C</th></tr></thead><tbody><tr>{cells}</tr></tbody></table></div></body></html>"
        )
    }

    fn cells(cat: &str, lang: &str, title: &str, links: &str, added: &str, counts: (&str, &str, &str)) -> String {
        format!(
            "<td><a href=\"{cat}\">c</a>{lang}</td><td></td><td><a href=\"/torrent/1\"><span title=\"{title}\">t</span></a></td><td></td><td>{links}</td><td></td><td>1.5 GB</td><td title=\"{added}\">x</td><td>{}</td><td>{}</td><td>{}</td>",
            counts.0, counts.1, counts.2
        )
    }

    fn one(html: &str) -> Result<Outcome, SearchError> {
        read(&anidex(&[]), html, &clock(), &[])
    }

    /// Rows read as Prowlarr reads them (observed `rows`, `lang-*`, `title-*`, `seeders-*`,
    /// `added-*`, `cat-*`).
    #[test]
    fn rows_are_read_as_prowlarr_reads_them() {
        let html = row(&cells(
            "/?id=7",
            "<img title=\" English \">",
            " Name ",
            "<a href=\"/dl/1\">d</a><a href=\"magnet:?xt=1\">m</a>",
            "2025-01-15 12:34:56 UTC",
            ("1,234", "x", "-3"),
        ));
        let r = one(&html).unwrap().releases;
        let r = r.iter().next().unwrap();
        assert_eq!(r.title(), "Name [English]");
        assert_eq!(r.categories(), [7030, custom_id("7")]);
        assert_eq!(r.guid(), Some("https://anidex.info//torrent/1"));
        assert_eq!(r.download(), Some("https://anidex.info/dl/1"));
        assert_eq!(r.magnet(), None, "the file, not the magnet");
        assert_eq!((r.seeders, r.peers(), r.grabs), (Some(1234), Some(1234), Some(3)));
        assert_eq!(r.published, Timestamp(1_736_944_496));
        assert_eq!(r.size, Some(1_610_612_736));
        // A magnet only: the magnet.
        let html = row(&cells(
            "/?id=1",
            "",
            "N",
            "<a href=\"magnet:?xt=1\">m</a>",
            "2025-01-15 12:34:56 UTC",
            ("1", "1", "1"),
        ));
        let out = one(&html).unwrap().releases;
        assert_eq!(
            (out.iter().next().unwrap().download(), out.iter().next().unwrap().magnet()),
            (None, Some("magnet:?xt=1"))
        );
        // No name and no language, or a category Prowlarr does not map: left out quietly.
        for html in [
            row(&cells("/?id=1", "", "", "", "2025-01-15 12:34:56 UTC", ("1", "1", "1"))),
            row(&cells("/?id=99", "", "N", "", "2025-01-15 12:34:56 UTC", ("1", "1", "1"))),
        ] {
            let o = one(&html).unwrap();
            assert_eq!((o.releases.len(), o.unread.is_some()), (0, false));
        }
        // Rows that cannot be read: a date otherwise written, no `id`, too few cells.
        for html in [
            row(&cells("/?id=1", "", "N", "", "2025-01-15 12:34:56 utc", ("1", "1", "1"))),
            row(&cells("/", "", "N", "", "2025-01-15 12:34:56 UTC", ("1", "1", "1"))),
            row(&cells("/?id=1", "", "N", "", "2025-01-15 12:34:56 UTC", ("3000000000", "1", "1"))),
            row("<td><a href=\"/?id=1\">c</a></td><td></td><td><span title=\"N\">n</span></td>"),
        ] {
            assert!(matches!(one(&html), Err(SearchError::Row(_))), "{html}");
        }
    }

    #[test]
    fn links_are_asked_as_prowlarr_asks_them() {
        assert_eq!(request_url("http://h:1//dl/5"), "http://h:1/dl/5");
        assert_eq!(request_url("http://h:1/dl/5?x=1"), "http://h:1/dl/5?x=1");
    }
}
