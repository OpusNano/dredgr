//! SceneHD, an HD scene tracker, whose protocol Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/SceneHD.cs` speaks (read as data, the custom-code rule); no page of the
//! site could be read without an account. Checked against Prowlarr in the mock: goldens
//! `native/scenehd.json` and `scenehd-clock.json` (`cargo xt compare native scenehd`), replayed
//! by `compare_native::replay`.
//!
//! - No login: every search carries the user's passkey (a setting of 32 characters) in its query;
//!   files are fetched at the link alone (the passkey in it).
//! - Search: `GET <base>browse.php?api=&passkey=<key>&search=[<imdb> ]<term>[&cat=<id>,..]`: the
//!   term trimmed and cleaned, a show's with its episode, the IMDb id for movies; books asked
//!   too (with the term alone); one page, no paging, no term filter. Redirects followed; any
//!   answer but 429 and 5xx read.
//! - Answer ([`read`]): a JSON list of torrents, each field converted as Newtonsoft's `Value<T>`
//!   converts it ([`text`], [`whole`]); the date `yyyy-MM-dd HH:mm:ss` in the server's zone.
//! - Differences: the site's refusal text inside a list of torrents is read as the list
//!   (EXPLAINED `scenehd-refused`); counts below 0 and sums beyond 32 bits
//!   (`scenehd-out-of-range`); a name that looks like an ISO date kept as sent
//!   (`scenehd-texts-as-sent`: Newtonsoft's date handling rewrites it); the passkey a secret
//!   (`scenehd-passkey-secret`: Prowlarr's schema shows it); rows Prowlarr fails on are left out
//!   (`rows-left-out`).

use crate::cookie::{self, Indexer};
use crate::shared::kind;
use std::fmt::Write as _;

use dredgr_engine::date::{Clock, DateFormat};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::Release;
use dredgr_engine::search::{Outcome, Query, Response, SearchError, SearchType};
use serde::de::MapAccess;

use crate::shape::{self, Field, List, Obj, Object, int, next, skip, text, whole};
use crate::{Rows, Setting, Spec, push_pair, term};

const SETTINGS: &[Setting] = &[Setting::password("passkey", "Passkey", "Site Passkey", true)];

pub const SPEC: Spec = Spec {
    id: "scenehd",
    name: "SceneHD",
    implementation: "SceneHD",
    description: "SceneHD is Private site for HD TV / MOVIES",
    links: &["https://scenehd.org/"],
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-force-save",
        "native-add-empty",
        "rows-left-out",
        "scenehd-refused",
        "scenehd-out-of-range",
        "scenehd-texts-as-sent",
        "scenehd-passkey-secret",
    ],
    lengths: &[("passkey", &[32])],
    ..Spec::DEFAULT
};

/// The site's categories in Prowlarr's order: id, standard category, the site's name.
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("2", 2045, "Movie/2160"),
    ("1", 2040, "Movie/1080"),
    ("4", 2040, "Movie/720"),
    ("8", 2050, "Movie/BD5/9"),
    ("6", 5045, "TV/2160"),
    ("5", 5040, "TV/1080"),
    ("7", 5040, "TV/720"),
    ("22", 2050, "Bluray/Complete"),
    ("10", 6000, "XXX"),
    ("16", 2020, "Subpacks"),
    ("13", 3020, "MVID"),
    ("9", 8000, "Other"),
];

/// The text the site answers a search with when it does not know the passkey.
const PASSKEY_UNKNOWN: &str = "User not found or passkey not set";

pub type SceneHd = Indexer<Site>;

#[derive(Debug)]
pub struct Site {
    /// Of 32 characters (Prowlarr's validator: checked by the [`Spec`]).
    passkey: String,
}

// Redirects followed (`redirect-page`; to a login page, not JSON: `redirect-login`); a 5xx
// asked three times by the transport, as any search's GET (`e500`, `e503`); any other answer is
// read, 4xx too (`e401`, `e403-json`; HTML fails).
impl cookie::Site for Site {
    const SPEC: &'static Spec = &SPEC;
    const ACCEPT: &'static str = "application/json";
    const COOKIE: bool = false;
    fn new<'s>(get: &impl Fn(&str) -> &'s str) -> Site {
        Site { passkey: get("passkey").to_string() }
    }
    fn caps() -> Caps {
        Caps {
            search: Mode { params: vec!["q"] },
            tv: Mode { params: vec!["q", "season", "ep"] },
            movie: Mode { params: vec!["q", "imdbid"] },
            music: Mode { params: vec!["q"] },
            map: crate::category_map(CATEGORIES),
            ..Caps::default()
        }
    }

    fn search_url(t: &SceneHd, q: &Query) -> Option<String> {
        if t.caps.answers_empty(q) {
            return None;
        }
        // The term trimmed, then cleaned (`spaces`; `q-special` keeps the space before a
        // character cleaned away); a show's with its episode, trimmed (`tv-season-only`).
        let words = term::sanitized(q.q.as_deref().unwrap_or("").trim());
        let term = match q.kind {
            SearchType::Tv => format!("{} {}", words, crate::avistaz::episode_term(q, false)).trim().to_string(),
            _ => words,
        };
        let imdb = if q.kind == SearchType::Movie { term::imdb(q) } else { None };
        let search: Vec<&str> =
            [imdb.as_deref(), Some(term.as_str())].into_iter().flatten().filter(|s| !s.trim().is_empty()).collect();
        let mut query = String::new();
        push_pair(&mut query, "api", "");
        push_pair(&mut query, "passkey", &t.site.passkey);
        push_pair(&mut query, "search", &search.join(" "));
        let cats = t.caps.map.tracker_categories(&q.categories);
        if !cats.is_empty() {
            push_pair(&mut query, "cat", &cats.join(","));
        }
        Some(format!("{}/browse.php?{query}", t.base.trim_end_matches('/')))
    }

    fn read(t: &SceneHd, resp: Response, q: &Query, clock: &Clock<'_>) -> Result<Outcome, SearchError> {
        read(t, &resp, clock, &q.categories)
    }
}

impl SceneHd {
    fn details(&self, id: i64) -> String {
        format!("{}details.php?id={id}", self.base)
    }

    /// The passkey as written, escaped as .NET's `Uri` escapes a link (observed `passkey-odd`,
    /// `passkey-padded`): white space at the end dropped, characters a URI cannot hold as `%XX`
    /// of their UTF-8, the rest kept (a passkey is 32 hex digits, which no escaping changes).
    fn download(&self, id: i64) -> String {
        let mut url = format!("{}download.php?id={id}&passkey=", self.base);
        push_uri_escaped(&mut url, self.site.passkey.trim_end());
        url
    }
}

/// The answer's releases, in the site's order: the site's refusal of the passkey fails; the body
/// read as UTF-8 and as JSON as Newtonsoft's `JArray.Parse` reads it ([`relaxed`]: comments and
/// single quotes taken); a list of objects; anything else fails.
///
/// [`relaxed`]: crate::torrentday::relaxed
fn read(t: &SceneHd, resp: &Response, clock: &Clock<'_>, requested: &[u32]) -> Result<Outcome, SearchError> {
    let body = String::from_utf8_lossy(&resp.body);
    let text = crate::torrentday::relaxed(&body);
    let doc = shape::from_slice::<List<Obj<Row>>>(text.as_bytes());
    // The refusal as Prowlarr finds it, anywhere in the answer, unless the answer is a list of
    // torrents (EXPLAINED `scenehd-refused`: a name may hold the words).
    if !matches!(doc, Ok(List::Items(_))) && body.contains(PASSKEY_UNKNOWN) {
        return Err(SearchError::Response("The passkey is invalid. Check the indexer configuration.".into()));
    }
    let rows = match doc.map_err(|e| SearchError::Response(format!("not the site's JSON: {e}")))? {
        List::Items(rows) => rows,
        List::Other(other) => return Err(SearchError::Response(format!("not a list of torrents: {}", kind(&other)))),
        List::Null => return Err(SearchError::Response("not a list of torrents: null".into())),
    };
    Rows::collect(rows.iter(), |row| torrent(t, row, clock, requested))
}

/// The fields of a torrent Prowlarr converts, each key's last value as a `JObject` keeps it.
#[derive(Default)]
struct Row<'a> {
    name: Option<Field<'a>>,
    id: Option<Field<'a>>,
    added: Option<Field<'a>>,
    free: Option<Field<'a>>,
    category: Option<Field<'a>>,
    size: Option<Field<'a>>,
    grabs: Option<Field<'a>>,
    files: Option<Field<'a>>,
    seeders: Option<Field<'a>>,
    leechers: Option<Field<'a>>,
    imdb: Option<Field<'a>>,
}

impl<'de> Object<'de> for Row<'de> {
    fn field<A: MapAccess<'de>>(&mut self, key: &str, a: &mut A) -> Result<(), A::Error> {
        let slot = match key {
            "name" => &mut self.name,
            "id" => &mut self.id,
            "added" => &mut self.added,
            "is_freeleech" => &mut self.free,
            "category" => &mut self.category,
            "size" => &mut self.size,
            "times_completed" => &mut self.grabs,
            "numfiles" => &mut self.files,
            "seeders" => &mut self.seeders,
            "leechers" => &mut self.leechers,
            "imdbid" => &mut self.imdb,
            _ => return skip(a),
        };
        *slot = Some(next(a)?);
        Ok(())
    }
}

/// The date format of `added`, read in the server's zone as Prowlarr's `DateTime.ParseExact`.
static DATES: std::sync::LazyLock<DateFormat> =
    std::sync::LazyLock::new(|| DateFormat::new("yyyy-MM-dd HH:mm:ss").expect("SceneHD's date format compiles"));

/// A torrent's release and peers; none when a filter drops it.
fn torrent(
    t: &SceneHd,
    row: &Obj<Row>,
    clock: &Clock<'_>,
    requested: &[u32],
) -> Result<Option<(Release, Option<u64>)>, SearchError> {
    let row = match row {
        Obj::Is(row) => row,
        Obj::Other(v) => return Err(SearchError::Row(format!("a torrent that is {}", kind(v)))),
    };
    // In Prowlarr's order, each failing as its conversion does (there the search; here the
    // torrent).
    let title = text(row.name.as_ref(), "name")?;
    let id = whole(row.id.as_ref(), "id", |_| true)?;
    let added =
        text(row.added.as_ref(), "added")?.ok_or_else(|| SearchError::Row("a torrent without `added`".into()))?;
    let published =
        DATES.parse(&added, clock).map_err(|_| SearchError::Row(format!("`added` {added:?} is not a date")))?;
    let free = int(row.free.as_ref(), "is_freeleech")? == 1;
    let categories = t.caps.map.release_categories(text(row.category.as_ref(), "category")?.as_deref().unwrap_or(""));
    let size = whole(row.size.as_ref(), "size", |_| true)?;
    let grabs = int(row.grabs.as_ref(), "times_completed")?;
    let files = int(row.files.as_ref(), "numfiles")?;
    let seeders = int(row.seeders.as_ref(), "seeders")?;
    let leechers = int(row.leechers.as_ref(), "leechers")?;
    let imdb = match text(row.imdb.as_ref(), "imdbid")? {
        Some(i) => {
            crate::nebulance::imdb_id(&i).ok_or_else(|| SearchError::Row(format!("`imdbid` {i:?} is not a number")))?
        }
        None => None,
    };
    let Some(title) = title.filter(|n| !n.trim().is_empty()) else { return Ok(None) };
    if categories.is_empty() || !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    let details = t.details(id);
    let release = Release {
        title: title.into_owned(),
        guid: Some(details.clone()),
        details: Some(details),
        download: Some(t.download(id)),
        categories,
        size: Some(size),
        // A count below 0 is 0 (EXPLAINED `scenehd-out-of-range`: Prowlarr writes it).
        files: Some(u64::try_from(files).unwrap_or(0)),
        grabs: Some(u64::try_from(grabs).unwrap_or(0)),
        seeders: Some(u64::try_from(seeders).unwrap_or(0)),
        published,
        imdb,
        download_volume_factor: Some(if free { 0.0 } else { 1.0 }),
        upload_volume_factor: Some(1.0),
        minimum_ratio: Some(1.0),
        minimum_seed_time: Some(0),
        ..Release::default()
    };
    // The sum without .NET's 32-bit overflow (EXPLAINED `scenehd-out-of-range`); below 0 is 0.
    Ok(Some((release, Some(u64::try_from(i64::from(seeders) + i64::from(leechers)).unwrap_or(0)))))
}

/// Text added to a link as .NET's `Uri` escapes it: characters a URI cannot hold as `%XX` of
/// their UTF-8, the rest kept (SceneHD's passkey, TorrentSyndikat's API key; the caller drops
/// white space at the link's end, as `Uri` does).
pub(crate) fn push_uri_escaped(url: &mut String, text: &str) {
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=%".contains(&b) {
            url.push(char::from(b));
        } else {
            let _ = write!(url, "%{b:02X}");
        }
    }
}
