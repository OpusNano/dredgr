//! The Jackett goldens replayed through dredgr's server in process, and compared with the
//! Prowlarr golden of the same tracker where there is one (the harness's check: what Jackett's
//! recording says must be what Prowlarr's says, but for the declared differences).
//!
//! Jackett's feeds differ from Prowlarr's and dredgr's in shape by design, so the comparison is of
//! what the user gets, step by step ([`Outcome`]): whether the indexer was saved and its test
//! passed; a search's releases, or that it failed; the search modes and parameters the caps offer;
//! a grabbed file's bytes and the requests its download made to the site; the search's request to
//! the site where both asked it (labelled `<case> asked`: not one dredgr leaves out in a back-off).
//! A release is compared as [`view`] reads it: its title (without white space at its end), size,
//! date (as an instant), seeders, peers (but what Jackett makes up, [`made_up`]), grabs, volume
//! factors, info hash, standard categories, details link (decoded), and the magnet's info hash. Not
//! compared: the guid, each manager's own elements and attributes (`jackettindexer`,
//! `prowlarrindexer`, `type`, tags, an empty genre), the order of elements, the trackers Jackett
//! adds to magnets, categories past the standard range (each manager's own ids).
//!
//! Every difference is declared in [`DIFFERENT`] with its reason (each also in
//! `verify/EXPLAINED.toml`), and every declared difference must occur in each comparison, so a
//! stale row fails too.

use std::sync::Arc;

use serde_json::Value;

use super::{REFERENCES, Reference, golden_dir, tracker};
use crate::compare::{Item, diff_items, encode, feed_items};
use crate::compare_native::replay::{
    Answer, Ours, SPACING, Site, sent_line, serve_group, settings, stable_body, take_sent, template_store,
};
use crate::compare_native::{self as native, Group, Step, Tracker};
use crate::rig;

/// Steps whose outcome differs from Jackett's on purpose: (tracker, group, the search's case or
/// the step, against whom, why); the group `*`: any group's step of that name. Against [`BOTH`]:
/// Jackett differs from Prowlarr and dredgr alike; [`DREDGR`]: Jackett answers as Prowlarr and
/// dredgr differs from both (its difference from Prowlarr explained already); [`PROWLARR`]:
/// Jackett answers as dredgr. Any difference in that step is accepted; each row must be met in
/// each comparison it names.
/// A tracker Prowlarr lacks has only the comparison with dredgr: [`BOTH`] then marks
/// Jackett's own behaviour, [`DREDGR`] dredgr's choice.
const DIFFERENT: &[(&str, &str, &str, &[&str], &str)] = &[
    ("torrentscsv", "modes-a", "rss", BOTH, EMPTY),
    ("torrentscsv", "modes-a", "q-blank", BOTH, EMPTY),
    ("torrentscsv", "modes-a", "q-emoji-one", BOTH, EMPTY),
    ("torrentscsv", "modes-tv", "tv-rss", BOTH, EMPTY),
    ("torrentscsv", "modes-tv", "tv-ep-no-q", BOTH, EMPTY),
    ("torrentscsv", "modes-c", "movie-rss", BOTH, EMPTY),
    ("torrentscsv", "modes-tv", "tv-imdb", BOTH, UNSUPPORTED),
    ("torrentscsv", "modes-c", "movie-imdb", BOTH, UNSUPPORTED),
    ("torrentscsv", "modes-c", "music", BOTH, UNSUPPORTED),
    ("torrentscsv", "modes-c", "book", BOTH, UNSUPPORTED),
    ("torrentscsv", "modes-c", "movie-year", BOTH, UNSUPPORTED),
    ("torrentscsv", "paging", "limit", BOTH, LIMIT),
    ("torrentscsv", "add-failing", "add", BOTH, UNTESTED),
    ("torrentscsv", "add-failing", "keyword", BOTH, UNTESTED),
    ("torrentscsv", "add-empty", "add", PROWLARR, "jackett-add-untested, native-add-empty"),
    ("torrentscsv", "add-empty", "keyword", PROWLARR, "native-add-empty"),
    ("torrentscsv", "redirect-away", "keyword", BOTH, REDIRECT),
    ("torrentscsv", "redirect-301", "keyword", BOTH, REDIRECT),
    ("torrentscsv", "torrent-null", "keyword", BOTH, NULL_TORRENT),
    ("torrentscsv", "*", "after", BOTH, NO_BACKOFF),
    ("torrentscsv", "cats", "all", BOTH, FUTURE),
    ("torrentscsv", "cats", "other", BOTH, FUTURE),
    ("torrentscsv", "cats", "movies-and-other", BOTH, FUTURE),
    ("torrentscsv", "cats", "tv-other", BOTH, FUTURE),
    ("torrentscsv", "rows", "keyword", BOTH, FUTURE),
    ("torrentscsv", "created-last", "created-last", BOTH, FUTURE),
    ("torrentscsv", "shapes", "shapes", BOTH, "jackett-padded-name, torrentscsv-negative-count, torrentscsv-peers"),
    ("torrentscsv", "modes-a", "q-accent", DREDGR, "torrentscsv-combining-term"),
    ("torrentscsv", "torrent-number", "keyword", DREDGR, ROWS),
    ("torrentscsv", "seeders-text", "seeders-text", BOTH, NUMBER_TEXT),
    ("torrentscsv", "seeders-text-plus", "seeders-text-plus", BOTH, NUMBER_TEXT),
    ("torrentscsv", "seeders-text-zeros", "seeders-text-zeros", BOTH, NUMBER_TEXT),
    ("torrentscsv", "seeders-text-neg", "seeders-text-neg", BOTH, NUMBER_TEXT),
    ("torrentscsv", "size-text-plus", "size-text-plus", BOTH, NUMBER_TEXT),
    ("torrentscsv", "seeders-text-fraction", "seeders-text-fraction", DREDGR, ROWS),
    ("torrentscsv", "seeders-text-empty", "seeders-text-empty", DREDGR, ROWS),
    ("torrentscsv", "seeders-text-space", "seeders-text-space", DREDGR, ROWS),
    ("torrentscsv", "seeders-text-exp", "seeders-text-exp", DREDGR, ROWS),
    ("torrentscsv", "latin1", "keyword", BOTH, NOT_UTF8),
    ("torrentscsv", "latin1-undeclared", "keyword", BOTH, NOT_UTF8),
    ("torrentscsv", "seeders-float", "seeders-float", DREDGR, ROWS),
    ("torrentscsv", "seeders-big", "seeders-big", DREDGR, ROWS),
    ("torrentscsv", "leechers-text", "leechers-text", BOTH, NUMBER_TEXT),
    ("torrentscsv", "completed-text", "completed-text", BOTH, NUMBER_TEXT),
    ("torrentscsv", "size-text", "size-text", BOTH, NUMBER_TEXT),
    ("torrentscsv", "created-text", "created-text", BOTH, NUMBER_TEXT),
    ("torrentscsv", "completed-bool", "completed-bool", DREDGR, ROWS),
    ("torrentscsv", "size-null", "size-null", DREDGR, ROWS),
    ("torrentscsv", "size-text", "size-text", DREDGR, ROWS),
    ("torrentscsv", "size-float", "size-float", DREDGR, ROWS),
    ("torrentscsv", "size-huge", "size-huge", DREDGR, ROWS),
    ("torrentscsv", "created-null", "created-null", DREDGR, ROWS),
    ("torrentscsv", "created-text", "created-text", DREDGR, ROWS),
    ("torrentscsv", "created-float", "created-float", DREDGR, ROWS),
    ("torrentscsv", "created-ms", "created-ms", DREDGR, ROWS),
    ("torrentscsv", "created-far", "created-far", DREDGR, ROWS),
    ("torrentscsv", "created-before-one", "created-before-one", DREDGR, ROWS),
    ("torrentscsv", "name-number", "name-number", DREDGR, ROWS),
    ("torrentscsv", "hash-number", "hash-number", DREDGR, ROWS),
    ("torrentscsv", "not-object", "not-object", DREDGR, ROWS),
    ("simurg", "modes-b", "book-q", BOTH, UNSUPPORTED),
    ("simurg", "modes-b", "book-author", BOTH, UNSUPPORTED),
    ("simurg", "modes-b", "music-q", BOTH, UNSUPPORTED),
    ("simurg", "modes-b", "movie-q", BOTH, UNSUPPORTED),
    ("simurg", "modes-b", "tv-q", BOTH, UNSUPPORTED),
    ("simurg", "cats", "custom", DREDGR, "simurg-format-category"),
    ("simurg", "tokens", "grab", DREDGR, "simurg-token-free"),
    ("simurg", "unknown-kind", "keyword", DREDGR, "simurg-unknown-category"),
    ("simurg", "row-bad", "keyword", DREDGR, ROWS),
    ("simurg", "add-short-key", "add", DREDGR, "simurg-key-length"),
    ("simurg", "add-empty", "add", DREDGR, "native-add-empty"),
    ("torrentnetwork", "genres", "search-genre asked", DREDGR, "torrentnetwork-search-genre"),
    ("torrentnetwork", "expired", "keyword", DREDGR, "torrentnetwork-relogin"),
    ("torrentnetwork", "row-bad", "keyword", DREDGR, ROWS),
    ("torrentnetwork", "add-empty", "add", DREDGR, "native-add-empty"),
    ("anilibria", "*", "rss asked", DREDGR, AL_LATEST),
    ("anilibria", "modes-tv", "tv-rss asked", DREDGR, AL_LATEST),
    ("anilibria", "cats", "anime asked", DREDGR, AL_LATEST),
    ("anilibria", "cats", "tv asked", DREDGR, AL_LATEST),
    ("anilibria", "modes", "q-dots asked", DREDGR, AL_TERM),
    ("anilibria", "modes", "q-special asked", DREDGR, AL_TERM),
    ("anilibria", "modes", "spaces asked", DREDGR, AL_TERM),
    ("anilibria", "modes-tv", "tv-season asked", DREDGR, AL_TERM),
    ("anilibria", "modes-tv", "tv-ep asked", DREDGR, AL_TERM),
    ("anilibria", "season", "rss", DREDGR, "anilibria-season"),
    ("anilibria", "no-episodes", "rss", DREDGR, "anilibria-episodes"),
    ("anilibria", "no-english", "rss", DREDGR, "anilibria-title-spaces"),
    ("anilibria", "titles-russian", "rss", DREDGR, "anilibria-title-spaces"),
    ("anilibria", "unknown-type", "rss", DREDGR, "anilibria-unknown-type"),
    ("anilibria", "row-bad", "keyword", DREDGR, "rows-left-out"),
    ("anilibria", "latest-503", "rss", DREDGR, "anilibria-latest-failing"),
    ("anilibria", "add-empty", "add", DREDGR, "native-add-empty"),
    ("audiobookbay", "modes", "q-special asked", DREDGR, "audiobookbay-term"),
    ("audiobookbay", "title-characters", "rss", DREDGR, "audiobookbay-title-characters"),
    ("audiobookbay", "row-bad", "keyword", DREDGR, "rows-left-out"),
    ("audiobookbay", "search-500", "keyword", DREDGR, "audiobookbay-failing-page"),
    ("audiobookbay", "add-empty", "add", DREDGR, "native-add-empty"),
    ("mejortorrent", "modes", "tv-season asked", DREDGR, "mejortorrent-season"),
    ("mejortorrent", "modes", "tv-season", DREDGR, "mejortorrent-season"),
    ("mejortorrent", "modes", "tv-ep-range", DREDGR, "mejortorrent-episode-range"),
    ("mejortorrent", "cats", "tv", DREDGR, "mejortorrent-tv-parent"),
    ("mejortorrent", "music-grab", "grab", DREDGR, "mejortorrent-music-grab"),
    ("mejortorrent", "details-404", "rss", DREDGR, "rows-left-out"),
    ("mejortorrent", "episode-text", "rss", DREDGR, "mejortorrent-title-spaces"),
    ("mejortorrent", "add-empty", "add", DREDGR, "native-add-empty"),
    ("tamilmv", "episodes", "rss", DREDGR, "tamilmv-tv"),
    ("tamilmv", "episodes", "tv", DREDGR, "tamilmv-tv"),
    ("tamilmv", "episodes", "tv-ep", DREDGR, "tamilmv-tv"),
    ("tamilmv", "magnets", "rss", DREDGR, "tamilmv-magnets"),
    ("tamilmv", "settings-off", "rss", DREDGR, "tamilmv-magnets"),
    ("tamilmv", "settings-off", "keyword", DREDGR, "tamilmv-magnets"),
    ("tamilmv", "many", "keyword", DREDGR, "tamilmv-topics"),
    ("tamilmv", "search-500", "keyword", DREDGR, "tamilmv-search-failing"),
    ("tamilmv", "add-empty", "add", DREDGR, "native-add-empty"),
    ("dontorrent", "modes", "tv-ep", DREDGR, "dontorrent-season"),
    ("dontorrent", "modes", "tv-ep-range", DREDGR, "dontorrent-season"),
    ("dontorrent", "modes", "tv-ep-pair", DREDGR, "dontorrent-season"),
    ("dontorrent", "modes", "tv-ep-only", DREDGR, "dontorrent-season"),
    ("dontorrent", "cats", "tv", DREDGR, "dontorrent-tv-parent"),
    ("dontorrent", "titles", "rss", DREDGR, "dontorrent-tags, dontorrent-season"),
    ("dontorrent", "grab-refused", "grab", DREDGR, "dontorrent-grab-refused"),
    ("dontorrent", "details-500", "rss", DREDGR, "rows-left-out"),
    ("dontorrent", "details-404", "rss", DREDGR, "rows-left-out"),
    ("dontorrent", "newest-other", "rss", DREDGR, "dontorrent-newest-other"),
    ("dontorrent", "add-empty", "add", DREDGR, "native-add-empty"),
    ("lostfilm", "modes-b", "tv-season-ongoing", DREDGR, "lostfilm-season-episodes"),
    ("lostfilm", "modes-b", "tv-ep-only asked", DREDGR, "lostfilm-episode-no-season"),
    ("lostfilm", "modes-b", "tv-ep-only", DREDGR, "lostfilm-episode-no-season"),
    ("lostfilm", "new-500", "rss", DREDGR, "lostfilm-new-failing"),
    ("lostfilm", "add-empty", "add", DREDGR, "native-add-empty"),
    ("mteamtp", "*", "after", BOTH, NO_BACKOFF),
    ("knaben", "*", "after", BOTH, NO_BACKOFF),
    ("mteamtp", "modes-c", "tv-imdb", BOTH, "jackett-caps"),
    ("mteamtp", "modes-d", "tv-imdb-bare", BOTH, "jackett-caps"),
    ("mteamtp", "modes-d", "movie-tmdb", BOTH, UNSUPPORTED),
    ("mteamtp", "modes-d", "tv-tvdb", BOTH, UNSUPPORTED),
    ("mteamtp", "modes-a", "caps", BOTH, "jackett-caps"),
    ("mteamtp", "paging", "limit-small", BOTH, LIMIT),
    ("mteamtp", "cats-a", "mixed", BOTH, ORDER),
    ("mteamtp", "cats-b", "movie-xxx", PROWLARR, ADULT_MOVIE),
    ("mteamtp", "cats-b", "movie-mixed", BOTH, "jackett-release-order, mteamtp-adult-movie-search"),
    ("mteamtp", "no-type", "keyword", BOTH, ANY_TYPE),
    ("mteamtp", "text-plain", "keyword", BOTH, ANY_TYPE),
    ("mteamtp", "type-problem", "keyword", BOTH, ANY_TYPE),
    ("mteamtp", "type-upper", "keyword", PROWLARR, JSON_CASE),
    ("mteamtp", "file-500", "grab", BOTH, "jackett-file-asked-again"),
    ("mteamtp", "file-bad", "grab", BOTH, "jackett-bad-torrent"),
    ("mteamtp", "file-magnet", "grab", PROWLARR, "mteamtp-magnet"),
    ("mteamtp", "seeders-neg", "seeders-neg", DREDGR, "mteamtp-out-of-range"),
    ("mteamtp", "times-neg", "times-neg", DREDGR, "mteamtp-out-of-range"),
    ("mteamtp", "leechers-sum", "leechers-sum", DREDGR, "mteamtp-out-of-range"),
    ("mteamtp", "add-empty", "add", DREDGR, "native-add-empty"),
    ("mteamtp", "add-adult-only", "add", DREDGR, "native-add-empty"),
    ("mteamtp", "cat-number", "cat-number", DREDGR, ROWS),
    ("mteamtp", "date-number", "date-number", DREDGR, ROWS),
    ("mteamtp", "descr-number", "descr-number", DREDGR, ROWS),
    ("mteamtp", "discount-missing", "discount-missing", DREDGR, ROWS),
    ("mteamtp", "discount-null", "discount-null", DREDGR, ROWS),
    ("mteamtp", "files-big", "files-big", DREDGR, ROWS),
    ("mteamtp", "files-missing", "files-missing", DREDGR, ROWS),
    ("mteamtp", "files-null", "files-null", DREDGR, ROWS),
    ("mteamtp", "files-number", "files-number", DREDGR, ROWS),
    ("mteamtp", "id-big", "id-big", DREDGR, ROWS),
    ("mteamtp", "id-float", "id-float", DREDGR, ROWS),
    ("mteamtp", "id-missing", "id-missing", DREDGR, ROWS),
    ("mteamtp", "id-null", "id-null", DREDGR, ROWS),
    ("mteamtp", "id-number", "id-number", DREDGR, ROWS),
    ("mteamtp", "id-text", "id-text", DREDGR, ROWS),
    ("mteamtp", "leechers-missing", "leechers-missing", DREDGR, ROWS),
    ("mteamtp", "leechers-null", "leechers-null", DREDGR, ROWS),
    ("mteamtp", "name-missing", "name-missing", DREDGR, ROWS),
    ("mteamtp", "name-null", "name-null", DREDGR, ROWS),
    ("mteamtp", "name-number", "name-number", DREDGR, ROWS),
    ("mteamtp", "seeders-big", "seeders-big", DREDGR, ROWS),
    ("mteamtp", "seeders-null", "seeders-null", DREDGR, ROWS),
    ("mteamtp", "seeders-number", "seeders-number", DREDGR, ROWS),
    ("mteamtp", "size-big", "size-big", DREDGR, ROWS),
    ("mteamtp", "size-float", "size-float", DREDGR, ROWS),
    ("mteamtp", "size-null", "size-null", DREDGR, ROWS),
    ("mteamtp", "size-number", "size-number", DREDGR, ROWS),
    ("mteamtp", "status-missing", "status-missing", DREDGR, ROWS),
    ("mteamtp", "status-null", "status-null", DREDGR, ROWS),
    ("mteamtp", "times-null", "times-null", DREDGR, ROWS),
    ("mteamtp", "times-number", "times-number", DREDGR, ROWS),
    ("knaben", "modes-c", "movie-imdb", BOTH, UNSUPPORTED),
    ("knaben", "modes-tv", "tv-imdb", BOTH, UNSUPPORTED),
    ("knaben", "modes-c", "book-author", BOTH, UNSUPPORTED),
    ("knaben", "modes-c", "music-artist", BOTH, UNSUPPORTED),
    ("knaben", "modes-c", "movie-year", BOTH, UNSUPPORTED),
    ("knaben", "paging", "limit", BOTH, LIMIT),
    ("knaben", "redirect-307", "keyword", BOTH, REDIRECT),
    ("knaben", "redirect-away", "keyword", BOTH, REDIRECT),
    ("knaben", "text-plain", "keyword", BOTH, ANY_TYPE),
    ("knaben", "json-upper", "keyword", PROWLARR, JSON_CASE),
    ("knaben", "json-as-html", "keyword", BOTH, ANY_TYPE),
    ("knaben", "comment", "keyword", BOTH, ANY_TYPE),
    ("knaben", "bytes-float", "bytes-float", BOTH, LOOSE),
    ("knaben", "hash-number", "hash-number", BOTH, LOOSE),
    ("knaben", "link-number", "link-number", BOTH, LOOSE),
    ("knaben", "title-number", "title-number", BOTH, LOOSE),
    ("knaben", "details-null", "details-null", BOTH, "jackett-no-details"),
    ("knaben", "details-empty", "details-empty", BOTH, "jackett-no-details"),
    ("knaben", "null-body", "keyword", BOTH, "jackett-null-answer"),
    ("knaben", "hash-null", "hash-null", BOTH, HASH),
    ("knaben", "shapes", "shapes", BOTH, "jackett-hash-from-magnet, jackett-backslash-link, knaben-peers"),
    ("knaben", "link-relative", "link-relative", PROWLARR, "knaben-relative-link"),
    ("knaben", "magnet-relative", "magnet-relative", PROWLARR, "knaben-relative-link"),
    ("knaben", "date-z", "date-z", DREDGR, "knaben-dates"),
    ("knaben", "date-short-offset", "date-short-offset", DREDGR, "knaben-dates"),
    ("knaben", "add-empty", "add", DREDGR, "native-add-empty"),
    ("knaben", "add-dead", "add", DREDGR, "native-add-empty"),
    ("knaben", "hit-null", "keyword", DREDGR, ROWS),
    ("knaben", "seeders-null", "seeders-null", DREDGR, ROWS),
    ("knaben", "seeders-float", "seeders-float", DREDGR, ROWS),
    ("knaben", "seeders-big", "seeders-big", DREDGR, ROWS),
    ("knaben", "peers-null", "peers-null", DREDGR, ROWS),
    ("knaben", "bytes-null", "bytes-null", DREDGR, ROWS),
    ("knaben", "cats-null", "cats-null", DREDGR, ROWS),
    ("knaben", "cats-number", "cats-number", DREDGR, ROWS),
    ("knaben", "cats-null-item", "cats-null-item", DREDGR, ROWS),
    ("knaben", "date-null", "date-null", DREDGR, ROWS),
    ("knaben", "date-missing", "date-missing", DREDGR, ROWS),
    ("knaben", "date-empty", "date-empty", DREDGR, ROWS),
    ("knaben", "date-text", "date-text", DREDGR, ROWS),
    ("knaben", "date-number", "date-number", DREDGR, ROWS),
    ("knaben", "date-bad-day", "date-bad-day", DREDGR, ROWS),
];

const BOTH: &[&str] = &["dredgr", "Prowlarr"];
const DREDGR: &[&str] = &["dredgr"];
const PROWLARR: &[&str] = &["Prowlarr"];

const EMPTY: &str = "jackett-empty-search";
const UNSUPPORTED: &str = "jackett-unsupported-search";
const LIMIT: &str = "jackett-limit";
const UNTESTED: &str = "jackett-add-untested";
const REDIRECT: &str = "jackett-redirect";
const NULL_TORRENT: &str = "jackett-null-torrent";

const FUTURE: &str = "jackett-future-date";
const ROWS: &str = "rows-left-out";
const AL_LATEST: &str = "anilibria-latest-list";
const AL_TERM: &str = "anilibria-term";
const ORDER: &str = "jackett-release-order";
const ADULT_MOVIE: &str = "mteamtp-adult-movie-search";
const ANY_TYPE: &str = "jackett-any-content-type";
const JSON_CASE: &str = "json-type-case";
const LOOSE: &str = "jackett-loose-values";
const NOT_UTF8: &str = "jackett-not-utf8";
const NUMBER_TEXT: &str = "jackett-number-text";
const HASH: &str = "jackett-hash-from-magnet";
const NO_BACKOFF: &str = "jackett-no-backoff";

/// What a step gave the user.
#[derive(Clone, Debug, PartialEq)]
enum Outcome {
    /// The step was not run (the indexer not saved, or a step the reference has no counterpart of).
    Skipped,
    Saved(bool),
    Tested(bool),
    /// A search's releases as [`view`] reads them; `None`: it failed.
    Feed(Option<Vec<Item>>),
    /// The caps' search modes, each with whether it is available and its parameters.
    Caps(Vec<String>),
    /// A grab: whether a file came, its bytes' SHA-1 (none for a failed grab: its body is each
    /// manager's own error), the info hash of the magnet it was sent to, and the site's requests
    /// (method and URI).
    Grab(bool, String, Option<String>, Vec<String>),
    /// A search's first `GET` request to the site (its URI): the search itself, past any login
    /// (a `POST` here), before a retry or a redirect's hop.
    Asked(String),
}

/// The first `GET` URI among `asked` (`METHOD uri`).
fn searched(asked: impl IntoIterator<Item = String>) -> Option<String> {
    asked.into_iter().find_map(|a| a.strip_prefix("GET ").map(str::to_string))
}

/// A release as the user gets it (see the module's comment).
fn view(i: &Item) -> Item {
    let mut v = Item::new();
    let mut put = |k: &str, val: Option<String>| {
        if let Some(val) = val.filter(|s| !s.is_empty()) {
            v.insert(k.to_string(), val);
        }
    };
    let get = |k: &str| i.get(k).cloned().filter(|s| !s.is_empty());
    // White space at a title's end left out: Jackett's Anilibria ends every title with a space,
    // which the apps' parsers drop.
    put("title", get("title").map(|t| t.trim_end().to_string()));
    put(
        "size",
        get("size").or_else(|| {
            i.get("enclosure")
                .and_then(|e| e.strip_prefix("length="))
                .and_then(|e| e.split(' ').next())
                .map(str::to_string)
        }),
    );
    put("pubDate", get("pubDate"));
    put("seeders", get("attr:seeders"));
    put("peers", get("attr:peers"));
    put("grabs", get("attr:grabs").or_else(|| get("grabs")));
    put("downloadvolumefactor", get("attr:downloadvolumefactor"));
    put("uploadvolumefactor", get("attr:uploadvolumefactor"));
    put("infohash", get("attr:infohash").map(|h| h.to_ascii_lowercase()));
    put("comments", get("comments").map(|c| decoded(&c)));
    let magnet = ["guid", "attr:magneturl"]
        .iter()
        .filter_map(|k| i.get(*k))
        .find_map(|m| m.strip_prefix("magnet:?xt=urn:btih:"));
    // A magnet that only repeats the info hash given (Jackett makes one from it; Prowlarr and
    // dredgr write no `magneturl` beside a file's link) says nothing more.
    let magnet = magnet.map(|m| m.split('&').next().unwrap_or("").to_ascii_lowercase());
    let hash = get("attr:infohash").map(|h| h.to_ascii_lowercase());
    put("magnet", magnet.filter(|m| hash.as_ref() != Some(m)));
    let mut cats: Vec<&str> = i
        .get("category")
        .map(String::as_str)
        .unwrap_or("")
        .split(',')
        .filter(|c| c.parse::<u32>().is_ok_and(|n| n < 100_000))
        .collect();
    cats.sort_unstable();
    put("category", Some(cats.join(",")));
    v
}

/// `text` with its percent escapes decoded (Jackett escapes a details link's spaces, Prowlarr
/// and dredgr do not).
fn decoded(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%'
            && let (Some(h), Some(l)) = (b.get(i + 1).copied().and_then(hex), b.get(i + 2).copied().and_then(hex))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The search modes of a caps document: `<mode> <available> <params>` each.
fn caps_modes(body: &str) -> Vec<String> {
    let searching =
        body.split_once("<searching>").and_then(|(_, r)| r.split_once("</searching>")).map_or("", |(s, _)| s);
    let attr = |tag: &str, name: &str| {
        tag.split_once(&format!("{name}=\""))
            .and_then(|(_, v)| v.split_once('"'))
            .map_or(String::new(), |(v, _)| v.to_string())
    };
    searching
        .split('<')
        .skip(1)
        .filter(|t| !t.starts_with('/'))
        .map(|t| {
            format!(
                "{} {} {}",
                t.split([' ', '/', '>']).next().unwrap_or(""),
                attr(t, "available"),
                attr(t, "supportedParams")
            )
        })
        .collect()
}

/// The site's requests of a recorded step, as `METHOD uri`.
fn asked_of(s: &Value) -> Vec<String> {
    s["upstream"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|u| format!("{} {}", u["method"].as_str().unwrap_or(""), u["uri"].as_str().unwrap_or("")))
        .collect()
}

/// The outcome of a recorded step (Jackett's or Prowlarr's); `None`: a step not compared (the
/// site's, a forced save, what Prowlarr's database keeps, the clock, a grab of a magnet link,
/// which [`view`]'s `magnet` covers).
fn recorded(s: &Value, bodies: &std::path::Path) -> Option<Outcome> {
    if s["skipped"] == true {
        return match s["step"].as_str() {
            Some("search" | "test" | "caps" | "grab") => Some(Outcome::Skipped),
            _ => None,
        };
    }
    let ok = s["status"].as_u64().is_some_and(|n| n / 100 == 2);
    Some(match s["step"].as_str()? {
        "add" | "retry" => Outcome::Saved(ok),
        "test" => Outcome::Tested(ok),
        "search" => {
            Outcome::Feed(s["items"].as_array().filter(|_| s["status"] == 200).map(|items| {
                items.iter().map(|i| view(&serde_json::from_value(i.clone()).expect("an item"))).collect()
            }))
        }
        "caps" => Outcome::Caps(caps_modes(s["body"].as_str().unwrap_or(""))),
        "grab" if s["missing"] == true => Outcome::Skipped,
        "grab" if s.get("link").is_some() => return None,
        "grab" => {
            let bytes = s["body_file"]
                .as_str()
                .map(|f| std::fs::read(bodies.join(f)).expect("a grabbed file"))
                .unwrap_or_default();
            let location =
                s["headers"].as_array().into_iter().flatten().find(|h| h[0] == "location").and_then(|h| h[1].as_str());
            grabbed(s["status"] == 200, &bytes, location, asked_of(s))
        }
        _ => return None,
    })
}

/// A grab's outcome: whether the file came, its bytes' SHA-1 when it did, the info hash of a
/// magnet `location` (lower case).
fn grabbed(ok: bool, bytes: &[u8], location: Option<&str>, asked: Vec<String>) -> Outcome {
    let sha = if ok { crate::corpus::hex(&dredgr_engine::sha1::sha1(bytes)) } else { String::new() };
    let magnet = location
        .and_then(|l| l.strip_prefix("magnet:?xt=urn:btih:"))
        .map(|m| m.split('&').next().unwrap_or("").to_ascii_lowercase());
    Outcome::Grab(ok, sha, magnet, asked)
}

/// Trackers some of whose releases are dated when they are searched (the site shows no date, or
/// one that cannot be read: M-Team's): dredgr is asked by the clock Jackett was when the search
/// started, and the dates compared to this many seconds. Jackett dates a DonTorrent movie when
/// its page is read, each page 2.1 s after the last: a search of the model reads up to ten.
const SEARCH_DATED: &[(&str, i64)] = &[("mejortorrent", 5), ("dontorrent", 30), ("mteamtp", 5)];

/// A tracker's slack of [`SEARCH_DATED`]; none: 0.
fn date_slack(t: &str) -> i64 {
    SEARCH_DATED.iter().find(|d| d.0 == t).map_or(0, |d| d.1)
}

/// `outcome` of the recorded search `step`, for a tracker of [`SEARCH_DATED`], with each release
/// dated while the search ran (from its `at` to `ms` past it, Unix seconds and milliseconds,
/// within the slack) dated [`AT_SEARCH`] instead: Jackett and Prowlarr were recorded on other
/// days, so their search-time dates agree only as such.
fn at_search(t: &str, outcome: Outcome, step: &Value) -> Outcome {
    let (Outcome::Feed(Some(items)), Some(at), slack @ 1..) = (&outcome, step["at"].as_i64(), date_slack(t)) else {
        return outcome;
    };
    let end = at + step["ms"].as_u64().unwrap_or(0).div_ceil(1000) as i64;
    let clock =
        dredgr_engine::date::Clock { now: dredgr_engine::date::Timestamp(0), zone: &crate::compare::CentralEurope };
    let near = |d: &String| {
        dredgr_engine::date::parse_loose(d, &clock).is_ok_and(|d| (at - slack..=end + slack).contains(&d.0))
    };
    Outcome::Feed(Some(
        items
            .iter()
            .map(|i| {
                i.iter()
                    .map(|(k, v)| {
                        (k.clone(), if k == "pubDate" && near(v) { AT_SEARCH.to_string() } else { v.clone() })
                    })
                    .collect()
            })
            .collect(),
    ))
}

/// The date [`at_search`] gives a release dated when it was searched.
const AT_SEARCH: &str = "Thu, 01 Jan 1970 00:00:00 +0000";

/// The differences between two outcomes, as lines; dates `slack` seconds apart at most.
fn differences(theirs: &Outcome, ours: &Outcome, slack: i64) -> Vec<String> {
    match (theirs, ours) {
        (Outcome::Feed(Some(a)), Outcome::Feed(Some(b))) => {
            if a.len() != b.len() {
                return vec![format!("{} releases | {}", a.len(), b.len())];
            }
            let clock = dredgr_engine::date::Clock {
                now: dredgr_engine::date::Timestamp(0),
                zone: &crate::compare::CentralEurope,
            };
            a.iter()
                .zip(b)
                .enumerate()
                .flat_map(|(n, (x, y))| {
                    diff_items(x, y, &clock, slack).into_iter().map(move |(k, d)| {
                        format!("release {n} {k}: {}", d.replacen("prowlarr ", "", 1).replacen("dredgr ", "", 1))
                    })
                })
                .collect()
        }
        _ if theirs == ours => Vec::new(),
        _ => vec![format!("{theirs:?} | {ours:?}")],
    }
}

/// A step's label in [`DIFFERENT`]: the search's case, else the step.
fn label(s: &Value) -> &str {
    s["case"].as_str().or_else(|| s["step"].as_str()).unwrap_or("")
}

/// The differences of `theirs` (a reference's outcomes) from `ours`, step by step, those
/// declared left out and counted in `met`.
fn compare(
    t: &str,
    group: &str,
    steps: &[(String, Outcome, Outcome)],
    met: &mut Vec<(&'static str, &'static str, &'static str)>,
    who: &str,
) -> Vec<String> {
    let mut out = Vec::new();
    for (step, theirs, ours) in steps {
        let theirs = &single_slash(t, theirs);
        let theirs = &site_days(t, theirs);
        let (theirs, ours) = &made_up(t, theirs, ours);
        let d = differences(theirs, ours, date_slack(t));
        if d.is_empty() {
            continue;
        }
        if let Some(row) =
            DIFFERENT.iter().find(|r| r.0 == t && (r.1 == group || r.1 == "*") && r.2 == step && r.3.contains(&who))
        {
            if !met.iter().any(|m| (m.0, m.1, m.2) == (row.0, row.1, row.2)) {
                met.push((row.0, row.1, row.2));
            }
            continue;
        }
        out.push(format!("{t}/{group} {step}: Jackett | {who}: {}", d.join("; ")));
    }
    out
}

/// A release's field Jackett makes up and the values it writes there.
type Invented = (&'static str, &'static [&'static str]);

/// What Jackett makes up for a tracker whose lists do not show it, and dredgr leaves unwritten:
/// (tracker, [(the release's field, the values Jackett writes)]). AudioBook Bay's lists show no
/// seeders or peers: Jackett writes 1 and 1 (EXPLAINED `audiobookbay-peers`). MejorTorrent's
/// show no seeders, peers or size: Jackett writes 1 and 2 and a size guessed from the kind and
/// the quality, 100 MiB to 50 GiB (EXPLAINED `mejortorrent-made-up`). DonTorrent's show no
/// seeders or peers, and a series' page no size: Jackett writes 1 and 2 and a size guessed from
/// the kind and the quality, times the episodes (EXPLAINED `dontorrent-made-up`). LostFilm's
/// show no seeders or peers: Jackett writes 1 and 2 (EXPLAINED `lostfilm-made-up`). 1TamilMV's
/// neither: Jackett writes 1 and 1 (EXPLAINED `tamilmv-peers`).
const MADE_UP: &[(&str, &[Invented])] = &[
    ("audiobookbay", &[("seeders", &["1"]), ("peers", &["1"])]),
    (
        "mejortorrent",
        &[
            ("seeders", &["1"]),
            ("peers", &["2"]),
            (
                "size",
                &[
                    "104857600",
                    "536870912",
                    "1073741824",
                    "1610612736",
                    "7516192768",
                    "17179869184",
                    "21474836480",
                    "53687091200",
                ],
            ),
        ],
    ),
    ("dontorrent", &[("seeders", &["1"]), ("peers", &["2"]), ("size", &DONTORRENT_SIZES)]),
    ("lostfilm", &[("seeders", &["1"]), ("peers", &["2"])]),
    ("tamilmv", &[("seeders", &["1"]), ("peers", &["1"])]),
];

/// The sizes Jackett guesses for DonTorrent's releases of the model: a 4K movie 20 GiB; an
/// episode in HDTV 500 MiB, in HDTV 720p 1 GiB, times the episodes its number holds.
const DONTORRENT_SIZES: [&str; 6] =
    ["21474836480", "524288000", "1048576000", "1572864000", "1073741824", "2147483648"];

/// Trackers whose details links Jackett writes with two slashes after the host (DonTorrent's
/// newest list: the site's address, ending in `/`, before a link from its root): a dredgr
/// details link is compared to Jackett's with one.
const DOUBLE_SLASH: &[&str] = &["dontorrent"];

/// `theirs` with its details links' `//` after the host one `/`, for a tracker of
/// [`DOUBLE_SLASH`].
fn single_slash(t: &str, theirs: &Outcome) -> Outcome {
    let Outcome::Feed(Some(a)) = theirs else { return theirs.clone() };
    if !DOUBLE_SLASH.contains(&t) {
        return theirs.clone();
    }
    let fix = |v: &String| {
        let host = v.find("://").map_or(0, |s| s + 3);
        match v[host..].find('/').map(|i| host + i) {
            Some(path) if v[path..].starts_with("//") => format!("{}{}", &v[..path], &v[path + 1..]),
            _ => v.clone(),
        }
    };
    Outcome::Feed(Some(
        a.iter()
            .map(|item| {
                item.iter().map(|(k, v)| (k.clone(), if k == "comments" { fix(v) } else { v.clone() })).collect()
            })
            .collect(),
    ))
}

/// Trackers whose sites give days, not times, and the offset of the site's zone: Jackett dates
/// a release at midnight in its own machine's zone, dredgr at midnight in the site's (EXPLAINED
/// `lostfilm-moscow-date`). Jackett's midnight is read at the site's offset before comparing,
/// so the day must still agree.
const SITE_DAYS: &[(&str, &str)] = &[("lostfilm", "+0300")];

/// `theirs` with its midnight dates at the site's offset, for a tracker of [`SITE_DAYS`].
fn site_days(t: &str, theirs: &Outcome) -> Outcome {
    let (Outcome::Feed(Some(a)), Some((_, offset))) = (theirs, SITE_DAYS.iter().find(|d| d.0 == t)) else {
        return theirs.clone();
    };
    let fix = |v: &String| match v.rsplit_once(' ') {
        Some((at, _)) if at.ends_with(" 00:00:00") => format!("{at} {offset}"),
        _ => v.clone(),
    };
    Outcome::Feed(Some(
        a.iter()
            .map(|item| {
                item.iter().map(|(k, v)| (k.clone(), if k == "pubDate" { fix(v) } else { v.clone() })).collect()
            })
            .collect(),
    ))
}

/// `theirs` without what Jackett makes up for a tracker of [`MADE_UP`]: a release's field
/// that holds one of the values listed where dredgr's release beside it has none, or a size of
/// 0 (an unknown size, as the apps read it; left out of `ours` too). Any other value stays, and
/// differs.
fn made_up(t: &str, theirs: &Outcome, ours: &Outcome) -> (Outcome, Outcome) {
    let (Outcome::Feed(Some(a)), Outcome::Feed(Some(b))) = (theirs, ours) else {
        return (theirs.clone(), ours.clone());
    };
    let Some((_, fields)) = MADE_UP.iter().find(|m| m.0 == t) else { return (theirs.clone(), ours.clone()) };
    if a.len() != b.len() {
        return (theirs.clone(), ours.clone());
    }
    let (a, b) = a
        .iter()
        .zip(b)
        .map(|(a, b)| {
            let (mut a, mut b) = (a.clone(), b.clone());
            for (k, values) in *fields {
                let unwritten = b.get(*k).is_none_or(|v| *k == "size" && v == "0");
                if a.get(*k).is_some_and(|v| values.contains(&v.as_str())) && unwritten {
                    a.remove(*k);
                    b.remove(*k);
                }
            }
            (a, b)
        })
        .unzip();
    (Outcome::Feed(Some(a)), Outcome::Feed(Some(b)))
}

/// The rows of [`DIFFERENT`] of tracker `t` against `who` that no step met.
fn unmet(t: &str, met: &[(&str, &str, &str)], who: &str) -> Vec<String> {
    DIFFERENT
        .iter()
        .filter(|r| r.0 == t && r.3.contains(&who) && !met.iter().any(|m| (m.0, m.1, m.2) == (r.0, r.1, r.2)))
        .map(|r| {
            format!(
                "{}/{} {}: declared different from {who} but the same ({})",
                r.0,
                r.1,
                r.2,
                rig::explained_text(r.4)
            )
        })
        .collect()
}

/// A tracker's Jackett golden and the table stored in it, checked against its digest.
fn golden(r: &Reference) -> (Value, Vec<Group>) {
    let path = golden_dir().join(format!("{}.json", r.tracker));
    let doc: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())))
            .expect("golden JSON");
    let table = native::stored_groups(&golden_dir(), r.tracker);
    assert_eq!(
        doc["digest"],
        super::digest_of(r, &table).as_str(),
        "{}: the golden's table is not the one Jackett was recorded from: run `cargo xt compare jackett {}`",
        r.tracker,
        r.tracker
    );
    (doc, table)
}

/// One group through dredgr, as Jackett was asked: each compared step's label, Jackett's
/// outcome and dredgr's.
async fn replay_group(
    t: &Tracker,
    table: &Group,
    rec: &Value,
    template: &std::path::Path,
) -> (Vec<(String, Outcome, Outcome)>, Vec<Answer>, Vec<(String, String)>) {
    let site = Arc::new(Site::default());
    let theirs_base = rec["base"].as_str().expect("base").to_string();
    let (served, base) = serve_group(t, Arc::clone(&site), &theirs_base).await;
    let name = format!("jackett-{}-{}", t.name, table.name);
    let ours = Ours::open(&name, template, t.api_host.then(|| served.addr.port())).await;
    let bodies = golden_dir();
    let mut id: Option<u64> = None;
    let mut last_feed = String::new();
    let mut last_query: Option<String> = None;
    let mut out = Vec::new();
    let mut answers = Vec::new();
    let (addr, mut sent, mut sent_step) = (served.addr.to_string(), String::new(), 0);
    let steps = rec["steps"].as_array().expect("steps");
    assert_eq!(steps.len(), table.steps.len(), "{}: the golden is of another table", table.name);
    for (step_no, (step, s)) in table.steps.iter().zip(steps).enumerate() {
        if let Step::Site { site: model } = step {
            *site.model.lock().unwrap() =
                serde_json::from_str(&native::with_base(&model.to_string(), &base)).expect("site JSON");
            continue;
        }
        let Some(theirs) = recorded(s, &bodies) else { continue };
        take_sent(&site, t, sent_step, &addr, &mut sent);
        sent_step = step_no;
        let mine = match (step, id) {
            _ if theirs == Outcome::Skipped => Outcome::Skipped,
            (Step::Add { force: false } | Step::Retry, _) => {
                let spec = dredgr_native::spec(t.name).expect("a native tracker");
                let kept = settings(table, spec).into_iter().filter(|(k, _)| !JACKETT_CAPTCHA.contains(&k.as_str()));
                let body = serde_json::json!({"name": name, "kind": "native", "definition": t.name, "baseUrl": base,
                    "settings": kept.map(|(k, v)| serde_json::json!({"name": k, "value": native::with_base(&v, &base)})).collect::<Vec<_>>()});
                let (status, _, answer) = ours.send("POST", "/dredgr/v1/indexers".into(), Some(body.clone())).await;
                if status == 201 {
                    id = serde_json::from_slice::<Value>(&answer).ok().and_then(|a| a["id"].as_u64());
                }
                match table.settings.iter().find(|(k, _)| *k == JACKETT_CAPTCHA[0]).and_then(|(_, v)| v.as_str()) {
                    Some(text) if status != 201 => {
                        Outcome::Saved(answered_add(&ours, body, &answer, text, &mut id).await)
                    }
                    _ => Outcome::Saved(status == 201),
                }
            }
            (_, None) => Outcome::Skipped,
            (Step::Test, Some(n)) => {
                let (status, _, answer) = ours.send("POST", format!("/dredgr/v1/indexers/{n}/test"), None).await;
                Outcome::Tested(
                    status == 200 && serde_json::from_slice::<Value>(&answer).is_ok_and(|a| a["ok"] == true),
                )
            }
            (Step::Search { params, .. }, Some(n)) => {
                if let Some(at) = s["at"].as_i64().filter(|_| date_slack(t.name) > 0) {
                    ours.state.system.clock.set(at);
                }
                let query = format!("/{n}/api?{}&extended=1&apikey=k", encode(params));
                // Jackett's searches were seconds apart: one identical to the last would share
                // its result here unless it waits out dredgr's spacing too.
                if last_query.as_deref() == Some(query.as_str()) {
                    tokio::time::sleep(SPACING + std::time::Duration::from_millis(100)).await;
                }
                last_query = Some(query.clone());
                let (status, _, _, content_type, body) = ours.send_all("GET", query, None).await;
                let body = String::from_utf8(body).expect("UTF-8").replace(&base, &theirs_base);
                answers.push(Answer {
                    case: format!("{}/{}/{step_no}", t.name, table.name),
                    status,
                    content_type: content_type.unwrap_or_default(),
                    body: stable_body(&body, &ours.state.links, n as u32, &base, &theirs_base).into_bytes(),
                });
                if status == 200 {
                    last_feed.clone_from(&body);
                }
                Outcome::Feed((status == 200).then(|| feed_items(&body).iter().map(view).collect()))
            }
            (Step::Caps, Some(n)) => {
                let (_, _, body) = ours.send("GET", format!("/{n}/api?t=caps&apikey=k"), None).await;
                Outcome::Caps(caps_modes(&String::from_utf8_lossy(&body)))
            }
            (Step::Grab { item }, Some(_)) => match native::links(&last_feed)
                .get(*item)
                .and_then(|l| l.split_once("://"))
                .and_then(|(_, r)| r.split_once('/'))
                .map(|(_, p)| format!("/{p}"))
            {
                None => Outcome::Skipped,
                Some(path) => {
                    let (status, _, location, bytes) = ours.send_located("GET", path, None).await;
                    let asked = site.asked.lock().unwrap().iter().map(|a| format!("{} {}", a.method, a.uri)).collect();
                    grabbed(status == 200, &bytes, location.as_deref(), asked)
                }
            },
            _ => Outcome::Skipped,
        };
        if let (Step::Search { .. }, Outcome::Feed(_)) = (step, &theirs) {
            let asked =
                site.asked.lock().unwrap().iter().map(|a| format!("{} {}", a.method, a.uri)).collect::<Vec<_>>();
            if let (Some(theirs), Some(ours)) = (searched(asked_of(s)), searched(asked)) {
                out.push((format!("{} asked", label(s)), Outcome::Asked(theirs), Outcome::Asked(ours)));
            }
        }
        out.push((label(s).to_string(), theirs, mine));
    }
    ours.close().await;
    take_sent(&site, t, sent_step, &addr, &mut sent);
    drop(served);
    (out, answers, sent_line(t, table.name, &sent))
}

/// Jackett's config items that answer a captcha (LostFilm's): its answer, then the cookie its
/// image came with. No settings of dredgr's, which takes the answer through its captcha flow
/// (EXPLAINED `lostfilm-captcha-cookies`).
const JACKETT_CAPTCHA: [&str; 2] = ["captchaText", "captchaCookie"];

/// An add that Jackett's config form answered a captcha for, as a user of dredgr does it: the
/// add refused for the captcha its test met (`refusal`), saved untested, the captcha fetched
/// and answered with `text`. Whether that answer's login and test went through.
async fn answered_add(ours: &Ours, body: Value, refusal: &[u8], text: &str, id: &mut Option<u64>) -> bool {
    let refusal = String::from_utf8_lossy(refusal);
    assert!(refusal.contains("captcha"), "the add was refused for something else than a captcha: {refusal}");
    let (status, _, saved) = ours.send("POST", "/dredgr/v1/indexers?forceSave=true".into(), Some(body)).await;
    assert_eq!(status, 201, "the forced save: {}", String::from_utf8_lossy(&saved));
    let n =
        serde_json::from_slice::<Value>(&saved).ok().and_then(|a| a["id"].as_u64()).expect("the saved indexer's id");
    *id = Some(n);
    let (status, _, check) = ours.send("POST", format!("/dredgr/v1/indexers/{n}/captcha"), None).await;
    let check: Value = serde_json::from_slice(&check).unwrap_or_default();
    assert_eq!(status, 200, "the captcha's fetch: {check}");
    let captcha = check["captcha"]["id"].as_str().unwrap_or_else(|| panic!("no captcha fetched: {check}"));
    let (status, _, test) = ours
        .send(
            "POST",
            format!("/dredgr/v1/indexers/{n}/captcha/answer"),
            Some(serde_json::json!({"captchaId": captcha, "answer": text})),
        )
        .await;
    status == 200 && serde_json::from_slice::<Value>(&test).is_ok_and(|a| a["ok"] == true)
}

/// Every group of every tracker recorded against Jackett through dredgr: the same outcomes
/// but for the declared differences.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_group_answers_as_jackett() {
    let template = Arc::new(template_store().await);
    let mut diffs = Vec::new();
    let mut answers = crate::feeds::Answers::new("native-jackett");
    let mut requests = crate::feeds::Answers::requests("native-jackett");
    let mut groups = 0;
    for r in REFERENCES {
        let t = tracker(r);
        let (doc, table) = golden(r);
        let gate = Arc::new(tokio::sync::Semaphore::new(16));
        let runs: Vec<_> = table
            .into_iter()
            .map(|g| {
                let rec = doc["groups"]
                    .as_array()
                    .expect("groups")
                    .iter()
                    .find(|x| x["name"] == g.name)
                    .unwrap_or_else(|| panic!("{}/{}: not recorded", t.name, g.name))
                    .clone();
                let (gate, template) = (Arc::clone(&gate), Arc::clone(&template));
                tokio::spawn(async move {
                    let _turn = gate.acquire_owned().await.expect("gate");
                    let (steps, answers, sent) = replay_group(t, &g, &rec, &template).await;
                    (g.name, steps, answers, sent)
                })
            })
            .collect();
        let mut met = Vec::new();
        for run in runs {
            let (group, steps, group_answers, sent) =
                run.await.unwrap_or_else(|e| std::panic::resume_unwind(e.into_panic()));
            groups += 1;
            for a in group_answers {
                answers.add(&a.case, a.status, &a.content_type, &a.body);
            }
            for (case, text) in sent {
                requests.add_line(&case, text);
            }
            diffs.extend(compare(t.name, group, &steps, &mut met, "dredgr"));
        }
        diffs.extend(unmet(t.name, &met, "dredgr"));
    }
    let _ = std::fs::remove_dir_all(&*template);
    assert!(groups > 0);
    let replay_passed = diffs.is_empty();
    diffs.extend(answers.check(replay_passed));
    diffs.extend(requests.check(replay_passed));
    assert!(diffs.is_empty(), "{} differences from Jackett:\n{}", diffs.len(), diffs.join("\n"));
}

/// The harness's check: for a tracker recorded against both, Jackett's recording and
/// Prowlarr's give the user the same, but for the declared differences, the same ones the
/// replay meets.
#[test]
fn jackett_agrees_with_prowlarr_where_both_record() {
    let prowlarr = rig::root().join(format!("verify/golden/prowlarr-{}/native", rig::pin("PROWLARR_VERSION")));
    let mut diffs = Vec::new();
    let mut checked = 0;
    for r in REFERENCES {
        let Ok(text) = std::fs::read_to_string(prowlarr.join(format!("{}.json", r.tracker))) else { continue };
        checked += 1;
        let theirs: Value = serde_json::from_str(&text).expect("Prowlarr's golden");
        let (jackett, _) = golden(r);
        let mut met = Vec::new();
        for g in jackett["groups"].as_array().expect("groups") {
            let name = g["name"].as_str().expect("group name");
            let p = theirs["groups"]
                .as_array()
                .expect("groups")
                .iter()
                .find(|x| x["name"] == name)
                .unwrap_or_else(|| panic!("{}/{name}: not in Prowlarr's golden", r.tracker));
            let steps: Vec<(String, Outcome, Outcome)> = g["steps"]
                .as_array()
                .expect("steps")
                .iter()
                .zip(p["steps"].as_array().expect("steps"))
                .filter_map(|(j, p)| {
                    let jo = at_search(r.tracker, recorded(j, &golden_dir())?, j);
                    let po = if jo == Outcome::Skipped {
                        Outcome::Skipped
                    } else {
                        at_search(r.tracker, recorded(p, &prowlarr).unwrap_or(Outcome::Skipped), p)
                    };
                    Some((label(j).to_string(), jo, po))
                })
                .collect();
            diffs.extend(compare(r.tracker, name, &steps, &mut met, "Prowlarr"));
        }
        diffs.extend(unmet(r.tracker, &met, "Prowlarr"));
    }
    assert!(checked > 0, "no tracker recorded against both Jackett and Prowlarr");
    assert!(
        diffs.is_empty(),
        "{} differences between Jackett's and Prowlarr's recordings:\n{}",
        diffs.len(),
        diffs.join("\n")
    );
}

/// Every declared difference names its entries in `verify/EXPLAINED.toml`, and they are there.
#[test]
fn every_declared_difference_is_explained() {
    let explained = std::fs::read_to_string(rig::root().join("verify/EXPLAINED.toml")).expect("EXPLAINED.toml");
    for row in DIFFERENT {
        for name in row.4.split(", ") {
            assert!(
                explained.contains(&format!("what = \"{name}: ")),
                "{row:?}: {name} is not in verify/EXPLAINED.toml"
            );
        }
    }
}

/// What the API says of a tracker recorded against Jackett alone (`/definitions`) is what its
/// golden shows: listed as Jackett-only, the Jackett it was compared with, the differences
/// declared in EXPLAINED.
#[test]
fn jackett_only_trackers_say_so() {
    let explained = std::fs::read_to_string(rig::root().join("verify/EXPLAINED.toml")).expect("EXPLAINED.toml");
    let names: Vec<&str> = native::JACKETT_ONLY.iter().map(|t| t.name).collect();
    assert_eq!(names, dredgr_native::JACKETT_ONLY, "the trackers recorded against Jackett alone");
    for t in native::JACKETT_ONLY {
        let spec =
            dredgr_native::spec(t.name).unwrap_or_else(|| panic!("{}: not a native tracker of dredgr's", t.name));
        assert_eq!(spec.compared_with, rig::pin("JACKETT_VERSION"), "{}: compared_with", t.name);
        assert!(REFERENCES.iter().any(|r| r.tracker == t.name), "{}: not recorded against Jackett", t.name);
        for d in spec.declared {
            assert!(explained.contains(&format!("what = \"{d}: ")), "{}: {d} is not in verify/EXPLAINED.toml", t.name);
        }
    }
}
