//! MejorTorrent (mejortorrent.eu under a numbered host, `www48` in 2026-11), a public Spanish
//! site of movies, series and music: HTML pages, no login, no API. Prowlarr never had it;
//! Jackett 0.25.103's `MejorTorrent.cs` (read as data, the custom-code rule) is the reference it
//! is checked against in the mock: golden `jackett-0.25.103/native/mejortorrent.json`
//! (`cargo xt compare jackett mejortorrent`), replayed by `compare_jackett::replay`. The pages'
//! shape is the one Jackett's selectors read; nothing here was read from the site itself.
//!
//! - The term: sanitized as the other native trackers' terms; an `S01E02` in it dropped (the
//!   season and episode are filters here, never asked of the site); characters past U+00FF
//!   spaces; a year at its end taken off (the site's titles have none); the words `español`,
//!   `spanish`, `castellano`, `spa` dropped (every release is Spanish). A term with nothing left
//!   is answered empty without asking; no term at all asks the newest torrents.
//! - Search: `GET <base>busqueda/page/<n>?q=<term>`, every run of characters other than
//!   letters, digits and `_` a `%` (the site's wildcard), form-escaped; pages 1 to 3 while a
//!   page shows rows and links to the next one. Newest: `GET <base>torrents`, one page.
//! - Rows: a search's rows in `.w-11/12` (a link holding the title and the quality's element,
//!   then the site's category: `Película`, `Serie`, `Música`; another category is left out); the
//!   newest list's in the first block of the first column of `.gap-y-3` (a date, then the link),
//!   its category read from the page's address (`pelicula`, `serie`, `musica`). A row's page is
//!   asked once per search, however often the lists show it, and what it shows is kept for the
//!   next searches ([`crate::kept`]): a movie's a day, a series' an hour, read again sooner when
//!   the list shows the row with another title, quality or date. With "Match words in title" (on by
//!   default) a search's row whose title lacks a word of the term (above two characters, case
//!   and accents aside) is left out before its page is asked.
//! - Releases: a movie's page gives its download link (`.ml-2`) and year: `<title> <year>
//!   SPANISH <quality>`. A series' page gives a release per episode row (`tr.border`: episode,
//!   date, the download link in the last cell), named in scene form: `<name> S01E02 SPANISH
//!   <quality>`, the name the title before ` - `, `1x03 al 1x04` as `S01E03-E04` (EXPLAINED
//!   `mejortorrent-episode-range`: a range is searched as every episode in it), a series in 720p
//!   or 1080p TV/HD, else TV/SD. A season or episode asked keeps only the series' episodes of
//!   it (EXPLAINED `mejortorrent-season`: Jackett asks the site `S01` with the term). Music is
//!   one release, its download link the page. The quality is the first bracketed part of the
//!   list's, dashes spaces, `HDRip` written `BDRip` (as Jackett, for Radarr). Dates
//!   `yyyy-MM-dd` at midnight in Madrid; none: the newest list's date, else the search's time.
//!   No size, seeders or peers: the site's lists show none (EXPLAINED `mejortorrent-made-up`:
//!   Jackett guesses them). Free: nothing counts down.
//! - Grabs: the download link; a web page there (a music release's page) is read for its
//!   `.ml-2` link, followed once (EXPLAINED `mejortorrent-music-grab`: Jackett answers the page).
//! - Failures: a list page answered other than 2xx fails the search, redirects followed on the
//!   site; a newest page without its list fails it too. A row's page gone (404, 410) or failing
//!   (500), or without its download link, leaves the row out (`rows-left-out`); any other status
//!   fails the search.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id, wanted};
use dredgr_engine::css::Selector;
use dredgr_engine::date::{Clock, EuZone, Timestamp, Zone, days_from_civil};
use dredgr_engine::definition::Privacy;
use dredgr_engine::html::{DOCUMENT, Document, NodeId};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases, resolve_url};
use dredgr_engine::search::{Grabbed, Method, Outcome, Query, Request, Response, SearchError, Step};

use crate::kept::Kept;
use crate::{Rows, Setting, SettingKind, Spec, term};

pub const SPEC: Spec = Spec {
    id: "mejortorrent",
    name: "MejorTorrent",
    implementation: "MejorTorrent",
    description: "MejorTorrent is a Public site - Hay veces que un torrent viene mejor! :)",
    language: "es-ES",
    links: &["https://www48.mejortorrent.eu/"],
    legacy: &[
        "https://www32.mejortorrent.eu/",
        "https://www34.mejortorrent.eu/",
        "https://www35.mejortorrent.eu/",
        "https://www36.mejortorrent.eu/",
        "https://www37.mejortorrent.eu/",
        "https://www38.mejortorrent.eu/",
        "https://www39.mejortorrent.eu/",
        "https://www40.mejortorrent.eu/",
        "https://www41.mejortorrent.eu/",
        "https://www42.mejortorrent.eu/",
        "https://www43.mejortorrent.eu/",
        "https://www44.mejortorrent.eu/",
        "https://www45.mejortorrent.eu/",
        "https://www46.mejortorrent.eu/",
        "https://www47.mejortorrent.eu/",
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
        "mejortorrent-season",
        "mejortorrent-episode-range",
        "mejortorrent-made-up",
        "mejortorrent-music-grab",
        "mejortorrent-tv-parent",
        "mejortorrent-title-spaces",
    ],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Least time between two requests to the site. Jackett waits none; a search asks a page per
/// row it keeps, so a short gap keeps it within the apps' patience while staying gentle.
pub const SPACING: Duration = Duration::from_millis(500);

/// The site's categories: (its name, the standard category, the description).
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("Película", 2000, "Pelicula"),
    ("Serie", 5030, "Serie"),
    ("SerieHD", 5040, "Serie HD"),
    ("Música", 3000, "Musica"),
];

/// The search pages asked at most (Jackett's).
const PAGES: u32 = 3;

/// Redirects followed on the site for one page.
const MAX_REDIRECTS: u32 = 4;

/// What the caps offer.
const PAGE: u32 = 100;

#[derive(Debug)]
pub struct MejorTorrent {
    pub(crate) base: String,
    pub(crate) caps: Caps,
    match_words: bool,
    kept: Kept<Page>,
}

/// What a row is, by the site's category.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Movie,
    Series,
    Music,
}

/// A list's row, its page still to be read.
#[derive(Debug)]
struct Row {
    kind: Kind,
    title: String,
    quality: String,
    details: String,
    date: Option<Timestamp>,
}

impl Row {
    /// The row as the list shows it: a page kept for it is read again when this changes.
    fn shown(&self) -> String {
        format!("{}\n{}\n{:?}", self.title, self.quality, self.date)
    }
}

/// What a search asks and keeps, from its query.
#[derive(Debug, Default, PartialEq)]
struct Plan {
    /// The term asked of the site; none: the newest torrents.
    term: Option<String>,
    /// A year the term ended with, written into an episode's title.
    year: Option<String>,
    season: Option<u32>,
    episode: Option<u32>,
    /// The words a row's title must hold.
    words: Vec<String>,
}

impl MejorTorrent {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> MejorTorrent {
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
            music: Mode { params: vec!["q"] },
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        MejorTorrent { base, caps, match_words: get("matchWords") != "false", kept: Kept::default() }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        Vec::new()
    }

    /// What `q` asks; none when the site is not asked (a mode, parameter or category the caps
    /// lack, or a term with nothing left to ask).
    fn plan(&self, q: &Query) -> Option<Plan> {
        if self.caps.answers_empty(q) {
            return None;
        }
        let raw = q.q.as_deref().unwrap_or("");
        let (term, year) = site_term(raw);
        if !raw.trim().is_empty() && term.is_empty() {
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
        Some(Plan { term: Some(term).filter(|t| !t.is_empty()), year, season, episode, words })
    }

    /// The address of a list page: the search's page `page`, or the newest torrents.
    fn list_url(&self, plan: &Plan, page: u32) -> String {
        match &plan.term {
            None => format!("{}torrents", self.base),
            Some(term) => {
                let wild: String = wildcards(term);
                let mut url = format!("{}busqueda/page/{page}?q=", self.base);
                dredgr_engine::filter::push_url_encoded(&wild, &mut url);
                url
            }
        }
    }

    pub(crate) fn search<'a>(&'a self, query: &'a Query, clock: Clock<'a>) -> SearchRun<'a> {
        let plan = self.plan(query);
        let (state, url) = match &plan {
            Some(p) => (State::Ask, self.list_url(p, 1)),
            None => (State::Done, String::new()),
        };
        SearchRun {
            t: self,
            query,
            plan: plan.unwrap_or_default(),
            state,
            url,
            hops: 0,
            page: 1,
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
        GrabRun { url: link.to_string(), hops: 0, read_page: false, waiting: false, result: None }
    }

    /// A link as the site writes it (absolute, or from its root), under the site's address.
    fn link(&self, href: &str) -> String {
        resolve_url(&self.base, href.trim())
    }

    /// The category kept for a row of `kind`: its standard and custom ids.
    fn categories(kind: Kind, title: &str, quality: &str) -> Vec<u32> {
        let name = match kind {
            Kind::Movie => "Película",
            Kind::Music => "Música",
            Kind::Series => {
                let hd = |s: &str| {
                    let s = s.to_lowercase();
                    s.contains("720p") || s.contains("1080p")
                };
                if hd(title) || hd(quality) { "SerieHD" } else { "Serie" }
            }
        };
        let standard = CATEGORIES.iter().find(|c| c.0 == name).map_or(0, |c| c.1);
        vec![standard, custom_id(name)]
    }
}

/// The term as the site is asked it, and a year taken from its end.
pub(crate) fn site_term(raw: &str) -> (String, Option<String>) {
    let t = drop_episodes(&term::sanitized(raw));
    let t: String = t.chars().map(|c| if (1..=0xff).contains(&(c as u32)) { c } else { ' ' }).collect();
    let mut t = spaced(&t);
    let mut year = None;
    let b = t.as_bytes();
    if b.len() >= 5 && b[b.len() - 5] == b' ' && b[b.len() - 4..].iter().all(u8::is_ascii_digit) {
        let tail = t[t.len() - 5..].to_string();
        year = Some(tail[1..].to_string());
        t = spaced(&t.replace(&tail, " "));
    }
    (spaced(&drop_spanish(&t)), year)
}

/// `text` without its `S01E02`s (`s01e02` too).
fn drop_episodes(text: &str) -> String {
    let c: Vec<char> = text.chars().collect();
    let digits = |from: usize| c[from..].iter().take_while(|d| d.is_ascii_digit()).count();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < c.len() {
        if matches!(c[i], 'S' | 's') {
            let s = digits(i + 1);
            if s > 0 && matches!(c.get(i + 1 + s), Some('E' | 'e')) {
                let e = digits(i + 2 + s);
                if e > 0 {
                    i += 2 + s + e;
                    continue;
                }
            }
        }
        out.push(c[i]);
        i += 1;
    }
    out
}

/// Whether `c` is a word's character (.NET's `\w`).
pub(crate) fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// `text` without the words that only say the release is Spanish.
fn drop_spanish(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        if !matches!(word.to_lowercase().as_str(), "español" | "espanol" | "spanish" | "castellano" | "spa") {
            out.push_str(word);
        }
        word.clear();
    };
    for c in text.chars() {
        if word_char(c) {
            word.push(c);
        } else {
            flush(&mut word, &mut out);
            out.push(c);
        }
    }
    flush(&mut word, &mut out);
    out
}

/// White space runs one space, trimmed.
pub(crate) fn spaced(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Every run of characters other than letters, digits and `_` one `%`.
fn wildcards(term: &str) -> String {
    let mut out = String::with_capacity(term.len());
    for c in term.chars() {
        if word_char(c) {
            out.push(c);
        } else if !out.ends_with('%') {
            out.push('%');
        }
    }
    out
}

/// The words of `text` (letters, digits, `_` and `'`), lower case, accents off.
pub(crate) fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !(word_char(c) || c == '\''))
        .map(|w| w.trim_matches('\''))
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase().chars().map(unaccented).collect())
        .collect()
}

/// A Latin letter without its accent.
pub(crate) fn unaccented(c: char) -> char {
    match c {
        'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'ó' | 'ò' | 'ô' | 'ö' | 'õ' => 'o',
        'ú' | 'ù' | 'û' | 'ü' => 'u',
        'ñ' => 'n',
        'ç' => 'c',
        'ý' | 'ÿ' => 'y',
        c => c,
    }
}

/// The quality as titles write it: the first bracketed part of the list's, trimmed, dashes
/// spaces, `HDRip` (Radarr reads it as a web rip) written `BDRip`, as Jackett does.
fn clean_quality(quality: &str) -> String {
    let inner = quality.find(['[', '(']).and_then(|open| {
        let rest = &quality[open + 1..];
        let end = rest.find([']', ')'])?;
        Some(&rest[..end]).filter(|s| !s.is_empty())
    });
    let q = inner.unwrap_or(quality).trim().replace('-', " ");
    let lower = q.to_ascii_lowercase();
    let mut out = String::with_capacity(q.len());
    let mut i = 0;
    while i < q.len() {
        if lower[i..].starts_with("hdrip") {
            out.push_str("BDRip");
            i += 5;
        } else {
            let c = q[i..].chars().next().expect("within the text");
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

/// An episode cell in scene form, and the season and episodes it holds: `1x02` `S01E02`;
/// `1x03 al 1x04` (and further `NxM`s) `S01E03-E04`; `1x05 - 06.` `S01E05-E06`; `1x02 extra`
/// `S01E02 extra`; anything else as it is, with no season.
fn scene_episode(cell: &str) -> (String, Option<(u32, u32, u32)>) {
    let cell = cell.trim();
    let pad = |n: &str| format!("{n:0>2}");
    let pairs = episode_pairs(cell);
    let num = |s: &str| s.parse::<u32>().ok();
    if pairs.len() >= 2 {
        let (s, e) = pairs[0];
        let mut out = format!("S{}E{}", pad(s), pad(e));
        for (_, e) in &pairs[1..] {
            out.push_str(&format!("-E{}", pad(e)));
        }
        let held = num(s).zip(num(e)).zip(num(pairs[pairs.len() - 1].1)).map(|((s, a), b)| (s, a, b));
        return (out, held);
    }
    let Some(&(s, e)) = pairs.first().filter(|_| cell.starts_with(|c: char| c.is_ascii_digit())) else {
        return (cell.to_string(), None);
    };
    let at = cell.find(['x', 'X']).expect("a pair holds an x") + 1 + e.len();
    let rest = &cell[at..];
    let last = rest.trim_end_matches('.');
    let tail_digits = last.len() - last.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    let between = &last[..last.len() - tail_digits];
    if tail_digits > 0
        && !between.is_empty()
        && !between.contains(|c: char| c.is_ascii_digit())
        && rest.len() - last.len() <= 1
    {
        let to = &last[last.len() - tail_digits..];
        let held = num(s).zip(num(e)).zip(num(to)).map(|((s, a), b)| (s, a, b));
        return (format!("S{}E{}-E{}", pad(s), pad(e), pad(to)), held);
    }
    let mut out = format!("S{}E{}", pad(s), pad(e));
    let extra = rest.replace(" -", "");
    let extra = extra.trim();
    if !extra.is_empty() {
        out.push(' ');
        out.push_str(extra);
    }
    (out, num(s).zip(num(e)).map(|(s, e)| (s, e, e)))
}

/// Every `<digits>x<digits>` of `text` (either case of x), as the digits.
fn episode_pairs(text: &str) -> Vec<(&str, &str)> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_digit() {
            let start = i;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            if i + 1 < b.len() && (b[i] == b'x' || b[i] == b'X') && b[i + 1].is_ascii_digit() {
                let season = &text[start..i];
                let from = i + 1;
                i = from;
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
                out.push((season, &text[from..i]));
            }
        } else {
            i += 1;
        }
    }
    out
}

/// A `yyyy-MM-dd` date at midnight in Madrid.
pub(crate) fn site_date(text: &str) -> Option<Timestamp> {
    let t = text.trim();
    let b = t.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let (y, m, d) = (t[..4].parse::<i64>().ok()?, t[5..7].parse::<u32>().ok()?, t[8..].parse::<u32>().ok()?);
    let days_in = [
        31,
        if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if !(1..=12).contains(&m) || d == 0 || d > days_in[m as usize - 1] {
        return None;
    }
    let local = days_from_civil(y, m, d) * 86_400;
    let offset = EuZone(3600).offset_at(local - 3600);
    Some(Timestamp(local - i64::from(offset)))
}

struct Selectors {
    newest: Selector,
    results: Selector,
    first_result: Selector,
    next: Selector,
    download: Selector,
    year: Selector,
    episodes: Selector,
}

fn selectors() -> &'static Selectors {
    static S: std::sync::OnceLock<Selectors> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let s = |t: &str| Selector::new(t).expect("MejorTorrent's selectors compile");
        Selectors {
            newest: s(".gap-y-3 > div:nth-child(1) > div:nth-child(1)"),
            results: s("[class~=\"w-11/12\"]"),
            first_result: s("div.flex-row:nth-child(1)"),
            next: s("span.relative a.relative[rel=\"next\"]"),
            download: s(".ml-2[href]"),
            year: s("div.py-4:nth-child(2) > p:nth-child(2) > a:nth-child(2)"),
            episodes: s("tr.border"),
        }
    })
}

/// The `n`th element child of `node`.
fn child(doc: &Document, node: NodeId, n: usize) -> Option<NodeId> {
    doc.element_children(node).nth(n)
}

/// A row's link (`a`, holding the title's element, holding the quality's): its address, title
/// and quality.
fn read_link(t: &MejorTorrent, doc: &Document, a: NodeId) -> Result<(String, String, String), SearchError> {
    let row = |why: &str| SearchError::Row(why.to_string());
    let href =
        doc.attr(a, "href").map(str::trim).filter(|h| !h.is_empty()).ok_or_else(|| row("a row without its link"))?;
    let label = child(doc, a, 0).ok_or_else(|| row("a row without its title"))?;
    let quality = child(doc, label, 0).map(|q| doc.text(q)).unwrap_or_default();
    let text = doc.text(label);
    let title = if quality.is_empty() { text } else { text.replace(&quality, "") };
    let title = spaced(&title);
    let title = spaced(title.strip_suffix('.').unwrap_or(&title));
    if title.is_empty() {
        return Err(row("a row without its title"));
    }
    Ok((t.link(href), title, quality.trim().to_string()))
}

/// The kind of a newest list's row, by its page's address; none: another kind (documentaries).
fn kind_of_link(details: &str) -> Option<Kind> {
    if details.contains("pelicula") {
        Some(Kind::Movie)
    } else if details.contains("serie") {
        Some(Kind::Series)
    } else if details.contains("musica") {
        Some(Kind::Music)
    } else {
        None
    }
}

/// The kind of a search's row, by the site's category; none: another kind.
fn kind_of_category(category: &str) -> Option<Kind> {
    match category.trim() {
        "Película" | "peliculas" => Some(Kind::Movie),
        "Serie" | "series" | "documentales" => Some(Kind::Series),
        "Música" => Some(Kind::Music),
        _ => None,
    }
}

/// A list page's rows, in the site's order; whether a search's page links to another.
fn read_list(t: &MejorTorrent, text: &str, newest: bool) -> Result<(Vec<Result<Row, SearchError>>, bool), SearchError> {
    let sel = selectors();
    let doc = Document::parse(text);
    let mut rows = Vec::new();
    if newest {
        let Some(list) = sel.newest.select_first(&doc, DOCUMENT) else {
            return Err(SearchError::Response("the newest torrents' page shows no list".into()));
        };
        for r in doc.element_children(list) {
            let read = (|| {
                let a = child(&doc, r, 1).ok_or_else(|| SearchError::Row("a row without its link".into()))?;
                let date = child(&doc, r, 0).and_then(|d| site_date(&doc.text(d)));
                let (details, title, quality) = read_link(t, &doc, a)?;
                Ok(kind_of_link(&details).map(|kind| Row { kind, title, quality, details, date }))
            })();
            if let Some(read) = read.transpose() {
                rows.push(read);
            }
        }
        return Ok((rows, false));
    }
    let Some(table) =
        sel.results.select_first(&doc, DOCUMENT).filter(|&tb| sel.first_result.select_first(&doc, tb).is_some())
    else {
        return Ok((rows, false));
    };
    for r in doc.element_children(table) {
        let read = (|| {
            let a = child(&doc, r, 0).ok_or_else(|| SearchError::Row("a row without its link".into()))?;
            let category = child(&doc, r, 1).map(|c| doc.text(c)).unwrap_or_default();
            let (details, title, quality) = read_link(t, &doc, a)?;
            Ok(kind_of_category(&category).map(|kind| Row { kind, title, quality, details, date: None }))
        })();
        if let Some(read) = read.transpose() {
            rows.push(read);
        }
    }
    Ok((rows, sel.next.select_first(&doc, DOCUMENT).is_some()))
}

/// What a movie's or series' page shows, kept between searches ([`Kept`]): the same for every
/// search that lists the row, which the row and the query make releases of.
#[derive(Debug)]
enum Page {
    Movie {
        link: String,
        year: Option<String>,
    },
    /// The episode rows that have a download link.
    Episodes(Vec<Episode>),
}

#[derive(Debug)]
struct Episode {
    link: String,
    /// The episode's cell, its line breaks taken out.
    cell: String,
    date: Option<Timestamp>,
}

/// How long a row's page is kept: a movie's a day; a series' an hour, as it gains episodes
/// (the list shows the row the same way meanwhile). Music has no page.
fn life(kind: Kind) -> i64 {
    match kind {
        Kind::Movie | Kind::Music => 24 * 3600,
        Kind::Series => 3600,
    }
}

/// The page of a movie's or series' row at `details`; an error leaves the row out.
fn read_page(t: &MejorTorrent, kind: Kind, details: &str, page: &str) -> Result<Page, SearchError> {
    let sel = selectors();
    let doc = Document::parse(page);
    if kind != Kind::Series {
        let link = sel
            .download
            .select_first(&doc, DOCUMENT)
            .and_then(|a| doc.attr(a, "href"))
            .map(str::trim)
            .filter(|h| !h.is_empty());
        let Some(link) = link else {
            return Err(SearchError::Row(format!("the page {details} shows no download link")));
        };
        let year = sel
            .year
            .select_first(&doc, DOCUMENT)
            .map(|y| doc.text(y).trim().to_string())
            .filter(|y| y.len() == 4 && y.bytes().all(|b| b.is_ascii_digit()));
        return Ok(Page::Movie { link: t.link(link), year });
    }
    let rows = sel.episodes.select_all(&doc, DOCUMENT);
    if rows.is_empty() {
        return Err(SearchError::Row(format!("the page {details} shows no episodes")));
    }
    let mut out = Vec::new();
    for tr in rows {
        let cells: Vec<NodeId> = doc.element_children(tr).collect();
        let Some(link) = cells
            .last()
            .and_then(|&c| child(&doc, c, 0))
            .and_then(|a| doc.attr(a, "href"))
            .map(str::trim)
            .filter(|h| !h.is_empty())
        else {
            continue;
        };
        let Some(&cell) = cells.get(1) else { continue };
        let date = cells.get(2).and_then(|&c| site_date(&doc.text(c)));
        out.push(Episode { link: t.link(link), cell: doc.text(cell).replace('\n', ""), date });
    }
    Ok(Page::Episodes(out))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ask,
    Wait,
    Done,
}

/// A search in progress: a list page, then the page of each row it keeps, then the next list
/// page of a search.
pub struct SearchRun<'a> {
    t: &'a MejorTorrent,
    query: &'a Query,
    plan: Plan,
    state: State,
    url: String,
    hops: u32,
    page: u32,
    /// Whether the list page read links to another.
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
                Step::Request(get(self.url.clone()))
            }
            State::Done => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::Wait => panic!("MejorTorrent: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert_eq!(self.state, State::Wait, "MejorTorrent: an answer nobody asked for");
        if let Some(to) = redirect(&self.url, &resp) {
            match to {
                Ok(_) if self.hops >= MAX_REDIRECTS => self.finish(Err(SearchError::Redirects(format!(
                    "the site redirected the search more than {MAX_REDIRECTS} times"
                )))),
                Ok(url) => {
                    self.hops += 1;
                    self.url = url;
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
        let (rows, more) = match read_list(self.t, &page, self.plan.term.is_none()) {
            Ok(r) => r,
            Err(e) => return self.finish(Err(e)),
        };
        self.more = more && !rows.is_empty();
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
        let cats = MejorTorrent::categories(row.kind, &row.title, &row.quality);
        if !wanted(&cats, &self.query.categories) {
            return false;
        }
        if self.plan.season.is_some() && row.kind != Kind::Series {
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
                self.releases_of(row, Some(&page))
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

    /// The releases of a row's page (none for music: it is its page).
    fn releases_of(&self, row: &Row, page: Option<&Page>) -> Vec<Release> {
        let date = row.date.unwrap_or(self.clock.now);
        let quality = clean_quality(&row.quality);
        let cats = MejorTorrent::categories(row.kind, &row.title, &row.quality);
        let release = |title: String, link: &str, published: Timestamp| Release {
            title: spaced(&title),
            guid: Some(link.to_string()),
            download: Some(link.to_string()),
            details: Some(row.details.clone()),
            categories: cats.clone(),
            published,
            download_volume_factor: Some(0.0),
            upload_volume_factor: Some(1.0),
            ..Release::default()
        };
        match page {
            None => vec![release(row.title.clone(), &row.details, date)],
            Some(Page::Movie { link, year }) => {
                let title = format!("{} {} SPANISH {quality}", row.title, year.as_deref().unwrap_or_default());
                vec![release(title, link, date)]
            }
            Some(Page::Episodes(episodes)) => {
                let name =
                    row.title.split(" - ").map(str::trim).find(|p| !p.is_empty()).unwrap_or(&row.title).to_string();
                let mut out = Vec::new();
                for ep in episodes {
                    let (episode, held) = scene_episode(&ep.cell);
                    if let Some(season) = self.plan.season {
                        let Some((s, from, to)) = held else { continue };
                        if s != season || self.plan.episode.is_some_and(|e| e < from || e > to) {
                            continue;
                        }
                    }
                    let year = self.plan.year.as_deref().filter(|_| self.plan.episode.is_some()).unwrap_or("");
                    out.push(release(
                        format!("{name} {year} {episode} SPANISH {quality}"),
                        &ep.link,
                        ep.date.unwrap_or(date),
                    ));
                }
                out
            }
        }
    }

    /// The next request: a kept row's page, else the next search page, else the end.
    fn advance(&mut self) {
        let wanted = self.query.limit.filter(|&l| l > 0).map(|l| l as usize + self.query.offset.unwrap_or(0) as usize);
        let enough = wanted.is_some_and(|n| self.releases.len() >= n);
        if !enough && self.next_row < self.rows.len() {
            let row = &self.rows[self.next_row];
            let kept = if row.kind == Kind::Music {
                None
            } else {
                self.t.kept.get(&row.details, &row.shown(), self.clock.now)
            };
            let page_to_ask = row.kind != Kind::Music && kept.is_none();
            if !page_to_ask {
                let read = self.releases_of(row, kept.as_deref());
                self.next_row += 1;
                self.keep(Ok(read));
                if self.state == State::Done {
                    return;
                }
                return self.advance();
            }
        }
        if !enough && self.next_row < self.rows.len() {
            self.url = self.rows[self.next_row].details.clone();
            self.state = State::Ask;
            return;
        }
        if !enough && self.more && self.page < PAGES {
            self.page += 1;
            self.rows.clear();
            self.next_row = 0;
            self.url = self.t.list_url(&self.plan, self.page);
            self.state = State::Ask;
            return;
        }
        let mut releases = std::mem::take(&mut self.releases);
        if let Some(n) = self.query.limit.filter(|&l| l > 0) {
            releases.truncate(n as usize + self.query.offset.unwrap_or(0) as usize);
        }
        let tally = std::mem::take(&mut self.tally);
        self.finish(tally.end(releases));
    }

    fn finish(&mut self, result: Result<Outcome, SearchError>) {
        self.state = State::Done;
        self.result = Some(result);
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// A grab in progress: the download link, redirects on the site followed; a web page there (a
/// music release's) read for its download link, followed once.
pub struct GrabRun {
    url: String,
    hops: u32,
    read_page: bool,
    waiting: bool,
    result: Option<Result<Grabbed, SearchError>>,
}

impl GrabRun {
    pub fn step(&mut self) -> Step {
        assert!(!self.waiting, "MejorTorrent: stepped while an answer is owed");
        match self.result.take() {
            None => {
                self.waiting = true;
                Step::Request(Request { method: Method::Get, url: self.url.clone(), headers: Vec::new(), body: None })
            }
            Some(Ok(g)) => Step::Done(Ok(Outcome { releases: Releases::default(), grabbed: Some(g), unread: None })),
            Some(Err(e)) => Step::Done(Err(e)),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert!(self.waiting, "MejorTorrent: an answer nobody asked for");
        self.waiting = false;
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
            200..=299 if is_page(&resp) => {
                if self.read_page {
                    Err(SearchError::NoLink("the download link answered a web page".into()))
                } else {
                    let doc = Document::parse(&String::from_utf8_lossy(&resp.body));
                    match selectors()
                        .download
                        .select_first(&doc, DOCUMENT)
                        .and_then(|a| doc.attr(a, "href"))
                        .map(str::trim)
                        .filter(|h| !h.is_empty())
                    {
                        Some(link) => {
                            self.read_page = true;
                            self.hops = 0;
                            self.url = resolve_url(&self.url, link);
                            return;
                        }
                        None => Err(SearchError::NoLink("the release's page shows no download link".into())),
                    }
                }
            }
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

    const BASE: &str = "https://mt.test/";

    fn mt(match_words: bool) -> MejorTorrent {
        MejorTorrent::new(BASE.into(), move |k| if k == "matchWords" && !match_words { "false" } else { "true" })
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

    fn link(path: &str, title: &str, quality: &str) -> String {
        format!("<a href=\"https://mt.test/{path}\"><p>{title} <span>{quality}</span></p></a>")
    }

    fn newest(rows: &[(&str, &str, &str, &str)]) -> String {
        let list: String = rows
            .iter()
            .map(|(date, path, title, quality)| {
                format!("<div class=\"flex\"><span>{date}</span>{}</div>", link(path, title, quality))
            })
            .collect();
        format!(
            "<html><body><div class=\"flex gap-y-3\"><div><div class=\"flex-col\">{list}</div></div><div>side</div></div></body></html>"
        )
    }

    fn results(rows: &[(&str, &str, &str, &str)], next: bool) -> String {
        let list: String = rows
            .iter()
            .map(|(cat, path, title, quality)| {
                format!("<div class=\"flex flex-row\">{}<span>{cat}</span></div>", link(path, title, quality))
            })
            .collect();
        let nav = if next {
            "<span class=\"relative\"><a class=\"relative\" rel=\"next\" href=\"/busqueda/page/2?q=x\">2</a></span>"
        } else {
            ""
        };
        format!("<html><body><div class=\"w-11/12 mx-auto\">{list}</div>{nav}</body></html>")
    }

    fn movie_page(year: &str, torrent: &str) -> String {
        format!(
            "<html><body><div><div class=\"py-4\"><h1>T</h1></div><div class=\"py-4\"><p><b>G:</b> <a>Drama</a></p><p><b>Año:</b> <a href=\"/x\">{year}</a></p></div><a class=\"ml-2\" href=\"{torrent}\">Descargar</a></div></body></html>"
        )
    }

    fn series_page(eps: &[(&str, &str, &str)]) -> String {
        let rows: String = eps.iter().enumerate().map(|(n, (ep, date, href))| format!("<tr class=\"border\">\n<td>{n}</td>\n<td>{ep}</td>\n<td>{date}</td>\n<td><a href=\"{href}\">D</a></td>\n</tr>")).collect();
        format!("<html><body><table><tr><th>#</th><th>E</th><th>F</th><th>T</th></tr>{rows}</table></body></html>")
    }

    fn run(
        t: &MejorTorrent,
        q: &Query,
        mut answer: impl FnMut(&str) -> Response,
    ) -> (Vec<String>, Result<Outcome, SearchError>) {
        let mut asked = Vec::new();
        let mut r = t.search(q, clock());
        loop {
            match r.step() {
                Step::Request(req) => {
                    asked.push(req.url.clone());
                    let resp = answer(&req.url);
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
    fn asks_the_term_with_wildcards_or_the_newest() {
        let t = mt(true);
        let url = |q: &Query| t.plan(q).map(|p| t.list_url(&p, 1));
        assert_eq!(url(&query(SearchType::Search, None, None, None, &[])).as_deref(), Some("https://mt.test/torrents"));
        assert_eq!(
            url(&query(SearchType::Search, Some("Dune: Parte Dos"), None, None, &[])).as_deref(),
            Some("https://mt.test/busqueda/page/1?q=Dune%25Parte%25Dos")
        );
        let p = t
            .plan(&query(SearchType::Tv, Some("La Casa de Papel S02E03 castellano 2017"), Some("2"), Some("3"), &[]))
            .unwrap();
        assert_eq!(
            (p.term.as_deref(), p.year.as_deref(), p.season, p.episode),
            (Some("La Casa de Papel"), Some("2017"), Some(2), Some(3)),
            "the year off the end, the Spanish words and an episode out"
        );
        assert_eq!(p.words, ["casa", "papel"]);
        assert_eq!(
            url(&query(SearchType::Search, Some("Señor de los anillos"), None, None, &[])).as_deref(),
            Some("https://mt.test/busqueda/page/1?q=Se%C3%B1or%25de%25los%25anillos")
        );
        assert_eq!(
            url(&query(SearchType::Search, Some("\u{30c9}\u{30e9}\u{30b4}\u{30f3}"), None, None, &[])),
            None,
            "nothing left"
        );
        assert_eq!(url(&query(SearchType::Search, Some("spanish"), None, None, &[])), None, "nothing left");
        assert_eq!(
            url(&query(SearchType::Tv, None, Some("1"), Some("2"), &[])).as_deref(),
            Some("https://mt.test/torrents"),
            "a season alone asks the newest"
        );
        assert_eq!(url(&query(SearchType::Search, Some("x"), None, None, &[7000])), None, "a category the site lacks");
        assert!(url(&query(SearchType::Search, Some("x"), None, None, &[5000])).is_some());
    }

    #[test]
    fn rewrites_episodes_into_scene_form() {
        let ep = |c: &str| scene_episode(c);
        assert_eq!(ep("1x02"), ("S01E02".into(), Some((1, 2, 2))));
        assert_eq!(ep("1x02 -"), ("S01E02".into(), Some((1, 2, 2))));
        assert_eq!(ep("5x08 al 5x13."), ("S05E08-E13".into(), Some((5, 8, 13))));
        assert_eq!(ep("2x01 - 2x02 - 2x03."), ("S02E01-E02-E03".into(), Some((2, 1, 3))));
        assert_eq!(ep("1x04 - 05."), ("S01E04-E05".into(), Some((1, 4, 5))));
        assert_eq!(ep("10x100 Final"), ("S10E100 Final".into(), Some((10, 100, 100))));
        assert_eq!(ep(" Especial navidad "), ("Especial navidad".into(), None));
        assert_eq!(clean_quality("[HDTV 720p]"), "HDTV 720p");
        assert_eq!(clean_quality("(BluRay-1080p)"), "BluRay 1080p");
        assert_eq!(clean_quality("(HDRip)"), "BDRip");
        assert_eq!(clean_quality("MicroHD"), "MicroHD");
        assert_eq!(
            site_date("2026-11-30"),
            Some(Timestamp(days_from_civil(2026, 11, 30) * 86_400 - 3600)),
            "midnight in Madrid (CET)"
        );
        assert_eq!(
            site_date("2026-07-01"),
            Some(Timestamp(days_from_civil(2026, 7, 1) * 86_400 - 7200)),
            "midnight in Madrid (CEST)"
        );
        assert_eq!(site_date("2026-02-30"), None);
        assert_eq!(site_date("30/11/2026"), None);
    }

    #[test]
    fn reads_the_newest_rows_and_their_pages() {
        let t = mt(true);
        let list = newest(&[
            ("2026-11-30", "pelicula/1/dune", "Dune: Parte Dos.", "(BluRay-1080p)"),
            ("2026-11-29", "serie/2/mando", "The Mandalorian - 1ª Temporada", "[HDTV 720p]"),
            ("2026-11-28", "musica/3/motomami", "Rosalía - Motomami", "(MP3)"),
            ("2026-11-27", "documental/4/tierra", "Planeta Tierra", "(HDTV)"),
            ("2026-11-30", "pelicula/1/dune", "Dune: Parte Dos.", "(BluRay-1080p)"),
        ]);
        let series = series_page(&[
            ("1x01", "2026-11-20", "https://mt.test/t/m1.torrent"),
            ("1x02 al 1x03", "", "/t/m2.torrent"),
        ]);
        let (asked, out) = run(&t, &query(SearchType::Search, None, None, None, &[]), |url| match url {
            "https://mt.test/torrents" => html(200, &list),
            "https://mt.test/pelicula/1/dune" => html(200, &movie_page(" 2024 ", "/t/dune.torrent")),
            "https://mt.test/serie/2/mando" => html(200, &series),
            u => panic!("asked {u}"),
        });
        assert_eq!(
            asked,
            ["https://mt.test/torrents", "https://mt.test/pelicula/1/dune", "https://mt.test/serie/2/mando"],
            "each page once; none for the music or the documentary"
        );
        let out = out.unwrap();
        assert_eq!(
            titles(&out),
            [
                "Dune: Parte Dos 2024 SPANISH BluRay 1080p",
                "The Mandalorian S01E01 SPANISH HDTV 720p",
                "The Mandalorian S01E02-E03 SPANISH HDTV 720p",
                "Rosalía - Motomami"
            ]
        );
        let r: Vec<Release> = out.releases.to_vec();
        assert_eq!(r[0].download.as_deref(), Some("https://mt.test/t/dune.torrent"));
        assert_eq!(r[0].details.as_deref(), Some("https://mt.test/pelicula/1/dune"));
        assert_eq!(r[0].categories[0], 2000);
        assert_eq!(r[0].published, site_date("2026-11-30").unwrap());
        assert_eq!((r[0].size, r[0].seeders, r[0].leechers), (None, None, None), "the site shows none");
        assert_eq!(r[1].categories[0], 5040, "720p: TV/HD");
        assert_eq!(r[1].published, site_date("2026-11-20").unwrap());
        assert_eq!(r[2].published, site_date("2026-11-29").unwrap(), "no episode date: the list's");
        assert_eq!(r[2].download.as_deref(), Some("https://mt.test/t/m2.torrent"));
        assert_eq!((r[3].categories[0], r[3].download.as_deref()), (3000, Some("https://mt.test/musica/3/motomami")));
    }

    #[test]
    fn searches_pages_and_filters_by_words_season_and_episode() {
        let t = mt(true);
        let first = results(
            &[
                ("Serie", "serie/2/mando", "The Mandalorian - 1ª Temporada", "[HDTV]"),
                ("Película", "pelicula/9/other", "Other Film", "(DVDRip)"),
            ],
            true,
        );
        let second = results(&[("Serie", "serie/5/mando-2", "The Mandalorian - 2ª Temporada", "[HDTV]")], false);
        let series = series_page(&[
            ("1x01", "2026-11-20", "/t/1.torrent"),
            ("1x03 al 1x05", "2026-11-21", "/t/2.torrent"),
            ("Especial", "2026-11-22", "/t/3.torrent"),
        ]);
        let series2 = series_page(&[("2x01", "2026-11-23", "/t/4.torrent")]);
        let answer = |url: &str| match url {
            u if u.starts_with("https://mt.test/busqueda/page/1?") => html(200, &first),
            u if u.starts_with("https://mt.test/busqueda/page/2?") => html(200, &second),
            "https://mt.test/serie/2/mando" => html(200, &series),
            "https://mt.test/serie/5/mando-2" => html(200, &series2),
            u => panic!("asked {u}"),
        };
        let (asked, out) = run(&t, &query(SearchType::Tv, Some("The Mandalorian"), None, None, &[]), answer);
        assert_eq!(
            asked,
            [
                "https://mt.test/busqueda/page/1?q=The%25Mandalorian",
                "https://mt.test/serie/2/mando",
                "https://mt.test/busqueda/page/2?q=The%25Mandalorian",
                "https://mt.test/serie/5/mando-2"
            ],
            "the other film's words differ: its page is not asked"
        );
        assert_eq!(
            titles(&out.unwrap()),
            [
                "The Mandalorian S01E01 SPANISH HDTV",
                "The Mandalorian S01E03-E05 SPANISH HDTV",
                "The Mandalorian Especial SPANISH HDTV",
                "The Mandalorian S02E01 SPANISH HDTV"
            ]
        );
        let (_, out) = run(&t, &query(SearchType::Tv, Some("The Mandalorian"), Some("1"), None, &[]), answer);
        assert_eq!(
            titles(&out.unwrap()),
            ["The Mandalorian S01E01 SPANISH HDTV", "The Mandalorian S01E03-E05 SPANISH HDTV"],
            "a season keeps its episodes"
        );
        let (_, out) = run(&t, &query(SearchType::Tv, Some("The Mandalorian 2019"), Some("1"), Some("4"), &[]), answer);
        assert_eq!(
            titles(&out.unwrap()),
            ["The Mandalorian 2019 S01E03-E05 SPANISH HDTV"],
            "an episode inside a range finds the range"
        );
        let (asked, _) = run(&mt(false), &query(SearchType::Search, Some("The Mandalorian"), None, None, &[]), |u| {
            if u.contains("pelicula/9") { html(200, &movie_page("2001", "/t/o.torrent")) } else { answer(u) }
        });
        assert!(
            asked.contains(&"https://mt.test/pelicula/9/other".to_string()),
            "without matching words every row's page is asked"
        );
        let mut q = query(SearchType::Search, Some("The Mandalorian"), None, None, &[]);
        q.limit = Some(2);
        let (asked, out) = run(&mt(true), &q, answer);
        assert_eq!(asked.len(), 2, "a limit stops asking once it has enough");
        assert_eq!(out.unwrap().releases.len(), 2);
    }

    #[test]
    fn keeps_rows_pages_between_searches() {
        let t = mt(true);
        let q = query(SearchType::Search, None, None, None, &[]);
        let mut list = newest(&[
            ("2026-11-30", "pelicula/1/a", "Aaa", "(DVD)"),
            ("2026-11-30", "serie/2/b", "Bbb - 1ª Temporada", "(HDTV)"),
            ("2026-11-30", "pelicula/3/c", "Ccc", "(DVD)"),
        ]);
        let mut episodes = vec![("1x01", "2026-11-30", "/t/b1.torrent")];
        let at = |now: i64, list: &str, episodes: &[(&str, &str, &str)]| {
            let mut asked = Vec::new();
            let mut r = t.search(&q, Clock { now: Timestamp(now), zone: &UTC });
            loop {
                match r.step() {
                    Step::Request(req) => {
                        asked.push(req.url.trim_start_matches(BASE).to_string());
                        r.feed(match req.url.trim_start_matches(BASE) {
                            "torrents" => html(200, list),
                            "pelicula/3/c" => html(500, "down"),
                            "serie/2/b" => html(200, &series_page(episodes)),
                            _ => html(200, &movie_page("2000", "/t/a.torrent")),
                        });
                    }
                    Step::Done(d) => return (asked, titles(&d.unwrap())),
                }
            }
        };
        let start = 1_764_547_200;
        let (asked, first) = at(start, &list, &episodes);
        assert_eq!(asked, ["torrents", "pelicula/1/a", "serie/2/b", "pelicula/3/c"]);
        assert_eq!(first.len(), 2);
        let (asked, again) = at(start + 900, &list, &episodes);
        assert_eq!(
            (asked, &again),
            (vec!["torrents".to_string(), "pelicula/3/c".to_string()], &first),
            "fifteen minutes on, only the page that failed is asked again"
        );
        episodes.push(("1x02", "2026-12-01", "/t/b2.torrent"));
        let (asked, later) = at(start + 3600, &list, &episodes);
        assert_eq!(
            asked,
            ["torrents", "serie/2/b", "pelicula/3/c"],
            "an hour on, the series' page is read again; the movie's is kept"
        );
        assert_eq!(later.len(), 3, "the series' new episode");
        list = list.replacen("2026-11-30", "2026-12-01", 1);
        let (asked, _) = at(start + 3700, &list, &episodes);
        assert_eq!(
            asked,
            ["torrents", "pelicula/1/a", "pelicula/3/c"],
            "a row the list shows differently (its date) is read again at once"
        );
        let (asked, _) = at(start + 3700 + 24 * 3600, &list, &episodes);
        assert_eq!(asked, ["torrents", "pelicula/1/a", "serie/2/b", "pelicula/3/c"], "a day on, the movie's page too");
    }

    #[test]
    fn failures() {
        let q = query(SearchType::Search, None, None, None, &[]);
        let list = newest(&[
            ("2026-11-30", "pelicula/1/a", "Aaa", "(DVD)"),
            ("2026-11-30", "pelicula/2/b", "Bbb", "(DVD)"),
            ("2026-11-30", "pelicula/3/c", "Ccc", "(DVD)"),
        ]);
        let (_, out) = run(&mt(true), &q, |u| match u {
            "https://mt.test/torrents" => html(200, &list),
            "https://mt.test/pelicula/1/a" => html(404, "gone"),
            "https://mt.test/pelicula/2/b" => html(200, "<html>no link</html>"),
            _ => html(200, &movie_page("2000", "/t/c.torrent")),
        });
        let out = out.unwrap();
        assert_eq!(titles(&out), ["Ccc 2000 SPANISH DVD"]);
        assert_eq!(out.unread.map(|u| u.rows), Some(2), "a page gone, failing, or without its link leaves its row out");
        let (_, out) = run(&mt(true), &q, |u| if u.ends_with("torrents") { html(200, &list) } else { html(500, "x") });
        assert!(matches!(out, Err(SearchError::Row(_))), "every row left out: {out:?}");
        let (_, out) = run(&mt(true), &q, |u| if u.ends_with("torrents") { html(200, &list) } else { html(503, "x") });
        assert!(matches!(out, Err(SearchError::Status(503))), "{out:?}");
        let (_, out) = run(&mt(true), &q, |_| html(200, "<html><p>Mantenimiento</p></html>"));
        assert!(matches!(out, Err(SearchError::Response(_))), "{out:?}");
        let (_, out) = run(&mt(true), &q, |_| html(500, "x"));
        assert!(matches!(out, Err(SearchError::Status(500))), "{out:?}");
        let (asked, out) = run(&mt(true), &query(SearchType::Search, Some("zzz"), None, None, &[]), |_| {
            html(200, &results(&[], true))
        });
        assert_eq!(asked.len(), 1);
        assert!(out.unwrap().releases.is_empty(), "a search page without rows is an empty answer");
    }

    fn grab(link: &str, mut answer: impl FnMut(&str) -> Response) -> (Vec<String>, Result<Outcome, SearchError>) {
        let mut g = mt(true).grab(link);
        let mut asked = Vec::new();
        loop {
            match g.step() {
                Step::Request(req) => {
                    asked.push(req.url.clone());
                    g.feed(answer(&req.url));
                }
                Step::Done(d) => return (asked, d),
            }
        }
    }

    #[test]
    fn grabs_the_file_or_reads_a_page_for_it() {
        let torrent = Response {
            status: 200,
            headers: vec![("content-type".into(), "application/x-bittorrent".into())],
            body: b"d8:announce1:xe".to_vec(),
        };
        let (asked, out) = grab("https://mt.test/t/a.torrent", |_| torrent.clone());
        assert_eq!(asked.len(), 1);
        assert!(matches!(out.unwrap().grabbed, Some(Grabbed::File(_))));
        let (asked, out) = grab("https://mt.test/musica/3/m", |u| {
            if u.ends_with(".torrent") { torrent.clone() } else { html(200, &movie_page("", "/t/m.torrent")) }
        });
        assert_eq!(
            asked,
            ["https://mt.test/musica/3/m", "https://mt.test/t/m.torrent"],
            "a music release's page: its `.ml-2` link followed once"
        );
        assert!(matches!(out.unwrap().grabbed, Some(Grabbed::File(_))));
        let (_, out) = grab("https://mt.test/musica/3/m", |_| html(200, &movie_page("", "/musica/3/m")));
        assert!(matches!(out, Err(SearchError::NoLink(_))), "a page again: {out:?}");
        let (_, out) = grab("https://mt.test/t/a.torrent", |_| html(404, "gone"));
        assert!(matches!(out, Err(SearchError::NoLink(_))));
        let (_, out) = grab("https://mt.test/t/a.torrent", |_| html(503, "down"));
        assert!(matches!(out, Err(SearchError::Status(503))));
    }
}
