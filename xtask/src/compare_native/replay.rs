//! The native goldens replayed through dredgr's server in process: every group's
//! site played from the tracker's model (the mock's route and session rules, here in a small
//! local server), an indexer of dredgr's native tracker with the group's settings, and each
//! search, caps request and grab of the group asked of dredgr as Prowlarr was asked. What must
//! be equal: the status, the feed's items (every value and the order), the caps document, the
//! grabbed file, and the searches the site got. Declared differences only:
//!
//! - **Logins** (EXPLAINED `native-login-first`): dredgr logs in before a search when it holds
//!   no token, where Prowlarr searches with a bare `Bearer`, is turned away and logs in. So the
//!   site's search requests are compared without those Prowlarr sent with no token and the site
//!   turned away, and dredgr never logs in more often than Prowlarr in a group.
//! - **A 5xx after a login** (EXPLAINED `native-5xx-asked-again`): Prowlarr asks a search that
//!   follows a login once even when it fails with a 5xx, where it asks any other three times;
//!   dredgr asks every search three times. So Prowlarr's request after a login answered 5xx
//!   counts three times.
//! - **Adds and tests** go through dredgr's API (`POST /dredgr/v1/indexers`, with `forceSave`
//!   where Prowlarr's add had it; `POST /dredgr/v1/indexers/{id}/test`), on a store of the
//!   group's own: saved where Prowlarr saved (201), refused where it refused (400), the fields
//!   Prowlarr names named, and the site's own message wherever Prowlarr quotes one dredgr got
//!   too; tests working where Prowlarr's did. Declared otherwise ([`DIFFERENT_ADDS`]): an add
//!   with `forceSave` whose test would fail, and one whose test finds no releases, are saved.
//! - **A file gone at the site** (EXPLAINED `grab-gone-404`): Prowlarr answers its 404 with 410,
//!   dredgr with 404.
//! - **The IMDb id `tt0000000` and a text year** ([`DIFFERENT`]): Prowlarr's API refuses them for
//!   every indexer (400); dredgr's API takes them.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;

use super::{Group, Phase, Step, Tracker};
use dredgr_engine::date::{EuZone, Timestamp, Zone};

use crate::compare::{Item, diff_items, feed_items};
use crate::rig;

/// Search cases whose answer differs from Prowlarr's on purpose: (group, case, why).
const DIFFERENT: &[(&str, &str, &str)] = &[
    (
        "modes-b",
        "movie-imdb-0",
        "Prowlarr's API refuses the IMDb id tt0000000 (400, every indexer); dredgr's searches the term (After v1)",
    ),
    (
        "modes-d",
        "music-year-text",
        "Prowlarr's API refuses a year that is not a number (400, every indexer); dredgr's searches without it (Libble)",
    ),
    (
        "modes-e",
        "movie-imdb-zero",
        "Prowlarr's API refuses the IMDb id tt0000000 (400, every indexer); dredgr's searches the term (Speed.CD)",
    ),
];

/// Searches answered with another status than Prowlarr's on purpose: (tracker, group, case,
/// Prowlarr's status, dredgr's, the items dredgr answers, why). (BroadcasTheNet's
/// `download-relative`, Prowlarr 500, is a torrent left out:
/// [`LEFT_OUT_WHERE_PROWLARR_FAILS`].)
const DIFFERENT_STATUS: &[(&str, &str, &str, u16, u16, usize, &str)] = &[
    (
        "myanonamouse",
        "json-upper",
        "keyword",
        429,
        200,
        3,
        "EXPLAINED myanonamouse-json-type: `Application/JSON` read as JSON; Prowlarr fails the search",
    ),
    (
        "myanonamouse",
        "json-upper",
        "after",
        429,
        200,
        3,
        "EXPLAINED myanonamouse-json-type: `Application/JSON` read as JSON; Prowlarr fails the search: no back-off after it",
    ),
    (
        "mteamtp",
        "type-upper",
        "keyword",
        429,
        200,
        3,
        "EXPLAINED json-type-case: `Application/JSON` read as JSON; Prowlarr fails the search",
    ),
    (
        "mteamtp",
        "type-upper",
        "after",
        429,
        200,
        3,
        "EXPLAINED json-type-case: `Application/JSON` read as JSON; Prowlarr fails the search: no back-off after it",
    ),
    (
        "knaben",
        "json-upper",
        "keyword",
        429,
        200,
        1,
        "EXPLAINED json-type-case: `Application/JSON` read as JSON; Prowlarr fails the search",
    ),
    (
        "animebytes",
        "json-upper",
        "keyword",
        429,
        200,
        24,
        "EXPLAINED json-type-case: `Application/JSON` read as JSON; Prowlarr fails the search",
    ),
    (
        "animebytes",
        "json-upper",
        "after",
        429,
        200,
        24,
        "EXPLAINED json-type-case: `Application/JSON` read as JSON; Prowlarr fails the search: no back-off after it",
    ),
    (
        "knaben",
        "json-upper",
        "after",
        429,
        200,
        3,
        "EXPLAINED json-type-case: `Application/JSON` read as JSON; Prowlarr fails the search: no back-off after it",
    ),
    (
        "avistaz",
        "json-upper",
        "keyword",
        429,
        200,
        2,
        "EXPLAINED json-type-case: `Application/JSON` read as JSON; Prowlarr fails the search",
    ),
    (
        "beyondhd",
        "json-upper",
        "keyword",
        429,
        200,
        2,
        "EXPLAINED json-type-case: `Application/JSON` read as JSON; Prowlarr fails the search",
    ),
    (
        "beyondhd",
        "json-upper",
        "after",
        429,
        200,
        2,
        "EXPLAINED json-type-case: `Application/JSON` read as JSON; Prowlarr fails the search: no back-off after it",
    ),
    (
        "myanonamouse",
        "author-empty-list",
        "author-empty-list",
        429,
        200,
        3,
        "EXPLAINED myanonamouse-author-info: an `author_info` that is no object of names read as no author; Prowlarr fails the search",
    ),
    (
        "myanonamouse",
        "author-not-json",
        "author-not-json",
        429,
        200,
        3,
        "EXPLAINED myanonamouse-author-info: an `author_info` that is no object of names read as no author; Prowlarr fails the search",
    ),
    (
        "myanonamouse",
        "author-object",
        "author-object",
        429,
        200,
        3,
        "EXPLAINED myanonamouse-author-info: an `author_info` that is no object of names read as no author; Prowlarr fails the search",
    ),
    (
        "myanonamouse",
        "author-list",
        "author-list",
        429,
        200,
        3,
        "EXPLAINED myanonamouse-author-info: an `author_info` that is no object of names read as no author; Prowlarr fails the search",
    ),
    (
        "myanonamouse",
        "author-nested",
        "author-nested",
        429,
        200,
        3,
        "EXPLAINED myanonamouse-author-info: an `author_info` that is no object of names read as no author; Prowlarr fails the search",
    ),
    (
        "myanonamouse",
        "author-number-value",
        "author-number-value",
        429,
        200,
        3,
        "EXPLAINED myanonamouse-author-info: an `author_info` that is no object of names read as no author; Prowlarr fails the search",
    ),
    (
        "headphones",
        "modes-a",
        "q-plus",
        200,
        200,
        3,
        "EXPLAINED headphones-plus-term: a `+` sent as a space; Prowlarr sends `%20` text",
    ),
    (
        "headphones",
        "modes-a",
        "q-special",
        200,
        200,
        3,
        "EXPLAINED headphones-plus-term: a `+` sent as a space; Prowlarr sends `%20` text",
    ),
    (
        "headphones",
        "e401",
        "keyword",
        429,
        429,
        0,
        "EXPLAINED headphones-401-once: a 401 asked once; Prowlarr asks twice",
    ),
    (
        "headphones",
        "e401-xml-error",
        "keyword",
        429,
        429,
        0,
        "EXPLAINED headphones-401-once: a 401 asked once; Prowlarr asks twice",
    ),
    (
        "headphones",
        "c-401",
        "limited",
        429,
        429,
        0,
        "EXPLAINED headphones-401-once: a 401 asked once; Prowlarr asks twice",
    ),
    (
        "headphones",
        "html-page",
        "keyword",
        200,
        429,
        0,
        "EXPLAINED headphones-not-rss: a login page is a failure; Prowlarr answers it as no results",
    ),
    (
        "headphones",
        "html-page",
        "after",
        200,
        429,
        0,
        "EXPLAINED headphones-not-rss: the search after it from back-off; Prowlarr asks",
    ),
    (
        "headphones",
        "atom",
        "keyword",
        200,
        429,
        0,
        "EXPLAINED headphones-not-rss: an Atom feed is a failure; Prowlarr answers it as no results",
    ),
    (
        "headphones",
        "atom",
        "after",
        200,
        429,
        0,
        "EXPLAINED headphones-not-rss: the search after it from back-off; Prowlarr asks",
    ),
    (
        "headphones",
        "bom",
        "keyword",
        429,
        200,
        1,
        "EXPLAINED headphones-bom: a feed after a byte order mark read; Prowlarr fails the search",
    ),
    (
        "headphones",
        "bom",
        "after",
        429,
        200,
        3,
        "EXPLAINED headphones-bom: no back-off after it; Prowlarr's search after it is refused (429)",
    ),
    (
        "nzbindex",
        "modes-a",
        "q-accent",
        200,
        200,
        3,
        "EXPLAINED nzbindex-combining-term: the term sent with its combining mark; Prowlarr drops it",
    ),
    ("nzbindex", "e401", "keyword", 429, 429, 0, "EXPLAINED nzbindex-401-once: a 401 asked once; Prowlarr asks twice"),
    (
        "nzbindex",
        "paging-zero",
        "limit-zero",
        429,
        200,
        6,
        "EXPLAINED nzbindex-limit-zero: a limit of 0 asked as none; Prowlarr divides by it and fails the search",
    ),
    (
        "nzbindex",
        "paging-zero",
        "after",
        429,
        200,
        6,
        "EXPLAINED nzbindex-limit-zero: no back-off after a limit of 0; Prowlarr's search after it is refused (429)",
    ),
    (
        "shazbat",
        "timestamp-millis",
        "timestamp-millis",
        429,
        200,
        2,
        "EXPLAINED shazbat-timestamp: a timestamp past .NET's dates is no date, the row a minute before the one above; Prowlarr fails the search",
    ),
    (
        "torrentscsv",
        "modes-a",
        "q-accent",
        200,
        200,
        3,
        "EXPLAINED torrentscsv-combining-term: three code points, two letters once composed; dredgr asks the site, Prowlarr nothing",
    ),
    (
        "torrentpotato",
        "e401",
        "keyword",
        429,
        429,
        0,
        "EXPLAINED torrentpotato-401-once: a 401 asked once; Prowlarr asks twice",
    ),
    (
        "torrentpotato",
        "charset-unknown",
        "keyword",
        429,
        200,
        1,
        "EXPLAINED newtonsoft-charset-unknown: an answer in a charset not known read as UTF-8; Prowlarr fails the search",
    ),
    (
        "torrentpotato",
        "charset-unknown",
        "after",
        429,
        200,
        3,
        "EXPLAINED newtonsoft-charset-unknown: no back-off after it; Prowlarr's search after it is refused (429)",
    ),
    (
        "knaben",
        "date-z",
        "date-z",
        429,
        200,
        3,
        "EXPLAINED knaben-dates: a date in a zone of its own (`Z`, `+0200`) read in it; Prowlarr adds `+01:00` after it and fails the search",
    ),
    (
        "knaben",
        "date-short-offset",
        "date-short-offset",
        429,
        200,
        3,
        "EXPLAINED knaben-dates: a date in a zone of its own (`Z`, `+0200`) read in it; Prowlarr adds `+01:00` after it and fails the search",
    ),
    (
        "knaben",
        "link-relative",
        "link-relative",
        500,
        200,
        3,
        "EXPLAINED knaben-relative-link: a link not absolute read against the API's address; Prowlarr's API fails the whole search (500)",
    ),
    (
        "knaben",
        "magnet-relative",
        "magnet-relative",
        500,
        200,
        3,
        "EXPLAINED knaben-relative-link: a link not absolute read against the API's address; Prowlarr's API fails the whole search (500)",
    ),
    (
        "toloka",
        "date-yesterday",
        "date-yesterday",
        429,
        200,
        2,
        "EXPLAINED toloka-fuzzy-dates: `yesterday` read; Prowlarr fails the search",
    ),
    (
        "toloka",
        "date-ago",
        "date-ago",
        429,
        200,
        2,
        "EXPLAINED toloka-fuzzy-dates: `3 days ago` read; Prowlarr fails the search",
    ),
    (
        "toloka",
        "date-unix",
        "date-unix",
        429,
        200,
        2,
        "EXPLAINED toloka-fuzzy-dates: Unix seconds read; Prowlarr fails the search",
    ),
    (
        "anidub",
        "href-relative",
        "href-relative",
        429,
        200,
        3,
        "EXPLAINED anidub-relative-link: a link not absolute read against the list's address; Prowlarr fails the search",
    ),
    (
        "anidub",
        "href-rooted",
        "href-rooted",
        429,
        200,
        3,
        "EXPLAINED anidub-relative-link: a link not absolute read against the list's address; Prowlarr fails the search",
    ),
    (
        "anidub",
        "page-redirect",
        "keyword",
        200,
        200,
        3,
        "EXPLAINED anidub-page-redirect: a moved release page followed; Prowlarr reads the redirect's empty answer",
    ),
    (
        "orpheus",
        "nm-time-text",
        "nm-time-text",
        429,
        200,
        5,
        "EXPLAINED orpheus-group-time: `yesterday` read as yesterday; Prowlarr fails the search",
    ),
    (
        "orpheus",
        "nm-time-ago",
        "nm-time-ago",
        429,
        200,
        5,
        "EXPLAINED orpheus-group-time: `2 hours ago` read; Prowlarr fails the search",
    ),
    (
        "orpheus",
        "nm-time-hour",
        "nm-time-hour",
        429,
        200,
        5,
        "EXPLAINED orpheus-group-time: `1 hour ago` read; Prowlarr fails the search",
    ),
    (
        "orpheus",
        "nm-time-now",
        "nm-time-now",
        429,
        200,
        5,
        "EXPLAINED orpheus-group-time: `now` read; Prowlarr fails the search",
    ),
    (
        "dicmusic",
        "s-gt-text",
        "s-gt-text",
        429,
        200,
        1,
        "EXPLAINED dicmusic-group-time: `yesterday` read as yesterday; Prowlarr fails the search",
    ),
    (
        "dicmusic",
        "s-gt-ago",
        "s-gt-ago",
        429,
        200,
        1,
        "EXPLAINED dicmusic-group-time: `2 hours ago` read; Prowlarr fails the search",
    ),
    (
        "brokenstones",
        "s-gt-text",
        "s-gt-text",
        429,
        200,
        1,
        "EXPLAINED dicmusic-group-time: `yesterday` read as yesterday; Prowlarr fails the search",
    ),
    (
        "desigaane",
        "s-gt-text",
        "s-gt-text",
        429,
        200,
        1,
        "EXPLAINED dicmusic-group-time: `yesterday` read as yesterday; Prowlarr fails the search",
    ),
    (
        "brokenstones",
        "s-gt-ago",
        "s-gt-ago",
        429,
        200,
        1,
        "EXPLAINED dicmusic-group-time: `2 hours ago` read; Prowlarr fails the search",
    ),
    (
        "desigaane",
        "s-gt-ago",
        "s-gt-ago",
        429,
        200,
        1,
        "EXPLAINED dicmusic-group-time: `2 hours ago` read; Prowlarr fails the search",
    ),
    (
        "libble",
        "cat-missing",
        "cat-missing",
        429,
        200,
        5,
        "EXPLAINED libble-no-category-icon: the group read as Other; Prowlarr fails the search",
    ),
    (
        "hdtorrents",
        "hover-none",
        "hover-none",
        429,
        200,
        8,
        "EXPLAINED hdtorrents-missing-parts: the row read without a poster; Prowlarr fails the search",
    ),
    (
        "hdtorrents",
        "navus-one-cell",
        "navus-one-cell",
        429,
        200,
        8,
        "EXPLAINED hdtorrents-missing-parts: the page read without the rank; Prowlarr fails the search",
    ),
    (
        "xspeeds",
        "download-relative",
        "download-relative",
        500,
        200,
        8,
        "EXPLAINED xspeeds-relative-download-link: a relative download link read against the site's address; Prowlarr fails the search",
    ),
    (
        "bithdtv",
        "details-relative",
        "details-relative",
        429,
        200,
        8,
        "EXPLAINED bithdtv-relative-details-link: a relative details link read against the site's address; Prowlarr fails the search",
    ),
    (
        "revolutiontt",
        "banner-plain",
        "banner-plain",
        429,
        200,
        8,
        "EXPLAINED revolutiontt-rows: a banner without links passed over; Prowlarr fails the search",
    ),
    (
        "revolutiontt",
        "two-tables",
        "two-tables",
        429,
        200,
        8,
        "EXPLAINED revolutiontt-rows: the second table's header passed over; Prowlarr fails the search",
    ),
    (
        "speedapp",
        "ctype-upper",
        "keyword",
        429,
        200,
        3,
        "EXPLAINED speedapp-content-type-case: `Application/JSON` read; Prowlarr fails the search",
    ),
    (
        "speedapp",
        "ctype-upper",
        "after",
        429,
        200,
        3,
        "EXPLAINED speedapp-content-type-case: the indexer not backed off by the search before",
    ),
    (
        "speedapp",
        "tags-bad",
        "tags-bad",
        429,
        200,
        3,
        "EXPLAINED speedapp-unused-fields: `tags` not read; Prowlarr fails the search",
    ),
    (
        "speedapp",
        "season-text",
        "season-text",
        429,
        200,
        3,
        "EXPLAINED speedapp-unused-fields: `season` not read; Prowlarr fails the search",
    ),
    (
        "norbits",
        "grabs-blank",
        "grabs-blank",
        429,
        200,
        8,
        "EXPLAINED norbits-blank-snatches: an empty snatches cell read as a count not known; Prowlarr fails the search",
    ),
    (
        "alpharatio",
        "s-gt-text",
        "s-gt-text",
        429,
        200,
        1,
        "EXPLAINED dicmusic-group-time: `yesterday` read as yesterday; Prowlarr fails the search",
    ),
    (
        "alpharatio",
        "s-gt-ago",
        "s-gt-ago",
        429,
        200,
        1,
        "EXPLAINED dicmusic-group-time: `2 hours ago` read; Prowlarr fails the search",
    ),
    (
        "immortalseed",
        "download-relative",
        "download-relative",
        500,
        200,
        8,
        "EXPLAINED immortalseed-links: a relative download link read against the site's address; Prowlarr fails the search on it",
    ),
    (
        "uniotaku",
        "login",
        "renewed",
        429,
        200,
        3,
        "EXPLAINED uniotaku-session-ended: the site ended the session; dredgr logs in again, Prowlarr reads the login page and fails",
    ),
];

/// Trackers whose zone-less dates dredgr reads in the site's zone, summer time included, where
/// Prowlarr adds one fixed offset: (tracker, Prowlarr's offset in seconds east, the site's zone,
/// why). Each of Prowlarr's dates is taken back to the wall-clock text it read and that text read
/// in the zone, then compared; a tracker's case groups must have at least one date the two read
/// apart.
const SITE_ZONE_DATES: &[(&str, i32, EuZone, &str)] = &[(
    "filelist",
    7200,
    EuZone(7200),
    "EXPLAINED filelist-summer-time: the site's time read in Bucharest's zone (+0300 in summer); Prowlarr 3.1.0.5799 adds +0200 all year",
)];

/// Searches whose items differ from Prowlarr's in these attributes only, on purpose: (tracker,
/// group, case, attributes, why). The attributes must differ; the rest is compared.
const DIFFERENT_FIELDS: &[(&str, &str, &str, &[&str], &str)] = &[
    (
        "gazellegames",
        "size-neg",
        "size-neg",
        &["size", "enclosure"],
        "EXPLAINED gazellegames-out-of-range: a size below 0 written as 0; Prowlarr writes -5",
    ),
    (
        "gazellegames",
        "seed-neg",
        "seed-neg",
        &["attr:seeders", "attr:peers"],
        "EXPLAINED gazellegames-out-of-range: seeders below 0 written as 0, peers never below 0; Prowlarr writes -3 and -1",
    ),
    (
        "gazellegames",
        "leech-sum",
        "leech-sum",
        &["attr:peers"],
        "EXPLAINED gazellegames-out-of-range: the sum past 32 bits as it is; Prowlarr writes its overflow",
    ),
    (
        "myanonamouse",
        "seeders-neg",
        "seeders-neg",
        &["attr:seeders"],
        "EXPLAINED myanonamouse-out-of-range: seeders below 0 written as 0; Prowlarr writes -3",
    ),
    (
        "myanonamouse",
        "peers-sum",
        "peers-sum",
        &["attr:peers"],
        "EXPLAINED myanonamouse-out-of-range: the sum past 32 bits as it is; Prowlarr writes its overflow",
    ),
    (
        "headphones",
        "title-astral",
        "keyword",
        &["title", "description"],
        "EXPLAINED headphones-astral-title: an emoji kept; Prowlarr drops it",
    ),
    (
        "headphones",
        "guid-missing",
        "keyword",
        &["guid"],
        "EXPLAINED headphones-stable-guid: the download link as the guid; Prowlarr's is random",
    ),
    (
        "headphones",
        "cat-twice",
        "keyword",
        &["category", "order"],
        "EXPLAINED headphones-generic-reader: a category given twice written once; Prowlarr writes it twice",
    ),
    (
        "headphones",
        "lang-list",
        "keyword",
        &["newznab:attr:language", "order"],
        "EXPLAINED headphones-generic-reader: `English, German` read as two languages; Prowlarr's one",
    ),
    (
        "headphones",
        "other-attrs",
        "keyword",
        &["newznab:attr:tvdbid", "newznab:attr:coverurl", "order"],
        "EXPLAINED headphones-generic-reader: the TVDb id and cover read; Prowlarr's reader ignores them",
    ),
    (
        "nzbindex",
        "files-neg",
        "files-neg",
        &["newznab:attr:files", "order"],
        "EXPLAINED nzbindex-negative-files: a count of files below 0 not written; Prowlarr writes -3",
    ),
    (
        "shazbat",
        "no-info",
        "no-info",
        &["guid", "comments", "order"],
        "EXPLAINED shazbat-row-links: a torrent without its info link keyed by its file's link, no details; Prowlarr writes the base for both",
    ),
    (
        "shazbat",
        "timestamp-text",
        "timestamp-text",
        &["pubDate"],
        "EXPLAINED shazbat-timestamp: a timestamp that is no number is no date (a minute before now); Prowlarr reads 1970",
    ),
    (
        "shazbat",
        "timestamp-float",
        "timestamp-float",
        &["pubDate"],
        "EXPLAINED shazbat-timestamp: a fraction dropped; Prowlarr drops the dot (the year 2513)",
    ),
    (
        "shazbat",
        "timestamp-negative",
        "timestamp-negative",
        &["pubDate"],
        "EXPLAINED shazbat-timestamp: a negative timestamp before 1970; Prowlarr drops the sign",
    ),
    (
        "torrentscsv",
        "shapes",
        "shapes",
        &["attr:grabs", "attr:seeders", "attr:peers"],
        "EXPLAINED torrentscsv-negative-count, torrentscsv-peers: negative counts written as 0, a sum past 32 bits as it is; Prowlarr's are negative",
    ),
    (
        "torrentscsv",
        "seeders-text-neg",
        "seeders-text-neg",
        &["attr:seeders", "attr:peers"],
        "EXPLAINED torrentscsv-negative-count: a negative count written as 0, also from a text",
    ),
    (
        "torrentpotato",
        "shapes",
        "shapes",
        &["attr:seeders", "attr:peers"],
        "EXPLAINED dicmusic-out-of-range: negative counts written as 0, a sum past 32 bits as it is",
    ),
    (
        "knaben",
        "shapes",
        "shapes",
        &["attr:peers"],
        "EXPLAINED knaben-peers: seeders and leechers that sum past 32 bits written as their sum; Prowlarr's wraps around (negative)",
    ),
    (
        "rutracker",
        "utf8-page",
        "keyword",
        &["title", "description"],
        "EXPLAINED rutracker-utf8-page: a page that says it is UTF-8 and is read as UTF-8; Prowlarr reads it as windows-1251",
    ),
    (
        "subsplease",
        "date-null",
        "date-null",
        &["pubDate"],
        "EXPLAINED subsplease-no-date: .NET's least date, written at the zone's offset then (+0053) by dredgr, at +0100 and 00:20 by Prowlarr",
    ),
    (
        "subsplease",
        "date-missing",
        "date-missing",
        &["pubDate"],
        "EXPLAINED subsplease-no-date: .NET's least date, written at the zone's offset then (+0053) by dredgr, at +0100 and 00:20 by Prowlarr",
    ),
    (
        "subsplease",
        "date-empty",
        "date-empty",
        &["pubDate"],
        "EXPLAINED subsplease-no-date: .NET's least date, written at the zone's offset then (+0053) by dredgr, at +0100 and 00:20 by Prowlarr",
    ),
    (
        "subsplease",
        "date-year-one",
        "date-year-one",
        &["pubDate"],
        "EXPLAINED subsplease-no-date: .NET's least date, written at the zone's offset then (+0053) by dredgr, at +0100 and 00:20 by Prowlarr",
    ),
    (
        "bakabt",
        "grabs-neg",
        "grabs-neg",
        &["attr:grabs"],
        "EXPLAINED bakabt-out-of-range: dredgr writes a negative count as 0",
    ),
    (
        "bakabt",
        "seeders-neg",
        "seeders-neg",
        &["attr:seeders"],
        "EXPLAINED bakabt-out-of-range: dredgr writes a negative count as 0",
    ),
    (
        "btn",
        "seeders-neg",
        "seeders-neg",
        &["attr:seeders"],
        "EXPLAINED btn-negative-count: dredgr writes a negative count as 0",
    ),
    (
        "hdbits",
        "seeders-neg",
        "seeders-neg",
        &["attr:seeders"],
        "EXPLAINED hdbits-negative-count: dredgr writes a negative count as 0",
    ),
    (
        "beyondhd",
        "seeders-neg",
        "seeders-neg",
        &["attr:seeders"],
        "EXPLAINED beyondhd-negative-count: dredgr writes a negative count as 0",
    ),
    (
        "bithdtv",
        "details-rooted",
        "details-rooted",
        &["guid", "comments"],
        "EXPLAINED bithdtv-relative-details-link: a rooted details link read against the site's address; Prowlarr links `file:///details.php%3F..`",
    ),
    (
        "torrentbytes",
        "details-rooted",
        "details-rooted",
        &["guid", "comments"],
        "EXPLAINED torrentbytes-links: a rooted details link read against the site's address; Prowlarr's has `//`",
    ),
    (
        "torrentbytes",
        "details-absolute",
        "details-absolute",
        &["guid", "comments"],
        "EXPLAINED torrentbytes-links: an absolute details link kept; Prowlarr puts the site's address before it",
    ),
    (
        "beyondhd",
        "times-neg",
        "times-neg",
        &["attr:grabs"],
        "EXPLAINED beyondhd-negative-count: dredgr writes a negative count as 0",
    ),
    (
        "filelist",
        "seeders-neg",
        "seeders-neg",
        &["attr:seeders"],
        "EXPLAINED filelist-negative-values: dredgr writes a negative count as 0",
    ),
    (
        "filelist",
        "imdb-neg",
        "imdb-neg",
        &["attr:imdb", "order"],
        "EXPLAINED filelist-negative-values: dredgr writes no negative IMDb id",
    ),
    (
        "filelist",
        "files-big",
        "files-big",
        &["attr:files"],
        "EXPLAINED filelist-big-counts: dredgr writes the site's count above 2^31",
    ),
    (
        "filelist",
        "times-big",
        "times-big",
        &["attr:grabs"],
        "EXPLAINED filelist-big-counts: dredgr writes the site's count above 2^31",
    ),
    (
        "filelist",
        "leechers-sum",
        "leechers-sum",
        &["attr:peers"],
        "EXPLAINED filelist-big-counts: dredgr writes the sum above 2^31",
    ),
    (
        "torrentday",
        "seeders-neg",
        "seeders-neg",
        &["attr:seeders"],
        "EXPLAINED torrentday-out-of-range: dredgr writes a negative count as 0",
    ),
    (
        "torrentday",
        "peers-sum",
        "peers-sum",
        &["attr:peers"],
        "EXPLAINED torrentday-out-of-range: dredgr writes the sum above 2^31",
    ),
    (
        "animebytes",
        "seeders-neg",
        "seeders-neg",
        &["attr:seeders"],
        "EXPLAINED animebytes-out-of-range: dredgr writes a negative count as 0",
    ),
    (
        "animebytes",
        "leechers-sum",
        "leechers-sum",
        &["attr:peers"],
        "EXPLAINED animebytes-out-of-range: dredgr writes the sum above 2^31",
    ),
    (
        "animebytes",
        "size-big",
        "size-big",
        &["attr:minimumseedtime"],
        "EXPLAINED animebytes-out-of-range: dredgr writes the seed time unwrapped",
    ),
    (
        "nebulance",
        "seed-neg",
        "seed-neg",
        &["attr:seeders"],
        "EXPLAINED nebulance-out-of-range: dredgr writes a negative count as 0",
    ),
    (
        "nebulance",
        "snatch-neg",
        "snatch-neg",
        &["attr:grabs"],
        "EXPLAINED nebulance-out-of-range: dredgr writes a negative count as 0",
    ),
    (
        "nebulance",
        "leech-sum",
        "leech-sum",
        &["attr:peers"],
        "EXPLAINED nebulance-out-of-range: dredgr writes the sum above 2^31",
    ),
    (
        "mteamtp",
        "seeders-neg",
        "seeders-neg",
        &["attr:seeders"],
        "EXPLAINED mteamtp-out-of-range: dredgr writes a negative count as 0",
    ),
    (
        "mteamtp",
        "times-neg",
        "times-neg",
        &["attr:grabs"],
        "EXPLAINED mteamtp-out-of-range: dredgr writes a negative count as 0",
    ),
    (
        "mteamtp",
        "files-neg",
        "files-neg",
        &["attr:files"],
        "EXPLAINED mteamtp-out-of-range: dredgr writes a negative count as 0",
    ),
    (
        "mteamtp",
        "leechers-sum",
        "leechers-sum",
        &["attr:peers"],
        "EXPLAINED mteamtp-out-of-range: dredgr writes the sum above 2^31",
    ),
    (
        "greatposterwall",
        "seed-neg",
        "seed-neg",
        &["attr:seeders"],
        "EXPLAINED greatposterwall-out-of-range: dredgr writes a negative count as 0",
    ),
    (
        "greatposterwall",
        "leech-sum",
        "leech-sum",
        &["attr:peers"],
        "EXPLAINED greatposterwall-out-of-range: dredgr writes the sum above 2^31",
    ),
    (
        "greatposterwall",
        "time-z",
        "time-z",
        &["pubDate"],
        "EXPLAINED greatposterwall-time-zone: dredgr reads a time marked `Z` as UTC, Prowlarr as China's",
    ),
    (
        "greatposterwall",
        "time-offset",
        "time-offset",
        &["pubDate"],
        "EXPLAINED greatposterwall-time-zone: dredgr reads a time with its offset at it, Prowlarr converts it and reads the result as China's",
    ),
    (
        "redacted",
        "seed-neg",
        "seed-neg",
        &["attr:seeders"],
        "EXPLAINED redacted-out-of-range: dredgr writes a negative count as 0",
    ),
    (
        "redacted",
        "leech-sum",
        "leech-sum",
        &["attr:peers"],
        "EXPLAINED redacted-out-of-range: dredgr writes the sum above 2^31",
    ),
    (
        "orpheus",
        "seed-neg",
        "seed-neg",
        &["attr:seeders"],
        "EXPLAINED orpheus-out-of-range: dredgr writes a negative count as 0",
    ),
    (
        "orpheus",
        "leech-sum",
        "leech-sum",
        &["attr:peers"],
        "EXPLAINED orpheus-out-of-range: dredgr writes the sum above 2^31",
    ),
    (
        "orpheus",
        "nm-time-iso",
        "nm-time-iso",
        &["pubDate"],
        "EXPLAINED orpheus-group-time: dredgr reads `T12:34:56Z` as 12:34:56 UTC, Prowlarr as 12:34:00 local",
    ),
    (
        "orpheus",
        "nm-time-zone",
        "nm-time-zone",
        &["pubDate"],
        "EXPLAINED orpheus-group-time: dredgr reads `12:34:56 +05:00` at +05:00, Prowlarr as 12:34:56 local",
    ),
    (
        "orpheus",
        "nm-time-yesterday",
        "nm-time-yesterday",
        &["pubDate"],
        "EXPLAINED orpheus-group-time: dredgr reads `Yesterday 12:00` as yesterday's, Prowlarr as today's",
    ),
    (
        "secretcinema",
        "seed-neg",
        "seed-neg",
        &["attr:seeders"],
        "EXPLAINED secretcinema-out-of-range: dredgr writes a negative count as 0",
    ),
    (
        "secretcinema",
        "leech-sum",
        "leech-sum",
        &["attr:peers"],
        "EXPLAINED secretcinema-out-of-range: dredgr writes the sum above 2^31",
    ),
    (
        "secretcinema",
        "time-z",
        "time-z",
        &["pubDate"],
        "EXPLAINED secretcinema-time-zone: dredgr reads a time marked `Z` as UTC, Prowlarr as UTC+2",
    ),
    (
        "secretcinema",
        "time-offset",
        "time-offset",
        &["pubDate"],
        "EXPLAINED secretcinema-time-zone: dredgr reads a time with its offset at it, Prowlarr converts it and reads the result as UTC+2",
    ),
    (
        "secretcinema",
        "s-gt-fraction",
        "s-gt-fraction",
        &["pubDate"],
        "EXPLAINED secretcinema-group-time: dredgr drops the fraction of `1762900000.5` (2025), Prowlarr joins its digits (2528)",
    ),
    (
        "secretcinema",
        "rows",
        "rss",
        &["title"],
        "EXPLAINED secretcinema-title-name: dredgr keeps `SD` and `bdmv` in the film's name, Prowlarr replaces them there too",
    ),
    (
        "secretcinema",
        "rows",
        "movie",
        &["title"],
        "EXPLAINED secretcinema-title-name: dredgr keeps `SD` and `bdmv` in the film's name, Prowlarr replaces them there too",
    ),
    (
        "secretcinema",
        "rows",
        "music",
        &["title"],
        "EXPLAINED secretcinema-title-name: dredgr keeps `SD` and `bdmv` in the film's name, Prowlarr replaces them there too",
    ),
    (
        "secretcinema",
        "cats-a",
        "movies",
        &["title"],
        "EXPLAINED secretcinema-title-name: dredgr keeps `SD` and `bdmv` in the film's name, Prowlarr replaces them there too",
    ),
    (
        "secretcinema",
        "cats-a",
        "both",
        &["title"],
        "EXPLAINED secretcinema-title-name: dredgr keeps `SD` and `bdmv` in the film's name, Prowlarr replaces them there too",
    ),
    (
        "secretcinema",
        "cats-b",
        "custom",
        &["title"],
        "EXPLAINED secretcinema-title-name: dredgr keeps `SD` and `bdmv` in the film's name, Prowlarr replaces them there too",
    ),
    (
        "secretcinema",
        "filter",
        "none",
        &["title"],
        "EXPLAINED secretcinema-title-name: dredgr keeps `SD` and `bdmv` in the film's name, Prowlarr replaces them there too",
    ),
    (
        "secretcinema",
        "filter",
        "movie",
        &["title"],
        "EXPLAINED secretcinema-title-name: dredgr keeps `SD` and `bdmv` in the film's name, Prowlarr replaces them there too",
    ),
    (
        "secretcinema",
        "filter",
        "movie-imdb",
        &["title"],
        "EXPLAINED secretcinema-title-name: dredgr keeps `SD` and `bdmv` in the film's name, Prowlarr replaces them there too",
    ),
    (
        "secretcinema",
        "filter",
        "music",
        &["title"],
        "EXPLAINED secretcinema-title-name: dredgr keeps `SD` and `bdmv` in the film's name, Prowlarr replaces them there too",
    ),
    (
        "secretcinema",
        "token-preferred",
        "rss",
        &["title"],
        "EXPLAINED secretcinema-title-name: dredgr keeps `SD` and `bdmv` in the film's name, Prowlarr replaces them there too",
    ),
    (
        "secretcinema",
        "token-required",
        "rss",
        &["title"],
        "EXPLAINED secretcinema-title-name: dredgr keeps `SD` and `bdmv` in the film's name, Prowlarr replaces them there too",
    ),
    (
        "dicmusic",
        "seed-neg",
        "seed-neg",
        &["attr:seeders"],
        "EXPLAINED dicmusic-out-of-range: dredgr writes a negative count as 0",
    ),
    (
        "dicmusic",
        "leech-sum",
        "leech-sum",
        &["attr:peers"],
        "EXPLAINED dicmusic-out-of-range: dredgr writes the sum above 2^31",
    ),
    (
        "dicmusic",
        "cover-upper",
        "cover-upper",
        &["attr:coverurl"],
        "EXPLAINED dicmusic-cover: dredgr takes `HTTPS://..` as the link it is, Prowlarr joins it to the site's address",
    ),
    (
        "dicmusic",
        "cover-spaced",
        "cover-spaced",
        &["attr:coverurl"],
        "EXPLAINED dicmusic-cover: dredgr drops the spaces before ` https://..`, Prowlarr joins it to the site's address",
    ),
    (
        "torrentrss",
        "dates",
        "rss",
        &["pubDate"],
        "EXPLAINED torrentrss-dates: dredgr reads EST as -0500, Prowlarr as UTC",
    ),
    (
        "torrentrss",
        "no-guid",
        "rss",
        &["guid"],
        "EXPLAINED torrentrss-stable-guid: dredgr's guid is the item's file link, Prowlarr's a new random one each fetch",
    ),
    (
        "torrentrss",
        "seeders-desc",
        "rss",
        &["attr:seeders", "attr:peers"],
        "EXPLAINED torrentrss-counts: dredgr reads `Label: N` before `N label`",
    ),
    (
        "torrentrss",
        "shape-change",
        "changed",
        &["size", "enclosure"],
        "EXPLAINED torrentrss-shape-per-answer: dredgr reads the feed's sizes as it is now, Prowlarr by the shape it guessed at the add",
    ),
    (
        "torrentrss",
        "shape-change",
        "after-test",
        &["size", "enclosure"],
        "EXPLAINED torrentrss-shape-per-answer: dredgr reads the feed's sizes as it is now, Prowlarr by the shape it guessed at the add",
    ),
    (
        "torrentrss",
        "size-formats",
        "rss",
        &["size", "enclosure"],
        "EXPLAINED torrentrss-sizes: dredgr reads `2.5 TB` and four decimals, Prowlarr gives 0",
    ),
    (
        "brokenstones",
        "seed-neg",
        "seed-neg",
        &["attr:seeders"],
        "EXPLAINED dicmusic-out-of-range: dredgr writes a negative count as 0",
    ),
    (
        "desigaane",
        "seed-neg",
        "seed-neg",
        &["attr:seeders"],
        "EXPLAINED dicmusic-out-of-range: dredgr writes a negative count as 0",
    ),
    (
        "brokenstones",
        "leech-sum",
        "leech-sum",
        &["attr:peers"],
        "EXPLAINED dicmusic-out-of-range: dredgr writes the sum above 2^31",
    ),
    (
        "desigaane",
        "leech-sum",
        "leech-sum",
        &["attr:peers"],
        "EXPLAINED dicmusic-out-of-range: dredgr writes the sum above 2^31",
    ),
    (
        "brokenstones",
        "cover-upper",
        "cover-upper",
        &["attr:coverurl"],
        "EXPLAINED dicmusic-cover: dredgr takes `HTTPS://..` as the link it is, Prowlarr joins it to the site's address",
    ),
    (
        "desigaane",
        "cover-upper",
        "cover-upper",
        &["attr:coverurl"],
        "EXPLAINED dicmusic-cover: dredgr takes `HTTPS://..` as the link it is, Prowlarr joins it to the site's address",
    ),
    (
        "brokenstones",
        "cover-spaced",
        "cover-spaced",
        &["attr:coverurl"],
        "EXPLAINED dicmusic-cover: dredgr drops the spaces before ` https://..`, Prowlarr joins it to the site's address",
    ),
    (
        "desigaane",
        "cover-spaced",
        "cover-spaced",
        &["attr:coverurl"],
        "EXPLAINED dicmusic-cover: dredgr drops the spaces before ` https://..`, Prowlarr joins it to the site's address",
    ),
    (
        "libble",
        "leech-sum",
        "leech-sum",
        &["attr:peers"],
        "EXPLAINED dicmusic-out-of-range: dredgr writes the sum above 2^31",
    ),
    (
        "revolutiontt",
        "details-rooted",
        "details-rooted",
        &["guid", "comments"],
        "EXPLAINED revolutiontt-links: a rooted details link read against the site's address; Prowlarr's has `//`",
    ),
    (
        "revolutiontt",
        "details-absolute",
        "details-absolute",
        &["guid", "comments"],
        "EXPLAINED revolutiontt-links: an absolute details link kept; Prowlarr puts the site's address before it",
    ),
    (
        "revolutiontt",
        "files-commas",
        "files-commas",
        &["attr:files"],
        "EXPLAINED revolutiontt-counts: `1,234` files read whole; Prowlarr stops at the comma",
    ),
    (
        "revolutiontt",
        "grabs-commas",
        "grabs-commas",
        &["attr:grabs"],
        "EXPLAINED revolutiontt-counts: `12,345` snatches read whole; Prowlarr stops at the comma",
    ),
    (
        "pixelhd",
        "imdb-query",
        "imdb-query",
        &["attr:imdb", "order"],
        "EXPLAINED pixelhd-imdb-link: the id read from a link with a query; Prowlarr has none",
    ),
    (
        "pixelhd",
        "imdb-sub-page",
        "imdb-sub-page",
        &["attr:imdb", "order"],
        "EXPLAINED pixelhd-imdb-link: the id read from a link to a sub-page; Prowlarr has none",
    ),
    (
        "scenehd",
        "name-date",
        "name-date",
        &["title"],
        "EXPLAINED scenehd-texts-as-sent: a name that looks like a date kept as sent; Prowlarr rewrites it as a .NET date",
    ),
    (
        "scenehd",
        "seeders-neg",
        "seeders-neg",
        &["attr:seeders"],
        "EXPLAINED scenehd-out-of-range: a negative count is 0",
    ),
    ("scenehd", "grabs-neg", "grabs-neg", &["attr:grabs"], "EXPLAINED scenehd-out-of-range: a negative count is 0"),
    (
        "scenehd",
        "peers-sum",
        "peers-sum",
        &["attr:peers"],
        "EXPLAINED scenehd-out-of-range: the sum without 32-bit overflow",
    ),
    (
        "speedapp",
        "seeders-neg",
        "seeders-neg",
        &["attr:seeders"],
        "EXPLAINED speedapp-out-of-range: a negative count is 0",
    ),
    (
        "speedapp",
        "peers-sum",
        "peers-sum",
        &["attr:peers"],
        "EXPLAINED speedapp-out-of-range: the sum without 32-bit overflow",
    ),
    (
        "speedapp",
        "dvf-null",
        "dvf-null",
        &["attr:downloadvolumefactor", "attr:tag", "order"],
        "EXPLAINED speedapp-missing-factors: a null factor is 1, no freeleech",
    ),
    (
        "speedapp",
        "dvf-missing",
        "dvf-missing",
        &["attr:downloadvolumefactor", "attr:tag", "order"],
        "EXPLAINED speedapp-missing-factors: a missing factor is 1, no freeleech",
    ),
    (
        "speedapp",
        "uvf-null",
        "uvf-null",
        &["attr:uploadvolumefactor", "attr:tag", "order"],
        "EXPLAINED speedapp-missing-factors: a null factor is 1, not neutral leech",
    ),
    (
        "norbits",
        "details-absolute",
        "details-absolute",
        &["guid", "comments"],
        "EXPLAINED norbits-links: an absolute details link kept; Prowlarr puts the site's address before it",
    ),
    (
        "alpharatio",
        "seed-neg",
        "seed-neg",
        &["attr:seeders"],
        "EXPLAINED dicmusic-out-of-range: dredgr writes a negative count as 0",
    ),
    (
        "alpharatio",
        "leech-sum",
        "leech-sum",
        &["attr:peers"],
        "EXPLAINED dicmusic-out-of-range: dredgr writes the sum above 2^31",
    ),
    (
        "alpharatio",
        "cover-upper",
        "cover-upper",
        &["attr:coverurl"],
        "EXPLAINED dicmusic-cover: dredgr takes `HTTPS://..` as the link it is, Prowlarr joins it to the site's address",
    ),
    (
        "alpharatio",
        "cover-spaced",
        "cover-spaced",
        &["attr:coverurl"],
        "EXPLAINED dicmusic-cover: dredgr drops the spaces before ` https://..`, Prowlarr joins it to the site's address",
    ),
    (
        "immortalseed",
        "details-relative",
        "details-relative",
        &["guid", "comments"],
        "EXPLAINED immortalseed-links: a relative details link read against the site's address; Prowlarr gives it as it is",
    ),
    (
        "immortalseed",
        "details-rooted",
        "details-rooted",
        &["guid", "comments"],
        "EXPLAINED immortalseed-links: a rooted details link read against the site's address; Prowlarr gives it as it is",
    ),
    (
        "torrentsyndikat",
        "seed-neg",
        "seed-neg",
        &["attr:seeders"],
        "EXPLAINED torrentsyndikat-out-of-range: dredgr writes a negative count as 0",
    ),
    (
        "torrentsyndikat",
        "snatch-neg",
        "snatch-neg",
        &["attr:grabs"],
        "EXPLAINED torrentsyndikat-out-of-range: dredgr writes a negative count as 0",
    ),
    (
        "torrentsyndikat",
        "leech-sum",
        "leech-sum",
        &["attr:peers"],
        "EXPLAINED torrentsyndikat-out-of-range: dredgr writes the sum above 2^31",
    ),
    (
        "torrentsyndikat",
        "imdb-neg",
        "imdb-neg",
        &["attr:imdb", "order"],
        "EXPLAINED torrentsyndikat-out-of-range: dredgr writes no negative IMDb id",
    ),
    (
        "torrentsyndikat",
        "tmdb-neg",
        "tmdb-neg",
        &["attr:tmdbid", "order"],
        "EXPLAINED torrentsyndikat-out-of-range: dredgr writes no negative TMDb id",
    ),
    (
        "torrentsyndikat",
        "poster-absolute",
        "poster-absolute",
        &["attr:coverurl"],
        "EXPLAINED torrentsyndikat-links: an absolute poster link kept; Prowlarr writes it after the site's address",
    ),
    (
        "uniotaku",
        "seeders-neg",
        "seeders-neg",
        &["attr:seeders", "attr:peers"],
        "EXPLAINED uniotaku-out-of-range: dredgr writes a negative count as 0",
    ),
    (
        "uniotaku",
        "counts-sum-big",
        "counts-sum-big",
        &["attr:peers"],
        "EXPLAINED uniotaku-out-of-range: dredgr writes the sum above 2^31",
    ),
];

/// Searches whose items come in another order than Prowlarr's on purpose, a declared field
/// difference moving them: (tracker, group, case, why). The items are compared matched by
/// guid, and the order must differ.
const REORDERED: &[(&str, &str, &str, &str)] = &[
    (
        "greatposterwall",
        "time-offset",
        "time-offset",
        "EXPLAINED greatposterwall-time-zone: dredgr's 11:34:56 UTC sorts the torrent before one of 04:34:56; Prowlarr's 03:34:56 after it",
    ),
    (
        "orpheus",
        "nm-time-date",
        "nm-time-date",
        "EXPLAINED orpheus-group-time: dredgr sorts by the instant, 12:34:56 local after 12:34:56 UTC; Prowlarr by wall-clock time, a tie",
    ),
    (
        "orpheus",
        "nm-time-t",
        "nm-time-t",
        "EXPLAINED orpheus-group-time: dredgr sorts by the instant, 12:34:56 local after 12:34:56 UTC; Prowlarr by wall-clock time, a tie",
    ),
    (
        "orpheus",
        "nm-time-offset",
        "nm-time-offset",
        "EXPLAINED orpheus-group-time: dredgr sorts by the instant, 12:34:56 +01:00 after 12:34:56 UTC; Prowlarr by wall-clock time, a tie",
    ),
    (
        "orpheus",
        "nm-time-zone",
        "nm-time-zone",
        "EXPLAINED orpheus-group-time: dredgr's 07:34:56 UTC sorts after 12:34:56 UTC; Prowlarr's 12:34:56 local ties it",
    ),
    (
        "orpheus",
        "nm-time-iso",
        "nm-time-iso",
        "EXPLAINED orpheus-group-time: dredgr's 12:34:56 UTC ties 12:34:56 UTC (the site's order); Prowlarr's 12:34:00 local sorts after it",
    ),
    (
        "secretcinema",
        "time-offset",
        "time-offset",
        "EXPLAINED secretcinema-time-zone: dredgr's 11:34:56 UTC sorts the torrent before one of 10:34:56; Prowlarr's 09:34:56 after it",
    ),
];

/// Searches where dredgr answers Prowlarr's items and more after them, on purpose: (tracker,
/// group, case, dredgr's count, why). Prowlarr's items are compared with dredgr's first ones.
const MORE_ITEMS: &[(&str, &str, &str, usize, &str)] = &[
    (
        "torrentrss",
        "dates",
        "rss",
        9,
        "EXPLAINED torrentrss-dates: dredgr reads a date whose weekday is wrong (`Sun, 10 Nov 2025`), Prowlarr leaves the item out",
    ),
    (
        "torrentbytes",
        "row-blank-first",
        "row-blank-first",
        8,
        "EXPLAINED torrentbytes-blank-row: a blank row first; Prowlarr stops reading there",
    ),
    (
        "torrentbytes",
        "row-blank-middle",
        "row-blank-middle",
        8,
        "EXPLAINED torrentbytes-blank-row: a blank row third; Prowlarr stops reading there",
    ),
    (
        "torrentbytes",
        "title-blank",
        "title-blank",
        7,
        "EXPLAINED torrentbytes-blank-row: the first row's title blank; Prowlarr stops reading there",
    ),
    (
        "torrentbytes",
        "details-first",
        "details-first",
        7,
        "EXPLAINED torrentbytes-blank-row: the download link where the details link should be, so no title; Prowlarr stops reading there",
    ),
];

/// Searches where dredgr asks the site more than Prowlarr did and answers more, on purpose:
/// (tracker, group, case, dredgr's items, why). Prowlarr's requests must be dredgr's first ones;
/// the items are compared in the Jackett replay (`compare_jackett::replay`), where Jackett asks
/// as dredgr does.
const ASKS_MORE: &[(&str, &str, &str, usize, &str)] = &[
    (
        "mteamtp",
        "cats-b",
        "movie-xxx",
        15,
        "EXPLAINED mteamtp-adult-movie-search: a movie search for adult categories asks the adult section too; Prowlarr asks nothing",
    ),
    (
        "mteamtp",
        "cats-b",
        "movie-mixed",
        20,
        "EXPLAINED mteamtp-adult-movie-search: a movie search for adult categories asks the adult section too; Prowlarr only the normal one",
    ),
];

/// Searches where dredgr answers one release more than Prowlarr, on purpose: (tracker, group,
/// case, the place of dredgr's item, why). Prowlarr's items are compared with dredgr's others.
const MORE_ITEM_AT: &[(&str, &str, &str, usize, &str)] = &[
    (
        "torrentbytes",
        "cat-second-arg",
        "cat-second-arg",
        0,
        "EXPLAINED torrentbytes-links: the category read from the link's `cat`; Prowlarr reads `38&incldead=1` and drops the row",
    ),
    (
        "torrentbytes",
        "cat-first-arg",
        "cat-first-arg",
        0,
        "EXPLAINED torrentbytes-links: the category read from the link's `cat`; Prowlarr reads `1&cat=38` and drops the row",
    ),
    (
        "torrentbytes",
        "cat-rooted",
        "cat-rooted",
        0,
        "EXPLAINED torrentbytes-links: the category read from a rooted link; Prowlarr drops the row",
    ),
    (
        "torrentbytes",
        "cat-absolute",
        "cat-absolute",
        0,
        "EXPLAINED torrentbytes-links: the category read from an absolute link; Prowlarr drops the row",
    ),
    (
        "revolutiontt",
        "no-header",
        "no-header",
        0,
        "EXPLAINED revolutiontt-rows: the first row a torrent; Prowlarr passes over it as the header",
    ),
    (
        "revolutiontt",
        "thead",
        "thead",
        0,
        "EXPLAINED revolutiontt-rows: the header in a `thead`, the first row a torrent; Prowlarr passes over it",
    ),
    (
        "revolutiontt",
        "cat-second-arg",
        "cat-second-arg",
        0,
        "EXPLAINED revolutiontt-links: the category read from the link's `cat`; Prowlarr reads `42&incldead=1` and drops the row",
    ),
    (
        "revolutiontt",
        "cat-first-arg",
        "cat-first-arg",
        0,
        "EXPLAINED revolutiontt-links: the category read from the link's `cat`; Prowlarr reads `incldead=1&cat=42` whole and drops the row",
    ),
    (
        "revolutiontt",
        "cat-rooted",
        "cat-rooted",
        0,
        "EXPLAINED revolutiontt-links: the category read from a rooted link; Prowlarr drops the row",
    ),
    (
        "revolutiontt",
        "cat-absolute",
        "cat-absolute",
        0,
        "EXPLAINED revolutiontt-links: the category read from an absolute link; Prowlarr drops the row",
    ),
];

/// Searches where dredgr leaves out some of Prowlarr's items on purpose: (tracker, group, case,
/// Prowlarr's items left out by place, why). The others are compared with dredgr's in order.
const FEWER_ITEMS: &[(&str, &str, &str, &[usize], &str)] = &[
    (
        "headphones",
        "all-other-type",
        "keyword",
        &[0, 1, 2],
        "EXPLAINED headphones-enclosure-type: items whose enclosure is no nzb's left out; Prowlarr answers them as nzbs",
    ),
    (
        "headphones",
        "enclosure-torrent",
        "keyword",
        &[1],
        "EXPLAINED headphones-enclosure-type: a torrent enclosure left out; Prowlarr answers it as an nzb",
    ),
    (
        "anidub",
        "tab-no-id",
        "tab-no-id",
        &[0],
        "EXPLAINED anidub-tab-without-id: a torrent's tab without its id left out; Prowlarr links it to the page and a download of no id",
    ),
    (
        "anidub",
        "tab-nested",
        "tab-nested",
        &[0],
        "EXPLAINED anidub-tab-without-id: a torrent's tab inside a wrapper left out; Prowlarr reads the wrapper as a tab without an id",
    ),
    (
        "shazbat",
        "no-download",
        "no-download",
        &[0],
        "EXPLAINED shazbat-row-links: a torrent without its file's link left out; Prowlarr links it to the site's base",
    ),
    (
        "shazbat",
        "tds-four",
        "tds-four",
        &[0],
        "EXPLAINED shazbat-row-links: a row of four cells (no fifth, no links) left out; Prowlarr links it to the site's base, its fourth cell the title",
    ),
    (
        "hdtorrents",
        "download-text",
        "download-text",
        &[0],
        "EXPLAINED hdtorrents-no-download-link: a download cell of text; Prowlarr links the site's root",
    ),
    (
        "hdtorrents",
        "download-nolink",
        "download-nolink",
        &[0],
        "EXPLAINED hdtorrents-no-download-link: an icon without its link; Prowlarr links the site's root",
    ),
    (
        "speedcd",
        "download-none",
        "download-none",
        &[0],
        "EXPLAINED speedcd-no-download-link: no download link; Prowlarr links the site's root",
    ),
    (
        "speedcd",
        "download-other",
        "download-other",
        &[0],
        "EXPLAINED speedcd-no-download-link: a link that is not `/download/`; Prowlarr links the site's root",
    ),
    (
        "speedcd",
        "download-absolute",
        "download-absolute",
        &[0],
        "EXPLAINED speedcd-no-download-link: an absolute link; Prowlarr links the site's root",
    ),
    (
        "xspeeds",
        "download-none",
        "download-none",
        &[0],
        "EXPLAINED xspeeds-no-download-link: no download link; Prowlarr gives the release without one",
    ),
    (
        "xspeeds",
        "download-elsewhere",
        "download-elsewhere",
        &[0],
        "EXPLAINED xspeeds-no-download-link: a cell of text; Prowlarr gives the release without a link",
    ),
    (
        "revolutiontt",
        "download-no-href",
        "download-no-href",
        &[0],
        "EXPLAINED revolutiontt-no-download-link: no file to give; Prowlarr links the home page",
    ),
    (
        "pixelhd",
        "download-none",
        "download-none",
        &[0],
        "EXPLAINED pixelhd-download-link: no file to give; Prowlarr links the site's address",
    ),
    (
        "norbits",
        "download-none",
        "download-none",
        &[0],
        "EXPLAINED norbits-links: no file to give; Prowlarr links the site's address",
    ),
    (
        "immortalseed",
        "download-none",
        "download-none",
        &[0],
        "EXPLAINED immortalseed-links: no file to give; Prowlarr gives the release without a download link",
    ),
    (
        "pretome",
        "download-none",
        "download-none",
        &[0],
        "EXPLAINED pretome-links: no file to give; Prowlarr gives the site's address as the file",
    ),
    (
        "pretome",
        "download-rooted",
        "download-rooted",
        &[0],
        "EXPLAINED pretome-links: a rooted download link is none Prowlarr reads, so no file to give; Prowlarr gives the site's address as the file",
    ),
    (
        "pretome",
        "download-absolute",
        "download-absolute",
        &[0],
        "EXPLAINED pretome-links: no relative download link, so no file to give; Prowlarr gives the site's address as the file",
    ),
    (
        "torrentsyndikat",
        "id-null",
        "id-null",
        &[0],
        "EXPLAINED torrentsyndikat-links: a torrent without an id; Prowlarr gives links without one",
    ),
    (
        "torrentsyndikat",
        "id-missing",
        "id-missing",
        &[0],
        "EXPLAINED torrentsyndikat-links: a torrent without an id; Prowlarr gives links without one",
    ),
    (
        "uniotaku",
        "details-none",
        "details-none",
        &[0],
        "EXPLAINED uniotaku-no-name: a row without a details link Prowlarr reads, or without a name; Prowlarr answers the group alone, the site's address its link",
    ),
    (
        "uniotaku",
        "details-rooted",
        "details-rooted",
        &[0],
        "EXPLAINED uniotaku-no-name: a row without a details link Prowlarr reads, or without a name; Prowlarr answers the group alone, the site's address its link",
    ),
    (
        "uniotaku",
        "details-absolute",
        "details-absolute",
        &[0],
        "EXPLAINED uniotaku-no-name: a row without a details link Prowlarr reads, or without a name; Prowlarr answers the group alone, the site's address its link",
    ),
    (
        "uniotaku",
        "details-upper",
        "details-upper",
        &[0],
        "EXPLAINED uniotaku-no-name: a row without a details link Prowlarr reads, or without a name; Prowlarr answers the group alone, the site's address its link",
    ),
    (
        "uniotaku",
        "details-null",
        "details-null",
        &[0],
        "EXPLAINED uniotaku-no-name: a row without a details link Prowlarr reads, or without a name; Prowlarr answers the group alone, the site's address its link",
    ),
    (
        "uniotaku",
        "details-number",
        "details-number",
        &[0],
        "EXPLAINED uniotaku-no-name: a row without a details link Prowlarr reads, or without a name; Prowlarr answers the group alone, the site's address its link",
    ),
    (
        "uniotaku",
        "no-title-group",
        "no-title-group",
        &[0],
        "EXPLAINED uniotaku-no-name: a row without a details link Prowlarr reads, or without a name; Prowlarr answers the group alone, the site's address its link",
    ),
    (
        "uniotaku",
        "title-blank",
        "title-blank",
        &[0],
        "EXPLAINED uniotaku-no-name: a row without a details link Prowlarr reads, or without a name; Prowlarr answers the group alone, the site's address its link",
    ),
    (
        "uniotaku",
        "two-no-link",
        "two-no-link",
        &[0],
        "EXPLAINED uniotaku-no-name: a row without a details link Prowlarr reads, or without a name; Prowlarr answers the group alone, the site's address its link",
    ),
];

/// As [`MORE_ITEMS`], continued for later trackers.
const MORE_ITEMS_B: &[(&str, &str, &str, usize, &str)] = &[
    (
        "headphones",
        "cats-standard",
        "keyword",
        2,
        "EXPLAINED headphones-standard-categories: items in standard categories Prowlarr does not map kept; Prowlarr drops them",
    ),
    (
        "headphones",
        "usenetdate-bad",
        "keyword",
        2,
        "EXPLAINED headphones-bad-usenetdate: an item whose usenetdate is no date dated by its pubDate; Prowlarr drops it",
    ),
];

/// Adds both refuse, in other words on purpose: (tracker, group, why).
const DIFFERENT_REFUSALS: &[(&str, &str, &str)] = &[(
    "torrentrss",
    "html",
    "EXPLAINED torrentrss-html-first: an HTML page is refused as HTML (Prowlarr: \"Empty feed\" when the page is well-formed XML)",
)];

/// Groups whose searches differ from Prowlarr's on purpose: (tracker, group, why). dredgr
/// answers each with releases where Prowlarr failed and then held the indexer in back-off.
const DIFFERENT_GROUPS: &[(&str, &str, &str)] = &[
    (
        "ptp",
        "charset",
        "EXPLAINED ptp-json-charset: Prowlarr refuses a JSON answer whose content type has a charset; dredgr reads it",
    ),
    (
        "scenehd",
        "refused-in-list",
        "EXPLAINED scenehd-refused: a list of torrents read, though a name holds the refusal's words; Prowlarr fails it as a refused passkey",
    ),
];

/// Searches Prowlarr failed on one torrent it could not read, where dredgr leaves that torrent out
/// and answers the others (EXPLAINED `rows-left-out`): (tracker, group, case, the
/// releases dredgr keeps, whether the rest of the group is left uncompared). dredgr must answer
/// 200 with exactly that many items and name the indexer in `indexersLeavingRowsOut`. The rest
/// of a clocked group follows the back-off Prowlarr took after its failure, which dredgr does
/// not take (a page none of whose torrents can be read still backs off as any failure: the
/// other clocked groups).
const LEFT_OUT_WHERE_PROWLARR_FAILS: &[(&str, &str, &str, usize, bool)] = &[
    ("gazellegames", "time-text", "time-text", 1, false),
    ("gazellegames", "time-number", "time-number", 1, false),
    ("gazellegames", "time-zero", "time-zero", 1, false),
    ("gazellegames", "size-text", "size-text", 1, false),
    ("gazellegames", "size-null", "size-null", 1, false),
    ("gazellegames", "size-float", "size-float", 1, false),
    ("gazellegames", "size-big", "size-big", 1, false),
    ("gazellegames", "leech-big", "leech-big", 1, false),
    ("gazellegames", "scene-bool", "scene-bool", 1, false),
    ("gazellegames", "type-null", "type-null", 1, false),
    ("gazellegames", "missing", "missing", 1, false),
    ("gazellegames", "group-key-text", "group-key-text", 2, false),
    ("gazellegames", "group-null", "group-null", 2, false),
    ("gazellegames", "group-list", "group-list", 2, false),
    ("myanonamouse", "data-null-row", "keyword", 1, true),
    ("myanonamouse", "c-row-bad", "limited", 2, true),
    ("myanonamouse", "id-float", "id-float", 2, false),
    ("myanonamouse", "id-text", "id-text", 2, false),
    ("myanonamouse", "id-big", "id-big", 2, false),
    ("myanonamouse", "id-null", "id-null", 2, false),
    ("myanonamouse", "title-object", "title-object", 2, false),
    ("myanonamouse", "vip-string", "vip-string", 2, false),
    ("myanonamouse", "vip-null", "vip-null", 2, false),
    ("myanonamouse", "vip-text", "vip-text", 2, false),
    ("myanonamouse", "free-string-zero", "free-string-zero", 2, false),
    ("myanonamouse", "cat-list", "cat-list", 2, false),
    ("myanonamouse", "added-missing", "added-missing", 2, false),
    ("myanonamouse", "added-iso", "added-iso", 2, false),
    ("myanonamouse", "added-zone", "added-zone", 2, false),
    ("myanonamouse", "added-short", "added-short", 2, false),
    ("myanonamouse", "added-date", "added-date", 2, false),
    ("myanonamouse", "added-number", "added-number", 2, false),
    ("myanonamouse", "added-spaces", "added-spaces", 2, false),
    ("myanonamouse", "completed-null", "completed-null", 2, false),
    ("myanonamouse", "completed-text", "completed-text", 2, false),
    ("myanonamouse", "seeders-big", "seeders-big", 2, false),
    ("myanonamouse", "seeders-empty", "seeders-empty", 2, false),
    ("myanonamouse", "size-null", "size-null", 2, false),
    ("myanonamouse", "title-bool", "title-bool", 2, false),
    ("myanonamouse", "lang-number", "lang-number", 2, false),
    ("myanonamouse", "vip-string-true", "vip-string-true", 2, false),
    ("myanonamouse", "vip-two", "vip-two", 2, false),
    ("myanonamouse", "free-float", "free-float", 2, false),
    ("myanonamouse", "cat-null", "cat-null", 2, false),
    ("myanonamouse", "cat-float", "cat-float", 2, false),
    ("myanonamouse", "cat-padded", "cat-padded", 2, false),
    ("myanonamouse", "size-number", "size-number", 2, false),
    ("myanonamouse", "description-number", "description-number", 2, false),
    ("nzbindex", "row-null", "keyword", 1, true),
    ("nzbindex", "row-number", "keyword", 1, true),
    ("nzbindex", "id-number-big", "id-number-big", 2, false),
    ("nzbindex", "id-object", "id-object", 2, false),
    ("nzbindex", "name-null", "name-null", 2, false),
    ("nzbindex", "name-missing", "name-missing", 2, false),
    ("nzbindex", "name-array", "name-array", 2, false),
    ("nzbindex", "posted-null", "posted-null", 2, false),
    ("nzbindex", "posted-ms", "posted-ms", 2, false),
    ("nzbindex", "posted-far", "posted-far", 2, false),
    ("nzbindex", "posted-before-one", "posted-before-one", 2, false),
    ("nzbindex", "posted-iso", "posted-iso", 2, false),
    ("nzbindex", "size-null", "size-null", 2, false),
    ("nzbindex", "size-huge", "size-huge", 2, false),
    ("nzbindex", "files-null", "files-null", 2, false),
    ("nzbindex", "files-big", "files-big", 2, false),
    ("nzbindex", "key-case", "key-case", 2, false),
    ("nzbindex", "not-object", "not-object", 2, false),
    ("nzbindex", "c-bad-row", "limited", 2, true),
    ("shazbat", "title-in-element", "title-in-element", 1, false),
    ("shazbat", "title-blank", "title-blank", 1, false),
    ("shazbat", "td-extra", "td-extra", 1, false),
    ("torrentscsv", "torrent-number", "keyword", 1, true),
    ("torrentscsv", "seeders-float", "seeders-float", 2, false),
    ("torrentscsv", "seeders-big", "seeders-big", 2, false),
    ("torrentscsv", "seeders-text-fraction", "seeders-text-fraction", 2, false),
    ("torrentscsv", "seeders-text-empty", "seeders-text-empty", 2, false),
    ("torrentscsv", "seeders-text-space", "seeders-text-space", 2, false),
    ("torrentscsv", "seeders-text-exp", "seeders-text-exp", 2, false),
    ("torrentscsv", "completed-bool", "completed-bool", 2, false),
    ("torrentscsv", "size-null", "size-null", 2, false),
    ("torrentscsv", "size-float", "size-float", 2, false),
    ("torrentscsv", "size-huge", "size-huge", 2, false),
    ("torrentscsv", "created-null", "created-null", 2, false),
    ("torrentscsv", "created-float", "created-float", 2, false),
    ("torrentscsv", "created-ms", "created-ms", 2, false),
    ("torrentscsv", "created-far", "created-far", 2, false),
    ("torrentscsv", "created-before-one", "created-before-one", 2, false),
    ("torrentscsv", "name-number", "name-number", 2, false),
    ("torrentscsv", "hash-number", "hash-number", 2, false),
    ("torrentscsv", "not-object", "not-object", 2, false),
    ("torrentscsv", "c-bad-row", "limited", 2, true),
    ("torrentpotato", "result-null", "keyword", 1, true),
    ("torrentpotato", "result-number", "keyword", 1, true),
    ("torrentpotato", "seeders-float", "seeders-float", 2, false),
    ("torrentpotato", "seeders-big", "seeders-big", 2, false),
    ("torrentpotato", "seeders-text-fraction", "seeders-text-fraction", 2, false),
    ("torrentpotato", "leechers-text", "leechers-text", 2, false),
    ("torrentpotato", "date-number", "date-number", 2, false),
    ("torrentpotato", "date-text", "date-text", 2, false),
    ("torrentpotato", "link-missing", "link-missing", 2, false),
    ("torrentpotato", "link-null", "link-null", 2, false),
    ("torrentpotato", "link-relative", "link-relative", 2, false),
    ("torrentpotato", "link-number", "link-number", 2, false),
    ("torrentpotato", "freeleech-text", "freeleech-text", 2, false),
    ("torrentpotato", "id-object", "id-object", 2, false),
    ("torrentpotato", "type-list", "type-list", 2, false),
    ("torrentpotato", "not-object", "not-object", 2, false),
    ("torrentpotato", "c-bad-row", "limited", 2, true),
    ("knaben", "hit-null", "keyword", 1, true),
    ("knaben", "seeders-null", "seeders-null", 2, false),
    ("knaben", "seeders-float", "seeders-float", 2, false),
    ("knaben", "seeders-big", "seeders-big", 2, false),
    ("knaben", "peers-null", "peers-null", 2, false),
    ("knaben", "bytes-null", "bytes-null", 2, false),
    ("knaben", "bytes-float", "bytes-float", 2, false),
    ("knaben", "title-number", "title-number", 2, false),
    ("knaben", "hash-number", "hash-number", 2, false),
    ("knaben", "link-number", "link-number", 2, false),
    ("knaben", "cats-null", "cats-null", 2, false),
    ("knaben", "cats-number", "cats-number", 2, false),
    ("knaben", "cats-null-item", "cats-null-item", 2, false),
    ("knaben", "date-null", "date-null", 2, false),
    ("knaben", "date-missing", "date-missing", 2, false),
    ("knaben", "date-empty", "date-empty", 2, false),
    ("knaben", "date-text", "date-text", 2, false),
    ("knaben", "date-number", "date-number", 2, false),
    ("knaben", "date-bad-day", "date-bad-day", 2, false),
    ("knaben", "c-bad-row", "limited", 2, true),
    ("toloka", "seeders-no-b", "seeders-no-b", 1, false),
    ("toloka", "leechers-no-b", "leechers-no-b", 1, false),
    ("toloka", "grabs-big", "grabs-big", 1, false),
    ("toloka", "date-ukrainian", "date-ukrainian", 1, false),
    ("toloka", "date-month-name", "date-month-name", 1, false),
    ("toloka", "date-text", "date-text", 1, false),
    ("toloka", "date-empty", "date-empty", 1, false),
    ("toloka", "twelve-cells", "twelve-cells", 1, false),
    ("toloka", "c-bad-row", "limited", 1, true),
    ("rutracker", "no-title-link", "no-title-link", 1, false),
    ("rutracker", "size-no-attr", "size-no-attr", 1, false),
    ("rutracker", "seeders-no-b", "seeders-no-b", 1, false),
    ("rutracker", "grabs-big", "grabs-big", 1, false),
    ("rutracker", "date-text", "date-text", 1, false),
    ("rutracker", "date-empty", "date-empty", 1, false),
    ("rutracker", "date-ms", "date-ms", 1, false),
    ("rutracker", "date-no-attr", "date-no-attr", 1, false),
    ("rutracker", "nine-cells", "nine-cells", 1, false),
    ("rutracker", "c-bad-row", "limited", 1, true),
    ("anidub", "page-404", "keyword", 1, true),
    ("anidub", "page-403", "keyword", 1, true),
    ("anidub", "no-title", "no-title", 1, false),
    ("anidub", "no-size", "no-size", 2, false),
    ("anidub", "no-seeders", "no-seeders", 2, false),
    ("anidub", "no-leechers", "no-leechers", 2, false),
    ("anidub", "no-grabs", "no-grabs", 2, false),
    ("anidub", "list-not-down", "list-not-down", 1, false),
    ("anidub", "no-date-li", "no-date-li", 1, false),
    ("anidub", "href-empty", "href-empty", 1, false),
    ("anidub", "c-bad-page", "limited", 1, true),
    ("subsplease", "c-bad-row", "limited", 5, true),
    ("subsplease", "value-null", "keyword", 3, true),
    ("subsplease", "value-array", "keyword", 3, true),
    ("subsplease", "value-text", "keyword", 3, true),
    ("subsplease", "show-object", "show-object", 5, false),
    ("subsplease", "episode-null", "episode-null", 5, false),
    ("subsplease", "episode-missing", "episode-missing", 5, false),
    ("subsplease", "downloads-null", "downloads-null", 5, false),
    ("subsplease", "downloads-missing", "downloads-missing", 5, false),
    ("subsplease", "downloads-object", "downloads-object", 5, false),
    ("subsplease", "download-null", "download-null", 5, false),
    ("subsplease", "date-text", "date-text", 5, false),
    ("subsplease", "date-number", "date-number", 5, false),
    ("subsplease", "date-rfc-wrong-day", "date-rfc-wrong-day", 5, false),
    ("subsplease", "date-bad-day", "date-bad-day", 5, false),
    ("subsplease", "time-object", "time-object", 5, false),
    ("subsplease", "xdcc-object", "xdcc-object", 5, false),
    ("subsplease", "xdcc-array", "xdcc-array", 5, false),
    ("anidex", "cat-none", "cat-none", 2, false),
    ("anidex", "cat-no-query", "cat-no-query", 2, false),
    ("anidex", "added-none", "added-none", 2, false),
    ("anidex", "added-empty", "added-empty", 2, false),
    ("anidex", "added-no-utc", "added-no-utc", 2, false),
    ("anidex", "added-lower-utc", "added-lower-utc", 2, false),
    ("anidex", "added-two-spaces", "added-two-spaces", 2, false),
    ("anidex", "added-iso", "added-iso", 2, false),
    ("anidex", "added-one-digit", "added-one-digit", 2, false),
    ("anidex", "added-bad-day", "added-bad-day", 2, false),
    ("anidex", "added-gmt", "added-gmt", 2, false),
    ("anidex", "added-fraction", "added-fraction", 2, false),
    ("anidex", "seeders-big", "seeders-big", 2, false),
    ("anidex", "grabs-big", "grabs-big", 2, false),
    ("anidex", "cells-ten", "cells-ten", 2, false),
    ("anidex", "cells-seven", "cells-seven", 2, false),
    ("anidex", "cells-th", "cells-th", 2, false),
    ("anidex", "cells-colspan", "cells-colspan", 2, false),
    ("anidex", "header-in-tbody", "header-in-tbody", 3, false),
    ("anidex", "c-bad-row", "limited", 2, true),
    ("bakabt", "added-none", "added-none", 2, false),
    ("bakabt", "added-empty", "added-empty", 2, false),
    ("bakabt", "added-spaces", "added-spaces", 2, false),
    ("bakabt", "added-two-spaces", "added-two-spaces", 2, false),
    ("bakabt", "added-year4", "added-year4", 2, false),
    ("bakabt", "added-long-month", "added-long-month", 2, false),
    ("bakabt", "added-iso", "added-iso", 2, false),
    ("bakabt", "added-today-space", "added-today-space", 2, false),
    ("bakabt", "added-ago", "added-ago", 2, false),
    ("bakabt", "added-bad-day", "added-bad-day", 2, false),
    ("bakabt", "size-none", "size-none", 2, false),
    ("bakabt", "grabs-comma", "grabs-comma", 2, false),
    ("bakabt", "grabs-k-decimal", "grabs-k-decimal", 2, false),
    ("bakabt", "grabs-empty", "grabs-empty", 2, false),
    ("bakabt", "grabs-text", "grabs-text", 2, false),
    ("bakabt", "grabs-big", "grabs-big", 2, false),
    ("bakabt", "grabs-spaces", "grabs-spaces", 2, false),
    ("bakabt", "grabs-upper-k", "grabs-upper-k", 2, false),
    ("bakabt", "seeders-comma", "seeders-comma", 2, false),
    ("bakabt", "seeders-empty", "seeders-empty", 2, false),
    ("bakabt", "leechers-text", "leechers-text", 2, false),
    ("bakabt", "peers-element-first", "peers-element-first", 2, false),
    ("bakabt", "peers-one-link", "peers-one-link", 2, false),
    ("bakabt", "peers-no-link", "peers-no-link", 2, false),
    ("bakabt", "c-bad-row", "limited", 2, true),
    ("animebytes", "description-number", "description-number", 8, false),
    ("animebytes", "down-null", "down-null", 19, false),
    ("animebytes", "down-text-empty", "down-text-empty", 19, false),
    ("animebytes", "down-text-space", "down-text-space", 19, false),
    ("animebytes", "down-text-nan-lower", "down-text-nan-lower", 19, false),
    ("animebytes", "edition-season-big", "edition-season-big", 19, false),
    ("animebytes", "filecount-null", "filecount-null", 19, false),
    ("animebytes", "files-name-null", "files-name-null", 19, false),
    ("animebytes", "files-null", "files-null", 19, false),
    ("animebytes", "id-null", "id-null", 19, false),
    ("animebytes", "link-null", "link-null", 19, false),
    ("animebytes", "link-number", "link-number", 19, false),
    ("animebytes", "link-relative", "link-relative", 19, false),
    ("animebytes", "property-null", "property-null", 19, false),
    ("animebytes", "snatched-null", "snatched-null", 19, false),
    ("animebytes", "synonyms-list", "synonyms-list", 8, false),
    ("animebytes", "synonyms-number", "synonyms-number", 8, false),
    ("animebytes", "torrents-null", "torrents-null", 8, false),
    ("animebytes", "upload-iso", "upload-iso", 19, false),
    ("animebytes", "upload-null", "upload-null", 19, false),
    ("animebytes", "upload-short", "upload-short", 19, false),
    ("animebytes", "upload-space", "upload-space", 19, false),
    ("animebytes", "upload-zone", "upload-zone", 19, false),
    ("animebytes", "year-empty", "year-empty", 8, false),
    ("animebytes", "year-float", "year-float", 8, false),
    ("animebytes", "year-text", "year-text", 8, false),
    ("animez", "category-list", "category-list", 1, false),
    ("animez", "format-number", "format-number", 1, false),
    ("animez", "release-number", "release-number", 1, false),
    ("avistaz", "date-garbage", "date-garbage", 1, false),
    ("avistaz", "date-null", "date-null", 1, false),
    ("avistaz", "row-type", "keyword", 1, false),
    ("avistaz", "type-null", "type-null", 1, false),
    ("beyondhd", "audios-number", "audios-number", 2, false),
    ("beyondhd", "category-number", "category-number", 2, false),
    ("beyondhd", "created-missing", "created-missing", 2, false),
    ("beyondhd", "created-null", "created-null", 2, false),
    ("beyondhd", "created-number", "created-number", 2, false),
    ("beyondhd", "created-text", "created-text", 2, false),
    ("beyondhd", "download-number", "download-number", 2, false),
    ("beyondhd", "exclusive-null", "exclusive-null", 2, false),
    ("beyondhd", "freeleech-null", "freeleech-null", 2, false),
    ("beyondhd", "freeleech-text", "freeleech-text", 2, false),
    ("beyondhd", "hash-number", "hash-number", 2, false),
    ("beyondhd", "imdb-number", "imdb-number", 2, false),
    ("beyondhd", "leechers-big", "leechers-big", 2, false),
    ("beyondhd", "limited-text", "limited-text", 2, false),
    ("beyondhd", "name-number", "name-number", 2, false),
    ("beyondhd", "seeders-float", "seeders-float", 2, false),
    ("beyondhd", "seeders-null", "seeders-null", 2, false),
    ("beyondhd", "size-float", "size-float", 2, false),
    ("beyondhd", "size-null", "size-null", 2, false),
    ("beyondhd", "size-text", "size-text", 2, false),
    ("beyondhd", "subtitles-list", "subtitles-list", 2, false),
    ("beyondhd", "times-null", "times-null", 2, false),
    ("beyondhd", "tmdb-number", "tmdb-number", 2, false),
    ("beyondhd", "type-number", "type-number", 2, false),
    ("btn", "category-null", "category-null", 2, false),
    ("btn", "container-null", "container-null", 2, false),
    ("btn", "download-null", "download-null", 2, false),
    ("btn", "download-relative", "download-relative", 2, false),
    ("btn", "id-text", "id-text", 2, false),
    ("btn", "key-text", "key-text", 1, false),
    ("btn", "missing", "missing", 2, false),
    ("btn", "origin-null", "origin-null", 2, false),
    ("btn", "release-null", "release-null", 2, false),
    ("btn", "size-float", "size-float", 2, false),
    ("btn", "size-text", "size-text", 2, false),
    ("btn", "snatched-text", "snatched-text", 2, false),
    ("btn", "time-text", "time-text", 2, false),
    ("btn", "tvdb-text", "tvdb-text", 2, false),
    ("dicmusic", "flag-text", "flag-text", 5, false),
    ("dicmusic", "id-big", "id-big", 5, false),
    ("dicmusic", "leech-big", "leech-big", 5, false),
    ("dicmusic", "missing", "missing", 5, false),
    ("dicmusic", "seed-float", "seed-float", 5, false),
    ("dicmusic", "seed-null", "seed-null", 5, false),
    ("dicmusic", "size-float", "size-float", 5, false),
    ("dicmusic", "size-null", "size-null", 5, false),
    ("dicmusic", "time-number", "time-number", 5, false),
    ("dicmusic", "time-text", "time-text", 5, false),
    ("dicmusic", "time-zero", "time-zero", 5, false),
    ("exoticaz", "cat-null", "cat-null", 1, false),
    ("exoticaz", "cat-number-key", "cat-number-key", 1, false),
    ("exoticaz", "cat-list", "cat-list", 1, false),
    ("filelist", "category-number", "category-number", 2, false),
    ("filelist", "doubleup-text", "doubleup-text", 2, false),
    ("filelist", "files-neg", "files-neg", 2, false),
    ("filelist", "files-null", "files-null", 2, false),
    ("filelist", "freeleech-2", "freeleech-2", 2, false),
    ("filelist", "freeleech-null", "freeleech-null", 2, false),
    ("filelist", "freeleech-text", "freeleech-text", 2, false),
    ("filelist", "id-float", "id-float", 2, false),
    ("filelist", "id-neg", "id-neg", 2, false),
    ("filelist", "id-null", "id-null", 2, false),
    ("filelist", "imdb-number", "imdb-number", 2, false),
    ("filelist", "internal-null", "internal-null", 2, false),
    ("filelist", "leechers-big", "leechers-big", 2, false),
    ("filelist", "name-number", "name-number", 2, false),
    ("filelist", "seeders-null", "seeders-null", 2, false),
    ("filelist", "size-float", "size-float", 2, false),
    ("filelist", "size-null", "size-null", 2, false),
    ("filelist", "small-missing", "small-missing", 2, false),
    ("filelist", "small-null", "small-null", 2, false),
    ("filelist", "small-number", "small-number", 2, false),
    ("filelist", "times-neg", "times-neg", 2, false),
    ("filelist", "times-null", "times-null", 2, false),
    ("filelist", "upload-missing", "upload-missing", 2, false),
    ("filelist", "upload-null", "upload-null", 2, false),
    ("filelist", "upload-number", "upload-number", 2, false),
    ("filelist", "upload-offset", "upload-offset", 2, false),
    ("filelist", "upload-text", "upload-text", 2, false),
    ("filelist", "upload-z", "upload-z", 2, false),
    ("greatposterwall", "edition-text", "edition-text", 3, false),
    ("greatposterwall", "file-missing", "file-missing", 3, false),
    ("greatposterwall", "file-null", "file-null", 3, false),
    ("greatposterwall", "flag-text", "flag-text", 3, false),
    ("greatposterwall", "id-big", "id-big", 3, false),
    ("greatposterwall", "leech-big", "leech-big", 3, false),
    ("greatposterwall", "seed-float", "seed-float", 3, false),
    ("greatposterwall", "time-missing", "time-missing", 3, false),
    ("greatposterwall", "time-null", "time-null", 3, false),
    ("greatposterwall", "time-number", "time-number", 3, false),
    ("greatposterwall", "time-text", "time-text", 3, false),
    ("greatposterwall", "time-zero", "time-zero", 3, false),
    ("hdbits", "added-null", "added-null", 2, false),
    ("hdbits", "added-number", "added-number", 2, false),
    ("hdbits", "added-text", "added-text", 2, false),
    ("hdbits", "category-null", "category-null", 2, false),
    ("hdbits", "comments-neg", "comments-neg", 2, false),
    ("hdbits", "id-missing", "id-missing", 2, false),
    ("hdbits", "id-null", "id-null", 2, false),
    ("hdbits", "imdb-genres-text", "imdb-genres-text", 2, false),
    ("hdbits", "imdb-id-null", "imdb-id-null", 2, false),
    ("hdbits", "imdb-id-text", "imdb-id-text", 2, false),
    ("hdbits", "imdb-text", "imdb-text", 2, false),
    ("hdbits", "leechers-big", "leechers-big", 2, false),
    ("hdbits", "seeders-bad", "seeders-bad", 2, false),
    ("hdbits", "seeders-null", "seeders-null", 2, false),
    ("hdbits", "size-null", "size-null", 2, false),
    ("hdbits", "size-text", "size-text", 2, false),
    ("hdbits", "times-neg", "times-neg", 2, false),
    ("hdbits", "tvdb-id-text", "tvdb-id-text", 2, false),
    ("hdbits", "utadded-text", "utadded-text", 2, false),
    ("iptorrents", "ago-date", "ago-date", 2, false),
    ("iptorrents", "c-cat-text", "limited", 1, true),
    ("iptorrents", "cat-path", "cat-path", 2, false),
    ("iptorrents", "cat-text", "cat-text", 2, false),
    ("iptorrents", "download-none", "download-none", 2, false),
    ("iptorrents", "download-relative", "download-relative", 2, false),
    ("iptorrents", "files-big", "files-big", 2, false),
    ("iptorrents", "seeders-big", "seeders-big", 2, false),
    ("iptorrents", "sub-none", "sub-none", 2, false),
    ("mteamtp", "cat-number", "cat-number", 2, false),
    ("mteamtp", "date-number", "date-number", 2, false),
    ("mteamtp", "descr-number", "descr-number", 2, false),
    ("mteamtp", "discount-missing", "discount-missing", 2, false),
    ("mteamtp", "discount-null", "discount-null", 2, false),
    ("mteamtp", "files-big", "files-big", 2, false),
    ("mteamtp", "files-missing", "files-missing", 2, false),
    ("mteamtp", "files-null", "files-null", 2, false),
    ("mteamtp", "files-number", "files-number", 2, false),
    ("mteamtp", "id-big", "id-big", 2, false),
    ("mteamtp", "id-float", "id-float", 2, false),
    ("mteamtp", "id-missing", "id-missing", 2, false),
    ("mteamtp", "id-null", "id-null", 2, false),
    ("mteamtp", "id-number", "id-number", 2, false),
    ("mteamtp", "id-text", "id-text", 2, false),
    ("mteamtp", "leechers-missing", "leechers-missing", 2, false),
    ("mteamtp", "leechers-null", "leechers-null", 2, false),
    ("mteamtp", "name-missing", "name-missing", 2, false),
    ("mteamtp", "name-null", "name-null", 2, false),
    ("mteamtp", "name-number", "name-number", 2, false),
    ("mteamtp", "seeders-big", "seeders-big", 2, false),
    ("mteamtp", "seeders-null", "seeders-null", 2, false),
    ("mteamtp", "seeders-number", "seeders-number", 2, false),
    ("mteamtp", "size-big", "size-big", 2, false),
    ("mteamtp", "size-float", "size-float", 2, false),
    ("mteamtp", "size-null", "size-null", 2, false),
    ("mteamtp", "size-number", "size-number", 2, false),
    ("mteamtp", "status-missing", "status-missing", 2, false),
    ("mteamtp", "status-null", "status-null", 2, false),
    ("mteamtp", "times-null", "times-null", 2, false),
    ("mteamtp", "times-number", "times-number", 2, false),
    ("nebulance", "cat-missing", "cat-missing", 2, false),
    ("nebulance", "cat-null", "cat-null", 2, false),
    ("nebulance", "cat-number", "cat-number", 2, false),
    ("nebulance", "download-relative", "download-relative", 2, false),
    ("nebulance", "files-null", "files-null", 2, false),
    ("nebulance", "files-numbers", "files-numbers", 2, false),
    ("nebulance", "files-object", "files-object", 2, false),
    ("nebulance", "group-number", "group-number", 2, false),
    ("nebulance", "id-big", "id-big", 2, false),
    ("nebulance", "id-null", "id-null", 2, false),
    ("nebulance", "imdb-number", "imdb-number", 2, false),
    ("nebulance", "imdb-wide", "imdb-wide", 2, false),
    ("nebulance", "leech-big", "leech-big", 2, false),
    ("nebulance", "rls-missing", "rls-missing", 2, false),
    ("nebulance", "rls-null", "rls-null", 2, false),
    ("nebulance", "rls-number", "rls-number", 2, false),
    ("nebulance", "seed-float", "seed-float", 2, false),
    ("nebulance", "seed-null", "seed-null", 2, false),
    ("nebulance", "size-float", "size-float", 2, false),
    ("nebulance", "size-null", "size-null", 2, false),
    ("nebulance", "snatch-null", "snatch-null", 2, false),
    ("nebulance", "tags-numbers", "tags-numbers", 2, false),
    ("nebulance", "tags-text", "tags-text", 2, false),
    ("nebulance", "tvmaze-big", "tvmaze-big", 2, false),
    ("nebulance", "tvmaze-float", "tvmaze-float", 2, false),
    ("nebulance", "utc-missing", "utc-missing", 2, false),
    ("nebulance", "utc-null", "utc-null", 2, false),
    ("nebulance", "utc-number", "utc-number", 2, false),
    ("nebulance", "utc-text", "utc-text", 2, false),
    ("ptp", "category-number", "category-number", 2, false),
    ("ptp", "group-null", "group-null", 2, false),
    ("ptp", "id-null", "id-null", 3, false),
    ("ptp", "imdb-number", "imdb-number", 2, false),
    ("ptp", "imdb-tt", "imdb-tt", 2, false),
    ("ptp", "scene-null", "scene-null", 3, false),
    ("ptp", "seeders-null", "seeders-null", 3, false),
    ("ptp", "size-number", "size-number", 3, false),
    ("ptp", "size-text", "size-text", 3, false),
    ("ptp", "tags-text", "tags-text", 2, false),
    ("ptp", "snatched-empty", "snatched-empty", 3, false),
    ("ptp", "torrents-null", "torrents-null", 2, false),
    ("ptp", "upload-garbage", "upload-garbage", 3, false),
    ("ptp", "upload-null", "upload-null", 3, false),
    ("orpheus", "artists-text", "artists-text", 3, false),
    ("orpheus", "flag-text", "flag-text", 3, false),
    ("orpheus", "id-big", "id-big", 3, false),
    ("orpheus", "leech-big", "leech-big", 3, false),
    ("orpheus", "leech-null", "leech-null", 3, false),
    ("orpheus", "missing", "missing", 3, false),
    ("orpheus", "nm-gid-null", "nm-gid-null", 4, false),
    ("orpheus", "nm-leech-null", "nm-leech-null", 4, false),
    ("orpheus", "nm-seed-null", "nm-seed-null", 4, false),
    ("orpheus", "nm-size-null", "nm-size-null", 4, false),
    ("orpheus", "nm-time-empty", "nm-time-empty", 4, false),
    ("orpheus", "nm-time-fraction", "nm-time-fraction", 4, false),
    ("orpheus", "nm-time-ms", "nm-time-ms", 4, false),
    ("orpheus", "nm-time-null", "nm-time-null", 4, false),
    ("orpheus", "nm-time-over", "nm-time-over", 4, false),
    ("orpheus", "seed-float", "seed-float", 3, false),
    ("orpheus", "seed-null", "seed-null", 3, false),
    ("orpheus", "size-float", "size-float", 3, false),
    ("orpheus", "size-null", "size-null", 3, false),
    ("orpheus", "time-number", "time-number", 3, false),
    ("orpheus", "time-text", "time-text", 3, false),
    ("orpheus", "time-zero", "time-zero", 3, false),
    ("ptp", "upload-zone", "upload-zone", 3, false),
    ("ptp", "year-empty", "year-empty", 2, false),
    ("ptp", "year-null", "year-null", 2, false),
    ("ptp", "year-number", "year-number", 2, false),
    ("redacted", "artists-text", "artists-text", 3, false),
    ("redacted", "flag-text", "flag-text", 3, false),
    ("redacted", "id-big", "id-big", 3, false),
    ("redacted", "leech-big", "leech-big", 3, false),
    ("redacted", "leech-null", "leech-null", 3, false),
    ("redacted", "missing", "missing", 3, false),
    ("redacted", "nm-gid-null", "nm-gid-null", 4, false),
    ("redacted", "nm-leech-null", "nm-leech-null", 4, false),
    ("redacted", "nm-seed-null", "nm-seed-null", 4, false),
    ("redacted", "nm-size-null", "nm-size-null", 4, false),
    ("redacted", "nm-time-date", "nm-time-date", 4, false),
    ("redacted", "nm-time-ms", "nm-time-ms", 4, false),
    ("redacted", "nm-time-null", "nm-time-null", 4, false),
    ("redacted", "seed-float", "seed-float", 3, false),
    ("redacted", "seed-null", "seed-null", 3, false),
    ("redacted", "size-float", "size-float", 3, false),
    ("redacted", "size-null", "size-null", 3, false),
    ("redacted", "time-number", "time-number", 3, false),
    ("redacted", "time-text", "time-text", 3, false),
    ("redacted", "time-zero", "time-zero", 3, false),
    ("secretcinema", "flag-text", "flag-text", 7, false),
    ("secretcinema", "id-big", "id-big", 7, false),
    ("secretcinema", "leech-big", "leech-big", 7, false),
    ("secretcinema", "missing", "missing", 7, false),
    ("secretcinema", "seed-float", "seed-float", 7, false),
    ("secretcinema", "seed-null", "seed-null", 7, false),
    ("secretcinema", "size-float", "size-float", 7, false),
    ("secretcinema", "size-null", "size-null", 7, false),
    ("secretcinema", "time-empty", "time-empty", 7, false),
    ("secretcinema", "time-missing", "time-missing", 7, false),
    ("secretcinema", "time-null", "time-null", 7, false),
    ("secretcinema", "time-number", "time-number", 7, false),
    ("secretcinema", "time-text", "time-text", 7, false),
    ("secretcinema", "time-zero", "time-zero", 7, false),
    ("torrentday", "c-row-bad", "limited", 2, true),
    ("torrentday", "cat-missing", "cat-missing", 2, false),
    ("torrentday", "completed-null", "completed-null", 2, false),
    ("torrentday", "ctime-date", "ctime-date", 2, false),
    ("torrentday", "ctime-missing", "ctime-missing", 2, false),
    ("torrentday", "ctime-ms", "ctime-ms", 2, false),
    ("torrentday", "factor-empty", "factor-empty", 2, false),
    ("torrentday", "factor-text", "factor-text", 2, false),
    ("torrentday", "files-big", "files-big", 2, false),
    ("torrentday", "files-missing", "files-missing", 2, false),
    ("torrentday", "leechers-missing", "leechers-missing", 2, false),
    ("torrentday", "name-object", "name-object", 2, false),
    ("torrentday", "seeders-big", "seeders-big", 2, false),
    ("torrentday", "seeders-empty", "seeders-empty", 2, false),
    ("torrentday", "size-missing", "size-missing", 2, false),
    ("torrentday", "size-null", "size-null", 2, false),
    ("torrentday", "size-text", "size-text", 2, false),
    ("torrentday", "t-missing", "t-missing", 2, false),
    ("torrentday", "t-text", "t-text", 2, false),
    ("brokenstones", "flag-text", "flag-text", 5, false),
    ("desigaane", "flag-text", "flag-text", 5, false),
    ("brokenstones", "id-big", "id-big", 5, false),
    ("desigaane", "id-big", "id-big", 5, false),
    ("brokenstones", "leech-big", "leech-big", 5, false),
    ("desigaane", "leech-big", "leech-big", 5, false),
    ("brokenstones", "missing", "missing", 5, false),
    ("desigaane", "missing", "missing", 5, false),
    ("brokenstones", "seed-float", "seed-float", 5, false),
    ("desigaane", "seed-float", "seed-float", 5, false),
    ("brokenstones", "seed-null", "seed-null", 5, false),
    ("desigaane", "seed-null", "seed-null", 5, false),
    ("brokenstones", "size-float", "size-float", 5, false),
    ("desigaane", "size-float", "size-float", 5, false),
    ("brokenstones", "size-null", "size-null", 5, false),
    ("desigaane", "size-null", "size-null", 5, false),
    ("brokenstones", "time-number", "time-number", 5, false),
    ("desigaane", "time-number", "time-number", 5, false),
    ("brokenstones", "time-text", "time-text", 5, false),
    ("desigaane", "time-text", "time-text", 5, false),
    ("brokenstones", "time-zero", "time-zero", 5, false),
    ("desigaane", "time-zero", "time-zero", 5, false),
    ("libble", "download-none", "download-none", 4, false),
    ("libble", "leech-big", "leech-big", 4, false),
    ("hdtorrents", "cat-none", "cat-none", 7, false),
    ("hdtorrents", "cat-no-query", "cat-no-query", 7, false),
    ("hdtorrents", "download-none", "download-none", 7, false),
    ("hdtorrents", "date-one-digit", "date-one-digit", 7, false),
    ("hdtorrents", "date-no-seconds", "date-no-seconds", 7, false),
    ("hdtorrents", "date-long-month", "date-long-month", 7, false),
    ("hdtorrents", "date-sept", "date-sept", 7, false),
    ("hdtorrents", "date-text", "date-text", 7, false),
    ("hdtorrents", "date-attr-first", "date-attr-first", 7, false),
    ("hdtorrents", "date-quoted", "date-quoted", 7, false),
    ("hdtorrents", "date-feb-30", "date-feb-30", 7, false),
    ("hdtorrents", "date-none", "date-none", 7, false),
    ("hdtorrents", "row-short", "row-short", 8, false),
    ("hdtorrents", "row-note", "row-note", 8, false),
    ("hdtorrents", "two-tables", "two-tables", 8, false),
    ("hdtorrents", "nested-table", "nested-table", 8, false),
    ("speedcd", "title-other-link", "title-other-link", 7, false),
    ("speedcd", "title-absolute-link", "title-absolute-link", 7, false),
    ("speedcd", "title-no-div", "title-no-div", 7, false),
    ("speedcd", "date-none", "date-none", 7, false),
    ("speedcd", "date-weekday", "date-weekday", 7, false),
    ("speedcd", "date-space-pm", "date-space-pm", 7, false),
    ("speedcd", "date-24h", "date-24h", 7, false),
    ("speedcd", "date-short-month", "date-short-month", 7, false),
    ("speedcd", "date-text", "date-text", 7, false),
    ("speedcd", "date-class-second", "date-class-second", 7, false),
    ("speedcd", "seeders-big", "seeders-big", 7, false),
    ("speedcd", "header-in-body", "header-in-body", 8, false),
    ("speedcd", "row-short", "row-short", 8, false),
    ("speedcd", "row-empty", "row-empty", 8, false),
    ("speedcd", "row-note", "row-note", 8, false),
    ("speedcd", "nested-table", "nested-table", 8, false),
    ("xspeeds", "cat-none", "cat-none", 7, false),
    ("xspeeds", "cat-text-only", "cat-text-only", 7, false),
    ("xspeeds", "cat-no-query", "cat-no-query", 7, false),
    ("xspeeds", "date-feb-30", "date-feb-30", 7, false),
    ("xspeeds", "date-hour-25", "date-hour-25", 7, false),
    ("xspeeds", "seeders-big", "seeders-big", 7, false),
    ("xspeeds", "th-cells", "th-cells", 7, false),
    ("xspeeds", "row-short", "row-short", 8, false),
    ("xspeeds", "row-link-elsewhere", "row-link-elsewhere", 8, false),
    ("xspeeds", "nested-table", "nested-table", 8, false),
    ("bithdtv", "cat-none", "cat-none", 7, false),
    ("bithdtv", "cat-text-only", "cat-text-only", 7, false),
    ("bithdtv", "title-no-link", "title-no-link", 7, false),
    ("bithdtv", "title-download-first", "title-download-first", 7, false),
    ("bithdtv", "details-none", "details-none", 7, false),
    ("bithdtv", "download-none", "download-none", 7, false),
    ("bithdtv", "download-rooted", "download-rooted", 7, false),
    ("bithdtv", "download-absolute", "download-absolute", 7, false),
    ("bithdtv", "download-case", "download-case", 7, false),
    ("bithdtv", "files-big", "files-big", 7, false),
    ("bithdtv", "date-space", "date-space", 7, false),
    ("bithdtv", "date-none", "date-none", 7, false),
    ("bithdtv", "date-no-seconds", "date-no-seconds", 7, false),
    ("bithdtv", "date-feb-30", "date-feb-30", 7, false),
    ("bithdtv", "date-hour-24", "date-hour-24", 7, false),
    ("bithdtv", "date-dmy", "date-dmy", 7, false),
    ("bithdtv", "seeders-big", "seeders-big", 7, false),
    ("bithdtv", "row-short", "row-short", 8, false),
    ("bithdtv", "row-spacer", "row-spacer", 8, false),
    ("bithdtv", "c-date-bad", "limited", 2, true),
    ("pixelhd", "time-unit-unknown", "time-unit-unknown", 4, false),
    ("pixelhd", "seeders-big", "seeders-big", 4, false),
    ("pixelhd", "grabs-big", "grabs-big", 4, false),
    ("pixelhd", "row-short", "row-short", 5, false),
    ("pixelhd", "c-time-bad", "limited", 1, true),
    ("scenehd", "name-object", "name-object", 2, false),
    ("scenehd", "id-null", "id-null", 2, false),
    ("scenehd", "id-text", "id-text", 2, false),
    ("scenehd", "id-empty", "id-empty", 2, false),
    ("scenehd", "added-missing", "added-missing", 2, false),
    ("scenehd", "added-null", "added-null", 2, false),
    ("scenehd", "added-iso", "added-iso", 2, false),
    ("scenehd", "added-iso-z", "added-iso-z", 2, false),
    ("scenehd", "added-date", "added-date", 2, false),
    ("scenehd", "added-fraction", "added-fraction", 2, false),
    ("scenehd", "added-spaces", "added-spaces", 2, false),
    ("scenehd", "added-one-digit", "added-one-digit", 2, false),
    ("scenehd", "added-bad-day", "added-bad-day", 2, false),
    ("scenehd", "added-number", "added-number", 2, false),
    ("scenehd", "added-zero", "added-zero", 2, false),
    ("scenehd", "free-null", "free-null", 2, false),
    ("scenehd", "free-empty", "free-empty", 2, false),
    ("scenehd", "free-text", "free-text", 2, false),
    ("scenehd", "cat-list", "cat-list", 2, false),
    ("scenehd", "size-null", "size-null", 2, false),
    ("scenehd", "size-text", "size-text", 2, false),
    ("scenehd", "size-empty", "size-empty", 2, false),
    ("scenehd", "grabs-null", "grabs-null", 2, false),
    ("scenehd", "grabs-big", "grabs-big", 2, false),
    ("scenehd", "seeders-empty", "seeders-empty", 2, false),
    ("scenehd", "seeders-big", "seeders-big", 2, false),
    ("scenehd", "imdb-object", "imdb-object", 2, false),
    ("scenehd", "c-row-bad", "limited", 2, true),
    ("torrentbytes", "cat-no-href", "cat-no-href", 7, false),
    ("torrentbytes", "cat-short", "cat-short", 7, false),
    ("torrentbytes", "date-dmy", "date-dmy", 7, false),
    ("torrentbytes", "date-feb-30", "date-feb-30", 7, false),
    ("torrentbytes", "date-hour-24", "date-hour-24", 7, false),
    ("torrentbytes", "date-no-seconds", "date-no-seconds", 7, false),
    ("torrentbytes", "date-none", "date-none", 7, false),
    ("torrentbytes", "date-one-digit", "date-one-digit", 7, false),
    ("torrentbytes", "date-space", "date-space", 7, false),
    ("torrentbytes", "date-words", "date-words", 7, false),
    ("torrentbytes", "details-none", "details-none", 7, false),
    ("torrentbytes", "details-wrapped", "details-wrapped", 7, false),
    ("torrentbytes", "files-big", "files-big", 7, false),
    ("torrentbytes", "grabs-big", "grabs-big", 7, false),
    ("torrentbytes", "seeders-big", "seeders-big", 7, false),
    ("torrentbytes", "title-empty-link", "title-empty-link", 7, false),
    ("torrentbytes", "nested-table", "nested-table", 8, false),
    ("torrentbytes", "row-short", "row-short", 8, false),
    ("torrentbytes", "c-date-bad", "limited", 2, true),
    ("revolutiontt", "cat-none", "cat-none", 7, false),
    ("revolutiontt", "cat-text-only", "cat-text-only", 7, false),
    ("revolutiontt", "cat-no-href", "cat-no-href", 7, false),
    ("revolutiontt", "title-no-b", "title-no-b", 7, false),
    ("revolutiontt", "title-b-outside", "title-b-outside", 7, false),
    ("revolutiontt", "title-span", "title-span", 7, false),
    ("revolutiontt", "size-no-files", "size-no-files", 7, false),
    ("revolutiontt", "files-nested", "files-nested", 7, false),
    ("revolutiontt", "date-space", "date-space", 7, false),
    ("revolutiontt", "date-no-nobr", "date-no-nobr", 7, false),
    ("revolutiontt", "date-no-seconds", "date-no-seconds", 7, false),
    ("revolutiontt", "date-one-digit", "date-one-digit", 7, false),
    ("revolutiontt", "date-feb-30", "date-feb-30", 7, false),
    ("revolutiontt", "date-hour-24", "date-hour-24", 7, false),
    ("revolutiontt", "date-dmy", "date-dmy", 7, false),
    ("revolutiontt", "date-words", "date-words", 7, false),
    ("revolutiontt", "seeders-big", "seeders-big", 7, false),
    ("speedapp", "name-missing", "name-missing", 2, false),
    ("speedapp", "name-null", "name-null", 2, false),
    ("speedapp", "name-object", "name-object", 2, false),
    ("speedapp", "id-float", "id-float", 2, false),
    ("speedapp", "id-big", "id-big", 2, false),
    ("speedapp", "cat-missing", "cat-missing", 2, false),
    ("speedapp", "cat-null", "cat-null", 2, false),
    ("speedapp", "cat-number", "cat-number", 2, false),
    ("speedapp", "created-bad", "created-bad", 2, false),
    ("speedapp", "created-number", "created-number", 2, false),
    ("speedapp", "seeders-float", "seeders-float", 2, false),
    ("speedapp", "grabs-big", "grabs-big", 2, false),
    ("speedapp", "c-row-bad", "limited", 2, true),
    ("norbits", "date-space", "date-space", 7, false),
    ("norbits", "date-none", "date-none", 7, false),
    ("norbits", "date-no-seconds", "date-no-seconds", 7, false),
    ("norbits", "date-feb-30", "date-feb-30", 7, false),
    ("norbits", "date-hour-24", "date-hour-24", 7, false),
    ("norbits", "date-dmy", "date-dmy", 7, false),
    ("norbits", "date-words", "date-words", 7, false),
    ("norbits", "seeders-big", "seeders-big", 7, false),
    ("norbits", "grabs-big", "grabs-big", 7, false),
    ("norbits", "files-no-link", "files-no-link", 7, false),
    ("norbits", "files-big", "files-big", 7, false),
    ("norbits", "row-short", "row-short", 8, false),
    ("norbits", "nested-table", "nested-table", 8, false),
    ("norbits", "c-date-bad", "limited", 2, true),
    ("alpharatio", "flag-text", "flag-text", 5, false),
    ("alpharatio", "id-big", "id-big", 5, false),
    ("alpharatio", "leech-big", "leech-big", 5, false),
    ("alpharatio", "missing", "missing", 5, false),
    ("alpharatio", "seed-float", "seed-float", 5, false),
    ("alpharatio", "seed-null", "seed-null", 5, false),
    ("alpharatio", "size-float", "size-float", 5, false),
    ("alpharatio", "size-null", "size-null", 5, false),
    ("alpharatio", "time-number", "time-number", 5, false),
    ("alpharatio", "time-text", "time-text", 5, false),
    ("alpharatio", "time-zero", "time-zero", 5, false),
    ("immortalseed", "cat-none", "cat-none", 7, false),
    ("immortalseed", "cat-text-only", "cat-text-only", 7, false),
    ("immortalseed", "cat-no-arg", "cat-no-arg", 7, false),
    ("immortalseed", "cat-second-link", "cat-second-link", 7, false),
    ("immortalseed", "date-hour-13", "date-hour-13", 7, false),
    ("immortalseed", "date-feb-30", "date-feb-30", 7, false),
    ("immortalseed", "date-no-div", "date-no-div", 7, false),
    ("immortalseed", "date-last-not-div", "date-last-not-div", 7, false),
    ("immortalseed", "seeders-big", "seeders-big", 7, false),
    ("immortalseed", "grabs-big", "grabs-big", 7, false),
    ("immortalseed", "row-short", "row-short", 8, false),
    ("immortalseed", "nested-table", "nested-table", 8, false),
    ("immortalseed", "c-date-bad", "limited", 2, true),
    ("pretome", "details-none", "details-none", 7, false),
    ("pretome", "details-absolute", "details-absolute", 7, false),
    ("pretome", "date-unknown-unit", "date-unknown-unit", 7, false),
    ("pretome", "date-absolute", "date-absolute", 7, false),
    ("pretome", "date-span", "date-span", 7, false),
    ("pretome", "files-big", "files-big", 7, false),
    ("pretome", "seeders-big", "seeders-big", 7, false),
    ("pretome", "grabs-big", "grabs-big", 7, false),
    ("pretome", "row-short", "row-short", 8, false),
    ("pretome", "th-cells", "th-cells", 7, false),
    ("pretome", "c-date-bad", "limited", 2, true),
    ("torrentsyndikat", "cat-null", "cat-null", 2, false),
    ("torrentsyndikat", "cat-word", "cat-word", 2, false),
    ("torrentsyndikat", "added-null", "added-null", 2, false),
    ("torrentsyndikat", "added-date", "added-date", 2, false),
    ("torrentsyndikat", "added-ms", "added-ms", 2, false),
    ("torrentsyndikat", "added-huge", "added-huge", 2, false),
    ("torrentsyndikat", "size-null", "size-null", 2, false),
    ("torrentsyndikat", "files-null", "files-null", 2, false),
    ("torrentsyndikat", "files-big", "files-big", 2, false),
    ("torrentsyndikat", "seed-null", "seed-null", 2, false),
    ("torrentsyndikat", "seed-big", "seed-big", 2, false),
    ("torrentsyndikat", "leech-null", "leech-null", 2, false),
    ("torrentsyndikat", "snatch-null", "snatch-null", 2, false),
    ("torrentsyndikat", "imdb-text", "imdb-text", 2, false),
    ("torrentsyndikat", "imdb-big", "imdb-big", 2, false),
    ("torrentsyndikat", "imdb-blank", "imdb-blank", 2, false),
    ("torrentsyndikat", "year-word", "year-word", 2, false),
    ("torrentsyndikat", "pid-text", "pid-text", 2, false),
    ("torrentsyndikat", "genres-text", "genres-text", 2, false),
    ("torrentsyndikat", "genres-object", "genres-object", 2, false),
    ("torrentsyndikat", "rows-null-item", "keyword", 1, true),
    ("torrentsyndikat", "rows-number-item", "keyword", 1, true),
    ("uniotaku", "group-missing", "group-missing", 12, false),
    ("uniotaku", "seeders-text", "seeders-text", 12, false),
    ("uniotaku", "seeders-blank", "seeders-blank", 12, false),
    ("uniotaku", "seeders-null", "seeders-null", 12, false),
    ("uniotaku", "seeders-float", "seeders-float", 12, false),
    ("uniotaku", "seeders-big", "seeders-big", 12, false),
    ("uniotaku", "seeders-commas", "seeders-commas", 12, false),
    ("uniotaku", "seeders-html", "seeders-html", 12, false),
    ("uniotaku", "leechers-null", "leechers-null", 12, false),
    ("uniotaku", "leechers-text", "leechers-text", 12, false),
    ("uniotaku", "grabs-null", "grabs-null", 12, false),
    ("uniotaku", "grabs-text", "grabs-text", 12, false),
    ("uniotaku", "size-null", "size-null", 12, false),
    ("uniotaku", "cells-seven", "cells-seven", 12, false),
    ("uniotaku", "cells-six", "cells-six", 12, false),
    ("uniotaku", "cells-three", "cells-three", 12, false),
    ("uniotaku", "cells-two", "cells-two", 12, false),
    ("uniotaku", "row-null", "row-null", 13, false),
    ("uniotaku", "row-object", "row-object", 13, false),
    ("uniotaku", "row-text", "row-text", 13, false),
    ("uniotaku", "row-empty", "row-empty", 13, false),
];

/// Searches dredgr fails where Prowlarr answers no releases, on purpose: (tracker, group, case,
/// why). Prowlarr answers 200 without items, dredgr a failure; the rest of the group follows
/// dredgr's back-off, which Prowlarr does not take, and is left uncompared.
const FAILED_WHERE_PROWLARR_EMPTY: &[(&str, &str, &str, &str)] = &[
    ("libble", "e403", "keyword", "EXPLAINED libble-not-a-results-page: a 403 page, logged out after a fresh login"),
    (
        "libble",
        "redirect-login",
        "keyword",
        "EXPLAINED libble-not-a-results-page: sent to the login page after a fresh login",
    ),
    ("libble", "redirect-other", "keyword", "EXPLAINED libble-not-a-results-page: redirected to another page"),
    (
        "libble",
        "maintenance",
        "keyword",
        "EXPLAINED libble-not-a-results-page: a maintenance page, logged out after a fresh login",
    ),
    ("libble", "empty-body", "keyword", "EXPLAINED libble-not-a-results-page: an empty page after a fresh login"),
    ("libble", "json", "keyword", "EXPLAINED libble-not-a-results-page: JSON after a fresh login"),
    ("libble", "c-403", "limited", "EXPLAINED libble-not-a-results-page: a 403 page, logged out after a fresh login"),
    (
        "hdtorrents",
        "e403",
        "keyword",
        "EXPLAINED hdtorrents-not-a-results-page: a 403 page without the table or the user bar",
    ),
    ("hdtorrents", "maintenance", "keyword", "EXPLAINED hdtorrents-not-a-results-page: a maintenance page"),
    ("hdtorrents", "empty-body", "keyword", "EXPLAINED hdtorrents-not-a-results-page: an empty page"),
    ("hdtorrents", "json", "keyword", "EXPLAINED hdtorrents-not-a-results-page: JSON"),
    (
        "hdtorrents",
        "not-authorized",
        "keyword",
        "EXPLAINED hdtorrents-not-a-results-page: \"not authorized\" right after a fresh login",
    ),
    ("hdtorrents", "redirect-login", "keyword", "EXPLAINED hdtorrents-not-a-results-page: sent to the login page"),
    ("hdtorrents", "redirect-other", "keyword", "EXPLAINED hdtorrents-not-a-results-page: redirected to another page"),
    (
        "hdtorrents",
        "c-403",
        "limited",
        "EXPLAINED hdtorrents-not-a-results-page: a 403 page without the table or the user bar",
    ),
    (
        "hdtorrents",
        "c-not-authorized",
        "limited",
        "EXPLAINED hdtorrents-not-a-results-page: \"not authorized\" right after a fresh login",
    ),
    ("speedcd", "e403", "keyword", "EXPLAINED speedcd-not-a-results-page: a 403 page without the menu or the results"),
    (
        "speedcd",
        "logged-out",
        "keyword",
        "EXPLAINED speedcd-not-a-results-page: the login page right after a fresh login",
    ),
    ("speedcd", "maintenance", "keyword", "EXPLAINED speedcd-not-a-results-page: a maintenance page"),
    ("speedcd", "empty-body", "keyword", "EXPLAINED speedcd-not-a-results-page: an empty page"),
    ("speedcd", "json", "keyword", "EXPLAINED speedcd-not-a-results-page: JSON"),
    (
        "speedcd",
        "redirect-login",
        "keyword",
        "EXPLAINED speedcd-not-a-results-page: sent to the login page right after a fresh login",
    ),
    ("speedcd", "c-403", "limited", "EXPLAINED speedcd-not-a-results-page: a 403 page without the menu or the results"),
    (
        "speedcd",
        "c-logged-out",
        "limited",
        "EXPLAINED speedcd-not-a-results-page: the login page right after a fresh login",
    ),
    (
        "xspeeds",
        "e403",
        "keyword",
        "EXPLAINED xspeeds-not-a-results-page: a 403 page without the logout link or the results",
    ),
    (
        "xspeeds",
        "logged-out",
        "keyword",
        "EXPLAINED xspeeds-not-a-results-page: the login page right after a fresh login",
    ),
    ("xspeeds", "maintenance", "keyword", "EXPLAINED xspeeds-not-a-results-page: a maintenance page"),
    ("xspeeds", "empty-body", "keyword", "EXPLAINED xspeeds-not-a-results-page: an empty page"),
    ("xspeeds", "json", "keyword", "EXPLAINED xspeeds-not-a-results-page: JSON"),
    (
        "xspeeds",
        "redirect-login",
        "keyword",
        "EXPLAINED xspeeds-not-a-results-page: sent to the login page right after a fresh login",
    ),
    (
        "xspeeds",
        "c-403",
        "limited",
        "EXPLAINED xspeeds-not-a-results-page: a 403 page without the logout link or the results",
    ),
    (
        "xspeeds",
        "c-logged-out",
        "limited",
        "EXPLAINED xspeeds-not-a-results-page: the login page right after a fresh login",
    ),
    ("bithdtv", "logged-out", "keyword", "EXPLAINED bithdtv-cookie-refused: the login form instead of the results"),
    ("bithdtv", "redirect-login", "keyword", "EXPLAINED bithdtv-cookie-refused: sent to the login form"),
    ("bithdtv", "cookie-ended", "ended", "EXPLAINED bithdtv-cookie-refused: the cookie ended after the add"),
    ("bithdtv", "c-refused", "limited", "EXPLAINED bithdtv-cookie-refused: the cookie ended after the add"),
    ("pixelhd", "logged-out", "keyword", "EXPLAINED pixelhd-cookie-refused: the login form instead of the results"),
    ("pixelhd", "redirect-login", "keyword", "EXPLAINED pixelhd-cookie-refused: sent to the login form"),
    ("pixelhd", "cookie-ended", "ended", "EXPLAINED pixelhd-cookie-refused: the cookie ended after the add"),
    ("pixelhd", "c-refused", "limited", "EXPLAINED pixelhd-cookie-refused: the cookie ended after the add"),
    (
        "torrentbytes",
        "e403",
        "keyword",
        "EXPLAINED torrentbytes-not-a-results-page: neither `my.php` nor the results right after a fresh login",
    ),
    (
        "torrentbytes",
        "redirect-login",
        "keyword",
        "EXPLAINED torrentbytes-not-a-results-page: neither `my.php` nor the results right after a fresh login",
    ),
    (
        "torrentbytes",
        "logged-out",
        "keyword",
        "EXPLAINED torrentbytes-not-a-results-page: neither `my.php` nor the results right after a fresh login",
    ),
    (
        "torrentbytes",
        "maintenance",
        "keyword",
        "EXPLAINED torrentbytes-not-a-results-page: neither `my.php` nor the results right after a fresh login",
    ),
    (
        "torrentbytes",
        "empty-body",
        "keyword",
        "EXPLAINED torrentbytes-not-a-results-page: neither `my.php` nor the results right after a fresh login",
    ),
    (
        "torrentbytes",
        "json",
        "keyword",
        "EXPLAINED torrentbytes-not-a-results-page: neither `my.php` nor the results right after a fresh login",
    ),
    (
        "torrentbytes",
        "c-403",
        "limited",
        "EXPLAINED torrentbytes-not-a-results-page: a 403 page without `my.php` or the results",
    ),
    (
        "revolutiontt",
        "e403",
        "keyword",
        "EXPLAINED revolutiontt-not-a-results-page: a 403 page without the logout link or the results",
    ),
    (
        "revolutiontt",
        "redirect-login",
        "keyword",
        "EXPLAINED revolutiontt-not-a-results-page: a redirect to the login page right after a fresh login",
    ),
    (
        "revolutiontt",
        "redirect-other",
        "keyword",
        "EXPLAINED revolutiontt-not-a-results-page: a redirect right after a fresh login",
    ),
    (
        "revolutiontt",
        "logged-out",
        "keyword",
        "EXPLAINED revolutiontt-not-a-results-page: the login page right after a fresh login",
    ),
    (
        "revolutiontt",
        "maintenance",
        "keyword",
        "EXPLAINED revolutiontt-not-a-results-page: neither the logout link nor the results right after a fresh login",
    ),
    (
        "revolutiontt",
        "empty-body",
        "keyword",
        "EXPLAINED revolutiontt-not-a-results-page: an empty page right after a fresh login",
    ),
    ("revolutiontt", "json", "keyword", "EXPLAINED revolutiontt-not-a-results-page: JSON right after a fresh login"),
    (
        "revolutiontt",
        "c-403",
        "limited",
        "EXPLAINED revolutiontt-not-a-results-page: a 403 page without the logout link or the results",
    ),
    (
        "revolutiontt",
        "c-logged-out",
        "limited",
        "EXPLAINED revolutiontt-not-a-results-page: a redirect to the login page right after a fresh login",
    ),
    (
        "norbits",
        "e403",
        "keyword",
        "EXPLAINED norbits-not-a-results-page: a 403 page without `logout.php` or the results right after a fresh login",
    ),
    (
        "norbits",
        "redirect-login",
        "keyword",
        "EXPLAINED norbits-not-a-results-page: a redirect to the login page (not followed), so no page right after a fresh login",
    ),
    (
        "norbits",
        "redirect-other",
        "keyword",
        "EXPLAINED norbits-not-a-results-page: a redirect elsewhere (not followed), so no page right after a fresh login",
    ),
    (
        "norbits",
        "logged-out",
        "keyword",
        "EXPLAINED norbits-not-a-results-page: the login page right after a fresh login",
    ),
    (
        "norbits",
        "maintenance",
        "keyword",
        "EXPLAINED norbits-not-a-results-page: a maintenance page right after a fresh login",
    ),
    (
        "norbits",
        "empty-body",
        "keyword",
        "EXPLAINED norbits-not-a-results-page: an empty page right after a fresh login",
    ),
    ("norbits", "json", "keyword", "EXPLAINED norbits-not-a-results-page: a JSON answer right after a fresh login"),
    (
        "norbits",
        "c-403",
        "limited",
        "EXPLAINED norbits-not-a-results-page: a 403 page without `logout.php` or the results",
    ),
    (
        "immortalseed",
        "e403",
        "keyword",
        "EXPLAINED immortalseed-not-a-results-page: a 403 page without `logout.php` or the results right after a fresh login",
    ),
    (
        "immortalseed",
        "redirect-login",
        "keyword",
        "EXPLAINED immortalseed-not-a-results-page: the login page a redirect leads to, right after a fresh login",
    ),
    (
        "immortalseed",
        "logged-out",
        "keyword",
        "EXPLAINED immortalseed-not-a-results-page: the login page right after a fresh login",
    ),
    (
        "immortalseed",
        "maintenance",
        "keyword",
        "EXPLAINED immortalseed-not-a-results-page: a maintenance page right after a fresh login",
    ),
    (
        "immortalseed",
        "empty-body",
        "keyword",
        "EXPLAINED immortalseed-not-a-results-page: an empty page right after a fresh login",
    ),
    (
        "immortalseed",
        "json",
        "keyword",
        "EXPLAINED immortalseed-not-a-results-page: a JSON answer right after a fresh login",
    ),
    (
        "immortalseed",
        "c-403",
        "limited",
        "EXPLAINED immortalseed-not-a-results-page: a 403 page without `logout.php` or the results",
    ),
    (
        "pretome",
        "e403",
        "keyword",
        "EXPLAINED pretome-not-a-results-page: a 403 page without `logout.php` or rows right after a fresh login",
    ),
    (
        "pretome",
        "redirect-login",
        "keyword",
        "EXPLAINED pretome-not-a-results-page: a redirect to the login page right after a fresh login",
    ),
    (
        "pretome",
        "redirect-other",
        "keyword",
        "EXPLAINED pretome-not-a-results-page: a redirect to the home page right after a fresh login",
    ),
    (
        "pretome",
        "redirect-self",
        "keyword",
        "EXPLAINED pretome-not-a-results-page: a redirect to the search itself right after a fresh login",
    ),
    (
        "pretome",
        "redirect-elsewhere",
        "keyword",
        "EXPLAINED pretome-not-a-results-page: a redirect to another host right after a fresh login",
    ),
    (
        "pretome",
        "logged-out",
        "keyword",
        "EXPLAINED pretome-not-a-results-page: the login page right after a fresh login",
    ),
    (
        "pretome",
        "maintenance",
        "keyword",
        "EXPLAINED pretome-not-a-results-page: a maintenance page right after a fresh login",
    ),
    (
        "pretome",
        "empty-body",
        "keyword",
        "EXPLAINED pretome-not-a-results-page: an empty page right after a fresh login",
    ),
    ("pretome", "json", "keyword", "EXPLAINED pretome-not-a-results-page: a JSON answer right after a fresh login"),
    (
        "pretome",
        "c-403",
        "limited",
        "EXPLAINED pretome-not-a-results-page: a 403 page without `logout.php` or rows right after a fresh login",
    ),
];

/// Trackers whose grabs of a magnet during a back-off dredgr answers with the magnet (301) where
/// Prowlarr refuses them (429, the indexer disabled): (tracker, why). Nothing is asked of the
/// site and the back-off is not touched, so the rest of the group is compared.
const MAGNET_GRABS_IN_BACKOFF: &[(&str, &str)] = &[(
    "subsplease",
    "EXPLAINED magnet-in-backoff: a magnet grabbed while the indexer is backed off is handed out; Prowlarr answers 429",
)];

/// Trackers whose add is asked by the clock of the group's first timed step:
/// MyAnonamouse keeps the user's class an hour by it, from the add's test on.
const ADD_AT_FIRST_TIMED_STEP: &[&str] = &["myanonamouse"];

/// Grabs of an item whose link Prowlarr's server does not serve (the recording keeps it as
/// written): (tracker, group, Prowlarr's link, the status dredgr's grab answers, why).
const DIFFERENT_LINKS: &[(&str, &str, &str, u16, &str)] = &[(
    "torrentscsv",
    "rows",
    "",
    301,
    "EXPLAINED torrentscsv-magnet: Prowlarr writes an empty link, dredgr the magnet of the info hash",
)];

/// Grabs answered with another status than Prowlarr's on purpose: (tracker, group, Prowlarr's
/// status, dredgr's, why); the group's first grab Prowlarr answered so. Prowlarr backed the
/// indexer off for its failure and dredgr does not, so the rest of the group is left uncompared.
const DIFFERENT_GRABS: &[(&str, &str, u64, u16, &str)] = &[
    (
        "gazellegames",
        "passkey-reset",
        500,
        200,
        "EXPLAINED gazellegames-passkey: the test after a passkey reset at the site keeps the new passkey; Prowlarr's links keep the add's, the site refuses it and Prowlarr backs off",
    ),
    (
        "gazellegames",
        "user-passkey-spaces",
        500,
        200,
        "EXPLAINED gazellegames-passkey: the passkey kept trimmed; Prowlarr sends `%20<passkey>`, the site refuses it and Prowlarr backs off",
    ),
    (
        "anidex",
        "grab-magnet-only",
        500,
        301,
        "EXPLAINED anidex-magnet-only: a row with a magnet and no `/dl/` link; dredgr hands out the magnet, Prowlarr fetches the site's page, fails the grab and backs off",
    ),
    (
        "mteamtp",
        "file-magnet",
        500,
        301,
        "EXPLAINED mteamtp-magnet: the file's link redirects to a magnet link; dredgr hands it out, Prowlarr fails the grab and backs off",
    ),
    (
        "redacted",
        "token-none-left",
        500,
        200,
        "EXPLAINED redacted-token-retry: no token left; dredgr asks for the file again without one, Prowlarr fails the grab on the site's page and backs off",
    ),
    (
        "redacted",
        "token-cannot",
        500,
        200,
        "EXPLAINED redacted-token-retry: tokens cannot be used here; dredgr asks for the file again without one, Prowlarr fails the grab on the site's page and backs off",
    ),
    (
        "orpheus",
        "token-none-left",
        500,
        200,
        "EXPLAINED orpheus-token-retry: no token left; dredgr asks for the file again without one, Prowlarr fails the grab on the site's page and backs off",
    ),
    (
        "orpheus",
        "token-cannot",
        500,
        200,
        "EXPLAINED orpheus-token-retry: tokens cannot be used here; dredgr asks for the file again without one, Prowlarr fails the grab on the site's page and backs off",
    ),
    (
        "greatposterwall",
        "token-preferred",
        500,
        200,
        "EXPLAINED greatposterwall-token-retry: no token left; dredgr asks for the file again without one, Prowlarr fails the grab on the site's page and backs off",
    ),
    (
        "greatposterwall",
        "login-200",
        500,
        200,
        "EXPLAINED gazelle-grab-login: the session ended before the grab; dredgr logs in once and asks for the file again, Prowlarr follows the redirect to the login page, fails the grab and backs off",
    ),
    (
        "greatposterwall",
        "grab-session-ended",
        500,
        200,
        "EXPLAINED gazelle-grab-login: the session ended before the grab; dredgr logs in once and asks for the file again, Prowlarr follows the redirect to the login page, fails the grab and backs off",
    ),
    (
        "secretcinema",
        "login-200",
        500,
        200,
        "EXPLAINED gazelle-grab-login: the session ended before the grab; dredgr logs in once and asks for the file again, Prowlarr follows the redirect to the login page, fails the grab and backs off",
    ),
    (
        "dicmusic",
        "login-200",
        500,
        200,
        "EXPLAINED gazelle-grab-login: the session ended before the grab; dredgr logs in once and asks for the file again, Prowlarr follows the redirect to the login page, fails the grab and backs off",
    ),
    (
        "brokenstones",
        "login-200",
        500,
        200,
        "EXPLAINED gazelle-grab-login: the session ended before the grab; dredgr logs in once and asks for the file again, Prowlarr follows the redirect to the login page, fails the grab and backs off",
    ),
    (
        "desigaane",
        "login-200",
        500,
        200,
        "EXPLAINED gazelle-grab-login: the session ended before the grab; dredgr logs in once and asks for the file again, Prowlarr follows the redirect to the login page, fails the grab and backs off",
    ),
    (
        "alpharatio",
        "login-200",
        500,
        200,
        "EXPLAINED gazelle-grab-login: the session ended before the grab; dredgr logs in once and asks for the file again, Prowlarr follows the redirect to the login page, fails the grab and backs off",
    ),
    (
        "secretcinema",
        "token-preferred",
        500,
        200,
        "EXPLAINED secretcinema-token-retry: no token left; dredgr asks for the file again without `useToken`, Prowlarr looks for `usetoken`, fails the grab on the site's page and backs off",
    ),
    (
        "dicmusic",
        "token-preferred",
        500,
        200,
        "EXPLAINED dicmusic-token-retry: no token left; dredgr asks for the file again without one, Prowlarr fails the grab on the site's page and backs off",
    ),
    (
        "dicmusic",
        "token-enough",
        500,
        200,
        "EXPLAINED dicmusic-token-retry: not enough tokens; dredgr asks for the file again without one, Prowlarr fails the grab on the site's page and backs off",
    ),
    (
        "dicmusic",
        "token-large",
        500,
        200,
        "EXPLAINED dicmusic-token-retry: too large for a token; dredgr asks for the file again without one, Prowlarr fails the grab on the site's page and backs off",
    ),
    (
        "dicmusic",
        "token-here",
        500,
        200,
        "EXPLAINED dicmusic-token-retry: tokens cannot be used here; dredgr asks for the file again without one, Prowlarr fails the grab on the site's page and backs off",
    ),
    (
        "brokenstones",
        "token-preferred",
        500,
        200,
        "EXPLAINED dicmusic-token-retry: no token left; dredgr asks for the file again without one, Prowlarr fails the grab on the site's page and backs off",
    ),
    (
        "desigaane",
        "token-preferred",
        500,
        200,
        "EXPLAINED dicmusic-token-retry: no token left; dredgr asks for the file again without one, Prowlarr fails the grab on the site's page and backs off",
    ),
    (
        "brokenstones",
        "token-enough",
        500,
        200,
        "EXPLAINED dicmusic-token-retry: not enough tokens; dredgr asks for the file again without one, Prowlarr fails the grab on the site's page and backs off",
    ),
    (
        "desigaane",
        "token-enough",
        500,
        200,
        "EXPLAINED dicmusic-token-retry: not enough tokens; dredgr asks for the file again without one, Prowlarr fails the grab on the site's page and backs off",
    ),
    (
        "brokenstones",
        "token-large",
        500,
        200,
        "EXPLAINED dicmusic-token-retry: too large for a token; dredgr asks for the file again without one, Prowlarr fails the grab on the site's page and backs off",
    ),
    (
        "desigaane",
        "token-large",
        500,
        200,
        "EXPLAINED dicmusic-token-retry: too large for a token; dredgr asks for the file again without one, Prowlarr fails the grab on the site's page and backs off",
    ),
    (
        "brokenstones",
        "token-here",
        500,
        200,
        "EXPLAINED dicmusic-token-retry: tokens cannot be used here; dredgr asks for the file again without one, Prowlarr fails the grab on the site's page and backs off",
    ),
    (
        "desigaane",
        "token-here",
        500,
        200,
        "EXPLAINED dicmusic-token-retry: tokens cannot be used here; dredgr asks for the file again without one, Prowlarr fails the grab on the site's page and backs off",
    ),
    (
        "alpharatio",
        "token-preferred",
        500,
        200,
        "EXPLAINED dicmusic-token-retry: no token left; dredgr asks for the file again without one, Prowlarr fails the grab on the site's page and backs off",
    ),
    (
        "alpharatio",
        "token-enough",
        500,
        200,
        "EXPLAINED dicmusic-token-retry: not enough tokens; dredgr asks for the file again without one, Prowlarr fails the grab on the site's page and backs off",
    ),
    (
        "alpharatio",
        "token-large",
        500,
        200,
        "EXPLAINED dicmusic-token-retry: too large for a token; dredgr asks for the file again without one, Prowlarr fails the grab on the site's page and backs off",
    ),
    (
        "alpharatio",
        "token-here",
        500,
        200,
        "EXPLAINED dicmusic-token-retry: tokens cannot be used here; dredgr asks for the file again without one, Prowlarr fails the grab on the site's page and backs off",
    ),
    (
        "uniotaku",
        "login",
        429,
        200,
        "EXPLAINED uniotaku-session-ended: dredgr's indexer not backed off by the search before (logged in again), Prowlarr's held",
    ),
    (
        "uniotaku",
        "grab-magnet",
        500,
        301,
        "EXPLAINED uniotaku-magnet: the download link redirects to a magnet link; dredgr hands it out, Prowlarr fails the grab and backs off",
    ),
];

/// Grabs in which dredgr logs in once where Prowlarr does not, on purpose, with the same answer:
/// (tracker, group, why). That login is not counted against Prowlarr's logins of the group.
const GRAB_LOGINS: &[(&str, &str, &str)] = &[
    (
        "greatposterwall",
        "grab-login",
        "EXPLAINED gazelle-grab-login: the file's link redirects to the login page; dredgr logs in once and asks again, turned away again it fails as Prowlarr",
    ),
    (
        "secretcinema",
        "grab-login",
        "EXPLAINED gazelle-grab-login: the file's link redirects to the login page; dredgr logs in once and asks again, turned away again it fails as Prowlarr",
    ),
    (
        "dicmusic",
        "grab-login",
        "EXPLAINED gazelle-grab-login: the file's link redirects to the login page; dredgr logs in once and asks again, turned away again it fails as Prowlarr",
    ),
    (
        "brokenstones",
        "grab-login",
        "EXPLAINED gazelle-grab-login: the file's link redirects to the login page; dredgr logs in once and asks again, turned away again it fails as Prowlarr",
    ),
    (
        "desigaane",
        "grab-login",
        "EXPLAINED gazelle-grab-login: the file's link redirects to the login page; dredgr logs in once and asks again, turned away again it fails as Prowlarr",
    ),
    (
        "alpharatio",
        "grab-login",
        "EXPLAINED gazelle-grab-login: the file's link redirects to the login page; dredgr logs in once and asks again, turned away again it fails as Prowlarr",
    ),
];

/// Adds answered with another status than Prowlarr's on purpose: (tracker, `*` for any, group,
/// Prowlarr's status, dredgr's, why). The site is not asked for them by dredgr where `forceSave`
/// was given.
const DIFFERENT_ADDS: &[(&str, &str, u64, u16, &str)] = &[
    (
        "gazellegames",
        "bad-creds",
        400,
        201,
        "EXPLAINED native-add-empty: the site answers every search with its failure object, no releases; Prowlarr refuses the add, dredgr saves it",
    ),
    (
        "myanonamouse",
        "cookie-spaces",
        400,
        201,
        "EXPLAINED myanonamouse-cookie-setting: the `mam_id` sent trimmed and without its name; Prowlarr sends it as pasted and the site refuses it",
    ),
    (
        "myanonamouse",
        "cookie-named",
        400,
        201,
        "EXPLAINED myanonamouse-cookie-setting: the `mam_id` sent trimmed and without its name; Prowlarr sends it as pasted and the site refuses it",
    ),
    (
        "myanonamouse",
        "class-403",
        400,
        201,
        "EXPLAINED myanonamouse-class: the user's data failing, the search answered as for a user who is no VIP; Prowlarr fails the add",
    ),
    (
        "myanonamouse",
        "class-500",
        400,
        201,
        "EXPLAINED myanonamouse-class: the user's data failing, the search answered as for a user who is no VIP; Prowlarr fails the add",
    ),
    (
        "myanonamouse",
        "class-html",
        400,
        201,
        "EXPLAINED myanonamouse-class: the user's data failing, the search answered as for a user who is no VIP; Prowlarr fails the add",
    ),
    (
        "myanonamouse",
        "class-list",
        400,
        201,
        "EXPLAINED myanonamouse-class: the user's data failing, the search answered as for a user who is no VIP; Prowlarr fails the add",
    ),
    (
        "myanonamouse",
        "class-number",
        400,
        201,
        "EXPLAINED myanonamouse-class: the user's data failing, the search answered as for a user who is no VIP; Prowlarr fails the add",
    ),
    ("headphones", "add-401", 400, 400, "EXPLAINED headphones-401-once: the add's 401 asked once; Prowlarr asks twice"),
    (
        "nzbindex",
        "add-unquoted",
        400,
        201,
        "EXPLAINED native-add-empty: the site's only collection has no quoted name, no releases; Prowlarr refuses the add, dredgr saves it",
    ),
    (
        "shazbat",
        "login-no-cookie",
        400,
        201,
        "EXPLAINED native-add-empty: a login that sets no cookie, the latest releases after it the login page without releases; Prowlarr refuses the add, dredgr saves it",
    ),
    (
        "knaben",
        "add-dead",
        400,
        201,
        "EXPLAINED native-add-empty: the site's only hit has no seeders, no releases; Prowlarr refuses the add, dredgr saves it",
    ),
    (
        "toloka",
        "login-marker-elsewhere",
        400,
        201,
        "EXPLAINED native-add-empty: a login answered with `logout=true` only in a comment and no cookie, the search after it the guest page without releases; Prowlarr refuses the add, dredgr saves it",
    ),
    (
        "rutracker",
        "login-marker-elsewhere",
        400,
        201,
        "EXPLAINED native-add-empty: a login answered with the user's name only in a comment and no cookie, the search after it the guest page without releases; Prowlarr refuses the add, dredgr saves it",
    ),
    (
        "anidub",
        "login-no-cookie",
        400,
        201,
        "EXPLAINED native-add-empty: a login that sets no cookie, the list after it the guest page without releases; Prowlarr refuses the add, dredgr saves it",
    ),
    (
        "bakabt",
        "freeleech-none",
        400,
        201,
        "EXPLAINED native-add-empty: freeleech only on a site without a free torrent; Prowlarr refuses the add, dredgr saves it",
    ),
    (
        "*",
        "force-fails",
        400,
        201,
        "EXPLAINED native-force-save: Prowlarr refuses an add whose test fails even with forceSave; dredgr saves it untested",
    ),
    (
        "*",
        "add-empty",
        400,
        201,
        "EXPLAINED native-add-empty: Prowlarr refuses an add whose test finds no releases; dredgr saves it",
    ),
    (
        "torrentsyndikat",
        "types-unknown",
        201,
        400,
        "EXPLAINED native-select-options: Prowlarr saves a release type the site does not have and searches with it; dredgr refuses it (its searches not asked)",
    ),
    (
        "*",
        "add-sort-bad",
        201,
        400,
        "EXPLAINED native-select-options: Prowlarr saves a select's value that is none of its options; dredgr refuses it",
    ),
    (
        "torrentrss",
        "bom",
        400,
        201,
        "EXPLAINED torrentrss-text: Prowlarr refuses a feed that starts with a byte order mark as not XML; dredgr reads it",
    ),
    (
        "greatposterwall",
        "bad-creds",
        400,
        201,
        "EXPLAINED native-add-empty: the site answers every search `bad credentials` as a failure without torrents, no releases; Prowlarr refuses the add, dredgr saves it",
    ),
    (
        "redacted",
        "bad-creds",
        400,
        201,
        "EXPLAINED native-add-empty: the site answers every search `bad credentials` as a failure without torrents, no releases; Prowlarr refuses the add, dredgr saves it",
    ),
    (
        "orpheus",
        "bad-creds",
        400,
        201,
        "EXPLAINED native-add-empty: the site answers every search `bad credentials` as a failure without torrents, no releases; Prowlarr refuses the add, dredgr saves it",
    ),
    (
        "secretcinema",
        "bad-creds",
        400,
        201,
        "EXPLAINED native-add-empty: the site answers every search `bad credentials` as a failure without torrents, no releases; Prowlarr refuses the add, dredgr saves it",
    ),
    (
        "dicmusic",
        "bad-creds",
        400,
        201,
        "EXPLAINED native-add-empty: the site answers every search `bad credentials` as a failure without torrents, no releases; Prowlarr refuses the add, dredgr saves it",
    ),
    (
        "mteamtp",
        "add-adult-only",
        400,
        201,
        "EXPLAINED native-add-empty: the test, a basic search without categories, asks only for the normal torrents, of which there are none; Prowlarr refuses the add, dredgr saves it",
    ),
    (
        "brokenstones",
        "bad-creds",
        400,
        201,
        "EXPLAINED native-add-empty: the site answers every search `bad credentials` as a failure without torrents, no releases; Prowlarr refuses the add, dredgr saves it",
    ),
    (
        "desigaane",
        "bad-creds",
        400,
        201,
        "EXPLAINED native-add-empty: the site answers every search `bad credentials` as a failure without torrents, no releases; Prowlarr refuses the add, dredgr saves it",
    ),
    (
        "alpharatio",
        "bad-creds",
        400,
        201,
        "EXPLAINED native-add-empty: the site answers every search `bad credentials` as a failure without torrents, no releases; Prowlarr refuses the add, dredgr saves it",
    ),
];

/// A request the local site got.
#[derive(Clone, Debug)]
pub(crate) struct Asked {
    pub method: String,
    pub uri: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub status: u16,
    answer: String,
}

/// The local site: the model it plays now and what it was asked.
#[derive(Default)]
pub(crate) struct Site {
    pub model: Mutex<Value>,
    pub asked: Mutex<Vec<Asked>>,
}

impl Site {
    /// The answer of the model to a request, as the mock gives it: the first route of that path
    /// (and method, query and a text in the body, when the route names them); without the session (its header) the logged-out
    /// answer where the route needs it, or no route matched; the `fallback` where none matched.
    fn answer(
        &self,
        method: &str,
        target: &str,
        headers: &[(String, String)],
        body: &str,
    ) -> (u16, String, Vec<u8>, Vec<(String, String)>) {
        let model = self.model.lock().unwrap().clone();
        let (path, query) =
            target.trim_start_matches('/').split_once('?').unwrap_or((target.trim_start_matches('/'), ""));
        let route = model["routes"].as_array().into_iter().flatten().find(|r| {
            r["path"] == path
                && r["method"].as_str().is_none_or(|m| m.eq_ignore_ascii_case(method))
                && r["query"].as_str().is_none_or(|q| q == query)
                && r["body_has"].as_str().is_none_or(|b| body.contains(b))
        });
        let session = &model["session"];
        let header_held = session["header"].as_array().is_some_and(|h| {
            let (name, want) = (h[0].as_str().unwrap_or(""), h[1].as_str().unwrap_or(""));
            headers.iter().any(|(k, v)| k.eq_ignore_ascii_case(name) && v == want)
        });
        // The session cookie among the request's cookies (IPTorrents' `pass`), as the mock checks.
        let cookie_held = session["cookie"]
            .as_str()
            .is_some_and(|want| headers.iter().any(|(k, v)| k == "cookie" && v.split(';').any(|c| c.trim() == want)));
        let holds = header_held || cookie_held;
        let pick = |r: &Value| {
            let mut extra: Vec<(String, String)> = r["headers"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|kv| (kv[0].as_str().unwrap_or("").to_string(), kv[1].as_str().unwrap_or("").to_string()))
                .collect();
            // A login route hands out the session's cookie, as the mock's (GreatPosterWall's form).
            if r["login"] == true
                && let Some(cookie) = session["cookie"].as_str()
            {
                extra.push(("set-cookie".into(), format!("{cookie}; path=/")));
            }
            // A body in a legacy encoding is one byte a character, as the mock sends it.
            let text = r["body"].as_str().unwrap_or("");
            let body = if r["body_latin1"] == true {
                text.chars().map(|c| c as u32 as u8).collect()
            } else {
                text.as_bytes().to_vec()
            };
            (
                r["status"].as_u64().unwrap_or(200) as u16,
                r["content_type"].as_str().unwrap_or("text/html; charset=utf-8").to_string(),
                body,
                extra,
            )
        };
        if session.is_object() && route.is_none_or(|r| r["needs_session"] == true) && !holds {
            return pick(&session["logged_out"]);
        }
        // The answer to any path no route has, as the mock's `fallback` (Speed.CD's searches,
        // their filters in the path).
        route
            .or(model["fallback"].as_object().map(|_| &model["fallback"]))
            .map_or((404, "text/plain".into(), b"no route".to_vec(), Vec::new()), pick)
    }
}

/// A site being served: its address; dropped, the port and every connection to it closed.
pub(crate) struct Served {
    pub addr: std::net::SocketAddr,
    task: tokio::task::AbortHandle,
}

impl Drop for Served {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Serve `site` on a loopback port: HTTP/1.1 with keep-alive, bodies by `Content-Length`. Served
/// while the [`Served`] lives: a run replays about 1,000 groups, and sites left open past their
/// group exhaust a 1,024 file limit.
pub(crate) async fn serve(site: Arc<Site>) -> Served {
    listen(site, None).await
}

/// Serve `site` as the site at `authority` (`api.<group>.mteamtp.test:443`) behind an HTTP proxy
/// on a loopback port: a `CONNECT` to that name and port is tunnelled into TLS (a throwaway
/// certificate: the replay's indexers do not check it) and served as [`serve`] serves; any other
/// request is refused, so a request to another host fails as it would. A tracker whose
/// API is at another host is replayed through it with its recorded names ([`Tracker::api_host`]).
async fn serve_behind_proxy(site: Arc<Site>, authority: String) -> Served {
    listen(site, Some(authority)).await
}

/// A group's site, closed when the returned [`Served`] is dropped, and the base URL its indexer
/// is added at: a loopback port, or for a tracker whose API is at another host
/// ([`Tracker::api_host`]) its recorded names behind a proxy, `theirs_base` itself.
pub(crate) async fn serve_group(t: &Tracker, site: Arc<Site>, theirs_base: &str) -> (Served, String) {
    if t.api_host {
        let api = super::api_of(theirs_base);
        let authority = format!("{}:443", api.trim_start_matches("https://").trim_end_matches('/'));
        (serve_behind_proxy(site, authority).await, theirs_base.to_string())
    } else {
        let served = serve(site).await;
        let base = format!("http://{}/", served.addr);
        (served, base)
    }
}

async fn listen(site: Arc<Site>, tunnel_to: Option<String>) -> Served {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let task = tokio::spawn(async move {
        let mut conns = tokio::task::JoinSet::new();
        loop {
            let (s, _) = match listener.accept().await {
                Ok(c) => c,
                Err(e) => {
                    // Loud: a site that stops accepting looks to dredgr like one that is down.
                    eprintln!("the site at {addr} stopped accepting: {e}");
                    return;
                }
            };
            while conns.try_join_next().is_some() {}
            let site = Arc::clone(&site);
            let tunnel_to = tunnel_to.clone();
            conns.spawn(async move {
                match tunnel_to {
                    None => conversation(s, site).await,
                    Some(authority) => {
                        if let Some(inside) = tunnel(s, &authority).await {
                            conversation(inside, site).await;
                        }
                    }
                }
            });
        }
    });
    Served { addr, task: task.abort_handle() }
}

/// A proxy's `CONNECT` to `authority` taken and the TLS inside it accepted; none (the connection
/// closed) for any other request.
async fn tunnel(
    mut s: tokio::net::TcpStream,
    authority: &str,
) -> Option<tokio_rustls::server::TlsStream<tokio::net::TcpStream>> {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    // Byte by byte: what follows the head is the TLS handshake's.
    while !head.ends_with(b"\r\n\r\n") {
        if s.read(&mut byte).await.ok()? == 0 || head.len() > 8192 {
            return None;
        }
        head.push(byte[0]);
    }
    let first = String::from_utf8_lossy(&head).lines().next().unwrap_or("").to_string();
    if first != format!("CONNECT {authority} HTTP/1.1") {
        let _ = s.write_all(b"HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\n\r\n").await;
        eprintln!("the replay's proxy was asked {first:?}, not a tunnel to {authority}");
        return None;
    }
    s.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").await.ok()?;
    tokio_rustls::TlsAcceptor::from(tls_config()).accept(s).await.ok()
}

/// The TLS configuration of every tunnelled site: one self-signed certificate, made once.
fn tls_config() -> Arc<rustls::ServerConfig> {
    static CONFIG: std::sync::OnceLock<Arc<rustls::ServerConfig>> = std::sync::OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let key = rcgen::KeyPair::generate().expect("key");
            let cert = rcgen::CertificateParams::new(vec!["replay.test".to_string()])
                .expect("params")
                .self_signed(&key)
                .expect("certificate");
            let der = rustls::pki_types::PrivateKeyDer::Pkcs8(rustls::pki_types::PrivatePkcs8KeyDer::from(
                key.serialize_der(),
            ));
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            Arc::new(
                rustls::ServerConfig::builder_with_provider(provider)
                    .with_safe_default_protocol_versions()
                    .expect("versions")
                    .with_no_client_auth()
                    .with_single_cert(vec![cert.der().clone()], der)
                    .expect("server certificate"),
            )
        })
        .clone()
}

/// One client connection to `site`: its requests answered in turn until it closes.
async fn conversation<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(mut s: S, site: Arc<Site>) {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        while let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..end]).into_owned();
            let mut lines = head.split("\r\n");
            let first: Vec<&str> = lines.next().unwrap_or("").split(' ').collect();
            let headers: Vec<(String, String)> = lines
                .filter_map(|l| l.split_once(':'))
                .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
                .collect();
            let length: usize =
                headers.iter().find(|(k, _)| k == "content-length").and_then(|(_, v)| v.parse().ok()).unwrap_or(0);
            if buf.len() < end + 4 + length {
                break;
            }
            let body = String::from_utf8_lossy(&buf[end + 4..end + 4 + length]).into_owned();
            buf.drain(..end + 4 + length);
            let (method, target) =
                (first.first().copied().unwrap_or("").to_string(), first.get(1).copied().unwrap_or("").to_string());
            let (status, ct, data, extra) = site.answer(&method, &target, &headers, &body);
            // Public application keys named as the goldens name them.
            let target = super::named_app_keys(&target).into_owned();
            site.asked.lock().unwrap().push(Asked {
                method,
                uri: target,
                headers,
                body,
                status,
                answer: String::from_utf8_lossy(&data).into_owned(),
            });
            let extra: String = extra.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
            let mut out =
                format!("HTTP/1.1 {status} X\r\ncontent-type: {ct}\r\n{extra}content-length: {}\r\n\r\n", data.len())
                    .into_bytes();
            out.extend_from_slice(&data);
            if s.write_all(&out).await.is_err() || s.flush().await.is_err() {
                return;
            }
        }
        match s.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
}

fn golden(t: &Tracker, phase: Phase) -> Value {
    serde_json::from_str(
        &std::fs::read_to_string(super::golden_dir().join(format!("{}.json", phase.stem(t)))).expect("golden"),
    )
    .expect("JSON")
}

/// How far apart a `Retry-After` or back-off of Prowlarr's and dredgr's may be, in seconds:
/// Prowlarr's clock moved on while it answered (its 6.1 s spacing, the settle), dredgr's stood.
const CLOCK_SLACK: i64 = 15;

/// How far apart a date read from a relative text (`2 hours ago`) may be on both sides, in
/// seconds: Prowlarr read it a moment after the step's `at`, with its fraction of a second.
const AT_SLACK: i64 = 3;

/// A `Retry-After` in seconds among a recorded answer's headers.
fn their_retry_after(s: &Value) -> Option<i64> {
    s["headers"].as_array()?.iter().find(|kv| kv[0] == "retry-after")?[1].as_str()?.trim().parse().ok()
}

/// The site's search requests of a step that count: not logins, not those the site turned
/// away (401, 412) with a bare `Bearer`, nor those it turned away right before a login (401,
/// 412, a redirect, an answer naming `"bad credentials"` or a group `wrong-creds`: the Gazelle
/// sites logging in by form) (EXPLAINED
/// `native-login-first`: Prowlarr sends a token it lacks, or one a failed login left stale, or
/// a search without a session, to be turned away first).
/// With `prowlarr`, a GET right after a login answered 5xx counts as many times as dredgr asks it
/// (EXPLAINED `native-5xx-asked-again`).
///
/// A search's body is part of it (BroadcasTheNet's JSON-RPC calls all go to `POST /`), the
/// call's `id`, new for every call on both sides, left out; Basic credentials (FileList's) kept with it.
///
/// With `any_turns_away` (Libble's, whose logins follow any page without `logout.php`; HD-Torrents', after a 200 page "not authorized"), the
/// requests right before a login, however answered, are the turned-away ones: a 200 page
/// logged out, and Prowlarr's failed answers (429, 5xx) it logs in again after (EXPLAINED
/// `libble-no-login-on-failure`).
fn searches<'a>(
    upstream: impl Iterator<Item = (&'a str, &'a str, Option<&'a str>, u16, &'a str, bool)>,
    login: &str,
    prowlarr: bool,
    any_turns_away: bool,
    login_followed: bool,
) -> Vec<String> {
    // A login of several steps names each path, `|` between (Speed.CD's two POSTs).
    let is_login =
        |method: &str, uri: &str| method == "POST" && login.split('|').any(|l| uri.trim_start_matches('/') == l);
    let all: Vec<_> = upstream.collect();
    let mut out = Vec::new();
    let mut after_login = false;
    // With `any_turns_away`, the login's redirects being followed (Libble's: `302` to
    // `index.php`, fetched): the login's own requests.
    let mut following = false;
    for (n, &(method, uri, auth, status, body, bad_credentials)) in all.iter().enumerate() {
        let redirected = (300..400).contains(&status);
        if following && method == "GET" {
            following = redirected;
            continue;
        }
        // (UniOtaku's login answers 302 with the cookies and is not followed: the next GET is
        // the search, `login_followed` false.)
        following = any_turns_away && login_followed && is_login(method, uri) && redirected;
        let was_after = std::mem::replace(&mut after_login, is_login(method, uri));
        // With `any_turns_away`, the login page fetched right before the login (Prowlarr's
        // Libble follows a search's redirect to it, then logs in) is the login's, as is the
        // request turned away before it.
        // (XSpeeds' login starts with its landing page, one of the login's paths.)
        let login_page = |m: &str, u: &str| {
            m == "GET" && u.trim_start_matches('/').split('?').next().is_some_and(|p| login.split('|').any(|l| p == l))
        };
        let next_is_login = |i: usize| all.get(i).is_some_and(|&(m, u, ..)| is_login(m, u));
        // A login starts at `i`: the login itself, or its page fetched before it (its redirects
        // followed first: XSpeeds' `landing-redirect`), or that page failing it (`landing-500`).
        let login_starts = |i: usize| {
            let Some(&(m, u, _, st, ..)) = all.get(i) else { return false };
            if is_login(m, u) {
                return true;
            }
            if !login_page(m, u) {
                return false;
            }
            if st >= 400 {
                return true;
            }
            // (NorBits' login fetches two pages before the form, the home page and the login
            // page: each of the run, its redirects followed.)
            let mut j = i;
            loop {
                while all.get(j).is_some_and(|x| (300..400).contains(&x.3))
                    && all.get(j + 1).is_some_and(|x| x.0 == "GET")
                {
                    j += 1;
                }
                if next_is_login(j + 1) {
                    return true;
                }
                match all.get(j + 1) {
                    Some(&(m, u, _, st, ..)) if login_page(m, u) => {
                        if st >= 400 {
                            return true;
                        }
                        j += 1;
                    }
                    _ => return false,
                }
            }
        };
        if any_turns_away && login_page(method, uri) && status < 400 && login_starts(n) {
            continue;
        }
        let before_login = next_is_login(n + 1);
        if any_turns_away {
            // The run of this same request up to a login (or the login page before one).
            let same = all[n..].iter().take_while(|&&(m, u, ..)| m == method && u == uri).count();
            let after = n + same;
            if login_starts(after) {
                continue;
            }
        }
        let turned_away = matches!(status, 401 | 412 | 301 | 302 | 303 | 307 | 308) || bad_credentials;
        if is_login(method, uri)
            || (turned_away && before_login)
            || (matches!(status, 401 | 412) && auth.is_some_and(|a| a.trim() == "Bearer"))
        {
            continue;
        }
        // (A login's page answered 5xx too: XSpeeds' landing page, a GET dredgr asks again as any;
        // EXPLAINED `native-5xx-asked-again`.)
        let landing_5xx = any_turns_away && login_page(method, uri) && login.contains('|');
        let times = if prowlarr && (was_after || landing_5xx) && status >= 500 && method == "GET" {
            1 + dredgr_server::transport::RETRIES_5XX
        } else {
            1
        };
        let body = if body.is_empty() { String::new() } else { format!(" {}", without_call_id(body)) };
        // Basic credentials are the tracker's protocol and the same on both sides (FileList's).
        let basic = auth.filter(|a| a.starts_with("Basic ")).map_or(String::new(), |a| format!(" [{a}]"));
        out.extend((0..times).map(|_| format!("{method} {uri}{basic}{body}")));
    }
    out
}

/// The site's requests of a step of BakaBT's that count (EXPLAINED `native-login-first`):
/// its login is a page (`GET login.php`) and a form (`POST login.php`), redirects followed, so
/// neither counts, nor the page a login's redirect lands on, nor a request right before the
/// login page (a search turned away: a redirect to `login.php?returnto=..` or a page holding
/// the login form). Prowlarr searches with the session of no login after an add, dredgr with
/// the add's. With `prowlarr`, a GET answered 5xx right after a login counts as many times as
/// dredgr asks it (EXPLAINED `native-5xx-asked-again`).
fn login_dance<'a>(
    upstream: impl Iterator<Item = (&'a str, &'a str, u16)>,
    login: &str,
    prowlarr: bool,
) -> Vec<String> {
    let all: Vec<_> = upstream.collect();
    let path = |uri: &str| uri.trim_start_matches('/').split('?').next().unwrap_or("").to_string();
    let is_page = |m: &str, uri: &str| m == "GET" && path(uri) == login;
    let is_form = |m: &str, uri: &str| m == "POST" && path(uri) == login;
    let mut out = Vec::new();
    let mut landing = false;
    let mut after_login = false;
    for (n, &(method, uri, status)) in all.iter().enumerate() {
        let lands = std::mem::replace(&mut landing, is_form(method, uri) && (300..=399).contains(&status));
        after_login |= is_form(method, uri);
        let before_page = all.get(n + 1).is_some_and(|&(m, u, ..)| is_page(m, u));
        if is_page(method, uri) || is_form(method, uri) || lands || before_page {
            continue;
        }
        let was_after = std::mem::replace(&mut after_login, false);
        let times = if prowlarr && was_after && status >= 500 && method == "GET" {
            1 + dredgr_server::transport::RETRIES_5XX
        } else {
            1
        };
        out.extend((0..times).map(|_| format!("{method} {uri}")));
    }
    out
}

/// The site's requests of a step of RuTracker's that count (EXPLAINED `native-login-first`):
/// its login is a form (`POST /forum/login.php`) whose redirects are followed, so neither the
/// form nor the pages its redirects land on count, nor the request right before the form (a
/// search turned away: no user's name on it). Where Prowlarr logged in after a search answered
/// 429 or 5xx (dredgr does not, EXPLAINED `rutracker-failing-list-no-login`), the search it
/// asked again then is left out instead. With `prowlarr`, a GET answered 5xx right after a login
/// counts as many times as dredgr asks it (EXPLAINED `native-5xx-asked-again`).
fn rutracker_dance<'a>(upstream: impl Iterator<Item = (&'a str, &'a str, u16)>, prowlarr: bool) -> Vec<String> {
    form_dance("/forum/login.php", upstream, prowlarr)
}

/// RuTracker forums whose mapping in dredgr (Prowlarr's commit of 2026-11-29) differs from the
/// recorded 2.7.0.5723's (EXPLAINED `rutracker-categories-2026-11`): ids the site added, removed
/// or gave to another forum. Checked against the new mapping by dredgr-native's
/// `rutracker::tests::forums_are_the_sites_current_ones`.
const RUTRACKER_MOVED_FORUMS: &[&str] = &[
    "173", "273", "625", "812", "893", "918", "922", "926", "1007", "1038", "1039", "1171", "1277", "1311", "1315",
    "1336", "1339", "1340", "1346", "1396", "1434", "1472", "1669", "1949", "2016", "2068", "2147", "2171", "2315",
    "2345", "2346", "2350", "2393", "2406", "2455", "2545", "2546",
];

/// Forums the site only renamed in the same change: their caps entries' names differ.
const RUTRACKER_RENAMED_FORUMS: &[&str] = &[
    "119", "136", "252", "599", "660", "773", "774", "1163", "1164", "1343", "1389", "1397", "1491", "1551", "1648",
    "1668", "1755", "1757", "1772", "1842", "1852", "1884", "1885", "1890", "1893", "1950", "1987", "1997", "2086",
    "2113", "2133", "2217", "2302", "2303", "2313", "2426", "2485", "2486", "2493", "2495", "2512", "2540",
];

/// A step's RuTracker requests with [`RUTRACKER_MOVED_FORUMS`] left out of each search's `f=`,
/// the requests of one search (its forums asked 200 at a time, so the change moved where they
/// split) joined into one and its forums sorted (the change also reordered forums within
/// categories, an order the site ignores).
fn rutracker_forums(requests: &[String]) -> Vec<String> {
    let mut out: Vec<(String, Option<Vec<u32>>)> = Vec::new();
    for request in requests {
        let Some((head, list)) = request.split_once("&f=") else {
            out.push((request.clone(), None));
            continue;
        };
        assert!(!list.contains('&'), "a parameter after f=: {request}");
        let ids = list
            .split("%2C")
            .filter(|id| !RUTRACKER_MOVED_FORUMS.contains(id))
            .map(|id| id.parse().unwrap_or_else(|_| panic!("a forum id {id:?}")));
        match out.last_mut() {
            Some((last, Some(seen))) if last == head => seen.extend(ids),
            _ => out.push((head.to_string(), Some(ids.collect()))),
        }
    }
    out.into_iter()
        .map(|(head, ids)| match ids {
            Some(mut ids) => {
                ids.sort_unstable();
                format!("{head}&f={}", ids.iter().map(u32::to_string).collect::<Vec<_>>().join("%2C"))
            }
            None => head,
        })
        .collect()
}

/// A RuTracker caps document without the entries of forums the change moved or renamed, its
/// forums' entries sorted (the change reordered some).
fn rutracker_caps(caps: &str) -> String {
    let forum = |line: &str| {
        let id = line.trim_start().strip_prefix("<category id=\"")?.split('"').next()?.parse::<u32>().ok()?;
        id.checked_sub(dredgr_engine::categories::custom_id("0"))
    };
    let changed = |id: u32| RUTRACKER_MOVED_FORUMS.iter().chain(RUTRACKER_RENAMED_FORUMS).any(|f| *f == id.to_string());
    let mut lines: Vec<&str> = caps.lines().filter(|l| forum(l).is_none_or(|id| !changed(id))).collect();
    let first = lines.iter().position(|l| forum(l).is_some()).unwrap_or(lines.len());
    let end = first + lines[first..].iter().take_while(|l| forum(l).is_some()).count();
    lines[first..end].sort_by_key(|l| forum(l));
    lines.join("\n")
}

/// GazelleGames platforms dredgr maps that the recorded 2.7.0.5723 does not (EXPLAINED
/// `gazellegames-switch-2`), as a search asks them (`artistcheck[]=`) and as the caps name them.
const GAZELLEGAMES_ADDED_PLATFORMS: &[(&str, &str)] = &[("Switch+2", "Switch 2")];

/// A step's GazelleGames requests without the added platforms' `artistcheck[]`.
fn gazellegames_platforms(requests: &[String]) -> Vec<String> {
    requests
        .iter()
        .map(|r| {
            r.split('&')
                .filter(|p| {
                    !GAZELLEGAMES_ADDED_PLATFORMS
                        .iter()
                        .any(|(asked, _)| p.strip_prefix("artistcheck[]=") == Some(asked))
                })
                .collect::<Vec<_>>()
                .join("&")
        })
        .collect()
}

/// A GazelleGames caps document without the added platforms' entries.
fn gazellegames_caps(caps: &str) -> String {
    let entries: Vec<String> = GAZELLEGAMES_ADDED_PLATFORMS
        .iter()
        .map(|(_, name)| format!("<category id=\"{}\" name=\"{name}\" />", dredgr_engine::categories::custom_id(name)))
        .collect();
    caps.lines().filter(|l| !entries.iter().any(|e| l.trim() == e)).collect::<Vec<_>>().join("\n")
}

/// Prowlarr's requests of a Shazbat search with each show tab answered 5xx counted three times:
/// Prowlarr asks a tab once, dredgr's transport three times as any GET (EXPLAINED
/// `native-5xx-asked-again`).
fn shazbat_tabs<'a>(upstream: impl Iterator<Item = (&'a str, &'a str, u16)>) -> Vec<(&'a str, &'a str, u16)> {
    let mut out = Vec::new();
    for r in upstream {
        let times = if r.0 == "GET" && r.1.starts_with("/show?") && r.2 >= 500 { 3 } else { 1 };
        out.extend(std::iter::repeat_n(r, times));
    }
    out
}

/// [`rutracker_dance`] for a tracker whose login form is `POST <form>` (Toloka's
/// `/login.php`).
fn form_dance<'a>(form: &str, upstream: impl Iterator<Item = (&'a str, &'a str, u16)>, prowlarr: bool) -> Vec<String> {
    let all: Vec<_> = upstream.collect();
    let is_form = |m: &str, uri: &str| m == "POST" && uri == form;
    let mut skip = vec![false; all.len()];
    for n in (0..all.len()).filter(|&n| is_form(all[n].0, all[n].1)) {
        skip[n] = true;
        let mut end = n + 1;
        while end < all.len()
            && (300..=399).contains(&all[end - 1].2)
            && all[end].0 == "GET"
            && !is_form(all[end].0, all[end].1)
        {
            skip[end] = true;
            end += 1;
        }
        let Some(before) = n.checked_sub(1).filter(|&b| !skip[b]) else { continue };
        let failing = all[before].2 == 429 || all[before].2 >= 500;
        if failing && prowlarr {
            if let Some(again) = skip.get_mut(end) {
                *again = true;
            }
        } else {
            skip[before] = true;
            // A search turned away at the end of the redirects it followed (Toloka's):
            // those too.
            let mut b = before;
            while b > 0 && !skip[b - 1] && (300..=399).contains(&all[b - 1].2) && all[b - 1].0 == "GET" {
                b -= 1;
                skip[b] = true;
            }
        }
    }
    let mut out = Vec::new();
    let mut after_login = false;
    for (n, &(method, uri, status)) in all.iter().enumerate() {
        if skip[n] {
            after_login |= is_form(method, uri);
            continue;
        }
        let was_after = std::mem::replace(&mut after_login, false);
        let times = if prowlarr && was_after && status >= 500 && method == "GET" {
            1 + dredgr_server::transport::RETRIES_5XX
        } else {
            1
        };
        out.extend((0..times).map(|_| format!("{method} {uri}")));
    }
    out
}

/// The site's requests of a step of Anidub's that count (EXPLAINED `native-login-first`):
/// its login is the front page (`GET /`, right before the form) and a form (`POST /index.php`),
/// redirects followed, so neither counts, nor the page a login's redirect lands on, nor the
/// request right before the front page of a login (a list turned away: no logout link), nor the
/// `GET /`s answered from 400 that end the step (a login whose front page failed, Prowlarr's after
/// the lists it turned away, dredgr's first). A search's form is part of it. With `prowlarr`, a
/// search (`GET /` or the form) answered 5xx right after a login, or a release page's GET,
/// counts as many times as dredgr asks it (EXPLAINED `native-5xx-asked-again`; Prowlarr asks a
/// release page once).
fn anidub_dance<'a>(upstream: impl Iterator<Item = (&'a str, &'a str, u16, &'a str)>, prowlarr: bool) -> Vec<String> {
    let mut all: Vec<_> = upstream.collect();
    while all.last().is_some_and(|&(m, u, status, _)| m == "GET" && u == "/" && status >= 400) {
        all.pop();
    }
    let is_form = |m: &str, uri: &str| m == "POST" && uri == "/index.php";
    let is_guest = |n: usize| {
        all.get(n).is_some_and(|&(m, u, ..)| m == "GET" && u == "/")
            && all.get(n + 1).is_some_and(|&(m, u, ..)| is_form(m, u))
    };
    // The front page and form of each login; the list it turned away, or, where Prowlarr logged
    // in again after a list answered 429 or 5xx (dredgr does not), the list it asked again then.
    let mut skip = vec![false; all.len()];
    for n in (0..all.len()).filter(|&n| is_guest(n)) {
        skip[n] = true;
        skip[n + 1] = true;
        let lands = usize::from((300..=399).contains(&all[n + 1].2));
        skip[n + 2..(n + 2 + lands).min(all.len())].fill(true);
        let failing = n > 0 && (all[n - 1].2 == 429 || all[n - 1].2 >= 500);
        match (n.checked_sub(1), failing && prowlarr) {
            (Some(_), true) => {
                if let Some(again) = skip.get_mut(n + 2 + lands) {
                    *again = true;
                }
            }
            (Some(before), false) => skip[before] = true,
            (None, _) => {}
        }
    }
    let mut out = Vec::new();
    let mut after_login = false;
    for (n, &(method, uri, status, body)) in all.iter().enumerate() {
        if skip[n] {
            after_login |= is_form(method, uri);
            continue;
        }
        let was_after = std::mem::replace(&mut after_login, false);
        let page = uri != "/" && !uri.starts_with("/index.php") && !uri.starts_with("/engine/download.php");
        let search = method == "GET" || uri == "/index.php?do=search";
        let times = if prowlarr && (was_after && search || page && method == "GET") && status >= 500 {
            1 + dredgr_server::transport::RETRIES_5XX
        } else {
            1
        };
        let body = if body.is_empty() { String::new() } else { format!(" {body}") };
        out.extend((0..times).map(|_| format!("{method} {uri}{body}")));
    }
    out
}

/// A JSON-RPC call's text without its `id`'s value (`"id": "0ba718c4"`).
fn without_call_id(body: &str) -> String {
    match body.rfind("\"id\": \"") {
        Some(i) => {
            let start = i + "\"id\": \"".len();
            let end = body[start..].find('"').map_or(body.len(), |e| start + e);
            format!("{}*{}", &body[..start], &body[end..])
        }
        None => body.to_string(),
    }
}

/// The site's requests of a step of Prowlarr's, as dredgr's would be (EXPLAINED
/// `torrentrss-shape-per-answer`): a Torrent RSS Feed's add fetches the feed to guess its shape,
/// then again for the test; dredgr reads the test's one fetch. That guess's fetch is not asked
/// again on a 5xx; dredgr's test, a search, asks a 5xx three times as every search.
fn their_upstream(t: &Tracker, step: &Step, s: &Value) -> Vec<Value> {
    let mut theirs = s["upstream"].as_array().cloned().unwrap_or_default();
    // GazelleGames' user data answered 5xx, which Prowlarr asks once and dredgr three times
    // as every request of a search (EXPLAINED `gazellegames-passkey`).
    if t.name == "gazellegames"
        && theirs.iter().any(|u| {
            u["uri"].as_str().is_some_and(|x| x.ends_with("request=quick_user"))
                && u["status"].as_u64().is_some_and(|c| c >= 500)
        })
    {
        return theirs
            .iter()
            .flat_map(|u| {
                if u["status"].as_u64().is_some_and(|c| c >= 500) {
                    vec![u.clone(); 1 + dredgr_server::transport::RETRIES_5XX as usize]
                } else {
                    vec![u.clone()]
                }
            })
            .collect();
    }
    if t.name != "torrentrss" || !matches!(step, Step::Add { .. } | Step::Retry | Step::ForceIfRefused) {
        return theirs;
    }
    if s["status"] == 201 && theirs.len() == 2 && theirs[0]["uri"] == theirs[1]["uri"] {
        theirs.remove(0);
    } else if let [only] = theirs.as_slice()
        && only["status"].as_u64().is_some_and(|c| c >= 500)
    {
        theirs = vec![only.clone(); 1 + dredgr_server::transport::RETRIES_5XX as usize];
    }
    theirs
}

/// The `message` of a JSON answer of the site, if it has one.
fn site_message(body: &str) -> Option<String> {
    serde_json::from_str::<Value>(body).ok()?.get("message")?.as_str().map(str::to_string)
}

/// The text form of a group's settings, by dredgr's names: the table has Prowlarr's schema
/// names, which differ only in case (PassThePopcorn's `aPIUser` is dredgr's `apiUser`, the name
/// Prowlarr stores).
pub(crate) fn settings(g: &Group, spec: &dredgr_native::Spec) -> Vec<(String, String)> {
    g.settings
        .iter()
        // None set (Torrent RSS's default size); `baseUrl` is the indexer's address, not a setting.
        .filter(|(k, v)| !v.is_null() && *k != "baseUrl")
        .map(|(k, v)| {
            let name = spec.settings.iter().find(|s| s.name.eq_ignore_ascii_case(k)).map_or(*k, |s| s.name);
            // A list (a multi-select's options, HDBits' codecs) as dredgr writes it: joined by
            // commas.
            let text = match v {
                Value::String(t) => t.clone(),
                Value::Array(list) => list
                    .iter()
                    .map(|x| x.as_str().map_or_else(|| x.to_string(), str::to_string))
                    .collect::<Vec<_>>()
                    .join(","),
                other => other.to_string(),
            };
            (name.to_string(), text)
        })
        .collect()
}

/// The spacing between requests to one host in the replays (Prowlarr's is 2 s): also how long
/// a finished search is shared, so an identical search waits out only this.
pub(crate) const SPACING: Duration = Duration::from_millis(5);

/// A data directory's store as a new one's, made once a phase and copied for each group, so no
/// group waits on the migrations' syncs. Named apart per call: both
/// phases' tests run at once in one `cargo test` process, and one's must not remove the other's.
pub(crate) async fn template_store() -> std::path::PathBuf {
    static MADE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("dredgr-replay-native-template-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dredgr_server::store::Store::open(&dir).expect("store").close().await;
    dir
}

/// A copy of the template's files in `to`, a new data directory.
fn copy_store(template: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).expect("data dir");
    for e in std::fs::read_dir(template).expect("template") {
        let e = e.expect("template entry");
        std::fs::copy(e.path(), to.join(e.file_name())).expect("copy the template");
    }
}

/// How many lanes of groups run at once: `REPLAY_THREADS` (16 unless set); `SERIAL=1` one.
fn replay_threads() -> usize {
    if std::env::var_os("SERIAL").is_some_and(|v| v == "1") {
        return 1;
    }
    std::env::var("REPLAY_THREADS").ok().and_then(|v| v.parse().ok()).unwrap_or(16).max(1)
}

/// dredgr's server in process for one group: a store of the group's own (a copy of the
/// phase's template, named after it and the group), the API building the indexer with short
/// spacing and no tracker spacing (replays only).
pub(crate) struct Ours {
    pub state: Arc<dredgr_server::api::State>,
    store: dredgr_server::store::Store,
    dir: std::path::PathBuf,
}

impl Ours {
    /// For group `name`, from the phase's `template` store; a tracker whose API is at another
    /// host (`proxy_port`: the site's proxy) reaches names through that proxy.
    pub(crate) async fn open(name: &str, template: &std::path::Path, proxy_port: Option<u16>) -> Ours {
        use dredgr_server::api::State;
        // Named after the phase's template, so the phases' groups never share a directory.
        let dir = template.with_file_name(format!(
            "{}-{name}",
            template.file_name().and_then(|f| f.to_str()).expect("template name")
        ));
        let _ = std::fs::remove_dir_all(&dir);
        copy_store(template, &dir);
        let store = dredgr_server::store::Store::open(&dir).expect("store");
        // No syncs: nothing here must outlast a power cut, and every group's syncs queue on one disk.
        store.call(|c| c.pragma_update(None, "synchronous", "OFF")).await.expect("synchronous=OFF");
        let system = dredgr_server::api::System {
            store: Some(store.clone()),
            saver: Some(dredgr_server::store::Saver::new(store.clone())),
            data_dir: dir.clone(),
            limits: dredgr_server::transport::Limits { spacing: SPACING, tracker_spacing: false, ..Default::default() },
            ..Default::default()
        };
        let berlin = dredgr_server::tz::LocalZone::from_tzif(
            "Europe/Berlin",
            &std::fs::read("/usr/share/zoneinfo/Europe/Berlin").expect("Europe/Berlin zone file"),
        )
        .expect("zone");
        let state = Arc::new(State {
            api_key: "k".into(),
            url_base: String::new(),
            deadline: Duration::from_secs(20).into(),
            config: dredgr_server::store::Current::new(dredgr_server::api::Snapshot { indexers: Default::default() }),
            hosts: Default::default(),
            zone: berlin,
            links: dredgr_server::links::LinkKey::from_bytes([7; dredgr_server::links::KEY_LEN]),
            system,
        });
        if let Some(port) = proxy_port {
            // Names reach the site through the proxy, as Prowlarr's through the mock's; its
            // certificate is the replay's own, not checked.
            let proxy = dredgr_server::proxy::Proxy {
                kind: dredgr_server::proxy::Kind::Http,
                host: "127.0.0.1".into(),
                port,
                username: String::new(),
                password: String::new(),
            };
            state.system.global_proxy.set(Some(dredgr_server::proxy::Global {
                proxy: Arc::new(proxy),
                bypass: Vec::new(),
                bypass_local: true,
            }));
            state.system.validation.set(dredgr_server::tls::Validation::Disabled);
        }
        Ours { state, store, dir }
    }

    /// A request to dredgr's API (its key sent): the status, `Retry-After` in seconds and the body.
    pub(crate) async fn send(&self, method: &str, uri: String, body: Option<Value>) -> (u16, Option<i64>, Vec<u8>) {
        let (status, retry_after, _, bytes) = self.send_located(method, uri, body).await;
        (status, retry_after, bytes)
    }

    /// [`Ours::send`], with the answer's `Location` too.
    pub(crate) async fn send_located(
        &self,
        method: &str,
        uri: String,
        body: Option<Value>,
    ) -> (u16, Option<i64>, Option<String>, Vec<u8>) {
        let (status, retry_after, location, _, bytes) = self.send_all(method, uri, body).await;
        (status, retry_after, location, bytes)
    }

    /// [`Ours::send_located`], with the answer's `Content-Type` too.
    pub(crate) async fn send_all(
        &self,
        method: &str,
        uri: String,
        body: Option<Value>,
    ) -> (u16, Option<i64>, Option<String>, Option<String>, Vec<u8>) {
        use http_body_util::BodyExt as _;
        let mut req = hyper::Request::builder()
            .method(method)
            .uri(&uri)
            .header("host", "localhost:9696")
            .header("x-api-key", "k");
        if body.is_some() {
            req = req.header("content-type", "application/json");
        }
        let bytes = body.map_or_else(Vec::new, |b| b.to_string().into_bytes());
        let req = req.body(http_body_util::Full::new(hyper::body::Bytes::from(bytes))).expect("request");
        let answer = dredgr_server::api::handle(Arc::clone(&self.state), req).await;
        let status = answer.status().as_u16();
        let retry_after: Option<i64> =
            answer.headers().get("retry-after").and_then(|v| v.to_str().ok()?.trim().parse().ok());
        let header = |name: &str| answer.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
        let (location, content_type) = (header("location"), header("content-type"));
        (
            status,
            retry_after,
            location,
            content_type,
            answer.into_body().collect().await.expect("body").to_bytes().to_vec(),
        )
    }

    /// The store closed and its directory removed.
    pub(crate) async fn close(self) {
        self.store.close().await;
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Whether a group of a [`SITE_ZONE_DATES`] tracker had dates, and whether any read apart.
#[derive(Clone, Copy, Default)]
struct ZoneDates {
    dated: bool,
    moved: bool,
}

/// dredgr's answer to one search step, its site's address put back as recorded.
pub(crate) struct Answer {
    /// `<tracker>/<group>/<step number>:<case>`.
    pub case: String,
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
}

/// `body` with what differs from run to run put back or masked: each sealed download link
/// (`?link=<token>`) as the site link it holds, with `base` (the mock's address, new each run)
/// in it as `theirs_base`; the wall-clock time a back-off answer names; and the random trace id
/// of a validation problem.
pub(crate) fn stable_body(
    body: &str,
    key: &dredgr_server::links::LinkKey,
    indexer: u32,
    base: &str,
    theirs_base: &str,
) -> String {
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(at) = rest.find("?link=") {
        let (head, tail) = rest.split_at(at + "?link=".len());
        out.push_str(head);
        let end = tail.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_')).unwrap_or(tail.len());
        let (token, after) = tail.split_at(end);
        match key.open(indexer, token) {
            Some(dredgr_server::links::SiteLink::Whole(link)) => {
                out.push_str(&format!("[whole]{}", link.replace(base, theirs_base)));
            }
            Some(dredgr_server::links::SiteLink::AfterBase(rest)) => {
                out.push_str(&format!("[after-base]{}", rest.replace(base, theirs_base)));
            }
            None => out.push_str(token),
        }
        rest = after;
    }
    out.push_str(rest);
    let masked = |text: String, from: &str, to: &str| -> String {
        let Some(start) = text.find(from).map(|i| i + from.len()) else { return text };
        let Some(len) = text[start..].find(to) else { return text };
        format!("{}[masked]{}", &text[..start], &text[start + len..])
    };
    let out = masked(out, "Indexer is disabled till ", " due to recent failures.");
    masked(out, "\"traceId\": \"", "\"")
}

/// Trackers that send a step's pages together (`Run::alongside`): the order those reach the
/// site changes from run to run, so [`take_sent`] keeps their requests sorted.
const SENT_TOGETHER: &[&str] = &["anilibria", "tamilmv"];

/// What `site` was asked since the last call, as step `step`'s requests in `sent`: ` <step>:<the
/// digest ([`crate::feeds::digest`]) of their text>` added, nothing when it was asked nothing.
/// The text holds each request's method and URI, its headers sorted and its body, in the order
/// they came (sorted for [`SENT_TOGETHER`]), with the site's address (new each run) written as
/// `site` and a JSON-RPC call's random id masked ([`without_call_id`]).
pub(crate) fn take_sent(site: &Site, t: &Tracker, step: usize, addr: &str, sent: &mut String) {
    let asked = std::mem::take(&mut *site.asked.lock().unwrap());
    if asked.is_empty() {
        return;
    }
    let mut requests: Vec<String> = asked
        .into_iter()
        .map(|mut a| {
            a.headers.sort();
            let headers: String = a.headers.iter().map(|(k, v)| format!("{k}: {v}\n")).collect();
            format!("{} {}\n{headers}\n{}\n", a.method, a.uri, without_call_id(&a.body))
        })
        .collect();
    if SENT_TOGETHER.contains(&t.name) {
        requests.sort();
    }
    let text = requests.concat().replace(addr, "site");
    sent.push_str(&format!(" {step}:{}", crate::feeds::digest(0, "", text.as_bytes())));
}

/// A group's requests ([`take_sent`]) as its line in the request list: none when it sent none.
pub(crate) fn sent_line(t: &Tracker, group: &str, sent: &str) -> Vec<(String, String)> {
    let steps = sent.trim_start();
    if steps.is_empty() { Vec::new() } else { vec![(format!("{}/{group}", t.name), steps.to_string())] }
}

/// One group through dredgr: the differences from Prowlarr's recording, its dates read in the
/// site's zone, its answers to the search steps and the requests each step sent
/// ([`take_sent`]).
async fn replay_group(
    t: &Tracker,
    table: &Group,
    rec: &Value,
    login_path: &str,
    phase: Phase,
    template: &std::path::Path,
) -> (Vec<String>, ZoneDates, Vec<Answer>, Vec<(String, String)>) {
    let site = Arc::new(Site::default());
    let theirs_base = rec["base"].as_str().expect("base").to_string();
    let (served, base) = serve_group(t, Arc::clone(&site), &theirs_base).await;
    let addr = served.addr.to_string();
    let (mut sent, mut sent_step) = (String::new(), 0);
    let name = format!("{}-{}", t.name, table.name);
    let ours_server = Ours::open(&name, template, t.api_host.then(|| served.addr.port())).await;
    let state = &ours_server.state;
    let send = |method: &'static str, uri: String, body: Option<Value>| ours_server.send(method, uri, body);
    let ask = |uri: String| send("GET", uri, None);
    let clock =
        dredgr_engine::date::Clock { now: dredgr_engine::date::Timestamp(0), zone: &crate::compare::CentralEurope };
    let clocked = phase == Phase::Clocked;
    if clocked {
        state.system.clock.set(dredgr_server::indexer::unix_now());
    }
    let mut diffs = Vec::new();
    let mut last_feed = String::new();
    let mut answers = Vec::new();
    let site_zone = SITE_ZONE_DATES.iter().find(|(tr, ..)| *tr == t.name);
    let mut zone_dates = ZoneDates::default();
    let mut last_query: Option<String> = None;
    // How far apart the `Retry-After`s may be: [`CLOCK_SLACK`], and the time Prowlarr's clock
    // ran on through the failed search the back-off began at (ImmortalSeed's 5 s spacing: three
    // 503s, a login and the request again, 29 s), dredgr's standing.
    let mut retry_slack = CLOCK_SLACK;
    let (mut their_logins, mut our_logins) = (0usize, 0usize);
    let mut ids: Option<(u64, u64)> = None;
    let mut refused_on_purpose = false;
    let steps = rec["steps"].as_array().expect("steps");
    assert_eq!(steps.len(), table.steps.len(), "{}: the golden is of another table", table.name);
    for (step_no, (step, s)) in table.steps.iter().zip(steps).enumerate() {
        let upstream = their_upstream(t, step, s);
        their_logins += upstream
            .iter()
            .filter(|u| {
                u["method"] == "POST" && u["uri"].as_str().is_some_and(|x| x.trim_start_matches('/') == login_path)
            })
            .count();
        take_sent(&site, t, sent_step, &addr, &mut sent);
        sent_step = step_no;
        let label = format!(
            "{}/{} {}{}",
            t.name,
            table.name,
            s["step"].as_str().unwrap_or(""),
            s["case"].as_str().map(|c| format!(":{c}")).unwrap_or_default()
        );
        // Steps Prowlarr never ran: after a forced add it refused too (Torrent RSS), a grab of an
        // item its last feed lacked.
        if s["skipped"] == true || s["missing"] == true {
            continue;
        }
        // The add of a tracker that keeps something by the clock asked when Prowlarr's was,
        // just before the group's first timed step (the clocked phase's clock runs ahead of the
        // real one).
        if matches!(step, Step::Add { .. })
            && ADD_AT_FIRST_TIMED_STEP.contains(&t.name)
            && let Some(at) = steps.iter().find_map(|x| x["at"].as_i64())
        {
            state.system.clock.set(at - 2);
        }
        // An add whose outcome differs on purpose: its requests are not compared.
        let mut declared_add = false;
        match step {
            Step::Site { site: model } => {
                *site.model.lock().unwrap() =
                    serde_json::from_str(&super::with_base(&model.to_string(), &base)).expect("site JSON");
                continue;
            }
            // Prowlarr saved the indexer at the add: no forced one (Torrent RSS's table).
            Step::ForceIfRefused if ids.is_some() => {
                // Or refused it once more where dredgr's add saved it (declared).
                assert!(
                    s["skipped"] == true
                        || DIFFERENT_ADDS.iter().any(|(tr, g, ..)| (*tr == "*" || *tr == t.name) && *g == table.name),
                    "{label}: Prowlarr forced an add dredgr had saved"
                );
                continue;
            }
            // dredgr saved the indexer at a forced add Prowlarr refused (EXPLAINED
            // `native-force-save`); the user's add once more is its test there.
            Step::Retry if ids.is_some() => {
                let (_, ours) = ids.expect("saved");
                let (status, _, answer) = send("POST", format!("/dredgr/v1/indexers/{ours}/test"), None).await;
                let answer: Value = serde_json::from_slice(&answer).expect("test answer");
                let (theirs_ok, ok) = (s["status"] == 201, status == 200 && answer["ok"] == true);
                if theirs_ok != ok {
                    diffs.push(format!("{label}: works: prowlarr {theirs_ok} | dredgr {ok}: {answer}"));
                }
                ids = Some((s["indexer_id"].as_u64().unwrap_or(0), ours));
            }
            Step::Add { .. } | Step::Retry | Step::ForceIfRefused => {
                let force = matches!(step, Step::Add { force: true } | Step::ForceIfRefused);
                let spec = dredgr_native::spec(t.name).expect("a native tracker");
                // A tracker without a site of its own (Torrent RSS) has the feed's full URL as its
                // address: the group's `baseUrl` setting.
                let address = match table.settings.iter().find(|(k, _)| *k == "baseUrl") {
                    Some((_, v)) if spec.links.is_empty() => super::with_base(v.as_str().expect("baseUrl text"), &base),
                    _ => base.clone(),
                };
                let body = serde_json::json!({"name": name, "kind": "native", "definition": t.name, "baseUrl": address,
                    "settings": settings(table, spec).into_iter().map(|(k, v)| serde_json::json!({"name": k, "value": super::with_base(&v, &base)})).collect::<Vec<_>>()});
                let (status, _, answer) = send(
                    "POST",
                    format!("/dredgr/v1/indexers{}", if force { "?forceSave=true" } else { "" }),
                    Some(body),
                )
                .await;
                let answer: Value = serde_json::from_slice(&answer).unwrap_or(Value::Null);
                let theirs = s["status"].as_u64().expect("status");
                let errors = s["errors"].as_array().cloned().unwrap_or_default();
                // A forced add Prowlarr tested first, refused for what its test found (no field
                // named) or saved, saved by dredgr untested (EXPLAINED `native-force-save`;
                // Nebulance's `add-none-force`: no setting required, Prowlarr's test asked).
                let forced_saved = force
                    && status == 201
                    && (theirs == 201
                        || theirs == 400
                            && errors.iter().all(|e| e["propertyName"].as_str().is_none_or(str::is_empty)));
                if let Some((_, _, want_theirs, want_ours, why)) =
                    DIFFERENT_ADDS.iter().find(|(tr, g, ..)| (*tr == "*" || *tr == t.name) && *g == table.name)
                {
                    declared_add = true;
                    refused_on_purpose = status != 201;
                    if (theirs, status) != (*want_theirs, *want_ours) {
                        diffs.push(format!("{label}: declared ({why}) but prowlarr {theirs} | dredgr {status}"));
                    }
                } else if forced_saved {
                    declared_add = true;
                } else if u64::from(status) != theirs {
                    diffs.push(format!("{label}: status: prowlarr {theirs} | dredgr {status}: {answer}"));
                } else if status == 400 {
                    let detail = answer["detail"].as_str().unwrap_or("").to_lowercase();
                    for e in &errors {
                        if let Some(field) = e["propertyName"].as_str().filter(|f| !f.is_empty())
                            && !detail.contains(&field.to_lowercase())
                        {
                            diffs.push(format!("{label}: Prowlarr names {field}, dredgr does not: {detail:?}"));
                        }
                    }
                    // The feed's refusal in Prowlarr's words (Torrent RSS), past its prefixes; not
                    // "Could not parse feed": that is Prowlarr's word for any failed fetch.
                    for e in errors.iter().filter_map(|e| e["errorMessage"].as_str()) {
                        if let Some(why) = e
                            .strip_prefix("Indexer feed is not supported: ")
                            .map(|w| w.trim_start_matches("Unable to parse indexer: "))
                            && !why.starts_with("Could not parse feed from")
                            && !DIFFERENT_REFUSALS.iter().any(|(tr, g, _)| *tr == t.name && *g == table.name)
                            && !detail.contains(&why.to_lowercase())
                        {
                            diffs.push(format!("{label}: Prowlarr refuses with {why:?}, dredgr does not: {detail:?}"));
                        }
                    }
                    let quoted: Vec<String> =
                        site.asked.lock().unwrap().iter().filter_map(|a| site_message(&a.answer)).collect();
                    for m in quoted.iter().filter(|m| {
                        errors.iter().any(|e| e["errorMessage"].as_str().is_some_and(|x| x.contains(m.as_str())))
                    }) {
                        if !detail.contains(&m.to_lowercase()) {
                            diffs.push(format!(
                                "{label}: Prowlarr quotes the site's {m:?}, dredgr does not: {detail:?}"
                            ));
                        }
                    }
                }
                if status == 201 {
                    ids = Some((s["indexer_id"].as_u64().unwrap_or(0), answer["id"].as_u64().expect("id")));
                }
                if force && status == 201 && !site.asked.lock().unwrap().is_empty() {
                    diffs.push(format!("{label}: an add with forceSave asked the site"));
                }
            }
            Step::Test => {
                let (_, ours) = ids.unwrap_or_else(|| panic!("{label}: a test before the add: {diffs:?}"));
                let (status, _, answer) = send("POST", format!("/dredgr/v1/indexers/{ours}/test"), None).await;
                let answer: Value = serde_json::from_slice(&answer).expect("test answer");
                let (theirs_ok, ok) = (s["status"] == 200, status == 200 && answer["ok"] == true);
                if theirs_ok != ok {
                    diffs.push(format!("{label}: works: prowlarr {theirs_ok} | dredgr {ok}: {answer}"));
                }
            }
            Step::Search { case, .. } => {
                let Some((theirs_id, ours_id)) = ids else {
                    // After an add dredgr refuses on purpose (DIFFERENT_ADDS), nothing to ask.
                    assert!(refused_on_purpose, "{label}: a search before the add: {diffs:?}");
                    continue;
                };
                let query = s["query"].as_str().expect("query").replace("{APIKEY}", "k").replacen(
                    &format!("/{theirs_id}/"),
                    &format!("/{ours_id}/"),
                    1,
                );
                // Prowlarr's searches were 6.1 s apart: one identical to the last would share its
                // result here unless it waits out the spacing too.
                if last_query.as_deref() == Some(query.as_str()) {
                    tokio::time::sleep(SPACING + Duration::from_millis(100)).await;
                }
                last_query = Some(query.clone());
                // Asked when Prowlarr was, by its clock, where the golden says when (relative
                // dates: IPTorrents' `2 hours ago`); compared to the second's slack then.
                let at = s["at"].as_i64();
                if let Some(at) = at {
                    state.system.clock.set(at);
                }
                let (status, retry_after, _, content_type, body) = ours_server.send_all("GET", query, None).await;
                let body = String::from_utf8(body).expect("UTF-8").replace(&base, &theirs_base);
                answers.push(Answer {
                    case: format!("{}/{}/{step_no}:{case}", t.name, table.name),
                    status,
                    content_type: content_type.unwrap_or_default(),
                    body: stable_body(&body, &state.links, ours_id as u32, &base, &theirs_base).into_bytes(),
                });
                if let Some((_, _, why)) = DIFFERENT.iter().find(|(g, c, _)| *g == table.name && c == case) {
                    assert_eq!(s["status"], 400, "{label}: declared ({why}) but Prowlarr answered {}", s["status"]);
                    continue;
                }
                if let Some((_, _, why)) = DIFFERENT_GROUPS.iter().find(|(tr, g, _)| *tr == t.name && *g == table.name)
                {
                    if s["status"] == 200 || status != 200 || feed_items(&body).is_empty() {
                        diffs.push(format!("{label}: declared ({why}) but prowlarr {} | dredgr {status}", s["status"]));
                    }
                    continue;
                }
                if let Some((_, _, _, theirs, ours, items, why)) =
                    DIFFERENT_STATUS.iter().find(|(tr, g, c, ..)| *tr == t.name && *g == table.name && c == case)
                {
                    let got = if status == 200 { feed_items(&body).len() } else { 0 };
                    if (s["status"].as_u64(), status, got) != (Some(u64::from(*theirs)), *ours, *items) {
                        diffs.push(format!(
                            "{label}: declared ({why}) but prowlarr {} | dredgr {status}, {got} items",
                            s["status"]
                        ));
                    }
                    continue;
                }
                if let Some(&(.., items, why)) =
                    ASKS_MORE.iter().find(|(tr, g, c, ..)| *tr == t.name && *g == table.name && c == case)
                {
                    let theirs: Vec<&str> = upstream.iter().map(|u| u["body"].as_str().unwrap_or("")).collect();
                    let ours: Vec<String> = site.asked.lock().unwrap().iter().map(|a| a.body.clone()).collect();
                    let got = if status == 200 { feed_items(&body).len() } else { 0 };
                    let theirs_items = s["items"].as_array().map_or(0, Vec::len);
                    if s["status"] != 200
                        || status != 200
                        || ours.len() <= theirs.len()
                        || !theirs.iter().zip(&ours).all(|(p, d)| p == d)
                        || got != items
                        || theirs_items >= items
                    {
                        diffs.push(format!("{label}: declared ({why}) but prowlarr {} asked {theirs:?}, {theirs_items} items | dredgr {status} asked {ours:?}, {got} items", s["status"]));
                    }
                    continue;
                }
                if let Some((.., why)) = FAILED_WHERE_PROWLARR_EMPTY
                    .iter()
                    .find(|(tr, g, c, _)| *tr == t.name && *g == table.name && c == case)
                {
                    if s["status"] != 200 || s["items"].as_array().is_some_and(|i| !i.is_empty()) || status == 200 {
                        diffs.push(format!("{label}: declared ({why}) but prowlarr {} | dredgr {status}", s["status"]));
                    }
                    break;
                }
                if let Some(&(.., kept, rest)) = LEFT_OUT_WHERE_PROWLARR_FAILS
                    .iter()
                    .find(|(tr, g, c, ..)| *tr == t.name && *g == table.name && c == case)
                {
                    let (_, _, health) = ask("/dredgr/v1/health/checks".into()).await;
                    let named = String::from_utf8_lossy(&health).contains("\"indexersLeavingRowsOut\"");
                    let got = feed_items(&body).len();
                    if s["status"] == 200 || status != 200 || got != kept || !named {
                        diffs.push(format!("{label}: declared (EXPLAINED rows-left-out: {kept} kept) but prowlarr {} | dredgr {status}, {got} items, health names it: {named}", s["status"]));
                    }
                    if rest {
                        break;
                    }
                    continue;
                }
                if u64::from(status) != s["status"].as_u64().expect("status") {
                    let items =
                        if status == 200 { format!(" ({} items)", feed_items(&body).len()) } else { String::new() };
                    diffs.push(format!(
                        "{label}: status: prowlarr {} | dredgr {status}{items}: {}",
                        s["status"],
                        body.chars().take(200).collect::<String>()
                    ));
                    continue;
                }
                let theirs_retry = their_retry_after(s);
                if retry_after.is_some() != theirs_retry.is_some()
                    || (clocked && theirs_retry.zip(retry_after).is_some_and(|(p, d)| (p - d).abs() > retry_slack))
                {
                    diffs.push(format!("{label}: Retry-After: prowlarr {theirs_retry:?} | dredgr {retry_after:?}"));
                }
                if s["status"] != 200 && !s["upstream"].as_array().is_none_or(Vec::is_empty) {
                    retry_slack = CLOCK_SLACK + (s["ms"].as_i64().unwrap_or(0) + 999) / 1000;
                }
                if status == 200 {
                    let mut theirs: Vec<Item> = s["items"]
                        .as_array()
                        .expect("items")
                        .iter()
                        .map(|i| {
                            i.as_object()
                                .expect("item")
                                .iter()
                                .map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string()))
                                .collect()
                        })
                        .collect();
                    let mut ours = feed_items(&body);
                    if let Some(&(_, fixed, zone, _)) = site_zone {
                        for item in &mut theirs {
                            let Some(p) =
                                item.get("pubDate").and_then(|d| dredgr_engine::date::parse_loose(d, &clock).ok())
                            else {
                                continue;
                            };
                            let wall = p.0 + i64::from(fixed);
                            let at = wall - i64::from(zone.offset_at(wall - i64::from(zone.offset_at(wall))));
                            zone_dates.dated = true;
                            zone_dates.moved |= at != p.0;
                            item.insert(
                                "pubDate".into(),
                                dredgr_server::torznab::pub_date(Timestamp(at), &dredgr_engine::date::UTC),
                            );
                        }
                    }
                    if let Some((.., why)) =
                        REORDERED.iter().find(|(tr, g, c, _)| *tr == t.name && *g == table.name && c == case)
                    {
                        let guids = |items: &[Item]| {
                            items.iter().map(|i| i.get("guid").cloned().unwrap_or_default()).collect::<Vec<_>>()
                        };
                        if guids(&theirs) == guids(&ours) {
                            diffs.push(format!("{label}: declared ({why}) but in the same order"));
                        }
                        let by_guid = |a: &Item, b: &Item| a.get("guid").cmp(&b.get("guid"));
                        theirs.sort_by(by_guid);
                        ours.sort_by(by_guid);
                    }
                    if let Some((.., gone, why)) =
                        FEWER_ITEMS.iter().find(|(tr, g, c, ..)| *tr == t.name && *g == table.name && c == case)
                    {
                        if gone.iter().any(|&n| n >= theirs.len()) || ours.len() + gone.len() != theirs.len() {
                            diffs.push(format!(
                                "{label}: declared ({why}) but prowlarr {} | dredgr {} items",
                                theirs.len(),
                                ours.len()
                            ));
                        }
                        let len = theirs.len();
                        for &n in gone.iter().rev().filter(|&&n| n < len) {
                            theirs.remove(n);
                        }
                    }
                    let more = MORE_ITEMS.iter().find(|(tr, g, c, ..)| *tr == t.name && *g == table.name && c == case);
                    let more = more.or_else(|| {
                        MORE_ITEMS_B.iter().find(|(tr, g, c, ..)| *tr == t.name && *g == table.name && c == case)
                    });
                    if let Some((.., n, why)) = more {
                        if ours.len() != *n || theirs.len() >= *n {
                            diffs.push(format!(
                                "{label}: declared ({why}) but prowlarr {} | dredgr {} items",
                                theirs.len(),
                                ours.len()
                            ));
                        }
                    } else if let Some(&(.., at, why)) =
                        MORE_ITEM_AT.iter().find(|(tr, g, c, ..)| *tr == t.name && *g == table.name && c == case)
                    {
                        if ours.len() != theirs.len() + 1 {
                            diffs.push(format!(
                                "{label}: declared ({why}) but prowlarr {} | dredgr {} items",
                                theirs.len(),
                                ours.len()
                            ));
                        } else {
                            ours.remove(at);
                        }
                    } else if theirs.len() != ours.len() {
                        diffs.push(format!("{label}: items: prowlarr {} | dredgr {}", theirs.len(), ours.len()));
                    }
                    // Prowlarr read a relative date after its last request, each 2 s after the one
                    // before (a redirect's: `redirect-page`), or a date it lacked as the search's end
                    // (M-Team's, its first request waiting out the 5 s spacing: the step's `ms`).
                    let waited = s["ms"].as_i64().unwrap_or(0) / 1000;
                    let slack =
                        if at.is_some() { AT_SLACK + (3 * (upstream.len().max(1) as i64 - 1)).max(waited) } else { 0 };
                    let declared =
                        DIFFERENT_FIELDS.iter().find(|(tr, g, c, ..)| *tr == t.name && *g == table.name && c == case);
                    let mut seen_declared = false;
                    for (n, (p, d)) in theirs.iter().zip(&ours).enumerate() {
                        for (k, what) in diff_items(p, d, &clock, slack) {
                            if declared.is_some_and(|(_, _, _, fields, _)| fields.contains(&k.as_str())) {
                                seen_declared = true;
                                continue;
                            }
                            diffs.push(format!(
                                "{label}: item {n} ({}): {k}: {what}",
                                p.get("title").map_or("", String::as_str)
                            ));
                        }
                    }
                    if let Some((.., why)) = declared.filter(|_| !seen_declared) {
                        diffs.push(format!("{label}: declared ({why}) but equal"));
                    }
                    last_feed = body;
                }
            }
            Step::Caps => {
                let (_, ours_id) = ids.unwrap_or_else(|| panic!("{label}: caps before the add: {diffs:?}"));
                let (status, retry_after, body) = ask(format!("/{ours_id}/api?t=caps&apikey=k")).await;
                let ours = String::from_utf8(body).expect("UTF-8").replace(
                    &format!("<server title=\"{}\" />", dredgr_server::torznab::SERVER_TITLE),
                    "<server title=\"Prowlarr\" />",
                );
                let theirs_retry = their_retry_after(s);
                if u64::from(status) != s["status"].as_u64().expect("status") {
                    diffs.push(format!("{label}: status: prowlarr {} | dredgr {status}", s["status"]));
                } else if status != 200 {
                    // In back-off: "disabled till <time>", the time each side's own.
                    if theirs_retry.is_none()
                        || retry_after.is_none()
                        || theirs_retry.zip(retry_after).is_some_and(|(p, d)| (p - d).abs() > retry_slack)
                    {
                        diffs.push(format!("{label}: Retry-After: prowlarr {theirs_retry:?} | dredgr {retry_after:?}"));
                    }
                    if !ours.contains(&format!("code=\"{status}\"")) || !ours.contains("due to recent failures") {
                        diffs.push(format!("{label}: not Prowlarr's back-off document: {ours}"));
                    }
                } else if let Err(first) = if t.name == "rutracker" {
                    // EXPLAINED `rutracker-categories-2026-11`.
                    crate::corpus::caps_compare(
                        &rutracker_caps(s["body"].as_str().expect("caps body")),
                        &rutracker_caps(&ours),
                    )
                } else if t.name == "gazellegames" {
                    // EXPLAINED `gazellegames-switch-2`.
                    crate::corpus::caps_compare(
                        &gazellegames_caps(s["body"].as_str().expect("caps body")),
                        &gazellegames_caps(&ours),
                    )
                } else {
                    crate::corpus::caps_compare(s["body"].as_str().expect("caps body"), &ours)
                } {
                    diffs.push(format!("{label}: {first}"));
                }
            }
            Step::Grab { item } => {
                let links = super::links(&last_feed);
                let link = links.get(*item).unwrap_or_else(|| panic!("{label}: no item {item} in dredgr's last feed"));
                // A link Prowlarr's server does not serve, kept as written: declared, with
                // what dredgr's grab of the item must answer.
                if let Some(theirs) = s["link"].as_str() {
                    let path = link
                        .split_once("://")
                        .and_then(|(_, rest)| rest.split_once('/'))
                        .map(|(_, p)| format!("/{p}"))
                        .expect("a link with a path");
                    let (status, ..) = ask(path).await;
                    match DIFFERENT_LINKS.iter().find(|(tr, g, ..)| *tr == t.name && *g == table.name) {
                        Some((.., link, ours, why)) if (theirs, status) != (*link, *ours) => diffs.push(format!(
                            "{label}: declared ({why}) but prowlarr links {theirs:?} | dredgr's grab {status}"
                        )),
                        Some(_) => {}
                        None => diffs.push(format!(
                            "{label}: prowlarr links {theirs:?}, not a link its server serves | dredgr's grab {status}"
                        )),
                    }
                    continue;
                }
                let path = link
                    .split_once("://")
                    .and_then(|(_, rest)| rest.split_once('/'))
                    .map(|(_, p)| format!("/{p}"))
                    .expect("a link with a path");
                let (status, retry_after, body) = ask(path).await;
                if let Some((.., theirs, ours, why)) = DIFFERENT_GRABS.iter().find(|(tr, g, theirs, ..)| {
                    *tr == t.name && *g == table.name && s["status"].as_u64() == Some(*theirs)
                }) {
                    if (s["status"].as_u64(), status) != (Some(*theirs), *ours) {
                        diffs.push(format!("{label}: declared ({why}) but prowlarr {} | dredgr {status}", s["status"]));
                    }
                    break;
                }
                let theirs_retry = their_retry_after(s);
                // A file gone at the site: Prowlarr's 410, dredgr's 404 (EXPLAINED `grab-gone-404`).
                let gone_declared = s["status"] == 410 && status == 404;
                // A magnet handed out in a back-off: nothing asked, nothing more to compare.
                let magnet_in_backoff =
                    s["status"] == 429 && status == 301 && MAGNET_GRABS_IN_BACKOFF.iter().any(|(tr, _)| *tr == t.name);
                if magnet_in_backoff {
                } else if u64::from(status) != s["status"].as_u64().expect("status") && !gone_declared {
                    diffs.push(format!(
                        "{label}: status: prowlarr {} | dredgr {status}: {}",
                        s["status"],
                        String::from_utf8_lossy(&body).chars().take(200).collect::<String>()
                    ));
                } else if retry_after.is_some() != theirs_retry.is_some()
                    || theirs_retry.zip(retry_after).is_some_and(|(p, d)| (p - d).abs() > retry_slack)
                {
                    diffs.push(format!("{label}: Retry-After: prowlarr {theirs_retry:?} | dredgr {retry_after:?}"));
                } else if status == 200 {
                    let theirs = std::fs::read(super::golden_dir().join(s["body_file"].as_str().expect("body_file")))
                        .expect("grabbed file");
                    if theirs != body {
                        diffs.push(format!(
                            "{label}: the file differs ({} against {} bytes)",
                            theirs.len(),
                            body.len()
                        ));
                    }
                }
            }
            // What Prowlarr's database keeps of the session: the import's to read (
            // `avistaz::tests::the_token_is_kept_in_the_stored_settings`); dredgr's own session is
            // the token its requests carry, compared with every step's.
            Step::Stored => {}
            Step::Past => {
                let (_, ours) = ids.unwrap_or_else(|| panic!("{label}: past a back-off before the add: {diffs:?}"));
                let ix = state.indexer(ours as u32).expect("the indexer");
                let moved = match ix.disabled(state.now_ms()) {
                    Some((_, until)) => {
                        state.system.clock.set(until + 3);
                        true
                    }
                    None => false,
                };
                if s["moved"].as_bool() != Some(moved) {
                    diffs.push(format!("{label}: in back-off: prowlarr {} | dredgr {moved}", s["moved"]));
                }
            }
        }
        // The back-off after the step: whether the indexer is in one, and how long the one it
        // got at its last failure is.
        if let (true, Some((_, ours)), Some(theirs)) = (clocked, ids, s.get("indexer_status")) {
            let st = state.indexer(ours as u32).expect("the indexer").status(state.now_ms());
            let ours_backoff = st.disabled_until.zip(st.last_failure.as_ref().map(|l| l.0)).map(|(u, f)| u - f);
            let theirs_backoff = theirs["backoff_s"].as_i64().filter(|_| theirs["disabled"] == true);
            let near = theirs_backoff.zip(ours_backoff).is_none_or(|(p, d)| (p - d).abs() <= CLOCK_SLACK);
            if theirs_backoff.is_some() != ours_backoff.is_some() || !near {
                diffs.push(format!(
                    "{label}: back-off after it (s): prowlarr {theirs_backoff:?} | dredgr {ours_backoff:?}"
                ));
            }
        }
        let asked = site.asked.lock().unwrap().clone();
        let step_logins =
            asked.iter().filter(|a| a.method == "POST" && a.uri.trim_start_matches('/') == login_path).count();
        let grab_login =
            matches!(step, Step::Grab { .. }) && GRAB_LOGINS.iter().any(|(tr, g, _)| *tr == t.name && *g == table.name);
        our_logins += if grab_login { step_logins.saturating_sub(1) } else { step_logins };
        // Whether the site's answer says the session is not its own: `"bad credentials"`, or a
        // group named `wrong-creds` (Gazelle's two signs; Prowlarr's from its recorded body).
        let bad_credentials =
            |answer: &str| answer.contains("\"bad credentials\"") || answer.contains("\"groupName\":\"wrong-creds\"");
        let their_answer = |u: &Value| {
            u["body_file"]
                .as_str()
                .and_then(|f| std::fs::read(super::golden_dir().join(f)).ok())
                .is_some_and(|b| bad_credentials(&String::from_utf8_lossy(&b)))
        };
        let theirs = searches(
            upstream.iter().map(|u| {
                (
                    u["method"].as_str().unwrap_or(""),
                    u["uri"].as_str().unwrap_or(""),
                    u["headers"]
                        .as_array()
                        .and_then(|h| h.iter().find(|kv| kv[0] == "authorization"))
                        .and_then(|kv| kv[1].as_str()),
                    u["status"].as_u64().unwrap_or(0) as u16,
                    u["body"].as_str().unwrap_or(""),
                    their_answer(u),
                )
            }),
            login_path,
            true,
            matches!(
                t.name,
                "libble"
                    | "hdtorrents"
                    | "speedcd"
                    | "xspeeds"
                    | "torrentbytes"
                    | "revolutiontt"
                    | "norbits"
                    | "immortalseed"
                    | "pretome"
                    | "uniotaku"
            ),
            t.name != "uniotaku",
        );
        let ours = searches(
            asked.iter().map(|a| {
                (
                    a.method.as_str(),
                    a.uri.as_str(),
                    a.headers.iter().find(|(k, _)| k == "authorization").map(|(_, v)| v.as_str()),
                    a.status,
                    a.body.as_str(),
                    bad_credentials(&a.answer),
                )
            }),
            login_path,
            false,
            matches!(
                t.name,
                "libble"
                    | "hdtorrents"
                    | "speedcd"
                    | "xspeeds"
                    | "torrentbytes"
                    | "revolutiontt"
                    | "norbits"
                    | "immortalseed"
                    | "pretome"
                    | "uniotaku"
            ),
            t.name != "uniotaku",
        );
        // BakaBT's login is a page and a form, its redirects followed.
        let (theirs, ours) = if t.name == "bakabt" {
            (
                login_dance(
                    upstream.iter().map(|u| {
                        (
                            u["method"].as_str().unwrap_or(""),
                            u["uri"].as_str().unwrap_or(""),
                            u["status"].as_u64().unwrap_or(0) as u16,
                        )
                    }),
                    login_path,
                    true,
                ),
                login_dance(asked.iter().map(|a| (a.method.as_str(), a.uri.as_str(), a.status)), login_path, false),
            )
        } else {
            (theirs, ours)
        };
        // Shazbat's login is a form whose redirects are followed.
        let (theirs, ours) = if t.name == "shazbat" {
            (
                form_dance(
                    "/login",
                    shazbat_tabs(upstream.iter().map(|u| {
                        (
                            u["method"].as_str().unwrap_or(""),
                            u["uri"].as_str().unwrap_or(""),
                            u["status"].as_u64().unwrap_or(0) as u16,
                        )
                    }))
                    .into_iter(),
                    true,
                ),
                form_dance("/login", asked.iter().map(|a| (a.method.as_str(), a.uri.as_str(), a.status)), false),
            )
        } else {
            (theirs, ours)
        };
        // Toloka's login is a form whose redirects are followed.
        let (theirs, ours) = if t.name == "toloka" {
            (
                form_dance(
                    "/login.php",
                    upstream.iter().map(|u| {
                        (
                            u["method"].as_str().unwrap_or(""),
                            u["uri"].as_str().unwrap_or(""),
                            u["status"].as_u64().unwrap_or(0) as u16,
                        )
                    }),
                    true,
                ),
                form_dance("/login.php", asked.iter().map(|a| (a.method.as_str(), a.uri.as_str(), a.status)), false),
            )
        } else {
            (theirs, ours)
        };
        // RuTracker's login is a form whose redirects are followed.
        let (theirs, ours) = if t.name == "rutracker" {
            (
                rutracker_dance(
                    upstream.iter().map(|u| {
                        (
                            u["method"].as_str().unwrap_or(""),
                            u["uri"].as_str().unwrap_or(""),
                            u["status"].as_u64().unwrap_or(0) as u16,
                        )
                    }),
                    true,
                ),
                rutracker_dance(asked.iter().map(|a| (a.method.as_str(), a.uri.as_str(), a.status)), false),
            )
        } else {
            (theirs, ours)
        };
        // RuTracker's forums as the site has them now (EXPLAINED `rutracker-categories-2026-11`).
        let (theirs, ours) =
            if t.name == "rutracker" { (rutracker_forums(&theirs), rutracker_forums(&ours)) } else { (theirs, ours) };
        // GazelleGames' platforms as the site has them now (EXPLAINED `gazellegames-switch-2`).
        let (theirs, ours) = if t.name == "gazellegames" {
            (gazellegames_platforms(&theirs), gazellegames_platforms(&ours))
        } else {
            (theirs, ours)
        };
        // Anidub's login is the front page and a form.
        let (theirs, ours) = if t.name == "anidub" {
            (
                anidub_dance(
                    upstream.iter().map(|u| {
                        (
                            u["method"].as_str().unwrap_or(""),
                            u["uri"].as_str().unwrap_or(""),
                            u["status"].as_u64().unwrap_or(0) as u16,
                            u["body"].as_str().unwrap_or(""),
                        )
                    }),
                    true,
                ),
                anidub_dance(
                    asked.iter().map(|a| (a.method.as_str(), a.uri.as_str(), a.status, a.body.as_str())),
                    false,
                ),
            )
        } else {
            (theirs, ours)
        };
        if theirs != ours && !declared_add {
            diffs.push(format!("{label}: the site's requests:\n    prowlarr {theirs:?}\n    dredgr   {ours:?}"));
        }
        // The request headers that are the tracker's protocol (IPTorrents' cookie and agent) on
        // every request as Prowlarr sent them; a user agent only as the setting's or not.
        if !t.request_headers.is_empty() && !declared_add {
            let agent =
                table.settings.iter().find(|(k, _)| *k == "userAgent").and_then(|(_, v)| v.as_str()).map(str::trim);
            let shape = |uri: &str, headers: &mut dyn Iterator<Item = (&str, &str)>| -> String {
                let mut h: Vec<String> = headers
                    .filter(|(k, _)| t.request_headers.contains(k))
                    .map(|(k, v)| {
                        if k == "user-agent" {
                            format!("{k}: {}", if Some(v.trim()) == agent { "the setting" } else { "its own" })
                        } else {
                            format!("{k}: {v}")
                        }
                    })
                    .collect();
                h.sort();
                format!("{uri} {h:?}")
            };
            let theirs_h: Vec<String> = upstream
                .iter()
                .map(|u| {
                    shape(
                        u["uri"].as_str().unwrap_or(""),
                        &mut u["headers"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|kv| (kv[0].as_str().unwrap_or(""), kv[1].as_str().unwrap_or(""))),
                    )
                })
                .collect();
            let ours_h: Vec<String> = asked
                .iter()
                .map(|a| shape(&a.uri, &mut a.headers.iter().map(|(k, v)| (k.as_str(), v.as_str()))))
                .collect();
            if theirs_h != ours_h {
                diffs.push(format!(
                    "{label}: the requests' headers:\n    prowlarr {theirs_h:?}\n    dredgr   {ours_h:?}"
                ));
            }
        }
        let to_login = |method: &str, uri: &str| method == "POST" && uri.trim_start_matches('/') == login_path;
        for a in asked.iter().filter(|a| to_login(&a.method, &a.uri)) {
            let want = upstream
                .iter()
                .chain(steps.iter().flat_map(|s| s["upstream"].as_array().into_iter().flatten()))
                .find(|u| to_login(u["method"].as_str().unwrap_or(""), u["uri"].as_str().unwrap_or("")))
                .map(|u| (u["body"].as_str().unwrap_or(""), u["headers"].clone()));
            if let Some((body, _)) = &want
                && *body != a.body
            {
                diffs.push(format!("{label}: the login's form: prowlarr {body:?} | dredgr {:?}", a.body));
            }
            // Its `Accept` as Prowlarr's login sent it (Gazelle's JSON; Libble's none), JSON
            // where no login of Prowlarr's was recorded.
            let their_accept = want.as_ref().map_or(Some("application/json".to_string()), |(_, h)| {
                h.as_array()
                    .into_iter()
                    .flatten()
                    .find(|kv| kv[0] == "accept")
                    .and_then(|kv| kv[1].as_str())
                    .map(str::to_string)
            });
            let our_accept = a.headers.iter().find(|(k, _)| k == "accept").map(|(_, v)| v.to_string());
            if our_accept != their_accept {
                diffs.push(format!("{label}: the login's Accept: prowlarr {their_accept:?} | dredgr {our_accept:?}"));
            }
        }
        // A download carries the token and asks for JSON where Prowlarr's did (AnimeZ), and
        // neither elsewhere (AvistaZ); PassThePopcorn's requests, searches too, carry the key's
        // headers as Prowlarr's.
        let file_headers = |headers: &mut dyn Iterator<Item = (&str, &str)>| {
            let mut h: Vec<(String, String)> = headers
                .filter(|(k, _)| matches!(*k, "authorization" | "accept" | "apiuser" | "apikey"))
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            h.sort();
            h
        };
        let theirs_files: Vec<Vec<(String, String)>> = upstream
            .iter()
            .filter(|u| !u["uri"].as_str().unwrap_or("").contains("/api/"))
            .map(|u| {
                file_headers(
                    &mut u["headers"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|kv| (kv[0].as_str().unwrap_or(""), kv[1].as_str().unwrap_or(""))),
                )
            })
            .collect();
        let ours_files: Vec<Vec<(String, String)>> = asked
            .iter()
            .filter(|a| !a.uri.contains("/api/"))
            .map(|a| file_headers(&mut a.headers.iter().map(|(k, v)| (k.as_str(), v.as_str()))))
            .collect();
        let shape = |files: &[Vec<(String, String)>]| -> Vec<Vec<String>> {
            files
                .iter()
                .map(|h| {
                    h.iter()
                        .map(|(k, v)| {
                            if k == "authorization" {
                                format!("{k}: {}", if v.trim() == "Bearer" { "bare" } else { "token" })
                            } else {
                                format!("{k}: {v}")
                            }
                        })
                        .collect()
                })
                .collect()
        };
        if !theirs_files.is_empty()
            && !ours_files.is_empty()
            && shape(&theirs_files).last() != shape(&ours_files).last()
        {
            diffs.push(format!(
                "{label}: a download's headers: prowlarr {:?} | dredgr {:?}",
                shape(&theirs_files),
                shape(&ours_files)
            ));
        }
    }
    if our_logins > their_logins {
        diffs.push(format!("{}/{}: dredgr logged in {our_logins} times, Prowlarr {their_logins}", t.name, table.name));
    }
    ours_server.close().await;
    take_sent(&site, t, sent_step, &addr, &mut sent);
    (diffs, zone_dates, answers, sent_line(t, table.name, &sent))
}

/// Held by an AnimeBytes lane for its whole run: one at a time in the process, so the kept
/// answers each of its groups starts by forgetting are its own.
static ANIMEBYTES_LANE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Every group of one phase of every tracker through dredgr's server: the differences beyond
/// the declared ones (in the trackers' and groups' order), and how many groups ran.
///
/// The groups run side by side ([`replay_threads`] lanes at once): each is its own site (a port
/// of its own while the group runs, closed after it), store, server state and clock. AnimeBytes'
/// groups share one lane, one after another: its kept answers are the process's, dropped by the
/// clock of whoever searches, and a group must not get another's, not even one of a group
/// before it on the same port, or of the other phase's lane where both phases share a process
/// (`cargo test`): [`ANIMEBYTES_LANE`].
async fn replay_phase(phase: Phase) -> (usize, Vec<String>, Vec<Answer>, Vec<(String, String)>) {
    type Lane = Vec<(&'static Tracker, Group, Value, &'static str)>;
    let mut lanes: Vec<Lane> = Vec::new();
    let mut groups = 0;
    // `REPLAY_ONLY=<tracker>` replays that tracker alone.
    let only = std::env::var("REPLAY_ONLY").ok();
    for t in super::TRACKERS.iter().filter(|t| {
        super::golden_dir().join(format!("{}.json", phase.stem(t))).exists()
            && only.as_deref().is_none_or(|o| o == t.name)
    }) {
        let doc = golden(t, phase);
        let table = super::stored_groups(&super::golden_dir(), &phase.stem(t));
        assert_eq!(
            doc["digest"],
            super::digest_of(t, phase, &table).as_str(),
            "{}: the golden's table is not the one it was recorded from: `cargo xt compare native {}`",
            t.name,
            t.name
        );
        // What the API says of the tracker (`/definitions`) is what this golden shows: the
        // Prowlarr it was compared with, the differences declared in EXPLAINED.
        let spec =
            dredgr_native::spec(t.name).unwrap_or_else(|| panic!("{}: not a native tracker of dredgr's", t.name));
        assert_eq!(spec.compared_with, rig::pin("PROWLARR_VERSION"), "{}: compared_with", t.name);
        let explained = std::fs::read_to_string(rig::root().join("verify/EXPLAINED.toml")).expect("EXPLAINED.toml");
        for d in spec.declared {
            assert!(explained.contains(&format!("what = \"{d}: ")), "{}: {d} is not in verify/EXPLAINED.toml", t.name);
        }
        if LEFT_OUT_WHERE_PROWLARR_FAILS.iter().any(|(tr, ..)| *tr == t.name) {
            assert!(
                spec.declared.contains(&"rows-left-out"),
                "{}: leaves torrents out but does not declare `rows-left-out`",
                t.name
            );
        }
        let login_path = match t.name {
            "gazellegames" => "-",
            "myanonamouse" => "-",
            "headphones" => "-",
            "nzbindex" => "-",
            "shazbat" => "login",
            "torrentscsv" => "-",
            "knaben" => "-",
            "torrentpotato" => "-",
            "toloka" => "login.php",
            "rutracker" => "forum/login.php",
            "anidub" => "index.php",
            "subsplease" => "-",
            "anidex" => "-",
            "bakabt" => "login.php",
            "avistaz" | "cinemaz" | "privatehd" | "exoticaz" | "animez" => "api/v1/jackett/auth",
            "greatposterwall" | "secretcinema" | "dicmusic" | "brokenstones" | "desigaane" | "alpharatio"
            | "libble" | "hdtorrents" => "login.php",
            "speedcd" => "checkpoint/API|checkpoint/",
            // The landing page, then the form (a GET of the first is the login's page).
            "xspeeds" | "revolutiontt" => "login.php|takelogin.php",
            // The form alone.
            "torrentbytes" => "takelogin.php",
            // The JSON login, and where `login-redirect` sends it.
            "speedapp" | "retroflix" => "api/login|api/login2",
            // The home page (the empty path), the login page, then the form.
            "norbits" => "|login.php|takelogin.php",
            // The form alone, its redirects followed.
            "immortalseed" => "takelogin.php",
            // The login page (its cookies), then the form, its redirects followed.
            "pretome" => "login.php|takelogin.php",
            // The form (and the login page Prowlarr reaches by following a search's redirect).
            "uniotaku" => "account-login.php",
            // No login: a path no request has.
            "ptp" | "btn" | "hdbits" | "beyondhd" | "filelist" | "iptorrents" | "torrentday" | "animebytes"
            | "torrentrss" | "nebulance" | "mteamtp" | "redacted" | "orpheus" | "bithdtv" | "pixelhd" | "scenehd"
            | "torrentsyndikat" => "-",
            other => panic!("{other}: its login path"),
        };
        groups += table.len();
        let recs = doc["groups"].as_array().expect("groups");
        let jobs = table.into_iter().map(|g| {
            let rec = recs
                .iter()
                .find(|r| r["name"] == g.name)
                .unwrap_or_else(|| panic!("{}: no group {} in the golden", t.name, g.name))
                .clone();
            (t, g, rec, login_path)
        });
        if t.name == "animebytes" {
            lanes.push(jobs.collect());
        } else {
            lanes.extend(jobs.map(|j| vec![j]));
        }
    }
    let template = Arc::new(template_store().await);
    let gate = Arc::new(tokio::sync::Semaphore::new(replay_threads()));
    let runs: Vec<_> = lanes
        .into_iter()
        .map(|lane| {
            let (gate, template) = (Arc::clone(&gate), Arc::clone(&template));
            tokio::spawn(async move {
                let _turn = gate.acquire_owned().await.expect("gate");
                let _alone = if lane.first().is_some_and(|(t, ..)| t.name == "animebytes") {
                    Some(ANIMEBYTES_LANE.lock().await)
                } else {
                    None
                };
                let mut diffs = Vec::new();
                let mut dates = Vec::new();
                let (mut answers, mut sent) = (Vec::new(), Vec::new());
                for (t, g, rec, login_path) in &lane {
                    if t.name == "animebytes" {
                        dredgr_native::animebytes::forget_kept();
                    }
                    let (group_diffs, zone_dates, group_answers, group_sent) =
                        replay_group(t, g, rec, login_path, phase, &template).await;
                    diffs.extend(group_diffs);
                    answers.extend(group_answers);
                    sent.extend(group_sent);
                    dates.push((t.name.to_string(), zone_dates));
                }
                (diffs, dates, answers, sent)
            })
        })
        .collect();
    let mut diffs = Vec::new();
    let (mut answers, mut sent) = (Vec::new(), Vec::new());
    let mut zone_dates: std::collections::BTreeMap<String, ZoneDates> = std::collections::BTreeMap::new();
    for run in runs {
        let (run_diffs, dates, run_answers, run_sent) =
            run.await.unwrap_or_else(|e| std::panic::resume_unwind(e.into_panic()));
        diffs.extend(run_diffs);
        answers.extend(run_answers);
        sent.extend(run_sent);
        for (tracker, d) in dates {
            let seen = zone_dates.entry(tracker).or_default();
            seen.dated |= d.dated;
            seen.moved |= d.moved;
        }
    }
    for (tracker, .., why) in SITE_ZONE_DATES {
        if phase == Phase::Cases && zone_dates.get(*tracker).is_some_and(|d| d.dated && !d.moved) {
            diffs.push(format!("{tracker}: declared ({why}) but every date read alike"));
        }
    }
    let _ = std::fs::remove_dir_all(&*template);
    (groups, diffs, answers, sent)
}

/// The phase's answers and the requests its steps sent, checked against their lists
/// ([`crate::feeds`]), what differs added to `diffs`; nothing when only one tracker was replayed
/// (`REPLAY_ONLY`).
fn check_answers(list: &'static str, answers: Vec<Answer>, sent: Vec<(String, String)>, diffs: &mut Vec<String>) {
    if std::env::var_os("REPLAY_ONLY").is_some() {
        return;
    }
    let mut out = crate::feeds::Answers::new(list);
    for a in answers {
        out.add(&a.case, a.status, &a.content_type, &a.body);
    }
    let mut requests = crate::feeds::Answers::requests(list);
    for (case, text) in sent {
        requests.add_line(&case, text);
    }
    let replay_passed = diffs.is_empty();
    diffs.extend(out.check(replay_passed));
    diffs.extend(requests.check(replay_passed));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_group_answers_as_prowlarr() {
    let (groups, mut diffs, answers, sent) = replay_phase(Phase::Cases).await;
    assert!(groups >= 80 || std::env::var_os("REPLAY_ONLY").is_some(), "{groups}");
    check_answers("native", answers, sent, &mut diffs);
    assert!(diffs.is_empty(), "{} differences from Prowlarr:\n{}", diffs.len(), diffs.join("\n"));
}

/// The clocked groups on dredgr's request-path clock, moved past each back-off as
/// Prowlarr's was: the same answers, `Retry-After` values and back-offs (within
/// [`CLOCK_SLACK`]), the same requests to the site.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clocked_groups_answer_as_prowlarr() {
    let (groups, mut diffs, answers, sent) = replay_phase(Phase::Clocked).await;
    assert!(groups >= 8 || std::env::var_os("REPLAY_ONLY").is_some(), "{groups}");
    check_answers("native-clocked", answers, sent, &mut diffs);
    assert!(diffs.is_empty(), "{} differences from Prowlarr:\n{}", diffs.len(), diffs.join("\n"));
}
