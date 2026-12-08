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
    use dredgr_engine::search::Unread;

    use super::*;
    use crate::{Inner, NativeRun, run_blocking};

    const BASE: &str = "https://redacted.sh/";
    const KEY: &str = "red-key-fake";

    fn red(extra: &[(&'static str, &'static str)]) -> Redacted {
        let settings: Vec<(&str, &str)> = [("apikey", KEY)].into_iter().chain(extra.iter().copied()).collect();
        Redacted::new(&REDACTED, BASE.into(), |n| settings.iter().rev().find(|(k, _)| *k == n).map_or("", |(_, v)| v))
            .expect("valid")
    }

    fn q(kind: SearchType, text: &str) -> Query {
        Query { kind, q: Some(text.into()), ..Query::default() }
    }

    fn music(artist: Option<&str>, album: Option<&str>, year: Option<&str>, text: &str) -> Query {
        Query {
            artist: artist.map(Into::into),
            album: album.map(Into::into),
            year: year.map(Into::into),
            ..q(SearchType::Music, text)
        }
    }

    /// The addresses Prowlarr asked (golden `native/redacted.json`, `modes-*`, `cats-*`,
    /// `paging`, `freeload`) and the headers every request carries (`key-spaces`,
    /// `grab-redirect`).
    #[test]
    fn the_requests_are_prowlarrs() {
        let t = red(&[]);
        let base = "action=browse&order_by=time&order_way=desc";
        let at = |rest: &str| Some(format!("{BASE}ajax.php?{rest}"));
        let cases: Vec<(Query, Option<String>)> = vec![
            (q(SearchType::Search, ""), at(base)),
            (q(SearchType::Search, "Some.Album.2024"), at(&format!("{base}&searchstr=Some.Album.2024"))),
            (
                q(SearchType::Search, "Café & co +1 \"quoted\" a’b–c 100% 日本"),
                at(&format!("{base}&searchstr=Caf%C3%A9++co+%2B1+quoted+a%27b-c+100%25+%E6%97%A5%E6%9C%AC")),
            ),
            (q(SearchType::Search, "  lead  and   trail  "), at(&format!("{base}&searchstr=lead++and+++trail"))),
            (
                music(Some("Some Artist"), Some("Some Album"), Some("2024"), ""),
                at(&format!("artistname=Some+Artist&groupname=Some+Album&year=2024&{base}")),
            ),
            (music(Some("VA"), Some("Some Album"), None, ""), at(&format!("groupname=Some+Album&{base}"))),
            (music(Some("va"), None, None, ""), at(&format!("artistname=va&{base}"))),
            (
                music(Some("Some & Artist"), None, None, "Live"),
                at(&format!("artistname=Some+%26+Artist&{base}&searchstr=Live")),
            ),
            (
                music(Some("A.B."), None, None, "Some.Album: 2024!"),
                at(&format!("artistname=A.B.&{base}&searchstr=Some.Album+2024")),
            ),
            (music(Some("  "), None, Some("x"), ""), at(base)),
            (q(SearchType::Book, "Some Book"), at(&format!("{base}&searchstr=Some+Book"))),
            (Query { author: Some("Some Author".into()), ..q(SearchType::Book, "") }, None),
            (q(SearchType::Movie, "Some Film"), None),
            (q(SearchType::Tv, "Some Show"), None),
            (Query { year: Some("2024".into()), ..q(SearchType::Search, "") }, None),
            (
                Query { categories: vec![3000], ..q(SearchType::Search, "") },
                at(&format!("{base}&filter_cat[1]=1&filter_cat[4]=1")),
            ),
            (
                Query { categories: vec![7000], ..q(SearchType::Search, "") },
                at(&format!("{base}&filter_cat[3]=1&filter_cat[7]=1")),
            ),
            (
                Query { categories: vec![8000], ..q(SearchType::Search, "") },
                at(&format!("{base}&filter_cat[5]=1&filter_cat[6]=1")),
            ),
            (
                Query { categories: vec![100_001, 100_006], ..q(SearchType::Search, "") },
                at(&format!("{base}&filter_cat[1]=1&filter_cat[6]=1")),
            ),
            (Query { categories: vec![2000], ..q(SearchType::Search, "") }, None),
            (Query { categories: vec![3010], ..music(None, None, None, "Some Album") }, None),
        ];
        for (query, want) in cases {
            assert_eq!(t.search_url(&query), want, "{query:?}");
        }
        assert_eq!(
            red(&[("freeloadOnly", "true")]).search_url(&q(SearchType::Search, "x")),
            at(&format!("{base}&searchstr=x&freetorrent=4"))
        );
        // The key trimmed, to the site only; JSON asked of a search.
        let spaced = Redacted::new(&REDACTED, BASE.into(), |n| if n == "apikey" { "  red-key-fake " } else { "" })
            .expect("valid");
        let search = spaced.request(&format!("{BASE}ajax.php?{base}"), true);
        assert_eq!(
            search.headers,
            [("Accept".to_string(), "application/json".to_string()), ("Authorization".into(), KEY.into())]
        );
        assert_eq!(
            spaced.request(&format!("{BASE}files/moved.torrent"), false).headers,
            [("Authorization".to_string(), KEY.to_string())]
        );
        assert!(spaced.request("https://files.test/x.torrent", false).headers.is_empty());
        assert!(spaced.request("https://redacted.sh.evil.test/x", false).headers.is_empty());
        assert!(
            is_rss(&q(SearchType::Music, " "))
                && !is_rss(&music(Some("A"), None, None, ""))
                && !is_rss(&q(SearchType::Search, "x"))
        );
    }

    /// Prowlarr's validator (observed `add-none`, `add-blank`), the old address, what is kept
    /// out of logs.
    #[test]
    fn settings_are_checked() {
        let made = |s: &[(&str, &str)]| {
            crate::Native::new(
                "redacted",
                BASE,
                &s.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>(),
            )
        };
        assert!(made(&[]).is_err() && made(&[("apikey", "  ")]).is_err());
        assert!(made(&[("apikey", "kéy")]).err().is_some_and(|e| e.contains("outside ASCII")));
        assert!(
            made(&[("apikey", "k"), ("useFreeleechToken", "3")]).err().is_some_and(|e| e.contains("one of 0, 1, 2"))
        );
        let old =
            crate::Native::new("redacted", "https://redacted.ch/", &[("apikey".into(), "k".into())]).expect("valid");
        assert!(matches!(&old, crate::Native::Redacted(t) if t.base == BASE));
        assert_eq!(red(&[]).secrets(), [KEY]);
    }

    fn torrent(id: u32, media: &str, format: &str, encoding: &str, time: &str, extra: &str) -> String {
        format!(
            r#"{{"torrentId":{id},"editionId":1,"artists":[{{"id":1460,"name":"Some Artist","aliasid":1460}}],"remastered":false,"remasterYear":0,"remasterCatalogueNumber":"","remasterTitle":"","media":"{media}","encoding":"{encoding}","format":"{format}","hasLog":false,"logScore":0,"hasCue":false,"scene":false,"vanityHouse":false,"fileCount":12,"time":"{time}","size":345678000,"snatches":140,"seeders":25,"leechers":4,"isFreeleech":false,"isNeutralLeech":false,"isFreeload":false,"isPersonalFreeleech":false,"canUseToken":true{extra}}}"#
        )
    }

    fn group(id: u32, torrents: &[String], extra: &str) -> String {
        format!(
            r#"{{"groupId":{id},"groupName":"Album {id}","artist":"Some Artist","cover":"https://img.test/{id}.jpg","tags":["rock"],"bookmarked":false,"vanityHouse":false,"groupYear":2024,"releaseType":"Album","groupTime":"1731240000","maxSize":345678999,"totalSnatched":300,"totalSeeders":50,"totalLeechers":8,"torrents":[{}]{extra}}}"#,
            torrents.join(",")
        )
    }

    fn single(gid: u32, id: u32, name: &str, category: &str, time: u64, extra: &str) -> String {
        format!(
            r#"{{"groupId":{gid},"groupName":"{name}","torrentId":{id},"tags":["apps.windows"],"category":"{category}","fileCount":3,"groupTime":"{time}","size":123456000,"snatches":10,"seeders":5,"leechers":1,"isFreeleech":false,"isNeutralLeech":false,"isFreeload":false,"isPersonalFreeleech":false,"canUseToken":true{extra}}}"#
        )
    }

    fn answer(groups: &[String]) -> String {
        format!(r#"{{"status":"success","response":{{"currentPage":1,"pages":1,"results":[{}]}}}}"#, groups.join(","))
    }

    fn json(body: &str) -> Response {
        Response {
            status: 200,
            headers: vec![("content-type".into(), "application/json; charset=utf-8".into())],
            body: body.as_bytes().to_vec(),
        }
    }

    const NOW: Timestamp = Timestamp(1_800_000_000);

    fn read_with(t: &Redacted, resp: &Response, requested: &[u32], rss: bool) -> Result<Outcome, SearchError> {
        read(t, resp, requested, rss, &Clock { now: NOW, zone: &UTC })
    }

    fn page(body: &str) -> Result<Vec<Release>, SearchError> {
        read_with(&red(&[]), &json(body), &[], false).map(|o| o.releases.iter().map(|r| r.to_owned()).collect())
    }

    /// Observed `rows` and the variant groups: titles, attributes, links, categories, factors,
    /// times, Newtonsoft's conversions.
    #[test]
    fn rows_are_read_as_prowlarr_reads_them() {
        let one = |t: &str, g: &str| {
            page(&answer(&[group(901, &[torrent(9101, "CD", "FLAC", "Lossless", "2026-11-10 12:34:56", t)], g)]))
                .expect("read")
                .remove(0)
        };
        let r = one("", "");
        assert_eq!(r.title, "Some Artist - Album 901 (2024) [Album] [FLAC Lossless / CD]");
        assert_eq!(
            (r.guid.as_deref(), r.download.as_deref()),
            (
                Some("https://redacted.sh/torrents.php?id=901&torrentid=9101"),
                Some("https://redacted.sh/ajax.php?action=download&id=9101")
            )
        );
        assert_eq!(
            (r.categories.as_slice(), r.files, r.grabs, r.seeders, r.size, r.published),
            (&[3000, 100_001][..], Some(12), Some(140), Some(25), Some(345_678_000), Timestamp(1_794_314_096))
        );
        assert_eq!(
            (r.artist.as_deref(), r.album.as_deref(), r.year, r.tags, r.minimum_ratio, r.poster.as_deref()),
            (Some("Some Artist"), Some("Album 901"), Some(2024), 0, None, None)
        );
        // The title's parts (observed `rows`, `remaster-*`, `release-*`, `media-null`,
        // `encoding-entities`, `name-entities`, `year-zero`, `artist-null`).
        let title = |t: &str, g: &str| one(t, g).title;
        assert_eq!(
            title(r#","hasLog":true,"logScore":-30,"hasCue":true,"scene":true"#, ""),
            "Some Artist - Album 901 (2024) [Album] [FLAC Lossless / CD / Log (-30%) / Cue]"
        );
        assert_eq!(
            title(r#","remasterTitle":"Deluxe Edition","remasterYear":2015"#, ""),
            "Some Artist - Album 901 (2024) [Album] [Deluxe Edition 2015] [FLAC Lossless / CD]"
        );
        assert_eq!(
            title(r#","remasterTitle":"  Spaced &amp; Remaster ""#, r#","releaseType":"Unknown""#),
            "Some Artist - Album 901 (2024) [Spaced & Remaster  0] [FLAC Lossless / CD]"
        );
        assert_eq!(
            title(r#","remasterTitle":"Japan","remasterYear":null,"media":null"#, r#","releaseType":"  ""#),
            "Some Artist - Album 901 (2024) [Japan] [FLAC Lossless / ]"
        );
        assert_eq!(
            title(r#","remasterYear":1999"#, r#","releaseType":1,"groupYear":" 2024""#),
            "Some Artist - Album 901 ( 2024) [1] [FLAC Lossless / CD]"
        );
        assert_eq!(
            title(
                r#","encoding":"24bit &amp; Lossless""#,
                r#","artist":"Simon &amp; Garfunkel","groupName":"A&#39;s &amp;amp; B&nbsp;C""#
            ),
            "Simon & Garfunkel - A's &amp; B\u{a0}C (2024) [Album] [FLAC 24bit & Lossless / CD]"
        );
        let odd = one("", r#","artist":null,"groupName":"A&amp;amp;B","groupYear":0"#);
        assert_eq!(
            (odd.title.as_str(), odd.artist, odd.album.as_deref(), odd.year),
            (" - A&amp;B (0) [Album] [FLAC Lossless / CD]", None, Some("A&amp;B"), None)
        );
        assert_eq!(one("", r#","artist":"""#).artist.as_deref(), Some(""));
        assert_eq!(one(r#","scene":1"#, "").tags, tags::SCENE);
        // Factors: free, neutral, freeload and personal give 0; neutral and freeload upload 0.
        let factors = |t: &str| {
            let r = one(t, "");
            (r.download_volume_factor, r.upload_volume_factor)
        };
        for (t, want) in [
            (r#","isFreeleech":true"#, (0.0, 1.0)),
            (r#","isNeutralLeech":"true""#, (0.0, 0.0)),
            (r#","isFreeload":true"#, (0.0, 0.0)),
            (r#","isPersonalFreeleech":1"#, (0.0, 1.0)),
            ("", (1.0, 1.0)),
        ] {
            assert_eq!(factors(t), (Some(want.0), Some(want.1)), "{t}");
        }
        // Times as UTC, a zone named read in it, none as of the search (sorted last).
        for (time, at) in [
            ("2026-11-10T12:34:56Z", 1_794_314_096),
            ("2026-11-10 12:34:56 +01:00", 1_794_310_496),
            ("2026-11-10", 1_794_268_800),
            ("2026-11-10 12:34:56.789", 1_794_314_096),
        ] {
            assert_eq!(one(&format!(r#","time":"{time}""#), "").published, Timestamp(at), "{time}");
        }
        assert_eq!((one(r#","time":null"#, "").published, one(r#","TIME":null"#, "").published), (NOW, NOW));
        // Newtonsoft's conversions: texts for numbers and back, null as the default; `int.Parse`
        // of the texts (spaces read, a fraction refused).
        assert_eq!(
            (
                one(r#","torrentId":"9101""#, "").guid,
                one(r#","torrentId":null"#, "").guid.is_some_and(|g| g.ends_with("&torrentid=0"))
            ),
            (r.guid.clone(), true)
        );
        assert_eq!(
            (
                one(r#","size":" 1234""#, "").size,
                one(r#","size":-5"#, "").size,
                one(r#","seeders":"30""#, "").seeders,
                one(r#","snatches":null"#, "").grabs,
                one(r#","fileCount":null"#, "").files
            ),
            (Some(1234), Some(-5), Some(30), None, Some(0))
        );
        assert_eq!(
            one("", r#","groupId":901.5"#).guid.as_deref(),
            Some("https://redacted.sh/torrents.php?id=901.5&torrentid=9101")
        );
        assert_eq!(
            one(r#","logScore":"99","hasLog":true"#, "").title,
            "Some Artist - Album 901 (2024) [Album] [FLAC Lossless / CD / Log (99%)]"
        );
        // Counts below 0 as 0, the peer sum unwrapped (EXPLAINED `redacted-out-of-range`).
        assert_eq!((one(r#","seeders":-3"#, "").seeders, one(r#","fileCount":-1"#, "").files), (Some(0), Some(0)));
        // Categories by the torrent's name: none or "Select Category" Music, without regard to
        // case.
        for (cat, want) in [
            ("null", vec![3000, 100_001]),
            (r#""--Select Category--""#, vec![3000, 100_001]),
            (r#""e-books""#, vec![7020, 100_003]),
        ] {
            assert_eq!(one(&format!(r#","category":{cat}"#), "").categories, want, "{cat}");
        }
        // A row of another category: its fields on the group, `groupTime` in seconds.
        let other = |extra: &str| {
            page(&answer(&[single(951, 9501, "Some App &amp; More", "Applications", 1_762_900_000, extra)]))
                .expect("read")
        };
        let o = other("").remove(0);
        assert_eq!(
            (o.title.as_str(), o.categories.as_slice(), o.published, o.size, o.files, o.grabs, o.artist.as_deref()),
            (
                "Some App & More",
                &[4000, 100_002][..],
                Timestamp(1_762_900_000),
                Some(123_456_000),
                Some(3),
                Some(10),
                None
            )
        );
        assert_eq!(
            (other(r#","groupTime":"yesterday""#)[0].published, other(r#","groupTime":1762900000"#)[0].published),
            (Timestamp(0), Timestamp(1_762_900_000))
        );
        for dropped in
            [r#","category":" Comics ""#, r#","category":2"#, r#","groupName":null"#, r#","category":"Podcasts""#]
        {
            assert!(other(dropped).is_empty(), "{dropped}");
        }
        assert_eq!(other(r#","category":null"#)[0].categories, [3000, 100_001]);
    }

    /// Left out, dropped, sorted and cut (observed `rows`, `paging`, `token-required`,
    /// `freeload`, the variant groups).
    #[test]
    fn rows_are_left_out_dropped_and_sorted() {
        let t = |id: u32, time: &str, extra: &str| torrent(id, "WEB", "FLAC", "Lossless", time, extra);
        let body = answer(&[
            group(
                1,
                &[
                    t(1, "2026-11-01 00:00:00", ""),
                    t(2, "2026-11-12 08:00:00", ""),
                    t(3, "2026-11-10 12:34:56", ""),
                    t(4, "2026-11-10 12:34:56", ""),
                ],
                "",
            ),
            group(
                2,
                &[
                    t(5, "yesterday", ""),
                    t(6, "2026-11-11 00:00:00", r#","seeders":3.0"#),
                    t(7, "2026-11-09 00:00:00", r#","canUseToken":false,"isFreeload":true"#),
                    t(8, "2026-11-09 00:00:00", r#","artists":"x""#),
                ],
                "",
            ),
            group(3, &[t(9, "2026-11-30 00:00:00", "")], r#","maxSize":"big""#),
            single(4, 10, "App", "Applications", 1_762_900_000, ""),
            single(5, 11, "App", "Applications", 1_762_900_000, r#","groupTime":"2026-11-10 12:34:56""#),
            "null".into(),
        ]);
        let got = read_with(&red(&[]), &json(&body), &[], false).expect("read");
        let ids = |o: &Outcome| {
            o.releases
                .iter()
                .map(|r| r.to_owned().guid.unwrap_or_default().rsplit('=').next().unwrap_or("").to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&got), ["2", "3", "4", "7", "1", "10"]);
        assert_eq!(
            got.unread,
            Some(Unread { rows: 6, first: "row 4: a torrent's time \"yesterday\" is not a date".into() })
        );
        // Tokens required: what can spend none is dropped, free or not; freeload only: what is
        // not freeload.
        assert_eq!(
            ids(&read_with(&red(&[("useFreeleechToken", "2")]), &json(&body), &[], false).expect("read")),
            ["2", "3", "4", "1", "10"]
        );
        assert_eq!(ids(&read_with(&red(&[("freeloadOnly", "true")]), &json(&body), &[], false).expect("read")), ["7"]);
        // The requested categories filtered here, a parent taking its children.
        assert_eq!(read_with(&red(&[]), &json(&body), &[4000], false).expect("read").releases.len(), 1);
        assert_eq!(read_with(&red(&[]), &json(&body), &[3000], false).expect("read").releases.len(), 5);
        // An RSS fetch keeps the newest 50; others every row.
        let many: Vec<String> = (0..30)
            .map(|g| {
                group(
                    g,
                    &[
                        t(g * 2, &format!("2026-11-{:02} 00:00:00", 1 + g % 28), ""),
                        t(g * 2 + 1, "2026-11-01 00:00:00", ""),
                    ],
                    "",
                )
            })
            .collect();
        assert_eq!(
            (
                read_with(&red(&[]), &json(&answer(&many)), &[], true).expect("read").releases.len(),
                read_with(&red(&[]), &json(&answer(&many)), &[], false).expect("read").releases.len()
            ),
            (50, 60)
        );
        // Every row unreadable fails the search with the first one's reason.
        for bad in [
            r#","torrentId":4000000000"#,
            r#","size":null"#,
            r#","isFreeleech":"1""#,
            r#","leechers":3000000000"#,
            r#","time":1762770000"#,
        ] {
            assert!(
                matches!(page(&answer(&[group(1, &[t(1, "2026-11-01 00:00:00", bad)], "")])), Err(SearchError::Row(_))),
                "{bad}"
            );
        }
        for bad in [r#","groupYear":null"#, r#","groupYear":2024.0"#, r#","groupId":null"#, r#","torrents":null"#] {
            assert!(
                matches!(page(&answer(&[group(1, &[t(1, "2026-11-01 00:00:00", "")], bad)])), Err(SearchError::Row(_))),
                "{bad}"
            );
        }
        assert_eq!(page(&answer(&[group(1, &[], "")])).expect("no torrents").len(), 0);
    }

    /// The answer's shapes (observed, the failing groups).
    #[test]
    fn answers_are_told_apart() {
        let one = answer(&[group(1, &[torrent(1, "CD", "FLAC", "Lossless", "2026-11-10 12:34:56", "")], "")]);
        let count = |resp: &Response| read_with(&red(&[]), resp, &[], false).map(|o| o.releases.len());
        for (body, n) in [
            (one.clone(), 1),
            (one.replace("\"success\"", "\"Success\""), 0),
            (one.replace("\"status\":\"success\",", ""), 0),
            (r#"{"status":"failure","error":"bad credentials"}"#.to_string(), 0),
            (r#"{"status":"success","response":null}"#.to_string(), 0),
            (r#"{"status":"success","response":{"results":[]}}"#.to_string(), 0),
            ("{}".to_string(), 0),
            (one.replace("]}}", "],}}"), 1),
            (one.replacen(',', ", /* c */ ", 1), 1),
            (one.replace("\"pages\":1", "\"pages\":\"x\""), 1),
            (one.replacen("\"status\":\"success\"", "\"status\":\"failure\",\"status\":\"success\"", 1), 1),
        ] {
            assert_eq!(count(&json(&body)).expect("read"), n, "{body}");
        }
        for bad in [
            r#"{"status":"success","response":[]}"#,
            r#"{"status":"success","response":{"results":null}}"#,
            r#"{"status":"success","response":{"currentPage":1}}"#,
            r#"{"status":"success","response":{"pages":[],"results":[]}}"#,
            "[]",
            "",
        ] {
            assert!(count(&json(bad)).is_err(), "{bad}");
        }
        let typed = |ct: &str| {
            count(&Response {
                status: 200,
                headers: vec![("content-type".into(), ct.into())],
                body: one.as_bytes().to_vec(),
            })
        };
        assert_eq!(typed("application/json").expect("read"), 1);
        for ct in ["text/plain", "Application/JSON", "text/html; charset=utf-8", ""] {
            assert!(typed(ct).is_err(), "{ct}");
        }
    }

    fn status(s: u16) -> Response {
        Response { status: s, headers: Vec::new(), body: Vec::new() }
    }

    fn redirect(to: &str) -> Response {
        Response { status: 302, headers: vec![("location".into(), to.into())], body: Vec::new() }
    }

    /// A search's requests and outcome against `answers` (one per request, in turn).
    fn search(t: &Redacted, answers: Vec<Response>) -> (Vec<String>, Result<usize, SearchError>) {
        let mut session = dredgr_engine::login::Session::new();
        let mut sent = Vec::new();
        let mut left = answers.into_iter();
        let query = q(SearchType::Search, "x");
        let out = run_blocking(
            NativeRun(Inner::Redacted(t.search(&query, Clock { now: NOW, zone: &UTC }), &mut session)),
            |req| {
                sent.push(req.url.clone());
                left.next().expect("an answer for every request")
            },
        );
        (sent, out.map(|o| o.releases.len()))
    }

    /// Failures (observed `e401`, `e429`, `redirect-*`): a 401 asked once more, redirects
    /// followed (the fifth fails), any other status fails.
    #[test]
    fn searches_follow_redirects_and_ask_a_401_again() {
        let t = red(&[]);
        let ok = json(&answer(&[group(1, &[torrent(1, "CD", "FLAC", "Lossless", "2026-11-10 12:34:56", "")], "")]));
        let (sent, out) = search(&t, vec![status(401), status(401)]);
        assert_eq!((sent.len(), out), (2, Err(SearchError::Status(401))));
        assert_eq!(search(&t, vec![status(401), ok.clone()]).1, Ok(1));
        assert_eq!(
            search(&t, vec![status(429)]),
            (
                vec![format!("{BASE}ajax.php?action=browse&order_by=time&order_way=desc&searchstr=x")],
                Err(SearchError::Status(429))
            )
        );
        let (sent, out) = search(&t, vec![redirect("ajax.php?page=2"), ok.clone()]);
        assert_eq!((sent[1].as_str(), out), ("https://redacted.sh/ajax.php?page=2", Ok(1)));
        let (sent, out) = search(&t, (0..5).map(|_| redirect("ajax.php?page=2")).collect());
        assert!(sent.len() == 5 && matches!(out, Err(SearchError::Redirects(_))), "{out:?}");
        let page = Response {
            status: 200,
            headers: vec![("content-type".into(), "text/html".into())],
            body: b"<html>login</html>".to_vec(),
        };
        assert!(matches!(search(&t, vec![redirect("login.php"), page]).1, Err(SearchError::Response(_))));
        assert_eq!(search(&t, vec![status(302)]).1, Err(SearchError::Status(302)));
    }

    /// Grabs (observed `rows`, `grab-*`, `token-*`): the key on the site's links only,
    /// redirects followed; tokens "preferred" asked again without `usetoken` on a page saying
    /// none can be spent (EXPLAINED `redacted-token-retry`), "required" not.
    #[test]
    fn grabs_send_the_key_and_retry_without_a_token() {
        let link = "https://redacted.sh/ajax.php?action=download&id=9306&usetoken=1";
        let file = Response {
            status: 200,
            headers: vec![("content-type".into(), "application/x-bittorrent".into())],
            body: b"d4:infoe".to_vec(),
        };
        let page = |text: &str| Response {
            status: 200,
            headers: vec![("content-type".into(), "text/html".into())],
            body: format!("<html><body><p>{text}</p></body></html>").into_bytes(),
        };
        let grab = |t: &Redacted, link: &str, answers: Vec<Response>| {
            let mut session = dredgr_engine::login::Session::new();
            let mut sent: Vec<(String, Option<String>)> = Vec::new();
            let mut left = answers.into_iter();
            let out = run_blocking(NativeRun(Inner::RedactedGrab(t.grab(link), &mut session)), |req| {
                sent.push((
                    req.url.clone(),
                    req.headers.iter().find(|(k, _)| k == "Authorization").map(|(_, v)| v.clone()),
                ));
                left.next().expect("an answer for every request")
            });
            (sent, out.map(|o| o.grabbed))
        };
        let preferred = red(&[("useFreeleechToken", "1")]);
        let (sent, got) = grab(
            &preferred,
            link,
            vec![page("You do not have any freeleech tokens left. Please use the regular DL link."), file.clone()],
        );
        assert_eq!(
            sent,
            [
                (link.to_string(), Some(KEY.to_string())),
                ("https://redacted.sh/ajax.php?action=download&id=9306".to_string(), Some(KEY.to_string()))
            ]
        );
        assert!(matches!(got, Ok(Some(Grabbed::File(_)))));
        for text in
            ["You do not have enough freeleech tokens", "This torrent is too large.", "You cannot use tokens here."]
        {
            assert_eq!(grab(&preferred, link, vec![page(text), file.clone()]).0.len(), 2, "{text}");
        }
        // Once only; another page, tokens required, a link without the token: as it came.
        assert_eq!(
            grab(&preferred, link, vec![page("You cannot use tokens here"), page("You cannot use tokens here")])
                .0
                .len(),
            2
        );
        assert_eq!(grab(&preferred, link, vec![page("Your request is broken.")]).0.len(), 1);
        assert_eq!(
            grab(&red(&[("useFreeleechToken", "2")]), link, vec![page("You cannot use tokens here")]).0.len(),
            1
        );
        assert_eq!(
            grab(
                &preferred,
                "https://redacted.sh/ajax.php?action=download&id=9",
                vec![page("You cannot use tokens here")]
            )
            .0
            .len(),
            1
        );
        // Redirects followed, the key only on the site; a magnet the answer; a failure the site's.
        let (sent, _) = grab(&red(&[]), link, vec![redirect("files/moved.torrent"), file.clone()]);
        assert_eq!((sent[1].0.as_str(), sent[1].1.as_deref()), ("https://redacted.sh/files/moved.torrent", Some(KEY)));
        let (sent, got) = grab(&red(&[]), link, vec![redirect("https://files.test/x.torrent"), file]);
        assert_eq!((sent[1].1.as_deref(), got.is_ok()), (None, true));
        assert!(
            matches!(grab(&red(&[]), link, vec![redirect("magnet:?xt=urn:btih:77")]).1, Ok(Some(Grabbed::Magnet(m))) if m == "magnet:?xt=urn:btih:77")
        );
        assert_eq!(grab(&red(&[]), link, vec![status(404)]).1.err(), Some(SearchError::Status(404)));
    }

    fn ops(extra: &[(&'static str, &'static str)]) -> Redacted {
        let settings: Vec<(&str, &str)> =
            [("apikey", " ops-key-fake ")].into_iter().chain(extra.iter().copied()).collect();
        Redacted::new(&ORPHEUS, "https://orpheus.network/".into(), |n| {
            settings.iter().rev().find(|(k, _)| *k == n).map_or("", |(_, v)| v)
        })
        .expect("valid")
    }

    /// Orpheus (golden `native/orpheus.json`): `token <key>`, no freeload filter or meaning, a
    /// search's redirect fails it (a file's is followed), its settings and validator.
    #[test]
    fn orpheus_is_redacted_but_for_its_site() {
        let t = ops(&[("freeloadOnly", "true"), ("useFreeleechToken", "1")]);
        assert_eq!(
            t.search_url(&q(SearchType::Search, "x")).as_deref(),
            Some("https://orpheus.network/ajax.php?action=browse&order_by=time&order_way=desc&searchstr=x")
        );
        assert_eq!(
            t.request("https://orpheus.network/ajax.php?action=browse", true).headers,
            [
                ("Accept".to_string(), "application/json".to_string()),
                ("Authorization".into(), "token ops-key-fake".into())
            ]
        );
        assert_eq!(t.secrets(), ["ops-key-fake"]);
        // `isFreeload` is no free torrent here (observed `rows`: 9303), so the token is asked.
        let body =
            answer(&[group(1, &[torrent(1, "WEB", "MP3", "320", "2026-11-10 12:34:56", r#","isFreeload":true"#)], "")]);
        let r = read(&t, &json(&body), &[], false, &Clock { now: NOW, zone: &UTC })
            .expect("read")
            .releases
            .iter()
            .next()
            .expect("a row")
            .to_owned();
        assert_eq!(
            (r.download_volume_factor, r.upload_volume_factor, r.download.as_deref()),
            (Some(1.0), Some(1.0), Some("https://orpheus.network/ajax.php?action=download&id=1&usetoken=1"))
        );
        assert!(
            matches!(
                read(
                    &t,
                    &json(&body.replace("\"isFreeload\":true", "\"isFreeload\":\"x\"")),
                    &[],
                    false,
                    &Clock { now: NOW, zone: &UTC }
                ),
                Err(SearchError::Row(_))
            ),
            "still read"
        );
        // Observed `redirect-other`, `redirect-login`: one request, the search fails.
        let mut session = dredgr_engine::login::Session::new();
        let mut sent = 0;
        let query = q(SearchType::Search, "x");
        let out = run_blocking(
            NativeRun(Inner::Redacted(t.search(&query, Clock { now: NOW, zone: &UTC }), &mut session)),
            |_| {
                sent += 1;
                redirect("login.php")
            },
        );
        assert_eq!((sent, out.map(|o| o.releases.len())), (1, Err(SearchError::Status(302))));
        let made = |s: &[(&str, &str)]| {
            crate::Native::new(
                "orpheus",
                "https://orpheus.network/",
                &s.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>(),
            )
        };
        assert!(made(&[]).is_err() && made(&[("apikey", " ")]).is_err());
        assert!(
            matches!(made(&[("apikey", "k")]), Ok(crate::Native::Redacted(t)) if t.site.spec.id == "orpheus" && !t.freeload)
        );
        assert_eq!(ORPHEUS.spec.settings.iter().map(|s| s.name).collect::<Vec<_>>(), ["apikey", "useFreeleechToken"]);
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
