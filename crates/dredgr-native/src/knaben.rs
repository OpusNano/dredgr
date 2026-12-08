//! Knaben, whose protocol Prowlarr 2.7.0.5723's `Indexers/Definitions/Knaben.cs` speaks
//! (read as data, the custom-code rule); a public meta-search engine, no login. Checked against
//! Prowlarr in the mock: goldens `native/knaben.json` and `knaben-clock.json` (`cargo xt compare
//! native knaben`), replayed by `compare_native::replay` (the API at its own name through
//! a proxy).
//!
//! - Search: `POST https://api.knaben.org/v1` whatever address the indexer has (the address is
//!   only the site's: Prowlarr's too), `Accept` and `Content-Type: application/json`, an
//!   indented JSON body: `order_by` `date`, `order_direction` `desc`, `from` 0, `size` 100,
//!   `hide_unsafe` true, then for a term `search_type` `100%`, `search_field` `title`, `query`
//!   (the term cleaned and trimmed, a TV search's `S01E02` added), then the site's `categories`
//!   asked for. One page: a search past it asks nothing (`pages: false`).
//! - Answer: 200 with a JSON content type, `{"hits": [..]}` read as System.Text.Json reads it
//!   (keys without case, trailing commas, no text for a number); hits without seeders dropped;
//!   the details page the GUID, the file and the magnet links as given, peers the site's plus
//!   seeders; a date without an offset read at +01:00; free, as Prowlarr writes every hit.

use std::fmt;
use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::date::{Clock, FixedZone, Timestamp};
use dredgr_engine::definition::Privacy;
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};
use serde::de::{Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};

use crate::btn::push_json_string;
use crate::strict::{Strict, key};
use crate::{Rows, Spec, term};

pub const SPEC: Spec = Spec {
    id: "knaben",
    name: "Knaben",
    implementation: "Knaben",
    description: "Knaben is a Public torrent meta-search engine",
    language: "en-US",
    links: &["https://knaben.org/"],
    legacy: &["https://knaben.eu/"],
    privacy: Privacy::Public,
    settings: &[],
    compared_with: "3.1.0.5799",
    declared: &[
        "native-5xx-asked-again",
        "native-add-empty",
        "rows-left-out",
        "knaben-dates",
        "knaben-relative-link",
        "knaben-peers",
    ],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Least time between two requests: Prowlarr's default (Knaben sets none of its own).
pub const SPACING: Duration = Duration::from_secs(2);

/// The API every search asks, whatever the indexer's address (Prowlarr's, fixed).
pub const API: &str = "https://api.knaben.org/v1";

/// Times a search's request is asked when it fails with a 5xx.
const ASKS_5XX: u32 = 3;

/// Redirects followed for one request, as the other trackers' clients allow.
const MAX_REDIRECTS: u32 = 5;

/// What one search asks for and the caps offer.
const PAGE: u32 = 100;

/// The site's categories: its id, the standard category, its name, in Prowlarr's order; each
/// also offered as its custom category.
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("1000000", 3000, "Audio"),
    ("1001000", 3010, "MP3"),
    ("1002000", 3040, "Lossless"),
    ("1003000", 3030, "Audiobook"),
    ("1004000", 3020, "Audio Video"),
    ("1005000", 3050, "Radio"),
    ("1006000", 3050, "Audio Other"),
    ("2000000", 5000, "TV"),
    ("2001000", 5040, "TV HD"),
    ("2002000", 5030, "TV SD"),
    ("2003000", 5045, "TV UHD"),
    ("2004000", 5080, "Documentary"),
    ("2005000", 5020, "TV Foreign"),
    ("2006000", 5060, "Sport"),
    ("2007000", 5050, "Cartoon"),
    ("2008000", 5050, "TV Other"),
    ("3000000", 2000, "Movies"),
    ("3001000", 2040, "Movies HD"),
    ("3002000", 2030, "Movies SD"),
    ("3003000", 2045, "Movies UHD"),
    ("3004000", 2070, "Movies DVD"),
    ("3005000", 2010, "Movies Foreign"),
    ("3006000", 2010, "Movies Bollywood"),
    ("3007000", 2060, "Movies 3D"),
    ("3008000", 2020, "Movies Other"),
    ("4000000", 4000, "PC"),
    ("4001000", 4050, "Games"),
    ("4002000", 4010, "Software"),
    ("4003000", 4030, "Mac"),
    ("4004000", 4020, "Unix"),
    ("5000000", 6000, "XXX"),
    ("5001000", 6040, "XXX Video"),
    ("5002000", 6060, "XXX ImageSet"),
    ("5003000", 6070, "XXX Games"),
    ("5004000", 6070, "XXX Hentai"),
    ("5005000", 6070, "XXX Other"),
    ("6000000", 5070, "Anime"),
    ("6001000", 5070, "Anime Subbed"),
    ("6002000", 5070, "Anime Dubbed"),
    ("6003000", 5070, "Anime Dual audio"),
    ("6004000", 5070, "Anime Raw"),
    ("6005000", 3020, "Music Video"),
    ("6006000", 7050, "Literature"),
    ("6007000", 3050, "Music"),
    ("6008000", 5070, "Anime non-english translated"),
    ("7000000", 1000, "Console"),
    ("7001000", 1180, "PS4"),
    ("7002000", 1080, "PS3"),
    ("7003000", 1080, "PS2"),
    ("7004000", 1080, "PS1"),
    ("7005000", 1120, "PS Vita"),
    ("7006000", 1020, "PSP"),
    ("7007000", 1050, "Xbox 360"),
    ("7008000", 1040, "Xbox"),
    ("7009000", 1010, "Switch"),
    ("7010000", 1010, "NDS"),
    ("7011000", 1030, "Wii"),
    ("7012000", 1130, "WiiU"),
    ("7013000", 1110, "3DS"),
    ("7014000", 1030, "GameCube"),
    ("7015000", 1090, "Other"),
    ("8000000", 4040, "Mobile"),
    ("8001000", 4070, "Android"),
    ("8002000", 4060, "IOS"),
    ("8003000", 4040, "PC Other"),
    ("9000000", 7000, "Books"),
    ("9001000", 7020, "EBooks"),
    ("9002000", 7030, "Comics"),
    ("9003000", 7010, "Magazines"),
    ("9004000", 7040, "Technical"),
    ("9005000", 7050, "Books Other"),
    ("10000000", 8000, "Other"),
    ("10001000", 8010, "Other Misc"),
];

#[derive(Debug)]
pub struct Knaben {
    pub(crate) base: String,
    pub(crate) caps: Caps,
}

impl Knaben {
    pub(crate) fn new<'s>(base: String, _get: impl Fn(&str) -> &'s str) -> Knaben {
        let mappings = CATEGORIES
            .iter()
            .map(|&(tracker, standard, desc)| Mapping {
                tracker: tracker.to_string(),
                standard,
                custom: Some(custom_id(tracker)),
                desc: Some(desc.to_string()),
                default: false,
            })
            .collect();
        let caps = Caps {
            limits: Some((PAGE, PAGE)),
            search: Mode { params: vec!["q"] },
            tv: Mode { params: vec!["q", "season", "ep"] },
            movie: Mode { params: vec!["q"] },
            music: Mode { params: vec!["q"] },
            book: Mode { params: vec!["q"] },
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        Knaben { base, caps }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        Vec::new()
    }

    /// The term the API is asked for: cleaned, a TV search's episode added, trimmed.
    fn term(q: &Query) -> String {
        let words = term::sanitized(q.q.as_deref().unwrap_or(""));
        match q.kind {
            SearchType::Tv => format!("{words} {}", crate::avistaz::episode_term(q, false)).trim().to_string(),
            _ => words.trim().to_string(),
        }
    }

    /// The search's body; none when the site is not asked (a mode or parameter the caps lack,
    /// a page past the first).
    pub fn search_body(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        let term = Self::term(q);
        let mut out = String::from(
            "{\n  \"order_by\": \"date\",\n  \"order_direction\": \"desc\",\n  \"from\": 0,\n  \"size\": 100,\n  \"hide_unsafe\": true",
        );
        if !term.is_empty() {
            out.push_str(",\n  \"search_type\": \"100%\",\n  \"search_field\": \"title\",\n  \"query\": ");
            push_json_string(&mut out, &term);
        }
        let categories = self.caps.map.tracker_categories(&q.categories);
        if !categories.is_empty() {
            out.push_str(",\n  \"categories\": [");
            for (i, c) in categories.iter().enumerate() {
                out.push_str(if i == 0 { "\n    " } else { ",\n    " });
                out.push_str(c);
            }
            out.push_str("\n  ]");
        }
        out.push_str("\n}");
        Some(out)
    }

    pub(crate) fn search<'a>(&'a self, query: &Query, clock: Clock<'a>) -> SearchRun<'a> {
        let body = self.search_body(query);
        let state = if body.is_some() { State::Ask } else { State::Done };
        SearchRun {
            t: self,
            body: body.unwrap_or_default(),
            url: API.to_string(),
            method: Method::Post,
            hops: 0,
            asked: 0,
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

/// A Knaben search in progress.
pub struct SearchRun<'a> {
    t: &'a Knaben,
    body: String,
    /// Where the next request goes and how: the API, then a redirect's target.
    url: String,
    method: Method,
    hops: u32,
    /// Times the current request was asked.
    asked: u32,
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
                self.asked += 1;
                let mut headers = vec![("Accept".into(), "application/json".into())];
                let body = (self.method == Method::Post).then(|| {
                    headers.push(("Content-Type".into(), "application/json".into()));
                    self.body.clone()
                });
                Step::Request(Request { method: self.method, url: self.url.clone(), headers, body })
            }
            State::Done => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::Wait => panic!("Knaben: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert_eq!(self.state, State::Wait, "Knaben: an answer nobody asked for");
        self.state = State::Done;
        // Redirects followed as .NET's client follows them: 301, 302 and 303 with a GET and no
        // body (observed `redirect-away`), 307 and 308 as asked.
        if let (301..=303 | 307 | 308, Some(location)) =
            (resp.status, resp.header("location").map(str::trim).filter(|l| !l.is_empty()))
            && self.hops < MAX_REDIRECTS
        {
            self.hops += 1;
            self.asked = 0;
            self.url = dredgr_engine::release::resolve_url(&self.url, location);
            if resp.status <= 303 {
                self.method = Method::Get;
            }
            self.state = State::Ask;
            return;
        }
        // A 5xx asked three times in all, as Prowlarr's client asks it (observed `e500`, `e503`;
        // the engine asks again only what is safe to repeat, and this is a POST).
        if (500..=599).contains(&resp.status) && self.asked < ASKS_5XX {
            self.state = State::Ask;
            return;
        }
        self.result = Some(match resp.status {
            200 => match resp.header("content-type") {
                Some(ct) if crate::names_json(ct) => read(self.t, &resp.body, &self.clock, &self.categories),
                ct => {
                    Err(SearchError::Response(format!("Knaben answered {}, not JSON", ct.unwrap_or("no content type"))))
                }
            },
            s => Err(SearchError::Status(s)),
        });
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// The answer's hits, in the API's order.
fn read(t: &Knaben, body: &[u8], clock: &Clock<'_>, requested: &[u32]) -> Result<Outcome, SearchError> {
    let answer: Answer = crate::strict::from_slice_trailing(body)
        .map_err(|e| SearchError::Response(format!("Knaben's answer is not JSON as expected: {e}")))?;
    let hits = answer.0.unwrap_or_default();
    let mut releases = Releases::default();
    releases.reserve(hits.len(), 160);
    let mut tally = Rows::default();
    for h in hits {
        let Some(release) = tally.count(release(t, h, clock))? else { continue };
        if let Some((release, peers)) = release
            && dredgr_engine::categories::wanted(&release.categories, requested)
        {
            releases.push_with_peers(&release, Some(peers));
        }
    }
    // A GUID twice: the first kept (observed `shapes`: two hits of one details page).
    releases.dedup_by_guid();
    tally.end(releases)
}

/// A hit as a release with its peers; none for a hit without seeders (Prowlarr's filter), an
/// error for one Prowlarr cannot read.
fn release(
    t: &Knaben,
    h: Result<Option<Hit>, String>,
    clock: &Clock<'_>,
) -> Result<Option<(Release, u64)>, SearchError> {
    let h = h.map_err(SearchError::Row)?.ok_or_else(|| SearchError::Row("a hit that is null".into()))?;
    // Without seeders (Prowlarr's filter) or a title (dropped by Prowlarr's search, observed
    // `title-null`, `title-missing`): no release.
    if h.seeders <= 0 || h.title.as_deref().is_none_or(str::is_empty) {
        return Ok(None);
    }
    let published = date(h.date.as_deref().unwrap_or(""), clock)
        .ok_or_else(|| SearchError::Row(format!("a date that is not one: {:?}", h.date.as_deref().unwrap_or(""))))?;
    let mut categories = Vec::new();
    for c in h.categories.unwrap_or_default() {
        t.caps.map.add_release_categories(&c.to_string(), &mut categories, 0);
    }
    // No category known: dropped, as Prowlarr drops it (observed `shapes`, `cats`).
    if categories.is_empty() {
        return Ok(None);
    }
    let blank = |s: Option<String>| s.filter(|s| !s.trim().is_empty());
    // A link as written, or read against the API's address when not absolute (Prowlarr's API
    // fails the whole search on it: EXPLAINED knaben-relative-link).
    let link = |s: Option<String>| {
        blank(s).map(|l| if l.contains(':') { l } else { dredgr_engine::release::resolve_url(API, l.trim()) })
    };
    // A blank details page is no GUID: the file link is then (observed `details-empty`, whose
    // empty page Prowlarr still writes).
    let guid = h.details.clone().filter(|d| !d.is_empty());
    let seeders = u64::try_from(h.seeders).unwrap_or(0);
    let peers = i64::from(h.peers) + h.seeders;
    let release = Release {
        title: h.title.unwrap_or_default(),
        guid,
        details: h.details,
        download: link(h.link),
        magnet: link(h.magnet),
        infohash: h.hash,
        categories,
        size: Some(h.bytes),
        seeders: Some(seeders),
        leechers: u64::try_from(i64::from(h.peers)).ok(),
        published,
        download_volume_factor: Some(0.0),
        upload_volume_factor: Some(1.0),
        ..Release::default()
    };
    Ok(Some((release, u64::try_from(peers).unwrap_or(0))))
}

/// A hit's date as Prowlarr reads it: `+01:00` added when it ends in no `±hh:mm` offset, then
/// read as .NET's `DateTime.Parse` reads it (observed `date-space`, `date-day`, `date-rfc`,
/// `date-us`). A date that ends in a zone of its own, `Z` or `±hhmm`, is read in it, where
/// Prowlarr adds `+01:00` after it and fails the search (EXPLAINED knaben-dates).
fn date(text: &str, clock: &Clock<'_>) -> Option<Timestamp> {
    let b = text.as_bytes();
    let offset_at = |len: usize, colon: Option<usize>| {
        b.len() > len
            && matches!(b[b.len() - len - 1], b'+' | b'-')
            && b[b.len() - len..]
                .iter()
                .enumerate()
                .all(|(i, c)| if Some(i) == colon { *c == b':' } else { c.is_ascii_digit() })
    };
    if offset_at(5, Some(2)) || (b.len() > 8 && b.ends_with(b"Z") && b[b.len() - 2].is_ascii_digit()) {
        term::date(text, clock)
    } else if offset_at(4, None) && b.len() > 10 {
        term::date(&format!("{}:{}", &text[..text.len() - 2], &text[text.len() - 2..]), clock)
    } else {
        // Read at +01:00: the same as the offset added, for dates .NET reads with it after a
        // date alone too (`2024-03-22+01:00`, observed `date-day`).
        static CET: FixedZone = FixedZone(3600);
        term::date(text, &Clock { now: clock.now, zone: &CET })
    }
}

/// The answer: its hits (each an object, or null), or none.
struct Answer(Option<Vec<Result<Option<Hit>, String>>>);

/// A hit's fields as Prowlarr's `KnabenRelease` holds them.
#[derive(Default)]
struct Hit {
    title: Option<String>,
    categories: Option<Vec<i32>>,
    hash: Option<String>,
    details: Option<String>,
    link: Option<String>,
    magnet: Option<String>,
    bytes: i64,
    seeders: i64,
    peers: i32,
    date: Option<String>,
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
                let mut hits = None;
                while let Some(k) = key(&mut a)? {
                    if k == "hits" {
                        hits = a.next_value::<Hits>()?.0;
                    } else {
                        a.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(Answer(hits))
            }
        }
        d.deserialize_any(V)
    }
}

/// The list of hits, or null; anything else fails. Each hit is read on its own: one Prowlarr
/// cannot read is an `Err` in the list, not a failed answer.
struct Hits(Option<Vec<Result<Option<Hit>, String>>>);

impl<'de> serde::Deserialize<'de> for Hits {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Hits;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a list of hits")
            }
            fn visit_unit<E>(self) -> Result<Hits, E> {
                Ok(Hits(None))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Hits, A::Error> {
                let mut out = Vec::new();
                while let Some(v) = a.next_element::<serde_json::Value>()? {
                    out.push(<MaybeHit as serde::Deserialize>::deserialize(v).map(|h| h.0).map_err(|e| e.to_string()));
                }
                Ok(Hits(Some(out)))
            }
        }
        d.deserialize_any(V)
    }
}

/// A hit, or null; anything else fails.
struct MaybeHit(Option<Hit>);

impl<'de> serde::Deserialize<'de> for MaybeHit {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = MaybeHit;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a hit")
            }
            fn visit_unit<E>(self) -> Result<MaybeHit, E> {
                Ok(MaybeHit(None))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<MaybeHit, A::Error> {
                let mut h = Hit::default();
                while let Some(k) = key(&mut a)? {
                    match k.as_str() {
                        "title" => h.title = a.next_value::<Strict>()?.text(&k)?,
                        "hash" => h.hash = a.next_value::<Strict>()?.text(&k)?,
                        "details" => h.details = a.next_value::<Strict>()?.text(&k)?,
                        "link" => h.link = a.next_value::<Strict>()?.text(&k)?,
                        "magneturl" => h.magnet = a.next_value::<Strict>()?.text(&k)?,
                        "date" => h.date = a.next_value::<Strict>()?.text(&k)?,
                        "bytes" => h.bytes = a.next_value::<Strict>()?.int64(&k)?,
                        "seeders" => h.seeders = i64::from(a.next_value::<Strict>()?.int32(&k)?),
                        "peers" => h.peers = a.next_value::<Strict>()?.int32(&k)?,
                        // Null is no list Prowlarr can read (observed `cats-null`); missing is none.
                        "categoryid" => {
                            h.categories = Some(
                                a.next_value::<Ints>()?
                                    .0
                                    .ok_or_else(|| serde::de::Error::custom("`categoryId` is null"))?,
                            )
                        }
                        _ => {
                            a.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(MaybeHit(Some(h)))
            }
        }
        d.deserialize_any(V)
    }
}

/// A list of 32-bit whole numbers, or null.
struct Ints(Option<Vec<i32>>);

impl<'de> serde::Deserialize<'de> for Ints {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Ints;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a list of numbers")
            }
            fn visit_unit<E>(self) -> Result<Ints, E> {
                Ok(Ints(None))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Ints, A::Error> {
                let mut out = Vec::new();
                while let Some(n) = a.next_element::<Strict>()? {
                    out.push(n.int32("categoryId")?);
                }
                Ok(Ints(Some(out)))
            }
        }
        d.deserialize_any(V)
    }
}

#[cfg(test)]
mod tests {
    use dredgr_engine::search::{Query, SearchType};

    use super::*;

    static UTC: FixedZone = FixedZone(0);

    fn knaben() -> Knaben {
        Knaben::new("https://knaben.org/".into(), |_| "")
    }

    fn clock() -> Clock<'static> {
        Clock { now: Timestamp(1_800_000_000), zone: &UTC }
    }

    fn query(body: &str) -> Option<String> {
        let v: serde_json::Value = serde_json::from_str(body).expect("JSON");
        v.get("query").and_then(|q| q.as_str()).map(str::to_string)
    }

    /// The searches as Prowlarr sends them (observed `modes-*`, `cats`).
    #[test]
    fn searches_are_prowlarrs() {
        let t = knaben();
        let rss = t.search_body(&Query { kind: SearchType::Search, ..Query::default() }).expect("asked");
        assert_eq!(
            rss,
            "{\n  \"order_by\": \"date\",\n  \"order_direction\": \"desc\",\n  \"from\": 0,\n  \"size\": 100,\n  \"hide_unsafe\": true\n}"
        );
        let tv = |q: Option<&str>, season: Option<&str>, ep: Option<&str>| {
            let body = t
                .search_body(&Query {
                    kind: SearchType::Tv,
                    q: q.map(str::to_string),
                    season: season.map(str::to_string),
                    ep: ep.map(str::to_string),
                    ..Query::default()
                })
                .expect("asked");
            query(&body)
        };
        assert_eq!(tv(Some("Some Show"), Some("2"), Some("5")).as_deref(), Some("Some Show S02E05"));
        assert_eq!(tv(Some("Some Show"), Some("2024"), Some("11/05")).as_deref(), Some("Some Show 2024.11.05"));
        assert_eq!(tv(None, Some("3"), None).as_deref(), Some("S03"));
        assert_eq!(tv(None, None, Some("3")), None, "an episode without a season is no term");
        let basic = |q: &str| {
            query(
                &t.search_body(&Query { kind: SearchType::Search, q: Some(q.into()), ..Query::default() })
                    .expect("asked"),
            )
        };
        assert_eq!(
            basic("Café & co +1 \"quoted\" a’b–c 100% (x) [y] <z> \\ /").as_deref(),
            Some("Café  co +1 quoted a'b-c 100% (x) [y] z  /")
        );
        assert_eq!(basic("  lead  and   trail  ").as_deref(), Some("lead  and   trail"));
        assert_eq!(basic("   "), None);
        let cats = |c: &[u32]| {
            let body = t
                .search_body(&Query { kind: SearchType::Search, categories: c.to_vec(), ..Query::default() })
                .expect("asked");
            let v: serde_json::Value = serde_json::from_str(&body).expect("JSON");
            v.get("categories")
                .map(|c| c.as_array().expect("list").iter().map(|n| n.as_u64().expect("number")).collect::<Vec<_>>())
        };
        assert_eq!(cats(&[2040]), Some(vec![3_001_000]));
        assert_eq!(cats(&[1080]), Some(vec![7_002_000, 7_003_000, 7_004_000]));
        assert_eq!(cats(&[2_102_000]), Some(vec![2_002_000]), "a custom category");
        assert_eq!(
            t.search_body(&Query { kind: SearchType::Search, categories: vec![9999], ..Query::default() }),
            None,
            "no category known: not asked"
        );
        let year =
            Query { kind: SearchType::Movie, q: Some("Dune".into()), year: Some("2024".into()), ..Query::default() };
        assert_eq!(t.search_body(&year), None, "no year in movie searches");
    }

    /// Hits: without seeders dropped, peers the site's plus seeders, categories with their
    /// custom ones, links as given; one Prowlarr cannot read left out with the others kept.
    #[test]
    fn answers_are_read() {
        let t = knaben();
        let c = clock();
        let hit = r#"{"title":"A","categoryId":[3001000,99],"hash":"AB","details":"https://x.example/1","link":"https://x.example/1.torrent","magnetUrl":" ","bytes":5,"seeders":3,"peers":2,"date":"2024-03-22T17:01:23"}"#;
        let out = read(
            &t,
            format!(r#"{{"hits":[{hit},{{"title":"dead","seeders":0}},{{"title":"bad","seeders":null}}]}}"#).as_bytes(),
            &c,
            &[],
        )
        .expect("read");
        assert_eq!(out.releases.len(), 1);
        let peers = out.releases.get(0).expect("one").peers();
        let r = out.releases.get(0).expect("one").to_owned();
        assert_eq!(
            (r.title.as_str(), r.guid.as_deref(), r.download.as_deref(), r.magnet.as_deref()),
            ("A", Some("https://x.example/1"), Some("https://x.example/1.torrent"), None)
        );
        assert_eq!((r.seeders, peers, r.size), (Some(3), Some(5), Some(5)));
        assert_eq!(r.categories, [2040, 1_101_000 + 2_000_000], "the custom category after the standard one; 99 none");
        assert_eq!(r.published, Timestamp(1_711_126_883 - 3600), "no offset: +01:00");
        assert!(out.unread.is_some(), "the null count left out");
        for empty in ["{}", "null", r#"{"hits":null}"#, r#"{"hits":[]}"#] {
            assert_eq!(read(&t, empty.as_bytes(), &c, &[]).expect(empty).releases.len(), 0, "{empty:?}");
        }
        for failing in ["", "[]", r#"{"hits":{}}"#, "<html>"] {
            assert!(read(&t, failing.as_bytes(), &c, &[]).is_err(), "{failing:?}");
        }
    }

    /// Dates: `+01:00` added where no `±hh:mm` ends the text.
    #[test]
    fn dates_are_prowlarrs() {
        let c = clock();
        assert_eq!(date("2024-03-22T17:01:23+00:00", &c), Some(Timestamp(1_711_126_883)));
        assert_eq!(date("2024-03-22T17:01:23-05:00", &c), Some(Timestamp(1_711_126_883 + 5 * 3600)));
        assert_eq!(date("2024-03-22T17:01:23", &c), Some(Timestamp(1_711_126_883 - 3600)));
        assert_eq!(date("2024-03-22 17:01:23", &c), Some(Timestamp(1_711_126_883 - 3600)));
        assert_eq!(date("2024-03-22", &c), Some(Timestamp(1_711_065_600 - 3600)));
        assert_eq!(date("soon", &c), None);
        assert_eq!(date("", &c), None);
        // Their own zones read (EXPLAINED knaben-dates).
        assert_eq!(date("2024-03-22T17:01:23Z", &c), Some(Timestamp(1_711_126_883)));
        assert_eq!(date("2024-03-22T17:01:23+0200", &c), Some(Timestamp(1_711_126_883 - 7200)));
    }

    /// A redirect followed with a GET for 301 to 303 (observed `redirect-away`), as asked for
    /// 307 and 308.
    #[test]
    fn redirects_are_followed_as_net_does() {
        let t = knaben();
        for (status, method, body) in [(302, Method::Get, false), (307, Method::Post, true)] {
            let q = Query { kind: SearchType::Search, ..Query::default() };
            let mut run = t.search(&q, clock());
            assert!(matches!(run.step(), Step::Request(r) if r.method == Method::Post && r.url == API));
            run.feed(Response { status, headers: vec![("Location".into(), "/moved".into())], ..Response::default() });
            match run.step() {
                Step::Request(r) => assert_eq!(
                    (r.method, r.url.as_str(), r.body.is_some()),
                    (method, "https://api.knaben.org/moved", body),
                    "{status}"
                ),
                Step::Done(_) => panic!("{status}: not followed"),
            }
        }
    }
}
