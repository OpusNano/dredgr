//! FileList: the model of its API and the case table. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/FileList/*.cs` speaks it: no login; every search is
//! `GET <base>api.php?action=search-torrents|latest-torrents[&season=..]
//! [&episode=..][&type=imdb|name&query=..][&category=..][&freeleech=1]` with the user name and the
//! passkey as HTTP Basic credentials; the answer a JSON list of torrents, `{"error": ".."}` a
//! failure. A file is `download.php?id=<id>&passkey=<passkey>`, fetched as linked. Prowlarr
//! drops releases whose title lacks the term's words (`IndexerBase.FilterReleasesByQuery`, as
//! for BeyondHD). The torrent's fields from Prowlarr's `FileListTorrent`; the date as
//! `yyyy-MM-dd HH:mm:ss` in the site's zone (Prowlarr adds `+0300`; dredgr reads it in
//! Bucharest's, EXPLAINED `filelist-summer-time`). No account and no public API page: the
//! values' kinds (numbers for the flags, as the site's PHP is likely to give) and the refusal of
//! wrong credentials (401 with `{"error": ..}`) are assumed.
//!
//! The passkey is fake; its dashes keep it from looking like a secret to the pre-push check.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "filelist",
    implementation: "FileList",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

pub(super) const USER: &str = "dredgruser";
pub(super) const PASSKEY: &str = "dredgr-passkey-fake-0000-0001";

/// The path every search asks.
pub(super) const API: &str = "api.php";

/// The settings every group adds with, and `extra`.
pub(super) fn creds(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("username", json!(USER)), ("passkey", json!(PASSKEY))];
    s.extend(extra.iter().cloned());
    s
}

/// The `Authorization` header the site takes for `user` and `passkey` (UTF-8 bytes).
pub(super) fn basic(user: &str, passkey: &str) -> String {
    format!("Basic {}", crate::login::base64(format!("{user}:{passkey}").as_bytes()))
}

/// A torrent as the API sends it: every field of Prowlarr's `FileListTorrent` and a few it does
/// not read.
pub(super) fn torrent(id: u32, name: &str, category: &str, uploaded: &str) -> Value {
    json!({
        "id": id, "name": name, "imdb": "tt0111161", "freeleech": 0, "doubleup": 0, "upload_date": uploaded,
        "download_link": format!("{{BASE}}download.php?id={id}&passkey={PASSKEY}"), "size": 8_589_934_592u64 + u64::from(id),
        "internal": 0, "moderated": 1, "category": category, "seeders": 25, "leechers": 4, "times_completed": 140,
        "comments": 3, "files": 12, "small_description": "Drama, Thriller",
    })
}

/// The torrents of the `rows` group, in the site's order (not by date): every branch of
/// Prowlarr's parser (freeleech, double upload, internal, the IMDb id's shapes, categories by
/// name, one name with two categories, genres from the description), two of one date.
pub(super) fn torrents() -> Vec<Value> {
    let mut t = vec![
        torrent(3203, "Some Film 2019 1080p BluRay x264-GRP", "Movies HD", "2026-11-10 12:34:56"),
        torrent(3101, "Some Show S01E02 1080p WEB-DL", "TV-Series HD", "2026-11-12 08:00:00"),
        torrent(3305, "Some Film 2019 2160p Remux", "Movies 4K", "2026-11-01 00:00:00"),
        torrent(3004, "Other Movie 2020 720p", "Movies HD-RO", "2026-11-10 12:34:56"),
        torrent(3450, "Half Film 2020 1080p", "RO Dubbed", "2026-11-05 10:00:00"),
        torrent(3022, "Quarter Show S02 1080p", "TV-Series SD", "2026-11-06 11:00:00"),
        torrent(3777, "Limited Film 2018 1080p", "Movies Blu-Ray", "2026-11-07 12:00:00"),
        torrent(3500, "Inside Film 2022 720p", "movies hd", "2026-11-08 13:00:00"),
        torrent(3600, "Music Video 2020", "Videoclips", "2026-11-09 14:00:00"),
        torrent(3650, "Strasse Film 2021", "Movies SD", "2026-11-03 15:00:00"),
        torrent(3700, "Zero Counts x_y 2020", "Anime", "2026-11-04 16:00:00"),
        torrent(3750, "Free Half Film 2020", "Movies DVD", "2026-11-02 17:00:00"),
        torrent(3800, "Café & <Spécial> \"Quoted\" 2018", "Movies 3D", "2026-11-11 18:00:00"),
        torrent(3850, "Some Album 2019 FLAC", "FLAC", "2026-11-11 19:00:00"),
    ];
    t[1]["imdb"] = json!("tt0320037");
    t[3]["imdb"] = json!("0111161");
    t[4]["imdb"] = json!("tt");
    t[5]["imdb"] = json!("");
    t[6]["imdb"] = json!("TT0111161");
    t[8]["imdb"] = Value::Null;
    t[9]["imdb"] = json!("tt0111161x");
    t[2]["freeleech"] = json!(1);
    t[3]["doubleup"] = json!(1);
    t[6]["freeleech"] = json!(true);
    t[6]["doubleup"] = json!(true);
    t[7]["internal"] = json!(1);
    t[11]["freeleech"] = json!(1);
    t[11]["internal"] = json!(true);
    t[3]["small_description"] = json!(" Drama ,, Comedy ,");
    t[4]["small_description"] = json!("");
    t[12]["small_description"] = json!("Café & <b>bold</b>");
    t[10]["seeders"] = json!(0);
    t[10]["leechers"] = json!(0);
    t[10]["times_completed"] = json!(0);
    t[10]["files"] = json!(0);
    t[10]["size"] = json!(0);
    t
}

/// The site's answer to a search: `torrents` as a list.
pub(super) fn answer(torrents: &[Value]) -> String {
    Value::Array(torrents.to_vec()).to_string()
}

/// The route of every search answered `status` with `body`, for the default credentials.
pub(super) fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": API, "status": status, "content_type": content_type, "body": body, "needs_session": true})
}

/// The site taking `auth` as credentials, with `search` the answer to every search and a file
/// at `download.php` (any torrent).
pub(super) fn site_for(auth: &str, search: Value) -> Value {
    let file = json!({"method": "GET", "path": "download.php", "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT});
    json!({
        "kind": "json", "total": 0, "routes": [file, search],
        "session": {"cookie": "filelist_unused=1", "header": ["authorization", auth],
            "logged_out": {"status": 401, "content_type": "application/json", "body": r#"{"error":"Invalid credentials"}"#}},
    })
}

/// The site with the default credentials and `search` the answer to every search.
pub(super) fn site_with(search: Value) -> Value {
    site_for(&basic(USER, PASSKEY), search)
}

/// The site serving `torrents` to every search.
pub(super) fn site(torrents: &[Value]) -> Value {
    site_with(search_route(200, "application/json", &answer(torrents)))
}

/// The site taking other credentials than the indexer has: every search refused (401).
fn refused() -> Value {
    site_for(&basic(USER, "dredgr-passkey-fake-0000-0002"), search_route(200, "application/json", &answer(&few())))
}

/// The first three torrents: what most groups are served.
fn few() -> Vec<Value> {
    torrents()[..3].to_vec()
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
                search("music", &[("t", "music"), ("q", "Some Album")]),
                search("music-rss", &[("t", "music")]),
                search("book", &[("t", "book"), ("q", "Some Book")]),
                search("book-rss", &[("t", "book")]),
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
                search(
                    "tv-imdb-daily",
                    &[("t", "tvsearch"), ("imdbid", "tt0320037"), ("season", "2024"), ("ep", "11/05")],
                ),
                search("tv-tvdb", &[("t", "tvsearch"), ("tvdbid", "71998"), ("q", "Some Show")]),
                search("tv-daily-bad", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "2024"), ("ep", "13/45")]),
                search("tv-daily-blank", &[("t", "tvsearch"), ("season", "2024"), ("ep", "11/05")]),
                search("tv-season0", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "0")]),
                search("tv-season-only", &[("t", "tvsearch"), ("season", "3"), ("ep", "4")]),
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
            ],
        },
        Group {
            name: "filter-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("accent-case", &[("t", "search"), ("q", "CAFÉ")]),
                search("none", &[("t", "search"), ("q", "zzz")]),
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt0111161"), ("q", "zzz")]),
                search("tv", &[("t", "tvsearch"), ("q", "zzz")]),
                search("tv-season", &[("t", "tvsearch"), ("q", "zzz"), ("season", "1")]),
                search("tv-imdb", &[("t", "tvsearch"), ("q", "zzz"), ("imdbid", "tt0320037")]),
                search("tv-two", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
                search("tv-daily", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "2024"), ("ep", "11/05")]),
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
                search("tv-foreign", &[("t", "tvsearch"), ("cat", "5020")]),
                search("mixed", &[("t", "search"), ("cat", "5040,2040,2010")]),
            ],
        },
        Group {
            name: "cats-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("custom", &[("t", "search"), ("cat", "100004")]),
                search("custom-dubbed", &[("t", "search"), ("cat", "100028")]),
                search("unmapped", &[("t", "search"), ("cat", "3030")]),
                search("part-mapped", &[("t", "search"), ("cat", "3030,5000")]),
                search("audio", &[("t", "music"), ("cat", "3000")]),
            ],
        },
        // The site has no paging.
        Group {
            name: "paging",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("limit-offset", &[("t", "search"), ("limit", "20"), ("offset", "40")]),
                search("offset-only", &[("t", "search"), ("offset", "50")]),
                search("limit-0", &[("t", "search"), ("limit", "0"), ("offset", "50")]),
                search("limit-small", &[("t", "search"), ("q", "film"), ("limit", "2")]),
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
        Group {
            name: "freeleech",
            settings: creds(&[("freeleechOnly", json!(true))]),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "film"), ("cat", "2000")]),
            ],
        },
        Group {
            name: "creds-spaces",
            settings: vec![("username", json!(format!(" {USER} "))), ("passkey", json!(format!(" {PASSKEY} ")))],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
            ],
        },
        Group {
            name: "creds-wide",
            settings: vec![("username", json!("dredgrusér")), ("passkey", json!("dredgr-passkey-fake-é&=+ 1"))],
            steps: vec![
                Step::Site {
                    site: site_for(
                        &basic("dredgrusér", "dredgr-passkey-fake-é&=+ 1"),
                        search_route(200, "application/json", &answer(&few())),
                    ),
                },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "creds-latin1",
            settings: vec![("username", json!("dredgrusér")), ("passkey", json!("dredgr-passkey-fake-ł"))],
            steps: vec![
                Step::Site {
                    site: site_for(
                        &basic("dredgrusér", "dredgr-passkey-fake-ł"),
                        search_route(200, "application/json", &answer(&few())),
                    ),
                },
                Step::Add { force: false },
            ],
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
        ("add-blank", vec![("username", json!("  ")), ("passkey", json!("  "))], false),
        ("add-no-passkey", vec![("username", json!(USER))], false),
        ("add-no-user", vec![("passkey", json!(PASSKEY))], false),
        ("add-none-force", Vec::new(), true),
    ] {
        g.push(Group { name, settings, steps: vec![Step::Site { site: site(&few()) }, Step::Add { force }] });
    }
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
    for (name, route) in files {
        let mut s = site(&few());
        let routes = s["routes"].as_array_mut().expect("routes");
        let mut r = route.clone();
        r["path"] = json!("download.php");
        r["method"] = json!("GET");
        routes[0] = r;
        if name == "grab-redirect" {
            routes.push(json!({"path": "files/moved.torrent", "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
        }
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: s },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                search("after", &[("t", "search"), ("q", "film")]),
            ],
        });
    }
    let ok = |body: String| search_route(200, "application/json", &body);
    let few_json = || answer(&few());
    let failing: [(&'static str, Value); 29] = [
        ("e400", search_route(400, "application/json", r#"{"error":"Invalid search/filter"}"#)),
        ("e401", search_route(401, "application/json", r#"{"error":"Invalid credentials"}"#)),
        ("e403", search_route(403, "application/json", r#"{"error":"Access denied"}"#)),
        ("e403-html", search_route(403, "text/html", "<html>Forbidden</html>")),
        ("e404", search_route(404, "text/html", "<html>Not found</html>")),
        ("e429", search_route(429, "application/json", r#"{"error":"Rate limit reached"}"#)),
        ("e500", search_route(500, "text/html", "<html>Server Error</html>")),
        ("e503", search_route(503, "application/json", r#"{"error":"Service unavailable"}"#)),
        ("html", search_route(200, "text/html; charset=utf-8", "<html>blocked</html>")),
        ("html-maintenance", search_route(200, "text/html", "<html>Site Maintenance</html>")),
        ("notjson", ok("[{\"id\": 1, ".into())),
        ("error-200", ok(r#"{"error":"Invalid passkey"}"#.into())),
        ("error-200-text", search_route(200, "text/plain", r#"{"error":"Invalid passkey"}"#)),
        ("error-200-space", ok(r#"{ "error": "Invalid passkey" }"#.into())),
        ("error-200-case", ok(r#"{"Error":"Invalid passkey"}"#.into())),
        ("error-200-number", ok(r#"{"error":5}"#.into())),
        ("error-200-null", ok(r#"{"error":null}"#.into())),
        ("error-200-more", ok(r#"{"error":"Too many","code":429}"#.into())),
        ("object", ok(r#"{"id":1}"#.into())),
        ("empty-body", ok(String::new())),
        ("null", ok("null".into())),
        ("results-empty", ok("[]".into())),
        ("not-objects", ok("[1,2]".into())),
        ("charset", search_route(200, "application/json; charset=utf-8", &few_json())),
        ("text-plain", search_route(200, "text/plain", &few_json())),
        ("json-suffix", search_route(200, "application/json-patch+json", &few_json())),
        ("json-upper", search_route(200, "Application/JSON", &few_json())),
        ("no-type", search_route(200, "", &few_json())),
        ("bom", ok(format!("\u{feff}{}", few_json()))),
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
    // Each in a group of its own: a failure backs the indexer off.
    let variants: [(&'static str, &'static str, Value); 63] = [
        ("id-text", "id", json!("3203")),
        ("id-neg", "id", json!(-1)),
        ("id-null", "id", Value::Null),
        ("id-big", "id", json!(4_000_000_000u64)),
        ("id-float", "id", json!(3203.5)),
        ("name-null", "name", Value::Null),
        ("name-number", "name", json!(42)),
        ("name-blank", "name", json!("  ")),
        ("name-controls", "name", json!("Film\u{7f}A\u{85}B\u{1f}C\u{9f}D 2019")),
        ("imdb-number", "imdb", json!(111_161)),
        ("imdb-t", "imdb", json!("t1234")),
        ("imdb-short", "imdb", json!("t1")),
        ("imdb-three", "imdb", json!("123")),
        ("imdb-neg", "imdb", json!("tt-5")),
        ("imdb-big", "imdb", json!("tt99999999999")),
        ("imdb-space", "imdb", json!(" tt0111161")),
        ("imdb-zero", "imdb", json!("tt0000000")),
        ("freeleech-text", "freeleech", json!("1")),
        ("freeleech-null", "freeleech", Value::Null),
        ("freeleech-2", "freeleech", json!(2)),
        ("doubleup-text", "doubleup", json!("true")),
        ("internal-null", "internal", Value::Null),
        ("upload-null", "upload_date", Value::Null),
        ("upload-text", "upload_date", json!("yesterday")),
        ("upload-iso", "upload_date", json!("2026-11-10T12:34:56")),
        ("upload-z", "upload_date", json!("2026-11-10T12:34:56Z")),
        ("upload-offset", "upload_date", json!("2026-11-10 12:34:56 +01:00")),
        ("upload-date", "upload_date", json!("2026-11-10")),
        ("upload-number", "upload_date", json!(1_762_770_000)),
        ("upload-dst", "upload_date", json!("2026-07-10 12:34:56")),
        ("category-null", "category", Value::Null),
        ("category-other", "category", json!("Filme HD")),
        ("category-number", "category", json!(4)),
        ("category-spaces", "category", json!(" Movies HD ")),
        ("small-null", "small_description", Value::Null),
        ("small-number", "small_description", json!(5)),
        ("small-commas", "small_description", json!(",,")),
        ("size-text", "size", json!("1234")),
        ("size-neg", "size", json!(-5)),
        ("size-float", "size", json!(5.5)),
        ("size-null", "size", Value::Null),
        ("seeders-neg", "seeders", json!(-3)),
        ("seeders-text", "seeders", json!("30")),
        ("seeders-null", "seeders", Value::Null),
        ("leechers-big", "leechers", json!(3_000_000_000u64)),
        ("leechers-sum", "leechers", json!(2_147_483_640)),
        ("times-neg", "times_completed", json!(-1)),
        ("times-big", "times_completed", json!(3_000_000_000u64)),
        ("times-null", "times_completed", Value::Null),
        ("files-neg", "files", json!(-1)),
        ("files-big", "files", json!(3_000_000_000u64)),
        ("files-null", "files", Value::Null),
        ("download-null", "download_link", Value::Null),
        ("moderated-text", "moderated", json!("x")),
        ("extra-object", "extra", json!({"a": [1]})),
        ("missing", "seeders", json!("__missing__")),
        ("name-missing", "name", json!("__missing__")),
        ("upload-missing", "upload_date", json!("__missing__")),
        ("small-missing", "small_description", json!("__missing__")),
        ("category-missing", "category", json!("__missing__")),
        ("id-missing", "id", json!("__missing__")),
        ("imdb-missing", "imdb", json!("__missing__")),
        ("keys-upper", "NAME", json!("__upper__")),
    ];
    for (case, field, value) in variants {
        let mut t = few();
        if value == "__missing__" && case == "missing" {
            for k in ["seeders", "leechers", "size", "times_completed", "files", "freeleech", "doubleup", "internal"] {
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

/// The second phase, on the stepped clock: the back-off after each of the site's failures, the
/// answers during it, the search once it ran out.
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
        group("c-401", refused()),
        group("c-403", failing(403, "application/json", r#"{"error":"Access denied"}"#, None)),
        group("c-429", failing(429, "application/json", r#"{"error":"Rate limit reached"}"#, None)),
        group("c-429-after", failing(429, "application/json", r#"{"error":"Rate limit reached"}"#, Some("120"))),
        group("c-503", failing(503, "application/json", r#"{"error":"Service unavailable"}"#, None)),
        group("c-error-200", failing(200, "application/json", r#"{"error":"Invalid passkey"}"#, None)),
    ]
}

/// What the recording shows of Prowlarr's FileList (goldens `native/filelist.json` and
/// `native/filelist-clock.json`): the rules dredgr's follows unless a difference is
/// declared.
#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::{Phase, digest};
    use super::{PASSKEY, USER, basic};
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
            "the model changed: `cargo xt compare native filelist`"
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

    /// Each request's query after `api.php?`, its credentials checked.
    fn queries(s: &Value, auth: &str) -> Vec<String> {
        s["upstream"]
            .as_array()
            .expect("upstream")
            .iter()
            .map(|u| {
                assert_eq!(u["method"], "GET");
                let headers = u["headers"].as_array().expect("headers");
                assert!(headers.iter().any(|h| h[0] == "authorization" && h[1] == auth), "{headers:?}");
                assert!(headers.iter().any(|h| h[0] == "accept" && h[1] == "application/json"), "{headers:?}");
                u["uri"].as_str().and_then(|x| x.strip_prefix("/api.php?")).expect("the API's path").to_string()
            })
            .collect()
    }

    fn titles(s: &Value) -> Vec<String> {
        s["items"]
            .as_array()
            .map(|i| i.iter().map(|x| x["title"].as_str().unwrap_or("").to_string()).collect())
            .unwrap_or_default()
    }

    /// The queries: `latest-torrents` without a term or id (a season alone too); a show's season
    /// and episode before `type` and `query`; a daily show's date in the term, its IMDb search
    /// not asked; categories in the caps' order; `freeleech=1`; an offset asks nothing.
    #[test]
    fn filelist_asks_prowlarrs_queries() {
        let doc = golden(Phase::Cases);
        let auth = basic(USER, PASSKEY);
        let want: &[(&str, &str, &[&str])] = &[
            ("modes-a", "rss", &["action=latest-torrents"]),
            ("modes-a", "movie-q", &["action=search-torrents&type=name&query=Some+Film+The+Return+(2019)"]),
            ("modes-b", "movie-imdb-q", &["action=search-torrents&type=imdb&query=tt0111161"]),
            ("modes-b", "movie-tmdb", &[]),
            ("modes-c", "tv-season-ep", &["action=search-torrents&season=1&episode=2&type=name&query=Some+Show"]),
            ("modes-c", "tv-daily", &["action=search-torrents&type=name&query=Some+Show+2024.11.05"]),
            ("modes-d", "tv-imdb-only", &["action=search-torrents&season=1&episode=2&type=imdb&query=tt0320037"]),
            ("modes-d", "tv-imdb-daily", &[]),
            (
                "modes-d",
                "tv-daily-bad",
                &["action=search-torrents&season=2024&episode=13%2F45&type=name&query=Some+Show"],
            ),
            ("modes-d", "tv-season0", &["action=search-torrents&season=0&type=name&query=Some+Show"]),
            ("modes-d", "tv-season-only", &["action=latest-torrents"]),
            ("cats-a", "mixed", &["action=latest-torrents&category=3%2C4%2C19%2C28%2C21"]),
            ("cats-b", "unmapped", &[]),
            ("paging", "limit-offset", &[]),
            (
                "freeleech",
                "keyword",
                &[
                    "action=search-torrents&type=name&query=film&category=25%2C6%2C26%2C20%2C2%2C3%2C4%2C19%2C1%2C28&freeleech=1",
                ],
            ),
        ];
        for (g, case, expected) in want {
            let s = step(&doc, g, "search", Some(case));
            assert_eq!(queries(s, &auth), expected.iter().map(|c| c.to_string()).collect::<Vec<_>>(), "{g} {case}");
        }
        queries(step(&doc, "creds-spaces", "search", Some("rss")), &auth);
        queries(step(&doc, "creds-wide", "search", Some("rss")), &basic("dredgrusér", "dredgr-passkey-fake-é&=+ 1"));
        let grab = &step(&doc, "creds-spaces", "grab", None)["upstream"][0];
        assert_eq!(
            (grab["uri"].as_str(), grab["headers"].as_array().map(Vec::len)),
            (Some(format!("/download.php?id=3203&passkey={PASSKEY}").as_str()), Some(0)),
            "files fetched without the credentials"
        );
    }

    /// Rows: the site's order; no title or a category the site's map lacks dropped (its case
    /// ignored, its spaces not); `RO Dubbed`'s custom category twice; which values fail the search
    /// (System.Text.Json; booleans only 0 or 1; no description; a date with a zone).
    #[test]
    fn filelist_reads_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let rss = step(&doc, "rows", "search", Some("rss"));
        assert_eq!(titles(rss)[..2], ["Some Film 2019 1080p BluRay x264-GRP", "Some Show S01E02 1080p WEB-DL"]);
        assert_eq!(titles(rss).len(), 14);
        assert_eq!(rss["items"][4]["category"], "2010,100028,5020,100028");
        assert_eq!(rss["items"][0]["pubDate"], "Tue, 10 Nov 2026 10:34:56 +0000");
        for case in [
            "id-neg",
            "freeleech-2",
            "freeleech-null",
            "upload-z",
            "upload-offset",
            "small-null",
            "small-missing",
            "upload-missing",
            "files-neg",
            "times-neg",
            "leechers-big",
        ] {
            assert_eq!(step(&doc, case, "search", Some(case))["status"], 429, "{case}");
        }
        for (case, items) in [
            ("name-null", 2),
            ("category-spaces", 2),
            ("id-big", 3),
            ("upload-date", 3),
            ("imdb-space", 3),
            ("keys-upper", 3),
        ] {
            assert_eq!(titles(step(&doc, case, "search", Some(case))).len(), items, "{case}");
        }
    }

    /// Failures: 401 asked twice, 5xx three times; `{"error"` at the very start, a type that is not
    /// `application/json` (its case kept) and an answer that is no list fail; every failure the
    /// generic ladder, 429 an hour without `Retry-After`.
    #[test]
    fn filelist_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, asks) in [
            ("e401", 2),
            ("e500", 3),
            ("e503", 3),
            ("e400", 1),
            ("e429", 1),
            ("error-200", 1),
            ("error-200-space", 1),
            ("json-upper", 1),
            ("bom", 1),
            ("object", 1),
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), s["upstream"].as_array().map(Vec::len)), (Some(429), Some(asks)), "{g}");
        }
        for g in ["charset", "json-suffix", "results-empty"] {
            assert_eq!(step(&doc, g, "search", Some("keyword"))["status"], 200, "{g}");
        }
        let clock = golden(Phase::Clocked);
        for (g, backoff, asks) in [
            ("c-401", 60, 2),
            ("c-403", 60, 1),
            ("c-429", 3600, 1),
            ("c-429-after", 300, 1),
            ("c-503", 60, 3),
            ("c-error-200", 60, 1),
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
