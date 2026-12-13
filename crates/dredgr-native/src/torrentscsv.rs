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

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping};
use dredgr_engine::date::{Clock, Timestamp};
use dredgr_engine::definition::Privacy;
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Outcome, Query, Request, Response, SearchError};
use serde::de::{IgnoredAny, MapAccess};

use crate::single::{self, OneRequest, Urls};
use crate::strict::{self, Strict};
use crate::{Rows, Session, Spec, Tracker, TrackerRun, push_pair, term};

pub const SPEC: Spec = Spec {
    id: "torrentscsv",
    name: "TorrentsCSV",
    implementation: "TorrentsCSV",
    description: "Torrents.csv is a self-hostable open source torrent search engine and database",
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
    ..Spec::DEFAULT
};

/// Least time between two requests: Prowlarr's default (TorrentsCSV sets none of its own).
pub const SPACING: Duration = Duration::from_secs(2);

/// What the caps offer and what the API is asked for.
const PAGE: u32 = 100;

/// The shortest term the API is asked for (Prowlarr's rule, in .NET's UTF-16 units).
const SHORTEST: usize = 3;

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

    /// The term the API is asked for: cleaned, a TV search's episode added, trimmed; none when
    /// shorter than 3 (.NET's length).
    fn term(q: &Query) -> Option<String> {
        let t = term::with_episode(q);
        (t.encode_utf16().count() >= SHORTEST).then_some(t)
    }
}

// Magnets only.
impl Tracker for TorrentsCsv {
    caps_and_base!();
    fn search<'a>(&'a self, session: &'a mut Session, query: &'a Query, clock: Clock<'a>) -> TrackerRun<'a> {
        single::search(self, SPEC.name, session, query, clock)
    }
    // Without RSS its empty search asks nothing: Prowlarr's `TestConnection` then searches `test`.
    fn test_term(&self) -> Option<&'static str> {
        Some("test")
    }
}

impl OneRequest for TorrentsCsv {
    /// The search's request; none when the site is not asked (a mode or parameter the caps
    /// lack, a term too short).
    fn request(&self, q: &Query) -> Option<Request> {
        if self.caps.answers_empty(q) || self.caps.mode(q.kind).params.is_empty() {
            return None;
        }
        let term = Self::term(q)?;
        let mut url = format!("{}/service/search?size={PAGE}", self.base.trim_end_matches('/'));
        push_pair(&mut url, "q", &term);
        Some(single::get(url, "application/json"))
    }
    fn read(&self, resp: Response, _: Urls<'_>, q: &Query, clock: &Clock<'_>) -> Result<Outcome, SearchError> {
        read(self, &resp.body, clock, &q.categories)
    }
}

/// The answer's torrents, newest first (the API's order among equal dates).
fn read(t: &TorrentsCsv, body: &[u8], _clock: &Clock<'_>, requested: &[u32]) -> Result<Outcome, SearchError> {
    let answer: strict::Answer<Torrent> = crate::strict::from_slice_trailing(body)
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

impl strict::Item for Torrent {
    const LIST: &'static str = "torrents";
    const WHAT: &'static str = "a torrent";
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A) -> Result<(), A::Error> {
        let count = |s: Strict, k: &str| -> Result<Option<i32>, A::Error> {
            match s {
                Strict::Null => Ok(None),
                s => s.int32(k).map(Some),
            }
        };
        match k {
            "infohash" => self.infohash = a.next_value::<Strict>()?.text(k)?,
            "name" => self.name = a.next_value::<Strict>()?.text(k)?,
            "size_bytes" => self.size = a.next_value::<Strict>()?.int64(k)?,
            "created_unix" => self.created = a.next_value::<Strict>()?.int64(k)?,
            "seeders" => self.seeders = count(a.next_value::<Strict>()?, k)?,
            "leechers" => self.leechers = count(a.next_value::<Strict>()?, k)?,
            "completed" => self.completed = count(a.next_value::<Strict>()?, k)?,
            _ => {
                a.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}
