//! 1TamilMV (www.1tamilmv.<tld>, the domain changing every week or two), a public Invision
//! forum of Tamil, Telugu, Hindi, Malayalam and Kannada releases. Prowlarr never had it;
//! Jackett 0.25.103's `TamilMV.cs` (read as data, the custom-code rule) is the reference it is
//! checked against in the mock: golden `jackett-0.25.103/native/tamilmv.json`
//! (`cargo xt compare jackett tamilmv`), replayed by `compare_jackett::replay`. The pages' shape
//! is the one Jackett reads; nothing here was read from the site itself.
//!
//! - Topics: a term asks the forum's search API, `GET search/api/search.php?q=<term>&page=1&
//!   per_page=100&sort=newest` (the term as .NET's `Uri.EscapeDataString` writes it), whose
//!   `results[]` with a `starter_role` and a `tid` are topics at
//!   `index.php?/forums/topic/<tid>-<slug>/` (the slug as Invision writes it from the title).
//!   No term: the home page's topic links, its "Top releases" box first, then "Recently added"
//!   (else the forum's lists, else every topic link). Topics of the forums that hold no releases
//!   (songs, news, requests, the lounge) and samples' topics are left out. At most
//!   [`MAX_TOPICS`] topics are read, newest first (EXPLAINED `tamilmv-topics`: Jackett reads
//!   every topic of a search up to 100 releases).
//! - Topic pages are independent, so they are asked [`IN_FLIGHT`] at a time
//!   ([`Run::alongside`]): a search costs the list and four rounds, not twenty-one requests one
//!   after the other. A topic's releases are kept for the next searches for [`TOPIC_LIFE`]
//!   ([`crate::kept`]): an RSS sync asks only the topics new since the last.
//! - A topic page: a release per `.torrent` attachment (`a[data-fileext=torrent]`, else a link to
//!   `attachment.php?id=` or to a `.torrent`), titled by the attachment's name without the site's
//!   `www.1TamilMV.<tld> - ` prefix and `.torrent` (setting `stripPrefix`); trailers, samples,
//!   songs, promos and the like left out (setting `filterSamples`). The size from the name
//!   (`2.5GB`, binary units), else from the nearest text before the link that states a size or a
//!   quality, which then also titles the release when it holds a year or a quality. The topic's
//!   first `time[datetime]` dates every release of it. The n-th magnet of the page goes with the
//!   n-th attachment (EXPLAINED `tamilmv-magnets`: an attachment past the magnets gets none;
//!   Jackett the first). Categories from the title: audio (FLAC lossless, else MP3), else TV
//!   when it states a season or episode, else movies; foreign, with UHD, HD or SD by its
//!   quality.
//! - A term keeps only the releases whose title holds each of its words (and the `S01E02` asked),
//!   as Jackett does; then the newest first, one release per link.
//! - Seeders and peers: the forum shows none, so none are written (EXPLAINED `tamilmv-peers`:
//!   Jackett writes 1 and 1). Free: nothing counts down.
//! - Failures: the home page or the search API answering other than 2xx (redirects followed)
//!   or not as JSON fails the search (EXPLAINED `tamilmv-search-failing`: Jackett answers a
//!   failing search API empty); a topic page that fails is left out and the others kept
//!   (`rows-left-out`), every topic failing fails the search.
//! - Grabs: the attachment's link as it is, no session.

use std::sync::Arc;
use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, wanted};
use dredgr_engine::css::Selector;
use dredgr_engine::date::{Clock, parse_loose};
use dredgr_engine::definition::Privacy;
use dredgr_engine::html::{DOCUMENT, Document, Kind, NodeId};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::regex::Regex;
use dredgr_engine::release::{Release, Releases, is_info_hash, resolve_url};
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError, Step};
use serde_json::Value;

use crate::kept::Kept;
use crate::{Rows, Setting, SettingKind, Spec, term};

pub const SPEC: Spec = Spec {
    id: "tamilmv",
    name: "1TamilMV",
    implementation: "TamilMV",
    description: "1TamilMV is a Public Indian torrent tracker for Tamil, Telugu, Hindi, Malayalam, and Kannada releases.",
    language: "ta-IN",
    links: &["https://www.1tamilmv.fr/"],
    legacy: &[
        "https://www.1tamilmv.ac/",
        "https://www.1tamilmv.eu/",
        "https://www.1tamilmv.pizza/",
        "https://www.1tamilmv.wtf/",
        "https://www.1tamilmv.unblockninja.com/",
        "https://www.1tamilmv.style/",
        "https://www.1tamilmv.insure/",
        "https://www.1tamilmv.io/",
        "https://www.1tamilmv.ceo/",
        "https://www.1tamilmv.money/",
    ],
    privacy: Privacy::Public,
    settings: &[
        Setting {
            name: "stripPrefix",
            label: "Strip website prefix from torrent titles",
            kind: SettingKind::Checkbox,
            help: "Drop the site's `www.1TamilMV.<tld> - ` from the start of each title",
            required: false,
            default: "true",
        },
        Setting {
            name: "filterSamples",
            label: "Filter out trailers, samples, and promo releases",
            kind: SettingKind::Checkbox,
            help: "Leave out attachments named as trailers, teasers, samples, songs, promos, interviews and the like",
            required: false,
            default: "true",
        },
    ],
    compared_with: "0.25.103",
    declared: &[
        "native-add-empty",
        "rows-left-out",
        "tamilmv-topics",
        "tamilmv-magnets",
        "tamilmv-peers",
        "tamilmv-search-failing",
        "tamilmv-tv",
    ],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Least time per request to the site: Jackett spaces its requests 1.1 s apart for the site's
/// Cloudflare limit. Topic pages asked [`IN_FLIGHT`] at once keep the host for that each, so the
/// site sees no more requests than Jackett sends; a 429 is backed off as any site's is.
pub const SPACING: Duration = Duration::from_millis(1100);

/// Topic pages read per search at most (Jackett's for the home page).
const MAX_TOPICS: usize = 20;

/// Topic pages asked at once.
const IN_FLIGHT: usize = 5;

/// How long a topic's releases are kept between searches ([`Kept`]): an hour, as a topic gains
/// attachments when new qualities are posted. Its address holds its title's slug, which the
/// forum writes again when the title is edited for a new quality: that topic is read again at
/// once.
const TOPIC_LIFE: i64 = 3600;

/// Redirects followed on the site for one page.
const MAX_REDIRECTS: u32 = 4;

/// What the caps offer.
const PAGE: u32 = 100;

/// The categories: (id, description), standard ids as Jackett maps them (its site ids 3020
/// and 3040 are the standard Audio/Lossless and Audio/Video: the standard ids are used both
/// ways here).
const CATEGORIES: &[(u32, &str)] = &[
    (2000, "Movies"),
    (2040, "Movies/HD"),
    (2045, "Movies/UHD"),
    (2030, "Movies/SD"),
    (2010, "Movies/Foreign"),
    (5000, "TV"),
    (5040, "TV/HD"),
    (5045, "TV/UHD"),
    (5030, "TV/SD"),
    (5020, "TV/Foreign"),
    (3000, "Audio"),
    (3010, "Audio/MP3"),
    (3040, "Audio/Lossless"),
    (3020, "Audio/Video"),
];

#[derive(Debug)]
pub struct TamilMv {
    pub(crate) base: String,
    pub(crate) caps: Caps,
    strip_prefix: bool,
    filter_samples: bool,
    kept: Kept<Vec<Release>>,
}

impl TamilMv {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> TamilMv {
        let mappings = CATEGORIES
            .iter()
            .map(|&(id, desc)| Mapping {
                tracker: id.to_string(),
                standard: id,
                custom: None,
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
        TamilMv {
            base,
            caps,
            strip_prefix: get("stripPrefix") != "false",
            filter_samples: get("filterSamples") != "false",
            kept: Kept::default(),
        }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        Vec::new()
    }

    /// The site's address without its last `/`.
    fn root(&self) -> &str {
        self.base.trim_end_matches('/')
    }

    /// A link as the site writes it (absolute, from its root, or relative), under its address.
    fn link(&self, href: &str) -> String {
        if href.starts_with('/') {
            format!("{}{href}", self.root())
        } else if href.get(..4).is_some_and(|h| h.eq_ignore_ascii_case("http")) {
            href.to_string()
        } else {
            resolve_url(&self.base, href)
        }
    }

    /// A topic's address from a link to it, as it is asked; none when the link is no topic of
    /// a forum with releases (its id under 1000 is the forum's own pages').
    fn topic(&self, href: &str) -> Option<String> {
        let p = patterns();
        let href = href.trim();
        if href.is_empty() || is(&p.excluded_forum, href) {
            return None;
        }
        let id = p.topic.captures(href).ok().flatten().and_then(|c| c.get(1).and_then(|d| d.parse::<i32>().ok()))?;
        if id < 1000 {
            return None;
        }
        let mut url = href.split('#').next().unwrap_or("");
        for cut in ["&do=", "?do="] {
            if url.contains(&format!("{cut}findComment")) {
                url = url.split(cut).next().unwrap_or("");
            }
        }
        Some(self.link(url))
    }

    /// The term asked of the search API and matched against titles: the query's, sanitized as
    /// Jackett's are, then the season and episode asked (`S01`, `S01E02`, `2024.03.05`).
    fn term(&self, q: &Query) -> String {
        let mut term = term::sanitized(q.q.as_deref().unwrap_or(""));
        term.push(' ');
        term.push_str(&episode_string(q));
        term.trim().to_string()
    }

    pub(crate) fn search<'a>(&'a self, query: &'a Query, clock: Clock<'a>) -> SearchRun<'a> {
        let mut run = SearchRun {
            t: self,
            query,
            words: Vec::new(),
            home: false,
            state: State::Done,
            url: String::new(),
            hops: 0,
            topics: Vec::new(),
            queue: Vec::new(),
            next: 0,
            offered: 0,
            sent: std::collections::VecDeque::new(),
            pages: Vec::new(),
            result: None,
            clock,
        };
        if self.caps.answers_empty(query) {
            return run;
        }
        let term = self.term(query);
        run.state = State::List;
        if term.is_empty() {
            run.home = true;
            run.url = self.base.clone();
        } else {
            run.words = query_words(&term);
            let mut url = format!("{}/search/api/search.php?q=", self.root());
            escape_data(&term, &mut url);
            url.push_str("&page=1&per_page=100&sort=newest");
            run.url = url;
        }
        run
    }

    /// The releases of a topic's page; none when the topic is in a forum without releases.
    fn read_topic(&self, page: &str, details: &str, clock: &Clock<'_>) -> Vec<Release> {
        let doc = Document::parse(page);
        let sel = selectors();
        let p = patterns();
        for a in sel.breadcrumb.select_all(&doc, DOCUMENT) {
            if doc.attr(a, "href").is_some_and(|h| is(&p.excluded_forum, h)) || is(&p.excluded_forum, &doc.text(a)) {
                return Vec::new();
            }
        }
        let magnets: Vec<String> = sel
            .magnet
            .select_all(&doc, DOCUMENT)
            .into_iter()
            .filter_map(|a| doc.attr(a, "href").map(str::trim).filter(|m| !m.is_empty()).map(str::to_string))
            .collect();
        let mut links = sel.attachment.select_all(&doc, DOCUMENT);
        if links.is_empty() {
            links = sel
                .any_link
                .select_all(&doc, DOCUMENT)
                .into_iter()
                .filter(|&a| {
                    let h = doc.attr(a, "href").unwrap_or("").to_lowercase();
                    h.contains("attachment.php?id=")
                        || h.ends_with(".torrent")
                        || doc.text(a).trim().to_lowercase().ends_with(".torrent")
                })
                .collect();
        }
        // Invision's `<time datetime="2026-11-30T14:05:00Z">` of the topic's first post.
        let published = sel
            .time
            .select_first(&doc, DOCUMENT)
            .and_then(|t| doc.attr(t, "datetime"))
            .and_then(|d| parse_loose(d.trim(), clock).ok())
            .unwrap_or(clock.now);
        let mut out = Vec::new();
        for (i, &a) in links.iter().enumerate() {
            let href = doc.attr(a, "href").map(str::trim).unwrap_or("");
            let text = doc.text(a);
            let raw = Some(text.trim())
                .filter(|t| !t.is_empty())
                .or_else(|| doc.attr(a, "title").map(str::trim))
                .unwrap_or("");
            if href.is_empty() || raw.is_empty() {
                continue;
            }
            let lower = href.to_lowercase();
            if !raw.to_lowercase().ends_with(".torrent")
                && !lower.contains("attachment.php?id=")
                && !lower.ends_with(".torrent")
            {
                continue;
            }
            if self.filter_samples && is(&p.excluded_titles, raw) {
                continue;
            }
            let link = self.link(href);
            let mut title = clean_title(raw, self.strip_prefix);
            let mut size = size_of(&title);
            if size == 0
                && let Some(header) = preceding_header(&doc, a)
            {
                size = size_of(&header).max(0);
                let header =
                    clean_title(header.trim_end_matches(|c: char| c.is_whitespace() || c == ':'), self.strip_prefix);
                if !header.is_empty() && (is(&p.year, &header) || is(&p.quality, &header)) {
                    let ext = p.extension.captures(&title).ok().flatten().and_then(|c| c.get(0)).map(str::to_string);
                    title = match ext {
                        Some(e) if !header.to_lowercase().ends_with(&e.to_lowercase()) => format!("{header}{e}"),
                        _ => header,
                    };
                }
            }
            let magnet = magnets.get(i).cloned();
            let infohash = magnet
                .as_deref()
                .and_then(|m| p.btih.captures(m).ok().flatten())
                .and_then(|c| c.get(1))
                .map(str::to_lowercase)
                .filter(|h| is_info_hash(h));
            out.push(Release {
                categories: categories(&title),
                title,
                guid: Some(link.clone()),
                download: Some(link),
                magnet,
                infohash,
                details: Some(details.to_string()),
                size: (size > 0).then_some(size),
                published,
                download_volume_factor: Some(0.0),
                upload_volume_factor: Some(1.0),
                ..Release::default()
            });
        }
        out
    }

    /// The topics of the home page, at most [`MAX_TOPICS`].
    fn home_topics(&self, page: &str) -> Vec<String> {
        let doc = Document::parse(page);
        let sel = selectors();
        let (mut top, mut recent) = (Vec::new(), Vec::new());
        for c in sel.banger.select_all(&doc, DOCUMENT) {
            let header =
                sel.banger_header.select_first(&doc, c).map(|h| doc.text(h).to_uppercase()).unwrap_or_default();
            if header.contains("TOP RELEASES") {
                top.extend(self.topics_in(&doc, c));
            } else if header.contains("RECENTLY ADDED") {
                recent.extend(self.topics_in(&doc, c));
            }
        }
        let mut topics = Vec::new();
        push_new(&mut topics, top.into_iter().chain(recent));
        if topics.is_empty() {
            for el in sel.lists.select_all(&doc, DOCUMENT) {
                push_new(&mut topics, self.topics_in(&doc, el));
            }
        }
        if topics.is_empty() {
            push_new(&mut topics, self.topics_in(&doc, DOCUMENT));
        }
        topics.truncate(MAX_TOPICS);
        topics
    }

    /// The topics linked below `el`, in order, each once.
    fn topics_in(&self, doc: &Document, el: NodeId) -> Vec<String> {
        let mut out = Vec::new();
        push_new(
            &mut out,
            selectors()
                .any_link
                .select_all(doc, el)
                .into_iter()
                .filter_map(|a| doc.attr(a, "href").and_then(|h| self.topic(h))),
        );
        out
    }

    /// The topics of the search API's answer, at most [`MAX_TOPICS`].
    fn api_topics(&self, body: &[u8]) -> Result<Vec<String>, SearchError> {
        let json: Value = serde_json::from_slice(body)
            .map_err(|e| SearchError::Response(format!("the search API answered no JSON: {e}")))?;
        let mut topics = Vec::new();
        for item in json.get("results").and_then(Value::as_array).into_iter().flatten() {
            let role = match item.get("starter_role") {
                None | Some(Value::Null) => continue,
                Some(Value::String(s)) => s.trim().to_string(),
                Some(v) => v.to_string(),
            };
            if role.is_empty() {
                continue;
            }
            let tid = match item.get("tid") {
                Some(Value::Number(n)) => n.as_i64(),
                Some(Value::String(s)) => s.trim().parse::<i64>().ok(),
                _ => None,
            };
            let Some(tid) = tid.filter(|&t| t > 0) else { continue };
            let title = item.get("title").and_then(Value::as_str).unwrap_or("");
            if is(&patterns().excluded_titles, title) {
                continue;
            }
            if let Some(url) = self.topic(&format!("{}/index.php?/forums/topic/{tid}-{}/", self.root(), slug(title))) {
                push_new(&mut topics, [url]);
            }
        }
        topics.truncate(MAX_TOPICS);
        Ok(topics)
    }
}

/// `items` appended to `list`, each only when the list does not hold it yet (any case).
fn push_new(list: &mut Vec<String>, items: impl IntoIterator<Item = String>) {
    for item in items {
        if !list.iter().any(|l| l.eq_ignore_ascii_case(&item)) {
            list.push(item);
        }
    }
}

/// The season and episode of `q` as Jackett adds them to the term: `S01`, `S01E02`, `S01E02A`
/// (an episode that is no number), or `2024.03.05` for a daily show (`season=2024&ep=03/05`).
fn episode_string(q: &Query) -> String {
    let Some(season) = q.season.as_deref().map(str::trim).and_then(|s| s.parse::<u32>().ok()).filter(|&s| s > 0) else {
        return String::new();
    };
    let ep = q.ep.as_deref().map(str::trim).unwrap_or("");
    if (1000..=9999).contains(&season) {
        let b = ep.as_bytes();
        if b.len() == 5 && b[2] == b'/' && b[..2].iter().chain(&b[3..]).all(u8::is_ascii_digit) {
            let (m, d) = (ep[..2].parse::<u32>().unwrap_or(0), ep[3..].parse::<u32>().unwrap_or(0));
            let days = [
                31,
                if season % 4 == 0 && (season % 100 != 0 || season % 400 == 0) { 29 } else { 28 },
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
            if (1..=12).contains(&m) && d >= 1 && d <= days[m as usize - 1] {
                return format!("{season}.{m:02}.{d:02}");
            }
        }
    }
    if ep.is_empty() {
        return format!("S{season:02}");
    }
    match ep.parse::<i64>() {
        Ok(n) => format!("S{season:02}E{n:02}"),
        Err(_) => format!("S{season:02}E{ep}"),
    }
}

/// The parts of a term every kept title must hold: its runs of word characters longer than one,
/// but `and`, `the` and `an`; lower case and unaccented.
fn query_words(term: &str) -> Vec<String> {
    term.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| w.chars().count() > 1)
        .map(folded)
        .filter(|w| !matches!(w.as_str(), "and" | "the" | "an"))
        .collect()
}

/// Text lower case, Latin letters without their accents: how titles are matched.
fn folded(text: &str) -> String {
    text.to_lowercase().chars().map(crate::mejortorrent::unaccented).collect()
}

/// `text` escaped as .NET's `Uri.EscapeDataString` does (RFC 3986: all but the unreserved
/// characters, UTF-8 bytes in upper-case hex), appended to `out`.
fn escape_data(text: &str, out: &mut String) {
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
}

/// A topic's slug as Invision writes it from the title: entities decoded, every character but
/// word characters, white space and `-` dropped (`DD+5.1` is `dd51`), runs of white space, `_`
/// and `-` one `-`, lower case; `t` when nothing is left.
fn slug(title: &str) -> String {
    let decoded = dredgr_engine::filter::html_decode(title);
    let kept: String =
        decoded.chars().filter(|&c| c.is_alphanumeric() || c == '_' || c.is_whitespace() || c == '-').collect();
    let joined = kept
        .split(|c: char| c.is_whitespace() || c == '_' || c == '-')
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let slug = joined.to_lowercase();
    if slug.is_empty() { "t".into() } else { slug }
}

/// An attachment's name as a title: the site's prefix out (when `strip`), `.torrent` out, white
/// space runs one space, trimmed.
fn clean_title(raw: &str, strip: bool) -> String {
    let mut title = raw.trim().to_string();
    if strip && let Some(m) = patterns().prefix.captures(&title).ok().flatten().and_then(|c| c.range(0)) {
        title.replace_range(m, "");
    }
    if title.len() >= 8
        && title.is_char_boundary(title.len() - 8)
        && title[title.len() - 8..].eq_ignore_ascii_case(".torrent")
    {
        title.truncate(title.len() - 8);
    }
    title.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The first size `text` states (`2.5GB`, `700 MB`), binary units (GB and MB rounded, KB
/// truncated as Jackett's); 0 when none.
fn size_of(text: &str) -> i64 {
    let Some(c) = patterns().size.captures(text).ok().flatten() else { return 0 };
    let Some(n) = c.get(1).and_then(|n| n.parse::<f64>().ok()) else { return 0 };
    match c.get(2).map(str::to_ascii_uppercase).as_deref() {
        Some("GB") => (n * 1024.0 * 1024.0 * 1024.0).round() as i64,
        Some("MB") => (n * 1024.0 * 1024.0).round() as i64,
        Some("KB") => (n * 1024.0) as i64,
        _ => 0,
    }
}

/// The nearest text before an attachment's link, in its post, that states a size or a
/// quality: the release's own heading when the attachment's name lacks them. Earlier siblings
/// first (text or elements, the nearest first), then the parent's, up to the post's content.
fn preceding_header(doc: &Document, link: NodeId) -> Option<String> {
    let p = patterns();
    let mut current = link;
    loop {
        let mut prev = doc.prev_sibling(current);
        while let Some(n) = prev {
            let text = doc.text(n);
            let text = text.trim();
            if text.chars().count() > 15
                && !text.to_lowercase().ends_with(".torrent")
                && !text.contains("MAGNET")
                && !text.contains("DIRECT LINK")
                && (is(&p.size, text) || is(&p.quality, text))
            {
                return Some(text.to_string());
            }
            prev = doc.prev_sibling(n);
        }
        let parent = doc.parent(current)?;
        if !matches!(doc.kind(parent), Kind::Element) {
            return None;
        }
        let name = doc.name(parent);
        let classes = doc.attr(parent, "class").unwrap_or("");
        if name.eq_ignore_ascii_case("body")
            || name.eq_ignore_ascii_case("html")
            || classes.split_ascii_whitespace().any(|c| c == "cPost_contentWrap")
            || doc.attr(parent, "data-role") == Some("commentContent")
        {
            return None;
        }
        current = parent;
    }
}

/// A release's categories by its title: audio (lossless when FLAC, else MP3); else TV when it
/// states a season or episode, else movies; foreign, with UHD, HD or SD by its quality. A
/// season's episode (`S02E03`) is TV (EXPLAINED `tamilmv-tv`: Jackett's pattern wants a word's
/// end right after `S02`, so it files episodes under movies, where a TV search drops them).
fn categories(title: &str) -> Vec<u32> {
    let p = patterns();
    if is(&p.audio, title) {
        return vec![3000, if title.to_lowercase().contains("flac") { 3040 } else { 3010 }];
    }
    let (base, quality) =
        if is(&p.tv, title) { (vec![5000, 5020], [5045, 5040, 5030]) } else { (vec![2000, 2010], [2045, 2040, 2030]) };
    let mut cats = base;
    if is(&p.uhd, title) {
        cats.push(quality[0]);
    } else if is(&p.hd, title) {
        cats.push(quality[1]);
    } else if is(&p.sd, title) {
        cats.push(quality[2]);
    }
    cats
}

fn is(re: &Regex, text: &str) -> bool {
    re.is_match(text).unwrap_or(false)
}

struct Selectors {
    breadcrumb: Selector,
    magnet: Selector,
    attachment: Selector,
    any_link: Selector,
    time: Selector,
    banger: Selector,
    banger_header: Selector,
    lists: Selector,
}

fn selectors() -> &'static Selectors {
    static S: std::sync::OnceLock<Selectors> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let s = |t: &str| Selector::new(t).expect("1TamilMV's selectors compile");
        Selectors {
            breadcrumb: s(".ipsBreadcrumb a[href], [data-role='breadcrumbList'] a[href], .ipsType_breadcrumb a[href]"),
            magnet: s("a[href^='magnet:?']"),
            attachment: s("a[data-fileext='torrent'][href]"),
            any_link: s("a[href]"),
            time: s("time[datetime]"),
            banger: s(".banger-container"),
            banger_header: s(".banger-header"),
            lists: s(".banger-container, .ipsType_break, .ipsContained, .cTopicList, .ipsDataList"),
        }
    })
}

/// Jackett's patterns (.NET semantics, case ignored).
struct Patterns {
    topic: Regex,
    btih: Regex,
    size: Regex,
    prefix: Regex,
    excluded_titles: Regex,
    excluded_forum: Regex,
    quality: Regex,
    year: Regex,
    extension: Regex,
    tv: Regex,
    audio: Regex,
    uhd: Regex,
    hd: Regex,
    sd: Regex,
}

fn patterns() -> &'static Patterns {
    static P: std::sync::OnceLock<Patterns> = std::sync::OnceLock::new();
    P.get_or_init(|| {
        let r = |p: &str| Regex::new(&format!("(?i){p}")).expect("1TamilMV's patterns compile");
        Patterns {
            topic: r(r"/forums/topic/(\d+)"),
            btih: r(r"urn:btih:([a-zA-Z0-9]+)"),
            size: r(r"(?:^|[^\w.])(\d+(?:\.\d+)?)\s*(GB|MB|KB)(?![a-zA-Z])"),
            prefix: r(r"^(?:www\.)?(?:1?tamilmv|tamilblasters|tamilrockers)\.[a-z0-9]+\s*-\s*"),
            excluded_titles: r(concat!(
                r"\b(?:official\s+)?(?:theatrical\s+)?trailers?\b(?!\s*park\b)",
                r"|\bteasers?\b",
                r"|\bsamples?\b",
                r"|\bvideo\s+songs?\b",
                r"|\blyric(?:al)?\s+videos?\b",
                r"|\bmusic\s+videos?\b",
                r"|\b(?:full\s+)?albums?\b",
                r"|\b(?:audio|music)\s+(?:launch|release|jukebox)\b",
                r"|\b(?:audio|music|single)\s+(?:tracks?|singles?)\b",
                r"|\b\d+(?:st|nd|rd|th)\s+single\b",
                r"|\b(?:motion\s+picture\s+)?soundtracks?\b",
                r"|\b(?:original\s+)?background\s+scores?\b",
                r"|\boriginal\s+(?:motion\s+picture\s+)?score\b",
                r"|\b(?:first\s+look|glimpse|promos?|sneak\s+peek)\b",
                r"|\b(?:launch|launched)\s+videos?\b",
                r"|\b(?:success\s+meet|press\s+meet|pre[- ]?release\s+event)\b",
                r"|\b(?:making|behind[- ]the[- ]scenes|BTS)\s+videos?\b",
                r"|\b(?:exclusive\s+|public\s+|press\s+|cast\s+|special\s+)?interview\s+with\b",
                r"|\b(?:exclusive|press\s+meet|cast)\s+interviews?\b",
                r"|\b(?:movie|public|theatre|theater|audience|trailer|teaser)\s+(?:review|reviews|reaction|reactions)\b",
                r"|\b(?:full|awards?|award)\s+show\b",
                r"|\b(?:speech|speeches)\b",
            )),
            excluded_forum: r(r"video[- ]songs?|mp3[- ]songs?|cinema[- ]news|general[- ]videos|watch[- ].*?[- ]online|post[- &]*share[- ]here|request[- ]section|members[- ]lounge|/forums?/forum/(?:15|16|18|28|30|32|40|41|43|51|52|54|62|63|65|73|74|75|76|89|92|93|95|102|103|104)\b"),
            quality: r(r"\b(?:2160p|1080p|720p|480p|4k|uhd|hdrip|web-dl|predvd|dvdrip|x264|x265|hevc|avc|aac)\b"),
            year: r(r"\b(?:19\d{2}|20\d{2})\b"),
            extension: r(r"\.(?![0-9]+$)[a-zA-Z0-9]{2,4}$"),
            tv: r(r"\b(?:s\d+(?:\s?e\d+)*|ep\s*\(?\d+|season\s*\d+|series|episode)\b"),
            audio: r(r"\b(?:ost|soundtrack|flac|mp3\s*songs?|audio\s*songs?)\b"),
            uhd: r(r"\b(?:2160p|4k|uhd)\b"),
            hd: r(r"\b(?:1080p|fhd|720p|hd)\b"),
            sd: r(r"\b(?:480p|sd)\b"),
        }
    })
}

#[derive(Debug, PartialEq)]
enum State {
    /// The home page or the search API is to be asked (again, after a redirect).
    List,
    WaitList,
    /// Topic pages are asked, [`IN_FLIGHT`] at a time.
    Topics,
    Done,
}

/// A search in progress: the home page or the search API, then its topics' pages.
pub struct SearchRun<'a> {
    t: &'a TamilMv,
    query: &'a Query,
    /// The words a title must hold; none without a term.
    words: Vec<String>,
    /// The list is the home page (no term), not the search API.
    home: bool,
    state: State,
    /// The list's address (the home page or the search API), redirects followed.
    url: String,
    hops: u32,
    /// The topics read, in the list's order: their pages' answers go to `pages` by this index.
    topics: Vec<String>,
    /// The requests still to send: (the topic's index, the address, the redirects so far).
    queue: Vec<(usize, String, u32)>,
    /// The next of `queue` to send.
    next: usize,
    /// Up to where `queue` has been handed out with the last step ([`SearchRun::alongside`]).
    offered: usize,
    /// The requests sent and not yet answered, in the order they were sent.
    sent: std::collections::VecDeque<(usize, String, u32)>,
    /// Each topic's releases, or why it was left out; none while it is not answered.
    pages: Vec<Option<Result<Arc<Vec<Release>>, SearchError>>>,
    result: Option<Result<Outcome, SearchError>>,
    clock: Clock<'a>,
}

fn get(url: String, referer: Option<&str>) -> Request {
    let mut headers = vec![("Accept".into(), "text/html,application/json".into())];
    if let Some(r) = referer {
        headers.push(("Referer".into(), r.to_string()));
    }
    Request { method: Method::Get, url, headers, body: None }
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
            State::List => {
                self.state = State::WaitList;
                let referer = (!self.home).then_some(self.t.base.as_str());
                Step::Request(get(self.url.clone(), referer))
            }
            State::Topics => {
                assert!(self.sent.is_empty(), "1TamilMV: stepped while answers are owed");
                let (i, url, hops) = self.queue[self.next].clone();
                self.sent.push_back((i, url.clone(), hops));
                self.next += 1;
                self.offered = (self.next - 1 + IN_FLIGHT).min(self.queue.len());
                Step::Request(get(url, Some(&self.t.base)))
            }
            State::Done => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::WaitList => panic!("1TamilMV: stepped while an answer is owed"),
        }
    }

    /// The topic pages sent together with the last step's.
    pub fn alongside(&mut self) -> Vec<Request> {
        if self.state != State::Topics || self.offered <= self.next {
            return Vec::new();
        }
        let more: Vec<(usize, String, u32)> = self.queue[self.next..self.offered].to_vec();
        self.next = self.offered;
        more.into_iter()
            .map(|(i, url, hops)| {
                self.sent.push_back((i, url.clone(), hops));
                get(url, Some(&self.t.base))
            })
            .collect()
    }

    pub fn feed(&mut self, resp: Response) {
        match self.state {
            State::WaitList => self.feed_list(resp),
            State::Topics => self.feed_topic(resp),
            _ => panic!("1TamilMV: an answer nobody asked for"),
        }
    }

    fn feed_list(&mut self, resp: Response) {
        if let Some(to) = redirect(&self.url, &resp) {
            match to {
                Ok(_) if self.hops >= MAX_REDIRECTS => self.finish(Err(SearchError::Redirects(format!(
                    "the site redirected the search more than {MAX_REDIRECTS} times"
                )))),
                Ok(url) => {
                    self.hops += 1;
                    self.url = url;
                    self.state = State::List;
                }
                Err(e) => self.finish(Err(e)),
            }
            return;
        }
        if !(200..=299).contains(&resp.status) {
            return self.finish(Err(SearchError::Status(resp.status)));
        }
        let topics = if self.home {
            Ok(self.t.home_topics(&String::from_utf8_lossy(&resp.body)))
        } else {
            self.t.api_topics(&resp.body)
        };
        match topics {
            Ok(topics) if topics.is_empty() => self.finish(Ok(Outcome::default())),
            Ok(topics) => {
                self.pages = topics.iter().map(|u| self.t.kept.get(u, "", self.clock.now).map(Ok)).collect();
                self.queue = topics
                    .iter()
                    .cloned()
                    .enumerate()
                    .filter(|(i, _)| self.pages[*i].is_none())
                    .map(|(i, u)| (i, u, 0))
                    .collect();
                self.topics = topics;
                self.state = State::Topics;
                if self.queue.is_empty() {
                    self.end();
                }
            }
            Err(e) => self.finish(Err(e)),
        }
    }

    fn feed_topic(&mut self, resp: Response) {
        let (i, url, hops) = self.sent.pop_front().expect("1TamilMV: a topic's answer nobody asked for");
        match redirect(&url, &resp) {
            Some(Ok(_)) if hops >= MAX_REDIRECTS => {
                self.pages[i] = Some(Err(SearchError::Row(format!(
                    "the topic {} redirected more than {MAX_REDIRECTS} times",
                    self.topics[i]
                ))))
            }
            Some(Ok(to)) => self.queue.push((i, to, hops + 1)),
            Some(Err(_)) | None if !(200..=299).contains(&resp.status) => {
                self.pages[i] =
                    Some(Err(SearchError::Row(format!("the topic {} answered {}", self.topics[i], resp.status))))
            }
            _ => {
                let read =
                    Arc::new(self.t.read_topic(&String::from_utf8_lossy(&resp.body), &self.topics[i], &self.clock));
                self.t.kept.put(self.topics[i].clone(), String::new(), self.clock.now, TOPIC_LIFE, Arc::clone(&read));
                self.pages[i] = Some(Ok(read));
            }
        }
        if self.sent.is_empty() && self.next >= self.queue.len() {
            self.end();
        }
    }

    /// The search's answer from every topic's: each kept release once (by its link), the term's
    /// words in its title, a category asked; newest first.
    fn end(&mut self) {
        let mut tally = Rows::default();
        let mut kept: Vec<Release> = Vec::new();
        for page in std::mem::take(&mut self.pages) {
            let read =
                match tally.count(page.unwrap_or_else(|| Err(SearchError::Row("a topic left unanswered".into())))) {
                    Ok(r) => r,
                    Err(e) => return self.finish(Err(e)),
                };
            for r in read.iter().flat_map(|list| list.iter()) {
                let title = folded(&r.title);
                if self.words.iter().all(|w| title.contains(w.as_str()))
                    && wanted(&r.categories, &self.query.categories)
                    && !kept.iter().any(|k| k.guid == r.guid)
                {
                    kept.push(r.clone());
                }
            }
        }
        // Stable: a topic's releases keep their order, topics of the same date the list's.
        kept.sort_by_key(|r| std::cmp::Reverse(r.published));
        if let Some(n) = self.query.limit.filter(|&l| l > 0) {
            kept.truncate(n as usize);
        }
        let mut releases = Releases::default();
        for r in &kept {
            releases.push(r);
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use dredgr_engine::date::{Timestamp, UTC};
    use dredgr_engine::search::SearchType;

    const BASE: &str = "https://www.1tamilmv.test/";

    fn tmv(strip: bool, filter: bool) -> TamilMv {
        TamilMv::new(BASE.into(), |k| match k {
            "stripPrefix" if !strip => "false",
            "filterSamples" if !filter => "false",
            _ => "",
        })
    }

    fn clock() -> Clock<'static> {
        Clock { now: Timestamp(1_800_000_000), zone: &UTC }
    }

    fn query(kind: SearchType, q: Option<&str>, season: Option<&str>, ep: Option<&str>) -> Query {
        Query {
            kind,
            q: q.map(str::to_string),
            season: season.map(str::to_string),
            ep: ep.map(str::to_string),
            ..Query::default()
        }
    }

    fn answer(status: u16, body: &str) -> Response {
        Response { status, headers: Vec::new(), body: body.as_bytes().to_vec() }
    }

    /// A topic page: its date, then `post` as the first post's content.
    fn topic_page(date: &str, post: &str) -> String {
        format!(
            "<html><body><nav class=\"ipsBreadcrumb\"><a href=\"{BASE}index.php?/forums/forum/11-tamil-new-movies/\">Tamil New Movies</a></nav><article><time datetime=\"{date}\">x</time><div class=\"cPost_contentWrap\"><div data-role=\"commentContent\">{post}</div></div></article></body></html>"
        )
    }

    fn attachment(id: u32, name: &str) -> String {
        format!(
            "<a class=\"ipsAttachLink\" data-fileext=\"torrent\" href=\"{BASE}applications/core/interface/file/attachment.php?id={id}\">{name}</a>"
        )
    }

    /// Run a search, answering each request with `answer`; the requests in the order they were
    /// handed out, each batch (a step and what goes along with it) as one list.
    fn run(
        t: &TamilMv,
        q: &Query,
        mut respond: impl FnMut(&str) -> Response,
    ) -> (Vec<Vec<String>>, Result<Outcome, SearchError>) {
        let mut batches = Vec::new();
        let mut r = t.search(q, clock());
        loop {
            match r.step() {
                Step::Request(req) => {
                    let more = r.alongside();
                    let all: Vec<Request> = std::iter::once(req).chain(more).collect();
                    batches.push(all.iter().map(|q| q.url.clone()).collect());
                    for q in &all {
                        r.feed(respond(&q.url));
                    }
                }
                Step::Done(d) => return (batches, d),
            }
        }
    }

    fn titles(o: &Outcome) -> Vec<String> {
        o.releases.iter().map(|r| r.title().to_string()).collect()
    }

    #[test]
    fn the_term_and_its_episode() {
        let t = tmv(true, true);
        let term = |q: Option<&str>, s: Option<&str>, e: Option<&str>| t.term(&query(SearchType::Tv, q, s, e));
        assert_eq!(term(Some("Vidaamuyarchi"), None, None), "Vidaamuyarchi");
        assert_eq!(term(Some("Suzhal: The Vortex"), Some("2"), None), "Suzhal The Vortex S02");
        assert_eq!(term(Some("Suzhal"), Some("2"), Some("3")), "Suzhal S02E03");
        assert_eq!(term(Some("Suzhal"), Some("2"), Some("3A")), "Suzhal S02E3A");
        assert_eq!(term(Some("Bigg Boss"), Some("2024"), Some("03/05")), "Bigg Boss 2024.03.05");
        assert_eq!(
            term(Some("Bigg Boss"), Some("2024"), Some("02/30")),
            "Bigg Boss S2024E02/30",
            "February has no 30th"
        );
        assert_eq!(term(None, Some("1"), Some("2")), "S01E02");
        assert_eq!(query_words("Ponniyin Selvan and the S01E02 - a 2"), ["ponniyin", "selvan", "s01e02"]);
    }

    #[test]
    fn asks_the_search_api_and_its_topics_five_at_a_time() {
        let t = tmv(true, true);
        let results: Vec<String> = (0..7)
            .map(|n| {
                format!(r#"{{"tid": {}, "title": "Movie {n} (2025) Tamil", "starter_role": "Uploader"}}"#, 5000 + n)
            })
            .collect();
        let api = format!(
            r#"{{"results": [{}, {{"tid": 4999, "title": "No starter", "starter_role": null}}, {{"tid": 0, "title": "No id", "starter_role": "x"}},
               {{"tid": 4998, "title": "Movie (2025) Official Trailer", "starter_role": "x"}}, {{"tid": 999, "title": "Rules", "starter_role": "x"}},
               {{"tid": 5000, "title": "Movie 0 (2025) Tamil", "starter_role": "x"}}]}}"#,
            results.join(",")
        );
        let q = query(SearchType::Search, Some("Movie: 2025"), None, None);
        let (batches, out) = run(&t, &q, |url| {
            if url.contains("search.php") {
                return answer(200, &api);
            }
            let n = url.split("topic/50").nth(1).and_then(|r| r.get(..2)).unwrap_or("x").to_string();
            answer(
                200,
                &topic_page(
                    "2025-01-10T10:00:00Z",
                    &attachment(
                        100 + n.parse::<u32>().unwrap_or(0),
                        &format!("www.1TamilMV.test - Movie {n} (2025) Tamil 1080p - 2.5GB.mkv.torrent"),
                    ),
                ),
            )
        });
        assert_eq!(batches[0], [format!("{BASE}search/api/search.php?q=Movie%202025&page=1&per_page=100&sort=newest")]);
        assert_eq!(batches[1].len(), IN_FLIGHT);
        assert_eq!(batches[1][0], format!("{BASE}index.php?/forums/topic/5000-movie-0-2025-tamil/"));
        assert_eq!(batches[2].len(), 2);
        assert_eq!(batches.len(), 3);
        let out = out.unwrap();
        assert_eq!(out.releases.len(), 7);
        let r = out.releases.first().unwrap().to_owned();
        assert_eq!(r.title, "Movie 00 (2025) Tamil 1080p - 2.5GB.mkv");
        assert_eq!(r.size, Some(2_684_354_560));
        assert_eq!(r.categories, [2000, 2010, 2040]);
        assert_eq!(r.details.as_deref(), Some(&*format!("{BASE}index.php?/forums/topic/5000-movie-0-2025-tamil/")));
        assert_eq!(r.published, Timestamp(1_736_503_200));
        assert_eq!(r.seeders, None);
    }

    #[test]
    fn reads_a_topics_attachments() {
        let post = format!(
            "<p><strong>Kanguva (2024) Tamil TRUE WEB-DL - 4K SDR - HEVC - (DD+5.1 - 640Kbps &amp; AAC) - 14GB - ESub</strong><br>\
             {}<br><a href=\"magnet:?xt=urn:btih:ABCDEF0123456789ABCDEF0123456789ABCDEF01&amp;dn=k\">MAGNET</a></p>\
             <p>{}<br><a href=\"magnet:?xt=urn:btih:1111111111111111111111111111111111111111\">MAGNET</a></p>\
             <p>{}</p><p>{}</p><p>{}</p>",
            attachment(1, "Kanguva.2024.mkv.torrent"),
            attachment(2, "www.1TamilMV.test - Kanguva (2024) Tamil HQ HDRip - 720p - x264 - 1.4GB - ESub.mkv.torrent"),
            attachment(3, "www.1TamilMV.test - Kanguva (2024) Official Trailer 1080p.mkv.torrent"),
            attachment(4, "Kanguva (2024) Tamil OST - FLAC - 450MB.torrent"),
            attachment(5, "Kanguva S01 EP (01-08) Tamil 480p 700MB.torrent"),
        );
        let page = topic_page("2024-11-14T05:30:00Z", &post);
        let t = tmv(true, true);
        let rs = t.read_topic(&page, "d", &clock());
        let names: Vec<&str> = rs.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(
            names,
            [
                "Kanguva (2024) Tamil TRUE WEB-DL - 4K SDR - HEVC - (DD+5.1 - 640Kbps & AAC) - 14GB - ESub.mkv",
                "Kanguva (2024) Tamil HQ HDRip - 720p - x264 - 1.4GB - ESub.mkv",
                "Kanguva (2024) Tamil OST - FLAC - 450MB",
                "Kanguva S01 EP (01-08) Tamil 480p 700MB"
            ]
        );
        assert_eq!(rs[0].size, Some(14 * (1 << 30)), "the heading's size, as the name states none; binary units");
        assert_eq!(rs[0].categories, [2000, 2010, 2045]);
        assert_eq!(rs[0].infohash.as_deref(), Some("abcdef0123456789abcdef0123456789abcdef01"));
        assert_eq!(rs[1].infohash.as_deref(), Some("1111111111111111111111111111111111111111"));
        assert_eq!(rs[1].categories, [2000, 2010, 2040]);
        assert_eq!(rs[2].magnet, None, "past the magnets: none (Jackett gives the first)");
        assert_eq!(rs[2].categories, [3000, 3040]);
        assert_eq!(rs[3].categories, [5000, 5020, 5030]);
        assert_eq!(rs[3].size, Some(700 << 20));
        assert_eq!(
            rs[1].download.as_deref(),
            Some(&*format!("{BASE}applications/core/interface/file/attachment.php?id=2"))
        );
        let off = tmv(false, false).read_topic(&page, "d", &clock());
        assert_eq!(off.len(), 5, "settings off: the trailer is kept");
        assert!(off[1].title.starts_with("www.1TamilMV.test - Kanguva"), "settings off: the prefix stays");
        let songs = page.replace("11-tamil-new-movies", "16-video-songs");
        assert!(t.read_topic(&songs, "d", &clock()).is_empty(), "a topic of a songs forum holds no releases");
    }

    #[test]
    fn the_home_pages_topics_top_releases_first() {
        let t = tmv(true, true);
        let link = |id: u32| {
            format!(
                "<a href=\"/index.php?/forums/topic/{id}-x/#comments\">x</a><a href=\"/index.php?/forums/topic/{id}-x/&amp;do=findComment&amp;comment=9\">y</a>"
            )
        };
        let page = format!(
            "<div class=\"banger-container\"><div class=\"banger-header\">Recently Added</div>{}{}</div>\
             <div class=\"banger-container\"><div class=\"banger-header\">Top Releases This Week</div>{}{}<a href=\"/index.php?/forums/topic/900-rules/\">r</a>\
             <a href=\"/index.php?/forums/topic/7000-watch-kanguva-online/\">w</a></div>",
            link(2001),
            link(2002),
            link(3001),
            link(2001)
        );
        assert_eq!(
            t.home_topics(&page),
            [
                format!("{BASE}index.php?/forums/topic/3001-x/"),
                format!("{BASE}index.php?/forums/topic/2001-x/"),
                format!("{BASE}index.php?/forums/topic/2002-x/")
            ]
        );
        let many: String = (0..30).map(|n| link(4000 + n)).collect();
        assert_eq!(t.home_topics(&format!("<div class=\"ipsDataList\">{many}</div>")).len(), MAX_TOPICS);
    }

    #[test]
    fn keeps_the_term_newest_first_and_leaves_failing_topics_out() {
        let t = tmv(true, true);
        let home = "<div class=\"banger-container\"><div class=\"banger-header\">RECENTLY ADDED</div>\
                    <a href=\"/index.php?/forums/topic/2001-a/\">a</a><a href=\"/index.php?/forums/topic/2002-b/\">b</a><a href=\"/index.php?/forums/topic/2003-c/\">c</a></div>";
        let respond = |url: &str| match url {
            u if u == BASE => answer(200, home),
            u if u.contains("2001") => {
                answer(200, &topic_page("2025-01-01T00:00:00Z", &attachment(1, "Older 1080p 1GB.torrent")))
            }
            u if u.contains("2002") => answer(302, ""),
            u if u.ends_with("2003-c/") => Response {
                status: 301,
                headers: vec![("location".into(), "/index.php?/forums/topic/2003-c-moved/".into())],
                body: Vec::new(),
            },
            _ => answer(200, &topic_page("2025-02-01T00:00:00Z", &attachment(3, "Newer 1080p 1GB.torrent"))),
        };
        let (batches, out) = run(&t, &query(SearchType::Search, None, None, None), respond);
        assert_eq!(batches.len(), 3, "the home page, its three topics, the one redirected");
        let out = out.unwrap();
        assert_eq!(titles(&out), ["Newer 1080p 1GB", "Older 1080p 1GB"]);
        assert!(out.unread.is_some());
        let (_, out) = run(&tmv(true, true), &query(SearchType::Search, None, None, None), |url| {
            if url == BASE { answer(200, home) } else { answer(500, "") }
        });
        assert!(matches!(out, Err(SearchError::Row(_))), "every topic failing (an indexer that kept no topic yet)");
        let (_, out) = run(&t, &query(SearchType::Search, None, None, None), |_| answer(503, ""));
        assert_eq!(out.unwrap_err(), SearchError::Status(503), "the home page failing");
        let (_, out) = run(&t, &query(SearchType::Search, Some("x y"), None, None), |_| answer(200, "<html>"));
        assert!(matches!(out, Err(SearchError::Response(_))));
    }

    #[test]
    fn keeps_topics_between_searches() {
        let t = tmv(true, true);
        let home = |slug: &str| {
            format!(
                "<div class=\"banger-container\"><div class=\"banger-header\">RECENTLY ADDED</div><a href=\"/index.php?/forums/topic/2001-a/\">a</a><a href=\"/index.php?/forums/topic/2002-{slug}/\">b</a><a href=\"/index.php?/forums/topic/2003-c/\">c</a></div>"
            )
        };
        let at = |now: i64, home: &str| {
            let mut asked = Vec::new();
            let q = query(SearchType::Search, None, None, None);
            let mut r = t.search(&q, Clock { now: Timestamp(now), zone: &UTC });
            loop {
                match r.step() {
                    Step::Request(req) => {
                        for req in std::iter::once(req).chain(r.alongside()) {
                            let path = req.url.trim_start_matches(BASE).to_string();
                            r.feed(match path.as_str() {
                                "" => answer(200, home),
                                p if p.contains("2003") => answer(500, ""),
                                p => answer(
                                    200,
                                    &topic_page(
                                        "2025-01-01T00:00:00Z",
                                        &attachment(
                                            if p.contains("2001") { 1 } else { 2 },
                                            &format!("{p} 1080p 1GB.torrent"),
                                        ),
                                    ),
                                ),
                            });
                            asked.push(path);
                        }
                    }
                    Step::Done(d) => return (asked, d.unwrap().releases.len()),
                }
            }
        };
        let topic = |n: &str| format!("index.php?/forums/topic/{n}/");
        let start = 1_764_547_200;
        let (asked, found) = at(start, &home("b"));
        assert_eq!((asked, found), (vec![String::new(), topic("2001-a"), topic("2002-b"), topic("2003-c")], 2));
        let (asked, found) = at(start + 900, &home("b"));
        assert_eq!(
            (asked, found),
            (vec![String::new(), topic("2003-c")], 2),
            "fifteen minutes on, only the topic that failed is asked again"
        );
        let (asked, _) = at(start + 1000, &home("b-4k"));
        assert_eq!(
            asked,
            [String::new(), topic("2002-b-4k"), topic("2003-c")],
            "a topic whose title (and so its address) changed is read at once"
        );
        let (asked, _) = at(start + 3600, &home("b-4k"));
        assert_eq!(
            asked,
            [String::new(), topic("2001-a"), topic("2003-c")],
            "an hour on, every topic read at the start; the one read since is still kept"
        );
    }

    #[test]
    fn a_term_keeps_titles_holding_its_words() {
        let t = tmv(true, true);
        let api = r#"{"results": [{"tid": 3001, "title": "Suzhal", "starter_role": "x"}]}"#;
        let post = format!(
            "{}{}{}",
            attachment(1, "Suzhal The Vortex S02E03 Tamil 1080p 1GB.torrent"),
            attachment(2, "Suzhal The Vortex S02E04 Tamil 1080p 1GB.torrent"),
            attachment(3, "Suzhal Movie 1080p 1GB.torrent")
        );
        let respond = |url: &str| {
            if url.contains("search.php") {
                answer(200, api)
            } else {
                answer(200, &topic_page("2025-01-01T00:00:00Z", &post))
            }
        };
        let (_, out) = run(&t, &query(SearchType::Tv, Some("Suzhal"), Some("2"), Some("3")), respond);
        assert_eq!(titles(&out.unwrap()), ["Suzhal The Vortex S02E03 Tamil 1080p 1GB"]);
        assert_eq!(categories("Suzhal The Vortex S02E03 Tamil 1080p"), [5000, 5020, 5040]);
        assert_eq!(categories("Suzhal S02 E03 4K"), [5000, 5020, 5045]);
        let (_, out) = run(
            &t,
            &Query { categories: vec![2000], ..query(SearchType::Search, Some("Suzhal"), None, None) },
            respond,
        );
        assert_eq!(titles(&out.unwrap()), ["Suzhal Movie 1080p 1GB"]);
    }

    #[test]
    fn slugs_as_invision_writes_them() {
        assert_eq!(
            slug("Kanguva (2024) Tamil - [1080p &amp; 720p] - DD+5.1 - 1.4GB"),
            "kanguva-2024-tamil-1080p-720p-dd51-14gb"
        );
        assert_eq!(slug("!!!"), "t");
        assert_eq!(clean_title("  www.1TamilMV.boo -  Name   1080p.mkv.TORRENT ", true), "Name 1080p.mkv");
        assert_eq!(size_of("a 1.5 GB"), 1_610_612_736);
        assert_eq!(size_of("x264.5GB"), 0);
        assert_eq!(size_of("5GBs"), 0);
        assert_eq!(size_of("1.9KB"), 1945);
    }
}
