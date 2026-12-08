//! TorrentSyndikat, a German general tracker, whose protocol Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/TorrentSyndikat.cs` speaks (read as data, the custom-code
//! rule); no page of the site could be read without an account. Checked against Prowlarr in the
//! mock: goldens `native/torrentsyndikat.json` and `torrentsyndikat-clock.json` (`cargo xt
//! compare native torrentsyndikat`), replayed by `compare_native::replay`.
//!
//! - No login: every search carries the user's API key in its query; files are fetched at the
//!   link alone (the key in it).
//! - Search ([`TorrentSyndikat::search_url`]): `GET <base>api_9djWe8Tb2NE3p6opyqnh/v1/
//!   browse.php?apikey=<key>&limit=50&ponly=<true|false>[&release_type=<names,..>]
//!   [&imdbId=<7 digits>|&searchstring=<term>][&cats=<ids,..>]`: a movie's IMDb id in place of
//!   its term; the term trimmed and cleaned, a show's with its episode, a standalone `sNN` given
//!   a `*` (a season's episodes too); one page, no term filter. Redirects followed; a 401 asked
//!   once more, its second answer read; any answer but 429 and 5xx read.
//! - Answer ([`read`]): `{"rows": [..]}` as Newtonsoft's `JObject.Parse` reads it (comments,
//!   single quotes and trailing commas taken, a BOM not), each field converted as `Value<T>`
//!   converts it; `added` in Unix seconds; the details, the API's own fields joined, as the
//!   description.
//! - Differences: counts below 0, ids below 0 and sums beyond 32 bits
//!   (`torrentsyndikat-out-of-range`); a torrent without an id left out, an absolute poster
//!   link kept as it is (`torrentsyndikat-links`); a release type the site does not have
//!   refused at the add (`native-select-options`); rows Prowlarr fails on left out
//!   (`rows-left-out`).

use std::borrow::Cow;
use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::date::Timestamp;
use dredgr_engine::definition::Privacy;
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::regex::{Regex, Replacement};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};
use serde::de::MapAccess;
use serde_json::Value;

use crate::iptorrents::MAX_REDIRECTS;
use crate::scenehd::{kind, number_text, push_uri_escaped, text, whole};
use crate::shape::{self, Field, List, Obj, Object, next, skip};
use crate::{Rows, Setting, SettingKind, Spec, multi_values, push_pair, term};

/// The release types the site filters by: Prowlarr's values, as its schema lists them.
const RELEASE_TYPES: &[(&str, &str)] = &[("1", "P2P"), ("2", "Scene"), ("3", "O Scene")];

const SETTINGS: &[Setting] = &[
    Setting {
        name: "apiKey",
        label: "API Key",
        kind: SettingKind::Password,
        help: "Site API Key",
        required: true,
        default: "",
    },
    Setting {
        name: "productsOnly",
        label: "Products Only",
        kind: SettingKind::Checkbox,
        help: "Limit search to torrents linked to a product",
        required: false,
        default: "false",
    },
    Setting {
        name: "releaseTypes",
        label: "Release Types",
        kind: SettingKind::MultiSelect(RELEASE_TYPES),
        help: "Only releases of these types; none chosen: all",
        required: false,
        default: "",
    },
];

pub const SPEC: Spec = Spec {
    id: "torrentsyndikat",
    name: "TorrentSyndikat",
    implementation: "TorrentSyndikat",
    description: "A German general tracker",
    language: "de-DE",
    links: &["https://torrent-syndikat.org/"],
    legacy: &[],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-force-save",
        "native-add-empty",
        "rows-left-out",
        "torrentsyndikat-out-of-range",
        "torrentsyndikat-links",
        "native-select-options",
    ],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Prowlarr's spacing between requests to the site (its default).
pub const SPACING: Duration = Duration::from_secs(2);

/// The API's path below the site's address (the site's, public in Prowlarr's source).
const API: &str = "api_9djWe8Tb2NE3p6opyqnh/v1/browse.php";

/// The site's categories in Prowlarr's order: id, standard category, the site's name.
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("2", 4000, "Apps / Windows"),
    ("13", 4000, "Apps / Linux"),
    ("4", 4030, "Apps / MacOS"),
    ("6", 4000, "Apps / Misc"),
    ("50", 4050, "Spiele / Windows"),
    ("51", 4050, "Spiele / MacOS"),
    ("52", 4050, "Spiele / Linux"),
    ("8", 1090, "Spiele / Playstation"),
    ("7", 1090, "Spiele / Nintendo"),
    ("32", 1090, "Spiele / XBOX"),
    ("42", 2045, "Filme / 2160p"),
    ("9", 2040, "Filme / 1080p"),
    ("20", 2040, "Filme / 720p"),
    ("10", 2030, "Filme / SD"),
    ("43", 5045, "Serien / 2160p"),
    ("53", 5040, "Serien / 1080p"),
    ("54", 5040, "Serien / 720p"),
    ("15", 5030, "Serien / SD"),
    ("30", 5060, "Serien / Sport"),
    ("44", 5045, "Serienpacks / 2160p"),
    ("55", 5040, "Serienpacks / 1080p"),
    ("56", 5040, "Serienpacks / 720p"),
    ("27", 5030, "Serienpacks / SD"),
    ("24", 3040, "Audio / Musik / FLAC"),
    ("25", 3010, "Audio / Musik / MP3"),
    ("35", 3050, "Audio / Other"),
    ("18", 3030, "Audio / aBooks"),
    ("33", 3020, "Audio / Videos"),
    ("17", 7000, "Misc / eBooks"),
    ("5", 4040, "Misc / Mobile"),
    ("39", 8000, "Misc / Bildung"),
    ("36", 5020, "Englisch / Serien"),
    ("57", 5020, "Englisch / Serienpacks"),
    ("37", 2010, "Englisch / Filme"),
    ("47", 7000, "Englisch / eBooks"),
    ("48", 8000, "Englisch / Bildung"),
    ("49", 5060, "Englisch / Sport"),
];

/// Prowlarr's terms for every torrent: ratio 1, 96 hours, no freeleech.
const SEED_TIME: u64 = 96 * 60 * 60;

/// The seconds from the Unix epoch .NET's `DateTime` holds: 0001-01-01 to 9999-12-31 23:59:59.
const SECONDS: std::ops::RangeInclusive<i64> = -62_135_596_800..=253_402_300_799;

#[derive(Debug)]
pub struct TorrentSyndikat {
    pub(crate) base: String,
    key: String,
    products_only: bool,
    /// The site's names of the release types chosen, in the user's order (`types-order`).
    release_types: Vec<&'static str>,
    pub(crate) caps: Caps,
}

impl TorrentSyndikat {
    /// The settings checked by the [`Spec`] first: the key required, the release types among the
    /// site's.
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> TorrentSyndikat {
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
            search: Mode { params: vec!["q"] },
            tv: Mode { params: vec!["q", "season", "ep"] },
            movie: Mode { params: vec!["q", "imdbid"] },
            music: Mode { params: vec!["q"] },
            book: Mode { params: vec!["q"] },
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        // The enum's names as Prowlarr sends them: `O_Scene` as `O-Scene`.
        let release_types = multi_values(get("releaseTypes"))
            .filter_map(|v| match v {
                "1" => Some("P2P"),
                "2" => Some("Scene"),
                "3" => Some("O-Scene"),
                _ => None,
            })
            .collect();
        // The key as given, spaces too (observed `key-spaces`).
        TorrentSyndikat {
            base,
            key: get("apiKey").to_string(),
            products_only: get("productsOnly") == "true",
            release_types,
            caps,
        }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        vec![self.key.as_str()]
    }

    /// The search's address; none when the site is not asked (a mode or id the caps lack: a
    /// show's IMDb id, TVDb id; a category the site does not have; a page past the first).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        let mut query = String::new();
        push_pair(&mut query, "apikey", &self.key);
        push_pair(&mut query, "limit", "50");
        push_pair(&mut query, "ponly", if self.products_only { "true" } else { "false" });
        // One key given several values: Prowlarr's `NameValueCollection` joins them with commas.
        if !self.release_types.is_empty() {
            push_pair(&mut query, "release_type", &self.release_types.join(","));
        }
        // A movie's IMDb id in place of its term: its digits, seven at least (`movie-imdb-q`).
        let imdb = if q.kind == SearchType::Movie { term::imdb(q) } else { None };
        if let Some(id) = imdb {
            push_pair(&mut query, "imdbId", id.trim_start_matches("tt"));
        } else {
            // The term cleaned, a show's with its episode, trimmed (`spaces`, `tv-season-only`).
            let words = term::sanitized(q.q.as_deref().unwrap_or(""));
            let term = match q.kind {
                SearchType::Tv => format!("{} {}", words, crate::avistaz::episode_term(q, false)),
                _ => words,
            };
            let term = term.trim();
            if !term.is_empty() {
                push_pair(&mut query, "searchstring", &season_wildcard(term));
            }
        }
        let cats = self.caps.map.tracker_categories(&q.categories);
        if !cats.is_empty() {
            push_pair(&mut query, "cats", &cats.join(","));
        }
        Some(format!("{}/{API}?{query}", self.base.trim_end_matches('/')))
    }

    fn details(&self, id: &str) -> String {
        format!("{}details.php?id={id}", self.base)
    }

    /// The file's link: the key in it as .NET's `Uri` escapes it (observed `key-spaces`,
    /// `key-wide`).
    fn download(&self, id: &str) -> String {
        let mut url = format!("{}download.php?id=", self.base);
        push_uri_escaped(&mut url, id);
        url.push_str("&apikey=");
        push_uri_escaped(&mut url, self.key.trim_end());
        url
    }

    pub(crate) fn search<'a>(&'a self, query: &Query) -> SearchRun<'a> {
        let url = self.search_url(query);
        SearchRun {
            t: self,
            state: if url.is_some() { State::Ask } else { State::Done },
            url,
            hops: 0,
            asked_401: false,
            result: None,
            categories: query.categories.clone(),
        }
    }
}

/// A standalone season (`s01`, any case, white space or an end on both sides) given a `*`, so
/// the site finds the season's episodes too (observed `season-*`): Prowlarr's
/// `(^|\s)(s\d{2})(\s|$)` replaced by `$1$2*$3`, matches not overlapping (`Show S01 S02 S03` is
/// `Show S01* S02 S03*`), digits and white space of any script (`q-season-wide`, `q-season-nbsp`).
fn season_wildcard(term: &str) -> Cow<'_, str> {
    static RE: std::sync::OnceLock<(Regex, Replacement)> = std::sync::OnceLock::new();
    let (re, with) = RE.get_or_init(|| {
        let re = Regex::new(r"(?i)(^|\s)(s\d{2})(\s|$)").expect("the season's pattern compiles");
        let with = Replacement::new("$1$2*$3", &re);
        (re, with)
    });
    // A pattern of fixed short pieces: it cannot give up on any input.
    re.replace_all(term, with).unwrap_or(Cow::Borrowed(term))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ask,
    Wait,
    Done,
}

/// A TorrentSyndikat search in progress: one request, its redirects followed (`redirect-page`,
/// `redirect-301`; to a login page, not JSON: `redirect-login`); asked again once on a 401,
/// whose second answer is read (`e401`, `e401-rows`); a 5xx asked three times by the transport,
/// as any search's GET (`e500`, `e503`).
pub struct SearchRun<'a> {
    t: &'a TorrentSyndikat,
    url: Option<String>,
    state: State,
    hops: u32,
    asked_401: bool,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::Ask => {
                self.state = State::Wait;
                // Prowlarr's `HttpAccept.Html`, though the API answers JSON.
                let headers = vec![("Accept".into(), "text/html".into())];
                Step::Request(Request {
                    method: Method::Get,
                    url: self.url.clone().unwrap_or_default(),
                    headers,
                    body: None,
                })
            }
            State::Done => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::Wait => panic!("TorrentSyndikat: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert_eq!(self.state, State::Wait, "TorrentSyndikat: an answer nobody asked for");
        self.state = State::Done;
        if let (300..=399, Some(location)) =
            (resp.status, resp.header("location").map(str::trim).filter(|l| !l.is_empty()))
            && self.hops < MAX_REDIRECTS
        {
            self.hops += 1;
            self.url = Some(dredgr_engine::release::resolve_url(self.url.as_deref().unwrap_or(""), location));
            self.state = State::Ask;
            return;
        }
        self.result = Some(match resp.status {
            401 if !self.asked_401 => {
                self.asked_401 = true;
                self.state = State::Ask;
                return;
            }
            // Any other answer is read, 4xx too (`e401-rows`; an error without rows fails).
            429 | 500..=599 => Err(SearchError::Status(resp.status)),
            _ => read(self.t, &resp.body, &self.categories),
        });
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// The answer's releases, in the site's order: the body read as UTF-8 and as JSON as
/// Newtonsoft's `JObject.Parse` reads it (comments and single quotes, [`relaxed`]; trailing
/// commas, `trailing-comma`; a BOM fails, `bom`); an object whose `rows` is a list; anything
/// else fails (`object`, `list`, `null`, `rows-null`, `rows-object`, `error-200`).
///
/// [`relaxed`]: crate::torrentday::relaxed
fn read(t: &TorrentSyndikat, body: &[u8], requested: &[u32]) -> Result<Outcome, SearchError> {
    let body = String::from_utf8_lossy(body);
    let text = crate::torrentday::relaxed(&body);
    let fixed = crate::strict::without_trailing_commas(text.as_bytes());
    let doc = shape::from_slice::<Obj<Page>>(fixed.as_deref().unwrap_or(text.as_bytes()))
        .map_err(|e| SearchError::Response(format!("not the site's JSON: {e}")))?;
    let rows = match doc {
        Obj::Is(Page { rows: Some(List::Items(rows)) }) => rows,
        Obj::Is(Page { rows: Some(List::Other(other)) }) => {
            return Err(SearchError::Response(format!("the answer's `rows` is {}, not a list", kind(&other))));
        }
        Obj::Is(Page { rows: Some(List::Null) | None }) => {
            return Err(SearchError::Response("the answer has no `rows`".into()));
        }
        Obj::Other(other) => {
            return Err(SearchError::Response(format!("the answer is {}, not an object", kind(&other))));
        }
    };
    let mut releases = Releases::default();
    releases.reserve(rows.len(), 512);
    let mut tally = Rows::default();
    for row in &rows {
        if let Some(Some((release, peers))) = tally.count(torrent(t, row, requested))? {
            releases.push_with_peers(&release, peers);
        }
    }
    tally.end(releases)
}

/// The answer: its last `rows` (a key given twice, as a `JObject` keeps it).
#[derive(Default)]
struct Page<'a> {
    rows: Option<List<Obj<Row<'a>>>>,
}

impl<'de> Object<'de> for Page<'de> {
    fn field<A: MapAccess<'de>>(&mut self, key: &str, a: &mut A) -> Result<(), A::Error> {
        match key {
            "rows" => self.rows = Some(next(a)?),
            _ => skip(a)?,
        }
        Ok(())
    }
}

/// The fields of a torrent Prowlarr converts, each key's last value; keys in their case only
/// (`keys-upper`).
#[derive(Default)]
struct Row<'a> {
    id: Option<Field<'a>>,
    seeders: Option<Field<'a>>,
    name: Option<Field<'a>>,
    category: Option<Field<'a>>,
    added: Option<Field<'a>>,
    size: Option<Field<'a>>,
    files: Option<Field<'a>>,
    leechers: Option<Field<'a>>,
    snatched: Option<Field<'a>>,
    imdb: Option<Field<'a>>,
    tvdb: Option<Field<'a>>,
    tmdb: Option<Field<'a>>,
    poster: Option<Field<'a>>,
    title: Option<Field<'a>>,
    title_origin: Option<Field<'a>>,
    year: Option<Field<'a>>,
    pid: Option<Field<'a>>,
    release_type: Option<Field<'a>>,
    tags: Option<Field<'a>>,
    genres: Option<Field<'a>>,
}

impl<'de> Object<'de> for Row<'de> {
    fn field<A: MapAccess<'de>>(&mut self, key: &str, a: &mut A) -> Result<(), A::Error> {
        let slot = match key {
            "id" => &mut self.id,
            "seeders" => &mut self.seeders,
            "name" => &mut self.name,
            "category" => &mut self.category,
            "added" => &mut self.added,
            "size" => &mut self.size,
            "numfiles" => &mut self.files,
            "leechers" => &mut self.leechers,
            "snatched" => &mut self.snatched,
            "imdbId" => &mut self.imdb,
            "tvdbId" => &mut self.tvdb,
            "tmdbId" => &mut self.tmdb,
            "poster" => &mut self.poster,
            "title" => &mut self.title,
            "title_origin" => &mut self.title_origin,
            "year" => &mut self.year,
            "pid" => &mut self.pid,
            "release_type" => &mut self.release_type,
            "tags" => &mut self.tags,
            "genres" => &mut self.genres,
            _ => return skip(a),
        };
        *slot = Some(next(a)?);
        Ok(())
    }
}

/// A torrent's release and peers; none when a filter drops it.
fn torrent(
    t: &TorrentSyndikat,
    row: &Obj<Row>,
    requested: &[u32],
) -> Result<Option<(Release, Option<u64>)>, SearchError> {
    let row = match row {
        Obj::Is(row) => row,
        Obj::Other(v) => return Err(SearchError::Row(format!("a torrent that is {}", kind(v)))),
    };
    // Each conversion failing as Prowlarr's does (there the search; here the torrent).
    let id = text(row.id.as_ref(), "id")?;
    let seeders = int(row.seeders.as_ref(), "seeders")?;
    let title = text(row.name.as_ref(), "name")?;
    let category = int(row.category.as_ref(), "category")?;
    let added = whole(row.added.as_ref(), "added", |s| SECONDS.contains(&s))?;
    let size = whole(row.size.as_ref(), "size", |_| true)?;
    let files = int(row.files.as_ref(), "numfiles")?;
    let leechers = int(row.leechers.as_ref(), "leechers")?;
    let grabs = int(row.snatched.as_ref(), "snatched")?;
    // An id of 0 is none, as one below 0 (EXPLAINED `torrentsyndikat-out-of-range`: Prowlarr
    // writes it).
    let id_of = |v: Option<&Field>, field: &str| -> Result<Option<u64>, SearchError> {
        Ok(nullable_int(v, field)?.and_then(|n| u64::try_from(n).ok()).filter(|&n| n > 0))
    };
    let (imdb, tvdb, tmdb) =
        (id_of(row.imdb.as_ref(), "imdbId")?, id_of(row.tvdb.as_ref(), "tvdbId")?, id_of(row.tmdb.as_ref(), "tmdbId")?);
    let poster = text(row.poster.as_ref(), "poster")?;
    let description = description(t, row)?;
    let Some(title) = title.filter(|n| !n.trim().is_empty()) else { return Ok(None) };
    // No id: no page and no file to give (EXPLAINED `torrentsyndikat-links`: Prowlarr gives links
    // without one).
    let Some(id) = id.filter(|i| !i.is_empty()) else { return Ok(None) };
    let categories = t.caps.map.release_categories(&category.to_string());
    if categories.is_empty() || !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    let details = t.details(&id);
    let release = Release {
        title: title.into_owned(),
        guid: Some(details.clone()),
        details: Some(details),
        download: Some(t.download(&id)),
        categories,
        size: Some(size),
        // A count below 0 is 0 (EXPLAINED `torrentsyndikat-out-of-range`: Prowlarr writes it).
        files: Some(u64::try_from(files).unwrap_or(0)),
        grabs: Some(u64::try_from(grabs).unwrap_or(0)),
        seeders: Some(u64::try_from(seeders).unwrap_or(0)),
        published: Timestamp(added),
        imdb,
        tvdb,
        tmdb,
        poster: poster.filter(|p| !p.trim().is_empty()).map(|p| poster_link(t, &p)),
        description,
        download_volume_factor: Some(1.0),
        upload_volume_factor: Some(1.0),
        minimum_ratio: Some(1.0),
        minimum_seed_time: Some(SEED_TIME),
        ..Release::default()
    };
    // The sum without .NET's 32-bit overflow (EXPLAINED `torrentsyndikat-out-of-range`); below 0
    // is 0.
    Ok(Some((release, Some(u64::try_from(i64::from(seeders) + i64::from(leechers)).unwrap_or(0)))))
}

/// The poster's link: the site's rooted path after the site's address, its first character
/// dropped as Prowlarr drops it (`rows`, `poster-space`, `poster-number`); an absolute link as it
/// is (EXPLAINED `torrentsyndikat-links`: Prowlarr writes it after the site's address).
fn poster_link(t: &TorrentSyndikat, poster: &str) -> String {
    if poster.starts_with("https://") || poster.starts_with("http://") {
        return poster.to_string();
    }
    let rest = poster.char_indices().nth(1).map_or("", |(i, _)| &poster[i..]);
    format!("{}{rest}", t.base)
}

/// The torrent's details as Prowlarr's description: each part present, one a line (observed
/// `rows`, `title-*`, `origin-null`, `year-*`, `pid-*`, `genres-*`, `tags-nested`, `type-*`).
fn description(t: &TorrentSyndikat, row: &Row) -> Result<Option<String>, SearchError> {
    let mut lines: Vec<String> = Vec::new();
    let title = text(row.title.as_ref(), "title")?;
    let origin = text(row.title_origin.as_ref(), "title_origin")?;
    let year = nullable_int(row.year.as_ref(), "year")?;
    let pid = nullable_int(row.pid.as_ref(), "pid")?;
    let release_type = text(row.release_type.as_ref(), "release_type")?;
    let tags = joined(row.tags.as_ref(), "tags")?;
    let genres = joined(row.genres.as_ref(), "genres")?;
    let present = |v: &Option<Cow<str>>| v.as_deref().is_some_and(|s| !s.trim().is_empty());
    if present(&title) {
        lines.push(format!("Title: {}", title.as_deref().unwrap_or("")));
    }
    if present(&origin) {
        lines.push(format!("Original Title: {}", origin.as_deref().unwrap_or("")));
    }
    if let Some(y) = year.filter(|&y| y > 0) {
        lines.push(format!("Year: {y}"));
    }
    if let Some(p) = pid.filter(|&p| p > 0) {
        lines.push(format!("Product-Link: {}product.php?pid={p}", t.base));
    }
    if let Some(g) = genres {
        lines.push(format!("Genres: {g}"));
    }
    if let Some(x) = tags {
        lines.push(format!("Tags: {x}"));
    }
    if present(&release_type) {
        lines.push(format!("Release Type: {}", release_type.as_deref().unwrap_or("")));
    }
    Ok((!lines.is_empty()).then(|| lines.join("\n")))
}

/// `Value<JArray>` joined as Prowlarr joins it: none when missing, null or empty; each element
/// as Newtonsoft writes a token (a text as it is, null as nothing, a list or an object indented,
/// `tags-nested`); a value of another kind fails (`genres-text`, `genres-object`).
fn joined(v: Option<&Field>, field: &str) -> Result<Option<String>, SearchError> {
    match v {
        None | Some(Field::Null) => Ok(None),
        Some(Field::Other(v)) => match &**v {
            Value::Array(items) if items.is_empty() => Ok(None),
            Value::Array(items) => Ok(Some(items.iter().map(token_text).collect::<Vec<_>>().join(", "))),
            other => Err(SearchError::Row(format!("`{field}` is {}, not a list", kind(other)))),
        },
        Some(other) => Err(SearchError::Row(format!("`{field}` is {}, not a list", kind(&other.to_value())))),
    }
}

/// A token as Newtonsoft's `ToString` writes it: a value as .NET writes it, a list or an object
/// indented by two spaces.
fn token_text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => (if *b { "True" } else { "False" }).to_string(),
        Value::Number(n) => number_text(n),
        Value::String(s) => s.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

/// `Value<int>`: [`whole`] within 32 bits.
fn int(v: Option<&Field>, field: &str) -> Result<i32, SearchError> {
    whole(v, field, |n| i32::try_from(n).is_ok()).map(|n| n as i32)
}

/// `Value<int?>`: none when missing or null, else as `Value<int>` (an empty text fails,
/// `imdb-blank`).
fn nullable_int(v: Option<&Field>, field: &str) -> Result<Option<i32>, SearchError> {
    match v {
        None | Some(Field::Null) => Ok(None),
        v => int(v, field).map(Some),
    }
}

#[cfg(test)]
mod tests {
    use dredgr_engine::date::Timestamp;
    use dredgr_engine::release::Release;
    use dredgr_engine::search::{Query, SearchError, SearchType};
    use serde_json::Value;

    use super::{TorrentSyndikat, read, season_wildcard};

    const BASE: &str = "https://torrent-syndikat.org/";
    const KEY: &str = "dredgr-fake-ts-key-0001";
    const API: &str = "https://torrent-syndikat.org/api_9djWe8Tb2NE3p6opyqnh/v1/browse.php";

    fn ts(settings: &[(&str, &'static str)]) -> TorrentSyndikat {
        let settings: Vec<(String, &'static str)> = settings.iter().map(|(k, v)| (k.to_string(), *v)).collect();
        TorrentSyndikat::new(BASE.into(), |n| {
            if n == "apiKey" { KEY } else { settings.iter().find(|(k, _)| k == n).map_or("", |(_, v)| v) }
        })
    }

    fn q(kind: SearchType, text: &str, imdb: &str, categories: Vec<u32>) -> Query {
        let some = |v: &str| (!v.is_empty()).then(|| v.to_string());
        Query { kind, q: some(text), imdbid: some(imdb), categories, ..Query::default() }
    }

    /// The requests as Prowlarr's (golden `native/torrentsyndikat.json`, `modes-*`, `season-*`,
    /// `cats-*`, `ponly`, `types-*`): the key, 50 a page, products only, the release types joined;
    /// a movie's IMDb id in place of its term; a standalone season given a `*`; the site's
    /// categories in the table's order.
    #[test]
    fn requests_are_prowlarrs() {
        let t = ts(&[]);
        let at = |rest: &str| Some(format!("{API}?apikey={KEY}&limit=50&ponly=false{rest}"));
        assert_eq!(t.search_url(&q(SearchType::Search, "", "", vec![])), at(""));
        assert_eq!(
            t.search_url(&q(SearchType::Search, "  lead  and   trail  ", "", vec![])),
            at("&searchstring=lead++and+++trail")
        );
        assert_eq!(
            t.search_url(&q(SearchType::Search, "Café & co +1 \"quoted\" a’b–c 100%", "", vec![])),
            at("&searchstring=Caf%C3%A9++co+%2B1+quoted+a%27b-c+100%25")
        );
        assert_eq!(t.search_url(&q(SearchType::Movie, "Some Film", "tt0111161", vec![])), at("&imdbId=0111161"));
        assert_eq!(t.search_url(&q(SearchType::Movie, "", "111161", vec![])), at("&imdbId=0111161"));
        let mut tv = q(SearchType::Tv, "Some Show", "", vec![]);
        tv.season = Some("1".into());
        assert_eq!(t.search_url(&tv), at("&searchstring=Some+Show+S01*"));
        tv.ep = Some("2".into());
        assert_eq!(t.search_url(&tv), at("&searchstring=Some+Show+S01E02"));
        tv.q = None;
        tv.ep = None;
        assert_eq!(t.search_url(&tv), at("&searchstring=S01*"));
        assert_eq!(t.search_url(&q(SearchType::Search, "", "", vec![2000])), at("&cats=42%2C9%2C20%2C10%2C37"));
        assert_eq!(t.search_url(&q(SearchType::Search, "", "", vec![100_009])), at("&cats=9"));
        for query in [q(SearchType::Search, "x", "", vec![6000]), q(SearchType::Tv, "Some Show", "tt0320037", vec![])] {
            assert_eq!(t.search_url(&query), None, "{query:?}");
        }
        let set = ts(&[("productsOnly", "true"), ("releaseTypes", "3,1")]);
        assert_eq!(
            set.search_url(&q(SearchType::Search, "", "", vec![])),
            Some(format!("{API}?apikey={KEY}&limit=50&ponly=true&release_type=O-Scene%2CP2P"))
        );
        assert_eq!(set.download("5101"), format!("{BASE}download.php?id=5101&apikey={KEY}"));
    }

    /// Observed `season-*`: Prowlarr's pattern, matches not overlapping.
    #[test]
    fn a_season_gets_a_star() {
        for (term, sent) in [
            ("Some Show S01", "Some Show S01*"),
            ("some show s01 german", "some show s01* german"),
            ("s05", "s05*"),
            ("Show S01 S02 S03", "Show S01* S02 S03*"),
            ("Show S01  S02", "Show S01*  S02*"),
            ("Show S001", "Show S001"),
            ("Show S1", "Show S1"),
            ("Show S01E02", "Show S01E02"),
            ("Show.S01", "Show.S01"),
            ("Show S01-S02", "Show S01-S02"),
            ("Show S01*", "Show S01*"),
            ("Show S٠١", "Show S٠١*"),
            ("Show\u{a0}S01", "Show\u{a0}S01*"),
        ] {
            assert_eq!(season_wildcard(term), sent, "{term}");
        }
    }

    fn rows(body: &str) -> Result<Vec<Release>, SearchError> {
        read(&ts(&[]), body.as_bytes(), &[]).map(|r| r.releases.iter().map(|r| r.to_owned()).collect())
    }

    const ROW: &str = r#"{"id": 5101, "name": "Some.Film.2024.German.DL.1080p.BluRay.x264-GRP", "category": 9, "added": 1794314096, "size": 2147488749, "numfiles": 3, "seeders": 25, "leechers": 4, "snatched": 140, "imdbId": 111161, "tvdbId": 71998, "tmdbId": 278, "poster": "/images/posters/5101.jpg", "title": "Some Title", "title_origin": "Original Title", "year": 2024, "pid": 5801, "release_type": "P2P", "tags": ["German", "DL"], "genres": ["Drama", "Action"]}"#;

    fn with(change: &str) -> String {
        let mut v: serde_json::Map<String, Value> = serde_json::from_str(ROW).expect("row");
        let c: serde_json::Map<String, Value> = serde_json::from_str(change).expect("change");
        for (k, x) in c {
            if x == Value::String("<gone>".into()) {
                v.remove(&k);
            } else {
                v.insert(k, x);
            }
        }
        format!(r#"{{"rows": [{}]}}"#, Value::Object(v))
    }

    /// Rows (observed `rows` and the variant groups): `Value<T>`'s conversions, a missing number
    /// 0, the date in Unix seconds, the description's parts.
    #[test]
    fn rows_are_read_as_observed() {
        let r = rows(&format!(r#"{{"rows": [{ROW}]}}"#)).expect("read");
        let x = &r[0];
        assert_eq!(
            (x.guid.as_deref(), x.download.as_deref(), x.poster.as_deref()),
            (
                Some("https://torrent-syndikat.org/details.php?id=5101"),
                Some("https://torrent-syndikat.org/download.php?id=5101&apikey=dredgr-fake-ts-key-0001"),
                Some("https://torrent-syndikat.org/images/posters/5101.jpg")
            )
        );
        assert_eq!(
            (x.categories.as_slice(), x.size, x.files, x.grabs, x.seeders, x.imdb, x.tvdb, x.tmdb),
            (
                &[2040, 100_009][..],
                Some(2_147_488_749),
                Some(3),
                Some(140),
                Some(25),
                Some(111_161),
                Some(71_998),
                Some(278)
            )
        );
        assert_eq!(
            (x.published, x.minimum_ratio, x.minimum_seed_time, x.download_volume_factor),
            (Timestamp(1_794_314_096), Some(1.0), Some(345_600), Some(1.0))
        );
        assert_eq!(
            x.description.as_deref(),
            Some(
                "Title: Some Title\nOriginal Title: Original Title\nYear: 2024\nProduct-Link: https://torrent-syndikat.org/product.php?pid=5801\nGenres: Drama, Action\nTags: German, DL\nRelease Type: P2P"
            )
        );
        let one = |change: &str| rows(&with(change)).map(|r| r.into_iter().next());
        let desc = |change: &str| one(change).expect("read").and_then(|r| r.description);
        assert_eq!(
            desc(
                r#"{"title": " ", "title_origin": null, "year": 0, "pid": -3, "genres": [], "tags": null, "release_type": "<gone>"}"#
            ),
            None
        );
        assert_eq!(desc(r#"{"title": 7, "title_origin": "<gone>", "year": "2024", "pid": "<gone>", "genres": [1, null, true], "tags": [["German"], {"a": 1}], "release_type": 2}"#).as_deref(), Some("Title: 7\nYear: 2024\nGenres: 1, , True\nTags: [\n  \"German\"\n], {\n  \"a\": 1\n}\nRelease Type: 2"));
        for (poster, link) in [
            ("images/x.jpg", Some("https://torrent-syndikat.org/mages/x.jpg")),
            (" /x.jpg", Some("https://torrent-syndikat.org//x.jpg")),
            ("https://img.test/p.jpg", Some("https://img.test/p.jpg")),
            (" ", None),
        ] {
            assert_eq!(
                one(&format!(r#"{{"poster": {poster:?}}}"#)).expect("read").and_then(|r| r.poster).as_deref(),
                link,
                "{poster}"
            );
        }
        assert_eq!(
            one(r#"{"poster": 5}"#).expect("read").and_then(|r| r.poster).as_deref(),
            Some("https://torrent-syndikat.org/")
        );
        assert_eq!(
            one(r#"{"id": "abc", "name": 42, "category": 9.5, "added": 1794314096.75}"#).expect("read").map(|r| (
                r.guid,
                r.title,
                r.categories,
                r.published
            )),
            Some((
                Some("https://torrent-syndikat.org/details.php?id=abc".into()),
                "42".into(),
                vec![2030, 100_010],
                Timestamp(1_794_314_097)
            ))
        );
        assert_eq!(one(r#"{"seeders": "<gone>", "size": "<gone>", "added": "<gone>", "imdbId": 0, "tvdbId": null, "tmdbId": -278}"#).expect("read").map(|r| (r.seeders, r.size, r.published, r.imdb, r.tvdb, r.tmdb)), Some((Some(0), Some(0), Timestamp(0), None, None, None)));
        for gone in [
            r#"{"name": null}"#,
            r#"{"name": "<gone>"}"#,
            r#"{"name": " "}"#,
            r#"{"category": "<gone>"}"#,
            r#"{"category": 0}"#,
            r#"{"category": 99}"#,
            r#"{"id": null}"#,
            r#"{"id": "<gone>"}"#,
        ] {
            assert_eq!(one(gone).expect("read").map(|r| r.title), None, "{gone}");
        }
        // Below 0 is 0 (EXPLAINED `torrentsyndikat-out-of-range`).
        assert_eq!(
            one(r#"{"seeders": -3, "snatched": -1}"#).expect("read").map(|r| (r.seeders, r.grabs)),
            Some((Some(0), Some(0)))
        );
        for fails in [
            r#"{"category": null}"#,
            r#"{"category": "Filme"}"#,
            r#"{"added": null}"#,
            r#"{"added": "2026-11-10 12:34:56"}"#,
            r#"{"added": 1794314096000}"#,
            r#"{"size": null}"#,
            r#"{"numfiles": 3000000000}"#,
            r#"{"seeders": null}"#,
            r#"{"leechers": null}"#,
            r#"{"snatched": null}"#,
            r#"{"imdbId": "tt0111161"}"#,
            r#"{"imdbId": ""}"#,
            r#"{"imdbId": 3000000000}"#,
            r#"{"year": "neu"}"#,
            r#"{"pid": "abc"}"#,
            r#"{"genres": "Drama"}"#,
            r#"{"genres": {"a": "Drama"}}"#,
        ] {
            assert!(one(fails).is_err(), "{fails}");
        }
    }

    /// Answers (observed `object`, `list`, `null`, `rows-*`, `comment`, `trailing-comma`, `bom`,
    /// `error-200*`).
    #[test]
    fn answers_are_told_apart() {
        assert_eq!(rows(r#"{"rows": []}"#).map(|r| r.len()), Ok(0));
        assert_eq!(rows(r#"{"error": "x", "rows": []}"#).map(|r| r.len()), Ok(0));
        assert_eq!(rows(&format!("{{ /* c */ \"rows\": [{ROW},], }}")).map(|r| r.len()), Ok(1));
        for fails in [
            "",
            "null",
            "[]",
            "{}",
            r#"{"error": "Invalid API key"}"#,
            r#"{"rows": null}"#,
            r#"{"rows": "none"}"#,
            r#"{"rows": {"a": 1}}"#,
            "{\"rows\": [null]}",
            "{\"rows\": [5]}",
            "\u{feff}{\"rows\": []}",
            "{\"rows\": [",
        ] {
            assert!(rows(fails).is_err(), "{fails:?}");
        }
    }
}
