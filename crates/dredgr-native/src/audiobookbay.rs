//! AudioBook Bay (audiobookbay.lu and its mirrors), a public English audiobook site: WordPress
//! pages, no login, no API. Prowlarr removed its indexer in 2024 after the site turned away its
//! user agent; Jackett 0.25.103's `AudioBookBay.cs` (read as data, the custom-code rule) is the
//! reference it is checked against in the mock: golden `jackett-0.25.103/native/audiobookbay.json`
//! (`cargo xt compare jackett audiobookbay`), replayed by `compare_jackett::replay`. The pages'
//! shape is the one Jackett's selectors read; nothing here was read from the site itself.
//!
//! - Search: `GET <base>[?s=<term>&tt=1]`, the term's every run of characters other than letters,
//!   digits and `_` one space, lower-cased, form-escaped (EXPLAINED `audiobookbay-term`: Jackett
//!   first drops punctuation such as `:` without a space); then `page/2/` with the same query
//!   when the first page is full (9 posts, as Jackett asks it). No term: the newest posts, the
//!   same two pages. Book search by `q` only.
//! - Posts: each `div.post` with a `div.postTitle`; a post the site hides as `div.post.re-ab`
//!   holds the post's HTML in base64, read as if it stood there. The title is the post title's
//!   text, then `[<format>]` and `[<bitrate>]` from the post's `Format: <f> / Bitrate: <b>File
//!   Size: <n> <unit>s` line when known (not `?`); white space runs one space, control characters
//!   out, every other character kept (EXPLAINED `audiobookbay-title-characters`: Jackett drops
//!   all past U+00FF). `Posted: d MMM yyyy` at midnight UTC, else the search's time; the size
//!   from `File Size:` at the post's end; genres from the post info's `Category:` line; the
//!   poster the post's first image. One category, Audio/Audiobook. Free: nothing counts down.
//! - Seeders and peers: the list does not show them, so none are written (EXPLAINED
//!   `audiobookbay-peers`: Jackett writes 1 and 1).
//! - Links: details, guid and the download link are the post's page. The info hash is only on
//!   that page, so it is read at the grab, not per search result: the grab asks the page, reads
//!   the `Info Hash:` cell and the `div.postTitle h1` title and answers a magnet of them with the
//!   public trackers (as Jackett's).
//! - Failures: a page answered other than 2xx fails the search, redirects followed on the site
//!   (EXPLAINED `audiobookbay-failing-page`: Jackett answers it empty);
//!   a post that cannot be read is left out (`rows-left-out`). A grab whose page is gone (404,
//!   410) or holds no info hash fails without backing the indexer off.

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping};
use dredgr_engine::css::Selector;
use dredgr_engine::date::{Clock, DateFormat, UTC};
use dredgr_engine::definition::Privacy;
use dredgr_engine::html::{DOCUMENT, Document, NodeId};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::regex::Regex;
use dredgr_engine::release::{Release, Releases, is_info_hash, parse_size, resolve_url};
use dredgr_engine::search::{Grabbed, Method, Outcome, Query, Request, Response, SearchError, Step, magnet_link};

use crate::{Rows, Spec};

pub const SPEC: Spec = Spec {
    id: "audiobookbay",
    name: "AudioBook Bay",
    implementation: "AudioBookBay",
    description: "AudioBook Bay (ABB) is a Public Torrent Tracker for AUDIOBOOKS",
    language: "en-US",
    links: &[
        "https://audiobookbay.lu/",
        "http://audiobookbay.is/",
        "http://audiobookbay.se/",
        "http://audiobookbay.fi/",
        "http://audiobookbay.ws/",
        "http://theaudiobookbay.se/",
    ],
    legacy: &[
        "https://audiobookbay.la/",
        "http://audiobookbay.net/",
        "http://audiobookbay.nl/",
        "https://audiobookbay.nl/",
        "http://audiobookbayabb.com/",
        "https://audiobookbay.fi/",
        "https://audiobookbay.li/",
        "https://audiobookbay.se/",
        "https://theaudiobookbay.se/",
        "https://audiobookbay.is/",
    ],
    privacy: Privacy::Public,
    settings: &[],
    compared_with: "0.25.103",
    declared: &[
        "native-add-empty",
        "rows-left-out",
        "audiobookbay-term",
        "audiobookbay-failing-page",
        "audiobookbay-title-characters",
        "audiobookbay-peers",
    ],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Least time between two requests to the site: Jackett's (6.1 s), the only evidence of what
/// the site tolerates; it turns away clients it takes for robots.
pub const SPACING: Duration = Duration::from_millis(6100);

/// The one category: Audio/Audiobook.
const AUDIOBOOK: u32 = 3030;

/// Redirects followed on the site for one page.
const MAX_REDIRECTS: u32 = 4;

/// What the caps offer.
const PAGE: u32 = 100;

/// The posts a full page shows: a first page with fewer is the last (Jackett's `PageSize`).
const PER_PAGE: usize = 9;

#[derive(Debug)]
pub struct AudioBookBay {
    pub(crate) base: String,
    pub(crate) caps: Caps,
}

impl AudioBookBay {
    pub(crate) fn new(base: String) -> AudioBookBay {
        let mappings = vec![Mapping {
            tracker: "1".into(),
            standard: AUDIOBOOK,
            custom: None,
            desc: Some("Audio/Audiobook".into()),
            default: false,
        }];
        let caps = Caps {
            limits: Some((PAGE, PAGE)),
            search: Mode { params: vec!["q"] },
            book: Mode { params: vec!["q"] },
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        AudioBookBay { base, caps }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        Vec::new()
    }

    /// The address of the search's page 1 or 2; none when the site is not asked (a mode,
    /// parameter or category the caps lack).
    pub fn search_url(&self, q: &Query, page: u32) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        let mut url = self.base.clone();
        if page > 1 {
            url.push_str(&format!("page/{page}/"));
        }
        let term = site_term(q.q.as_deref().unwrap_or(""));
        if !term.is_empty() {
            url.push_str("?s=");
            form_escape(&term, &mut url);
            url.push_str("&tt=1");
        }
        Some(url)
    }

    pub(crate) fn search<'a>(&'a self, query: &'a Query, clock: Clock<'a>) -> SearchRun<'a> {
        let (state, url) = match self.search_url(query, 1) {
            Some(url) => (State::Ask, url),
            None => (State::Done, String::new()),
        };
        SearchRun {
            t: self,
            query,
            state,
            url,
            page: 1,
            hops: 0,
            releases: Releases::default(),
            tally: Rows::default(),
            result: None,
            clock,
        }
    }

    pub(crate) fn grab(&self, link: &str) -> GrabRun {
        GrabRun { url: link.to_string(), hops: 0, waiting: false, result: None }
    }

    /// A post's link as the site writes it (`/abss/<slug>/`), under the site's address.
    fn link(&self, href: &str) -> String {
        if href.contains("://") { href.to_string() } else { format!("{}{}", self.base, href.trim_start_matches('/')) }
    }

    /// The post at `post` in `doc`; none when it is no post (no `div.postTitle`).
    fn post(&self, doc: &Document, post: NodeId, clock: &Clock<'_>) -> Option<Result<Release, SearchError>> {
        let sel = selectors();
        let title_box = sel.title.select_first(doc, post)?;
        Some(self.read_post(doc, post, title_box, clock))
    }

    fn read_post(
        &self,
        doc: &Document,
        post: NodeId,
        title_box: NodeId,
        clock: &Clock<'_>,
    ) -> Result<Release, SearchError> {
        let sel = selectors();
        let row = |why: String| SearchError::Row(why);
        let href =
            sel.link.select_first(doc, post).and_then(|a| doc.attr(a, "href")).map(str::trim).filter(|h| !h.is_empty());
        let mut title = doc.text(title_box).trim().to_string();
        let Some(href) = href else { return Err(row(format!("the post {title:?} has no link"))) };
        let details = self.link(href);
        let info = sel.content.select_first(doc, post).map(|c| doc.text(c)).unwrap_or_default();
        let info = info.trim();
        let p = patterns();
        for re in [&p.format, &p.bitrate] {
            if let Some(v) = group(re, info).filter(|v| *v != "?") {
                title.push_str(&format!(" [{v}]"));
            }
        }
        let title = clean_title(&title);
        if title.is_empty() {
            return Err(row(format!("the post at {details} has no title")));
        }
        let size = match group(&p.size, info) {
            Some(s) => Some(parse_size(s).map_err(|e| row(format!("the post at {details}: size {s:?}: {e}")))?),
            None => None,
        };
        let published = match group(&p.posted, info) {
            Some(d) => date_format()
                .parse(d, &Clock { now: clock.now, zone: &UTC })
                .map_err(|e| row(format!("the post at {details}: date {d:?}: {e}")))?,
            None => clock.now,
        };
        let genre = sel
            .info
            .select_first(doc, post)
            .and_then(|i| doc.first_child(i))
            .map(|c| doc.text(c))
            .and_then(|t| genres(&t));
        let poster = sel
            .image
            .select_first(doc, post)
            .and_then(|i| doc.attr(i, "src"))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| resolve_url(&self.base, s))
            .filter(|u| u.starts_with("http://") || u.starts_with("https://"));
        Ok(Release {
            title,
            guid: Some(details.clone()),
            download: Some(details.clone()),
            details: Some(details),
            categories: vec![AUDIOBOOK],
            size,
            published,
            poster,
            genre,
            download_volume_factor: Some(0.0),
            upload_volume_factor: Some(1.0),
            ..Release::default()
        })
    }
}

/// The term as the site is asked it: every run of characters other than letters, digits and
/// `_` one space (.NET's `\W+`), trimmed, lower-cased.
fn site_term(q: &str) -> String {
    let spaced: String = q.chars().map(|c| if c.is_alphanumeric() || c == '_' { c } else { ' ' }).collect();
    spaced.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// `text` form-escaped (.NET's `WebUtility.UrlEncode`: spaces `+`, letters, digits and `-_.!*()`
/// kept, the rest UTF-8 bytes in upper-case hex), appended to `out`.
fn form_escape(text: &str, out: &mut String) {
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!*()".contains(&b) {
            out.push(b as char);
        } else if b == b' ' {
            out.push('+');
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
}

struct Selectors {
    posts: Selector,
    hidden: Selector,
    title: Selector,
    link: Selector,
    content: Selector,
    info: Selector,
    image: Selector,
    hash: Selector,
    page_title: Selector,
}

fn selectors() -> &'static Selectors {
    static S: std::sync::OnceLock<Selectors> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let s = |t: &str| Selector::new(t).expect("AudioBook Bay's selectors compile");
        Selectors {
            posts: s("div.post"),
            hidden: s("div.post.re-ab"),
            title: s("div[class=\"postTitle\"]"),
            link: s("div.postTitle h2 a"),
            content: s("div.postContent"),
            info: s("div.postInfo"),
            image: s("img[src]"),
            hash: s("td:contains(\"Info Hash:\") ~ td"),
            page_title: s("div.postTitle h1"),
        }
    })
}

/// The post's fields as Jackett's patterns read its text (.NET semantics: `.` stops at a line's
/// end, `$` is the text's end): format, bitrate, size, date, genres.
struct Patterns {
    format: Regex,
    bitrate: Regex,
    size: Regex,
    posted: Regex,
    category: Regex,
}

fn patterns() -> &'static Patterns {
    static P: std::sync::OnceLock<Patterns> = std::sync::OnceLock::new();
    P.get_or_init(|| {
        let r = |p: &str| Regex::new(p).expect("AudioBook Bay's patterns compile");
        Patterns {
            format: r(r"(?i)Format: (.+) \/"),
            bitrate: r(r"(?i)Bitrate: (.+)File"),
            size: r(r"(?i)File Size: (.+?)s?$"),
            posted: r(r"(?i)Posted: (\d{1,2} \D{3} \d{4})"),
            category: r(r"(?i)Category: (.+)$"),
        }
    })
}

/// The first group of `re` in `text`, trimmed; none when it does not match or is empty.
fn group<'t>(re: &Regex, text: &'t str) -> Option<&'t str> {
    re.captures(text).ok().flatten().and_then(|c| c.get(1)).map(str::trim).filter(|v| !v.is_empty())
}

fn date_format() -> &'static DateFormat {
    static F: std::sync::OnceLock<DateFormat> = std::sync::OnceLock::new();
    F.get_or_init(|| DateFormat::new("d MMM yyyy").expect("the format compiles"))
}

/// The genres of the post info's first line, `Category: Fantasy&nbsp; Sci-Fi&nbsp;`: split at
/// the no-break spaces, joined by `, `.
fn genres(line: &str) -> Option<String> {
    let list: Vec<&str> =
        group(&patterns().category, line.trim())?.split('\u{a0}').map(str::trim).filter(|g| !g.is_empty()).collect();
    Some(list.join(", ")).filter(|g| !g.is_empty())
}

/// A title as the user gets it: control characters out, white space runs one space, trimmed.
fn clean_title(title: &str) -> String {
    let kept: String =
        title.chars().map(|c| if c.is_whitespace() { ' ' } else { c }).filter(|c| !c.is_control()).collect();
    kept.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

/// The post `hidden` holds in base64 (a `div.post.re-ab`'s text), parsed on its own.
fn unhide(doc: &Document, hidden: NodeId) -> Result<Document, SearchError> {
    let text: String = doc.text(hidden).chars().filter(|c| !c.is_ascii_whitespace()).collect();
    let bytes = dredgr_engine::filter::base64_decode(&text)
        .ok_or_else(|| SearchError::Row("a hidden post that is not base64".into()))?;
    let html = String::from_utf8(bytes).map_err(|_| SearchError::Row("a hidden post that is not UTF-8".into()))?;
    Ok(Document::parse(&format!("<div class=\"post\">{html}</div>")))
}

/// A page's posts, in the site's order, into `releases`; how many posts it shows (read or not).
fn read_page(
    t: &AudioBookBay,
    text: &str,
    clock: &Clock<'_>,
    releases: &mut Releases,
    tally: &mut Rows,
) -> Result<usize, SearchError> {
    let sel = selectors();
    let doc = Document::parse(text);
    let mut shown = 0;
    for post in sel.posts.select_all(&doc, DOCUMENT) {
        let read = if sel.hidden.matches(&doc, post, DOCUMENT) {
            match unhide(&doc, post) {
                Ok(inner) => match sel.posts.select_first(&inner, DOCUMENT) {
                    Some(p) => t.post(&inner, p, clock),
                    None => None,
                },
                Err(e) => Some(Err(e)),
            }
        } else {
            t.post(&doc, post, clock)
        };
        let Some(read) = read else { continue };
        shown += 1;
        if let Some(release) = tally.count(read)? {
            releases.push(&release);
        }
    }
    Ok(shown)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ask,
    Wait,
    Done,
}

/// A search in progress: page 1, then page 2 when page 1 is full.
pub struct SearchRun<'a> {
    t: &'a AudioBookBay,
    query: &'a Query,
    state: State,
    url: String,
    page: u32,
    hops: u32,
    releases: Releases,
    tally: Rows,
    result: Option<Result<Outcome, SearchError>>,
    clock: Clock<'a>,
}

fn get(url: String) -> Request {
    Request { method: Method::Get, url, headers: vec![("Accept".into(), "text/html".into())], body: None }
}

/// Where a redirect sends `from`; none when `resp` is not a redirect.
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
            State::Wait => panic!("AudioBook Bay: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert_eq!(self.state, State::Wait, "AudioBook Bay: an answer nobody asked for");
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
        if !(200..=299).contains(&resp.status) {
            return self.finish(Err(SearchError::Status(resp.status)));
        }
        let page = String::from_utf8_lossy(&resp.body);
        let shown = match read_page(self.t, &page, &self.clock, &mut self.releases, &mut self.tally) {
            Ok(more) => more,
            Err(e) => return self.finish(Err(e)),
        };
        if shown >= PER_PAGE && self.page == 1 {
            self.page = 2;
            self.hops = 0;
            self.url = self.t.search_url(self.query, 2).expect("asked page 1");
            self.state = State::Ask;
            return;
        }
        let mut releases = std::mem::take(&mut self.releases);
        if let Some(n) = self.query.limit.filter(|&l| l > 0) {
            releases.truncate(n as usize);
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

/// A grab in progress: the post's page, redirects on the site followed, read for its info hash
/// and title; the answer a magnet of them.
pub struct GrabRun {
    url: String,
    hops: u32,
    waiting: bool,
    result: Option<Result<Grabbed, SearchError>>,
}

impl GrabRun {
    pub fn step(&mut self) -> Step {
        assert!(!self.waiting, "AudioBook Bay: stepped while an answer is owed");
        match self.result.take() {
            None => {
                self.waiting = true;
                Step::Request(get(self.url.clone()))
            }
            Some(Ok(g)) => Step::Done(Ok(Outcome { releases: Releases::default(), grabbed: Some(g), unread: None })),
            Some(Err(e)) => Step::Done(Err(e)),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert!(self.waiting, "AudioBook Bay: an answer nobody asked for");
        self.waiting = false;
        if let Some(to) = redirect(&self.url, &resp) {
            self.result = match to {
                Ok(_) if self.hops >= MAX_REDIRECTS => Some(Err(SearchError::Redirects(format!(
                    "the site redirected the grab more than {MAX_REDIRECTS} times"
                )))),
                Ok(url) => {
                    self.hops += 1;
                    self.url = url;
                    None
                }
                Err(e) => Some(Err(e)),
            };
            return;
        }
        self.result = Some(match resp.status {
            200..=299 => magnet(&String::from_utf8_lossy(&resp.body)),
            404 | 410 => Err(SearchError::NoLink(format!("the post's page answered HTTP {}", resp.status))),
            s => Err(SearchError::Status(s)),
        });
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// The magnet of a post's page: its `Info Hash:` cell and its title.
fn magnet(page: &str) -> Result<Grabbed, SearchError> {
    let sel = selectors();
    let doc = Document::parse(page);
    let hash = sel.hash.select_first(&doc, DOCUMENT).map(|n| doc.text(n).trim().to_string()).filter(|h| !h.is_empty());
    let Some(hash) = hash else { return Err(SearchError::NoLink("the post's page shows no info hash".into())) };
    if !is_info_hash(&hash) {
        return Err(SearchError::NoLink(format!("the post's info hash {hash:?} is not one")));
    }
    let title = sel.page_title.select_first(&doc, DOCUMENT).map(|n| clean_title(&doc.text(n))).unwrap_or_default();
    Ok(Grabbed::Magnet(magnet_link(&hash, &title)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dredgr_engine::date::Timestamp;
    use dredgr_engine::search::SearchType;

    const BASE: &str = "https://abb.test/";

    fn abb() -> AudioBookBay {
        AudioBookBay::new(BASE.into())
    }

    fn clock() -> Clock<'static> {
        Clock { now: Timestamp(1_800_000_000), zone: &UTC }
    }

    fn query(kind: SearchType, q: Option<&str>, cats: &[u32]) -> Query {
        Query { kind, q: q.map(str::to_string), categories: cats.to_vec(), ..Query::default() }
    }

    fn html(status: u16, body: &str) -> Response {
        Response {
            status,
            headers: vec![("content-type".into(), "text/html; charset=UTF-8".into())],
            body: body.as_bytes().to_vec(),
        }
    }

    fn post(slug: &str, title: &str, extra: &str) -> String {
        format!(
            "<div class=\"post\"><div class=\"postTitle\"><h2><a href=\"/abss/{slug}/\" rel=\"bookmark\">{title}</a></h2></div>\
             <div class=\"postInfo\">Category: Fantasy&nbsp; Unabridged&nbsp; <br>Language: English<span>Keywords: x&nbsp;</span></div>\
             <div class=\"postContent\"><div class=\"center\"><p class=\"center\"><a href=\"/abss/{slug}/\"><img src=\"/images/{slug}.jpg\" alt=\"\"></a></p></div>\
             <p style=\"text-align:center;\">Posted: 4 Sep 2024<br>Format: <span>M4B</span> / Bitrate: <span>64 Kbps</span><br>File Size: <span>1.98</span> GBs</p>{extra}</div></div>"
        )
    }

    fn page(posts: &[String]) -> String {
        format!("<html><body><div id=\"content\">{}</div></body></html>", posts.concat())
    }

    fn run(
        t: &AudioBookBay,
        q: &Query,
        mut answer: impl FnMut(&Request) -> Response,
    ) -> (Vec<String>, Result<Outcome, SearchError>) {
        let mut asked = Vec::new();
        let mut r = t.search(q, clock());
        loop {
            match r.step() {
                Step::Request(req) => {
                    asked.push(req.url.clone());
                    let resp = answer(&req);
                    r.feed(resp);
                }
                Step::Done(d) => return (asked, d),
            }
        }
    }

    #[test]
    fn asks_the_term_as_lower_case_words() {
        let t = abb();
        assert_eq!(t.search_url(&query(SearchType::Search, None, &[]), 1).unwrap(), "https://abb.test/");
        assert_eq!(t.search_url(&query(SearchType::Search, None, &[]), 2).unwrap(), "https://abb.test/page/2/");
        assert_eq!(
            t.search_url(&query(SearchType::Book, Some("  The Way-of Kings: B. Sanderson's "), &[]), 1).unwrap(),
            "https://abb.test/?s=the+way+of+kings+b+sanderson+s&tt=1"
        );
        assert_eq!(
            t.search_url(&query(SearchType::Search, Some("Café snake_case"), &[]), 2).unwrap(),
            "https://abb.test/page/2/?s=caf%C3%A9+snake_case&tt=1"
        );
        assert!(t.search_url(&query(SearchType::Search, Some("x"), &[3030]), 1).is_some(), "Audio/Audiobook asked");
        assert!(t.search_url(&query(SearchType::Search, Some("x"), &[3000]), 1).is_some(), "its parent asked");
        assert!(
            t.search_url(&query(SearchType::Search, Some("x"), &[2000]), 1).is_none(),
            "any other category answered empty"
        );
    }

    #[test]
    fn reads_posts_and_asks_page_two_after_a_full_page() {
        let t = abb();
        let hidden = post("hidden-one", "Hidden One - A. Writer", "");
        let encoded = dredgr_engine::filter::base64_encode(
            hidden.trim_start_matches("<div class=\"post\">").trim_end_matches("</div>").as_bytes(),
        );
        let mut full = vec![
            post("the-way-of-kings", "The Way of Kings \u{2013} Brandon Sanderson", ""),
            format!("<div class=\"post re-ab\">{encoded}</div>"),
        ];
        full.extend((0..PER_PAGE - 2).map(|n| post(&format!("more-{n}"), &format!("More {n}"), "")));
        let first = page(&full);
        let second = page(&[post("dune", "Dune - Frank Herbert", "")]);
        let q = query(SearchType::Search, Some("kings"), &[]);
        let (asked, out) =
            run(&t, &q, |r| if r.url.contains("page/2/") { html(200, &second) } else { html(200, &first) });
        assert_eq!(asked, ["https://abb.test/?s=kings&tt=1", "https://abb.test/page/2/?s=kings&tt=1"]);
        let out = out.unwrap();
        let titles: Vec<&str> = out.releases.iter().map(|r| r.title()).collect();
        assert_eq!(titles.len(), PER_PAGE + 1);
        assert_eq!(
            titles[..2],
            ["The Way of Kings \u{2013} Brandon Sanderson [M4B] [64 Kbps]", "Hidden One - A. Writer [M4B] [64 Kbps]"]
        );
        assert_eq!(titles[PER_PAGE], "Dune - Frank Herbert [M4B] [64 Kbps]");
        let r = out.releases.get(0).unwrap().to_owned();
        assert_eq!(r.details.as_deref(), Some("https://abb.test/abss/the-way-of-kings/"));
        assert_eq!(r.download, r.details);
        assert_eq!(r.size, Some(2_126_008_811));
        assert_eq!(r.published, Timestamp(1_725_408_000), "4 Sep 2024 at midnight UTC");
        assert_eq!(r.genre.as_deref(), Some("Fantasy, Unabridged"));
        assert_eq!(r.poster.as_deref(), Some("https://abb.test/images/the-way-of-kings.jpg"));
        assert_eq!((r.seeders, r.leechers), (None, None), "the list shows no peers");
        assert_eq!(r.categories, [AUDIOBOOK]);

        let (asked, out) = run(&t, &q, |_| html(200, &second));
        assert_eq!(asked.len(), 1, "a page that is not full is the last");
        assert_eq!(out.unwrap().releases.len(), 1);
    }

    #[test]
    fn unknown_details_and_failures() {
        let t = abb();
        let q = query(SearchType::Search, None, &[]);
        let odd = "<div class=\"post\"><div class=\"postTitle\"><h2><a href=\"/abss/odd/\">  Odd\u{1}\t Title  </a></h2></div>\
                   <div class=\"postContent\"><p>Format: ? / Bitrate: ?<br>Unknown</p></div></div>";
        let (_, out) = run(&t, &q, |_| html(200, &page(&[odd.to_string()])));
        let r = out.unwrap().releases.get(0).unwrap().to_owned();
        assert_eq!(r.title, "Odd Title", "`?` for format and bitrate left out");
        assert_eq!(
            (r.size, r.published, r.genre),
            (None, clock().now, None),
            "no size none; no date the search's time"
        );
        let broken = "<div class=\"post\"><div class=\"postTitle\"><h2>No link</h2></div></div>".to_string();
        let (_, out) = run(&t, &q, |_| html(200, &page(&[broken.clone(), post("dune", "Dune", "")])));
        assert_eq!(out.unwrap().releases.len(), 1, "a post without its link left out, the others kept");
        let (_, out) = run(&t, &q, |_| html(503, "<html>down</html>"));
        assert!(matches!(out, Err(SearchError::Status(503))), "{out:?}");
        let (asked, out) = run(&t, &q, |r| {
            if r.url.starts_with(BASE) {
                Response {
                    status: 301,
                    headers: vec![("location".into(), "https://abb2.test/".into())],
                    body: Vec::new(),
                }
            } else {
                html(200, &page(&[post("dune", "Dune", "")]))
            }
        });
        assert_eq!(asked, ["https://abb.test/", "https://abb2.test/"], "a redirect to a mirror followed");
        assert_eq!(out.unwrap().releases.len(), 1);
    }

    fn grab(t: &AudioBookBay, answer: Response) -> Result<Outcome, SearchError> {
        let mut g = t.grab("https://abb.test/abss/dune/");
        let Step::Request(req) = g.step() else { panic!("no request") };
        assert_eq!(req.url, "https://abb.test/abss/dune/");
        g.feed(answer);
        match g.step() {
            Step::Done(d) => d,
            Step::Request(r) => panic!("asked {}", r.url),
        }
    }

    #[test]
    fn grabs_a_magnet_from_the_posts_page() {
        let t = abb();
        let page = "<div class=\"post\"><div class=\"postTitle\"><h1>Dune - Frank Herbert</h1></div>\
                    <table class=\"torrent_info\"><tr><td>Tracker:</td><td>udp://t.test:80</td></tr><tr><td>Info Hash:</td><td> 0123456789ABCDEF0123456789abcdef01234567 </td></tr></table></div>";
        let out = grab(&t, html(200, page)).unwrap();
        let Some(Grabbed::Magnet(m)) = out.grabbed else { panic!("no magnet: {:?}", out.grabbed) };
        assert!(
            m.starts_with(
                "magnet:?xt=urn:btih:0123456789ABCDEF0123456789ABCDEF01234567&dn=Dune%20-%20Frank%20Herbert&tr="
            ),
            "{m}"
        );
        assert!(matches!(grab(&t, html(200, "<html>no hash</html>")), Err(SearchError::NoLink(_))));
        assert!(matches!(
            grab(&t, html(200, "<table><tr><td>Info Hash:</td><td>xyz</td></tr></table>")),
            Err(SearchError::NoLink(_))
        ));
        assert!(matches!(grab(&t, html(404, "gone")), Err(SearchError::NoLink(_))));
        assert!(matches!(grab(&t, html(503, "down")), Err(SearchError::Status(503))));
    }
}
