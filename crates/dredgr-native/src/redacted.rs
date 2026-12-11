//! Redacted and Orpheus, the Gazelle base's music trackers, whose protocol
//! Prowlarr 2.7.0.5723's `Indexers/Definitions/Redacted.cs`, `Orpheus.cs` and
//! `Gazelle/GazelleApi.cs` speak (read as data, the custom-code rule); no API documentation could
//! be read without an account. Checked against Prowlarr in the mock: goldens
//! `native/redacted.json`, `orpheus.json` and their `-clock.json` (`cargo xt compare native
//! redacted|orpheus`), replayed by `compare_native::replay`. One reader for both:
//! Orpheus is Redacted's protocol but for what its [`Site`] sets.
//!
//! - No login: every request to the site carries the API key, trimmed, as `Authorization`
//!   (Orpheus: `token <key>`; files and their redirects too; never to another host).
//! - Search: `GET ajax.php?[artistname=..&][groupname=..&][year=..&]action=browse&order_by=time
//!   &order_way=desc[&searchstr=..][&filter_cat[n]=1..][&freetorrent=4]`: a music search's
//!   artist (not `VA`), album and year first, the term sanitized (dots kept), each mapped
//!   category (a parent asks its children). Movie and TV searches, a book's author and
//!   categories the site lacks ask nothing (the caps); no pages. Redirects followed (the fifth
//!   fails; Orpheus: none, a redirect fails the search); a 401 asked once more; a 5xx three
//!   times (the transport's). Orpheus has no freeload filter, and `isFreeload` means nothing.
//! - Answer: read as Newtonsoft reads it into Prowlarr's classes ([`Newton`]). A status other
//!   than 200 or a type other than JSON fails; a `status` other than `success` or no `response`
//!   is no releases; no `results` fails. Music groups give a row per torrent, any other group
//!   is one row (its `groupTime` seconds; Orpheus also reads a date there). Newest first (a torrent without a time last, dated by the search), an RSS
//!   fetch cut to 50, others whole (`limit` not applied, as Prowlarr; the site has no pages to
//!   ask for the rest). A row that cannot be read is left out (`rows-left-out`; a group's
//!   failure: all of its rows).
//! - Grab: the link with the key, redirects followed; with tokens "preferred" a page saying no
//!   token can be spent asks again without `usetoken` (EXPLAINED `redacted-token-retry`).

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping, custom_id};
use dredgr_engine::date::{Clock, Timestamp, UTC};
use dredgr_engine::definition::Privacy;
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases, tags};
use dredgr_engine::search::{Grabbed, Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};
use serde::de::{IgnoredAny, MapAccess};

use crate::newton::{Fields, Item, ListOf, Newton, Unused, read_unused};
use crate::{Rows, Setting, SettingKind, Spec, push_pair, term};

/// When a freeleech token is spent (Prowlarr's `RedactedFreeleechTokenAction`).
const TOKENS: &[(&str, &str)] = &[("0", "Never"), ("1", "Preferred"), ("2", "Required")];

const KEY: Setting = Setting {
    name: "apikey",
    label: "API Key",
    kind: SettingKind::Password,
    help: "API Key from the Site (Found in Settings => Access Settings)",
    required: true,
    default: "",
};
const USE_TOKENS: Setting = Setting {
    name: "useFreeleechToken",
    label: "Use Freeleech Tokens",
    kind: SettingKind::Select(TOKENS),
    help: "When to use freeleech tokens",
    required: false,
    default: "0",
};

/// What sets one of these sites apart (the rest is the one protocol).
#[derive(Debug)]
pub struct Site {
    pub spec: Spec,
    /// What the `Authorization` header puts before the key.
    scheme: &'static str,
    /// The site has freeload torrents: a `freeloadOnly` setting, `isFreeload` free and uploading
    /// nothing (Redacted's; Orpheus has no such setting and ignores the flag, observed `rows`).
    freeload: bool,
    /// A search's redirect is followed (Redacted's); otherwise it fails the search, one request
    /// (Orpheus', observed `redirect-other`, `redirect-login`).
    follows: bool,
    /// A non-music group's `groupTime` that is not seconds is read as a date (Orpheus'; Redacted
    /// reads its digits, observed `nm-time-*`).
    dated_groups: bool,
}

pub const REDACTED: Site = Site {
    spec: Spec {
        id: "redacted",
        name: "Redacted",
        implementation: "Redacted",
        description: "REDActed (Aka.PassTheHeadPhones) is one of the most well-known music trackers.",
        language: "en-US",
        links: &["https://redacted.sh/"],
        legacy: &["https://redacted.ch/"],
        privacy: Privacy::Private,
        settings: &[
            KEY,
            USE_TOKENS,
            Setting {
                name: "freeloadOnly",
                label: "Freeload Only",
                kind: SettingKind::Checkbox,
                help: "Search freeload torrents only. End date: 31 January 2024, 23:59 UTC.",
                required: false,
                default: "false",
            },
        ],
        compared_with: "3.1.0.5799",
        declared: &[
            "native-force-save",
            "native-add-empty",
            "rows-left-out",
            "redacted-out-of-range",
            "redacted-token-retry",
        ],
        pages: false,
        lengths: &[],
        query_limit: None,
    },
    scheme: "",
    freeload: true,
    follows: true,
    dated_groups: false,
};

pub const ORPHEUS: Site = Site {
    spec: Spec {
        id: "orpheus",
        name: "Orpheus",
        implementation: "Orpheus",
        description: "Orpheus (APOLLO) is a Private Torrent Tracker for MUSIC",
        language: "en-US",
        links: &["https://orpheus.network/"],
        legacy: &[],
        privacy: Privacy::Private,
        settings: &[KEY, USE_TOKENS],
        compared_with: "3.1.0.5799",
        declared: &[
            "native-force-save",
            "native-add-empty",
            "rows-left-out",
            "orpheus-out-of-range",
            "orpheus-token-retry",
            "orpheus-group-time",
        ],
        pages: false,
        lengths: &[],
        query_limit: None,
    },
    scheme: "token ",
    freeload: false,
    follows: false,
    dated_groups: true,
};

/// Every site built here.
pub const SITES: &[&Site] = &[&REDACTED, &ORPHEUS];

/// Least time between two requests (Prowlarr's `RateLimit` for both).
pub const SPACING: Duration = Duration::from_secs(3);

/// What the caps offer (Prowlarr's; the site takes no page size).
const PAGE: u32 = 50;

/// The releases an RSS fetch keeps, newest first (Prowlarr's `CleanupReleases`, observed
/// `paging`).
const RSS_KEEP: usize = 50;

/// Redirects a search or a file's link may take (Prowlarr's: the fifth ends it, observed
/// `redirect-other`).
const MAX_REDIRECTS: u32 = 4;

/// What a file asked with a token says when the token cannot be spent (Prowlarr's four).
const NO_TOKEN: [&str; 4] = [
    "You do not have any freeleech tokens left.",
    "You do not have enough freeleech tokens",
    "This torrent is too large.",
    "You cannot use tokens here",
];

/// The site's categories: its id, the standard category, its name (Prowlarr's caps); each also
/// offered as its custom category.
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("1", 3000, "Music"),
    ("2", 4000, "Applications"),
    ("3", 7020, "E-Books"),
    ("4", 3030, "Audiobooks"),
    ("5", 8000, "E-Learning Videos"),
    ("6", 8000, "Comedy"),
    ("7", 7030, "Comics"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TokenUse {
    Never,
    Preferred,
    Required,
}

#[derive(Debug)]
pub struct Redacted {
    pub(crate) site: &'static Site,
    pub(crate) base: String,
    /// The key, trimmed (observed `key-spaces`).
    key: String,
    /// The `Authorization` header's value: the key after the site's scheme.
    auth: String,
    tokens: TokenUse,
    freeload: bool,
    pub(crate) caps: Caps,
}

impl Redacted {
    /// Refused: a key with characters outside ASCII, which a request header cannot carry (a
    /// blank key is refused as required, observed `add-none`, `add-blank`).
    pub(crate) fn new<'s>(
        site: &'static Site,
        base: String,
        get: impl Fn(&str) -> &'s str,
    ) -> Result<Redacted, String> {
        let key = get("apikey").trim().to_string();
        if !key.is_ascii() {
            return Err(format!(
                "{}: setting apikey has characters outside ASCII, which a request header cannot carry",
                site.spec.name
            ));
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
            music: Mode { params: vec!["q", "artist", "album", "year"] },
            book: Mode { params: vec!["q"] },
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        let tokens = match get("useFreeleechToken").trim() {
            "1" => TokenUse::Preferred,
            "2" => TokenUse::Required,
            _ => TokenUse::Never,
        };
        let auth = format!("{}{key}", site.scheme);
        Ok(Redacted { site, base, key, auth, tokens, freeload: site.freeload && get("freeloadOnly") == "true", caps })
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        let mut s = vec![self.key.as_str()];
        s.retain(|x| !x.is_empty());
        s
    }

    /// The search's address; none when the site is not asked (a mode, parameter or category the
    /// caps lack: observed `modes-c`, `cats-b`).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) || matches!(q.kind, SearchType::Movie | SearchType::Tv) {
            return None;
        }
        let mut url = format!("{}ajax.php?", self.base);
        if q.kind == SearchType::Music {
            fn given(v: &Option<String>) -> Option<&str> {
                v.as_deref().filter(|v| !v.trim().is_empty())
            }
            // `VA` (exactly) asks for no artist (observed `music-va`; `va` sent).
            if let Some(artist) = given(&q.artist).filter(|a| *a != "VA") {
                push_pair(&mut url, "artistname", artist);
            }
            if let Some(album) = given(&q.album) {
                push_pair(&mut url, "groupname", album);
            }
            if let Some(year) = q.year.as_deref().and_then(|y| y.trim().parse::<i32>().ok()) {
                push_pair(&mut url, "year", &year.to_string());
            }
        }
        for (k, v) in [("action", "browse"), ("order_by", "time"), ("order_way", "desc")] {
            push_pair(&mut url, k, v);
        }
        let term = term::sanitized(q.q.as_deref().unwrap_or(""));
        if !term.trim().is_empty() {
            push_pair(&mut url, "searchstr", term.trim());
        }
        for c in self.caps.map.tracker_categories(&q.categories) {
            push_pair(&mut url, &format!("filter_cat[{c}]"), "1");
        }
        if self.freeload {
            push_pair(&mut url, "freetorrent", "4");
        }
        Some(url)
    }

    pub(crate) fn search<'a>(&'a self, query: &Query, clock: Clock<'a>) -> SearchRun<'a> {
        let url = self.search_url(query);
        SearchRun {
            t: self,
            url,
            hops: 0,
            asked_401: false,
            waiting: false,
            result: None,
            categories: query.categories.clone(),
            rss: is_rss(query),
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

    /// Whether `url` is on the site (the key goes there only).
    fn on_site(&self, url: &str) -> bool {
        let origin = |u: &str| {
            u.split_once("://").map(|(s, rest)| {
                (s.to_ascii_lowercase(), rest.split(['/', '?', '#']).next().unwrap_or("").to_ascii_lowercase())
            })
        };
        origin(url).is_some_and(|o| Some(o) == origin(&self.base))
    }
}

/// Whether a search is an RSS fetch (cut to 50): no term, no music or book parameters, no id.
fn is_rss(q: &Query) -> bool {
    let blank = |v: &Option<String>| v.as_deref().is_none_or(|v| v.trim().is_empty());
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
        &q.artist,
        &q.album,
        &q.year,
        &q.author,
        &q.title,
        &q.label,
        &q.track,
        &q.genre,
        &q.publisher,
    ];
    given.iter().all(|v| blank(v))
}

fn is_redirect(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

/// A redirect's target against `from`; none without a `Location`.
fn location(from: &str, resp: &Response) -> Option<String> {
    resp.header("location")
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| dredgr_engine::release::resolve_url(from, l))
}

/// A search in progress: one request, Redacted's redirects followed.
pub struct SearchRun<'a> {
    t: &'a Redacted,
    /// The address to ask next; none when the site is not asked.
    url: Option<String>,
    hops: u32,
    /// A 401 was asked once more.
    asked_401: bool,
    waiting: bool,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
    rss: bool,
    clock: Clock<'a>,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        assert!(!self.waiting, "{}: stepped while an answer is owed", self.t.site.spec.name);
        if let Some(r) = self.result.take() {
            return Step::Done(r);
        }
        match &self.url {
            Some(url) => {
                self.waiting = true;
                Step::Request(self.t.request(url, true))
            }
            None => Step::Done(Ok(Outcome::default())),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert!(self.waiting, "{}: an answer nobody asked for", self.t.site.spec.name);
        self.waiting = false;
        let url = self.url.clone().unwrap_or_default();
        self.result = Some(match resp.status {
            s if is_redirect(s) && self.t.site.follows => match location(&url, &resp) {
                Some(_) if self.hops >= MAX_REDIRECTS => Err(SearchError::Redirects(format!(
                    "the site redirected the search more than {MAX_REDIRECTS} times"
                ))),
                Some(to) => {
                    self.hops += 1;
                    self.url = Some(to);
                    return;
                }
                None => Err(SearchError::Status(s)),
            },
            // The key turned away: asked once more, as Prowlarr does (observed `e401`).
            401 if !self.asked_401 => {
                self.asked_401 = true;
                return;
            }
            200 => read(self.t, &resp, &self.categories, self.rss, &self.clock),
            s => Err(SearchError::Status(s)),
        });
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }

    pub(crate) fn name(&self) -> &'static str {
        self.t.site.spec.name
    }
}

/// A search's answer read: Prowlarr's checks, then its rows newest first.
fn read(
    t: &Redacted,
    resp: &Response,
    requested: &[u32],
    rss: bool,
    clock: &Clock<'_>,
) -> Result<Outcome, SearchError> {
    let content_type = resp.header("content-type").unwrap_or("");
    if !content_type.contains("application/json") {
        return Err(SearchError::Response(format!(
            "Unexpected response header {content_type} from indexer request, expected application/json"
        )));
    }
    let name = t.site.spec.name;
    let answer: Item<Answer> = crate::strict::from_slice_newtonsoft(&resp.body, content_type)
        .map_err(|e| SearchError::Response(format!("{name}'s answer is not JSON as expected: {e}")))?;
    let not_read = |why: &str| SearchError::Response(format!("{name}'s answer cannot be read: {why}"));
    let Item::Is(answer) = answer else { return Err(not_read("it is not an object")) };
    let status = answer.status.text("status").map_err(|e| not_read(&e))?;
    let body = match answer.response {
        Item::Is(b) => Some(b),
        Item::Null => None,
        Item::Other => return Err(not_read("`response` is not an object")),
    };
    if let Some(b) = &body {
        b.current_page.clone().text("currentPage").and(b.pages.clone().text("pages")).map_err(|e| not_read(&e))?;
    }
    // Not `success` (as written), or no `response`: no releases (observed `failure`,
    // `status-upper`, `status-missing`, `response-null`).
    let Some(body) = body.filter(|_| status.as_deref() == Some("success")) else { return Ok(Outcome::default()) };
    let groups = match body.results {
        ListOf::Items(groups) => groups,
        // Observed `results-null`, `results-missing`.
        _ => return Err(not_read("`response.results` is not a list")),
    };
    let mut rows = Rows::default();
    let mut page: Vec<(i64, Release, u64)> = Vec::new();
    for g in groups {
        let mut g = match g {
            Item::Is(g) => g,
            Item::Null => {
                rows.count::<()>(Err(SearchError::Row("a group that is null".into())))?;
                continue;
            }
            Item::Other => {
                rows.count::<()>(Err(SearchError::Row("a group that is not an object".into())))?;
                continue;
            }
        };
        let torrents = std::mem::take(&mut g.torrents);
        let info = match group_info(t.site.freeload, &g, &torrents) {
            Ok(info) => info,
            Err(why) => {
                // Every row of a group that cannot be read is left out with it.
                let n = match &torrents {
                    ListOf::Items(ts) => ts.len().max(1),
                    _ => 1,
                };
                for _ in 0..n {
                    rows.count::<()>(Err(SearchError::Row(why.clone())))?;
                }
                continue;
            }
        };
        match torrents {
            ListOf::Items(ts) => {
                for r in ts {
                    if let Some(Some(x)) = rows.count(music(t, &info, r, requested, clock.now))? {
                        page.push(x);
                    }
                }
            }
            // Any other category: the group is the one row (observed `rows`).
            _ => {
                if let Some(Some(x)) = rows.count(single(t, &info, requested, clock))? {
                    page.push(x);
                }
            }
        }
    }
    // Newest first, ties in the site's order (a stable sort).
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

/// A group's properties as Prowlarr's `GazelleRelease` converts them (each the first failure
/// fails the group).
pub(crate) struct GroupInfo {
    pub(crate) id: Option<String>,
    pub(crate) name: Option<String>,
    pub(crate) torrent_id: i32,
    pub(crate) size: Option<String>,
    pub(crate) files: i32,
    pub(crate) snatches: Option<i32>,
    pub(crate) seeders: Option<String>,
    pub(crate) leechers: Option<String>,
    pub(crate) category: Option<String>,
    pub(crate) artist: Option<String>,
    pub(crate) year: Option<String>,
    release_type: Option<String>,
    pub(crate) time: Option<String>,
    /// The group's `cover` (the Gazelle base's poster).
    pub(crate) cover: Option<String>,
    pub(crate) flags: Flags,
}

/// A row's free flags and whether a token can be spent on it.
#[derive(Clone, Copy)]
pub(crate) struct Flags {
    pub(crate) free: bool,
    pub(crate) neutral: bool,
    freeload: bool,
    pub(crate) personal: bool,
    pub(crate) token: bool,
}

impl Flags {
    /// The flags as read; `isFreeload` read (a value it cannot be fails) but kept only where the
    /// site has freeload torrents (`freeload`).
    pub(crate) fn read(
        freeload_site: bool,
        free: Newton,
        neutral: Newton,
        freeload: Newton,
        personal: Newton,
        token: Newton,
    ) -> Result<Flags, String> {
        let freeload = freeload.boolean("isFreeload")?;
        Ok(Flags {
            free: free.boolean("isFreeleech")?,
            neutral: neutral.boolean("isNeutralLeech")?,
            freeload: freeload && freeload_site,
            personal: personal.boolean("isPersonalFreeleech")?,
            token: token.boolean("canUseToken")?,
        })
    }

    pub(crate) fn is_free(self) -> bool {
        self.free || self.neutral || self.freeload || self.personal
    }

    /// Dropped before it is read (Prowlarr's): tokens required and none can be spent, freeload
    /// only and not freeload (observed `token-required`, `freeload`).
    fn skipped(self, t: &Redacted) -> bool {
        (t.tokens == TokenUse::Required && !self.token) || (t.freeload && !self.freeload)
    }
}

/// `freeload`: whether the site has freeload torrents ([`Flags::read`]).
pub(crate) fn group_info(freeload: bool, g: &Group, torrents: &ListOf<Torrent>) -> Result<GroupInfo, String> {
    if let Some(e) = &g.unused {
        return Err(e.clone());
    }
    if matches!(torrents, ListOf::Other) {
        return Err("a group whose `torrents` is not a list".into());
    }
    let text = |v: &Newton, f: &str| v.clone().text(f);
    let snatches = g.snatches.clone().int32_or_none("snatches")?;
    let size = text(&g.size, "size")?;
    let seeders = text(&g.seeders, "seeders")?;
    let leechers = text(&g.leechers, "leechers")?;
    let year = text(&g.year, "groupYear")?;
    Ok(GroupInfo {
        id: text(&g.id, "groupId")?,
        name: text(&g.name, "groupName")?,
        torrent_id: g.torrent_id.clone().int32("torrentId")?,
        size,
        files: g.files.clone().int32("fileCount")?,
        snatches,
        seeders,
        leechers,
        category: text(&g.category, "category")?,
        artist: text(&g.artist, "artist")?,
        year,
        release_type: text(&g.release_type, "releaseType")?,
        time: text(&g.time, "groupTime")?,
        cover: text(&g.cover, "cover")?,
        flags: Flags::read(
            freeload,
            g.free.clone(),
            g.neutral.clone(),
            g.freeload.clone(),
            g.personal.clone(),
            g.token.clone(),
        )?,
    })
}

/// The details page of torrent `id` of group `group` (none: the group has no id, which fails
/// Prowlarr's link, observed `gid-null`, `nm-gid-null`).
fn details(t: &Redacted, group: Option<&str>, id: i32) -> Result<String, SearchError> {
    details_at(&t.base, group, id)
}

/// [`details`] on the site at `base` (the Gazelle base's link, every site's).
pub(crate) fn details_at(base: &str, group: Option<&str>, id: i32) -> Result<String, SearchError> {
    let group = group.ok_or_else(|| SearchError::Row("a group without its id".into()))?;
    let mut url = format!("{base}torrents.php?");
    push_pair(&mut url, "id", group);
    push_pair(&mut url, "torrentid", &id.to_string());
    Ok(url)
}

/// The file's link: `usetoken=1` when tokens are used, one can be spent and it is not free.
fn download(t: &Redacted, id: i32, flags: Flags) -> String {
    let mut url = format!("{}ajax.php?action=download&id={id}", t.base);
    if t.tokens != TokenUse::Never && flags.token && !flags.is_free() {
        url.push_str("&usetoken=1");
    }
    url
}

/// The categories of a row named `category`: none or one naming "Select Category" is Music,
/// another by its name without regard to case (observed `rows`, `nm-cat-*`); an unknown name
/// gives none (the row is dropped, `cat-unknown`).
fn categories(t: &Redacted, category: Option<&str>) -> Vec<u32> {
    let mut out = Vec::new();
    match category {
        None => t.caps.map.add_release_categories("1", &mut out, 0),
        Some(c) if c.contains("Select Category") => t.caps.map.add_release_categories("1", &mut out, 0),
        Some(c) => t.caps.map.add_desc_categories(c, &mut out, 0),
    }
    out
}

/// The counts every row gives: seeders, peers (the sum unwrapped, EXPLAINED
/// `redacted-out-of-range`, `orpheus-out-of-range`), files, grabs.
pub(crate) struct Counts {
    pub(crate) seeders: i32,
    pub(crate) peers: u64,
}

pub(crate) fn counts(seeders: Newton, leechers: Newton) -> Result<Counts, SearchError> {
    let row = SearchError::Row;
    let seeders = seeders.parsed_int32("seeders").map_err(row)?;
    let leechers = leechers.parsed_int32("leechers").map_err(row)?;
    Ok(Counts { seeders, peers: u64::try_from(i64::from(seeders) + i64::from(leechers)).unwrap_or(0) })
}

/// A row's release with what both kinds share; counts below 0 as 0 (EXPLAINED
/// `redacted-out-of-range`, `orpheus-out-of-range`: Prowlarr writes them as given).
#[allow(clippy::too_many_arguments, reason = "the fields both kinds of row share, each read apart")]
fn release(
    t: &Redacted,
    title: String,
    details: String,
    id: i32,
    flags: Flags,
    categories: Vec<u32>,
    size: i64,
    c: &Counts,
    files: i32,
    snatches: Option<i32>,
    published: Timestamp,
) -> Release {
    Release {
        title,
        guid: Some(details.clone()),
        details: Some(details),
        download: Some(download(t, id, flags)),
        categories,
        size: Some(size),
        files: Some(u64::try_from(files).unwrap_or(0)),
        grabs: snatches.map(|g| u64::try_from(g).unwrap_or(0)),
        seeders: Some(u64::try_from(c.seeders).unwrap_or(0)),
        published,
        download_volume_factor: Some(if flags.is_free() { 0.0 } else { 1.0 }),
        upload_volume_factor: Some(if flags.neutral || flags.freeload { 0.0 } else { 1.0 }),
        ..Release::default()
    }
}

/// A music torrent's date key, release and peers; none when it is dropped (tokens required and
/// none can be spent, freeload only, a blank title, no known category, the requested
/// categories). One Prowlarr cannot convert ([`SearchError::Row`]) is left out, the others
/// kept (Prowlarr fails the search on it).
fn music(
    t: &Redacted,
    g: &GroupInfo,
    r: Item<Torrent>,
    requested: &[u32],
    now: Timestamp,
) -> Result<Option<(i64, Release, u64)>, SearchError> {
    let row = SearchError::Row;
    let r = match r {
        Item::Is(r) => r,
        Item::Null => return Err(row("a torrent that is null".into())),
        Item::Other => return Err(row("a torrent that is not an object".into())),
    };
    if let Some(e) = r.unused {
        return Err(row(e));
    }
    let id = r.id.int32("torrentId").map_err(row)?;
    let remaster_year = r.remaster_year.text("remasterYear").map_err(row)?;
    let remaster_title = r.remaster_title.text("remasterTitle").map_err(row)?;
    // Not used, but converted (Prowlarr's class has it).
    r.release_name.text("releaseName").map_err(row)?;
    let media = r.media.text("media").map_err(row)?;
    let encoding = r.encoding.text("encoding").map_err(row)?;
    let format = r.format.text("format").map_err(row)?;
    let has_log = r.has_log.boolean("hasLog").map_err(row)?;
    let log_score = r.log_score.int32("logScore").map_err(row)?;
    let has_cue = r.has_cue.boolean("hasCue").map_err(row)?;
    let scene = r.scene.boolean("scene").map_err(row)?;
    let files = r.files.int32("fileCount").map_err(row)?;
    let time = utc_time(&r.time).map_err(row)?;
    let size = r.size.text("size").map_err(row)?;
    let snatches = r.snatches.int32_or_none("snatches").map_err(row)?;
    let seeders = r.seeders.text("seeders").map_err(row)?;
    let leechers = r.leechers.text("leechers").map_err(row)?;
    let category = r.category.text("category").map_err(row)?;
    let flags = Flags::read(t.site.freeload, r.free, r.neutral, r.freeload, r.personal, r.token).map_err(row)?;
    if flags.skipped(t) {
        return Ok(None);
    }
    let details = details(t, g.id.as_deref(), id)?;
    let year = Newton::from(g.year.clone()).parsed_int32("groupYear").map_err(row)?;
    let size = Newton::from(size).parsed_int64("size").map_err(row)?;
    let c = counts(Newton::from(seeders), Newton::from(leechers))?;
    // Written also when empty (observed `artist-empty`); none when null (`artist-null`).
    let decode = |s: &Option<String>| s.as_deref().map(dredgr_engine::filter::html_decode);
    let o = |s: &Option<String>| s.clone().unwrap_or_default();
    // Prowlarr's title, decoded once as a whole (observed `rows`, `remaster-*`, `media-null`).
    let mut title = format!("{} - {} ({})", o(&g.artist), o(&g.name), o(&g.year));
    if let Some(rt) = g.release_type.as_deref().filter(|rt| !rt.trim().is_empty() && *rt != "Unknown") {
        title.push_str(&format!(" [{rt}]"));
    }
    if let Some(rt) = remaster_title.as_deref().filter(|rt| !rt.trim().is_empty()) {
        title.push_str(&format!(" [{}]", format!("{rt} {}", o(&remaster_year)).trim()));
    }
    let mut flags_text = vec![format!("{} {}", o(&format), o(&encoding)), o(&media)];
    if has_log {
        flags_text.push(format!("Log ({log_score}%)"));
    }
    if has_cue {
        flags_text.push("Cue".into());
    }
    title = dredgr_engine::filter::html_decode(&format!("{title} [{}]", flags_text.join(" / ")));
    let categories = categories(t, category.as_deref());
    if title.trim().is_empty() || !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    // Without a time it reads: shown as of the search, sorted last (observed `time-null`,
    // `time-missing`).
    let mut release = release(t, title, details, id, flags, categories, size, &c, files, snatches, time.unwrap_or(now));
    release.artist = decode(&g.artist);
    release.album = decode(&g.name);
    release.year = u32::try_from(year).ok().filter(|&y| y > 0);
    release.tags = if scene { tags::SCENE } else { 0 };
    Ok(Some((time.map_or(i64::MIN, |d| d.0), release, c.peers)))
}

/// The one row of a group of another category (its torrent's fields on the group).
fn single(
    t: &Redacted,
    g: &GroupInfo,
    requested: &[u32],
    clock: &Clock<'_>,
) -> Result<Option<(i64, Release, u64)>, SearchError> {
    let row = SearchError::Row;
    if g.flags.skipped(t) {
        return Ok(None);
    }
    let details = details(t, g.id.as_deref(), g.torrent_id)?;
    let size = Newton::from(g.size.clone()).parsed_int64("size").map_err(row)?;
    let c = counts(Newton::from(g.seeders.clone()), Newton::from(g.leechers.clone()))?;
    let published =
        if t.site.dated_groups { dated_group_time(g.time.as_deref(), clock) } else { group_time(g.time.as_deref()) }
            .map_err(row)?;
    let title = g.name.as_deref().map(dredgr_engine::filter::html_decode).unwrap_or_default();
    let categories = categories(t, g.category.as_deref());
    if title.trim().is_empty() || !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    let release =
        release(t, title, details, g.torrent_id, g.flags, categories, size, &c, g.files, g.snatches, published);
    Ok(Some((published.0, release, c.peers)))
}

/// A torrent's `time` as Prowlarr reads it into a `DateTime`: a date and time read as UTC
/// whatever Prowlarr's zone (`2026-11-10 12:34:56`, a date alone at midnight, a fraction
/// dropped), one naming its zone in it (observed `time-*`); null or missing is none (shown as of
/// the search). A number, or a text that is no date, fails.
fn utc_time(time: &Newton) -> Result<Option<Timestamp>, String> {
    match time {
        Newton::Null => Ok(None),
        Newton::Text(text) => term::date(text, &Clock { now: Timestamp(0), zone: &UTC })
            .map(Some)
            .ok_or_else(|| format!("a torrent's time {text:?} is not a date")),
        other => Err(format!("a torrent's time {} is not a date", other.shown())),
    }
}

/// A group's `groupTime` as Prowlarr reads it (`ParseUtil.CoerceLong`, seconds since 1970): the
/// digits of the text, none being 0 (observed `nm-time-text`: 1970); null, a date (its digits
/// too many seconds) or milliseconds fail (`nm-time-null`, `nm-time-date`, `nm-time-ms`).
fn group_time(time: Option<&str>) -> Result<Timestamp, String> {
    let text = time.ok_or_else(|| "a group without its time".to_string())?;
    let bad = || format!("a group's time {text:?} is not a time");
    let seconds = match dredgr_engine::release::parse_decimal(text).map_err(|_| bad())? {
        None => 0,
        Some(v) if v.fract() == 0.0 && v.abs() < 9.2e18 => v as i64,
        Some(_) => return Err(bad()),
    };
    in_years(seconds).ok_or_else(bad)
}

/// Seconds since 1970 within `DateTimeOffset.FromUnixTimeSeconds`' range, years 1 to 9999.
pub(crate) fn in_years(seconds: i64) -> Option<Timestamp> {
    (-62_135_596_800..=253_402_300_799).contains(&seconds).then_some(Timestamp(seconds))
}

/// Orpheus' `groupTime`: seconds as .NET's `long.TryParse` reads them (white space around, a
/// sign; observed `nm-time-spaced`, `-plus`, `-neg`), within years 1 to 9999 (`nm-time-over`,
/// `-ms` fail). Any other text is a date: one naming its zone read in it, one without on the
/// local wall clock (`nm-time-date`, `-t`, `-day`, `-us`); else a time relative to now (`Today
/// 12:00`, `Yesterday 12:00`, `yesterday`, `2 hours ago`, `now`). EXPLAINED `orpheus-group-time`:
/// Prowlarr ignores a named zone, drops the seconds of a `T..Z` time, reads `Yesterday 12:00` as
/// today and fails the search on the other relative times. Null, empty or a fraction fails.
pub(crate) fn dated_group_time(time: Option<&str>, clock: &Clock<'_>) -> Result<Timestamp, String> {
    let text = time.ok_or_else(|| "a group without its time".to_string())?;
    let bad = || format!("a group's time {text:?} is not a time");
    let digits = text.trim_matches(|c: char| c == ' ' || ('\t'..='\r').contains(&c));
    let signed = digits.strip_prefix(['+', '-']).unwrap_or(digits);
    if !signed.is_empty() && signed.bytes().all(|b| b.is_ascii_digit()) {
        // Too many digits for a `long`: read as a date, which they are not either.
        if let Ok(seconds) = digits.parse::<i64>() {
            return in_years(seconds).ok_or_else(bad);
        }
    }
    dredgr_engine::date::parse_loose(text, clock)
        .or_else(|_| dredgr_engine::date::fuzzytime(text, clock))
        .map_err(|_| bad())
}

/// A grab in progress: the file with the key, redirects followed (observed
/// `grab-redirect`), a magnet one the answer (`grab-magnet`).
pub struct GrabRun<'a> {
    t: &'a Redacted,
    url: String,
    hops: u32,
    /// Asked once more without `usetoken` (tokens preferred, none could be spent).
    asked_again: bool,
    waiting: bool,
    result: Option<Result<Grabbed, SearchError>>,
}

impl GrabRun<'_> {
    pub fn step(&mut self) -> Step {
        assert!(!self.waiting, "{}: stepped while an answer is owed", self.t.site.spec.name);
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
        assert!(self.waiting, "{}: an answer nobody asked for", self.t.site.spec.name);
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
                // Asked again without the token (EXPLAINED `redacted-token-retry`,
                // `orpheus-token-retry`: Prowlarr means to, but fails the grab on the page first).
                self.asked_again = true;
                self.url = crate::greatposterwall::without_token(&self.url);
                return;
            }
            200..=299 => Ok(Grabbed::File(resp)),
            s => Err(SearchError::Status(s)),
        });
    }

    /// The site's page saying a token cannot be spent, for a link asking to spend one with tokens
    /// "preferred" (Prowlarr's test: not starting as a torrent does, one of its four messages).
    fn no_token_left(&self, resp: &Response) -> bool {
        if self.asked_again
            || self.t.tokens != TokenUse::Preferred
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

    pub(crate) fn name(&self) -> &'static str {
        self.t.site.spec.name
    }
}

impl From<Option<String>> for Newton {
    fn from(v: Option<String>) -> Newton {
        v.map_or(Newton::Null, Newton::Text)
    }
}

/// The answer as Prowlarr's `GazelleResponse` holds it.
#[derive(Default)]
pub(crate) struct Answer {
    pub(crate) status: Newton,
    pub(crate) response: Item<Body>,
}

impl Fields for Answer {
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A) -> Result<(), A::Error> {
        match k {
            "status" => self.status = a.next_value()?,
            "response" => self.response = a.next_value()?,
            _ => {
                a.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

/// Its `response` (`GazelleBrowseResponse`: the page numbers are texts, observed `pages-text`).
#[derive(Default)]
pub(crate) struct Body {
    pub(crate) current_page: Newton,
    pub(crate) pages: Newton,
    pub(crate) results: ListOf<Group>,
}

impl Fields for Body {
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A) -> Result<(), A::Error> {
        match k {
            "currentpage" => self.current_page = a.next_value()?,
            "pages" => self.pages = a.next_value()?,
            "results" => self.results = a.next_value()?,
            _ => {
                a.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

/// A group as Prowlarr's `GazelleRelease` holds it: the properties used, and the first failure
/// of those it only converts.
#[derive(Default)]
pub(crate) struct Group {
    id: Newton,
    name: Newton,
    torrent_id: Newton,
    size: Newton,
    files: Newton,
    snatches: Newton,
    seeders: Newton,
    leechers: Newton,
    category: Newton,
    artist: Newton,
    year: Newton,
    release_type: Newton,
    time: Newton,
    cover: Newton,
    free: Newton,
    neutral: Newton,
    freeload: Newton,
    personal: Newton,
    token: Newton,
    pub(crate) torrents: ListOf<Torrent>,
    pub(crate) unused: Option<String>,
}

const GROUP_UNUSED: &[(&str, &str, Unused)] = &[
    ("tags", "tags", Unused::Texts),
    ("totalleechers", "totalLeechers", Unused::Int32),
    ("totalseeders", "totalSeeders", Unused::Int32),
    ("totalsnatched", "totalSnatched", Unused::Int32),
    ("maxsize", "maxSize", Unused::Int64),
];

impl Fields for Group {
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A) -> Result<(), A::Error> {
        let slot = match k {
            "groupid" => &mut self.id,
            "groupname" => &mut self.name,
            "torrentid" => &mut self.torrent_id,
            "size" => &mut self.size,
            "filecount" => &mut self.files,
            "snatches" => &mut self.snatches,
            "seeders" => &mut self.seeders,
            "leechers" => &mut self.leechers,
            "category" => &mut self.category,
            "artist" => &mut self.artist,
            "groupyear" => &mut self.year,
            "releasetype" => &mut self.release_type,
            "grouptime" => &mut self.time,
            "cover" => &mut self.cover,
            "isfreeleech" => &mut self.free,
            "isneutralleech" => &mut self.neutral,
            "isfreeload" => &mut self.freeload,
            "ispersonalfreeleech" => &mut self.personal,
            "canusetoken" => &mut self.token,
            "torrents" => {
                self.torrents = a.next_value()?;
                return Ok(());
            }
            _ => {
                match GROUP_UNUSED.iter().find(|(lower, ..)| *lower == k) {
                    Some(&(_, name, kind)) => {
                        if let Some(e) = read_unused(a, name, kind)? {
                            self.unused.get_or_insert(e);
                        }
                    }
                    None => {
                        a.next_value::<IgnoredAny>()?;
                    }
                }
                return Ok(());
            }
        };
        *slot = a.next_value()?;
        Ok(())
    }
}

/// A torrent as Prowlarr's `GazelleTorrent` holds it: the properties used, and the first failure
/// of those it only converts.
#[derive(Default)]
pub(crate) struct Torrent {
    pub(crate) id: Newton,
    pub(crate) remaster_year: Newton,
    pub(crate) remaster_title: Newton,
    pub(crate) release_name: Newton,
    pub(crate) media: Newton,
    pub(crate) encoding: Newton,
    pub(crate) format: Newton,
    pub(crate) has_log: Newton,
    pub(crate) log_score: Newton,
    pub(crate) has_cue: Newton,
    pub(crate) scene: Newton,
    pub(crate) files: Newton,
    pub(crate) time: Newton,
    pub(crate) size: Newton,
    pub(crate) snatches: Newton,
    pub(crate) seeders: Newton,
    pub(crate) leechers: Newton,
    pub(crate) category: Newton,
    pub(crate) free: Newton,
    pub(crate) neutral: Newton,
    pub(crate) freeload: Newton,
    pub(crate) personal: Newton,
    pub(crate) token: Newton,
    pub(crate) unused: Option<String>,
}

const TORRENT_UNUSED: &[(&str, &str, Unused)] = &[
    ("editionid", "editionId", Unused::Int32),
    ("artists", "artists", Unused::Artists),
    ("remastered", "remastered", Unused::Bool),
    ("vanityhouse", "vanityHouse", Unused::Bool),
];

impl Fields for Torrent {
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A) -> Result<(), A::Error> {
        let slot = match k {
            "torrentid" => &mut self.id,
            "remasteryear" => &mut self.remaster_year,
            "remastertitle" => &mut self.remaster_title,
            "releasename" => &mut self.release_name,
            "media" => &mut self.media,
            "encoding" => &mut self.encoding,
            "format" => &mut self.format,
            "haslog" => &mut self.has_log,
            "logscore" => &mut self.log_score,
            "hascue" => &mut self.has_cue,
            "scene" => &mut self.scene,
            "filecount" => &mut self.files,
            "time" => &mut self.time,
            "size" => &mut self.size,
            "snatches" => &mut self.snatches,
            "seeders" => &mut self.seeders,
            "leechers" => &mut self.leechers,
            "category" => &mut self.category,
            "isfreeleech" => &mut self.free,
            "isneutralleech" => &mut self.neutral,
            "isfreeload" => &mut self.freeload,
            "ispersonalfreeleech" => &mut self.personal,
            "canusetoken" => &mut self.token,
            _ => {
                match TORRENT_UNUSED.iter().find(|(lower, ..)| *lower == k) {
                    Some(&(_, name, kind)) => {
                        if let Some(e) = read_unused(a, name, kind)? {
                            self.unused.get_or_insert(e);
                        }
                    }
                    None => {
                        a.next_value::<IgnoredAny>()?;
                    }
                }
                return Ok(());
            }
        };
        *slot = a.next_value()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Inner, NativeRun, run_blocking};

    const KEY: &str = "red-key-fake";
    const NOW: Timestamp = Timestamp(1_800_000_000);

    fn red() -> Redacted {
        Redacted::new(&REDACTED, "https://redacted.sh/".into(), |n| if n == "apikey" { KEY } else { "" })
            .expect("valid")
    }

    fn answer(status: u16, location: Option<&str>, body: &str) -> Response {
        let mut headers = vec![("content-type".to_string(), "application/json".to_string())];
        headers.extend(location.map(|l| ("location".to_string(), l.to_string())));
        Response { status, headers, body: body.as_bytes().to_vec() }
    }

    /// What the replays do not send: settings refused, answers whose page fields, groups or
    /// flags are of the wrong kind, the sixth redirect of a search or one without a location, a grab redirected off the
    /// site (sent without the key).
    #[test]
    fn cases_the_replays_miss() {
        let made = |k: &str, v: &str| {
            let settings = [(k.to_string(), v.to_string()), ("apikey".to_string(), "k".to_string())];
            crate::Native::new("redacted", "https://redacted.sh/", &settings).err()
        };
        for (k, v, want) in [("apikey", "kéy", "outside ASCII"), ("useFreeleechToken", "3", "one of 0, 1, 2")] {
            assert!(made(k, v).is_some_and(|e| e.contains(want)), "{k}={v}");
        }

        let torrent = r#"{"torrentId":1,"media":"CD","encoding":"Lossless","format":"FLAC","fileCount":1,"time":"2026-11-10 12:34:56","size":1,"snatches":1,"seeders":1,"leechers":0,"isFreeleech":false,"isNeutralLeech":false,"isFreeload":[],"isPersonalFreeleech":false,"canUseToken":true}"#;
        let group = format!(
            r#"{{"groupId":1,"groupName":"A","artist":"B","tags":[],"groupYear":2024,"releaseType":"Album","groupTime":"1731240000","torrents":[{torrent}]}}"#
        );
        let read_page =
            |body: &str| read(&red(), &answer(200, None, body), &[], false, &Clock { now: NOW, zone: &UTC });
        let results = |groups: &str| format!(r#"{{"status":"success","response":{{"pages":1,"results":[{groups}]}}}}"#);
        for (body, row) in [
            (r#"{"status":"success","response":{"pages":[],"results":[]}}"#.to_string(), false),
            (results("null"), true),
            (r#"{"status":"success","response":{"pages":1,"#.to_string(), false),
            (results(&format!("{group},{group}")), true),
        ] {
            let got = read_page(&body);
            assert!(got.is_err() && matches!(got, Err(SearchError::Row(_))) == row, "{body}: {got:?}");
        }

        let mut session = dredgr_engine::login::Session::new();
        let query = Query { q: Some("x".into()), ..Query::default() };
        for (answers, want) in [
            (vec![answer(302, Some("ajax.php?page=2"), ""); 6], "Redirects"),
            (vec![answer(302, None, "")], "Status(302)"),
        ] {
            let mut answers = answers.into_iter();
            let got = run_blocking(
                NativeRun(Inner::Redacted(red().search(&query, Clock { now: NOW, zone: &UTC }), &mut session)),
                |_| answers.next().expect("an answer"),
            );
            assert!(format!("{got:?}").starts_with(&format!("Err({want}")), "{got:?}");
        }

        let mut keys = Vec::new();
        let mut grab = vec![
            answer(302, Some("https://files.test/x.torrent"), ""),
            Response {
                status: 200,
                headers: vec![("content-type".into(), "application/x-bittorrent".into())],
                body: b"d4:infoe".to_vec(),
            },
        ]
        .into_iter();
        let t = red();
        let got = run_blocking(
            NativeRun(Inner::RedactedGrab(t.grab("https://redacted.sh/ajax.php?action=download&id=1"), &mut session)),
            |req| {
                keys.push(req.headers.iter().any(|(k, _)| k == "Authorization"));
                grab.next().expect("an answer")
            },
        );
        assert!(matches!(got, Ok(Outcome { grabbed: Some(Grabbed::File(_)), .. })), "{got:?}");
        assert_eq!(keys, [true, false]);
    }

    /// Orpheus' `groupTime` (golden `native/orpheus.json`, `nm-time-*`, on its recorded clock,
    /// 2026-11-21 in the rig's zone; EXPLAINED `orpheus-group-time` where it differs).
    #[test]
    fn orpheus_reads_group_times() {
        struct Cet;
        impl dredgr_engine::date::Zone for Cet {
            fn offset_at(&self, _: i64) -> i32 {
                3600
            }
        }
        let clock = Clock { now: Timestamp(1_795_266_000), zone: &Cet };
        let at = |text: &str| dated_group_time(Some(text), &clock).map(|t| t.0);
        for (text, want) in [
            ("1762900000", 1_762_900_000),
            (" 1762900000 ", 1_762_900_000),
            ("+1762900000", 1_762_900_000),
            ("-86400", -86_400),
            ("253402300799", 253_402_300_799),
            ("2026-11-10 12:34:56", 1_794_310_496),
            ("2026-11-10T12:34:56", 1_794_310_496),
            ("2026-11-10 12:34:56 +01:00", 1_794_310_496),
            ("11/10/2026 12:34", 1_794_310_440),
            ("10 Nov 2026", 1_794_265_200),
            ("Today 12:00", 1_795_258_800),
            // Prowlarr's differ: 12:34:00 local, 12:34:56 local, today, failures.
            ("2026-11-10T12:34:56Z", 1_794_314_096),
            ("2026-11-10 12:34:56 +05:00", 1_794_296_096),
            ("Yesterday 12:00", 1_795_172_400),
            ("yesterday", 1_795_129_200),
            ("2 hours ago", 1_795_258_800),
            ("now", 1_795_266_000),
        ] {
            assert_eq!(at(text), Ok(want), "{text}");
        }
        for bad in ["", "1762900000.5", "253402300800", "1762900000000", "99999999999999999999", "sometime"] {
            assert!(at(bad).is_err(), "{bad}");
        }
        assert!(dated_group_time(None, &clock).is_err());
    }

    #[test]
    fn group_times_are_coerced() {
        assert_eq!(group_time(Some("1762900000")), Ok(Timestamp(1_762_900_000)));
        assert_eq!(group_time(Some("yesterday")), Ok(Timestamp(0)));
        for bad in [None, Some("2026-11-10 12:34:56"), Some("1762900000000"), Some("1.5")] {
            assert!(group_time(bad).is_err(), "{bad:?}");
        }
    }
}
