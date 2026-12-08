//! Torrent RSS Feed: a site's own RSS feed of torrents (showRSS, a tracker's
//! personal feed), read as Prowlarr 2.7.0.5723's `TorrentRssIndexer` reads it. Its protocol and
//! edge cases were learnt from Prowlarr's implementation (`Indexers/Definitions/TorrentRss/*.cs`,
//! `TorrentRssParser.cs`, `EzrssTorrentRssParser.cs`, `RssParser.cs`, `XmlCleaner.cs`; read as
//! data, the custom-code rule) and recorded against the mock: goldens
//! `native/torrentrss.json` and `torrentrss-clock.json` (`cargo xt compare native torrentrss`);
//! notes `docs/research/torrent-rss.md`.
//!
//! - The indexer's address is the feed's full URL (trimmed, trailing slashes dropped), asked as
//!   written with RSS's `Accept` and the user's cookie. Only an RSS search (no term, no id) asks
//!   it; any other answers empty without asking, as Prowlarr's.
//! - The feed's shape (EZRSS or plain; the file in an enclosure or the link; the size in the
//!   enclosure, a `size` element or the description; seeders in the description) is guessed
//!   from each answer itself, by Prowlarr's order of tries ([`Shape::guess`]). Prowlarr guesses
//!   once, from a fetch of its own, and keeps the guess 7 days (EXPLAINED
//!   `torrentrss-shape-per-answer`).
//! - Every release is in Other (8000). An item whose date cannot be read is left out.
//! - What Prowlarr refuses at the add (no items, no sizes, repeated guids, a title or a file
//!   missing, an item without a date) is found from the same answer and given by
//!   [`SearchRun::refusal`]: the add's test and the test action fail with it, backing nothing
//!   off; a search answers what it can read.
//! - `maxage` drops older releases; a file on the feed's own host is fetched with the cookie
//!   (Prowlarr sends it with every file; dredgr not to another host).
//!
//! Declared differences (`verify/EXPLAINED.toml`): `torrentrss-shape-per-answer`,
//! `torrentrss-stable-guid` (an item without a guid keeps its link as one, not a new random id
//! each fetch), `torrentrss-sizes` (`TB`, more than three decimals), `torrentrss-counts`
//! (`Seeders: 12 Leechers: 3` is 12 and 15, not 12 and 24; `Seeds: 7`), `torrentrss-dates`
//! (RFC 822's zone names honoured, a wrong weekday read), `torrentrss-text` (a byte order mark
//! read, characters beyond the Basic Multilingual Plane kept, `&frac12;` read),
//! `torrentrss-html-first` (an HTML page refused as HTML), `torrentrss-cookie-secret` (the
//! cookie is a secret, never shown, as IPTorrents' and TorrentDay's). Replayed against the goldens by
//! `xtask compare_native::replay`.

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping};
use dredgr_engine::date::{Clock, FixedZone, Timestamp};
use dredgr_engine::definition::Privacy;
use dredgr_engine::html::{Document, NodeId};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases, UrlBase};
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError, Step};

use crate::{Rows, Setting, SettingKind, Spec};

const SETTINGS: &[Setting] = &[
    Setting {
        name: "cookie",
        label: "Cookie",
        kind: SettingKind::Password,
        help: "If your site requires a login cookie to access the RSS, you'll have to retrieve it via a browser.",
        required: false,
        default: "",
    },
    Setting {
        name: "allowZeroSize",
        label: "Allow Zero Size",
        kind: SettingKind::Checkbox,
        help: "Enabling this will allow you to use feeds that don't specify release size, but be careful, size related checks will not be performed.",
        required: false,
        default: "false",
    },
    Setting {
        name: "defaultReleaseSize",
        label: "Default Release Size",
        kind: SettingKind::Number,
        help: "Add a default size for feeds with missing sizes.",
        required: false,
        default: "",
    },
];

pub const SPEC: Spec = Spec {
    id: "torrentrss",
    name: "Torrent RSS Feed",
    implementation: "TorrentRssIndexer",
    description: "Generic RSS Feed containing torrents",
    language: "en-US",
    // No site of its own: the feed's URL is the indexer's address.
    links: &[],
    legacy: &[],
    privacy: Privacy::Public,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "torrentrss-shape-per-answer",
        "torrentrss-stable-guid",
        "torrentrss-sizes",
        "torrentrss-counts",
        "torrentrss-dates",
        "torrentrss-text",
        "torrentrss-html-first",
        "torrentrss-cookie-secret",
        "rows-left-out",
    ],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Prowlarr's showRSS preset of the same feed reader: the settings as its schema
/// pre-fills them (golden `schema/schema.json`): Allow Zero Size ticked, a default release size
/// of 512 MB (showRSS's feeds give no size).
const SHOWRSS_SETTINGS: &[Setting] =
    &[SETTINGS[0], Setting { default: "true", ..SETTINGS[1] }, Setting { default: "512", ..SETTINGS[2] }];

/// showRSS (Prowlarr's preset): the feed's address pre-filled with showRSS's public feed, any
/// other (a user's own feed) taken as Torrent RSS Feed takes it. Its id is not `showrss`, the
/// Cardigann definition of the site's HTML pages.
pub const SHOWRSS: Spec = Spec {
    id: "showrss-feed",
    name: "showRSS",
    description: "showRSS is a service that allows you to keep track of your favorite TV shows",
    links: &["https://showrss.info/other/all.rss"],
    settings: SHOWRSS_SETTINGS,
    ..SPEC
};

/// Least time between two requests: Prowlarr's default.
pub const SPACING: Duration = Duration::from_secs(2);

/// What Prowlarr's `Accept` for RSS asks for.
const ACCEPT: &str = "application/rss+xml, text/rss+xml, application/xml, text/xml";

/// EZRSS's namespace, and its DTD's system id.
const EZRSS: &str = "http://xmlns.ezrss.it/0.1/";
const EZRSS_DTD: &str = "http://xmlns.ezrss.it/0.1/dtd/";

/// Sizes under this are not a release's (a `.torrent` file's own length, as many feeds write in
/// the enclosure): Prowlarr's threshold.
const VALID_SIZE: i64 = 2 * 1024 * 1024;

/// The prefix of every refusal at the add, as Prowlarr words it.
const NOT_SUPPORTED: &str = "Indexer feed is not supported: ";

#[derive(Debug)]
pub struct TorrentRss {
    /// Torrent RSS Feed's, or the showRSS preset's.
    pub(crate) spec: &'static Spec,
    /// The feed's URL as asked: trimmed, trailing slashes dropped.
    pub(crate) base: String,
    /// The `Cookie` header: the setting's pairs joined by `; `; none when unset.
    cookie: Option<String>,
    allow_zero: bool,
    /// The size of a release the feed gives none for, in bytes (the setting in MB); 0 for none.
    default_size: i64,
    /// The feed URL's query (a passkey often hides there) and the cookie: kept out of logs.
    secret_query: String,
    raw_cookie: String,
    pub(crate) caps: Caps,
}

impl TorrentRss {
    /// The tracker for the feed at `feed` (checked by the caller: absolute http or https) with
    /// its settings; refused: a cookie part without `=` (Prowlarr fails the add on it with
    /// .NET's "Index was outside the bounds of the array"), a default size that is not a number.
    pub(crate) fn new<'s>(feed: String, get: impl Fn(&str) -> &'s str) -> Result<TorrentRss, String> {
        let raw_cookie = get("cookie").to_string();
        let cookie = cookie_header(&raw_cookie)?;
        let default_mb =
            match get("defaultReleaseSize").trim() {
                "" => 0.0,
                t => t.parse::<f64>().ok().filter(|v| v.is_finite()).ok_or_else(|| {
                    format!("Torrent RSS Feed: setting defaultReleaseSize is a number of MB, not {t:?}")
                })?,
            };
        let caps = Caps {
            limits: Some((100, 100)),
            search: Mode { params: vec!["q"] },
            tv: Mode { params: vec!["q"] },
            movie: Mode { params: vec!["q"] },
            music: Mode { params: vec!["q"] },
            book: Mode { params: vec!["q"] },
            map: CategoryMap {
                mappings: vec![Mapping {
                    tracker: "1".into(),
                    standard: 8000,
                    custom: None,
                    desc: Some("Other".into()),
                    default: false,
                }],
            },
            ..Caps::default()
        };
        let secret_query = feed.split_once('?').map_or("", |(_, q)| q).to_string();
        // Prowlarr's `DefaultReleaseSize * 1024f * 1024f`, cut to a whole number; above 0 only.
        let default_size = if default_mb > 0.0 { (default_mb * 1024.0 * 1024.0) as i64 } else { 0 };
        Ok(TorrentRss {
            spec: &SPEC,
            base: feed,
            cookie,
            allow_zero: get("allowZeroSize") == "true",
            default_size,
            secret_query,
            raw_cookie,
            caps,
        })
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        [self.secret_query.as_str(), self.raw_cookie.as_str()].into_iter().filter(|s| !s.trim().is_empty()).collect()
    }

    /// Whether the search is the feed's: no term and no id, season or episode (Prowlarr's
    /// `IsRssSearch`); categories the feed has (Other) or none.
    pub fn asks(&self, q: &Query) -> bool {
        let blank = |v: &Option<String>| v.as_deref().is_none_or(|t| t.trim().is_empty());
        let given = [
            &q.q,
            &q.season,
            &q.ep,
            &q.imdbid,
            &q.tvdbid,
            &q.tmdbid,
            &q.rid,
            &q.tvmazeid,
            &q.traktid,
            &q.doubanid,
            &q.year,
            &q.genre,
            &q.album,
            &q.artist,
            &q.label,
            &q.track,
            &q.author,
            &q.title,
            &q.publisher,
        ];
        given.iter().all(|v| blank(v)) && !self.caps.answers_empty(q)
    }

    pub(crate) fn search<'a>(&'a self, query: &Query, clock: Clock<'a>) -> SearchRun<'a> {
        // `maxage` (observed `paging` `maxage`) is applied by dredgr's server, for every indexer.
        SearchRun {
            t: self,
            state: if self.asks(query) { State::Ask } else { State::Done },
            result: None,
            refusal: None,
            now: clock.now,
        }
    }

    /// The grab of a file the feed links: with the cookie where one is set and the file is on
    /// the feed's own host (scheme, host and port), as Prowlarr sends it with the file (observed
    /// `cookie`); none (fetched as linked, without it) otherwise. A user's login cookie for the
    /// feed's site is not sent to another.
    pub(crate) fn grab<'a>(&'a self, link: &str) -> Option<crate::iptorrents::GrabRun<'a>> {
        let header = self.cookie.as_deref()?;
        (origin(link).is_some() && origin(link) == origin(&self.base))
            .then(|| crate::iptorrents::GrabRun::with_header(header, link))
    }
}

/// A URL's scheme and authority, lower case: `http://site.test:8080`.
fn origin(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next().filter(|a| !a.is_empty())?;
    Some(format!("{}://{}", scheme.to_ascii_lowercase(), authority.to_ascii_lowercase()))
}

/// The `Cookie` header of the setting `name=value; name=value`: each part trimmed, empty parts
/// dropped; a part without `=` refused.
fn cookie_header(text: &str) -> Result<Option<String>, String> {
    let mut out = String::new();
    for part in text.split(';').map(str::trim).filter(|p| !p.is_empty()) {
        let Some((name, value)) = part.split_once('=') else {
            return Err(format!(
                "Torrent RSS Feed: setting cookie must be name=value pairs joined by ';', not {:?}",
                part.chars().take(3).collect::<String>() + "..."
            ));
        };
        if !out.is_empty() {
            out.push_str("; ");
        }
        out.push_str(name.trim());
        out.push('=');
        out.push_str(value.trim());
    }
    Ok((!out.is_empty()).then_some(out))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ask,
    Wait,
    Done,
}

/// A feed's search in progress: one request (a 5xx asked three times by the transport, as any
/// search's GET).
pub struct SearchRun<'a> {
    t: &'a TorrentRss,
    state: State,
    result: Option<Result<Outcome, SearchError>>,
    refusal: Option<String>,
    now: Timestamp,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::Ask => {
                self.state = State::Wait;
                let mut headers = vec![("Accept".to_string(), ACCEPT.to_string())];
                if let Some(c) = &self.t.cookie {
                    headers.push(("Cookie".into(), c.clone()));
                }
                Step::Request(Request { method: Method::Get, url: self.t.base.clone(), headers, body: None })
            }
            State::Done => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::Wait => panic!("Torrent RSS Feed: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert_eq!(self.state, State::Wait, "Torrent RSS Feed: an answer nobody asked for");
        self.state = State::Done;
        self.result = Some(match resp.status {
            200 => self.read(&resp),
            s => Err(SearchError::Status(s)),
        });
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }

    /// Why Prowlarr would refuse to add this feed, from the answer just read (its message, as
    /// the add's error gives it); none when it would take it or nothing was asked.
    pub fn refusal(&self) -> Option<&str> {
        self.refusal.as_deref()
    }

    fn read(&mut self, resp: &Response) -> Result<Outcome, SearchError> {
        let content_type = resp.header("content-type");
        // Prowlarr's check: HTML asked without HTML in the `Accept`.
        if content_type.is_some_and(|c| c.contains("text/html")) {
            return Err(SearchError::Response(
                "Indexer responded with html content. Site is likely blocked or unavailable.".into(),
            ));
        }
        let encoding = content_type
            .and_then(charset)
            .and_then(dredgr_engine::encoding::lookup)
            .unwrap_or(&dredgr_engine::encoding::UTF8);
        let text = encoding.page(&resp.body, content_type);
        let feed = Feed::read(&text, &self.t.base, self.now)?;
        let (outcome, refusal) = feed.releases(self.t);
        self.refusal = refusal.map(|r| format!("{NOT_SUPPORTED}{r}"));
        outcome
    }
}

/// The `charset` of a `Content-Type`.
fn charset(content_type: &str) -> Option<&str> {
    content_type
        .split(';')
        .skip(1)
        .filter_map(|p| p.split_once('='))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("charset"))
        .map(|(_, v)| v.trim().trim_matches('"'))
}

/// An item's values as the feed gives them, read once.
#[derive(Debug)]
struct Item {
    guid: Option<String>,
    title: Option<String>,
    description: Option<String>,
    /// `Ok` the date read; `Err(true)` no date (Prowlarr fails the whole feed); `Err(false)` a
    /// date that cannot be read (Prowlarr leaves the item out).
    published: Result<Timestamp, bool>,
    date_text: String,
    link: Option<String>,
    has_enclosure: bool,
    /// The enclosure Prowlarr takes: the first of a torrent's type, else the first of a
    /// magnet's; its URL and length.
    enclosure: Option<(String, i64)>,
    /// The first `size` element's text.
    size_element: Option<String>,
    ez: EzItem,
}

/// EZRSS' own elements (any prefix).
#[derive(Default, Debug)]
struct EzItem {
    content_length: Option<String>,
    info_hash: Option<String>,
    magnet: Option<String>,
    seeds: Option<String>,
    peers: Option<String>,
}

/// The feed read: whether it is EZRSS and its items.
struct Feed {
    ezrss: bool,
    items: Vec<Item>,
    url: String,
}

impl Feed {
    fn read(text: &str, url: &str, now: Timestamp) -> Result<Feed, SearchError> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let cleaned = clean(text);
        let doc = Document::parse_xml_qualified(&cleaned)
            .map_err(|e| SearchError::Response(format!("the feed is not XML: {e}")))?;
        let root =
            doc.root_element().ok_or_else(|| SearchError::Response("the feed is not XML: no root element".into()))?;
        let ezrss = doc.attr(root, "xmlns:torrent") == Some(EZRSS)
            || doctype_is_ezrss(&cleaned)
            || doc.descendants(root).any(|n| doc.is_element(n) && doc.attr(n, "xmlns") == Some(EZRSS));
        let utc = FixedZone(0);
        let clock = Clock { now, zone: &utc };
        let items = match child(&doc, root, "channel") {
            Some(channel) => doc
                .element_children(channel)
                .filter(|&n| doc.name(n) == "item")
                .map(|n| item(&doc, n, &clock))
                .collect(),
            None => Vec::new(),
        };
        Ok(Feed { ezrss, items, url: url.to_string() })
    }

    /// The releases by the shape guessed from this answer, and Prowlarr's refusal of the feed.
    fn releases(&self, t: &TorrentRss) -> (Result<Outcome, SearchError>, Option<&'static str>) {
        let base = UrlBase::new(&self.url);
        let read: Vec<Read> = self.items.iter().map(|i| Read::of(i, &base)).collect();
        let (shape, refusal) = Shape::guess(self, &read, t.allow_zero);
        // EZRSS' single "nothing yet" item is an empty feed (Prowlarr fails the search on it).
        if shape.ezrss
            && self.items.len() == 1
            && self.items[0].title.as_deref() == Some("No items exist - Try again later")
        {
            return (Ok(Outcome::default()), refusal);
        }
        let mut releases = Releases::default();
        releases.reserve(self.items.len(), 256);
        let mut rows = Rows::default();
        for (item, r) in self.items.iter().zip(&read) {
            match rows.count(shape.release(item, r, t, &base)) {
                Ok(Some((release, peers))) => releases.push_with_peers(&release, peers),
                Ok(_) => {}
                Err(e) => return (Err(e), refusal),
            }
        }
        (rows.end(releases), refusal)
    }
}

/// What an item gives under every shape: its file by the enclosure and by the link, its sizes.
struct Read {
    by_enclosure: Option<String>,
    by_link: Option<String>,
    enclosure_size: i64,
    element_size: i64,
    description_size: i64,
    /// Seeders and peers in the description.
    counts: Counts,
}

impl Read {
    fn of(i: &Item, base: &UrlBase<'_>) -> Read {
        let url = |u: &Option<String>| u.as_deref().filter(|u| !u.trim().is_empty()).map(|u| base.resolve(u.trim()));
        Read {
            by_enclosure: url(&i.enclosure.as_ref().map(|(u, _)| u.clone())),
            by_link: url(&i.link),
            enclosure_size: i.enclosure.as_ref().map_or(0, |e| e.1),
            element_size: i.size_element.as_deref().map_or(0, size),
            description_size: i.description.as_deref().map_or(0, size),
            counts: i.description.as_deref().map(Counts::of).unwrap_or_default(),
        }
    }
}

/// Where a feed's values are, as Prowlarr guesses it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Shape {
    ezrss: bool,
    /// The file in the enclosure (else the link).
    enclosure_url: bool,
    size: SizeFrom,
    seeders_in_description: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SizeFrom {
    Enclosure,
    Element,
    Description,
    None,
}

impl Shape {
    /// Prowlarr's order of tries: EZRSS when the feed says so and its releases pass the checks;
    /// else the file in the enclosure when the first item has one; seeders in the description
    /// when any item gives some; the size from the enclosure when no release is under 2 MiB by
    /// it, else a `size` element likewise, else the description when more than half the
    /// releases have one of 2 MiB or more, else none. With it, why Prowlarr refuses the feed
    /// (the first of its checks to fail), if it does.
    fn guess(feed: &Feed, read: &[Read], allow_zero: bool) -> (Shape, Option<&'static str>) {
        let generic =
            |enclosure_url| Shape { ezrss: false, enclosure_url, size: SizeFrom::None, seeders_in_description: false };
        if feed.ezrss {
            let ez =
                Shape { ezrss: true, enclosure_url: true, size: SizeFrom::Enclosure, seeders_in_description: false };
            if feed.items.len() == 1 && feed.items[0].title.as_deref() == Some("No items exist - Try again later") {
                return (ez, Some("Unable to parse indexer: No results were found"));
            }
            if ez.check(feed, read).is_none() && ez.check_sizes(feed, read, allow_zero).is_none() {
                return (ez, None);
            }
        }
        let Some(first) = feed.items.first() else {
            return (generic(true), Some("Empty feed, cannot check if feed is parsable."));
        };
        let mut shape = generic(first.has_enclosure);
        if let Some(why) = shape.check(feed, read) {
            return (shape, Some(why));
        }
        let dated = || feed.items.iter().zip(read).filter(|(i, _)| i.published.is_ok());
        shape.seeders_in_description = dated().any(|(_, r)| r.counts.seeders.is_some());
        let n = dated().count();
        let sizes = |from: SizeFrom| dated().map(move |(i, r)| Shape { size: from, ..shape }.raw_size(i, r));
        shape.size = if sizes(SizeFrom::Enclosure).all(|s| s >= VALID_SIZE) {
            SizeFrom::Enclosure
        } else if sizes(SizeFrom::Element).all(|s| s >= VALID_SIZE) {
            SizeFrom::Element
        } else if sizes(SizeFrom::Description).filter(|&s| s >= VALID_SIZE).count() > n / 2 {
            SizeFrom::Description
        } else {
            SizeFrom::None
        };
        let refusal = if shape.size == SizeFrom::None { shape.check_sizes(feed, read, allow_zero) } else { None };
        (shape, refusal)
    }

    /// Prowlarr's checks of a feed's releases, the first to fail: an item without a date fails
    /// the reading; then no release, a title missing, a file that is not a link, two equal guids.
    fn check(&self, feed: &Feed, read: &[Read]) -> Option<&'static str> {
        if feed.items.iter().any(|i| i.published == Err(true)) {
            return Some(
                "Unable to parse indexer: Each item in the RSS feed must have a pubDate element with a valid publish date.",
            );
        }
        let dated: Vec<(&Item, &Read)> = feed.items.iter().zip(read).filter(|(i, _)| i.published.is_ok()).collect();
        if dated.is_empty() {
            return Some("Empty feed, cannot check if feed is parsable.");
        }
        if dated.iter().any(|(i, _)| i.title.as_deref().is_some_and(|t| t.trim().is_empty())) {
            return Some("Feed contains releases without title.");
        }
        if dated.iter().any(|(_, r)| {
            !self.file(r).is_some_and(|u| u.starts_with("magnet:") || u.starts_with("http:") || u.starts_with("https:"))
        }) {
            return Some("Failed to find a valid download url in the feed.");
        }
        let mut guids: Vec<&str> = dated.iter().filter_map(|(i, _)| i.guid.as_deref()).collect();
        let n = guids.len();
        guids.sort_unstable();
        guids.dedup();
        (guids.len() != n).then_some("Feed contains releases with same guid, rejecting malformed rss feed.")
    }

    /// Prowlarr's size checks: a size of 0 unless zero sizes are allowed, a size under 2 MiB.
    fn check_sizes(&self, feed: &Feed, read: &[Read], allow_zero: bool) -> Option<&'static str> {
        let sizes =
            || feed.items.iter().zip(read).filter(|(i, _)| i.published.is_ok()).map(|(i, r)| self.raw_size(i, r));
        if !allow_zero && sizes().any(|s| s == 0) {
            return Some("Feed doesn't contain the release content size.");
        }
        sizes()
            .any(|s| s != 0 && s < VALID_SIZE)
            .then_some("Size of one or more releases lower than 2.0 MB, feed must contain release content size.")
    }

    fn file<'r>(&self, r: &'r Read) -> Option<&'r str> {
        if self.enclosure_url { r.by_enclosure.as_deref() } else { r.by_link.as_deref() }
    }

    /// The item's size by this shape, before the default size.
    fn raw_size(&self, i: &Item, r: &Read) -> i64 {
        if self.ezrss {
            return i.ez.content_length.as_deref().and_then(|t| t.trim().parse().ok()).unwrap_or(0);
        }
        match self.size {
            SizeFrom::Enclosure => r.enclosure_size,
            // The description is read only when the size is not in an element (Prowlarr reads
            // the element's text through its size reader).
            SizeFrom::Element => r.element_size,
            SizeFrom::Description => r.description_size,
            SizeFrom::None => 0,
        }
    }

    /// The item's release and its peers; a row that cannot be read when its date cannot be or
    /// it has no file to grab.
    fn release(
        &self,
        i: &Item,
        r: &Read,
        t: &TorrentRss,
        base: &UrlBase<'_>,
    ) -> Result<(Release, Option<u64>), SearchError> {
        let published = match i.published {
            Ok(p) => p,
            Err(true) => return Err(SearchError::Row("an item without its pubDate".into())),
            Err(false) => return Err(SearchError::Row(format!("an item's pubDate {:?} is not a date", i.date_text))),
        };
        let file = self
            .file(r)
            .filter(|u| u.starts_with("magnet:") || u.starts_with("http:") || u.starts_with("https:"))
            .ok_or_else(|| SearchError::Row("an item without a link to its file".into()))?;
        let mut size = self.raw_size(i, r);
        if size == 0 && t.default_size > 0 {
            size = t.default_size;
        }
        let (magnet, infohash) = if self.ezrss {
            (
                i.ez.magnet.clone().filter(|m| !m.trim().is_empty()),
                i.ez.info_hash.clone().filter(|h| !h.trim().is_empty()),
            )
        } else if file.starts_with("magnet:") {
            (Some(file.to_string()), magnet_hash(file))
        } else {
            (None, None)
        };
        let (seeders, peers) = if self.ezrss {
            (count(&i.ez.seeds), count(&i.ez.peers))
        } else {
            let c = if self.seeders_in_description { r.counts } else { Counts::default() };
            (Some(c.seeders.unwrap_or(1)), Some(c.peers.unwrap_or(1)))
        };
        let release = Release {
            title: i.title.clone().unwrap_or_else(|| "Unknown".into()),
            // A feed's guid as given; none: the feed writes the file's link (EXPLAINED
            // `torrentrss-stable-guid`).
            guid: i.guid.clone(),
            download: (!file.starts_with("magnet:")).then(|| file.to_string()),
            magnet,
            infohash,
            details: if self.ezrss {
                i.guid.as_deref().filter(|g| !g.trim().is_empty()).map(|g| base.resolve(g.trim()))
            } else {
                None
            },
            categories: vec![8000],
            size: Some(size),
            seeders,
            published,
            description: i.description.clone(),
            ..Release::default()
        };
        Ok((release, peers))
    }
}

/// An EZRSS count: a whole number, negative as 0; none when it is not one.
fn count(text: &Option<String>) -> Option<u64> {
    text.as_deref().and_then(|t| t.trim().parse::<i64>().ok()).map(|v| u64::try_from(v).unwrap_or(0))
}

/// A magnet's info hash as Prowlarr gives it (upper-case hex): a v1 hash in hex or base32, else
/// a v2 one (`urn:btmh:1220` and 64 hex digits).
fn magnet_hash(magnet: &str) -> Option<String> {
    let query = magnet.split_once('?')?.1;
    let mut v2 = None;
    for (k, v) in query.split('&').filter_map(|p| p.split_once('=')) {
        if !k.eq_ignore_ascii_case("xt") && !k.to_ascii_lowercase().starts_with("xt.") {
            continue;
        }
        let v = dredgr_engine::filter::url_decode(v);
        if let Some(h) = strip_prefix_ci(&v, "urn:btih:") {
            if h.len() == 40 && h.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Some(h.to_ascii_uppercase());
            }
            if h.len() == 32 {
                return base32_hex(h);
            }
        } else if let Some(h) = strip_prefix_ci(&v, "urn:btmh:1220")
            && h.len() == 64
            && h.bytes().all(|b| b.is_ascii_hexdigit())
        {
            v2.get_or_insert_with(|| h.to_ascii_uppercase());
        }
    }
    v2
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    s.get(..prefix.len()).filter(|p| p.eq_ignore_ascii_case(prefix)).map(|_| &s[prefix.len()..])
}

/// A base32 (RFC 4648) hash of 32 characters as 40 upper-case hex digits.
fn base32_hex(text: &str) -> Option<String> {
    let mut bits: u64 = 0;
    let mut n = 0;
    let mut out = String::with_capacity(40);
    for c in text.bytes() {
        let v = match c.to_ascii_uppercase() {
            c @ b'A'..=b'Z' => c - b'A',
            c @ b'2'..=b'7' => c - b'2' + 26,
            _ => return None,
        };
        bits = (bits << 5) | u64::from(v);
        n += 5;
        while n >= 4 {
            n -= 4;
            out.push(char::from(b"0123456789ABCDEF"[((bits >> n) & 0xf) as usize]));
        }
    }
    (out.len() == 40).then_some(out)
}

fn item(doc: &Document, n: NodeId, clock: &Clock<'_>) -> Item {
    let text = |name: &str| child(doc, n, name).map(|c| doc.text(c));
    let date_text = text("pubdate").unwrap_or_default();
    let published = if date_text.trim().is_empty() { Err(true) } else { date(&date_text, clock).ok_or(false) };
    let enclosures: Vec<NodeId> = doc.element_children(n).filter(|&c| doc.name(c) == "enclosure").collect();
    let of_type = |kind: &str| enclosures.iter().copied().find(|&e| doc.attr(e, "type") == Some(kind));
    let enclosure = of_type("application/x-bittorrent")
        .or_else(|| of_type("application/x-bittorrent;x-scheme-handler/magnet"))
        .map(|e| {
            let length = doc.attr(e, "length").and_then(|l| l.trim().parse::<i64>().ok()).unwrap_or(0);
            (doc.attr(e, "url").unwrap_or("").to_string(), length)
        });
    let ez_text = |local: &str| {
        doc.descendants(n).find(|&d| doc.is_element(d) && local_name(doc.name(d)) == local).map(|d| doc.text(d))
    };
    Item {
        guid: text("guid"),
        title: text("title"),
        description: text("description"),
        published,
        date_text,
        link: text("link"),
        has_enclosure: !enclosures.is_empty(),
        enclosure,
        size_element: text("size"),
        ez: EzItem {
            content_length: ez_text("contentlength"),
            info_hash: ez_text("infohash"),
            magnet: ez_text("magneturi"),
            seeds: ez_text("seeds"),
            peers: ez_text("peers"),
        },
    }
}

/// The first child element of that (lower-case, unprefixed) name.
fn child(doc: &Document, n: NodeId, name: &str) -> Option<NodeId> {
    doc.element_children(n).find(|&c| doc.name(c) == name)
}

fn local_name(qualified: &str) -> &str {
    qualified.rsplit_once(':').map_or(qualified, |(_, l)| l)
}

/// Whether the document's DOCTYPE names EZRSS' DTD as its system id.
fn doctype_is_ezrss(text: &str) -> bool {
    let Some(at) = text.find("<!DOCTYPE") else { return false };
    let root = text[at..].find('[').into_iter().chain(text[at..].find('>')).min().map_or(text.len(), |e| at + e);
    let decl = &text[at..root];
    decl.contains(&format!("\"{EZRSS_DTD}\"")) || decl.contains(&format!("'{EZRSS_DTD}'"))
}

/// The feed's text made readable as XML, as Prowlarr's cleaner does: every named reference
/// (`&eacute;`, `&nbsp;`) as the character's number, one that is not an HTML entity as `&`;
/// characters XML does not allow dropped. Unlike Prowlarr's, characters beyond the Basic
/// Multilingual Plane are kept and names with digits (`&frac12;`) read (EXPLAINED
/// `torrentrss-text`).
fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut rest = text;
    while let Some(at) = rest.find(|c: char| c == '&' || !allowed(c)) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let c = rest.chars().next().unwrap_or('&');
        if c != '&' {
            rest = &rest[c.len_utf8()..];
            continue;
        }
        let name_len = rest[1..].bytes().take_while(u8::is_ascii_alphanumeric).count();
        let named = name_len > 0
            && rest.as_bytes()[1].is_ascii_alphabetic()
            && rest.as_bytes().get(1 + name_len) == Some(&b';');
        if !named {
            out.push('&');
            rest = &rest[1..];
            continue;
        }
        let reference = &rest[..name_len + 2];
        let decoded = dredgr_engine::filter::html_decode(reference);
        let ch = if decoded == reference { '&' } else { decoded.chars().next().unwrap_or('&') };
        out.push_str("&#");
        out.push_str(&u32::from(ch).to_string());
        out.push(';');
        rest = &rest[reference.len()..];
    }
    out.push_str(rest);
    out
}

/// A character XML 1.0 allows.
fn allowed(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..)
}

/// A publish date: as .NET's `DateTime.TryParse` reads it (invariant, a date without a zone in
/// UTC), RFC 822's zone names (`EST`, `PDT`) honoured; any other trailing name of 2 to 4
/// capitals dropped and the rest read in UTC, as Prowlarr does with every name (EXPLAINED
/// `torrentrss-dates`).
fn date(text: &str, clock: &Clock<'_>) -> Option<Timestamp> {
    let t = text.trim();
    if let Some(d) = crate::term::date(t, clock) {
        return Some(d);
    }
    let (head, tail) = t.rsplit_once(|c: char| c.is_whitespace())?;
    if !(2..=4).contains(&tail.len()) || !tail.bytes().all(|b| b.is_ascii_uppercase()) {
        return None;
    }
    let offset = match tail {
        "UT" => Some("+0000"),
        "EST" => Some("-0500"),
        "EDT" | "CST" => Some(if tail == "EDT" { "-0400" } else { "-0600" }),
        "CDT" => Some("-0500"),
        "MST" => Some("-0700"),
        "MDT" => Some("-0600"),
        "PST" => Some("-0800"),
        "PDT" => Some("-0700"),
        _ => None,
    };
    match offset {
        Some(o) => crate::term::date(&format!("{} {o}", head.trim_end()), clock),
        None => crate::term::date(head.trim_end(), clock),
    }
}

/// A size in a text, in bytes; 0 when there is none: a text of digits only is bytes; else the
/// first number (`1,234.5`) followed, after at most one other character, by a unit (`KB`, `MB`,
/// `GB`, `TB`, with or without `i`, any case; all powers of 1024) that no letter, digit or `/`
/// follows. Prowlarr's reader, except that `TB` and more than three decimals are read (it gives
/// 0; EXPLAINED `torrentrss-sizes`).
pub fn size(text: &str) -> i64 {
    let t = text.trim();
    if t.is_empty() {
        return 0;
    }
    if t.bytes().all(|b| b.is_ascii_digit()) {
        return t.parse().unwrap_or(0);
    }
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_digit() || (i > 0 && b[i - 1].is_ascii_digit()) || in_decimals(b, i) {
            i += 1;
            continue;
        }
        if let Some(v) = size_at(text, i) {
            return v;
        }
        i += 1;
    }
    0
}

/// Whether position `i` is inside a number's decimals (a `.` and digits before it).
fn in_decimals(b: &[u8], i: usize) -> bool {
    let mut j = i;
    while j > 0 && b[j - 1].is_ascii_digit() {
        j -= 1;
    }
    j > 0 && b[j - 1] == b'.'
}

/// The size whose number starts at `i`, if a unit follows it.
fn size_at(text: &str, i: usize) -> Option<i64> {
    let b = text.as_bytes();
    let digits = |mut j: usize| {
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        j
    };
    let mut j = digits(i);
    while j + 1 < b.len() && b[j] == b',' && b[j + 1].is_ascii_digit() {
        j = digits(j + 1);
    }
    if j + 1 < b.len() && b[j] == b'.' && b[j + 1].is_ascii_digit() {
        j = digits(j + 1);
    }
    let number: String = text[i..j].chars().filter(|&c| c != ',').collect();
    let value: f64 = number.parse().ok()?;
    let after = &text[j..];
    let unit_at = |s: &str| unit(s);
    let (power, used) = unit_at(after).or_else(|| {
        let c = after.chars().next()?;
        if c.is_alphanumeric() || c == '_' {
            return None;
        }
        unit_at(&after[c.len_utf8()..]).map(|(p, u)| (p, u + c.len_utf8()))
    })?;
    if after[used..].chars().next().is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '/') {
        return None;
    }
    let bytes = value * 1024f64.powi(power);
    Some(bytes.round_ties_even() as i64)
}

/// A unit at the start of `s`: its power of 1024 and its length.
fn unit(s: &str) -> Option<(i32, usize)> {
    let b = s.as_bytes();
    let power = match b.first()?.to_ascii_uppercase() {
        b'K' => 1,
        b'M' => 2,
        b'G' => 3,
        b'T' => 4,
        _ => return None,
    };
    match (b.get(1).map(u8::to_ascii_uppercase), b.get(2).map(u8::to_ascii_uppercase)) {
        (Some(b'B'), _) => Some((power, 2)),
        (Some(b'I'), Some(b'B')) => Some((power, 3)),
        _ => None,
    }
}

/// Seeders and peers a description states.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Counts {
    seeders: Option<u64>,
    peers: Option<u64>,
}

impl Counts {
    /// Prowlarr's three counts, each `Label: N` (`Seeders: 12`) else `N label` (`12 seeders`);
    /// seeders else peers less leechers, peers else seeders plus leechers. Prowlarr takes
    /// whichever of the two forms comes first, so `Seeders: 12 Leechers: 3` reads 12 leechers
    /// from `12 Leechers`; dredgr takes the labelled number first and reads `Seeds` as seeders
    /// (EXPLAINED `torrentrss-counts`).
    fn of(text: &str) -> Counts {
        let seeders = labelled(text, &["seeders", "seeder", "seeds", "seed"]);
        let leechers = labelled(text, &["leechers", "leecher"]);
        let peers = labelled(text, &["peers", "peer"]);
        Counts {
            seeders: seeders.or_else(|| Some(peers?.saturating_sub(leechers?))),
            peers: peers.or_else(|| Some(seeders?.saturating_add(leechers?))),
        }
    }
}

/// The number a label gives: `Label: N` (spaces allowed around the colon's right) first, else
/// `N Label` (at least one space); labels compared without case, as whole words.
fn labelled(text: &str, labels: &[&str]) -> Option<u64> {
    let lower = text.to_ascii_lowercase();
    let b = lower.as_bytes();
    let word_at = |at: usize| {
        labels.iter().copied().filter(|l| lower[at..].starts_with(l)).map(str::len).max().filter(|&n| {
            at.checked_sub(1).is_none_or(|p| !b[p].is_ascii_alphanumeric())
                && b.get(at + n).is_none_or(|c| !c.is_ascii_alphanumeric())
        })
    };
    let number = |from: usize| -> Option<u64> {
        let end = b[from..].iter().position(|c| !c.is_ascii_digit()).map_or(b.len(), |p| from + p);
        (end > from).then(|| lower[from..end].parse().ok()).flatten()
    };
    for at in 0..b.len() {
        if !lower.is_char_boundary(at) {
            continue;
        }
        if let Some(n) = word_at(at) {
            let mut j = at + n;
            if b.get(j) == Some(&b':') {
                j += 1;
                while b.get(j).is_some_and(u8::is_ascii_whitespace) {
                    j += 1;
                }
                if let Some(v) = number(j) {
                    return Some(v);
                }
            }
        }
    }
    let mut at = 0;
    while at < b.len() {
        if b[at].is_ascii_digit() && (at == 0 || !b[at - 1].is_ascii_digit()) {
            let end = b[at..].iter().position(|c| !c.is_ascii_digit()).map_or(b.len(), |p| at + p);
            let mut j = end;
            while b.get(j).is_some_and(u8::is_ascii_whitespace) {
                j += 1;
            }
            if j > end && j < b.len() && word_at(j).is_some() {
                return lower[at..end].parse().ok();
            }
            at = end;
        } else {
            at += 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tracker(settings: &[(&str, &str)]) -> TorrentRss {
        let get = |k: &str| settings.iter().find(|(n, _)| *n == k).map_or("", |(_, v)| *v);
        TorrentRss::new("http://feed.test/rss.php?passkey=k".into(), get).expect("valid settings")
    }

    fn answer(body: &str) -> Response {
        Response {
            status: 200,
            headers: vec![("Content-Type".into(), "application/rss+xml".into())],
            body: body.as_bytes().to_vec(),
        }
    }

    fn run(t: &TorrentRss, body: &str) -> (Result<Outcome, SearchError>, Option<String>) {
        let zone = FixedZone(0);
        let q = Query::default();
        let mut s = t.search(&q, Clock { now: Timestamp(1_800_000_000), zone: &zone });
        let Step::Request(req) = s.step() else { panic!("asks the feed") };
        assert_eq!(req.url, "http://feed.test/rss.php?passkey=k");
        s.feed(answer(body));
        let refusal = s.refusal().map(str::to_string);
        let Step::Done(out) = s.step() else { panic!("done") };
        (out, refusal)
    }

    fn feed(items: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><rss version="2.0"><channel><title>x</title>{items}</channel></rss>"#
        )
    }

    fn enclosed(i: u32, extra: &str) -> String {
        format!(
            r#"<item><title>Show.S01E{i:02}</title><guid>g{i}</guid><pubDate>Mon, 10 Nov 2025 12:00:00 +0000</pubDate><enclosure url="/dl/{i}.torrent" type="application/x-bittorrent" length="{}"/>{extra}</item>"#,
            1_468_006_400 + u64::from(i)
        )
    }

    /// Sizes as Prowlarr reads them (golden `size-formats`, `link-desc`, `size-el-cap`), with
    /// `TB` and four decimals read (EXPLAINED `torrentrss-sizes`).
    #[test]
    fn sizes_are_read_as_prowlarrs() {
        for (text, want) in [
            ("Size: 1,234.5 MB", 1_294_467_072),
            ("1.5 GiB", 1_610_612_736),
            ("700 MB", 734_003_200),
            ("4.2GB", 4_509_715_661),
            ("Size 3.10 GB / 2 files", 3_328_599_654),
            ("Total size: 1024 KB and 3.4 GB", 1_048_576),
            ("512.123 MB", 536_999_887),
            ("1.5 gb", 1_610_612_736),
            ("Size:1.1GB", 1_181_116_006),
            ("1 468 006 400 bytes", 0),
            ("<b>Size:</b> 2.2 GB<br/>Seeders: 5", 2_362_232_013),
            ("Size: 1.37 GB", 1_471_026_299),
            ("700 MiB", 734_003_200),
            ("3,000 MB", 3_145_728_000),
            ("1471152131", 1_471_152_131),
            ("", 0),
            ("1.5 GB/s", 0),
            ("1.5 GBs", 0),
            // dredgr's: Prowlarr gives 0.
            ("2.5 TB", 2_748_779_069_440),
            ("Size: 1.2345 GB", 1_325_534_282),
        ] {
            assert_eq!(size(text), want, "{text}");
        }
    }

    /// Seeders and peers from a description (golden `seeders-desc`): Prowlarr's where its
    /// leftmost match is the labelled one; otherwise the labelled number (EXPLAINED
    /// `torrentrss-counts`).
    #[test]
    fn counts_are_read_from_the_description() {
        let c = |t: &str| {
            let c = Counts::of(t);
            (c.seeders, c.peers)
        };
        assert_eq!(c("12 seeders, 4 leechers"), (Some(12), Some(16)));
        assert_eq!(c("seeder: 1"), (Some(1), None));
        assert_eq!(c("0 seeders 0 leechers"), (Some(0), Some(0)));
        assert_eq!(c("nothing"), (None, None));
        assert_eq!(c("Leechers: 2"), (None, None));
        assert_eq!(c("SEEDERS:   44"), (Some(44), None));
        // Prowlarr: 12 and 24, 0 and 20, 5 and 5, none and 7.
        assert_eq!(c("Seeders: 12 Leechers: 3"), (Some(12), Some(15)));
        assert_eq!(c("Peers: 20 Leechers: 5"), (Some(15), Some(20)));
        assert_eq!(c("Seeders: 5 Peers: 30"), (Some(5), Some(30)));
        assert_eq!(c("Seeds: 7 Peers: 9"), (Some(7), Some(9)));
        assert_eq!(c("Seed time: 72 hours"), (None, None));
    }

    /// Dates (golden `dates`, `bad-date`): .NET's reading in UTC; RFC 822's zone names honoured
    /// (Prowlarr reads `EST` as UTC); an unknown name dropped.
    #[test]
    fn dates_are_read() {
        let utc = FixedZone(0);
        let clock = Clock { now: Timestamp(1_800_000_000), zone: &utc };
        let noon = 1_762_776_000;
        for (text, want) in [
            ("2025-11-10T12:00:00Z", Some(noon)),
            ("Mon, 10 Nov 2025 12:00:00 GMT", Some(noon)),
            ("Mon, 10 Nov 2025 12:00:00 +0530", Some(noon - 19_800)),
            ("2025-11-10 12:00:00", Some(noon)),
            ("Mon, 10 Nov 2025 12:00:00 -0800", Some(noon + 28_800)),
            ("11/10/2025 12:00:00", Some(noon)),
            ("10 Nov 2025 12:00:00 EST", Some(noon + 18_000)),
            ("10 Nov 2025 12:00:00 PDT", Some(noon + 25_200)),
            ("10 Nov 2025 12:00:00 CET", Some(noon)),
            ("not a date", None),
        ] {
            assert_eq!(date(text, &clock).map(|t| t.0), want, "{text}");
        }
    }

    /// The cleaner (golden `entities`): named references as numbers, unknown ones `&`,
    /// characters XML refuses dropped, others kept.
    #[test]
    fn text_is_cleaned_as_prowlarrs() {
        assert_eq!(
            clean("Caf&#233; &amp; &eacute;&nbsp;&bogus; a&b &amp;amp;"),
            "Caf&#233; &#38; &#233;&#160;&#38; a&b &#38;amp;"
        );
        assert_eq!(clean("Ctrl\u{1}Char\u{b}x \u{1f600} &frac12;"), "CtrlCharx \u{1f600} &#189;");
    }

    /// The common shape: the file in the enclosure, its length as the size, seeders and peers 1,
    /// Other; links resolved against the feed; the passkey and cookie kept out of logs.
    #[test]
    fn a_common_feed_is_read() {
        let t = tracker(&[("cookie", "uid=1; pass=c")]);
        assert_eq!(t.cookie.as_deref(), Some("uid=1; pass=c"));
        assert_eq!(t.secrets(), ["passkey=k", "uid=1; pass=c"]);
        let (out, refusal) = run(&t, &feed(&(1..=3).map(|i| enclosed(i, "")).collect::<String>()));
        let out = out.expect("read");
        assert_eq!(refusal, None);
        let r = out.releases.to_vec();
        assert_eq!(r.len(), 3);
        assert_eq!(
            (
                r[0].title.as_str(),
                r[0].guid.as_deref(),
                r[0].download.as_deref(),
                r[0].size,
                r[0].seeders,
                r[0].categories.as_slice()
            ),
            (
                "Show.S01E01",
                Some("g1"),
                Some("http://feed.test/dl/1.torrent"),
                Some(1_468_006_401),
                Some(1),
                &[8000][..]
            )
        );
        assert_eq!(out.releases.get(0).expect("one").peers(), Some(1));
    }

    /// What Prowlarr refuses at the add, found from one answer (golden
    /// `torrentrss_refuses_prowlarrs_feeds`); the search still answers what it reads.
    #[test]
    fn refusals_are_prowlarrs() {
        let t = tracker(&[]);
        let linked = |i: u32, extra: &str| {
            format!(
                r#"<item><title>T{i}</title><guid>g{i}</guid><pubDate>Mon, 10 Nov 2025 12:00:00 +0000</pubDate><link>http://feed.test/{i}.torrent</link>{extra}</item>"#
            )
        };
        let msg = |s: &str| Some(format!("{NOT_SUPPORTED}{s}"));
        assert_eq!(run(&t, &feed("")).1, msg("Empty feed, cannot check if feed is parsable."));
        assert_eq!(
            run(&t, &feed(&(1..=3).map(|i| linked(i, "")).collect::<String>())).1,
            msg("Feed doesn't contain the release content size.")
        );
        assert_eq!(run(&tracker(&[("allowZeroSize", "true")]), &feed(&linked(1, ""))).1, None);
        assert_eq!(
            run(&t, &feed(&(1..=3).map(|i| linked(i, "<description>Size: 1.5 MB</description>")).collect::<String>()))
                .1,
            msg("Feed doesn't contain the release content size.")
        );
        assert_eq!(
            run(
                &t,
                &feed(
                    &(1..=4)
                        .map(|i| linked(i, if i <= 2 { "<description>Size: 1.5 GB</description>" } else { "" }))
                        .collect::<String>()
                )
            )
            .1,
            msg("Feed doesn't contain the release content size.")
        );
        let most = run(
            &t,
            &feed(
                &(1..=5)
                    .map(|i| linked(i, if i <= 3 { "<description>Size: 1.5 GB</description>" } else { "" }))
                    .collect::<String>(),
            ),
        );
        assert_eq!(most.1, None);
        assert_eq!(
            most.0.expect("read").releases.to_vec().iter().map(|r| r.size.unwrap_or(-1)).collect::<Vec<_>>(),
            [1_610_612_736, 1_610_612_736, 1_610_612_736, 0, 0]
        );
        let dup = enclosed(1, "") + &enclosed(2, "").replace("<guid>g2</guid>", "<guid>g1</guid>");
        assert_eq!(run(&t, &feed(&dup)).1, msg("Feed contains releases with same guid, rejecting malformed rss feed."));
        let untitled = enclosed(1, "") + &enclosed(2, "").replace("Show.S01E02", " ");
        assert_eq!(run(&t, &feed(&untitled)).1, msg("Feed contains releases without title."));
        let wrong = enclosed(1, "").replace("application/x-bittorrent", "application/octet-stream");
        let (out, refusal) = run(&t, &feed(&wrong));
        assert_eq!(refusal, msg("Failed to find a valid download url in the feed."));
        assert!(matches!(out, Err(SearchError::Row(_))), "{out:?}");
        let undated =
            enclosed(1, "") + &enclosed(2, "").replace("<pubDate>Mon, 10 Nov 2025 12:00:00 +0000</pubDate>", "");
        let (out, refusal) = run(&t, &feed(&undated));
        assert_eq!(
            refusal,
            msg(
                "Unable to parse indexer: Each item in the RSS feed must have a pubDate element with a valid publish date."
            )
        );
        assert_eq!(out.expect("the dated one").releases.len(), 1);
        let bad = enclosed(1, "") + &enclosed(2, "").replace("Mon, 10 Nov 2025 12:00:00 +0000", "not a date");
        let (out, refusal) = run(&t, &feed(&bad));
        assert_eq!((refusal, out.expect("the dated one").releases.len()), (None, 1));
        assert!(matches!(run(&t, "this is not xml").0, Err(SearchError::Response(_))), "not a feed at all");
        assert!(run(&t, r#"<?xml version="1.0"?><rss version="2.0"></rss>"#).1.is_some());
    }

    /// The enclosure under 2 MiB (the `.torrent` file's length) gives way to a `size` element,
    /// then to the description; the default size fills a missing one.
    #[test]
    fn the_size_is_found_where_the_feed_has_it() {
        let t = tracker(&[]);
        let small = |i: u32, extra: &str| {
            enclosed(i, extra).replace(&format!("length=\"{}\"", 1_468_006_400 + u64::from(i)), "length=\"15000\"")
        };
        let sizes = |body: String, t: &TorrentRss| {
            run(t, &feed(&body))
                .0
                .expect("read")
                .releases
                .to_vec()
                .iter()
                .map(|r| r.size.unwrap_or(-1))
                .collect::<Vec<_>>()
        };
        assert_eq!(sizes((1..=2).map(|i| small(i, "<size>1468006400</size>")).collect(), &t), [1_468_006_400; 2]);
        assert_eq!(
            sizes((1..=2).map(|i| small(i, &format!("<description>Size: {i}.5 GB</description>"))).collect(), &t),
            [1_610_612_736, 2_684_354_560]
        );
        let linked = |i: u32| {
            format!(
                r#"<item><title>T{i}</title><guid>g{i}</guid><pubDate>Mon, 10 Nov 2025 12:00:00 +0000</pubDate><link>http://feed.test/{i}.torrent</link></item>"#
            )
        };
        assert_eq!(
            sizes((1..=2).map(linked).collect(), &tracker(&[("allowZeroSize", "true"), ("defaultReleaseSize", "512")])),
            [536_870_912; 2]
        );
        assert_eq!(
            sizes((1..=2).map(linked).collect(), &tracker(&[("allowZeroSize", "true"), ("defaultReleaseSize", "0.5")])),
            [524_288; 2]
        );
    }

    /// EZRSS (golden `ezrss`, `ezrss-dtd`): its namespace or DTD; its length, seeds, peers, hash
    /// and magnet; the guid as the details link.
    #[test]
    fn ezrss_is_read() {
        let t = tracker(&[]);
        let item = |i: u32| {
            format!(
                r#"<item><title>T{i}</title><guid>http://feed.test/details.php?id={i}</guid><pubDate>Mon, 10 Nov 2025 12:00:00 +0000</pubDate><enclosure url="http://feed.test/{i}.torrent" type="application/x-bittorrent" length="0"/><torrent:contentLength>1468006400</torrent:contentLength><torrent:infoHash>00000000000000000000000000000000000FEED{i}</torrent:infoHash><torrent:magnetURI><![CDATA[magnet:?xt=urn:btih:x&dn=y]]></torrent:magnetURI><torrent:seeds>1{i}</torrent:seeds><torrent:peers>3{i}</torrent:peers></item>"#
            )
        };
        let body = format!(
            r#"<?xml version="1.0"?><rss version="2.0" xmlns:torrent="{EZRSS}"><channel>{}{}</channel></rss>"#,
            item(1),
            item(2)
        );
        let (out, refusal) = run(&t, &body);
        let out = out.expect("read");
        assert_eq!(refusal, None);
        let r = out.releases.to_vec();
        assert_eq!(
            (r[0].size, r[0].seeders, r[0].infohash.as_deref(), r[0].details.as_deref()),
            (
                Some(1_468_006_400),
                Some(11),
                Some("00000000000000000000000000000000000FEED1"),
                Some("http://feed.test/details.php?id=1")
            )
        );
        assert_eq!(out.releases.get(1).expect("two").peers(), Some(32));
        let dtd = body
            .replacen(&format!(" xmlns:torrent=\"{EZRSS}\""), "", 1)
            .replace("<torrent:", "<")
            .replace("</torrent:", "</")
            .replacen(
                "<rss",
                &format!(r#"<!DOCTYPE torrent PUBLIC "-//bitTorrent//DTD torrent 0.1//EN" "{EZRSS_DTD}"><rss"#),
                1,
            );
        assert_eq!(run(&t, &dtd).0.expect("read").releases.to_vec()[0].seeders, Some(11));
        let none = format!(
            r#"<?xml version="1.0"?><rss version="2.0" xmlns:torrent="{EZRSS}"><channel>{}</channel></rss>"#,
            item(1).replace("T1", "No items exist - Try again later")
        );
        let (out, refusal) = run(&t, &none);
        assert_eq!(
            (out.expect("empty").releases.len(), refusal.as_deref()),
            (0, Some("Indexer feed is not supported: Unable to parse indexer: No results were found"))
        );
    }

    /// A magnet as the file: its info hash in upper-case hex (base32 decoded), no file link.
    #[test]
    fn magnets_give_their_hash() {
        assert_eq!(
            magnet_hash("magnet:?xt=urn:btih:0000000000000000000000000000000000abcdef&dn=x").as_deref(),
            Some("0000000000000000000000000000000000ABCDEF")
        );
        assert_eq!(
            magnet_hash("magnet:?xt=urn:btih:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAB").as_deref(),
            Some("0000000000000000000000000000000000000001")
        );
        assert_eq!(
            magnet_hash(&format!("magnet:?xt=urn:btmh:1220{}", "ab".repeat(32))).as_deref(),
            Some("AB".repeat(32).as_str())
        );
        assert_eq!(magnet_hash("magnet:?dn=x"), None);
        let t = tracker(&[]);
        let item = r#"<item><title>T</title><guid>g</guid><pubDate>Mon, 10 Nov 2025 12:00:00 +0000</pubDate><link>magnet:?xt=urn:btih:0000000000000000000000000000000000abcdef&amp;dn=x</link><description>Size: 1.5 GB</description></item>"#;
        let r = run(&t, &feed(item)).0.expect("read").releases.to_vec();
        assert_eq!(
            (r[0].download.as_deref(), r[0].magnet.as_deref(), r[0].infohash.as_deref()),
            (
                None,
                Some("magnet:?xt=urn:btih:0000000000000000000000000000000000abcdef&dn=x"),
                Some("0000000000000000000000000000000000ABCDEF")
            )
        );
    }

    /// Only an RSS search asks: a term, an id or a category the feed lacks answers empty.
    #[test]
    fn only_rss_searches_ask() {
        let t = tracker(&[]);
        assert!(t.asks(&Query::default()));
        assert!(t.asks(&Query { categories: vec![5000, 8000], ..Query::default() }));
        assert!(!t.asks(&Query { q: Some("show".into()), ..Query::default() }));
        assert!(!t.asks(&Query { tvdbid: Some("1".into()), ..Query::default() }));
        assert!(!t.asks(&Query { categories: vec![5000], ..Query::default() }));
        assert!(TorrentRss::new("http://f.test/".into(), |k| if k == "cookie" { "garbage" } else { "" }).is_err());
        assert!(
            TorrentRss::new("http://f.test/".into(), |k| if k == "defaultReleaseSize" { "lots" } else { "" }).is_err()
        );
    }

    /// A file on the feed's own host is fetched with the cookie (observed `cookie`: Prowlarr
    /// sends it); one elsewhere, a magnet, or any file without a cookie set is fetched as linked.
    #[test]
    fn the_cookie_goes_only_to_the_feeds_host() {
        let t = tracker(&[("cookie", "uid=1; pass=x")]);
        let mut g = t.grab("HTTP://Feed.test/dl/1.torrent").expect("the feed's host");
        let Step::Request(req) = g.step() else { panic!("asks the file") };
        assert_eq!(
            (req.url.as_str(), req.headers),
            ("HTTP://Feed.test/dl/1.torrent", vec![("Cookie".to_string(), "uid=1; pass=x".to_string())])
        );
        for other in [
            "http://feed.test:8080/dl/1.torrent",
            "https://feed.test/dl/1.torrent",
            "http://other.test/dl/1.torrent",
            "http://feed.test.other.test/x",
            "magnet:?xt=urn:btih:00",
        ] {
            assert!(t.grab(other).is_none(), "{other}");
        }
        assert!(tracker(&[]).grab("http://feed.test/dl/1.torrent").is_none());
    }
}
