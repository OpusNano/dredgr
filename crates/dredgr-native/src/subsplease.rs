//! SubsPlease, whose protocol Prowlarr 2.7.0.5723's `Indexers/Definitions/SubsPlease.cs`
//! speaks (read as data, the custom-code rule); a public site, no login. Checked against
//! Prowlarr in the mock: goldens `native/subsplease.json` and `subsplease-clock.json` (`cargo xt
//! compare native subsplease`), replayed by `compare_native::replay`.
//!
//! - Search: `GET <base>api/?tz=UTC&f=search&s=<term>` (no term: `f=latest`), `Accept:
//!   application/json`; the term cleaned and trimmed, a TV search's season (from 2) and episode
//!   added (`Show S2 05`), then `[SubsPlease]` and the first resolution (`1080p`) taken out.
//!   Redirects followed. Any answer but 200 fails.
//! - Answer: an object keyed by release (nothing, or `[]`, when there are none); each value's
//!   downloads are releases: `[SubsPlease] <show> - <episode> (<res>p)`, the magnet the link and
//!   the GUID, the size the magnet's `xl` (else a guess by resolution), the show's page and
//!   poster; anime, a film too when the episode is `Movie`; free, one seeder, one leecher.

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping};
use dredgr_engine::date::{Clock, Timestamp};
use dredgr_engine::definition::Privacy;
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::regex::Regex;
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};
use serde::de::{Deserializer, MapAccess, Visitor};
use serde_json::Value;

use crate::lenient::Lenient;
use crate::{Rows, Spec, push_pair, term};

pub const SPEC: Spec = Spec {
    id: "subsplease",
    name: "SubsPlease",
    implementation: "SubsPlease",
    description: "SubsPlease - A better HorribleSubs/Erai replacement",
    language: "en-US",
    links: &["https://subsplease.org/", "https://subsplease.mrunblock.bond/", "https://subsplease.nocensor.click/"],
    legacy: &["https://subsplease.nocensor.space/"],
    privacy: Privacy::Public,
    settings: &[],
    compared_with: "3.1.0.5799",
    declared: &[
        "native-5xx-asked-again",
        "native-add-empty",
        "rows-left-out",
        "subsplease-no-date",
        "magnet-in-backoff",
    ],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Least time between two requests: Prowlarr's default (SubsPlease sets none of its own).
pub const SPACING: Duration = Duration::from_secs(2);

const PAGE: u32 = 100;

/// The site's categories: its id and the standard category, in Prowlarr's order (no custom
/// ones: Prowlarr maps them without names, observed `modes-a` caps, `cats` `custom-1`).
const CATEGORIES: &[(&str, u32)] = &[("1", 5070), ("2", 2020)];

/// Redirects followed for one request, as the other trackers' clients allow.
const MAX_REDIRECTS: u32 = 5;

/// A release's size when its magnet has none: Prowlarr's guess by resolution.
fn size_guess(res: &str) -> i64 {
    match res {
        "1080" => (1.3 * 1024.0 * 1024.0 * 1024.0) as i64,
        "720" => 700 * 1024 * 1024,
        "480" => 350 * 1024 * 1024,
        _ => 1024 * 1024 * 1024,
    }
}

#[derive(Debug)]
pub struct SubsPlease {
    pub(crate) base: String,
    pub(crate) caps: Caps,
}

impl SubsPlease {
    pub(crate) fn new<'s>(base: String, _get: impl Fn(&str) -> &'s str) -> SubsPlease {
        let mappings = CATEGORIES
            .iter()
            .map(|&(tracker, standard)| Mapping {
                tracker: tracker.to_string(),
                standard,
                custom: None,
                desc: None,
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
        SubsPlease { base, caps }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        Vec::new()
    }

    /// The term the API is asked for; none for the latest releases (no term: a TV search's
    /// season or episode alone too, observed `tv-season-only`, `tv-ep-no-q`).
    fn term(q: &Query) -> Option<String> {
        if q.q.as_deref().is_none_or(|t| t.trim().is_empty()) {
            return None;
        }
        let words = term::sanitized(q.q.as_deref().unwrap_or(""));
        let mut term = match q.kind {
            SearchType::Tv => {
                let mut t = words.trim().to_string();
                // A season from 2, as `S2` (observed `tv-season`, `tv-season-2`).
                if let Some(s) = q.season.as_deref().and_then(|s| s.trim().parse::<i32>().ok()).filter(|&s| s > 1) {
                    t.push_str(&format!(" S{s}"));
                }
                // An episode that is a number above 0, two digits at least (`tv-ep-only`).
                if let Some(e) = q.ep.as_deref().and_then(crate::lenient::parse_int32).filter(|&e| e > 0) {
                    t.push_str(&format!(" {e:02}"));
                }
                t
            }
            _ => words,
        };
        static GROUP: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
        static RES: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
        let group = GROUP.get_or_init(|| Regex::new(r"(?i)\[?SubsPlease\]?\s*").expect("the pattern compiles"));
        let res = RES.get_or_init(|| Regex::new(r"(?i)\d{3,4}p").expect("the pattern compiles"));
        let none = dredgr_engine::regex::Replacement::new("", group);
        if let Ok(t) = group.replace_all(&term, &none) {
            term = t.into_owned();
        }
        let mut term = term.trim().to_string();
        // The first resolution, every time it is written so (`q-res-twice`).
        if let Ok(Some(m)) = res.captures(&term)
            && let Some(found) = m.get(0).map(str::to_string)
        {
            term = term.replace(&found, "").trim().to_string();
        }
        Some(term)
    }

    /// The search's address; none when the site is not asked (a mode or parameter the caps
    /// lack).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) || self.caps.mode(q.kind).params.is_empty() {
            return None;
        }
        let mut url = format!("{}/api/?tz=UTC", self.base.trim_end_matches('/'));
        match Self::term(q) {
            None => url.push_str("&f=latest"),
            Some(t) => {
                url.push_str("&f=search");
                push_pair(&mut url, "s", &t);
            }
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
    t: &'a SubsPlease,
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
                    headers: vec![("Accept".into(), "application/json".into())],
                    body: None,
                })
            }
            State::Done => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::Wait => panic!("SubsPlease: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert_eq!(self.state, State::Wait, "SubsPlease: an answer nobody asked for");
        self.state = State::Done;
        if let (300..=399, Some(location)) =
            (resp.status, resp.header("location").map(str::trim).filter(|l| !l.is_empty()))
            && self.hops < MAX_REDIRECTS
        {
            self.hops += 1;
            self.url = dredgr_engine::release::resolve_url(&self.url, location);
            self.state = State::Ask;
            return;
        }
        self.result = Some(match resp.status {
            200 => read(self.t, &resp.body, resp.header("content-type").unwrap_or(""), &self.clock, &self.categories),
            s => Err(SearchError::Status(s)),
        });
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// The answer's releases by key, in the order written; a key written twice keeps its first
/// place and its last value (as .NET's dictionary).
struct Answer(Vec<(String, Value)>);

impl<'de> serde::Deserialize<'de> for Answer {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Answer;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an object of releases")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Answer, A::Error> {
                let mut v: Vec<(String, Value)> = Vec::new();
                while let Some((k, val)) = a.next_entry::<String, Value>()? {
                    match v.iter_mut().find(|(key, _)| *key == k) {
                        Some(e) => e.1 = val,
                        None => v.push((k, val)),
                    }
                }
                Ok(Answer(v))
            }
        }
        d.deserialize_map(V)
    }
}

/// The answer's releases, in the API's order.
fn read(
    t: &SubsPlease,
    body: &[u8],
    content_type: &str,
    clock: &Clock<'_>,
    requested: &[u32],
) -> Result<Outcome, SearchError> {
    let text = String::from_utf8_lossy(body);
    // No releases: an empty answer or `[]` (Prowlarr's check, exact).
    if text.trim().is_empty() || text == "[]" {
        return Ok(Outcome::default());
    }
    let answer: Answer = crate::strict::from_slice_newtonsoft(body, content_type)
        .map_err(|e| SearchError::Response(format!("SubsPlease's answer is not JSON as expected: {e}")))?;
    let mut releases = Releases::default();
    releases.reserve(answer.0.len() * 3, 256);
    let mut tally = Rows::default();
    for (_, value) in &answer.0 {
        let Some(list) = tally.count(entry_releases(t, value, clock))? else { continue };
        for release in list {
            if dredgr_engine::categories::wanted(&release.categories, requested) {
                releases.push_with_peers(&release, Some(2));
            }
        }
    }
    releases.dedup_by_guid();
    tally.end(releases)
}

/// A text field as Newtonsoft fills a `string` property: a text, a number or `true`/`false`
/// as written (observed `show-number`, `show-float`, `show-bool`), null or missing as none; an
/// object or a list fails (`show-object`).
fn text(v: &Value, field: &str) -> Result<Option<String>, SearchError> {
    let l = match get(v, field) {
        None | Some(Value::Null) => Lenient::None,
        Some(Value::String(s)) => Lenient::Text(s.clone()),
        Some(Value::Bool(b)) => Lenient::Text(b.to_string()),
        Some(Value::Number(n)) => match n.as_i64() {
            Some(i) => Lenient::Int(i),
            None => Lenient::Text(n.to_string()),
        },
        Some(_) => Lenient::Bad,
    };
    l.text::<serde_json::Error>(field).map_err(|e| SearchError::Row(e.to_string()))
}

/// A value's field as Newtonsoft finds a property: the name as written, else in any case
/// (observed `key-case`, `res-key-case`).
fn get<'v>(v: &'v Value, field: &str) -> Option<&'v Value> {
    let map = v.as_object()?;
    map.get(field).or_else(|| map.iter().find(|(k, _)| k.eq_ignore_ascii_case(field)).map(|(_, v)| v))
}

/// One value's releases, one per download; an error for a value Prowlarr cannot read.
fn entry_releases(t: &SubsPlease, v: &Value, clock: &Clock<'_>) -> Result<Vec<Release>, SearchError> {
    let bad = |m: &str| SearchError::Row(m.to_string());
    if !v.is_object() {
        return Err(bad("a release that is not an object"));
    }
    let show = text(v, "show")?.unwrap_or_default();
    let episode = text(v, "episode")?.ok_or_else(|| bad("a release without its episode"))?;
    let image = text(v, "image_url")?;
    let page = text(v, "page")?.unwrap_or_default();
    text(v, "time")?;
    text(v, "xdcc")?;
    let published = match get(v, "release_date") {
        // None, null or empty: .NET's least date (observed `date-missing`, `-null`, `-empty`).
        None | Some(Value::Null) => YEAR_ONE,
        Some(Value::String(s)) if s.is_empty() => YEAR_ONE,
        Some(Value::String(s)) => date(s, clock).ok_or_else(|| bad("a release date that is not a date"))?,
        Some(_) => return Err(bad("a release date that is not a date")),
    };
    let downloads = match get(v, "downloads") {
        Some(Value::Array(a)) => a,
        _ => return Err(bad("a release without its downloads")),
    };
    let mut categories = vec![5070];
    if episode.to_lowercase() == "movie" {
        categories.push(2020);
    }
    let details = format!("{}shows/{page}/", t.base);
    let poster = image.filter(|i| !i.trim().is_empty()).map(|i| format!("{}{}", t.base, i.trim_start_matches('/')));
    let mut out = Vec::with_capacity(downloads.len());
    for d in downloads {
        if !d.is_object() {
            return Err(bad("a download that is not an object"));
        }
        let res = text(d, "res")?.unwrap_or_default();
        let magnet = text(d, "magnet")?;
        let size = magnet.as_deref().and_then(magnet_size).unwrap_or_else(|| size_guess(&res));
        out.push(Release {
            title: format!("[SubsPlease] {show} - {episode} ({res}p)"),
            // A blank magnet is no GUID: the show's page is (observed `magnet-empty`, `-null`).
            guid: Some(magnet.clone().filter(|m| !m.trim().is_empty()).unwrap_or_else(|| details.clone())),
            details: Some(details.clone()),
            magnet,
            categories: categories.clone(),
            size: Some(size),
            files: Some(1),
            seeders: Some(1),
            published,
            poster: poster.clone(),
            download_volume_factor: Some(0.0),
            upload_volume_factor: Some(1.0),
            minimum_ratio: Some(1.0),
            minimum_seed_time: Some(172_800),
            ..Release::default()
        });
    }
    Ok(out)
}

/// .NET's least date, 0001-01-01 00:00 UTC.
const YEAR_ONE: Timestamp = Timestamp(-62_135_596_800);

/// A release date as `DateTimeOffset.Parse` reads it: any usual form, its zone honoured, local
/// time without one (observed `date-*`); a day name must be the date's (`date-rfc-wrong-day`).
fn date(text: &str, clock: &Clock<'_>) -> Option<Timestamp> {
    let at = dredgr_engine::date::parse_loose(text, clock).ok()?;
    let lower = text.to_ascii_lowercase();
    let named = DAYS.iter().position(|d| {
        lower.split(|c: char| !c.is_ascii_alphabetic()).any(|w| w == *d || (w.len() == 3 && d.starts_with(w)))
    });
    if let Some(day) = named {
        // The weekday of the date as written (its zone ignored).
        let wall = dredgr_engine::date::parse_loose_local(text, clock).ok()?;
        let local = wall.0 + i64::from(clock.zone.offset_at(wall.0));
        if (local.div_euclid(86_400) + 4).rem_euclid(7) as usize != day {
            return None;
        }
    }
    Some(at)
}

/// Day names, from Sunday (1970-01-01 was a Thursday, day 4).
const DAYS: [&str; 7] = ["sunday", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday"];

/// The size a magnet carries, as Prowlarr's pattern finds it: the first `&xl=` (any case)
/// followed by digits, read when they make a number above 0 that fits (observed `xl-*`).
fn magnet_size(m: &str) -> Option<i64> {
    static XL: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let xl = XL.get_or_init(|| Regex::new(r"(?i)\&xl=(?<size>\d+)").expect("the pattern compiles"));
    let found = xl.captures(m).ok()??;
    crate::lenient::parse_int64(found.get(1)?).filter(|&n| n > 0)
}

#[cfg(test)]
mod tests {
    use dredgr_engine::date::FixedZone;
    use dredgr_engine::search::{Query, SearchType};

    use super::*;

    static UTC: FixedZone = FixedZone(0);

    fn subsplease() -> SubsPlease {
        SubsPlease::new("https://subsplease.org/".into(), |_| "")
    }

    fn q(kind: SearchType, term: Option<&str>) -> Query {
        Query { kind, q: term.map(str::to_string), ..Query::default() }
    }

    fn clock() -> Clock<'static> {
        Clock { now: Timestamp(1_800_000_000), zone: &UTC }
    }

    const S: &str = "https://subsplease.org/api/?tz=UTC&f=search&s=";

    /// The searches as Prowlarr sends them (observed `modes-*`).
    #[test]
    fn searches_are_prowlarrs() {
        let t = subsplease();
        let url = |kind, term: Option<&str>, season: Option<&str>, ep: Option<&str>| {
            let mut query = q(kind, term);
            query.season = season.map(str::to_string);
            query.ep = ep.map(str::to_string);
            t.search_url(&query)
        };
        let latest = Some("https://subsplease.org/api/?tz=UTC&f=latest".to_string());
        assert_eq!(url(SearchType::Search, None, None, None), latest);
        assert_eq!(url(SearchType::Tv, None, Some("3"), None), latest, "a season alone is the latest");
        assert_eq!(url(SearchType::Tv, Some(" "), None, Some("3")), latest);
        for (kind, term, season, ep, s) in [
            (SearchType::Search, "  lead  and   trail  ", None, None, "lead++and+++trail"),
            (SearchType::Search, "subsplease  Frieren SUBSPLEASE] x", None, None, "Frieren+x"),
            (SearchType::Search, "Show 720p x 720p 1080p", None, None, "Show++x++1080p"),
            (SearchType::Search, "Show 10800p", None, None, "Show+1"),
            (SearchType::Search, "1080P", None, None, ""),
            (SearchType::Movie, "Your Name (2016)", None, None, "Your+Name+(2016)"),
            (SearchType::Tv, "Some Show", Some("1"), Some("0"), "Some+Show"),
            (SearchType::Tv, "Some Show", Some("2"), Some("5"), "Some+Show+S2+05"),
            (SearchType::Tv, "Some Show", Some("2024"), Some("11/05"), "Some+Show+S2024"),
            (SearchType::Tv, "One Piece", None, Some("1123"), "One+Piece+1123"),
            (SearchType::Tv, "Some Show 720p", Some("2"), Some("1"), "Some+Show++S2+01"),
        ] {
            assert_eq!(url(kind, Some(term), season, ep), Some(format!("{S}{s}")), "{term}");
        }
        assert_eq!(url(SearchType::Music, Some("x"), None, None), None, "no music searches");
        let mut year = q(SearchType::Movie, Some("Your Name"));
        year.year = Some("2016".into());
        assert_eq!(t.search_url(&year), None, "no year in movie searches");
    }

    /// A magnet's size: its first `&xl=` with digits, above 0 and fitting (observed `xl-*`).
    #[test]
    fn sizes_are_prowlarrs() {
        let m = |xl: &str| magnet_size(&format!("magnet:?xt=urn:btih:AA{xl}"));
        assert_eq!(m("&xl=2000"), Some(2000));
        assert_eq!(m("&XL=2000"), Some(2000));
        assert_eq!(m("&xl=111&xl=222"), Some(111));
        assert_eq!(m("&xl=&xl=222"), Some(222));
        for none in ["", "&xl=0", "&xl=-5", "&xl=99999999999999999999", "&amp;xl=3000x"] {
            assert_eq!(m(none), None, "{none}");
        }
        assert_eq!(magnet_size("magnet:?xl=5&xt=x"), None, "`?xl=` is not `&xl=`");
        assert_eq!(size_guess("1080"), 1_395_864_371);
        assert_eq!(size_guess("720"), 734_003_200);
        assert_eq!(size_guess("480"), 367_001_600);
        assert_eq!(size_guess("2160"), 1_073_741_824);
    }

    /// Dates: zones honoured, a wrong day name refused.
    #[test]
    fn dates_are_read_as_net_does() {
        let c = clock();
        assert_eq!(date("Fri, 22 Mar 2024 17:01:23 +0000", &c), Some(Timestamp(1_711_126_883)));
        assert_eq!(date("Fri, 22 Mar 2024 17:01:23 -0500", &c), Some(Timestamp(1_711_126_883 + 5 * 3600)));
        assert_eq!(date("2024-03-22T17:01:23+09:00", &c), Some(Timestamp(1_711_126_883 - 9 * 3600)));
        assert_eq!(date("Mon, 22 Mar 2024 17:01:23 +0000", &c), None);
        assert_eq!(date("soon", &c), None);
    }

    /// An answer: releases per download, in the API's order; a value Prowlarr cannot read left
    /// out with the others kept; `[]` and nothing are no releases.
    #[test]
    fn answers_are_read() {
        let t = subsplease();
        let c = clock();
        let one = r#""A - 01":{"show":"A","episode":"01","release_date":"2024-03-22T17:01:23Z","page":"a","image_url":"/i.jpg","downloads":[{"res":"1080","magnet":"magnet:?xt=urn:btih:AA&xl=5"},{"res":"720","magnet":"magnet:?xt=urn:btih:BB"}]}"#;
        let out = read(&t, format!("{{{one}}}").as_bytes(), "application/json", &c, &[]).expect("read");
        let titles: Vec<&str> = out.releases.iter().map(|r| r.title()).collect();
        assert_eq!(titles, ["[SubsPlease] A - 01 (1080p)", "[SubsPlease] A - 01 (720p)"]);
        let bad = read(
            &t,
            format!(r#"{{"B":{{"show":"B","episode":null,"downloads":[]}},{one}}}"#).as_bytes(),
            "application/json",
            &c,
            &[],
        )
        .expect("the others kept");
        assert_eq!(bad.releases.len(), 2);
        for empty in ["", " \n", "[]", "{}"] {
            assert_eq!(
                read(&t, empty.as_bytes(), "application/json", &c, &[]).expect(empty).releases.len(),
                0,
                "{empty:?}"
            );
        }
        for failing in ["[ ]", "[]\n", "null", "42"] {
            assert!(read(&t, failing.as_bytes(), "application/json", &c, &[]).is_err(), "{failing:?}");
        }
    }
}
