//! DonTorrent (`dontorrent.bargains` in 2026-12, its address changes often), the leading public
//! Spanish site of movies, series and documentaries: HTML pages, no login, no API but the one
//! guarding downloads. Prowlarr never had it; Jackett 0.25.103's `DonTorrent.cs` (read as data,
//! the custom-code rule) is the reference it is checked against in the mock: golden
//! `jackett-0.25.103/native/dontorrent.json` (`cargo xt compare jackett dontorrent`), replayed by
//! `compare_jackett::replay`. The pages' shape is the one Jackett's selectors read; nothing here
//! was read from the site itself.
//!
//! - The term: `-._()@/\[]+%` spaces, then as MejorTorrent's (an `S01E02` dropped, a year at
//!   the end taken off, the words `español`, `spanish`, `castellano`, `spa` dropped). A term of
//!   less than two characters is answered empty without asking (the site asks for two); no term
//!   asks the newest torrents.
//! - Search: `POST <base>buscar`, form `valor=<term>&Buscar=Buscar&p=<n>`, `Referer` the site;
//!   one 503 (the site's "estamos saturados" page) asked again once. Rows: `li`s of the
//!   `#buscador` card's list (`span > a`, the quality in `span > span`); pages follow while the
//!   rows read stay below the total the first page states (`p.lead > b`, the second), at most
//!   [`PAGES`]. Newest: `GET <base>ultimos`, the `a.text-primary` links of `#ultimos_torrents`,
//!   the quality in the element after the link when it is bracketed.
//! - A row's kind is its page's address: `/pelicula/`, `/serie/`, `/documental/` (Movies, TV,
//!   TV/Documentary); another is left out. Each page is asked once per search, and what it shows
//!   is kept for the next searches ([`crate::kept`]): a movie's a day, a series' or
//!   documentary's an hour, read again sooner when the list shows the row with another title or
//!   quality. With "Match words in title" (on by default) a search's row whose title lacks a word of the term (above two
//!   characters, case and accents aside) is left out before its page is asked. Details links
//!   are resolved against the site (EXPLAINED `dontorrent-details-link`).
//! - Releases, in the dotted scene form Jackett writes: a movie `<name>.<year>.<quality>.SPANISH`
//!   (the year `div.d-inline-block.ml-2 > p.m-1 > a`, the size the second of two
//!   `div.text-center > div.d-inline-block`); a series or documentary a release per episode row
//!   of its table, `<name>.S01E02[.<episode's title>].<quality>.SPANISH`, `1x03 al 1x04` and
//!   `1x03 - 04` as `S01E03-E04`, the season the title's (`- 2ª Temporada`, a `Miniserie` 1)
//!   or else the episode's own (EXPLAINED `dontorrent-season`). The name is the title before
//!   its season and its first bracket, runs of spaces and `:-._` a dot; the title's bracketed
//!   tags follow the quality (`V. Extendida` `Directors.Cut`, `Subs. integrados` `HC`), joined
//!   by a dot (EXPLAINED `dontorrent-tags`). A season or episode asked keeps only the episodes
//!   of it (EXPLAINED `dontorrent-season`). Dates: an episode's `yyyy-MM-dd` at midnight in
//!   Madrid, else the search's time (the site shows none for movies). No seeders or peers, and
//!   no size where the page shows none (EXPLAINED `dontorrent-made-up`: Jackett guesses them).
//!   Free: nothing counts down.
//! - Downloads sit behind a proof of work, solved at grab time: the release's link is
//!   `<base>api_validate_pow.php?tabla=<table>&content_id=<id>` (the button's `data-tabla` and
//!   `data-content-id`); the grab POSTs `{"action":"generate",...}` there for a challenge,
//!   finds the first nonce whose SHA-256 of `<challenge><nonce>` starts with three hex zeros,
//!   POSTs `{"action":"validate",...}` for the torrent's address and fetches it. A button
//!   without them whose link is a real address is that address. A refusal fails the grab
//!   (EXPLAINED `dontorrent-grab-refused`).
//! - Failures: a list page answered other than 2xx fails the search, redirects followed on the
//!   site; a newest page without its list fails it too (EXPLAINED `dontorrent-newest-other`). A row's page gone (404, 410) or failing
//!   (500), or without its download block, leaves the row out (`rows-left-out`); any other
//!   status fails the search.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id, wanted};
use dredgr_engine::css::Selector;
use dredgr_engine::date::{Clock, Timestamp};
use dredgr_engine::definition::Privacy;
use dredgr_engine::html::{DOCUMENT, Document, NodeId};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases, parse_size, resolve_url};
use dredgr_engine::search::{Grabbed, Method, Outcome, Query, Request, Response, SearchError, Step};

use crate::kept::Kept;
use crate::mejortorrent::{site_date, site_term, spaced, words};
use crate::sha256::sha256;
use crate::{Rows, Setting, SettingKind, Spec};

pub const SPEC: Spec = Spec {
    id: "dontorrent",
    name: "DonTorrent",
    implementation: "DonTorrent",
    description: "DonTorrent is a SPANISH Public tracker for MOVIES / TV / GENERAL",
    language: "es-ES",
    links: &["https://dontorrent.bargains/"],
    legacy: &[
        "https://dontorrent.pink/",
        "https://dontorrent.reisen/",
        "https://dontorrent.racing/",
        "https://dontorrent.rocks/",
        "https://dontorrent.science/",
        "https://dontorrent.support/",
        "https://dontorrent.review/",
        "https://dontorrent.management/",
        "https://dontorrent.soccer/",
        "https://dontorrent.supply/",
        "https://dontorrent.moi/",
        "https://dontorrent.meme/",
        "https://dontorrent.channel/",
        "https://dontorrent.diy/",
        "https://dontorrent.tips/",
        "https://dontorrent.shopping/",
    ],
    privacy: Privacy::Public,
    settings: &[Setting {
        name: "matchWords",
        label: "Match words in title",
        kind: SettingKind::Checkbox,
        help: "Leave out a search's rows whose title lacks a word of the term (the site's search is loose)",
        required: false,
        default: "true",
    }],
    compared_with: "0.25.103",
    declared: &[
        "native-add-empty",
        "rows-left-out",
        "dontorrent-season",
        "dontorrent-tags",
        "dontorrent-made-up",
        "dontorrent-tv-parent",
        "dontorrent-details-link",
        "dontorrent-grab-refused",
        "dontorrent-newest-other",
    ],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Least time between two requests to the site: Jackett's, which keeps under the request limit
/// of the site's Cloudflare.
pub const SPACING: Duration = Duration::from_millis(2100);

/// The site's kinds: (the part of a row's address, the standard category, the description).
const CATEGORIES: &[(&str, u32, &str)] =
    &[("pelicula", 2000, "Movies"), ("serie", 5000, "TV"), ("documental", 5080, "TV/Documentary")];

/// The search pages asked at most. Jackett asks until the total is read; every row costs a page
/// more at [`SPACING`], so a loose term is held within the apps' patience.
const PAGES: u32 = 5;

/// Redirects followed on the site for one page.
const MAX_REDIRECTS: u32 = 4;

/// What the caps offer.
const PAGE: u32 = 100;

/// The download API, under the site.
const POW_API: &str = "api_validate_pow.php";

/// Hex zeros the proof of work's digest starts with (Jackett's).
const POW_ZEROS: usize = 3;

/// Nonces tried at most: 16^3 are needed on average, so this many fail only a broken challenge.
const POW_TRIES: u64 = 1 << 24;

#[derive(Debug)]
pub struct DonTorrent {
    pub(crate) base: String,
    pub(crate) caps: Caps,
    match_words: bool,
    kept: Kept<Page>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Movie,
    Series,
    Documentary,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Movie => "pelicula",
            Kind::Series => "serie",
            Kind::Documentary => "documental",
        }
    }

    /// The kind of a row by its page's address; none: another kind.
    fn of(details: &str) -> Option<Kind> {
        [Kind::Movie, Kind::Series, Kind::Documentary]
            .into_iter()
            .find(|k| details.contains(&format!("/{}/", k.name())))
    }

    fn categories(self) -> Vec<u32> {
        let standard = CATEGORIES.iter().find(|c| c.0 == self.name()).map_or(0, |c| c.1);
        vec![standard, custom_id(self.name())]
    }
}

/// A list's row, its page still to be read.
#[derive(Debug)]
struct Row {
    kind: Kind,
    title: String,
    quality: String,
    details: String,
}

impl Row {
    /// The row as the list shows it: a page kept for it is read again when this changes.
    fn shown(&self) -> String {
        format!("{}\n{}", self.title, self.quality)
    }
}

/// What a search asks and keeps, from its query.
#[derive(Debug, Default, PartialEq)]
struct Plan {
    /// The term asked of the site; none: the newest torrents.
    term: Option<String>,
    season: Option<u32>,
    episode: Option<u32>,
    /// The words a row's title must hold.
    words: Vec<String>,
}

impl DonTorrent {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> DonTorrent {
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
            limits: Some((PAGE, PAGE)),
            search: Mode { params: vec!["q"] },
            tv: Mode { params: vec!["q", "season", "ep"] },
            movie: Mode { params: vec!["q"] },
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        DonTorrent { base, caps, match_words: get("matchWords") != "false", kept: Kept::default() }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        Vec::new()
    }

    /// What `q` asks; none when the site is not asked (a mode, parameter or category the caps
    /// lack, or a term too short to ask).
    fn plan(&self, q: &Query) -> Option<Plan> {
        if self.caps.answers_empty(q) {
            return None;
        }
        let raw = q.q.as_deref().unwrap_or("");
        let punct: String = raw.chars().map(|c| if "-._()@/\\[]+%".contains(c) { ' ' } else { c }).collect();
        let (term, _) = site_term(&punct);
        if !raw.trim().is_empty() && term.chars().count() < 2 {
            return None;
        }
        let number = |v: &Option<String>| v.as_deref().and_then(|s| s.trim().parse::<u32>().ok()).filter(|&n| n > 0);
        let season = number(&q.season);
        let episode = season.and(number(&q.ep));
        let words = if self.match_words {
            words(&term).into_iter().filter(|w| w.chars().count() > 2).collect()
        } else {
            Vec::new()
        };
        Some(Plan { term: Some(term).filter(|t| !t.is_empty()), season, episode, words })
    }

    /// The request of a list page: the search's page `page`, or the newest torrents.
    fn list_request(&self, plan: &Plan, page: u32) -> Request {
        match &plan.term {
            None => get(format!("{}ultimos", self.base)),
            Some(term) => {
                let mut body = String::from("valor=");
                dredgr_engine::filter::push_url_encoded(term, &mut body);
                body.push_str(&format!("&Buscar=Buscar&p={page}"));
                let headers = vec![("Accept".into(), "text/html".into()), ("Referer".into(), self.base.clone())];
                Request { method: Method::Post, url: format!("{}buscar", self.base), headers, body: Some(body) }
            }
        }
    }

    pub(crate) fn search<'a>(&'a self, query: &'a Query, clock: Clock<'a>) -> SearchRun<'a> {
        let plan = self.plan(query);
        let (state, request) = match &plan {
            Some(p) => (State::Ask, self.list_request(p, 1)),
            None => (State::Done, get(String::new())),
        };
        SearchRun {
            t: self,
            query,
            plan: plan.unwrap_or_default(),
            state,
            request,
            hops: 0,
            asked_again: false,
            page: 1,
            total: None,
            read: 0,
            more: false,
            rows: Vec::new(),
            next_row: 0,
            seen: HashSet::new(),
            guids: HashSet::new(),
            releases: Releases::default(),
            tally: Rows::default(),
            result: None,
            clock,
        }
    }

    pub(crate) fn grab(&self, link: &str) -> GrabRun {
        let stage = match pow_target(link) {
            Some((api, tabla, id)) => Stage::Generate { api, tabla, id },
            None => Stage::File,
        };
        GrabRun { url: link.to_string(), stage, hops: 0, waiting: false, result: None }
    }

    /// A link as the site writes it (absolute, or from its root), under the site's address.
    fn link(&self, href: &str) -> String {
        resolve_url(&self.base, href.trim())
    }

    /// The download link of a button: the proof of work's for its `data-tabla` and
    /// `data-content-id`, else its own address when it is one.
    fn download_link(&self, doc: &Document, a: NodeId) -> Option<String> {
        let id = doc
            .attr(a, "data-content-id")
            .map(str::trim)
            .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()));
        let tabla = doc
            .attr(a, "data-tabla")
            .map(str::trim)
            .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'));
        if let (Some(id), Some(tabla)) = (id, tabla) {
            return Some(format!("{}{POW_API}?tabla={tabla}&content_id={id}", self.base));
        }
        let href = doc
            .attr(a, "href")
            .map(str::trim)
            .filter(|h| !h.is_empty() && !h.starts_with('#') && !h.to_ascii_lowercase().starts_with("javascript:"))?;
        Some(self.link(href))
    }
}

/// The API's address, table and content id of a proof of work's link; none: another link.
fn pow_target(link: &str) -> Option<(String, String, String)> {
    let (path, query) = link.split_once('?')?;
    if !path.ends_with(&format!("/{POW_API}")) {
        return None;
    }
    let value = |name: &str| {
        query
            .split('&')
            .find_map(|p| p.strip_prefix(name)?.strip_prefix('='))
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    };
    Some((path.to_string(), value("tabla")?, value("content_id")?))
}

/// The first nonce whose SHA-256 of `<challenge><nonce>` in hex starts with [`POW_ZEROS`]
/// zeros.
fn solve(challenge: &str) -> Option<u64> {
    let mut text = String::with_capacity(challenge.len() + 20);
    (0..POW_TRIES).find(|n| {
        text.clear();
        text.push_str(challenge);
        text.push_str(&n.to_string());
        let d = sha256(text.as_bytes());
        let hex_digit = |i: usize| if i.is_multiple_of(2) { d[i / 2] >> 4 } else { d[i / 2] & 0x0f };
        (0..POW_ZEROS).all(|i| hex_digit(i) == 0)
    })
}

/// The name of a series' or documentary's title before its season, and the season it states:
/// `- 2ª Temporada` (or `º`, or none), `- Miniserie` season 1.
fn title_season(title: &str) -> (Option<&str>, Option<u32>) {
    let lower = title.to_lowercase();
    let offsets_are_titles = lower.len() == title.len();
    for (at, _) in lower.match_indices('-') {
        let rest = lower[at + 1..].trim_start();
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let season = if digits > 0 {
            let after = rest[digits..].trim_start_matches(['ª', 'º']);
            (after.starts_with(char::is_whitespace) && after.trim_start().starts_with("temporada"))
                .then(|| rest[..digits].parse::<u32>().ok())
                .flatten()
        } else {
            rest.starts_with("miniserie").then_some(1)
        };
        if let Some(s) = season {
            return (offsets_are_titles.then(|| title[..at].trim_end()), Some(s));
        }
    }
    (None, None)
}

/// A title's name in dotted form: before its season and its first bracket, runs of white space
/// and `:-._` one dot, none at the ends.
fn dotted_name(title: &str) -> String {
    let name = title_season(title).0.filter(|n| !n.trim().is_empty()).unwrap_or(title);
    let name = name.split(['(', '[']).next().unwrap_or(name);
    dotted(name)
}

/// Runs of white space and `:-._` one dot, none at the ends.
fn dotted(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for part in text.split(|c: char| c.is_whitespace() || ":-._".contains(c)).filter(|p| !p.is_empty()) {
        if !out.is_empty() {
            out.push('.');
        }
        out.push_str(part);
    }
    out
}

/// The title's bracketed tags, upper case, in dotted form: `V. Extendida` `Directors.Cut`,
/// `Subs. integrados` `HC`, one equal to the quality left out.
fn tags(title: &str, quality: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = title;
    while let Some(open) = rest.find(['(', '[']) {
        let inner = &rest[open + 1..];
        let Some(close) = inner.find([')', ']']) else { break };
        let tag = inner[..close].trim().to_uppercase();
        rest = &inner[close + 1..];
        let tag = match tag.as_str() {
            "V. EXTENDIDA" => "Directors.Cut".to_string(),
            "SUBS. INTEGRADOS" => "HC".to_string(),
            _ => dotted(&tag),
        };
        if !tag.is_empty() && !tag.eq_ignore_ascii_case(quality) {
            out.push(tag);
        }
    }
    out
}

/// The quality as the lists write it: its brackets off, dashes dots.
fn clean_quality(text: &str) -> String {
    text.trim().trim_matches(['(', ')']).trim().replace('-', ".")
}

/// An episode cell's first `<s>x<e>` (and `-`, `al` or another `<s>x` to the range's last):
/// the season, the first and last episode, and the text after it.
fn episode(cell: &str) -> Option<(u32, u32, u32, &str)> {
    let b = cell.as_bytes();
    let digits = |from: usize| b[from..].iter().take_while(|c| c.is_ascii_digit()).count();
    let num = |from: usize, n: usize| cell[from..from + n].parse::<u32>().ok();
    let mut i = 0;
    while i < b.len() {
        let s = digits(i);
        if s == 0 {
            i += 1;
            continue;
        }
        if i + s < b.len() && matches!(b[i + s], b'x' | b'X') && digits(i + s + 1) > 0 {
            let e_at = i + s + 1;
            let e = digits(e_at);
            let (season, from) = (num(i, s)?, num(e_at, e)?);
            let mut end = e_at + e;
            let mut to = from;
            let ws = |at: usize| at + cell[at..].len() - cell[at..].trim_start().len();
            let mut j = ws(end);
            let sep = if cell[j..].starts_with('-') {
                Some(1)
            } else if cell[j..].len() >= 2 && cell[j..j + 2].eq_ignore_ascii_case("al") {
                Some(2)
            } else {
                None
            };
            if let Some(n) = sep {
                j = ws(j + n);
                let d = digits(j);
                let (k, d) = if d > 0 && j + d < b.len() && matches!(b[j + d], b'x' | b'X') && digits(j + d + 1) > 0 {
                    (j + d + 1, digits(j + d + 1))
                } else {
                    (j, d)
                };
                if d > 0
                    && let Some(n) = num(k, d)
                {
                    to = n;
                    end = k + d;
                }
            }
            return Some((season, from, to.max(from), &cell[end..]));
        }
        i += s;
    }
    None
}

/// The title an episode's cell gives after its number, in dotted form: a leading dash off, and
/// trailing dots and ellipses.
fn episode_title(rest: &str) -> String {
    let t = rest.trim();
    let t = t.strip_prefix('-').unwrap_or(t).trim();
    dotted(t.trim_end_matches(['…', '.', ' ']))
}

struct Selectors {
    newest_list: Selector,
    newest: Selector,
    results: Selector,
    total: Selector,
    result_link: Selector,
    result_quality: Selector,
    info: Selector,
    button: Selector,
    button_fallback: Selector,
    year: Selector,
    size: Selector,
    episodes: Selector,
    episode_link: Selector,
}

fn selectors() -> &'static Selectors {
    static S: std::sync::OnceLock<Selectors> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let s = |t: &str| Selector::new(t).expect("DonTorrent's selectors compile");
        Selectors {
            newest_list: s("div.seccion#ultimos_torrents"),
            newest: s("div.seccion#ultimos_torrents a.text-primary"),
            results: s("div.seccion#buscador > div.card > div.card-body > ul > li"),
            total: s("div.seccion#buscador > div.card > div.card-body > p.lead > b"),
            result_link: s("span > a"),
            result_quality: s("span > span"),
            info: s("div.descargar div.card > div.card-body"),
            button: s("a.protected-download"),
            button_fallback: s("div.text-center a"),
            year: s("div.d-inline-block.ml-2 > p.m-1 > a"),
            size: s("div.text-center > div.d-inline-block"),
            episodes: s("div.descargar div.card > div.card-body > div.d-inline-block > table.table > tbody > tr"),
            episode_link: s("td > a.protected-download"),
        }
    })
}

/// A row read from its link and quality's text; none: a kind the site's others are.
fn read_row(t: &DonTorrent, doc: &Document, a: NodeId, quality: &str) -> Result<Option<Row>, SearchError> {
    let href = doc
        .attr(a, "href")
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .ok_or_else(|| SearchError::Row("a row without its link".into()))?;
    let title = spaced(&doc.text(a));
    let title = spaced(title.strip_suffix('.').unwrap_or(&title));
    if title.is_empty() {
        return Err(SearchError::Row("a row without its title".into()));
    }
    let details = t.link(href);
    Ok(Kind::of(&details).map(|kind| Row { kind, title, quality: clean_quality(quality), details }))
}

/// A list page read: its rows in the site's order (each read or why not); for a search, how
/// many `li`s it shows and the total it states.
type ListPage = (Vec<Result<Row, SearchError>>, usize, Option<usize>);

fn read_list(t: &DonTorrent, text: &str, newest: bool) -> Result<ListPage, SearchError> {
    let sel = selectors();
    let doc = Document::parse(text);
    let mut rows = Vec::new();
    if newest {
        if sel.newest_list.select_first(&doc, DOCUMENT).is_none() {
            return Err(SearchError::Response("the newest torrents' page shows no list".into()));
        }
        for a in sel.newest.select_all(&doc, DOCUMENT) {
            let quality = doc
                .following_elements(a)
                .next()
                .map(|q| doc.text(q))
                .filter(|q| q.contains(['(', ')']))
                .unwrap_or_default();
            if let Some(read) = read_row(t, &doc, a, &quality).transpose() {
                rows.push(read);
            }
        }
        return Ok((rows, 0, None));
    }
    let items = sel.results.select_all(&doc, DOCUMENT);
    if items.first().is_some_and(|&li| doc.text(li).contains("Introduce alguna palabra")) {
        return Ok((rows, 0, None));
    }
    let total = sel.total.select_all(&doc, DOCUMENT).get(1).and_then(|&b| doc.text(b).trim().parse::<usize>().ok());
    for &li in &items {
        let Some(a) = sel.result_link.select_first(&doc, li) else { continue };
        let quality = sel.result_quality.select_first(&doc, li).map(|q| doc.text(q)).unwrap_or_default();
        if let Some(read) = read_row(t, &doc, a, &quality).transpose() {
            rows.push(read);
        }
    }
    Ok((rows, items.len(), total))
}

/// What a row's page shows, kept between searches ([`Kept`]): the same for every search that
/// lists the row, which the row's title, quality and the query make releases of.
#[derive(Debug)]
enum Page {
    Movie {
        link: String,
        year: Option<String>,
        size: Option<i64>,
    },
    /// A series' or documentary's episode rows that have a download link.
    Episodes(Vec<Episode>),
}

#[derive(Debug)]
struct Episode {
    link: String,
    /// The first cell's text, spaced.
    cell: String,
    date: Option<Timestamp>,
}

/// How long a row's page is kept: a movie's a day; a series' or documentary's an hour, as it
/// gains episodes (the list shows the row the same way meanwhile).
fn life(kind: Kind) -> i64 {
    match kind {
        Kind::Movie => 24 * 3600,
        Kind::Series | Kind::Documentary => 3600,
    }
}

/// The page of a row of `kind` at `details`; an error leaves the row out.
fn read_page(t: &DonTorrent, kind: Kind, details: &str, page: &str) -> Result<Page, SearchError> {
    let sel = selectors();
    let doc = Document::parse(page);
    let Some(info) = sel.info.select_first(&doc, DOCUMENT) else {
        return Err(SearchError::Row(format!("the page {details} shows no download block")));
    };
    if kind == Kind::Movie {
        let button = sel.button.select_first(&doc, info).or_else(|| sel.button_fallback.select_first(&doc, info));
        let Some(link) = button.and_then(|a| t.download_link(&doc, a)) else {
            return Err(SearchError::Row(format!("the page {details} shows no download link")));
        };
        let year = sel.year.select_first(&doc, DOCUMENT).map(|y| doc.text(y).trim().to_string()).filter(|y| {
            y.len() == 4 && (y.starts_with("19") || y.starts_with("20")) && y.bytes().all(|b| b.is_ascii_digit())
        });
        let blocks = sel.size.select_all(&doc, info);
        let size = (blocks.len() == 2)
            .then(|| doc.element_children(blocks[1]).find(|&p| doc.name(p) == "p"))
            .flatten()
            .and_then(|p| parse_size(&doc.text(p)).ok())
            .filter(|&n| n > 0);
        return Ok(Page::Movie { link, year, size });
    }
    let rows = sel.episodes.select_all(&doc, DOCUMENT);
    if rows.is_empty() {
        return Err(SearchError::Row(format!("the page {details} shows no episodes")));
    }
    let mut out = Vec::new();
    for &tr in &rows {
        let Some(link) = sel.episode_link.select_first(&doc, tr).and_then(|a| t.download_link(&doc, a)) else {
            continue;
        };
        let cells: Vec<NodeId> = doc.element_children(tr).collect();
        let Some(&cell) = cells.first() else { continue };
        let date = cells.get(2).and_then(|&c| site_date(&doc.text(c)));
        out.push(Episode { link, cell: spaced(&doc.text(cell)), date });
    }
    Ok(Page::Episodes(out))
}

#[derive(Debug, PartialEq, Eq)]
enum State {
    Ask,
    Wait,
    Done,
}

/// A search in progress: a list page, then the page of each row it keeps, then the next list
/// page of a search.
pub struct SearchRun<'a> {
    t: &'a DonTorrent,
    query: &'a Query,
    plan: Plan,
    state: State,
    request: Request,
    hops: u32,
    /// Whether the list page now asked was answered 503 once already.
    asked_again: bool,
    page: u32,
    /// The search's rows as the first page states them.
    total: Option<usize>,
    /// The search's `li`s read so far.
    read: usize,
    /// Whether another search page is to be asked.
    more: bool,
    rows: Vec<Row>,
    /// The row whose page is asked or next to ask; `rows.len()`: the list page is asked.
    next_row: usize,
    /// The rows' pages already kept this search.
    seen: HashSet<String>,
    guids: HashSet<String>,
    releases: Releases,
    tally: Rows,
    result: Option<Result<Outcome, SearchError>>,
    clock: Clock<'a>,
}

fn get(url: String) -> Request {
    Request { method: Method::Get, url, headers: vec![("Accept".into(), "text/html".into())], body: None }
}

/// Where a redirect sends `from`; none when `resp` is none.
fn redirect(from: &str, resp: &Response) -> Option<Result<String, SearchError>> {
    if !(300..=399).contains(&resp.status) {
        return None;
    }
    Some(
        resp.header("location")
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(|l| resolve_url(from, l))
            .ok_or(SearchError::Status(resp.status)),
    )
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::Ask => {
                self.state = State::Wait;
                Step::Request(self.request.clone())
            }
            State::Done => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::Wait => panic!("DonTorrent: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert_eq!(self.state, State::Wait, "DonTorrent: an answer nobody asked for");
        if let Some(to) = redirect(&self.request.url, &resp) {
            match to {
                Ok(_) if self.hops >= MAX_REDIRECTS => self.finish(Err(SearchError::Redirects(format!(
                    "the site redirected the search more than {MAX_REDIRECTS} times"
                )))),
                // A redirect is followed with a GET, as browsers do after a POST.
                Ok(url) => {
                    self.hops += 1;
                    self.request = get(url);
                    self.state = State::Ask;
                }
                Err(e) => self.finish(Err(e)),
            }
            return;
        }
        self.hops = 0;
        if self.next_row < self.rows.len() {
            self.read_details(resp);
        } else {
            // The site's overloaded page: a search (the transport does not repeat a POST) asked
            // once more.
            if resp.status == 503 && self.request.method == Method::Post && !self.asked_again {
                self.asked_again = true;
                self.state = State::Ask;
                return;
            }
            self.asked_again = false;
            self.read_list(resp);
        }
        if self.state == State::Wait {
            self.advance();
        }
    }

    fn read_list(&mut self, resp: Response) {
        if !(200..=299).contains(&resp.status) {
            return self.finish(Err(SearchError::Status(resp.status)));
        }
        let page = String::from_utf8_lossy(&resp.body);
        let (rows, items, total) = match read_list(self.t, &page, self.plan.term.is_none()) {
            Ok(r) => r,
            Err(e) => return self.finish(Err(e)),
        };
        if self.page == 1 {
            self.total = total;
        }
        self.read += items;
        self.more = items > 0 && self.total.is_some_and(|n| self.read < n);
        self.rows.clear();
        self.next_row = 0;
        // A kept row is counted when its page is read; one left out by a filter, as read.
        for read in rows {
            let counted = match read {
                Ok(row) if self.keeps(&row) && !self.seen.contains(&row.details) => {
                    self.seen.insert(row.details.clone());
                    self.rows.push(row);
                    continue;
                }
                Ok(_) => self.tally.count(Ok(())),
                Err(e) => self.tally.count::<()>(Err(e)),
            };
            if let Err(e) = counted {
                return self.finish(Err(e));
            }
        }
    }

    /// Whether a row is wanted before its page is read: its category, the season asked, the
    /// term's words.
    fn keeps(&self, row: &Row) -> bool {
        if !wanted(&row.kind.categories(), &self.query.categories) {
            return false;
        }
        if self.plan.season.is_some() && row.kind == Kind::Movie {
            return false;
        }
        if self.plan.term.is_none() || self.plan.words.is_empty() {
            return true;
        }
        let title = words(&row.title);
        self.plan.words.iter().all(|w| title.contains(w))
    }

    fn read_details(&mut self, resp: Response) {
        let row = &self.rows[self.next_row];
        let read = match resp.status {
            200..=299 => read_page(self.t, row.kind, &row.details, &String::from_utf8_lossy(&resp.body)).map(|page| {
                let page = Arc::new(page);
                self.t.kept.put(row.details.clone(), row.shown(), self.clock.now, life(row.kind), Arc::clone(&page));
                self.releases_of(row, &page)
            }),
            404 | 410 | 500 => Err(SearchError::Row(format!("the page {} answered HTTP {}", row.details, resp.status))),
            s => return self.finish(Err(SearchError::Status(s))),
        };
        self.next_row += 1;
        self.keep(read);
    }

    /// A row's releases into the answer (each link once), or the row left out.
    fn keep(&mut self, read: Result<Vec<Release>, SearchError>) {
        match self.tally.count(read) {
            Ok(Some(list)) => {
                for r in list {
                    if self.guids.insert(r.guid.clone().unwrap_or_default()) {
                        self.releases.push(&r);
                    }
                }
            }
            Ok(None) => {}
            Err(e) => self.finish(Err(e)),
        }
    }

    /// The releases of a row's page.
    fn releases_of(&self, row: &Row, page: &Page) -> Vec<Release> {
        let name = dotted_name(&row.title);
        let tags = tags(&row.title, &row.quality);
        let title = |middle: &[&str]| {
            let mut parts: Vec<&str> = vec![&name];
            parts.extend(middle.iter().copied().filter(|p| !p.is_empty()));
            parts.push(&row.quality);
            parts.extend(tags.iter().map(String::as_str));
            parts.push("SPANISH");
            parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(".")
        };
        let release = |title: String, link: &str, published: Timestamp, size: Option<i64>| Release {
            title,
            guid: Some(link.to_string()),
            download: Some(link.to_string()),
            details: Some(row.details.clone()),
            categories: row.kind.categories(),
            published,
            size,
            download_volume_factor: Some(0.0),
            upload_volume_factor: Some(1.0),
            ..Release::default()
        };
        let episodes = match page {
            Page::Movie { link, year, size } => {
                return vec![release(title(&[year.as_deref().unwrap_or("")]), link, self.clock.now, *size)];
            }
            Page::Episodes(e) => e,
        };
        let (_, title_season) = title_season(&row.title);
        let mut out = Vec::new();
        for ep in episodes {
            let (number, rest) = match episode(&ep.cell) {
                Some((s, from, to, rest)) => {
                    let season = title_season.unwrap_or(s);
                    if self.plan.season.is_some_and(|w| w != season)
                        || self.plan.episode.is_some_and(|e| e < from || e > to)
                    {
                        continue;
                    }
                    let range = if to > from { format!("-E{to:02}") } else { String::new() };
                    (format!("S{season:02}E{from:02}{range}"), episode_title(rest))
                }
                None if self.plan.season.is_none() => {
                    (title_season.map_or(String::new(), |s| format!("S{s:02}")), dotted(&ep.cell))
                }
                None => continue,
            };
            out.push(release(title(&[&number, &rest]), &ep.link, ep.date.unwrap_or(self.clock.now), None));
        }
        out
    }

    /// The next request: a kept row's page, else the next search page, else the end.
    fn advance(&mut self) {
        let wanted = self.query.limit.filter(|&l| l > 0).map(|l| l as usize + self.query.offset.unwrap_or(0) as usize);
        let enough = wanted.is_some_and(|n| self.releases.len() >= n);
        let enough = enough || self.kept_rows(wanted);
        if self.state == State::Done {
            return;
        }
        if !enough && self.next_row < self.rows.len() {
            self.request = get(self.rows[self.next_row].details.clone());
            self.state = State::Ask;
            return;
        }
        if !enough && self.more && self.page < PAGES {
            self.page += 1;
            self.rows.clear();
            self.next_row = 0;
            self.request = self.t.list_request(&self.plan, self.page);
            self.state = State::Ask;
            return;
        }
        let mut releases = std::mem::take(&mut self.releases);
        if let Some(n) = wanted {
            releases.truncate(n);
        }
        let tally = std::mem::take(&mut self.tally);
        self.finish(tally.end(releases));
    }

    /// The rows next in turn whose pages are kept, answered from them without asking the site;
    /// whether the releases are then enough.
    fn kept_rows(&mut self, wanted: Option<usize>) -> bool {
        while self.next_row < self.rows.len() {
            if wanted.is_some_and(|n| self.releases.len() >= n) {
                return true;
            }
            let row = &self.rows[self.next_row];
            let Some(page) = self.t.kept.get(&row.details, &row.shown(), self.clock.now) else { return false };
            let releases = self.releases_of(row, &page);
            self.next_row += 1;
            self.keep(Ok(releases));
            if self.state == State::Done {
                return false;
            }
        }
        wanted.is_some_and(|n| self.releases.len() >= n)
    }

    fn finish(&mut self, result: Result<Outcome, SearchError>) {
        self.state = State::Done;
        self.result = Some(result);
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// Where a grab is.
#[derive(Debug)]
enum Stage {
    /// The challenge to ask of the API.
    Generate { api: String, tabla: String, id: String },
    /// The challenge solved, its validation to ask.
    Validate { api: String, challenge: String, nonce: u64 },
    /// The file's address (`GrabRun::url`) to fetch.
    File,
}

/// A grab in progress: the proof of work's challenge, its validation, then the file, redirects
/// on the site followed.
pub struct GrabRun {
    url: String,
    stage: Stage,
    hops: u32,
    waiting: bool,
    result: Option<Result<Grabbed, SearchError>>,
}

fn post_json(url: &str, body: serde_json::Value) -> Request {
    let headers = vec![
        ("Content-Type".into(), "application/json; charset=utf-8".into()),
        ("Accept".into(), "application/json".into()),
    ];
    Request { method: Method::Post, url: url.to_string(), headers, body: Some(body.to_string()) }
}

impl GrabRun {
    pub fn step(&mut self) -> Step {
        assert!(!self.waiting, "DonTorrent: stepped while an answer is owed");
        match self.result.take() {
            None => {
                self.waiting = true;
                // serde_json writes the keys sorted, which is the order Jackett sends them in.
                Step::Request(match &self.stage {
                    Stage::Generate { api, tabla, id } => {
                        post_json(api, serde_json::json!({"action": "generate", "content_id": id, "tabla": tabla}))
                    }
                    Stage::Validate { api, challenge, nonce } => post_json(
                        api,
                        serde_json::json!({"action": "validate", "challenge": challenge, "nonce": nonce.to_string()}),
                    ),
                    Stage::File => {
                        Request { method: Method::Get, url: self.url.clone(), headers: Vec::new(), body: None }
                    }
                })
            }
            Some(Ok(g)) => Step::Done(Ok(Outcome { releases: Releases::default(), grabbed: Some(g), unread: None })),
            Some(Err(e)) => Step::Done(Err(e)),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert!(self.waiting, "DonTorrent: an answer nobody asked for");
        self.waiting = false;
        match &self.stage {
            Stage::File => self.feed_file(resp),
            Stage::Generate { api, .. } => {
                let api = api.clone();
                self.result = match api_answer(&resp, "challenge") {
                    Ok(challenge) => match solve(&challenge) {
                        Some(nonce) => {
                            self.stage = Stage::Validate { api, challenge, nonce };
                            None
                        }
                        None => Some(Err(SearchError::NoLink("the download's challenge has no solution".into()))),
                    },
                    Err(e) => Some(Err(e)),
                };
            }
            Stage::Validate { api, .. } => {
                self.result = match api_answer(&resp, "download_url") {
                    Ok(url) => {
                        let url = url.replace("\\/", "/");
                        self.url =
                            if url.starts_with("//") { format!("https:{url}") } else { resolve_url(api, url.trim()) };
                        self.stage = Stage::File;
                        None
                    }
                    Err(e) => Some(Err(e)),
                };
            }
        }
    }

    fn feed_file(&mut self, resp: Response) {
        if (300..=399).contains(&resp.status) {
            let Some(location) = resp.header("location").map(str::trim).filter(|l| !l.is_empty()) else {
                self.result = Some(Err(SearchError::Status(resp.status)));
                return;
            };
            self.result = if location.len() > 7 && location[..7].eq_ignore_ascii_case("magnet:") {
                Some(Ok(Grabbed::Magnet(location.to_string())))
            } else if self.hops >= MAX_REDIRECTS {
                Some(Err(SearchError::Redirects(format!(
                    "the site redirected the grab more than {MAX_REDIRECTS} times"
                ))))
            } else {
                self.hops += 1;
                self.url = resolve_url(&self.url, location);
                None
            };
            return;
        }
        self.result = Some(match resp.status {
            200..=299 if is_page(&resp) => Err(SearchError::NoLink("the download link answered a web page".into())),
            200..=299 => Ok(Grabbed::File(resp)),
            // The torrent is gone: this grab fails, the indexer is fine.
            404 | 410 => Err(SearchError::NoLink(format!("the download link answered HTTP {}", resp.status))),
            s => Err(SearchError::Status(s)),
        });
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// The download API's `field` from its answer: a 2xx JSON object whose `success` is true. One
/// that says no is this release's failure; anything else the site's.
fn api_answer(resp: &Response, field: &str) -> Result<String, SearchError> {
    match resp.status {
        200..=299 => {}
        404 | 410 => return Err(SearchError::NoLink(format!("the download API answered HTTP {}", resp.status))),
        s => return Err(SearchError::Status(s)),
    }
    let v: serde_json::Value = serde_json::from_slice(&resp.body)
        .map_err(|e| SearchError::Response(format!("the download API's answer is not JSON: {e}")))?;
    let value = v.get(field).and_then(serde_json::Value::as_str).filter(|s| !s.is_empty());
    match (v.get("success").and_then(serde_json::Value::as_bool), value) {
        (Some(true), Some(s)) => Ok(s.to_string()),
        _ => {
            let why = v
                .get("message")
                .or_else(|| v.get("error"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("no reason given");
            Err(SearchError::NoLink(format!("the download API refused the download: {why}")))
        }
    }
}

/// Whether an answer is a web page rather than a file.
fn is_page(resp: &Response) -> bool {
    resp.header("content-type").is_some_and(|c| c.to_ascii_lowercase().contains("text/html"))
        || resp.body.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'<')
}

#[cfg(test)]
mod tests {
    use super::*;
    use dredgr_engine::date::UTC;
    use dredgr_engine::search::SearchType;

    const BASE: &str = "https://dt.test/";

    fn dt(match_words: bool) -> DonTorrent {
        DonTorrent::new(BASE.into(), move |k| if k == "matchWords" && !match_words { "false" } else { "true" })
    }

    fn clock() -> Clock<'static> {
        Clock { now: Timestamp(1_800_000_000), zone: &UTC }
    }

    fn query(kind: SearchType, q: Option<&str>, season: Option<&str>, ep: Option<&str>, cats: &[u32]) -> Query {
        Query {
            kind,
            q: q.map(str::to_string),
            season: season.map(str::to_string),
            ep: ep.map(str::to_string),
            categories: cats.to_vec(),
            ..Query::default()
        }
    }

    fn html(status: u16, body: &str) -> Response {
        Response {
            status,
            headers: vec![("content-type".into(), "text/html; charset=UTF-8".into())],
            body: body.as_bytes().to_vec(),
        }
    }

    fn json(body: &str) -> Response {
        Response {
            status: 200,
            headers: vec![("content-type".into(), "application/json".into())],
            body: body.as_bytes().to_vec(),
        }
    }

    fn newest(rows: &[(&str, &str, &str)]) -> String {
        let list: String = rows.iter().map(|(path, title, quality)| format!("<div><span>2026-12-01</span> <a class=\"text-primary\" href=\"{path}\">{title}</a> <span>{quality}</span></div>")).collect();
        format!(
            "<html><body><div class=\"seccion\" id=\"ultimos_torrents\"><div class=\"card\"><div class=\"card-body\">{list}</div></div></div></body></html>"
        )
    }

    fn results(rows: &[(&str, &str, &str)], total: usize) -> String {
        let list: String = rows
            .iter()
            .map(|(path, title, quality)| {
                format!("<li><span><a href=\"{path}\">{title}</a> <span>{quality}</span></span></li>")
            })
            .collect();
        format!(
            "<html><body><div class=\"seccion\" id=\"buscador\"><div class=\"card\"><div class=\"card-body\"><p class=\"lead\">Resultados de <b>x</b>: <b>{total}</b></p><ul>{list}</ul></div></div></div></body></html>"
        )
    }

    fn movie_page(year: &str, button: &str, size: Option<&str>) -> String {
        let size = size.map_or(String::new(), |s| {
            format!("<div class=\"d-inline-block\"><p>Formato</p></div><div class=\"d-inline-block\"><p>{s}</p></div>")
        });
        format!(
            "<html><body><div class=\"d-inline-block ml-2\"><p class=\"m-1\"><b>Año:</b> <a href=\"/x\">{year}</a></p></div>\
             <div class=\"descargar\"><div class=\"card\"><div class=\"card-body\"><div class=\"text-center\">{size}{button}</div></div></div></div></body></html>"
        )
    }

    fn series_page(eps: &[(&str, &str, u32)]) -> String {
        let rows: String = eps.iter().map(|(ep, date, id)| format!("<tr><td>{ep}</td><td><a class=\"protected-download\" href=\"#\" data-content-id=\"{id}\" data-tabla=\"series\">D</a></td><td>{date}</td></tr>")).collect();
        format!(
            "<html><body><div class=\"descargar\"><div class=\"card\"><div class=\"card-body\"><div class=\"d-inline-block\"><table class=\"table\"><thead><tr><th>E</th></tr></thead><tbody>{rows}</tbody></table></div></div></div></div></body></html>"
        )
    }

    fn pow_button(id: u32) -> String {
        format!(
            "<a class=\"protected-download\" href=\"#\" data-content-id=\"{id}\" data-tabla=\"peliculas\">Descargar</a>"
        )
    }

    fn run(
        t: &DonTorrent,
        q: &Query,
        mut answer: impl FnMut(&Request) -> Response,
    ) -> (Vec<String>, Result<Outcome, SearchError>) {
        let mut asked = Vec::new();
        let mut r = t.search(q, clock());
        loop {
            match r.step() {
                Step::Request(req) => {
                    asked.push(match &req.body {
                        Some(b) => format!("{} {b}", req.url),
                        None => req.url.clone(),
                    });
                    let resp = answer(&req);
                    r.feed(resp);
                }
                Step::Done(d) => return (asked, d),
            }
        }
    }

    fn titles(out: &Outcome) -> Vec<String> {
        out.releases.iter().map(|r| r.title().to_string()).collect()
    }

    #[test]
    fn asks_the_term_by_form_or_the_newest() {
        let t = dt(true);
        let ask = |q: &Query| t.plan(q).map(|p| t.list_request(&p, 1));
        let r = ask(&query(SearchType::Search, None, None, None, &[])).unwrap();
        assert_eq!((r.method, r.url.as_str(), r.body), (Method::Get, "https://dt.test/ultimos", None));
        let r = ask(&query(SearchType::Search, Some("Dune: Parte Dos (2024)"), None, None, &[])).unwrap();
        assert_eq!(
            (r.method, r.url.as_str(), r.body.as_deref()),
            (Method::Post, "https://dt.test/buscar", Some("valor=Dune+Parte+Dos&Buscar=Buscar&p=1"))
        );
        assert!(r.headers.contains(&("Referer".into(), BASE.into())));
        let p = t
            .plan(&query(SearchType::Tv, Some("La Casa de Papel S02E03 castellano"), Some("2"), Some("3"), &[]))
            .unwrap();
        assert_eq!((p.term.as_deref(), p.season, p.episode), (Some("La Casa de Papel"), Some(2), Some(3)));
        assert_eq!(p.words, ["casa", "papel"]);
        assert_eq!(ask(&query(SearchType::Search, Some("x"), None, None, &[])), None, "too short");
        assert_eq!(ask(&query(SearchType::Search, Some("spanish"), None, None, &[])), None, "nothing left");
        assert_eq!(
            ask(&query(SearchType::Tv, None, Some("1"), None, &[])).map(|r| r.url).as_deref(),
            Some("https://dt.test/ultimos"),
            "a season alone asks the newest"
        );
        assert_eq!(ask(&query(SearchType::Search, Some("Dune"), None, None, &[3000])), None);
    }

    #[test]
    fn titles_in_scene_form() {
        assert_eq!(title_season("The Mandalorian - 1ª Temporada"), (Some("The Mandalorian"), Some(1)));
        assert_eq!(title_season("Chernobyl - Miniserie"), (Some("Chernobyl"), Some(1)));
        assert_eq!(title_season("La Casa - 12 temporada [720p]"), (Some("La Casa"), Some(12)));
        assert_eq!(title_season("Spider-Man: No Way Home"), (None, None));
        assert_eq!(dotted_name("The Mandalorian - 2ª Temporada"), "The.Mandalorian");
        assert_eq!(dotted_name("Dune: Parte Dos (V. Extendida)"), "Dune.Parte.Dos");
        assert_eq!(dotted_name("Spider-Man: No Way Home"), "Spider.Man.No.Way.Home");
        assert_eq!(
            tags("Dune (V. Extendida) [Subs. integrados] (BluRay-1080p) [Dual 5.1]", "BluRay.1080p"),
            ["Directors.Cut", "HC", "DUAL.5.1"]
        );
        assert_eq!(tags("Dune [bluray.1080p]", "BluRay.1080p"), Vec::<String>::new());
        assert_eq!(clean_quality(" (BluRay-1080p) "), "BluRay.1080p");
        assert_eq!(episode("1x02"), Some((1, 2, 2, "")));
        assert_eq!(episode("1x03 al 1x04"), Some((1, 3, 4, "")));
        assert_eq!(episode("2x05 - 06."), Some((2, 5, 6, ".")));
        assert_eq!(episode("1x02 - El niño"), Some((1, 2, 2, " - El niño")));
        assert_eq!(episode("Especial"), None);
        assert_eq!(episode_title(" - El niño…"), "El.niño");
    }

    #[test]
    fn reads_the_newest_rows_and_their_pages() {
        let t = dt(true);
        let list = newest(&[
            ("/pelicula/1/dune", "Dune: Parte Dos (V. Extendida)", "(BluRay-1080p)"),
            ("/serie/2/mando", "The Mandalorian - 1ª Temporada", "(HDTV-720p)"),
            ("/documental/3/tierra", "Planeta Tierra II.", "(HDTV)"),
            ("/juego/4/x", "Un juego", "(PC)"),
            ("/pelicula/1/dune", "Dune: Parte Dos (V. Extendida)", "(BluRay-1080p)"),
        ]);
        let (asked, out) = run(&t, &query(SearchType::Search, None, None, None, &[]), |r| match r.url.as_str() {
            "https://dt.test/ultimos" => html(200, &list),
            "https://dt.test/pelicula/1/dune" => html(200, &movie_page("2024", &pow_button(11), Some("2.5 GB"))),
            "https://dt.test/serie/2/mando" => html(
                200,
                &series_page(&[
                    ("1x01", "2026-11-20", 21),
                    ("1x02 - El niño", "2026-11-21", 22),
                    ("1x03 al 1x04", "", 23),
                ]),
            ),
            "https://dt.test/documental/3/tierra" => html(200, &series_page(&[("1x01", "2026-11-22", 31)])),
            u => panic!("asked {u}"),
        });
        assert_eq!(asked.len(), 4, "each page once, the other kind not asked: {asked:?}");
        let out = out.unwrap();
        assert_eq!(
            titles(&out),
            [
                "Dune.Parte.Dos.2024.BluRay.1080p.Directors.Cut.SPANISH",
                "The.Mandalorian.S01E01.HDTV.720p.SPANISH",
                "The.Mandalorian.S01E02.El.niño.HDTV.720p.SPANISH",
                "The.Mandalorian.S01E03-E04.HDTV.720p.SPANISH",
                "Planeta.Tierra.II.S01E01.HDTV.SPANISH",
            ]
        );
        let r = out.releases.iter().collect::<Vec<_>>();
        assert_eq!(r[0].download(), Some("https://dt.test/api_validate_pow.php?tabla=peliculas&content_id=11"));
        assert_eq!(r[0].size, Some(2_684_354_560));
        assert_eq!((r[0].published, r[3].published), (clock().now, clock().now));
        assert_eq!(r[1].published, site_date("2026-11-20").unwrap());
        assert_eq!(r[1].categories()[0], 5000);
        assert_eq!(r[4].categories()[0], 5080);
        assert_eq!((r[1].size, r[1].seeders), (None, None));
    }

    #[test]
    fn searches_pages_and_filters_by_words_season_and_episode() {
        let t = dt(true);
        let page1 = results(
            &[
                ("/serie/2/mando", "The Mandalorian - 1ª Temporada", "(HDTV-720p)"),
                ("/pelicula/5/otra", "Otra cosa", "(DVDRip)"),
            ],
            3,
        );
        let page2 = results(&[("/serie/6/mando2", "The Mandalorian - 2ª Temporada", "(HDTV)")], 3);
        let answer = |r: &Request| match (r.url.as_str(), r.body.as_deref()) {
            ("https://dt.test/buscar", Some(b)) if b.ends_with("p=1") => html(200, &page1),
            ("https://dt.test/buscar", Some(b)) if b.ends_with("p=2") => html(200, &page2),
            ("https://dt.test/serie/2/mando", _) => {
                html(200, &series_page(&[("1x01", "", 21), ("1x02 al 1x04", "", 22)]))
            }
            ("https://dt.test/serie/6/mando2", _) => html(200, &series_page(&[("2x01", "", 61)])),
            (u, _) => panic!("asked {u}"),
        };
        let (asked, out) = run(&t, &query(SearchType::Search, Some("mandalorian"), None, None, &[]), answer);
        assert_eq!(asked.len(), 4, "two pages, the other title's page not asked: {asked:?}");
        assert_eq!(titles(&out.unwrap()).len(), 3);
        let (_, out) = run(&t, &query(SearchType::Tv, Some("mandalorian"), Some("1"), Some("3"), &[]), answer);
        assert_eq!(titles(&out.unwrap()), ["The.Mandalorian.S01E02-E04.HDTV.720p.SPANISH"]);
        let (_, out) = run(&t, &query(SearchType::Tv, Some("mandalorian"), Some("2"), None, &[]), answer);
        assert_eq!(titles(&out.unwrap()), ["The.Mandalorian.S02E01.HDTV.SPANISH"]);
        let (asked, _) = run(&dt(false), &query(SearchType::Search, Some("mandalorian"), None, None, &[]), |r| match r
            .url
            .as_str()
        {
            "https://dt.test/pelicula/5/otra" => html(200, &movie_page("1999", &pow_button(5), None)),
            _ => answer(r),
        });
        assert_eq!(asked.len(), 5, "without matching words, the other title's page is asked too");
        let (asked, _) = run(
            &dt(true),
            &Query { limit: Some(1), ..query(SearchType::Search, Some("mandalorian"), None, None, &[]) },
            answer,
        );
        assert_eq!(asked.len(), 2, "a limit stops before the next page (an indexer that kept no page yet)");
    }

    #[test]
    fn keeps_rows_pages_between_searches() {
        let t = dt(true);
        let mut list = newest(&[
            ("/pelicula/1/a", "Uno", "(HDTV)"),
            ("/serie/2/b", "Dos - 1ª Temporada", "(HDTV)"),
            ("/pelicula/3/c", "Tres", "(HDTV)"),
        ]);
        let mut episodes = vec![("1x01", "2026-11-30", 21)];
        let at = |t: &DonTorrent, now: i64, list: &str, episodes: &[(&str, &str, u32)]| {
            let mut asked = Vec::new();
            let q = query(SearchType::Search, None, None, None, &[]);
            let mut r = t.search(&q, Clock { now: Timestamp(now), zone: &UTC });
            loop {
                match r.step() {
                    Step::Request(req) => {
                        asked.push(req.url.trim_start_matches("https://dt.test").to_string());
                        r.feed(match req.url.as_str() {
                            "https://dt.test/ultimos" => html(200, list),
                            "https://dt.test/pelicula/3/c" => html(500, "down"),
                            "https://dt.test/serie/2/b" => html(200, &series_page(episodes)),
                            _ => html(200, &movie_page("2000", &pow_button(1), None)),
                        });
                    }
                    Step::Done(d) => return (asked, titles(&d.unwrap())),
                }
            }
        };
        let start = 1_764_547_200;
        let (asked, first) = at(&t, start, &list, &episodes);
        assert_eq!(asked, ["/ultimos", "/pelicula/1/a", "/serie/2/b", "/pelicula/3/c"]);
        assert_eq!(first, ["Uno.2000.HDTV.SPANISH", "Dos.S01E01.HDTV.SPANISH"]);
        let (asked, again) = at(&t, start + 900, &list, &episodes);
        assert_eq!(
            (asked, &again),
            (vec!["/ultimos".to_string(), "/pelicula/3/c".to_string()], &first),
            "fifteen minutes on, only the page that failed is asked again"
        );
        episodes.push(("1x02", "2026-12-01", 22));
        let (asked, later) = at(&t, start + 3600, &list, &episodes);
        assert_eq!(
            asked,
            ["/ultimos", "/serie/2/b", "/pelicula/3/c"],
            "an hour on, the series' page is read again; the movie's is kept"
        );
        assert_eq!(later.len(), 3, "the series' new episode");
        list = list.replace("Uno", "Uno [V. Extendida]");
        let (asked, _) = at(&t, start + 3700, &list, &episodes);
        assert_eq!(
            asked,
            ["/ultimos", "/pelicula/1/a", "/pelicula/3/c"],
            "a row the list shows differently is read again at once"
        );
        let (asked, _) = at(&t, start + 3700 + 24 * 3600, &list, &episodes);
        assert_eq!(
            asked,
            ["/ultimos", "/pelicula/1/a", "/serie/2/b", "/pelicula/3/c"],
            "a day on, the movie's page too"
        );
    }

    #[test]
    fn failures() {
        let t = dt(true);
        let q = query(SearchType::Search, Some("Dune"), None, None, &[]);
        let mut n = 0;
        let (asked, out) = run(&t, &q, |_| {
            n += 1;
            if n == 1 { html(503, "estamos saturados") } else { html(200, &results(&[], 0)) }
        });
        assert_eq!(asked.len(), 2, "an overloaded search is asked once more");
        assert!(out.unwrap().releases.is_empty());
        let (asked, out) = run(&t, &q, |_| html(503, "estamos saturados"));
        assert_eq!((asked.len(), out), (2, Err(SearchError::Status(503))));
        let (_, out) = run(&t, &query(SearchType::Search, None, None, None, &[]), |_| {
            html(200, "<html><body>Mantenimiento</body></html>")
        });
        assert!(matches!(out, Err(SearchError::Response(_))));
        let list = newest(&[("/pelicula/1/a", "Uno", "(HDTV)"), ("/pelicula/2/b", "Dos", "(HDTV)")]);
        let (_, out) = run(&t, &query(SearchType::Search, None, None, None, &[]), |r| match r.url.as_str() {
            "https://dt.test/ultimos" => html(200, &list),
            "https://dt.test/pelicula/1/a" => html(404, "gone"),
            _ => html(200, &movie_page("2000", &pow_button(2), None)),
        });
        let out = out.unwrap();
        assert_eq!(
            (titles(&out), out.unread.map(|u| u.rows)),
            (vec!["Dos.2000.HDTV.SPANISH".to_string()], Some(1)),
            "a row's page gone is left out"
        );
        let (_, out) = run(&dt(true), &query(SearchType::Search, None, None, None, &[]), |r| match r.url.as_str() {
            "https://dt.test/ultimos" => html(200, &list),
            "https://dt.test/pelicula/1/a" => html(200, &movie_page("2000", "<a href=\"/t/uno.torrent\">D</a>", None)),
            _ => html(200, &movie_page("2000", "<a href=\"#\">D</a>", None)),
        });
        let out = out.unwrap();
        assert_eq!(
            out.releases.iter().map(|r| r.download().unwrap().to_string()).collect::<Vec<_>>(),
            ["https://dt.test/t/uno.torrent"],
            "a button with a plain link is that link; one with neither is no release"
        );
    }

    fn grab(link: &str, mut answer: impl FnMut(&Request) -> Response) -> (Vec<String>, Result<Outcome, SearchError>) {
        let mut g = dt(true).grab(link);
        let mut asked = Vec::new();
        loop {
            match g.step() {
                Step::Request(req) => {
                    asked.push(match &req.body {
                        Some(b) => format!("{} {b}", req.url),
                        None => req.url.clone(),
                    });
                    g.feed(answer(&req));
                }
                Step::Done(d) => return (asked, d),
            }
        }
    }

    #[test]
    fn solves_the_proof_of_work() {
        let n = solve("dredgr").unwrap();
        let hex: String = sha256(format!("dredgr{n}").as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
        assert!(hex.starts_with("000"), "{hex}");
        let zeros = |m: u64| {
            let d = sha256(format!("dredgr{m}").as_bytes());
            d[0] == 0 && d[1] >> 4 == 0
        };
        assert!(zeros(n) && (0..n).all(|m| !zeros(m)), "the first nonce: {n}");
    }

    #[test]
    fn grabs_through_the_proof_of_work() {
        let torrent = Response {
            status: 200,
            headers: vec![("content-type".into(), "application/x-bittorrent".into())],
            body: b"d8:announce1:xe".to_vec(),
        };
        let link = "https://dt.test/api_validate_pow.php?tabla=peliculas&content_id=11";
        let n = solve("abc").unwrap();
        let (asked, out) = grab(link, |r| match r.body.as_deref() {
            Some(b) if b.contains("generate") => json(r#"{"success":true,"challenge":"abc"}"#),
            Some(_) => json(r#"{"success":true,"download_url":"\/\/cdn.test\/t\/a.torrent"}"#),
            None => torrent.clone(),
        });
        assert_eq!(
            asked,
            [
                r#"https://dt.test/api_validate_pow.php {"action":"generate","content_id":"11","tabla":"peliculas"}"#
                    .to_string(),
                format!(
                    r#"https://dt.test/api_validate_pow.php {{"action":"validate","challenge":"abc","nonce":"{n}"}}"#
                ),
                "https://cdn.test/t/a.torrent".to_string(),
            ]
        );
        assert!(matches!(out.unwrap().grabbed, Some(Grabbed::File(_))));
        let (_, out) = grab(link, |_| json(r#"{"success":false,"message":"Invalid"}"#));
        assert!(matches!(out, Err(SearchError::NoLink(_))), "refused: this release's failure: {out:?}");
        let (_, out) = grab(link, |_| html(500, "down"));
        assert!(matches!(out, Err(SearchError::Status(500))), "the API failing: the site's");
        let (_, out) = grab(link, |r| {
            if r.body.is_some() {
                json(r#"{"success":true,"challenge":"abc","download_url":"/t/a.torrent"}"#)
            } else {
                html(200, "<html></html>")
            }
        });
        assert!(matches!(out, Err(SearchError::NoLink(_))), "a page where the file should be: {out:?}");
        let (asked, _) = grab("https://dt.test/t/b.torrent", |_| torrent.clone());
        assert_eq!(asked, ["https://dt.test/t/b.torrent"], "a plain link is fetched as it is");
    }
}
