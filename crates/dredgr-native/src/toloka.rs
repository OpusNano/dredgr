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
//! - Search: `GET <base>tracker.php?o=1&s=2&nm=<term>[&sds=1][&f[]=<id>...]`, redirects
//!   followed: the term sanitized, a TV season ` Сезон <n>` after it, each `-` a space; the
//!   forums of the categories asked. An answer without `logout=true` logs in and is asked again.
//! - Answer (UTF-8): `table.forumline > tbody > tr[class*=prow]` read by column, a row without
//!   its file link skipped; the forum (`f=`) its category, the title through Prowlarr's Toloka
//!   title parser ([`parse_title`]), size, seeders, leechers, grabs, the date's text; a gold,
//!   authors', silver or bronze image the download factor; in the page's order.
//!   The cookies the answer sets join the session.
//! - Grab: the list's `download.php?id=<n>` with the session.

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
use dredgr_engine::search::{Query, Request, SearchError, SearchType};

use crate::forumlogin::{self, Forum, ForumLogin, ListRedirects, Reading};
use crate::rutracker::{apply, move_first_tags, query_argument};
use crate::{Rows, Setting, Spec, Tracker, TrackerRun, push_pair, term};

const SETTINGS: &[Setting] = &[
    Setting::USERNAME,
    Setting::PASSWORD,
    Setting::checkbox("freeleechOnly", "Freeleech Only", "Search Freeleech torrents only"),
    Setting::checkbox_on("stripCyrillicLetters", "Strip Cyrillic Letters", ""),
];

pub const SPEC: Spec = Spec {
    id: "toloka",
    name: "Toloka.to",
    implementation: "Toloka",
    description: "Toloka.to is a Semi-Private Ukrainian torrent site with a thriving file-sharing community",
    language: "uk-UA",
    links: &["https://toloka.to/"],
    privacy: Privacy::SemiPrivate,
    settings: SETTINGS,
    compared_with: "3.2.1.5871",
    declared: &[
        "native-login-first",
        "native-5xx-asked-again",
        "native-force-save",
        "native-add-empty",
        "rows-left-out",
        "toloka-failing-list-no-login",
        "toloka-fuzzy-dates",
    ],
    ..Spec::DEFAULT
};

const PAGE: u32 = 100;

const FORUM: Forum = Forum {
    encoding: "utf-8",
    guest: None,
    login: "login.php",
    login_referer: true,
    logged_in: |_, _, page| page.contains("logout=true"),
    login_2xx: false,
    redirect_300: false,
    list_redirects: ListRedirects::FollowOrFail,
    relogin_failing: false,
    asks_5xx: 1,
    // An expired session is started again from the `autologin` cookie by the search itself,
    // whose answer sets the new `toloka_sid` and `toloka_data`; downloads need them (Prowlarr's
    // commit ce202bf3d6).
    list_cookies: true,
    newest_first: false,
};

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
        Toloka {
            base,
            username: get("username").to_string(),
            password: get("password").to_string(),
            freeleech: get("freeleechOnly") == "true",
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
}

impl Tracker for Toloka {
    caps_and_base!();
    fn search<'a>(&'a self, session: &'a mut Session, query: &'a Query, clock: Clock<'a>) -> TrackerRun<'a> {
        forumlogin::search(self, &FORUM, session, query, clock)
    }
    fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> Option<TrackerRun<'a>> {
        Some(forumlogin::grab(session, link).run(session))
    }
}

impl ForumLogin for Toloka {
    /// The search (one); none when the site is not asked (a parameter the caps lack,
    /// categories the site has none of).
    fn search_requests(&self, q: &Query) -> Vec<Request> {
        if self.caps.answers_empty(q) {
            return Vec::new();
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
        vec![forumlogin::html_get(url)]
    }
    fn login_fields(&self, _: &str) -> Vec<(&'static str, String)> {
        [
            ("username", self.username.as_str()),
            ("password", self.password.as_str()),
            ("autologin", "on"),
            ("ssl", "on"),
            ("redirect", ""),
            ("login", "Вхід"),
        ]
        .map(|(k, v)| (k, v.to_string()))
        .into()
    }
    fn rejected(&self, page: &str) -> String {
        login_message(page)
    }
    fn read(&self, r: Reading<'_, '_>) -> Result<(), SearchError> {
        read(self, r.page, r.clock, r.tally, r.out);
        Ok(())
    }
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

selectors!("Toloka's";
    rows: "table.forumline > tbody > tr[class*=prow]",
    dl: "td:nth-child(6) > a",
    title: "td:nth-child(3) > a",
    forum: "td:nth-child(2) > a",
    size: "td:nth-child(7)",
    seeders: "td:nth-child(10) > b",
    leechers: "td:nth-child(11) > b",
    grabs: "td:nth-child(9)",
    date: "td:nth-child(13)",
    gold: "img[src=\"images/gold.gif\"], img[src=\"images/authors.gif\"]",
    silver: "img[src=\"images/silver.gif\"]",
    bronze: "img[src=\"images/bronze.gif\"]",
    error: "table.forumline table span.gen",
);

fn read(t: &Toloka, text: &str, clock: &Clock<'_>, tally: &mut Rows, out: &mut Vec<(Release, u64)>) {
    let sel = selectors();
    let doc = Document::parse(text);
    for row in sel.rows.select_all(&doc, DOCUMENT) {
        let Some(dl) = sel.dl.select_first(&doc, row).and_then(|a| doc.attr(a, "href")) else { continue };
        let Ok(Some(made)) = tally.count(row_release(t, &doc, row, dl, clock)) else { continue };
        // A title the parser leaves empty is not given (Prowlarr's "No title provided").
        if made.0.title.trim().is_empty() {
            continue;
        }
        out.push(made);
    }
}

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
    let seeders = count_with(&seeders, "seeders")?;
    let leechers = sel
        .leechers
        .select_first(doc, row)
        .map(|b| doc.text(b))
        .ok_or_else(|| bad("a row whose leechers are not in a b"))?;
    let leechers = count_with(net_trim(&leechers), "leechers")?;
    let size = sel.size.select_first(doc, row).map(|n| doc.text(n)).ok_or_else(|| bad("a row without its size"))?;
    let size = dredgr_engine::release::parse_size(net_trim(&size))
        .map_err(|e| SearchError::Row(format!("the size {size:?}: {e}")))?;
    let grabs = sel.grabs.select_first(doc, row).map(|n| doc.text(n)).ok_or_else(|| bad("a row without its grabs"))?;
    let grabs = count_with(&grabs, "grabs")?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use dredgr_engine::date::{Timestamp, UTC};
    use dredgr_engine::search::{Response, Run, Step};

    fn page(status: u16, set_cookies: &[&str], body: &str) -> Response {
        let mut headers = vec![("content-type".to_string(), "text/html; charset=utf-8".to_string())];
        headers.extend(set_cookies.iter().map(|c| ("Set-Cookie".to_string(), (*c).to_string())));
        Response { status, headers, body: body.as_bytes().to_vec() }
    }

    fn request(step: Step) -> Request {
        match step {
            Step::Request(r) => r,
            Step::Done(d) => panic!("done early: {:?}", d.map(|o| o.releases.len())),
        }
    }

    #[test]
    fn the_session_a_search_answer_starts_is_kept() {
        let t = Toloka::new("https://toloka.test/".into(), |_| "");
        let query = Query { q: Some("anora".into()), ..Query::default() };
        let mut session = Session::new();
        session.absorb(&[
            ("Set-Cookie".into(), "toloka_sid=old; path=/".into()),
            ("Set-Cookie".into(), "toloka_data=autologin-1; path=/".into()),
        ]);
        let mut run = t.search(&mut session, &query, Clock { now: Timestamp(1_800_000_000), zone: &UTC });
        let list = request(run.step());
        assert!(list.url.contains("tracker.php"), "searched with the stored session: {}", list.url);
        run.feed(page(
            200,
            &["toloka_sid=new; path=/", "toloka_data=autologin-2; path=/"],
            r#"<html><body><a href="login.php?logout=true&amp;sid=new">Вихід</a></body></html>"#,
        ));
        assert!(matches!(run.step(), Step::Done(Ok(_))));
        drop(run);
        assert_eq!(session.header().as_deref(), Some("toloka_sid=new; toloka_data=autologin-2"));
    }
}
