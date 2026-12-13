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

use dredgr_engine::date::{Clock, FixedZone, Timestamp};
use dredgr_engine::definition::Privacy;
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError};
use serde::de::{Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};

use crate::btn::push_json_string;
use crate::single::{self, OneRequest, Urls};
use crate::strict::{self, Strict};
use crate::{Rows, Session, Spec, Tracker, TrackerRun, term};

pub const SPEC: Spec = Spec {
    id: "knaben",
    name: "Knaben",
    implementation: "Knaben",
    description: "Knaben is a Public torrent meta-search engine",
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
    ..Spec::DEFAULT
};

/// Least time between two requests: Prowlarr's default (Knaben sets none of its own).
pub const SPACING: Duration = Duration::from_secs(2);

/// The API every search asks, whatever the indexer's address (Prowlarr's, fixed).
pub const API: &str = "https://api.knaben.org/v1";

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
        let caps = Caps {
            limits: Some((PAGE, PAGE)),
            search: Mode { params: vec!["q"] },
            tv: Mode { params: vec!["q", "season", "ep"] },
            movie: Mode { params: vec!["q"] },
            music: Mode { params: vec!["q"] },
            book: Mode { params: vec!["q"] },
            map: crate::category_map(CATEGORIES),
            ..Caps::default()
        };
        Knaben { base, caps }
    }

    /// The search's body; none when the site is not asked (a mode or parameter the caps lack,
    /// a page past the first).
    pub fn search_body(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        let term = term::with_episode(q);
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
}

// Files and magnets as linked, no session (observed `rows`).
impl Tracker for Knaben {
    caps_and_base!();
    fn search<'a>(&'a self, session: &'a mut Session, query: &'a Query, clock: Clock<'a>) -> TrackerRun<'a> {
        single::search(self, SPEC.name, session, query, clock)
    }
}

impl OneRequest for Knaben {
    fn request(&self, q: &Query) -> Option<Request> {
        let json = || "application/json".to_string();
        Some(Request {
            method: Method::Post,
            url: API.to_string(),
            headers: vec![("Accept".into(), json()), ("Content-Type".into(), json())],
            body: Some(self.search_body(q)?),
        })
    }
    // Redirects followed as .NET's client follows them: 301, 302 and 303 with a GET and no
    // body (observed `redirect-away`), 307 and 308 as asked.
    fn follows(&self, status: u16) -> bool {
        matches!(status, 301..=303 | 307 | 308)
    }
    // A 5xx asked three times in all, as Prowlarr's client asks it (observed `e500`, `e503`;
    // the engine asks again only what is safe to repeat, and this is a POST).
    fn asks(&self, status: u16) -> u32 {
        if (500..=599).contains(&status) { 3 } else { 1 }
    }
    fn answers_json(&self, content_type: Option<&str>) -> bool {
        content_type.is_some_and(crate::names_json)
    }
    fn read(&self, resp: Response, _: Urls<'_>, q: &Query, clock: &Clock<'_>) -> Result<Outcome, SearchError> {
        read(self, &resp.body, clock, &q.categories)
    }
}

/// The answer's hits, in the API's order.
fn read(t: &Knaben, body: &[u8], clock: &Clock<'_>, requested: &[u32]) -> Result<Outcome, SearchError> {
    let answer: strict::Answer<Hit> = crate::strict::from_slice_trailing(body)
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

impl strict::Item for Hit {
    const LIST: &'static str = "hits";
    const WHAT: &'static str = "a hit";
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A) -> Result<(), A::Error> {
        match k {
            "title" => self.title = a.next_value::<Strict>()?.text(k)?,
            "hash" => self.hash = a.next_value::<Strict>()?.text(k)?,
            "details" => self.details = a.next_value::<Strict>()?.text(k)?,
            "link" => self.link = a.next_value::<Strict>()?.text(k)?,
            "magneturl" => self.magnet = a.next_value::<Strict>()?.text(k)?,
            "date" => self.date = a.next_value::<Strict>()?.text(k)?,
            "bytes" => self.bytes = a.next_value::<Strict>()?.int64(k)?,
            "seeders" => self.seeders = i64::from(a.next_value::<Strict>()?.int32(k)?),
            "peers" => self.peers = a.next_value::<Strict>()?.int32(k)?,
            // Null is no list Prowlarr can read (observed `cats-null`); missing is none.
            "categoryid" => {
                self.categories =
                    Some(a.next_value::<Ints>()?.0.ok_or_else(|| serde::de::Error::custom("`categoryId` is null"))?)
            }
            _ => {
                a.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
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
