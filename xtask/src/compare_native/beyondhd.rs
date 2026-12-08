//! BeyondHD: the model of its API and the case table. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/BeyondHD.cs` speaks it: no login; every search is `POST
//! <base>api/torrents/<api key>` with a JSON body holding `action`, the RSS key, the settings'
//! filters (freeleech, limited, refund, rewind, types), the term, one id (IMDb, or TMDb as
//! `movie/<id>`), the site's categories and `page`; the answer `{"status_code": 1, "results":
//! [torrents]}`, a `status_code` of 0 a failure with its `status_message`; "Invalid API Key"
//! anywhere in the answer a refused key. A file is the torrent's `download_url`, the RSS key in it,
//! fetched as linked. Prowlarr drops releases whose title lacks the term's words
//! (`IndexerBase.FilterReleasesByQuery`, read for its rule) and sorts by date, newest first. The
//! answer's shape (field names, the date as `yyyy-MM-dd HH:mm:ss`) from Prowlarr's classes; no
//! account and no public API page: the values' kinds are assumed (booleans as JSON booleans).
//!
//! Keys are fake and of the 32 characters Prowlarr's validator wants.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "beyondhd",
    implementation: "BeyondHD",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

pub(super) const API_KEY: &str = "dredgr-api-key-fake-0000-0000-01";
pub(super) const RSS_KEY: &str = "dredgr-rss-key-fake-0000-0000-01";

pub(super) fn torrents_path() -> String {
    format!("api/torrents/{API_KEY}")
}

/// The settings every group adds with, and `extra` (fake: the site's answers do not depend on
/// them).
pub(super) fn creds(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("apiKey", json!(API_KEY)), ("rssKey", json!(RSS_KEY))];
    s.extend(extra.iter().cloned());
    s
}

/// A torrent as the API sends it: every field of Prowlarr's `BeyondHDTorrent` and a few it does
/// not read.
pub(super) fn torrent(id: u32, name: &str, category: &str, created: &str) -> Value {
    json!({
        "id": id, "name": name, "folder_name": name.replace(' ', "."), "info_hash": format!("{:040x}", u64::from(id) * 7919),
        "size": 8_589_934_592u64 + u64::from(id), "uploaded_by": "someone", "category": category, "type": "1080p",
        "seeders": 25, "leechers": 4, "times_completed": 140,
        "imdb_id": "tt0111161", "tmdb_id": "movie/278", "bhd_rating": 7.5, "tmdb_rating": 8.1, "imdb_rating": 9.3,
        "tv_pack": false, "promo25": false, "promo50": false, "promo75": false, "freeleech": false, "rewind": false,
        "refund": false, "limited": false, "rescue": false, "bumped_at": created, "created_at": created,
        "url": format!("{{BASE}}torrents/{}.{id}", name.to_lowercase().replace(' ', "-")),
        "download_url": format!("{{BASE}}torrent/download/auto.{id}.{RSS_KEY}"),
        "dv": false, "hdr10": false, "hdr10+": false, "hlg": false, "commentary": false,
        "audios": "English, French", "subtitles": "English,Spanish", "internal": false, "exclusive": false,
    })
}

/// The torrents of the `rows` group, in the site's order (not by date): every branch of
/// Prowlarr's parser (the factors by freeleech, limited and promotions, the flags, the
/// categories by name, the ids, the languages), two of one date (the sort's ties).
pub(super) fn torrents() -> Vec<Value> {
    let mut t = vec![
        torrent(2203, "Some Film 2019 1080p BluRay x264-GRP", "Movies", "2026-11-10 12:34:56"),
        torrent(2101, "Some Show S01E02 1080p WEB-DL", "TV", "2026-11-12 08:00:00"),
        torrent(2305, "Some Film 2019 2160p Remux", "Movies", "2026-11-01 00:00:00"),
        torrent(2004, "Other Movie 2020 720p", "Movies", "2026-11-10 12:34:56"),
        torrent(2450, "Half Film 2020 1080p", "Movies", "2026-11-05 10:00:00"),
        torrent(2022, "Quarter Show S02 1080p", "TV", "2026-11-06 11:00:00"),
        torrent(2777, "Limited Film 2018 1080p", "Movies", "2026-11-07 12:00:00"),
        torrent(2500, "Inside Film 2022 720p", "movies", "2026-11-08 13:00:00"),
        torrent(2600, "Music Video 2020", "Music", "2026-11-09 14:00:00"),
        torrent(2650, "Strasse Film 2021", "Movies", "2026-11-03 15:00:00"),
        torrent(2700, "Zero Counts x_y 2020", "TV", "2026-11-04 16:00:00"),
        torrent(2750, "Free Half Film 2020", "Movies", "2026-11-02 17:00:00"),
        torrent(2800, "Café & <Spécial> \"Quoted\" 2018", "Movies", "2026-11-11 18:00:00"),
    ];
    t[1]["imdb_id"] = json!("tt0320037");
    t[1]["tmdb_id"] = json!("tv/1396");
    t[5]["tmdb_id"] = json!("tv/abc");
    t[5]["imdb_id"] = json!("");
    t[8]["imdb_id"] = Value::Null;
    t[8]["tmdb_id"] = Value::Null;
    t[10]["tmdb_id"] = json!("1396");
    t[2]["freeleech"] = json!(true);
    t[3]["promo25"] = json!(true);
    t[4]["promo50"] = json!(true);
    t[5]["promo75"] = json!(true);
    t[6]["limited"] = json!(true);
    t[11]["freeleech"] = json!(true);
    t[11]["promo50"] = json!(true);
    t[7]["internal"] = json!(true);
    t[7]["exclusive"] = json!(true);
    t[9]["exclusive"] = json!(true);
    t[3]["audios"] = json!(" English ,, French ,");
    t[3]["subtitles"] = json!("");
    t[4]["audios"] = Value::Null;
    t[4]["subtitles"] = Value::Null;
    t[10]["seeders"] = json!(0);
    t[10]["leechers"] = json!(0);
    t[10]["times_completed"] = json!(0);
    t[10]["size"] = json!(0);
    t[10]["url"] = Value::Null;
    t[11]["info_hash"] = Value::Null;
    t
}

pub(super) fn answer(torrents: &[Value]) -> String {
    json!({"status_code": 1, "status_message": "Success", "page": 1, "results": torrents, "total_pages": 1, "total_results": torrents.len(), "success": true}).to_string()
}

pub(super) fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "POST", "path": torrents_path(), "status": status, "content_type": content_type, "body": body})
}

/// The site with `search` the answer to every search and a file at each torrent's download link.
pub(super) fn site_with(search: Value) -> Value {
    let mut routes = Vec::new();
    for t in torrents() {
        routes.push(json!({"method": "GET", "path": format!("torrent/download/auto.{}.{RSS_KEY}", t["id"]), "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
    }
    routes.push(search);
    json!({"kind": "json", "total": 0, "routes": routes})
}

pub(super) fn site(torrents: &[Value]) -> Value {
    site_with(search_route(200, "application/json", &answer(torrents)))
}

/// The site refusing the key: Prowlarr's parser looks for "Invalid API Key" in the answer
/// (assumed: the site's JSON with a status of 0 saying so).
fn refused() -> Value {
    site_with(search_route(
        200,
        "application/json",
        r#"{"status_code":0,"status_message":"Invalid API Key","success":false}"#,
    ))
}

fn few() -> Vec<Value> {
    torrents()[..3].to_vec()
}

/// The site's file of torrent `id` answered by `route` instead (its path kept).
fn file_answer(id: u32, route: &Value) -> Value {
    let mut s = site(&few());
    let path = format!("torrent/download/auto.{id}.{RSS_KEY}");
    let r = s["routes"]
        .as_array_mut()
        .expect("routes")
        .iter_mut()
        .find(|r| r["path"] == path.as_str())
        .expect("the file's route");
    *r = route.clone();
    r["path"] = json!(path);
    r["method"] = json!("GET");
    s
}

fn groups() -> Vec<Group> {
    let mut g = vec![
        // Split so they run at once: Prowlarr waits 2 s between requests.
        Group {
            name: "modes-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "Some Film")]),
                search("q-special", &[("t", "search"), ("q", "Café & co +1 \"quoted\" a’b–c 100%")]),
                search("spaces", &[("t", "search"), ("q", "  lead  and   trail  ")]),
                search("movie-rss", &[("t", "movie")]),
                search("movie-q", &[("t", "movie"), ("q", "Some Film: The Return (2019)")]),
                search("movie-q-special", &[("t", "movie"), ("q", "Café & co +1 \"quoted\" a’b–c 100% x_y")]),
            ],
        },
        Group {
            name: "modes-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt0111161")]),
                search("movie-imdb-q", &[("t", "movie"), ("imdbid", "tt0111161"), ("q", "Some Film")]),
                search("movie-imdb-bare", &[("t", "movie"), ("imdbid", "111161")]),
                search("movie-tmdb", &[("t", "movie"), ("tmdbid", "278"), ("q", "Some Film")]),
                search("movie-tmdb-only", &[("t", "movie"), ("tmdbid", "278")]),
                search("movie-ids", &[("t", "movie"), ("imdbid", "tt0111161"), ("tmdbid", "278")]),
                search("music", &[("t", "music"), ("q", "Some Album")]),
                search("book", &[("t", "book"), ("q", "Some Book")]),
            ],
        },
        Group {
            name: "modes-c",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Caps,
                search("tv-rss", &[("t", "tvsearch")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "Some Show")]),
                search("tv-q-special", &[("t", "tvsearch"), ("q", "Café & co: +1 \"quoted\"")]),
                search("tv-season", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1")]),
                search("tv-season-ep", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
                search("tv-daily", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "2024"), ("ep", "11/05")]),
                search("tv-ep-only", &[("t", "tvsearch"), ("q", "Some Show"), ("ep", "2")]),
            ],
        },
        Group {
            name: "modes-d",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt0320037"), ("q", "Some Show")]),
                search("tv-imdb-only", &[("t", "tvsearch"), ("imdbid", "tt0320037"), ("season", "1"), ("ep", "2")]),
                search("tv-tvdb", &[("t", "tvsearch"), ("tvdbid", "71998"), ("q", "Some Show")]),
                search("tv-tmdb", &[("t", "tvsearch"), ("tmdbid", "1396"), ("q", "Some Show")]),
                search("tv-daily-bad", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "2024"), ("ep", "13/45")]),
                search("tv-daily-blank", &[("t", "tvsearch"), ("season", "2024"), ("ep", "11/05")]),
                search("tv-season0", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "0")]),
                search("tv-abs", &[("t", "tvsearch"), ("q", "Some Show 12")]),
            ],
        },
        Group {
            name: "filter-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("one", &[("t", "search"), ("q", "film")]),
                search("common", &[("t", "search"), ("q", "the FILM")]),
                search("four", &[("t", "search"), ("q", "Some Film 2019 GRP")]),
                search("short", &[("t", "search"), ("q", "a b")]),
                search("all-common", &[("t", "search"), ("q", "AND of")]),
                search("underscore", &[("t", "search"), ("q", "x_y")]),
                search("dash", &[("t", "search"), ("q", "Film-2019")]),
            ],
        },
        Group {
            name: "filter-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("accent-case", &[("t", "search"), ("q", "CAFÉ")]),
                search("accent", &[("t", "search"), ("q", "spécial")]),
                search("sharp-s", &[("t", "search"), ("q", "straße")]),
                search("none", &[("t", "search"), ("q", "zzz")]),
                search("two-letters", &[("t", "search"), ("q", "Ab")]),
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt0111161"), ("q", "zzz")]),
                search("movie-tmdb", &[("t", "movie"), ("tmdbid", "278"), ("q", "zzz")]),
            ],
        },
        Group {
            name: "filter-c",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("tv", &[("t", "tvsearch"), ("q", "zzz")]),
                search("tv-season", &[("t", "tvsearch"), ("q", "zzz"), ("season", "1")]),
                search("tv-ep", &[("t", "tvsearch"), ("q", "zzz"), ("ep", "2")]),
                search("tv-imdb", &[("t", "tvsearch"), ("q", "zzz"), ("imdbid", "tt0320037")]),
                search("tv-two", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
                search("movie", &[("t", "movie"), ("q", "Some zzz")]),
            ],
        },
        Group {
            name: "cats-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("movies", &[("t", "search"), ("cat", "2000")]),
                search("tv", &[("t", "search"), ("cat", "5000")]),
                search("movies-hd", &[("t", "movie"), ("cat", "2040")]),
                search("tv-sd", &[("t", "tvsearch"), ("cat", "5030")]),
                search("mixed", &[("t", "search"), ("cat", "5000,2000")]),
            ],
        },
        Group {
            name: "cats-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("custom", &[("t", "search"), ("cat", "100001")]),
                search("custom-tv", &[("t", "search"), ("cat", "100002")]),
                search("unmapped", &[("t", "search"), ("cat", "3000")]),
                search("part-mapped", &[("t", "search"), ("cat", "3000,5000")]),
            ],
        },
        Group {
            name: "paging",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("limit-offset", &[("t", "search"), ("limit", "20"), ("offset", "40")]),
                search("offset-only", &[("t", "search"), ("offset", "50")]),
                search("limit-0", &[("t", "search"), ("limit", "0"), ("offset", "50")]),
                search("limit-uneven", &[("t", "search"), ("limit", "30"), ("offset", "45")]),
                search("limit-big", &[("t", "search"), ("limit", "5000"), ("offset", "100")]),
                search("offset-small", &[("t", "tvsearch"), ("limit", "100"), ("offset", "1")]),
            ],
        },
        Group {
            name: "rows",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                Step::Grab { item: 2 },
                search("tv", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
            ],
        },
        // The settings' filters are sent in the body; freeleech and limited only drop the rest
        // (both at once leave no release: the add is refused, observed).
        Group {
            name: "filters",
            settings: creds(&[
                ("freeleechOnly", json!(true)),
                ("refundOnly", json!(true)),
                ("rewindOnly", json!(true)),
                ("searchTypes", json!([8, 0, 17])),
            ]),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "film"), ("cat", "2000")]),
            ],
        },
        Group {
            name: "freeleech",
            settings: creds(&[("freeleechOnly", json!(true))]),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "limited",
            settings: creds(&[("limitedOnly", json!(true)), ("searchTypes", json!([3]))]),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "creds-spaces",
            settings: vec![
                ("apiKey", json!(format!(" {} ", &API_KEY[..30]))),
                ("rssKey", json!(format!(" {} ", &RSS_KEY[..30]))),
            ],
            steps: vec![Step::Site { site: site(&few()) }, Step::Add { force: false }],
        },
        Group {
            name: "test-fails",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: refused() },
                Step::Add { force: false },
                Step::Site { site: site(&few()) },
                Step::Retry,
                Step::Test,
            ],
        },
        Group {
            name: "force-fails",
            settings: creds(&[]),
            steps: vec![Step::Site { site: refused() }, Step::Add { force: true }],
        },
        Group {
            name: "add-empty",
            settings: creds(&[]),
            steps: vec![Step::Site { site: site(&[]) }, Step::Add { force: false }],
        },
        Group {
            name: "key-revoked",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: refused() },
                search("after", &[("t", "search"), ("q", "film")]),
                Step::Test,
            ],
        },
    ];
    for (name, settings, force) in [
        ("add-none", Vec::new(), false),
        ("add-blank", vec![("apiKey", json!("  ")), ("rssKey", json!("  "))], false),
        ("add-no-rss", vec![("apiKey", json!(API_KEY))], false),
        ("add-key-short", vec![("apiKey", json!(&API_KEY[..31])), ("rssKey", json!(RSS_KEY))], false),
        ("add-rss-long", vec![("apiKey", json!(API_KEY)), ("rssKey", json!(format!("{RSS_KEY}x")))], false),
        ("add-key-blank32", vec![("apiKey", json!(" ".repeat(32))), ("rssKey", json!(RSS_KEY))], false),
        ("add-key-wide", vec![("apiKey", json!(format!("{}é", &API_KEY[..31]))), ("rssKey", json!(RSS_KEY))], false),
        ("add-none-force", Vec::new(), true),
        ("add-short-force", vec![("apiKey", json!(&API_KEY[..31])), ("rssKey", json!(RSS_KEY))], true),
    ] {
        g.push(Group { name, settings, steps: vec![Step::Site { site: site(&few()) }, Step::Add { force }] });
    }
    // A file answered otherwise; a search after it: whether the grab backed the indexer off.
    let files: [(&'static str, Value); 7] = [
        ("grab-403", json!({"status": 403, "content_type": "text/html", "body": "<html>Forbidden</html>"})),
        ("grab-404", json!({"status": 404, "content_type": "text/html", "body": "<html>Not found</html>"})),
        ("grab-500", json!({"status": 500, "content_type": "text/html", "body": "<html>Error</html>"})),
        ("grab-html", json!({"status": 200, "content_type": "text/html; charset=utf-8", "body": "<html>login</html>"})),
        ("grab-bad", json!({"status": 200, "content_type": "application/x-bittorrent", "body": BAD_TORRENT})),
        (
            "grab-magnet",
            json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "magnet:?xt=urn:btih:0000000000000000000000000000000000000066&dn=x"]], "body": ""}),
        ),
        (
            "grab-redirect",
            json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "{BASE}files/moved.torrent"]], "body": ""}),
        ),
    ];
    let grabbed = 2203;
    for (name, route) in files {
        let mut s = file_answer(grabbed, &route);
        if name == "grab-redirect" {
            s["routes"].as_array_mut().expect("routes").push(json!({"path": "files/moved.torrent", "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
        }
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: s },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 1 },
                search("after", &[("t", "search"), ("q", "film")]),
            ],
        });
    }
    // A search answered otherwise, after an add on a working site; a search after it: whether
    // the failure backed the indexer off.
    let ok = |body: String| search_route(200, "application/json", &body);
    let few_json = || serde_json::to_string(&few()).expect("JSON");
    let failing: [(&'static str, Value); 31] = [
        ("e401", search_route(401, "application/json", r#"{"status_code":0,"status_message":"Unauthenticated."}"#)),
        ("e403", search_route(403, "text/html", "<html>Forbidden</html>")),
        ("e404", search_route(404, "text/html", "<html>Not found</html>")),
        ("e429", search_route(429, "text/plain", "Too many requests")),
        ("e500", search_route(500, "text/html", "<html>Server Error</html>")),
        ("e503", search_route(503, "text/html", "<html>Unavailable</html>")),
        ("html", search_route(200, "text/html; charset=utf-8", "<html>blocked</html>")),
        ("html-maintenance", search_route(200, "text/html", "<html>Site Maintenance</html>")),
        ("notjson", ok(r#"{"status_code": 1, "results": ["#.into())),
        ("invalid-key", ok(r#"{"status_code":0,"status_message":"Invalid API Key"}"#.into())),
        (
            "invalid-key-case",
            ok(format!(r#"{{"status_code":1,"status_message":"invalid api key","results":{}}}"#, few_json())),
        ),
        ("invalid-key-text", search_route(200, "text/plain", "Invalid API Key")),
        ("status-0", ok(r#"{"status_code":0,"status_message":"Something went wrong","success":false}"#.into())),
        ("status-2", ok(format!(r#"{{"status_code":2,"results":{}}}"#, few_json()))),
        ("status-text", ok(format!(r#"{{"status_code":"1","results":{}}}"#, few_json()))),
        ("status-null", ok(format!(r#"{{"status_code":null,"results":{}}}"#, few_json()))),
        ("status-missing", ok(format!(r#"{{"results":{}}}"#, few_json()))),
        ("status-bool", ok(format!(r#"{{"status_code":true,"results":{}}}"#, few_json()))),
        ("results-null", ok(r#"{"status_code":1,"results":null}"#.into())),
        ("results-missing", ok(r#"{"status_code":1}"#.into())),
        ("results-object", ok(r#"{"status_code":1,"results":{"id":1}}"#.into())),
        ("results-empty", ok(r#"{"status_code":1,"results":[]}"#.into())),
        ("results-not-objects", ok(r#"{"status_code":1,"results":[1,2]}"#.into())),
        ("charset", search_route(200, "application/json; charset=utf-8", &answer(&few()))),
        ("text-plain", search_route(200, "text/plain", &answer(&few()))),
        ("json-suffix", search_route(200, "application/json-patch+json", &answer(&few()))),
        ("json-upper", search_route(200, "Application/JSON", &answer(&few()))),
        ("message-ok", ok(format!(r#"{{"status_code":1,"status_message":"All good","results":{}}}"#, few_json()))),
        ("keys-case", ok(format!(r#"{{"STATUS_CODE":1,"Results":{}}}"#, few_json()))),
        ("keys-camel", ok(format!(r#"{{"statusCode":1,"results":{}}}"#, few_json()))),
        ("array", ok(few_json())),
    ];
    for (name, route) in failing {
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site_with(route) },
                search("keyword", &[("t", "search"), ("q", "film")]),
                Step::Site { site: site(&few()) },
                search("after", &[("t", "search"), ("q", "film")]),
            ],
        });
    }
    // Torrent 2203 (the first) in other shapes, each in a group of its own (a failure backs the
    // indexer off), with two others after it: which fail the search, which are read and how.
    let variants: [(&'static str, &'static str, Value); 60] = [
        ("name-null", "name", Value::Null),
        ("name-number", "name", json!(42)),
        ("name-blank", "name", json!("  ")),
        ("hash-null", "info_hash", Value::Null),
        ("hash-number", "info_hash", json!(12)),
        ("category-null", "category", Value::Null),
        ("category-upper", "category", json!("MOVIES")),
        ("category-other", "category", json!("Anime")),
        ("category-number", "category", json!(1)),
        ("type-number", "type", json!(3)),
        ("size-text", "size", json!("500 MB")),
        ("size-number-text", "size", json!("1234")),
        ("size-float", "size", json!(5.5)),
        ("size-null", "size", Value::Null),
        ("size-neg", "size", json!(-5)),
        ("times-text", "times_completed", json!("40")),
        ("times-null", "times_completed", Value::Null),
        ("times-neg", "times_completed", json!(-1)),
        ("seeders-text", "seeders", json!("30")),
        ("seeders-null", "seeders", Value::Null),
        ("seeders-neg", "seeders", json!(-3)),
        ("seeders-float", "seeders", json!(2.5)),
        ("leechers-big", "leechers", json!(3_000_000_000u64)),
        ("audios-number", "audios", json!(1)),
        ("audios-spaces", "audios", json!("  ")),
        ("subtitles-list", "subtitles", json!(["English"])),
        ("created-null", "created_at", Value::Null),
        ("created-text", "created_at", json!("yesterday")),
        ("created-z", "created_at", json!("2026-11-10T12:34:56Z")),
        ("created-t", "created_at", json!("2026-11-10T12:34:56")),
        ("created-offset", "created_at", json!("2026-11-10T12:34:56+05:30")),
        ("created-micro", "created_at", json!("2026-11-10T12:34:56.000000Z")),
        ("created-date", "created_at", json!("2026-11-10")),
        ("created-number", "created_at", json!(1_762_770_000)),
        ("download-null", "download_url", Value::Null),
        ("download-number", "download_url", json!(7)),
        ("url-null", "url", Value::Null),
        ("imdb-null", "imdb_id", Value::Null),
        ("imdb-bare", "imdb_id", json!("0111161")),
        ("imdb-text", "imdb_id", json!("x")),
        ("imdb-suffix", "imdb_id", json!("tt0111161x")),
        ("imdb-number", "imdb_id", json!(111_161)),
        ("tmdb-bare", "tmdb_id", json!("278")),
        ("tmdb-text", "tmdb_id", json!("movie/abc")),
        ("tmdb-extra", "tmdb_id", json!("movie/278/extra")),
        ("tmdb-partial", "tmdb_id", json!("movie/12x")),
        ("tmdb-empty", "tmdb_id", json!("movie/")),
        ("tmdb-number", "tmdb_id", json!(278)),
        ("freeleech-1", "freeleech", json!(1)),
        ("freeleech-text", "freeleech", json!("true")),
        ("freeleech-null", "freeleech", Value::Null),
        ("promo25-0", "promo25", json!(0)),
        ("limited-text", "limited", json!("1")),
        ("internal-1", "internal", json!(1)),
        ("exclusive-null", "exclusive", Value::Null),
        ("missing", "seeders", json!("__missing__")),
        ("name-missing", "name", json!("__missing__")),
        ("created-missing", "created_at", json!("__missing__")),
        ("download-missing", "download_url", json!("__missing__")),
        ("keys-upper", "NAME", json!("__upper__")),
    ];
    for (case, field, value) in variants {
        let mut t = few();
        if value == "__missing__" && case == "missing" {
            for k in [
                "seeders",
                "leechers",
                "size",
                "times_completed",
                "info_hash",
                "category",
                "imdb_id",
                "tmdb_id",
                "freeleech",
                "audios",
                "subtitles",
                "url",
            ] {
                t[0].as_object_mut().expect("torrent").remove(k);
            }
        } else if value == "__missing__" {
            t[0].as_object_mut().expect("torrent").remove(field);
        } else if value == "__upper__" {
            let upper: serde_json::Map<String, Value> =
                t[0].as_object().expect("torrent").iter().map(|(k, v)| (k.to_uppercase(), v.clone())).collect();
            t[0] = Value::Object(upper);
        } else {
            t[0][field] = value;
        }
        g.push(Group {
            name: case,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site(&t) },
                search(case, &[("t", "search")]),
            ],
        });
    }
    g
}

/// The second phase, on the stepped clock: the back-off after each of the site's failures, a
/// refused key and an error status, the answers during it, the search once it ran out.
fn clocked() -> Vec<Group> {
    let q = |case: &'static str| search(case, &[("t", "search"), ("q", "film")]);
    let failing = |status: u16, content_type: &str, body: &str, retry_after: Option<&str>| {
        let mut r = search_route(status, content_type, body);
        if let Some(after) = retry_after {
            r["headers"] = json!([["Retry-After", after]]);
        }
        site_with(r)
    };
    let group = |name: &'static str, failing: Value| Group {
        name,
        settings: creds(&[]),
        steps: vec![
            Step::Site { site: site(&few()) },
            Step::Add { force: false },
            q("first"),
            Step::Site { site: failing },
            q("limited"),
            q("held"),
            Step::Caps,
            Step::Grab { item: 0 },
            Step::Site { site: site(&few()) },
            Step::Past,
            q("after"),
        ],
    };
    vec![
        group("c-403", failing(403, "text/html", "<html>Forbidden</html>", None)),
        group("c-429-after", failing(429, "text/plain", "Too many requests", Some("120"))),
        group("c-503", failing(503, "text/html", "<html>Unavailable</html>", None)),
        group(
            "c-401",
            failing(401, "application/json", r#"{"status_code":0,"status_message":"Unauthenticated."}"#, None),
        ),
        group("c-invalid-key", refused()),
        group(
            "c-status-0",
            failing(200, "application/json", r#"{"status_code":0,"status_message":"Something went wrong"}"#, None),
        ),
    ]
}

/// What the recording shows of Prowlarr's BeyondHD (goldens `native/beyondhd.json` and
/// `native/beyondhd-clock.json`): the rules dredgr's follows unless a difference is
/// declared.
#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::super::{Phase, digest};
    use super::{API_KEY, RSS_KEY};
    use crate::rig;

    fn golden(phase: Phase) -> Value {
        let path = rig::root().join(format!(
            "verify/golden/prowlarr-{}/native/{}.json",
            rig::pin("PROWLARR_VERSION"),
            phase.stem(&super::TRACKER)
        ));
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).expect("golden")).expect("JSON");
        assert_eq!(
            doc["digest"],
            digest(&super::TRACKER, phase).as_str(),
            "the model changed: `cargo xt compare native beyondhd`"
        );
        doc
    }

    fn step<'a>(doc: &'a Value, g: &str, kind: &str, case: Option<&str>) -> &'a Value {
        let group = doc["groups"]
            .as_array()
            .expect("groups")
            .iter()
            .find(|x| x["name"] == g)
            .unwrap_or_else(|| panic!("no group {g}"));
        group["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .find(|s| s["step"] == kind && case.is_none_or(|c| s["case"] == c))
            .unwrap_or_else(|| panic!("{g} {kind} {case:?}"))
    }

    /// Each request's body without `action` and the RSS key, as compact JSON.
    fn bodies(s: &Value) -> Vec<String> {
        s["upstream"]
            .as_array()
            .expect("upstream")
            .iter()
            .map(|u| {
                assert_eq!(
                    (u["method"].as_str(), u["uri"].as_str()),
                    (Some("POST"), Some(format!("/api/torrents/{API_KEY}").as_str()))
                );
                assert_eq!(u["headers"], json!([["accept", "application/json"], ["content-type", "application/json"]]));
                let mut body: Value = serde_json::from_str(u["body"].as_str().expect("body")).expect("JSON body");
                let o = body.as_object_mut().expect("object");
                assert_eq!((o.remove("action"), o.remove("rsskey")), (Some(json!("search")), Some(json!(RSS_KEY))));
                body.to_string()
            })
            .collect()
    }

    fn titles(s: &Value) -> Vec<String> {
        s["items"]
            .as_array()
            .map(|i| i.iter().map(|x| x["title"].as_str().unwrap_or("").to_string()).collect())
            .unwrap_or_default()
    }

    /// The bodies: the term cleaned and trimmed, a show's with its episode or a daily show's
    /// date; one id (IMDb before TMDb as `movie/<id>`); categories mapped; `page` counted from 1;
    /// music and book asked with their term; an id or category the caps lack asks nothing.
    #[test]
    fn beyondhd_asks_prowlarrs_bodies() {
        let doc = golden(Phase::Cases);
        let want: &[(&str, &str, &[&str])] = &[
            ("modes-a", "spaces", &[r#"{"search":"lead  and   trail"}"#]),
            ("modes-a", "movie-q", &[r#"{"search":"Some Film The Return (2019)"}"#]),
            ("modes-b", "movie-ids", &[r#"{"imdb_id":"tt0111161"}"#]),
            ("modes-b", "movie-tmdb", &[r#"{"search":"Some Film","tmdb_id":"movie/278"}"#]),
            ("modes-b", "music", &[r#"{"search":"Some Album"}"#]),
            ("modes-c", "tv-daily", &[r#"{"search":"Some Show 2024-11-05"}"#]),
            ("modes-d", "tv-daily-bad", &[r#"{"search":"Some Show S2024E1345"}"#]),
            ("modes-d", "tv-imdb-only", &[r#"{"imdb_id":"tt0320037","search":"S01E02"}"#]),
            ("modes-d", "tv-tvdb", &[]),
            ("cats-a", "mixed", &[r#"{"categories":[1,2]}"#]),
            ("cats-a", "movies-hd", &[]),
            ("cats-b", "part-mapped", &[r#"{"categories":[2]}"#]),
            ("paging", "limit-offset", &[r#"{"page":3}"#]),
            ("paging", "offset-only", &["{}"]),
            (
                "filters",
                "keyword",
                &[
                    r#"{"categories":[1],"freeleech":1,"refund":1,"rewind":1,"search":"film","types":["1080p","UHD 100","Other"]}"#,
                ],
            ),
        ];
        for (g, case, expected) in want {
            let s = step(&doc, g, "search", Some(case));
            assert_eq!(bodies(s), expected.iter().map(|c| c.to_string()).collect::<Vec<_>>(), "{g} {case}");
            assert_eq!(s["status"], 200, "{g} {case}");
        }
        let key_uri = |g: &str| step(&doc, g, "add", None)["upstream"][0]["uri"].clone();
        assert_eq!(
            key_uri("creds-spaces"),
            format!("/api/torrents/%20{}", &API_KEY[..30]),
            "a leading space escaped, a trailing one gone"
        );
        assert_eq!(key_uri("add-key-wide"), format!("/api/torrents/{}%C3%A9", &API_KEY[..31]), "UTF-8 escaped");
        for g in ["add-key-short", "add-rss-long", "add-short-force"] {
            assert!(
                step(&doc, g, "add", None)["errors"][0]["errorMessage"]
                    .as_str()
                    .is_some_and(|m| m.contains("must be 32 characters in length")),
                "{g}"
            );
        }
    }

    /// Rows: newest first, ties in the site's order; no title or a category the site's map lacks
    /// dropped; the term's words filter titles unless the search has an id; which values fail
    /// the search (System.Text.Json: no texts for numbers, no numbers for texts, numbers for
    /// booleans).
    #[test]
    fn beyondhd_reads_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let rss = step(&doc, "rows", "search", Some("rss"));
        assert_eq!(
            titles(rss)[..4],
            [
                "Some Show S01E02 1080p WEB-DL",
                "Café & <Spécial> \"Quoted\" 2018",
                "Some Film 2019 1080p BluRay x264-GRP",
                "Other Movie 2020 720p"
            ]
        );
        assert_eq!(titles(rss).len(), 12);
        for (g, case, n) in [
            ("filter-a", "one", 7),
            ("filter-a", "common", 7),
            ("filter-a", "four", 2),
            ("filter-a", "short", 0),
            ("filter-a", "all-common", 0),
            ("filter-b", "accent-case", 1),
            ("filter-b", "sharp-s", 0),
            ("filter-b", "movie-imdb", 12),
            ("filter-c", "tv-season", 0),
            ("filter-c", "tv-imdb", 12),
            ("filter-c", "tv-two", 1),
        ] {
            assert_eq!(titles(step(&doc, g, "search", Some(case))).len(), n, "{g} {case}");
        }
        for case in [
            "name-number",
            "category-number",
            "type-number",
            "size-text",
            "size-null",
            "seeders-float",
            "leechers-big",
            "subtitles-list",
            "created-null",
            "created-missing",
            "imdb-number",
            "freeleech-text",
            "freeleech-null",
            "exclusive-null",
        ] {
            assert_eq!(step(&doc, case, "search", Some(case))["status"], 429, "{case}");
        }
        for (case, items) in [
            ("name-null", 2),
            ("category-other", 2),
            ("freeleech-1", 3),
            ("keys-upper", 3),
            ("download-null", 3),
            ("size-number-text", 3),
            ("seeders-text", 3),
            ("times-text", 3),
        ] {
            assert_eq!(titles(step(&doc, case, "search", Some(case))).len(), items, "{case}");
        }
    }

    /// Failures: 401 asked twice, 5xx three times; "Invalid API Key" in any case, a status of 0
    /// or none and an answer that is not JSON by its type (`Application/JSON` too) fail (a status
    /// written as text is read); every failure the generic ladder (403 too), 429 by its
    /// `Retry-After`.
    #[test]
    fn beyondhd_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, asks) in [
            ("e401", 2),
            ("e500", 3),
            ("e503", 3),
            ("e403", 1),
            ("html", 1),
            ("text-plain", 1),
            ("invalid-key-case", 1),
            ("status-missing", 1),
            ("results-null", 1),
            ("json-upper", 1),
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), s["upstream"].as_array().map(Vec::len)), (Some(429), Some(asks)), "{g}");
        }
        for g in ["status-2", "status-text", "charset", "json-suffix", "keys-case", "results-empty"] {
            assert_eq!(step(&doc, g, "search", Some("keyword"))["status"], 200, "{g}");
        }
        assert!(
            step(&doc, "test-fails", "add", None)["errors"][0]["errorMessage"]
                .as_str()
                .is_some_and(|m| m.contains("API Key invalid or not authorized"))
        );
        let clock = golden(Phase::Clocked);
        for (g, backoff, asks) in [
            ("c-403", 60, 1),
            ("c-429-after", 300, 1),
            ("c-503", 60, 3),
            ("c-401", 60, 2),
            ("c-invalid-key", 60, 1),
            ("c-status-0", 60, 1),
        ] {
            let s = step(&clock, g, "search", Some("limited"));
            assert_eq!(
                (s["indexer_status"]["backoff_s"].as_i64(), s["upstream"].as_array().map(Vec::len)),
                (Some(backoff), Some(asks)),
                "{g}"
            );
        }
    }
}
