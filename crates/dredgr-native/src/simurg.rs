//! Simurg, a private tracker of ebooks and audiobooks on Gazelle's JSON API. Prowlarr has no
//! indexer for it; its protocol is the one Jackett 0.25.103's `Simurg.cs` and its Gazelle base
//! `GazelleTracker.cs` speak (read as data, the custom-code rule); no API documentation could be
//! read without an account. Checked against Jackett in the mock: golden
//! `jackett-0.25.103/native/simurg.json` (`cargo xt compare jackett simurg`), replayed by
//! `compare_jackett::replay`.
//!
//! - No login: every request to the site carries the API key, trimmed, as `Authorization: token
//!   <key>` (never to another host).
//! - Search: `GET ajax.php?action=browse&order_by=time&order_way=desc[&searchstr=..]
//!   [&filter_cat[n]=1..]`: the term sanitized, dots as `%20`; each mapped category (a parent
//!   asks its children). Basic searches only (Jackett's caps); no pages. Redirects fail.
//! - Answer: a status other than 200 fails (a 401 is the key turned away). `{"status":
//!   "success", "response": {"results": [..]}}`; a `status` other than `success` fails with the
//!   site's `error`, no `results` list fails. A group with a `torrents` list gives a row per
//!   torrent, any other group is one row. Newest first (a row without a date last, dated by the
//!   search); an RSS fetch cut to 50, as Jackett's.
//! - Rows: `[Artist - ]Name[ [Year]][ [ReleaseType]]` and the torrent's details joined by ` / `
//!   (format, encoding, log, cue, language, media, resolution, container, codec, audio,
//!   subtitles, the remaster), decoded once as a whole. The torrent's `time` (UTC), else the
//!   group's `groupTime` (seconds, or a date). The category by its name (the torrent's, else the
//!   group's), else by the format (PDF, MOBI, EPUB, AZW3 E-Books; CBR, CBZ Comics; MP3, M4B
//!   Audiobooks), else Books (EXPLAINED `simurg-unknown-category`: Jackett none). Free,
//!   personal freeleech: nothing counts down; neutral, freeload: nothing up either. The site's
//!   ratio rule as Jackett states it: minimum ratio 0.6, seed time 3 days.
//! - Links: details `torrents.php?torrentid=<id>`; the file `ajax.php?action=download
//!   [&usetoken=1]&id=<id>`, the token asked when the setting is on, the torrent can use one
//!   and is not already free (EXPLAINED `simurg-token-free`: Jackett on every torrent). A row
//!   that cannot be read is left out (`rows-left-out`; Jackett fails the search).
//! - Grab: the link with the key, redirects on the site followed; a page saying no token can be
//!   spent asks again without `usetoken`, as Jackett does.

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::date::{Clock, Timestamp, UTC};
use dredgr_engine::definition::Privacy;
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Grabbed, Method, Outcome, Query, Request, Response, SearchError, Step};
use serde_json::{Map, Value};

use crate::{Rows, Setting, SettingKind, Spec, push_pair, term};

pub const SPEC: Spec = Spec {
    id: "simurg",
    name: "Simurg",
    implementation: "Simurg",
    description: "Simurg is a Private Torrent Tracker for EBOOKS and AUDIOBOOKS",
    language: "en-US",
    links: &["https://simurg.world/"],
    legacy: &[],
    privacy: Privacy::Private,
    settings: &[
        Setting {
            name: "apikey",
            label: "API Key",
            kind: SettingKind::Password,
            help: "API Key from the Site (Found in Settings => Access Settings)",
            required: true,
            default: "",
        },
        Setting {
            name: "useFreeleechToken",
            label: "Use Freeleech Tokens when Available",
            kind: SettingKind::Checkbox,
            help: "Spend a freeleech token on each grab of a torrent that is not free already",
            required: false,
            default: "false",
        },
    ],
    compared_with: "0.25.103",
    declared: &[
        "native-add-empty",
        "rows-left-out",
        "simurg-unknown-category",
        "simurg-format-category",
        "simurg-token-free",
        "simurg-key-length",
    ],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Least time between two requests: Gazelle's API allows 5 in 10 seconds.
pub const SPACING: Duration = Duration::from_secs(2);

/// What the caps offer (the site takes no page size).
const PAGE: u32 = 50;

/// The releases an RSS fetch keeps, newest first (Jackett's).
const RSS_KEEP: usize = 50;

/// Redirects a file's link may take on the site.
const MAX_REDIRECTS: u32 = 4;

/// Books, for a row whose category neither its name nor its format tells.
const BOOKS: u32 = 7000;

/// What a file asked with a token says when the token cannot be spent (Jackett's four).
const NO_TOKEN: [&str; 4] = [
    "You do not have any freeleech tokens left.",
    "You do not have enough freeleech tokens",
    "This torrent is too large.",
    "You cannot use tokens here",
];

/// The site's categories: its id, the standard category, its name.
const CATEGORIES: &[(&str, u32, &str)] =
    &[("3", 7020, "E-Books"), ("4", 3030, "Audiobooks"), ("7", 7030, "Comics"), ("8", 7010, "Magazines")];

/// A torrent's format and the site's category it says, where the row names none it knows.
const FORMATS: &[(&str, &str)] = &[
    ("PDF", "3"),
    ("MOBI", "3"),
    ("EPUB", "3"),
    ("AZW3", "3"),
    ("CBR", "7"),
    ("CBZ", "7"),
    ("MP3", "4"),
    ("M4B", "4"),
];

/// The site's ratio rule (Jackett's: the most its sliding rule asks, 3 days' seeding).
const MINIMUM_RATIO: f64 = 0.6;
const MINIMUM_SEED_TIME: u64 = 259_200;

#[derive(Debug)]
pub struct Simurg {
    pub(crate) base: String,
    /// The key, trimmed.
    key: String,
    /// `token <key>`.
    auth: String,
    tokens: bool,
    pub(crate) caps: Caps,
}

impl Simurg {
    /// Refused: a key with characters outside ASCII, which a request header cannot carry.
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> Result<Simurg, String> {
        let key = get("apikey").trim().to_string();
        if !key.is_ascii() {
            return Err(
                "Simurg: setting apikey has characters outside ASCII, which a request header cannot carry".into()
            );
        }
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
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        let auth = format!("token {key}");
        Ok(Simurg { base, key, auth, tokens: get("useFreeleechToken") == "true", caps })
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        let mut s = vec![self.key.as_str()];
        s.retain(|x| !x.is_empty());
        s
    }

    /// The search's address; none when the site is not asked (a mode, parameter or category the
    /// caps lack).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) || self.caps.mode(q.kind).params.is_empty() {
            return None;
        }
        let mut url = format!("{}ajax.php?", self.base);
        for (k, v) in [("action", "browse"), ("order_by", "time"), ("order_way", "desc")] {
            push_pair(&mut url, k, v);
        }
        // Dots as `%20` after the term is encoded, as Jackett sends them (observed `q-dots`).
        let term = term::sanitized(q.q.as_deref().unwrap_or(""));
        if !term.replace('.', " ").trim().is_empty() {
            let start = url.len();
            push_pair(&mut url, "searchstr", term.trim());
            let dots = url[start..].replace('.', "%20");
            url.truncate(start);
            url.push_str(&dots);
        }
        for c in self.caps.map.tracker_categories(&q.categories) {
            push_pair(&mut url, &format!("filter_cat[{c}]"), "1");
        }
        Some(url)
    }

    pub(crate) fn search<'a>(&'a self, query: &Query, clock: Clock<'a>) -> SearchRun<'a> {
        let rss = query.q.as_deref().is_none_or(|q| q.trim().is_empty());
        SearchRun {
            t: self,
            url: self.search_url(query),
            waiting: false,
            result: None,
            categories: query.categories.clone(),
            rss,
            clock,
        }
    }

    pub(crate) fn grab(&self, link: &str) -> GrabRun<'_> {
        GrabRun { t: self, url: link.to_string(), hops: 0, asked_again: false, waiting: false, result: None }
    }

    /// A request to `url`: the key only to the site.
    fn request(&self, url: &str, json: bool) -> Request {
        let mut headers = Vec::with_capacity(2);
        if json {
            headers.push(("Accept".to_string(), "application/json".to_string()));
        }
        if self.on_site(url) && !self.key.is_empty() {
            headers.push(("Authorization".into(), self.auth.clone()));
        }
        Request { method: Method::Get, url: url.to_string(), headers, body: None }
    }

    fn on_site(&self, url: &str) -> bool {
        let origin = |u: &str| {
            u.split_once("://").map(|(s, rest)| {
                (s.to_ascii_lowercase(), rest.split(['/', '?', '#']).next().unwrap_or("").to_ascii_lowercase())
            })
        };
        origin(url).is_some_and(|o| Some(o) == origin(&self.base))
    }
}

/// A search in progress: one request.
pub struct SearchRun<'a> {
    t: &'a Simurg,
    /// The address to ask; none when the site is not asked.
    url: Option<String>,
    waiting: bool,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
    rss: bool,
    clock: Clock<'a>,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        assert!(!self.waiting, "Simurg: stepped while an answer is owed");
        if let Some(r) = self.result.take() {
            return Step::Done(r);
        }
        match self.url.take() {
            Some(url) => {
                self.waiting = true;
                Step::Request(self.t.request(&url, true))
            }
            None => Step::Done(Ok(Outcome::default())),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert!(self.waiting, "Simurg: an answer nobody asked for");
        self.waiting = false;
        self.result = Some(match resp.status {
            200 => read(self.t, &resp.body, &self.categories, self.rss, &self.clock),
            s => Err(SearchError::Status(s)),
        });
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// A search's answer read: its rows newest first, ties in the site's order.
fn read(t: &Simurg, body: &[u8], requested: &[u32], rss: bool, clock: &Clock<'_>) -> Result<Outcome, SearchError> {
    let answer: Value = serde_json::from_slice(body)
        .map_err(|e| SearchError::Response(format!("Simurg's answer is not JSON as expected: {e}")))?;
    let not_read = |why: &str| SearchError::Response(format!("Simurg's answer cannot be read: {why}"));
    let answer = answer.as_object().ok_or_else(|| not_read("it is not an object"))?;
    // A refusal says why (a bad key: `{"status": "failure", "error": "bad credentials"}`).
    match answer.get("status") {
        None | Some(Value::Null) => {}
        Some(Value::String(s)) if s == "success" => {}
        Some(other) => {
            let why = answer
                .get("error")
                .and_then(Value::as_str)
                .filter(|e| !e.trim().is_empty())
                .map_or_else(|| format!("status {other}"), str::to_string);
            return Err(SearchError::Response(format!("Simurg refused the search: {why}")));
        }
    }
    let groups = answer
        .get("response")
        .and_then(|r| r.get("results"))
        .and_then(Value::as_array)
        .ok_or_else(|| not_read("`response.results` is not a list"))?;
    let mut rows = Rows::default();
    let mut page: Vec<(i64, Release, u64)> = Vec::new();
    for g in groups {
        let Some(g) = g.as_object() else {
            rows.count::<()>(Err(SearchError::Row("a group that is not an object".into())))?;
            continue;
        };
        match g.get("torrents").and_then(Value::as_array) {
            Some(ts) => {
                for tr in ts {
                    let r = tr
                        .as_object()
                        .ok_or_else(|| SearchError::Row("a torrent that is not an object".into()))
                        .and_then(|tr| row(t, g, tr, requested, clock));
                    if let Some(Some(x)) = rows.count(r)? {
                        page.push(x);
                    }
                }
            }
            None => {
                if let Some(Some(x)) = rows.count(row(t, g, g, requested, clock))? {
                    page.push(x);
                }
            }
        }
    }
    page.sort_by_key(|(at, ..)| std::cmp::Reverse(*at));
    if rss {
        page.truncate(RSS_KEEP);
    }
    let mut releases = Releases::default();
    releases.reserve(page.len(), 256);
    for (_, release, peers) in &page {
        releases.push_with_peers(release, Some(*peers));
    }
    rows.end(releases)
}

/// A field as text: a string as it is, a number as written; none when missing, null or blank.
fn text<'v>(o: &'v Map<String, Value>, k: &str) -> Option<std::borrow::Cow<'v, str>> {
    match o.get(k)? {
        Value::String(s) if !s.trim().is_empty() => Some(s.as_str().into()),
        Value::Number(n) => Some(n.to_string().into()),
        _ => None,
    }
}

/// A whole number, given as a number or as its digits.
fn number(o: &Map<String, Value>, k: &str) -> Result<i64, String> {
    let v = o.get(k).ok_or_else(|| format!("a torrent without `{k}`"))?;
    let n = match v {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    };
    n.ok_or_else(|| format!("a torrent's `{k}` {v} is not a whole number"))
}

/// A count: a whole number, below 0 as 0.
fn count(o: &Map<String, Value>, k: &str) -> Result<u64, String> {
    number(o, k).map(|n| u64::try_from(n).unwrap_or(0))
}

/// A flag: `true`, `1` or `"true"` (any case); missing or anything else is not set.
fn flag(o: &Map<String, Value>, k: &str) -> bool {
    match o.get(k) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64() == Some(1),
        Some(Value::String(s)) => s.trim().eq_ignore_ascii_case("true") || s.trim() == "1",
        _ => false,
    }
}

/// A row's date: the torrent's `time` (UTC, a zone it names honoured), else the group's
/// `groupTime` (seconds since 1970, or a date); none without either.
fn date(tr: &Map<String, Value>, g: &Map<String, Value>, clock: &Clock<'_>) -> Result<Option<Timestamp>, String> {
    if let Some(time) = text(tr, "time") {
        return term::date(&time, &Clock { now: clock.now, zone: &UTC })
            .map(Some)
            .ok_or_else(|| format!("a torrent's time {time:?} is not a date"));
    }
    let Some(time) = text(g, "groupTime") else { return Ok(None) };
    let digits = time.trim();
    if let Ok(seconds) = digits.parse::<i64>() {
        return crate::redacted::in_years(seconds)
            .map(Some)
            .ok_or_else(|| format!("a group's time {time:?} is out of range"));
    }
    dredgr_engine::date::parse_loose(&time, &Clock { now: clock.now, zone: &UTC })
        .or_else(|_| dredgr_engine::date::fuzzytime(&time, clock))
        .map(Some)
        .map_err(|_| format!("a group's time {time:?} is not a time"))
}

/// The title: the group's artist, name, year and release type, then the torrent's details.
fn title(tr: &Map<String, Value>, g: &Map<String, Value>) -> String {
    let mut title = String::new();
    if let Some(artist) = text(g, "artist") {
        title.push_str(&format!("{artist} - "));
    }
    title.push_str(text(g, "groupName").as_deref().unwrap_or(""));
    if let Some(year) = text(g, "groupYear").filter(|y| y.trim() != "0") {
        title.push_str(&format!(" [{year}]"));
    }
    if let Some(rt) = text(g, "releaseType").filter(|rt| rt != "Unknown") {
        title.push_str(&format!(" [{rt}]"));
    }
    let mut details: Vec<String> = Vec::new();
    let mut add = |v: Option<std::borrow::Cow<'_, str>>| details.extend(v.map(|v| v.into_owned()));
    add(text(tr, "format"));
    add(text(tr, "encoding"));
    if flag(tr, "hasLog") {
        add(Some(format!("Log ({}%)", text(tr, "logScore").as_deref().unwrap_or("0")).into()));
    }
    if flag(tr, "hasCue") {
        add(Some("Cue".into()));
    }
    add(text(tr, "lang").filter(|l| l != "---"));
    for k in ["media", "resolution", "container", "codec", "audio"] {
        add(text(tr, k));
    }
    add(text(tr, "subbing").filter(|s| s != "---"));
    if flag(tr, "remastered") {
        let year = text(tr, "remasterYear").filter(|y| y.trim() != "0");
        let remaster =
            format!("{} {}", year.as_deref().unwrap_or(""), text(tr, "remasterTitle").as_deref().unwrap_or(""));
        add(Some(remaster.trim().to_string().into()).filter(|r: &std::borrow::Cow<'_, str>| !r.is_empty()));
    }
    if !details.is_empty() {
        title.push(' ');
        title.push_str(&details.join(" / "));
    }
    dredgr_engine::filter::html_decode(&title).trim().to_string()
}

/// The row's categories: by the category it names (the torrent's, else the group's), else by
/// its format, else Books.
fn categories(t: &Simurg, tr: &Map<String, Value>, g: &Map<String, Value>) -> Vec<u32> {
    let mut out = Vec::new();
    if let Some(name) = text(tr, "category").or_else(|| text(g, "category")) {
        t.caps.map.add_desc_categories(name.trim(), &mut out, 0);
    }
    if out.is_empty()
        && let Some(format) = text(tr, "format")
        && let Some(&(_, id)) = FORMATS.iter().find(|(f, _)| f.eq_ignore_ascii_case(format.trim()))
    {
        t.caps.map.add_release_categories(id, &mut out, 0);
    }
    if out.is_empty() {
        out.push(BOOKS);
    }
    out
}

/// One row (a torrent `tr` of group `g`, or a group that is its own torrent): its date key, the
/// release and its peers; none when the requested categories leave it out or it has no name.
fn row(
    t: &Simurg,
    g: &Map<String, Value>,
    tr: &Map<String, Value>,
    requested: &[u32],
    clock: &Clock<'_>,
) -> Result<Option<(i64, Release, u64)>, SearchError> {
    let r = SearchError::Row;
    let id = number(tr, "torrentId").map_err(r)?;
    let size = number(tr, "size").map_err(r)?;
    let seeders = count(tr, "seeders").map_err(r)?;
    let leechers = count(tr, "leechers").map_err(r)?;
    let files = count(tr, "fileCount").ok();
    let grabs = count(tr, "snatches").ok();
    let published = date(tr, g, clock).map_err(r)?;
    let title = title(tr, g);
    let categories = categories(t, tr, g);
    if text(g, "groupName").is_none() || !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    let free = flag(tr, "isFreeleech") || flag(tr, "isPersonalFreeleech");
    let neutral = flag(tr, "isNeutralLeech") || flag(tr, "isFreeload");
    // `canUseToken` missing: the site did not say no.
    let token = tr.get("canUseToken").is_none_or(|_| flag(tr, "canUseToken"));
    let details = format!("{}torrents.php?torrentid={id}", t.base);
    let download = format!(
        "{}ajax.php?action=download{}&id={id}",
        t.base,
        if t.tokens && token && !free && !neutral { "&usetoken=1" } else { "" }
    );
    let poster = text(g, "cover")
        .map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty())
        .map(|c| if c.starts_with("http") { c } else { format!("{}{}", t.base, c.trim_start_matches('/')) });
    let genre = g
        .get("tags")
        .and_then(Value::as_array)
        .map(|tags| {
            tags.iter().filter_map(Value::as_str).filter(|s| !s.trim().is_empty()).collect::<Vec<_>>().join(", ")
        })
        .filter(|s| !s.is_empty());
    let release = Release {
        title,
        guid: Some(details.clone()),
        details: Some(details),
        download: Some(download),
        categories,
        size: Some(size),
        files,
        grabs,
        seeders: Some(seeders),
        published: published.unwrap_or(clock.now),
        download_volume_factor: Some(if free || neutral { 0.0 } else { 1.0 }),
        upload_volume_factor: Some(if neutral { 0.0 } else { 1.0 }),
        minimum_ratio: Some(MINIMUM_RATIO),
        minimum_seed_time: Some(MINIMUM_SEED_TIME),
        poster,
        genre,
        author: text(g, "artist").map(|a| dredgr_engine::filter::html_decode(&a)),
        book_title: text(g, "groupName").map(|n| dredgr_engine::filter::html_decode(&n)),
        ..Release::default()
    };
    Ok(Some((published.map_or(i64::MIN, |d| d.0), release, seeders.saturating_add(leechers))))
}

/// A grab in progress: the file with the key, redirects on the site followed, a magnet one the
/// answer.
pub struct GrabRun<'a> {
    t: &'a Simurg,
    url: String,
    hops: u32,
    /// Asked once more without `usetoken` (no token could be spent).
    asked_again: bool,
    waiting: bool,
    result: Option<Result<Grabbed, SearchError>>,
}

impl GrabRun<'_> {
    pub fn step(&mut self) -> Step {
        assert!(!self.waiting, "Simurg: stepped while an answer is owed");
        match self.result.take() {
            None => {
                self.waiting = true;
                Step::Request(self.t.request(&self.url, false))
            }
            Some(Ok(g)) => Step::Done(Ok(Outcome { releases: Releases::default(), grabbed: Some(g), unread: None })),
            Some(Err(e)) => Step::Done(Err(e)),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert!(self.waiting, "Simurg: an answer nobody asked for");
        self.waiting = false;
        self.result = Some(match resp.status {
            300..=399 => {
                let Some(location) =
                    resp.header("location").map(str::trim).filter(|l| !l.is_empty()).map(str::to_string)
                else {
                    self.result = Some(Err(SearchError::Status(resp.status)));
                    return;
                };
                if location.len() > 7 && location[..7].eq_ignore_ascii_case("magnet:") {
                    Ok(Grabbed::Magnet(location))
                } else if self.hops >= MAX_REDIRECTS {
                    Err(SearchError::Redirects(format!("the site redirected the grab more than {MAX_REDIRECTS} times")))
                } else {
                    self.hops += 1;
                    self.url = dredgr_engine::release::resolve_url(&self.url, &location);
                    return;
                }
            }
            200..=299 if self.no_token_left(&resp) => {
                self.asked_again = true;
                self.url = crate::greatposterwall::without_token(&self.url);
                return;
            }
            200..=299 => Ok(Grabbed::File(resp)),
            s => Err(SearchError::Status(s)),
        });
    }

    /// The site's page saying a token cannot be spent, for a link asking to spend one: not
    /// starting as a torrent does, one of the site's four messages.
    fn no_token_left(&self, resp: &Response) -> bool {
        if self.asked_again
            || resp.body.first().is_none_or(|&b| b == b'd')
            || !self.url.split_once('?').is_some_and(|(_, q)| q.split('&').any(|p| p == "usetoken=1"))
        {
            return false;
        }
        let page = String::from_utf8_lossy(&resp.body);
        NO_TOKEN.iter().any(|m| page.contains(m))
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dredgr_engine::search::SearchType;

    fn simurg(tokens: bool) -> Simurg {
        Simurg::new("https://simurg.test/".into(), |k| match k {
            "apikey" => " key-1 ",
            "useFreeleechToken" if tokens => "true",
            _ => "",
        })
        .unwrap()
    }

    fn clock() -> Clock<'static> {
        Clock { now: Timestamp(1_800_000_000), zone: &UTC }
    }

    fn query(q: Option<&str>, cats: &[u32]) -> Query {
        Query { kind: SearchType::Search, q: q.map(str::to_string), categories: cats.to_vec(), ..Query::default() }
    }

    #[test]
    fn asks_the_term_and_categories() {
        let t = simurg(false);
        assert_eq!(
            t.search_url(&query(Some("Dune.Messiah: 1969!"), &[7000])).unwrap(),
            "https://simurg.test/ajax.php?action=browse&order_by=time&order_way=desc&searchstr=Dune%20Messiah+1969&filter_cat[3]=1&filter_cat[7]=1&filter_cat[8]=1"
        );
        assert_eq!(
            t.search_url(&query(None, &[])).unwrap(),
            "https://simurg.test/ajax.php?action=browse&order_by=time&order_way=desc"
        );
        assert_eq!(t.search_url(&query(Some("x"), &[2000])), None, "a category the site lacks asks nothing");
        let req = t.request(&t.search_url(&query(None, &[])).unwrap(), true);
        assert!(req.headers.contains(&("Authorization".into(), "token key-1".into())));
        assert!(!t.request("https://elsewhere.test/a", false).headers.iter().any(|(k, _)| k == "Authorization"));
    }

    #[test]
    fn reads_groups_and_flat_rows() {
        let body = serde_json::json!({"status": "success", "response": {"results": [
            {"groupId": 1, "groupName": "Dune &amp; More", "artist": "Frank Herbert", "groupYear": 1965, "groupTime": "1700000000", "cover": "static/c.jpg", "tags": ["sf"], "category": "Audiobooks",
             "torrents": [
                {"torrentId": 11, "format": "EPUB", "encoding": "", "media": "", "time": "2026-11-10 12:00:00", "size": 1000, "seeders": 3, "leechers": 1, "fileCount": 1, "snatches": 9, "isFreeleech": true, "canUseToken": true, "category": "E-Books"},
                {"torrentId": 12, "format": "M4B", "time": "2026-11-11 12:00:00", "size": "2000", "seeders": 1, "leechers": 0, "fileCount": 2, "snatches": 1, "canUseToken": true},
                {"torrentId": 13, "format": "TXT", "size": 5, "seeders": -1, "leechers": 0},
                {"torrentId": "x", "size": 5, "seeders": 0, "leechers": 0}
             ]},
            {"groupId": 2, "groupName": "A Magazine", "torrentId": 21, "groupTime": "1600000000", "size": 10, "seeders": 0, "leechers": 0, "format": "PDF", "category": "Magazines", "isNeutralLeech": true}
        ]}});
        let out = read(&simurg(true), body.to_string().as_bytes(), &[], false, &clock()).unwrap();
        let rs: Vec<Release> = out.releases.iter().map(|r| r.to_owned()).collect();
        let titles: Vec<&str> = rs.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Frank Herbert - Dune & More [1965] M4B",
                "Frank Herbert - Dune & More [1965] EPUB",
                "Frank Herbert - Dune & More [1965] TXT",
                "A Magazine PDF"
            ],
            "newest first; the group's time for a torrent without one; the unreadable one left out"
        );
        assert_eq!(rs[1].categories, [7020, custom_id("3")]);
        assert_eq!(rs[0].categories, [3030, custom_id("4")], "the group's category where the torrent names none");
        assert_eq!(rs[3].categories, [7010, custom_id("8")]);
        assert_eq!(rs[0].download.as_deref(), Some("https://simurg.test/ajax.php?action=download&usetoken=1&id=12"));
        assert_eq!(
            rs[1].download.as_deref(),
            Some("https://simurg.test/ajax.php?action=download&id=11"),
            "free already: no token spent"
        );
        assert_eq!(rs[1].details.as_deref(), Some("https://simurg.test/torrents.php?torrentid=11"));
        assert_eq!(rs[1].poster.as_deref(), Some("https://simurg.test/static/c.jpg"));
        assert_eq!(
            (rs[1].download_volume_factor, rs[3].upload_volume_factor, rs[2].seeders),
            (Some(0.0), Some(0.0), Some(0))
        );
        assert_eq!(rs[0].size, Some(2000));
        assert!(out.unread.is_some());
    }

    #[test]
    fn unknown_kinds_are_books_and_refusals_fail() {
        let body = serde_json::json!({"status": "success", "response": {"results": [{"groupName": "Odd", "torrentId": 1, "size": 1, "seeders": 0, "leechers": 0, "format": "TXT", "category": "Podcasts"}]}});
        let out = read(&simurg(false), body.to_string().as_bytes(), &[], false, &clock()).unwrap();
        assert_eq!(out.releases.iter().next().unwrap().to_owned().categories, [BOOKS]);
        let refused = read(&simurg(false), br#"{"status":"failure","error":"bad credentials"}"#, &[], false, &clock());
        assert!(matches!(refused, Err(SearchError::Response(ref m)) if m.contains("bad credentials")), "{refused:?}");
        assert!(read(&simurg(false), br#"{"status":"success","response":{}}"#, &[], false, &clock()).is_err());
    }
}
