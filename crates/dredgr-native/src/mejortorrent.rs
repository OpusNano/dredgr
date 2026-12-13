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
//! - Failures: [`crate::crawler`]'s; a newest page without its list fails the search too, a
//!   row's page without its download link leaves the row out.

use std::time::Duration;

use dredgr_engine::categories::custom_id;
use dredgr_engine::date::{Clock, EuZone, Timestamp, Zone, days_from_civil};
use dredgr_engine::definition::Privacy;
use dredgr_engine::html::{DOCUMENT, Document, NodeId};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, resolve_url};
use dredgr_engine::search::{Grabbed, Method, Query, Request, Response, SearchError, Step};

use crate::crawler::{self, Crawler, Episode, Kind, List, Next, Page, Plan, Row};
use crate::kept::Kept;
use crate::shared::is_page;
use crate::{Session, Setting, Spec, Steps, Tracker, TrackerRun, term};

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
    settings: &[Setting::checkbox_on(
        "matchWords",
        "Match words in title",
        "Leave out a search's rows whose title lacks a word of the term (the site's search is loose)",
    )],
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
    ..Spec::DEFAULT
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

/// What the caps offer.
const PAGE: u32 = 100;

#[derive(Debug)]
pub struct MejorTorrent {
    pub(crate) base: String,
    pub(crate) caps: Caps,
    match_words: bool,
    kept: Kept<Page>,
}

impl MejorTorrent {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> MejorTorrent {
        let caps = Caps {
            limits: Some((PAGE, PAGE)),
            search: Mode { params: vec!["q"] },
            tv: Mode { params: vec!["q", "season", "ep"] },
            movie: Mode { params: vec!["q"] },
            music: Mode { params: vec!["q"] },
            map: crate::category_map(CATEGORIES),
            ..Caps::default()
        };
        MejorTorrent { base, caps, match_words: get("matchWords") != "false", kept: Kept::default() }
    }

    /// What `q` asks; none when the site is not asked (a mode, parameter or category the caps
    /// lack, or a term with nothing left to ask).
    fn plan(&self, q: &Query) -> Option<Plan> {
        Plan::of(&self.caps, self.match_words, q, 1, site_term)
    }
}

impl Tracker for MejorTorrent {
    caps_and_base!();
    fn search<'a>(&'a self, session: &'a mut Session, query: &'a Query, clock: Clock<'a>) -> TrackerRun<'a> {
        crawler::search(self, self.plan(query), session, query, clock)
    }
    // The download link; a music release's is its page, read for the file's link.
    fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> Option<TrackerRun<'a>> {
        Some(TrackerRun::no_login(
            GrabRun { url: link.to_string(), hops: 0, read_page: false, waiting: false, result: None },
            session,
        ))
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

selectors!("MejorTorrent's";
    newest: ".gap-y-3 > div:nth-child(1) > div:nth-child(1)",
    results: "[class~=\"w-11/12\"]",
    first_result: "div.flex-row:nth-child(1)",
    next: "span.relative a.relative[rel=\"next\"]",
    download: ".ml-2[href]",
    year: "div.py-4:nth-child(2) > p:nth-child(2) > a:nth-child(2)",
    episodes: "tr.border",
);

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

/// The category kept for a row: its standard and custom ids.
fn categories(row: &Row) -> Vec<u32> {
    let name = match row.kind {
        Kind::Movie => "Película",
        Kind::Music => "Música",
        _ => {
            let hd = |s: &str| {
                let s = s.to_lowercase();
                s.contains("720p") || s.contains("1080p")
            };
            if hd(&row.title) || hd(&row.quality) { "SerieHD" } else { "Serie" }
        }
    };
    let standard = CATEGORIES.iter().find(|c| c.0 == name).map_or(0, |c| c.1);
    vec![standard, custom_id(name)]
}

impl Crawler for MejorTorrent {
    fn kept(&self) -> &Kept<Page> {
        &self.kept
    }

    fn pages(&self) -> u32 {
        PAGES
    }

    fn list_request(&self, plan: &Plan, page: u32) -> Request {
        crawler::get(match &plan.term {
            None => format!("{}torrents", self.base),
            Some(term) => {
                let wild: String = wildcards(term);
                let mut url = format!("{}busqueda/page/{page}?q=", self.base);
                dredgr_engine::filter::push_url_encoded(&wild, &mut url);
                url
            }
        })
    }

    fn read_list(&self, text: &str, newest: bool) -> Result<List, SearchError> {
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
                    let (details, title, quality) = read_link(self, &doc, a)?;
                    Ok(kind_of_link(&details).map(|kind| Row { kind, title, quality, details, date }))
                })();
                if let Some(read) = read.transpose() {
                    rows.push(read);
                }
            }
            return Ok((rows, Next::Linked(false)));
        }
        let Some(table) =
            sel.results.select_first(&doc, DOCUMENT).filter(|&tb| sel.first_result.select_first(&doc, tb).is_some())
        else {
            return Ok((rows, Next::Linked(false)));
        };
        for r in doc.element_children(table) {
            let read = (|| {
                let a = child(&doc, r, 0).ok_or_else(|| SearchError::Row("a row without its link".into()))?;
                let category = child(&doc, r, 1).map(|c| doc.text(c)).unwrap_or_default();
                let (details, title, quality) = read_link(self, &doc, a)?;
                Ok(kind_of_category(&category).map(|kind| Row { kind, title, quality, details, date: None }))
            })();
            if let Some(read) = read.transpose() {
                rows.push(read);
            }
        }
        let more = !rows.is_empty() && sel.next.select_first(&doc, DOCUMENT).is_some();
        Ok((rows, Next::Linked(more)))
    }

    fn categories(&self, row: &Row) -> Vec<u32> {
        categories(row)
    }

    /// A movie's page gives its link and year; a series' its episodes.
    fn read_page(&self, row: &Row, page: &str) -> Result<Page, SearchError> {
        let details = &row.details;
        let sel = selectors();
        let doc = Document::parse(page);
        if row.kind != Kind::Series {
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
            return Ok(Page::Movie { link: self.link(link), year, size: None });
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
            out.push(Episode { link: self.link(link), cell: doc.text(cell).replace('\n', ""), date });
        }
        Ok(Page::Episodes(out))
    }

    fn releases_of(&self, plan: &Plan, now: Timestamp, row: &Row, page: &Page) -> Vec<Release> {
        let date = row.date.unwrap_or(now);
        let quality = clean_quality(&row.quality);
        let cats = categories(row);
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
            Page::Own => vec![release(row.title.clone(), &row.details, date)],
            Page::Movie { link, year, .. } => {
                let title = format!("{} {} SPANISH {quality}", row.title, year.as_deref().unwrap_or_default());
                vec![release(title, link, date)]
            }
            Page::Episodes(episodes) => {
                let name =
                    row.title.split(" - ").map(str::trim).find(|p| !p.is_empty()).unwrap_or(&row.title).to_string();
                let mut out = Vec::new();
                for ep in episodes {
                    let (episode, held) = scene_episode(&ep.cell);
                    if let Some(season) = plan.season {
                        let Some((s, from, to)) = held else { continue };
                        if s != season || plan.episode.is_some_and(|e| e < from || e > to) {
                            continue;
                        }
                    }
                    let year = plan.year.as_deref().filter(|_| plan.episode.is_some()).unwrap_or("");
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

    /// Music is one release, its download link the page.
    fn pageless(&self, row: &Row) -> bool {
        row.kind == Kind::Music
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

impl Steps for GrabRun {
    fn step(&mut self, _: &mut Session) -> Step {
        assert!(!self.waiting, "MejorTorrent: stepped while an answer is owed");
        if let Some(result) = self.result.take() {
            return crawler::grabbed(result);
        }
        self.waiting = true;
        Step::Request(Request { method: Method::Get, url: self.url.clone(), headers: Vec::new(), body: None })
    }

    fn feed(&mut self, _: &mut Session, resp: Response) {
        assert!(self.waiting, "MejorTorrent: an answer nobody asked for");
        self.waiting = false;
        if !self.read_page && (200..=299).contains(&resp.status) && is_page(&resp) {
            let doc = Document::parse(&String::from_utf8_lossy(&resp.body));
            let link = selectors()
                .download
                .select_first(&doc, DOCUMENT)
                .and_then(|a| doc.attr(a, "href"))
                .map(str::trim)
                .filter(|h| !h.is_empty());
            let Some(link) = link else {
                self.result = Some(Err(SearchError::NoLink("the release's page shows no download link".into())));
                return;
            };
            self.read_page = true;
            self.hops = 0;
            self.url = resolve_url(&self.url, link);
            return;
        }
        self.result = crawler::grab_answer(&mut self.url, &mut self.hops, resp);
    }

    fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

#[cfg(test)]
mod tests {
    use dredgr_engine::date::UTC;

    use super::*;
    use dredgr_engine::search::Run;

    fn html(status: u16, body: &str) -> Response {
        Response {
            status,
            headers: vec![("content-type".into(), "text/html; charset=UTF-8".into())],
            body: body.as_bytes().to_vec(),
        }
    }

    /// What the replays do not send: a term with an episode and an ñ, a day no month has, a
    /// release page without its link or answering 503, a grab's page leading to a page again or
    /// a 503.
    #[test]
    fn cases_the_replays_miss() {
        let t = MejorTorrent::new("https://mt.test/".into(), |_| "true");
        let words = |term: &str| {
            let q = Query { q: Some(term.into()), ..Query::default() };
            t.plan(&q).map(|p| (p.term, p.words))
        };
        assert_eq!(
            words("Señor S02E03 anillos"),
            Some((Some("Señor anillos".to_string()), vec!["senor".to_string(), "anillos".to_string()]))
        );
        assert_eq!(site_date("2026-02-30"), None);

        let list = "<html><body><div class=\"flex gap-y-3\"><div><div class=\"flex-col\"><div class=\"flex\"><span>2026-11-30</span><a href=\"https://mt.test/pelicula/1/a\"><p>Aaa <span>(DVD)</span></p></a></div><div class=\"flex\"><span>2026-11-30</span><a href=\"https://mt.test/pelicula/2/b\"><p>Bbb <span>(DVD)</span></p></a></div></div></div><div>side</div></div></body></html>";
        let newest = Query::default();
        for (status, page, failure) in [(200, "<html>no link</html>", "Row"), (503, "", "Status(503)")] {
            let mut session = Session::new();
            let mut search = t.search(&mut session, &newest, Clock { now: Timestamp(1_800_000_000), zone: &UTC });
            let out = loop {
                match search.step() {
                    Step::Request(req) if req.url.ends_with("torrents") => search.feed(html(200, list)),
                    Step::Request(_) => search.feed(html(status, page)),
                    Step::Done(d) => break d,
                }
            };
            let got = format!("{out:?}");
            assert!(got.starts_with(&format!("Err({failure}")), "{got}");
        }

        let page = "<html><body><a class=\"ml-2\" href=\"/musica/3/m\">Descargar</a></body></html>";
        for (status, want) in [(200, "NoLink"), (503, "Status(503)")] {
            let mut session = Session::new();
            let mut grab = t.grab(&mut session, "https://mt.test/musica/3/m").unwrap();
            let out = loop {
                match grab.step() {
                    Step::Request(_) => grab.feed(html(status, page)),
                    Step::Done(d) => break d,
                }
            };
            assert!(format!("{out:?}").starts_with(&format!("Err({want}")), "{out:?}");
        }
    }
}
