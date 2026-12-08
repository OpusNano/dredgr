//! TorrentsCSV, whose protocol Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/TorrentsCSV.cs` speaks (read as data, the custom-code rule); a public
//! search engine over a torrent database, no login, no RSS. Checked against Prowlarr in the
//! mock: goldens `native/torrentscsv.json` and `torrentscsv-clock.json` (`cargo xt compare
//! native torrentscsv`), replayed by `compare_native::replay`.
//!
//! - Search: `GET <base>service/search?size=100&q=<term>`, `Accept: application/json`; the term
//!   cleaned (a TV search's episode added), asked only when it is 3 characters at least (.NET's
//!   length, UTF-16 units): no term, no request (an app's RSS check finds nothing; the test
//!   searches `test`, as Prowlarr's). One page: a search past it asks nothing (`pages: false`).
//!   Redirects followed; any answer but 200 fails.
//! - Answer: `{"torrents": [..]}` read as System.Text.Json reads it (keys without case, trailing
//!   commas, no text for a number) whatever its content type; a null torrent skipped. Each is a
//!   release in Other: the magnet of its info hash the GUID and the link, the site's search for
//!   its name the details page, the creation time its date; free. Newest first.

use std::fmt;
use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping};
use dredgr_engine::date::{Clock, Timestamp};
use dredgr_engine::definition::Privacy;
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};
use serde::de::{Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};

use crate::strict::{Strict, key};
use crate::{Rows, Spec, push_pair, term};

pub const SPEC: Spec = Spec {
    id: "torrentscsv",
    name: "TorrentsCSV",
    implementation: "TorrentsCSV",
    description: "Torrents.csv is a self-hostable open source torrent search engine and database",
    language: "en-US",
    links: &["https://torrents-csv.com/"],
    legacy: &["https://torrents-csv.ml/"],
    privacy: Privacy::Public,
    settings: &[],
    compared_with: "3.1.0.5799",
    declared: &[
        "native-5xx-asked-again",
        "native-add-empty",
        "rows-left-out",
        "torrentscsv-magnet",
        "torrentscsv-negative-count",
        "torrentscsv-peers",
        "torrentscsv-combining-term",
    ],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Least time between two requests: Prowlarr's default (TorrentsCSV sets none of its own).
pub const SPACING: Duration = Duration::from_secs(2);

/// What the caps offer and what the API is asked for.
const PAGE: u32 = 100;

/// The shortest term the API is asked for (Prowlarr's rule, in .NET's UTF-16 units).
const SHORTEST: usize = 3;

/// Redirects followed for one request, as the other trackers' clients allow.
const MAX_REDIRECTS: u32 = 5;

const OTHER: u32 = 8000;

/// .NET's `DateTime` range in Unix seconds: 0001-01-01 to 9999-12-31 23:59:59.
const EARLIEST: i64 = -62_135_596_800;
const LATEST: i64 = 253_402_300_799;

#[derive(Debug)]
pub struct TorrentsCsv {
    pub(crate) base: String,
    pub(crate) caps: Caps,
}

impl TorrentsCsv {
    pub(crate) fn new<'s>(base: String, _get: impl Fn(&str) -> &'s str) -> TorrentsCsv {
        let mappings =
            vec![Mapping { tracker: "1".to_string(), standard: OTHER, custom: None, desc: None, default: false }];
        let caps = Caps {
            limits: Some((PAGE, PAGE)),
            search: Mode { params: vec!["q"] },
            tv: Mode { params: vec!["q", "season", "ep"] },
            movie: Mode { params: vec!["q"] },
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        TorrentsCsv { base, caps }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        Vec::new()
    }

    /// The term the API is asked for: cleaned, a TV search's episode added, trimmed; none when
    /// shorter than 3 (.NET's length).
    fn term(q: &Query) -> Option<String> {
        let words = term::sanitized(q.q.as_deref().unwrap_or(""));
        let t = match q.kind {
            SearchType::Tv => format!("{words} {}", crate::avistaz::episode_term(q, false)).trim().to_string(),
            _ => words.trim().to_string(),
        };
        (t.encode_utf16().count() >= SHORTEST).then_some(t)
    }

    /// The search's address; none when the site is not asked (a mode or parameter the caps
    /// lack, a term too short).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) || self.caps.mode(q.kind).params.is_empty() {
            return None;
        }
        let term = Self::term(q)?;
        let mut url = format!("{}/service/search?size={PAGE}", self.base.trim_end_matches('/'));
        push_pair(&mut url, "q", &term);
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
    t: &'a TorrentsCsv,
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
            State::Wait => panic!("TorrentsCSV: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert_eq!(self.state, State::Wait, "TorrentsCSV: an answer nobody asked for");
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
            200 => read(self.t, &resp.body, &self.clock, &self.categories),
            s => Err(SearchError::Status(s)),
        });
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// The answer's torrents, newest first (the API's order among equal dates).
fn read(t: &TorrentsCsv, body: &[u8], _clock: &Clock<'_>, requested: &[u32]) -> Result<Outcome, SearchError> {
    let answer: Answer = crate::strict::from_slice_trailing(body)
        .map_err(|e| SearchError::Response(format!("TorrentsCSV's answer is not JSON as expected: {e}")))?;
    let torrents = answer.0.ok_or_else(|| SearchError::Response("TorrentsCSV's answer has no torrents".into()))?;
    let mut tally = Rows::default();
    let mut found: Vec<(Release, u64)> = Vec::with_capacity(torrents.len());
    for h in torrents {
        let Some(release) = tally.count(release(t, h))? else { continue };
        if let Some(release) = release
            && dredgr_engine::categories::wanted(&release.0.categories, requested)
        {
            found.push(release);
        }
    }
    // Newest first, a stable sort as .NET's `OrderByDescending`.
    found.sort_by_key(|r| std::cmp::Reverse(r.0.published));
    let mut releases = Releases::default();
    releases.reserve(found.len(), 160);
    for (r, peers) in &found {
        releases.push_with_peers(r, Some(*peers));
    }
    // A GUID twice (one info hash): the first kept.
    releases.dedup_by_guid();
    tally.end(releases)
}

/// A torrent as a release with its peers; none for a null torrent or one without a name, an
/// error for one Prowlarr cannot read.
fn release(t: &TorrentsCsv, h: Result<Option<Torrent>, String>) -> Result<Option<(Release, u64)>, SearchError> {
    let Some(h) = h.map_err(SearchError::Row)? else { return Ok(None) };
    if !(EARLIEST..=LATEST).contains(&h.created) {
        return Err(SearchError::Row(format!("a creation time out of .NET's range: {}", h.created)));
    }
    // A name null, empty or blank: no release (Prowlarr's search drops it, observed `shapes`).
    let Some(title) = h.name.filter(|n| !n.trim().is_empty()) else { return Ok(None) };
    let base = t.base.trim_end_matches('/');
    // The magnet of the info hash, the release's link (Prowlarr writes none: EXPLAINED
    // torrentscsv-magnet); no hash, no link.
    let magnet = h.infohash.as_deref().map(str::trim).filter(|h| !h.is_empty()).map(|hash| {
        let mut m = String::new();
        dredgr_engine::release::push_magnet(hash, &title, &mut m);
        m
    });
    let seeders = i64::from(h.seeders.unwrap_or(0));
    let leechers = i64::from(h.leechers.unwrap_or(0));
    let release = Release {
        guid: Some(format!("magnet:?xt=urn:btih:{}", h.infohash.as_deref().unwrap_or(""))),
        // The site's search for the name, as written (Prowlarr's: no details page).
        details: Some(format!("{base}/search?q={title}")),
        magnet,
        infohash: h.infohash,
        categories: vec![OTHER],
        size: Some(h.size),
        // A count below zero written as 0 (EXPLAINED torrentscsv-negative-count).
        grabs: Some(u64::try_from(h.completed.unwrap_or(0)).unwrap_or(0)),
        seeders: Some(u64::try_from(seeders).unwrap_or(0)),
        leechers: Some(u64::try_from(leechers).unwrap_or(0)),
        published: Timestamp(h.created),
        download_volume_factor: Some(0.0),
        upload_volume_factor: Some(1.0),
        title,
        ..Release::default()
    };
    // The peers the site's sum, past 32 bits too (EXPLAINED torrentscsv-peers).
    Ok(Some((release, u64::try_from(seeders + leechers).unwrap_or(0))))
}

/// The answer: its torrents (each an object, or null), or none.
struct Answer(Option<Vec<Result<Option<Torrent>, String>>>);

/// A torrent's fields as Prowlarr's `TorrentsCSVTorrent` holds them.
#[derive(Default)]
struct Torrent {
    infohash: Option<String>,
    name: Option<String>,
    size: i64,
    created: i64,
    seeders: Option<i32>,
    leechers: Option<i32>,
    completed: Option<i32>,
}

impl<'de> serde::Deserialize<'de> for Answer {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Answer;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("the API's answer")
            }
            fn visit_unit<E>(self) -> Result<Answer, E> {
                Ok(Answer(None))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Answer, A::Error> {
                let mut torrents = None;
                while let Some(k) = key(&mut a)? {
                    if k == "torrents" {
                        torrents = a.next_value::<Torrents>()?.0;
                    } else {
                        a.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(Answer(torrents))
            }
        }
        d.deserialize_any(V)
    }
}

/// The list of torrents, or null; anything else fails.
struct Torrents(Option<Vec<Result<Option<Torrent>, String>>>);

impl<'de> serde::Deserialize<'de> for Torrents {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Torrents;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a list of torrents")
            }
            fn visit_unit<E>(self) -> Result<Torrents, E> {
                Ok(Torrents(None))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Torrents, A::Error> {
                let mut out = Vec::new();
                // Each torrent read on its own: one Prowlarr cannot read is left out, not the answer.
                while let Some(v) = a.next_element::<serde_json::Value>()? {
                    out.push(
                        <MaybeTorrent as serde::Deserialize>::deserialize(v).map(|h| h.0).map_err(|e| e.to_string()),
                    );
                }
                Ok(Torrents(Some(out)))
            }
        }
        d.deserialize_any(V)
    }
}

/// A torrent, or null; anything else fails.
struct MaybeTorrent(Option<Torrent>);

impl<'de> serde::Deserialize<'de> for MaybeTorrent {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = MaybeTorrent;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a torrent")
            }
            fn visit_unit<E>(self) -> Result<MaybeTorrent, E> {
                Ok(MaybeTorrent(None))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<MaybeTorrent, A::Error> {
                let mut h = Torrent::default();
                let count = |s: Strict, k: &str| -> Result<Option<i32>, A::Error> {
                    match s {
                        Strict::Null => Ok(None),
                        s => s.int32(k).map(Some),
                    }
                };
                while let Some(k) = key(&mut a)? {
                    match k.as_str() {
                        "infohash" => h.infohash = a.next_value::<Strict>()?.text(&k)?,
                        "name" => h.name = a.next_value::<Strict>()?.text(&k)?,
                        "size_bytes" => h.size = a.next_value::<Strict>()?.int64(&k)?,
                        "created_unix" => h.created = a.next_value::<Strict>()?.int64(&k)?,
                        "seeders" => h.seeders = count(a.next_value::<Strict>()?, &k)?,
                        "leechers" => h.leechers = count(a.next_value::<Strict>()?, &k)?,
                        "completed" => h.completed = count(a.next_value::<Strict>()?, &k)?,
                        _ => {
                            a.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(MaybeTorrent(Some(h)))
            }
        }
        d.deserialize_any(V)
    }
}

#[cfg(test)]
mod tests {
    use dredgr_engine::date::FixedZone;
    use dredgr_engine::search::{Query, SearchType};

    use super::*;

    static UTC: FixedZone = FixedZone(0);

    fn csv() -> TorrentsCsv {
        TorrentsCsv::new("https://torrents-csv.com/".into(), |_| "")
    }

    fn clock() -> Clock<'static> {
        Clock { now: Timestamp(1_800_000_000), zone: &UTC }
    }

    const S: &str = "https://torrents-csv.com/service/search?size=100&q=";

    /// The searches as Prowlarr sends them (observed `modes-*`).
    #[test]
    fn searches_are_prowlarrs() {
        let t = csv();
        let url = |kind, term: Option<&str>, season: Option<&str>, ep: Option<&str>| {
            t.search_url(&Query {
                kind,
                q: term.map(str::to_string),
                season: season.map(str::to_string),
                ep: ep.map(str::to_string),
                ..Query::default()
            })
        };
        assert_eq!(url(SearchType::Search, None, None, None), None, "no RSS");
        for short in ["ab", "  ab  ", "日本", "😀a", "   "] {
            assert_eq!(url(SearchType::Search, Some(short), None, None), None, "{short:?}");
        }
        for (kind, term, season, ep, q) in [
            (SearchType::Search, "abc", None, None, "abc"),
            (SearchType::Search, "日本語", None, None, "%E6%97%A5%E6%9C%AC%E8%AA%9E"),
            (SearchType::Tv, "Some Show", Some("2"), Some("5"), "Some+Show+S02E05"),
            (SearchType::Tv, "", Some("3"), None, "S03"),
            (SearchType::Tv, "Ab", Some("1"), None, "Ab+S01"),
            // Three code points, two letters once composed (EXPLAINED torrentscsv-combining-term).
            (SearchType::Search, "e\u{301}a", None, None, "e%CC%81a"),
            (SearchType::Tv, "Some Show", None, Some("7"), "Some+Show"),
        ] {
            assert_eq!(url(kind, Some(term), season, ep), Some(format!("{S}{q}")), "{term}");
        }
        assert_eq!(url(SearchType::Music, Some("Some Album"), None, None), None, "no music searches");
        let year =
            Query { kind: SearchType::Movie, q: Some("Dune".into()), year: Some("2024".into()), ..Query::default() };
        assert_eq!(t.search_url(&year), None, "no year in movie searches");
    }

    /// Torrents: newest first, a null one skipped, one Prowlarr cannot read left out with the
    /// others kept; the magnet of the hash the GUID; peers the sum.
    #[test]
    fn answers_are_read() {
        let t = csv();
        let c = clock();
        let a = r#"{"infohash":"ab","name":"Old","size_bytes":5,"created_unix":100,"seeders":3,"leechers":2,"completed":9}"#;
        let b = r#"{"infohash":"cd","name":"New","size_bytes":6,"created_unix":200}"#;
        let out =
            read(&t, format!(r#"{{"torrents":[{a},null,{b},{{"name":"bad","seeders":"one"}}]}}"#).as_bytes(), &c, &[])
                .expect("read");
        let titles: Vec<&str> = out.releases.iter().map(|r| r.title()).collect();
        assert_eq!(titles, ["New", "Old"]);
        let old = out.releases.get(1).expect("two");
        assert_eq!(
            (old.guid(), old.details(), old.peers()),
            (Some("magnet:?xt=urn:btih:ab"), Some("https://torrents-csv.com/search?q=Old"), Some(5))
        );
        assert!(
            old.magnet().is_some_and(|m| m.starts_with("magnet:?xt=urn:btih:AB&dn=Old&tr=")),
            "the hash's magnet the link: {:?}",
            old.magnet()
        );
        let none =
            read(&t, br#"{"torrents":[{"infohash":" ","name":"No Hash","size_bytes":1,"created_unix":1}]}"#, &c, &[])
                .expect("read");
        assert_eq!(none.releases.get(0).expect("one").magnet(), None, "no hash, no link");
        assert!(out.unread.is_some(), "the text count left out");
        assert_eq!(read(&t, br#"{"torrents":[]}"#, &c, &[]).expect("none").releases.len(), 0);
        for failing in ["", "{}", "null", r#"{"torrents":null}"#, r#"{"torrents":{}}"#, "[]", "<html>"] {
            assert!(read(&t, failing.as_bytes(), &c, &[]).is_err(), "{failing:?}");
        }
    }
}
