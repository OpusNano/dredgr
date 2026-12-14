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

use crate::shared::{count_with, net_trim};

use dredgr_engine::date::Clock;
use dredgr_engine::definition::Privacy;
use dredgr_engine::html::{DOCUMENT, Document, NodeId};
use dredgr_engine::login::Session;
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::regex::{Regex, Replacement};
use dredgr_engine::release::Release;
use dredgr_engine::search::{Grabbed, Method, Query, Request, SearchError, SearchType};

use crate::forumlogin::{self, Forum, ForumLogin, ListRedirects, MAX_REDIRECTS, Reading, redirect};
use crate::{Rows, Setting, Spec, Tracker, TrackerRun, grabbed, push_pair};

const SETTINGS: &[Setting] = &[
    Setting::USERNAME,
    Setting::PASSWORD,
    Setting::checkbox("russianLetters", "Strip Russian letters", "Removes russian letters"),
    Setting::checkbox("useMagnetLinks", "Use Magnet Links", "When enabled this option will disable torrent links"),
    Setting::checkbox(
        "addRussianToTitle",
        "Add RUS to titles",
        "Add RUS to end of all titles to improve language detection by Sonarr and Radarr. Will cause English-only results to be misidentified.",
    ),
    Setting::checkbox("moveFirstTagsToEndOfReleaseTitle", "Move first tags to end of release title", ""),
    Setting::checkbox("moveAllTagsToEndOfReleaseTitle", "Move all tags to end of release title", ""),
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
    ..Spec::DEFAULT
};

const PAGE: u32 = 100;

/// The forums one search request names at most (the site's limit, Prowlarr's chunks).
const FORUMS_PER_REQUEST: usize = 200;

const FORUM: Forum = Forum {
    encoding: "windows-1251",
    guest: None,
    login: "forum/login.php",
    login_referer: true,
    logged_in: |_, _, page| page.contains("id=\"logged-in-username\""),
    login_2xx: false,
    redirect_300: false,
    list_redirects: ListRedirects::Read,
    relogin_failing: false,
    asks_5xx: 1,
    list_cookies: false,
    newest_first: true,
};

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
        let caps = Caps {
            limits: Some((PAGE, PAGE)),
            search: Mode { params: vec!["q"] },
            tv: Mode { params: vec!["q", "season", "ep"] },
            movie: Mode { params: vec!["q"] },
            music: Mode { params: vec!["q"] },
            book: Mode { params: vec!["q"] },
            map: crate::category_map(categories::CATEGORIES),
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
}

impl Tracker for RuTracker {
    caps_and_base!();
    fn search<'a>(&'a self, session: &'a mut Session, query: &'a Query, clock: Clock<'a>) -> TrackerRun<'a> {
        forumlogin::search(self, &FORUM, session, query, clock)
    }
    fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> Option<TrackerRun<'a>> {
        if link.contains("viewtopic.php?t=") {
            Some(self.topic(session, link.to_string()))
        } else {
            Some(forumlogin::grab(session, link).run(session))
        }
    }
}

impl ForumLogin for RuTracker {
    /// The search, one request per 200 forums (one without forums when no category was
    /// asked); none when the site is not asked (a parameter the caps lack, categories the site
    /// has none of).
    fn search_requests(&self, q: &Query) -> Vec<Request> {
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
            return vec![forumlogin::html_get(url(None))];
        }
        let forums = self.caps.map.tracker_categories(&q.categories);
        forums.chunks(FORUMS_PER_REQUEST).map(|c| forumlogin::html_get(url(Some(c)))).collect()
    }
    fn login_fields(&self, _: &str) -> Vec<(&'static str, String)> {
        [
            ("login_username", self.username.as_str()),
            ("login_password", self.password.as_str()),
            ("login", "Login"),
            ("redirect", "index.php"),
        ]
        .map(|(k, v)| (k, v.to_string()))
        .into()
    }
    fn rejected(&self, page: &str) -> String {
        let doc = Document::parse(page);
        let message = selectors().error.select_first(&doc, DOCUMENT).map(|n| net_trim(&doc.text(n)).to_string());
        message.unwrap_or_else(|| "RuTracker Auth Failed".into())
    }
    fn read(&self, r: Reading<'_, '_>) -> Result<(), SearchError> {
        read(self, r.page, r.tally, r.out)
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

selectors!("RuTracker's";
    rows: "table#tor-tbl > tbody > tr",
    dl: "td.tor-size > a.tr-dl",
    title: "td.t-title-col > div.t-title > a.tLink",
    forum: "td.f-name-col > div.f-name > a",
    size: "td.tor-size",
    seeders: "td:nth-child(7)",
    bold: "b",
    leechers: "td:nth-child(8)",
    grabs: "td:nth-child(9)",
    date: "td:nth-child(10)",
    error: "h4.warnColor1.tCenter.mrg_16, div.msg-main",
    magnet: "table.attach a.magnet-link[href^=\"magnet:?\"]",
);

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
            if text.trim().is_empty() { 0 } else { count_with(&text, "seeders")? }
        }
        _ => 0,
    };
    let leechers = sel.leechers.select_first(doc, row).ok_or_else(|| bad("a row without its leechers"))?;
    let leechers = count_with(&doc.text(leechers), "leechers")?;
    let grabs = sel.grabs.select_first(doc, row).ok_or_else(|| bad("a row without its grabs"))?;
    let grabs = count_with(&doc.text(grabs), "grabs")?;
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

impl RuTracker {
    /// A magnet grab: the topic's page at `url` with the session's cookies, redirects followed,
    /// and its magnet link.
    fn topic<'a>(&'a self, session: &'a mut Session, mut url: String) -> TrackerRun<'a> {
        TrackerRun::code(move |asker| async move {
            let mut headers: Vec<_> = session.header().map(|c| ("Cookie".to_string(), c)).into_iter().collect();
            headers.push(("Accept".to_string(), "text/html".to_string()));
            let mut hops = 0;
            let resp = loop {
                let get = Request { method: Method::Get, url: url.clone(), headers: headers.clone(), body: None };
                let resp = asker.ask(get).await;
                match redirect(&url, &resp, false) {
                    Some(to) if hops < MAX_REDIRECTS => (url, hops) = (to, hops + 1),
                    _ => break resp,
                }
            };
            // None of the topic page's failures backs the indexer off (observed `magnet-404`,
            // `magnet-500`, `magnet-none`).
            if !(200..=299).contains(&resp.status) {
                return Err(SearchError::NoLink(format!("the topic's page answered HTTP {}", resp.status)));
            }
            let doc = Document::parse(&forumlogin::text(&FORUM, &resp));
            match selectors().magnet.select_first(&doc, DOCUMENT).and_then(|n| doc.attr(n, "href")) {
                Some(m) => Ok(grabbed(Grabbed::Magnet(m.to_string()))),
                None => Err(SearchError::NoLink(format!("Failed to fetch magnet link from {url}"))),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dredgr_engine::categories::custom_id;

    /// The forums the site changed after Prowlarr 2.7.0.5723 (EXPLAINED
    /// `rutracker-categories-2026-11`), which the replay leaves out of both sides.
    #[test]
    fn forums_are_the_sites_current_ones() {
        let t = RuTracker::new("https://rutracker.org/".into(), |_| "");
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
        let mut ids: Vec<&str> = categories::CATEGORIES.iter().map(|c| c.0).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 1325, "1,325 forums, none twice");
        assert!(
            categories::CATEGORIES.iter().all(|c| c.2.starts_with("|- ") || !c.2.contains('|')),
            "a name with a stray prefix"
        );
    }
}
