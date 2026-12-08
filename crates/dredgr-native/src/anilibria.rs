//! Anilibria (now AniLiberty, aniliberty.top), a public Russian anime site with a JSON API (v1,
//! no login). Prowlarr dropped its definition in 2025; Jackett 0.25.103's `Anilibria.cs` (read
//! as data, the custom-code rule) is the reference it is checked against in the mock: golden
//! `jackett-0.25.103/native/anilibria.json` (`cargo xt compare jackett anilibria`), replayed by
//! `compare_jackett::replay`. The API's shapes come from its OpenAPI document and recorded
//! answers kept outside the site (py-aniliberty's test cassettes, 2026-10-16); nothing here was
//! read from the site itself.
//!
//! - Latest (no term): `GET api/v1/anime/torrents?limit=50`, the newest torrents (by
//!   `updated_at`) as `{"data": [..]}`, each with its release inside: one request. Jackett reads
//!   the RSS feed's torrent ids and asks for each torrent apart, 15 at most (EXPLAINED
//!   `anilibria-latest-list`).
//! - Search: `GET api/v1/app/search/releases?query=<term>` (the term's punctuation as spaces,
//!   `%20`-escaped; no episode after it: EXPLAINED `anilibria-term`), a list of releases; then
//!   each release's torrents, `GET api/v1/anime/torrents/release/<id>`, [`IN_FLIGHT`] at a time,
//!   read in the list's order.
//! - A torrent: `hash`, `size`, `label` (`Sousou no Frieren - AniLiberty.TOP [WEBRip
//!   1080p][HEVC][1-28]`), `seeders`, `leechers`, `completed_times`, `updated_at` (ISO, UTC) and
//!   its `release`: `type.value` (the category), `name.main` (Russian), `name.english` (mostly
//!   romaji), `alias`, `year`, `poster.src`. The title: the name (English with
//!   `englishTitleOnly`, else `<Russian> /`), the season (`addSeasonToTitle`) and episodes as
//!   `S02E01-E12`, the label as it is, `RUS` (`addRussianToTitle`). The season is read from the
//!   label's name, else the English name (`2nd Season`, `Season 2`, `S2`, `II`); Jackett's
//!   reading gives season 1 for nearly every label and the resolution as episodes when the label
//!   has none (EXPLAINED `anilibria-season`, `anilibria-episodes`).
//! - Links: details `anime/releases/release/<alias>`, guid that plus `/<hash>`, the file
//!   `api/v1/anime/torrents/<hash>/file` (public), the torrent's `magnet`. Everything is free: nothing counts down.
//! - Failures: a list answered other than 200, or not the list expected, fails the search; a
//!   release's torrents answered other than 200 (a release gone, a moment's server error) or
//!   unreadable are left out and the others answered (`rows-left-out`, as Jackett does); a 429
//!   fails the search, so the indexer backs off. The API sends JSON errors when asked for JSON
//!   (`Accept`), its HTML page otherwise.

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id, wanted};
use dredgr_engine::date::{Clock, UTC};
use dredgr_engine::definition::Privacy;
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError, Step};
use serde_json::Value;

use crate::{Rows, Setting, SettingKind, Spec, term};

pub const SPEC: Spec = Spec {
    id: "anilibria",
    name: "Anilibria",
    implementation: "Anilibria",
    description: "Anilibria is a russian-language anime distribution platform",
    language: "ru-RU",
    links: &["https://aniliberty.top/"],
    legacy: &["https://www.anilibria.tv/", "https://anilibria.top/"],
    privacy: Privacy::Public,
    settings: &[
        Setting {
            name: "englishTitleOnly",
            label: "English title",
            kind: SettingKind::Checkbox,
            help: "Name releases by their English (mostly romaji) title instead of the Russian one, so Sonarr can match them",
            required: false,
            default: "true",
        },
        Setting {
            name: "addSeasonToTitle",
            label: "Season in title",
            kind: SettingKind::Checkbox,
            help: "Put the season before the episodes (S02E01-E12) for Sonarr",
            required: false,
            default: "true",
        },
        Setting {
            name: "addRussianToTitle",
            label: "RUS in title",
            kind: SettingKind::Checkbox,
            help: "End every title with RUS so Sonarr detects the language; English-only releases are then misidentified",
            required: false,
            default: "false",
        },
    ],
    compared_with: "0.25.103",
    declared: &[
        "native-add-empty",
        "rows-left-out",
        "anilibria-latest-list",
        "anilibria-term",
        "anilibria-season",
        "anilibria-episodes",
        "anilibria-title-defaults",
        "anilibria-title-spaces",
        "anilibria-unknown-type",
    ],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Least time between two requests. The site is behind Cloudflare and answered 300 requests in a
/// row without a 429 (py-aniliberty's notes, 2026-10). A search asks once per matching release,
/// so a short gap keeps it within the apps' patience while staying gentle.
pub const SPACING: Duration = Duration::from_millis(500);

/// Release torrents asked at once ([`Run::alongside`](dredgr_engine::search::Run::alongside)):
/// the group keeps the host for [`SPACING`] each, so at the service's 2 s spacing a search's
/// releases cost a turn per four, and the site sees no more than one request per [`SPACING`].
const IN_FLIGHT: usize = 4;

/// The newest torrents asked for without a term: the API's most (`limit` above 50 is refused,
/// 422).
const LATEST: u32 = 50;

const PAGE: u32 = 100;

/// The releases' kinds (`release.type.value`), the standard category, the name (Jackett's
/// list); a kind not listed is read as `TV`.
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("TV", 5070, "Аниме TV"),
    ("MOVIE", 5070, "Аниме Фильмы"),
    ("OVA", 5070, "Аниме OVA"),
    ("ONA", 5070, "Аниме ONA"),
    ("SPECIAL", 5070, "Аниме Спешл"),
    ("WEB", 5070, "Аниме WEB"),
    ("OAD", 5070, "Аниме OAD"),
    ("DORAMA", 5000, "Дорамы"),
];

#[derive(Debug)]
pub struct Anilibria {
    pub(crate) base: String,
    english_only: bool,
    season: bool,
    russian: bool,
    pub(crate) caps: Caps,
}

impl Anilibria {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> Anilibria {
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
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        let on = |name: &str| get(name) == "true";
        Anilibria {
            base,
            english_only: on("englishTitleOnly"),
            season: on("addSeasonToTitle"),
            russian: on("addRussianToTitle"),
            caps,
        }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        Vec::new()
    }

    /// The search's first address; none when the site is not asked (a mode, parameter or
    /// category the caps lack).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        let words = site_term(q.q.as_deref().unwrap_or(""));
        Some(if words.is_empty() {
            format!("{}api/v1/anime/torrents?limit={LATEST}", self.base)
        } else {
            let mut url = format!("{}api/v1/app/search/releases?query=", self.base);
            escape_data(&words, &mut url);
            url
        })
    }

    fn get(&self, url: String) -> Request {
        Request { method: Method::Get, url, headers: vec![("Accept".into(), "application/json".into())], body: None }
    }

    pub(crate) fn search<'a>(&'a self, query: &Query, clock: Clock<'a>) -> SearchRun<'a> {
        let limit = query.limit.filter(|&l| l > 0).map(|l| l as usize);
        let (state, url, latest) = match self.search_url(query) {
            Some(url) => (State::Ask, url.clone(), !url.contains("app/search/")),
            None => (State::Done, String::new(), true),
        };
        SearchRun {
            t: self,
            state,
            url,
            latest,
            ids: Vec::new(),
            next: 0,
            offered: 0,
            sent: std::collections::VecDeque::new(),
            releases: Releases::default(),
            tally: Rows::default(),
            result: None,
            categories: query.categories.clone(),
            limit,
            clock,
        }
    }

    /// One torrent read: its release and peers; none when the categories asked leave it out.
    fn torrent(&self, v: &Value, requested: &[u32], clock: &Clock<'_>) -> Result<Option<(Release, u64)>, SearchError> {
        let row = |why: String| SearchError::Row(why);
        if !v.is_object() {
            return Err(row(format!("a torrent that is not an object: {}", kind(v))));
        }
        let hash = text(v, "hash").ok_or_else(|| row(format!("torrent {} has no hash", v["id"])))?;
        let label = text(v, "label").ok_or_else(|| row(format!("torrent {hash} has no label")))?;
        let release =
            v.get("release").filter(|r| r.is_object()).ok_or_else(|| row(format!("torrent {hash} has no release")))?;
        let alias = text(release, "alias").ok_or_else(|| row(format!("torrent {hash}'s release has no alias")))?;
        let main = release.get("name").and_then(|n| text(n, "main"));
        let english = release.get("name").and_then(|n| text(n, "english"));
        let size = number(v, "size")?.ok_or_else(|| row(format!("torrent {hash} has no size")))?;
        let seeders = number(v, "seeders")?.unwrap_or(0).max(0) as u64;
        let leechers = number(v, "leechers")?.unwrap_or(0).max(0) as u64;
        let grabs = number(v, "completed_times")?.unwrap_or(0).max(0) as u64;
        let utc = Clock { now: clock.now, zone: &UTC };
        let when = text(v, "updated_at")
            .or_else(|| text(v, "created_at"))
            .ok_or_else(|| row(format!("torrent {hash} has no date")))?;
        let published =
            term::date(when, &utc).ok_or_else(|| row(format!("torrent {hash}'s date {when:?} is not a date")))?;
        let kind = release
            .get("type")
            .and_then(|t| text(t, "value"))
            .filter(|k| CATEGORIES.iter().any(|c| c.0 == *k))
            .unwrap_or("TV");
        let categories = self.caps.map.release_categories(kind);
        if !wanted(&categories, requested) {
            return Ok(None);
        }
        let title = self.title(main, english, label);
        if title.is_empty() {
            return Err(row(format!("torrent {hash} has no name")));
        }
        let details = format!("{}anime/releases/release/{alias}", self.base);
        let release = Release {
            title,
            guid: Some(format!("{details}/{hash}")),
            details: Some(details),
            download: Some(format!("{}api/v1/anime/torrents/{hash}/file", self.base)),
            infohash: Some(hash.to_string()),
            // The site's magnet (its trackers in it), else one of the hash alone.
            magnet: Some(
                text(v, "magnet")
                    .filter(|m| m.starts_with("magnet:"))
                    .map_or_else(|| format!("magnet:?xt=urn:btih:{hash}"), str::to_string),
            ),
            categories,
            size: Some(size),
            grabs: Some(grabs),
            seeders: Some(seeders),
            published,
            year: release.get("year").and_then(Value::as_u64).and_then(|y| u32::try_from(y).ok()),
            poster: release
                .get("poster")
                .and_then(|p| text(p, "src"))
                .map(|src| format!("{}{}", self.base, src.trim_start_matches('/'))),
            download_volume_factor: Some(0.0),
            upload_volume_factor: Some(1.0),
            ..Release::default()
        };
        Ok(Some((release, seeders.saturating_add(leechers))))
    }

    /// A torrent's title: the name, the season and episodes, the label as the site writes it,
    /// `RUS`; single spaces between the parts.
    fn title(&self, main: Option<&str>, english: Option<&str>, label: &str) -> String {
        let mut parts: Vec<String> = Vec::with_capacity(4);
        if self.english_only {
            // A release without an English name keeps its Russian one (Jackett leaves the name
            // out: EXPLAINED `anilibria-title-spaces`).
            if let Some(name) = english.or(main) {
                parts.push(name.to_string());
            }
        } else if let Some(name) = main.or(english) {
            parts.push(format!("{name} /"));
        }
        let episodes = episodes(label);
        let mut numbers = String::new();
        if self.season {
            numbers.push_str(&format!("S{:02}", season(label, english).unwrap_or(1)));
        }
        match episodes {
            Some((a, Some(b))) => numbers.push_str(&format!("E{a:02}-E{b:02}")),
            Some((a, None)) => numbers.push_str(&format!("E{a:02}")),
            None => {}
        }
        if !numbers.is_empty() {
            parts.push(numbers);
        }
        parts.push(label.to_string());
        if self.russian {
            parts.push("RUS".into());
        }
        parts.join(" ")
    }
}

/// The term as the site's search matches it: words of letters and digits (an apostrophe or a
/// dash inside a word kept), any other character a space. The site matches `Re Zero` but not
/// `Re:Zero` (py-aniliberty's notes).
fn site_term(q: &str) -> String {
    let spaced: String =
        q.chars().map(|c| if c.is_alphanumeric() || c == '\'' || c == '-' { c } else { ' ' }).collect();
    spaced.split_whitespace().collect::<Vec<_>>().join(" ")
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

/// The episodes of a label: its last bracket's number or range (`[1-28]`, `[12]`); none when
/// that bracket holds something else (`[WEB-Rip 1080p]`: Jackett reads 1080 as the episode,
/// EXPLAINED `anilibria-episodes`).
fn episodes(label: &str) -> Option<(u32, Option<u32>)> {
    let open = label.rfind('[')?;
    let close = label[open..].find(']')? + open;
    let inner = label[open + 1..close].trim();
    let (a, rest) = split_number(inner)?;
    let rest = rest.trim_start();
    if rest.is_empty() {
        return Some((a, None));
    }
    let rest = rest.strip_prefix(['-', '–', '—'])?.trim_start();
    let (b, rest) = split_number(rest)?;
    rest.trim().is_empty().then_some((a, Some(b)))
}

/// A leading whole number and what follows it.
fn split_number(s: &str) -> Option<(u32, &str)> {
    let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    s[..end].parse().ok().map(|n| (n, &s[end..]))
}

/// The season a release's names state: in the label's name (before its first bracket, its year
/// left out), else in the English name; `2nd Season`, `Season 2`, `S2`, `S02`, a Roman numeral
/// from II to IX as a word of its own (V alone is too often a letter). None: nothing says.
fn season(label: &str, english: Option<&str>) -> Option<u32> {
    let name = label.split('[').next().unwrap_or("");
    stated_season(name).or_else(|| english.and_then(stated_season))
}

fn stated_season(name: &str) -> Option<u32> {
    let words: Vec<&str> = name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let small = |w: &str| w.parse::<u32>().ok().filter(|n| (1..=99).contains(n) && w.len() <= 2);
    for (i, w) in words.iter().enumerate() {
        let next_is_season = words.get(i + 1).is_some_and(|n| n.eq_ignore_ascii_case("season"));
        // `2nd Season`, `2 Season`.
        if next_is_season {
            let digits = w.trim_end_matches(|c: char| c.is_ascii_alphabetic());
            let suffix = &w[digits.len()..].to_ascii_lowercase();
            if let Some(n) = small(digits).filter(|_| matches!(suffix.as_str(), "" | "st" | "nd" | "rd" | "th")) {
                return Some(n);
            }
        }
        // `Season 2`.
        if w.eq_ignore_ascii_case("season")
            && let Some(n) = words.get(i + 1).and_then(|n| small(n))
        {
            return Some(n);
        }
        // `S2`, `S02`.
        if let Some(n) = w.strip_prefix(['S', 's']).and_then(small) {
            return Some(n);
        }
        if let Some(n) = roman(w) {
            return Some(n);
        }
    }
    None
}

/// A Roman numeral from II to IX in capitals (I and V alone are too often letters, X too).
fn roman(w: &str) -> Option<u32> {
    Some(match w {
        "II" => 2,
        "III" => 3,
        "IV" => 4,
        "VI" => 6,
        "VII" => 7,
        "VIII" => 8,
        "IX" => 9,
        _ => return None,
    })
}

/// A JSON object's text field, trimmed; none when missing, not text or blank.
fn text<'v>(v: &'v Value, k: &str) -> Option<&'v str> {
    v.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

/// A whole number field: a number or a text of one; none when missing or null.
fn number(v: &Value, k: &str) -> Result<Option<i64>, SearchError> {
    match v.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => {
            n.as_i64().map(Some).ok_or_else(|| SearchError::Row(format!("`{k}` {n} is not a whole number")))
        }
        Some(Value::String(s)) => {
            s.trim().parse().map(Some).map_err(|_| SearchError::Row(format!("`{k}` {s:?} is not a number")))
        }
        Some(other) => Err(SearchError::Row(format!("`{k}` is {}, not a number", kind(other)))),
    }
}

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a text",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// The list (the latest torrents, or the search's releases) to ask.
    Ask,
    AskWait,
    /// The next releases' torrents to ask.
    Release,
    /// Answers owed for the releases in `sent`.
    ReleaseWait,
    Done,
}

/// A search in progress: the list, then the releases' torrents [`IN_FLIGHT`] at a time.
pub struct SearchRun<'a> {
    t: &'a Anilibria,
    state: State,
    url: String,
    /// The list is the latest torrents (no term), not the search's releases.
    latest: bool,
    /// The search's releases, in the list's order, each once.
    ids: Vec<u64>,
    /// The next of `ids` to ask.
    next: usize,
    /// Up to where `ids` has been handed out with the last step ([`SearchRun::alongside`]).
    offered: usize,
    /// The releases asked and not yet answered, in the order they were asked.
    sent: std::collections::VecDeque<u64>,
    releases: Releases,
    tally: Rows,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
    limit: Option<usize>,
    clock: Clock<'a>,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::Ask => {
                self.state = State::AskWait;
                Step::Request(self.t.get(self.url.clone()))
            }
            State::Release => {
                self.state = State::ReleaseWait;
                self.offered = (self.next + IN_FLIGHT).min(self.ids.len());
                self.next += 1;
                Step::Request(self.release(self.next - 1))
            }
            State::Done => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::AskWait | State::ReleaseWait => panic!("Anilibria: stepped while an answer is owed"),
        }
    }

    /// The release torrents sent together with the last step's.
    pub fn alongside(&mut self) -> Vec<Request> {
        if self.state != State::ReleaseWait || self.offered <= self.next {
            return Vec::new();
        }
        let (from, to) = (self.next, self.offered);
        self.next = to;
        (from..to).map(|i| self.release(i)).collect()
    }

    /// The request for the `i`-th release's torrents, owed an answer from now on.
    fn release(&mut self, i: usize) -> Request {
        let id = self.ids[i];
        self.sent.push_back(id);
        self.t.get(format!("{}api/v1/anime/torrents/release/{id}", self.t.base))
    }

    /// The answer to the oldest request not yet answered. After a failure the rest of its group
    /// is still answered, and left unread.
    pub fn feed(&mut self, resp: Response) {
        if self.state == State::Done && self.sent.pop_front().is_some() {
            return;
        }
        match self.state {
            State::AskWait => {
                if resp.status != 200 {
                    return self.finish(Err(SearchError::Status(resp.status)));
                }
                let body: Value = match serde_json::from_slice(&resp.body) {
                    Ok(v) => v,
                    Err(e) => {
                        return self.finish(Err(SearchError::Response(format!("Anilibria's answer is not JSON: {e}"))));
                    }
                };
                if self.latest {
                    let Some(list) = body.get("data").and_then(Value::as_array) else {
                        return self.finish(Err(SearchError::Response(format!(
                            "Anilibria's latest torrents are {}, not an object with `data`",
                            kind(&body)
                        ))));
                    };
                    if let Err(e) = self.read_torrents(list) {
                        return self.finish(Err(e));
                    }
                    return self.end();
                }
                let Some(list) = body.as_array() else {
                    return self.finish(Err(SearchError::Response(format!(
                        "Anilibria's search answer is {}, not a list of releases",
                        kind(&body)
                    ))));
                };
                for r in list {
                    if let Some(id) = r.get("id").and_then(Value::as_u64)
                        && !self.ids.contains(&id)
                    {
                        self.ids.push(id);
                    }
                }
                self.next_release();
            }
            State::ReleaseWait => {
                let id = self.sent.pop_front().expect("an answer is owed");
                match resp.status {
                    200 => match serde_json::from_slice::<Value>(&resp.body) {
                        Ok(Value::Array(list)) => {
                            if let Err(e) = self.read_torrents(&list) {
                                return self.finish(Err(e));
                            }
                        }
                        Ok(other) => self.left_out(format!("release {id}'s torrents are {}, not a list", kind(&other))),
                        Err(e) => self.left_out(format!("release {id}'s torrents are not JSON: {e}")),
                    },
                    429 => return self.finish(Err(SearchError::Status(resp.status))),
                    s => self.left_out(format!("release {id}'s torrents answered HTTP {s}")),
                }
                if self.state != State::Done && self.sent.is_empty() {
                    self.next_release();
                }
            }
            _ => panic!("Anilibria: an answer nobody asked for"),
        }
    }

    /// A release whose torrents could not be read, counted as one left out.
    fn left_out(&mut self, why: String) {
        if let Err(e) = self.tally.count::<()>(Err(SearchError::Row(why))) {
            self.finish(Err(e));
        }
    }

    fn read_torrents(&mut self, list: &[Value]) -> Result<(), SearchError> {
        for v in list {
            if let Some(Some((release, peers))) = self.tally.count(self.t.torrent(v, &self.categories, &self.clock))? {
                self.releases.push_with_peers(&release, Some(peers));
            }
        }
        Ok(())
    }

    /// The next release asked, or the search ended when none is left.
    fn next_release(&mut self) {
        if self.next < self.ids.len() {
            self.state = State::Release;
        } else {
            self.end();
        }
    }

    fn end(&mut self) {
        let mut releases = std::mem::take(&mut self.releases);
        if let Some(n) = self.limit {
            releases.truncate(n);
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

#[cfg(test)]
mod tests {
    use super::*;
    use dredgr_engine::date::Timestamp;
    use dredgr_engine::search::SearchType;
    use serde_json::json;

    const BASE: &str = "https://al.test/";

    fn al(english: bool, season: bool, russian: bool) -> Anilibria {
        Anilibria::new(BASE.into(), |k| match k {
            "englishTitleOnly" if english => "true",
            "addSeasonToTitle" if season => "true",
            "addRussianToTitle" if russian => "true",
            _ => "false",
        })
    }

    fn clock() -> Clock<'static> {
        Clock { now: Timestamp(1_800_000_000), zone: &UTC }
    }

    fn query(kind: SearchType, q: Option<&str>, cats: &[u32]) -> Query {
        Query { kind, q: q.map(str::to_string), categories: cats.to_vec(), ..Query::default() }
    }

    fn json(status: u16, body: &Value) -> Response {
        Response {
            status,
            headers: vec![("content-type".into(), "application/json".into())],
            body: body.to_string().into_bytes(),
        }
    }

    fn torrent(id: u64, kind: &str, english: Option<&str>, label: &str) -> Value {
        json!({"id": id, "hash": format!("{id:040x}"), "size": 1000 + id, "label": label, "seeders": 5, "leechers": 2, "completed_times": 9,
            "updated_at": "2026-10-16T04:50:14+00:00", "created_at": "2026-07-09T18:27:17+00:00",
            "release": {"id": 7, "type": {"value": kind}, "name": {"main": "Ван-Пис", "english": english}, "alias": "one-piece", "year": 1999, "poster": {"src": "/storage/p.jpg"}}})
    }

    fn request(step: Step) -> Request {
        match step {
            Step::Request(r) => r,
            Step::Done(d) => panic!("done early: {:?}", d.map(|o| o.releases.len())),
        }
    }

    fn done(step: Step) -> Result<Outcome, SearchError> {
        match step {
            Step::Done(d) => d,
            Step::Request(r) => panic!("asked {} instead of ending", r.url),
        }
    }

    fn titles(o: &Outcome) -> Vec<String> {
        o.releases.iter().map(|r| r.title().to_string()).collect()
    }

    #[test]
    fn asks_the_latest_list_or_the_term_as_words() {
        let t = al(true, true, false);
        assert_eq!(
            t.search_url(&query(SearchType::Search, None, &[])).unwrap(),
            "https://al.test/api/v1/anime/torrents?limit=50"
        );
        assert_eq!(
            t.search_url(&query(SearchType::Search, Some("  "), &[])).unwrap(),
            "https://al.test/api/v1/anime/torrents?limit=50"
        );
        assert_eq!(
            t.search_url(&query(SearchType::Search, Some("Re:Zero kara.Hajimeru  JoJo's"), &[])).unwrap(),
            "https://al.test/api/v1/app/search/releases?query=Re%20Zero%20kara%20Hajimeru%20JoJo%27s"
        );
        assert_eq!(
            t.search_url(&query(SearchType::Search, Some("Фрирен"), &[])).unwrap(),
            "https://al.test/api/v1/app/search/releases?query=%D0%A4%D1%80%D0%B8%D1%80%D0%B5%D0%BD"
        );
        // The episode is not part of the term: the site matches names only.
        let tv =
            Query { season: Some("2".into()), ep: Some("3".into()), ..query(SearchType::Tv, Some("Frieren"), &[]) };
        assert_eq!(t.search_url(&tv).unwrap(), "https://al.test/api/v1/app/search/releases?query=Frieren");
        assert_eq!(
            t.search_url(&query(SearchType::Search, Some("x"), &[2000])),
            None,
            "a category the site lacks is not asked"
        );
    }

    #[test]
    fn titles_carry_name_season_episodes_and_label() {
        let label = "Sousou no Frieren 2nd Season - AniLiberty.TOP [WEBRip 1080p][HEVC][1-10]";
        assert_eq!(
            al(true, true, false).title(Some("Фрирен"), Some("Sousou no Frieren 2nd Season"), label),
            format!("Sousou no Frieren 2nd Season S02E01-E10 {label}")
        );
        assert_eq!(
            al(false, false, false).title(Some("Фрирен"), Some("Frieren"), label),
            format!("Фрирен / E01-E10 {label}")
        );
        assert_eq!(al(true, true, true).title(None, Some("X"), "X [1080p][5]"), "X S01E05 X [1080p][5] RUS");
        assert_eq!(
            al(true, true, false).title(
                None,
                Some("Shaman King"),
                "Shaman King (2021) - AniLiberty.TOP [WEB-Rip 1080p]"
            ),
            "Shaman King S01 Shaman King (2021) - AniLiberty.TOP [WEB-Rip 1080p]",
            "the resolution is not an episode"
        );
        assert_eq!(
            al(true, false, false).title(Some("Ван-Пис"), None, "A [1-2]"),
            "Ван-Пис E01-E02 A [1-2]",
            "no English name: the Russian one"
        );
    }

    #[test]
    fn seasons_and_episodes_as_names_state_them() {
        for (label, english, want) in [
            ("Show - AniLiberty.TOP [x][1]", None, None),
            ("Show 3rd Season - A [x][1]", None, Some(3)),
            ("Show Season 4 - A [x]", None, Some(4)),
            ("Show S2 - A [x]", None, Some(2)),
            ("Overlord IV - A [x]", None, Some(4)),
            ("Mob Psycho 100 - A [x]", None, None),
            ("Show - A [x]", Some("Show 2nd Season"), Some(2)),
            ("Show Part 2 - A [x]", None, None),
        ] {
            assert_eq!(season(label, english), want, "{label}");
        }
        for (label, want) in [
            ("A [WEBRip 1080p][HEVC][1-28]", Some((1, Some(28)))),
            ("A [x][12]", Some((12, None))),
            ("A [x][ 3 – 4 ]", Some((3, Some(4)))),
            ("A [WEB-Rip 1080p]", None),
            ("A", None),
            ("A [1-2 + OVA]", None),
        ] {
            assert_eq!(episodes(label), want, "{label}");
        }
    }

    #[test]
    fn reads_the_latest_list_in_one_request() {
        let t = al(true, true, false);
        let mut run = t.search(&query(SearchType::Search, None, &[]), clock());
        request(run.step());
        let list = json!({"data": [torrent(1, "TV", Some("One Piece"), "One Piece - A [WEBRip 1080p][AVC][1-24]"), torrent(2, "DORAMA", Some("D"), "D [x][1]"), torrent(3, "CLIP", Some("C"), "C [x][1]")]});
        run.feed(json(200, &list));
        let out = done(run.step()).unwrap();
        assert_eq!(
            titles(&out),
            ["One Piece S01E01-E24 One Piece - A [WEBRip 1080p][AVC][1-24]", "D S01E01 D [x][1]", "C S01E01 C [x][1]"]
        );
        let a = out.releases.get(0).unwrap().to_owned();
        assert_eq!(a.details.as_deref(), Some("https://al.test/anime/releases/release/one-piece"));
        assert_eq!(
            a.guid.as_deref(),
            Some("https://al.test/anime/releases/release/one-piece/0000000000000000000000000000000000000001")
        );
        assert_eq!(
            a.download.as_deref(),
            Some("https://al.test/api/v1/anime/torrents/0000000000000000000000000000000000000001/file")
        );
        assert_eq!(
            (a.size, a.seeders, a.grabs, a.year, a.download_volume_factor),
            (Some(1001), Some(5), Some(9), Some(1999), Some(0.0))
        );
        assert_eq!(a.published, Timestamp(1_792_126_214));
        assert_eq!(a.poster.as_deref(), Some("https://al.test/storage/p.jpg"));
        assert_eq!(out.releases.get(0).unwrap().peers(), Some(7));
        assert_eq!(out.releases.get(1).unwrap().to_owned().categories, [5000, custom_id("DORAMA")]);
        assert_eq!(
            out.releases.get(2).unwrap().to_owned().categories,
            [5070, custom_id("TV")],
            "a kind the list lacks is the TV series'"
        );
    }

    #[test]
    fn a_search_asks_each_release_once_and_leaves_out_what_fails() {
        let t = al(true, true, false);
        let mut run = t.search(&query(SearchType::Search, Some("x"), &[]), clock());
        request(run.step());
        run.feed(json(200, &json!([{"id": 7}, {"id": 8}, {"id": 7}, {"id": null}, {"id": 9}])));
        assert!(request(run.step()).url.ends_with("api/v1/anime/torrents/release/7"));
        run.feed(json(200, &json!([torrent(1, "TV", Some("A"), "A [x][1]"), {"id": 2, "label": "no hash"}])));
        assert!(request(run.step()).url.ends_with("/release/8"));
        run.feed(json(500, &json!({"message": "Server Error"})));
        assert!(request(run.step()).url.ends_with("/release/9"));
        run.feed(json(404, &json!({"message": "No query results"})));
        let out = done(run.step()).unwrap();
        assert_eq!(titles(&out), ["A S01E01 A [x][1]"]);
        assert_eq!(out.unread.map(|u| u.rows), Some(3));
    }

    #[test]
    fn release_torrents_are_asked_four_at_a_time_and_read_in_order() {
        let t = al(true, true, false);
        let mut run = t.search(&query(SearchType::Search, Some("x"), &[]), clock());
        request(run.step());
        run.feed(json(200, &json!([{"id": 1}, {"id": 2}, {"id": 3}, {"id": 4}, {"id": 5}, {"id": 6}])));
        let ends = |reqs: Vec<Request>| {
            reqs.iter().map(|r| r.url.rsplit('/').next().unwrap_or_default().to_string()).collect::<Vec<_>>()
        };
        let first = request(run.step());
        assert_eq!(ends(vec![first]), ["1"]);
        assert_eq!(ends(run.alongside()), ["2", "3", "4"]);
        assert!(run.alongside().is_empty(), "each handed out once");
        for id in 1..=4 {
            run.feed(json(200, &json!([torrent(id, "TV", Some("A"), &format!("A [x][{id}]"))])));
        }
        assert_eq!(ends(vec![request(run.step())]), ["5"]);
        assert_eq!(ends(run.alongside()), ["6"]);
        run.feed(json(404, &json!({"message": "No query results"})));
        run.feed(json(200, &json!([torrent(6, "TV", Some("A"), "A [x][6]")])));
        let out = done(run.step()).unwrap();
        assert_eq!(
            titles(&out),
            ["A S01E01 A [x][1]", "A S01E02 A [x][2]", "A S01E03 A [x][3]", "A S01E04 A [x][4]", "A S01E06 A [x][6]"]
        );
        assert_eq!(out.unread.map(|u| u.rows), Some(1));

        let mut run = t.search(&query(SearchType::Search, Some("x"), &[]), clock());
        request(run.step());
        run.feed(json(200, &json!([{"id": 1}, {"id": 2}, {"id": 3}])));
        request(run.step());
        assert_eq!(run.alongside().len(), 2);
        run.feed(json(429, &json!({})));
        run.feed(json(200, &json!([torrent(2, "TV", Some("A"), "A [x][2]")])));
        run.feed(json(200, &json!([torrent(3, "TV", Some("A"), "A [x][3]")])));
        assert!(
            matches!(done(run.step()), Err(SearchError::Status(429))),
            "a 429 within a group fails the search; the group's other answers are left unread"
        );
    }

    #[test]
    fn failures_fail_the_search() {
        let t = al(true, true, false);
        for (status, body) in [(503, json!({})), (200, json!({"data": null})), (200, json!([]))] {
            let mut run = t.search(&query(SearchType::Search, None, &[]), clock());
            request(run.step());
            run.feed(json(status, &body));
            assert!(done(run.step()).is_err(), "{status} {body}");
        }
        let mut run = t.search(&query(SearchType::Search, Some("x"), &[]), clock());
        request(run.step());
        run.feed(Response { status: 200, headers: Vec::new(), body: b"<html>Checking your browser</html>".to_vec() });
        assert!(done(run.step()).is_err());
        let mut run = t.search(&query(SearchType::Search, Some("x"), &[]), clock());
        request(run.step());
        run.feed(json(200, &json!([{"id": 7}])));
        request(run.step());
        run.feed(json(429, &json!({})));
        assert!(
            matches!(done(run.step()), Err(SearchError::Status(429))),
            "a 429 on a release's torrents backs the indexer off"
        );
        let mut run = t.search(&query(SearchType::Search, Some("x"), &[]), clock());
        request(run.step());
        run.feed(json(200, &json!([])));
        assert_eq!(done(run.step()).unwrap().releases.len(), 0, "nothing found is no failure");
    }
}
