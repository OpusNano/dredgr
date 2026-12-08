//! TorrentSyndikat: the model of its API and the case table. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/TorrentSyndikat.cs` speaks it (read as data, custom-code
//! rule): no login; every search is one `GET <base>api_9djWe8Tb2NE3p6opyqnh/v1/browse.php?
//! apikey=..&limit=50&ponly=..[&release_type=..][&imdbId=..|&searchstring=..][&cats=..]`, the API
//! key in the query; the answer `{"rows": [..]}` read by Newtonsoft's `JObject`; a torrent's
//! details at `details.php?id=<id>`, its file at `download.php?id=<id>&apikey=<key>`. No account
//! and no public API page: the fields' kinds (numbers for ids and counts, `added` in Unix
//! seconds, lists of genres and tags) are assumed from Prowlarr's reads, and the refusal of a
//! wrong key (`{"error": ..}` without rows) is assumed.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "torrentsyndikat",
    implementation: "TorrentSyndikat",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

/// Fake; its dashes keep it from looking like a secret to the pre-push check.
pub(super) const KEY: &str = "dredgr-apikey-fake-0000-0003";

/// The `api_..` part is the site's, public in Prowlarr's source.
pub(super) const API: &str = "api_9djWe8Tb2NE3p6opyqnh/v1/browse.php";

pub(super) fn creds(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("apiKey", json!(KEY))];
    s.extend(extra.iter().cloned());
    s
}

/// 2026-11-10 12:34:56 UTC.
const ADDED: i64 = 1_794_314_096;

/// A torrent as the API sends it: every field Prowlarr reads and one it does not.
pub(super) fn torrent(id: u32, name: &str, category: u32, added: i64) -> Value {
    json!({
        "id": id, "name": name, "category": category, "added": added, "size": 2_147_483_648u64 + u64::from(id),
        "numfiles": 3, "seeders": 25, "leechers": 4, "snatched": 140,
        "imdbId": 111_161, "tvdbId": 71_998, "tmdbId": 278, "poster": format!("/images/posters/{id}.jpg"),
        "title": format!("Some Title {id}"), "title_origin": "Original Title", "year": 2024, "pid": 700 + id,
        "release_type": "P2P", "tags": ["German", "DL"], "genres": ["Drama", "Action"], "uploader": "anon",
    })
}

/// The torrents of the `rows` group, in the site's order (not by date): a category of each
/// kind of the site's table, one the table lacks, names with characters to escape.
pub(super) fn torrents() -> Vec<Value> {
    let mut t = vec![
        torrent(5101, "Some.Film.2024.German.DL.1080p.BluRay.x264-GRP", 9, ADDED),
        torrent(5102, "Some.Show.S01E02.German.720p.WEB.h264-GRP", 54, ADDED + 3600),
        torrent(5103, "Some.Show.S01.German.DL.2160p.WEB.h265-GRP", 44, ADDED - 86_400),
        torrent(5104, "Other.Film.2023.German.SD.XviD-GRP", 10, ADDED - 7200),
        torrent(5105, "Some.Album.2024.FLAC-GRP", 24, ADDED - 600),
        torrent(5106, "Some.Game.MULTi-GRP", 50, ADDED - 60),
        torrent(5107, "Some.Book.2024.German.EPUB-GRP", 17, ADDED - 3),
        torrent(5108, "English.Show.S02E03.1080p.WEB-GRP", 36, ADDED - 100_000),
        torrent(5109, "Some.App.v1.2.Linux-GRP", 13, ADDED - 200_000),
        torrent(5110, "Unknown.Category.Thing-GRP", 99, ADDED - 300_000),
        torrent(5111, "Café & <Spécial> \"Quoted\" 2024 German 1080p", 20, ADDED - 400_000),
        torrent(5112, "Some.Sport.2024.German.720p.HDTV-GRP", 30, 1_783_686_896),
    ];
    t[1]["title_origin"] = json!("");
    t[1]["poster"] = json!("");
    t[2]["year"] = json!(0);
    t[2]["pid"] = json!(0);
    t[2]["poster"] = json!("images/no-slash.jpg");
    t[3]["genres"] = json!([]);
    t[3]["tags"] = Value::Null;
    t[3]["poster"] = Value::Null;
    t[4]["release_type"] = json!("Scene");
    t[4]["title"] = json!("   ");
    for k in ["title", "title_origin", "year", "pid", "release_type", "tags", "genres", "poster"] {
        t[5].as_object_mut().expect("torrent").remove(k);
    }
    t[6]["imdbId"] = Value::Null;
    t[6]["tvdbId"] = json!(0);
    t[6].as_object_mut().expect("torrent").remove("tmdbId");
    t[7]["seeders"] = json!(0);
    t[7]["leechers"] = json!(0);
    t[7]["snatched"] = json!(0);
    t[7]["size"] = json!(0);
    t[7]["numfiles"] = json!(0);
    t
}

pub(super) fn answer(torrents: &[Value]) -> String {
    json!({"rows": torrents}).to_string()
}

pub(super) fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": API, "status": status, "content_type": content_type, "body": body})
}

pub(super) fn site_with(search: Value) -> Value {
    let file = json!({"method": "GET", "path": "download.php", "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT});
    json!({"kind": "json", "total": 0, "routes": [file, search]})
}

pub(super) fn site(torrents: &[Value]) -> Value {
    site_with(search_route(200, "application/json", &answer(torrents)))
}

/// The site's refusal of a wrong key, assumed.
fn refused() -> Value {
    site_with(search_route(200, "application/json", r#"{"error":"Invalid API key"}"#))
}

fn few() -> Vec<Value> {
    torrents()[..3].to_vec()
}

fn groups() -> Vec<Group> {
    let mut g = vec![
        // Split so they run at once: Prowlarr waits 2 s between an indexer's requests.
        Group {
            name: "modes-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Caps,
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "Some Show")]),
                search("q-special", &[("t", "search"), ("q", "Café & co +1 \"quoted\" a’b–c 100%")]),
                search("spaces", &[("t", "search"), ("q", "  lead  and   trail  ")]),
                search("short", &[("t", "search"), ("q", "ab")]),
                search("short-wide", &[("t", "search"), ("q", "日本")]),
                search("short-cleaned", &[("t", "search"), ("q", "ab!!!")]),
            ],
        },
        Group {
            name: "season-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("q-season", &[("t", "search"), ("q", "Some Show S01")]),
                search("q-season-lower", &[("t", "search"), ("q", "some show s01 german")]),
                search("q-season-start", &[("t", "search"), ("q", "S01 Some Show")]),
                search("q-season-alone", &[("t", "search"), ("q", "s05")]),
                search("q-season-two", &[("t", "search"), ("q", "Show S01 S02 S03")]),
                search("q-season-two-wide", &[("t", "search"), ("q", "Show S01  S02")]),
                search("q-season-three", &[("t", "search"), ("q", "Show S001")]),
                search("q-season-one", &[("t", "search"), ("q", "Show S1")]),
                search("q-season-ep", &[("t", "search"), ("q", "Show S01E02")]),
            ],
        },
        Group {
            name: "season-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("q-season-dot", &[("t", "search"), ("q", "Show.S01")]),
                search("q-season-dash", &[("t", "search"), ("q", "Show S01-S02")]),
                search("q-season-star", &[("t", "search"), ("q", "Show S01*")]),
                search("q-season-wide", &[("t", "search"), ("q", "Show S٠١")]),
                search("q-season-nbsp", &[("t", "search"), ("q", "Show\u{a0}S01")]),
                search("tv-season", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1")]),
                search("tv-season-ep", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
                search("tv-season-only", &[("t", "tvsearch"), ("season", "3")]),
                search("tv-season-big", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "123")]),
            ],
        },
        Group {
            name: "modes-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("movie-rss", &[("t", "movie")]),
                search("movie-q", &[("t", "movie"), ("q", "Some Film")]),
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt0111161")]),
                search("movie-imdb-q", &[("t", "movie"), ("imdbid", "tt0111161"), ("q", "Some Film")]),
                search("movie-imdb-bare", &[("t", "movie"), ("imdbid", "111161")]),
                search("movie-tmdb", &[("t", "movie"), ("tmdbid", "278"), ("q", "Some Film")]),
                search("movie-year", &[("t", "movie"), ("q", "Some Film"), ("year", "2024")]),
                search("music", &[("t", "music"), ("q", "Some Album")]),
                search("music-artist", &[("t", "music"), ("artist", "Some Artist"), ("album", "Some Album")]),
            ],
        },
        Group {
            name: "modes-c",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("book", &[("t", "book"), ("q", "Some Book")]),
                search("book-author", &[("t", "book"), ("author", "Some Author"), ("title", "Some Book")]),
                search("tv-rss", &[("t", "tvsearch")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "Some Show")]),
                search("tv-ep-only", &[("t", "tvsearch"), ("q", "Some Show"), ("ep", "2")]),
                search("tv-daily", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "2024"), ("ep", "11/05")]),
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt0320037"), ("q", "Some Show")]),
                search("tv-imdb-season", &[("t", "tvsearch"), ("imdbid", "tt0320037"), ("season", "1"), ("ep", "2")]),
                search("tv-tvdb", &[("t", "tvsearch"), ("tvdbid", "71998"), ("q", "Some Show")]),
                search("tv-tvdb-only", &[("t", "tvsearch"), ("tvdbid", "71998"), ("season", "1")]),
            ],
        },
        Group {
            name: "cats-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("movies", &[("t", "search"), ("cat", "2000")]),
                search("movies-hd", &[("t", "movie"), ("cat", "2040")]),
                search("tv-uhd-sd", &[("t", "search"), ("cat", "5045,5030")]),
                search("pc", &[("t", "search"), ("cat", "4000")]),
                search("audio-books", &[("t", "search"), ("cat", "3030,7000")]),
            ],
        },
        Group {
            name: "cats-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("custom", &[("t", "search"), ("cat", "100009")]),
                search("part-mapped", &[("t", "search"), ("cat", "6000,2040")]),
                search("unmapped", &[("t", "search"), ("cat", "6000")]),
                search("other", &[("t", "search"), ("cat", "8000")]),
                search("twice", &[("t", "search"), ("cat", "2040,2040,100020")]),
            ],
        },
        Group {
            name: "paging",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("limit-offset", &[("t", "search"), ("q", "Some Show"), ("limit", "20"), ("offset", "40")]),
                search("offset-only", &[("t", "search"), ("q", "Some Show"), ("offset", "50")]),
                search("limit-small", &[("t", "search"), ("q", "Some Show"), ("limit", "2")]),
                search("offset-small", &[("t", "tvsearch"), ("q", "Some Show"), ("limit", "100"), ("offset", "1")]),
                search("limit-big", &[("t", "search"), ("limit", "500")]),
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
            name: "filter",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("none", &[("t", "search"), ("q", "zzz")]),
                search("movie-imdb", &[("t", "movie"), ("q", "zzz"), ("imdbid", "tt0320037")]),
            ],
        },
        Group {
            name: "ponly",
            settings: creds(&[("productsOnly", json!(true))]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "Some Show S01")]),
            ],
        },
        Group {
            name: "types-all",
            settings: creds(&[("releaseTypes", json!([1, 2, 3]))]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "types-order",
            settings: creds(&[("releaseTypes", json!([3, 1]))]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "types-twice",
            settings: creds(&[("releaseTypes", json!([2, 2]))]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "types-unknown",
            settings: creds(&[("releaseTypes", json!([7]))]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "types-empty",
            settings: creds(&[("releaseTypes", json!([])), ("productsOnly", json!(false))]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "key-spaces",
            settings: vec![("apiKey", json!(format!(" {KEY} ")))],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
            ],
        },
        Group {
            name: "key-wide",
            settings: vec![("apiKey", json!("dredgr-apikey-fake-é&=+ 1"))],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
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
                search("after", &[("t", "search"), ("q", "Some Show")]),
                Step::Test,
            ],
        },
    ];
    for (name, settings, force) in [
        ("add-none", Vec::new(), false),
        ("add-blank", vec![("apiKey", json!("  "))], false),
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
                search("after", &[("t", "search"), ("q", "Some Show")]),
            ],
        });
    }
    let ok = |body: String| search_route(200, "application/json", &body);
    let few_json = || answer(&few());
    let one = || serde_json::to_string(&few()[0]).expect("JSON");
    let failing: [(&'static str, Value); 30] = [
        ("e400", search_route(400, "application/json", r#"{"error":"Bad request"}"#)),
        ("e401", search_route(401, "application/json", r#"{"error":"Invalid API key"}"#)),
        ("e401-rows", search_route(401, "application/json", &few_json())),
        ("e403", search_route(403, "application/json", r#"{"error":"Access denied"}"#)),
        ("e403-html", search_route(403, "text/html", "<html>Forbidden</html>")),
        ("e404", search_route(404, "text/html", "<html>Not found</html>")),
        ("e429", search_route(429, "application/json", r#"{"error":"Rate limit reached"}"#)),
        ("e500", search_route(500, "text/html", "<html>Server Error</html>")),
        ("e503", search_route(503, "application/json", r#"{"error":"Service unavailable"}"#)),
        ("html", search_route(200, "text/html; charset=utf-8", "<html>blocked</html>")),
        ("html-json", search_route(200, "text/html; charset=utf-8", &few_json())),
        ("notjson", ok("{\"rows\": [".into())),
        ("error-200", ok(r#"{"error":"Invalid API key"}"#.into())),
        ("error-200-rows", ok(format!(r#"{{"error":"Partial","rows":[{}]}}"#, one()))),
        ("error-200-empty", ok(r#"{"error":"Invalid API key","rows":[]}"#.into())),
        ("object", ok("{}".into())),
        ("list", ok("[]".into())),
        ("empty-body", ok(String::new())),
        ("null", ok("null".into())),
        ("rows-null", ok(r#"{"rows":null}"#.into())),
        ("rows-empty", ok(r#"{"rows":[]}"#.into())),
        ("rows-object", ok(format!(r#"{{"rows":{{"a":{}}}}}"#, one()))),
        ("rows-text", ok(r#"{"rows":"none"}"#.into())),
        ("rows-null-item", ok(format!(r#"{{"rows":[null,{}]}}"#, one()))),
        ("rows-number-item", ok(format!(r#"{{"rows":[5,{}]}}"#, one()))),
        ("trailing-comma", ok(format!(r#"{{"rows":[{},],}}"#, one()))),
        ("comment", ok(format!("{{ /* c */ \"rows\":[{}]}}", one()))),
        ("text-plain", search_route(200, "text/plain", &few_json())),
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
                search("keyword", &[("t", "search"), ("q", "Some Show")]),
                Step::Site { site: site(&few()) },
                search("after", &[("t", "search"), ("q", "Some Show")]),
            ],
        });
    }
    let redirected: [(&'static str, &'static str, Value); 3] = [
        (
            "redirect-page",
            "{BASE}moved/browse.php?x=1",
            json!({"method": "GET", "path": "moved/browse.php", "status": 200, "content_type": "application/json", "body": answer(&few())}),
        ),
        (
            "redirect-login",
            "{BASE}login.php",
            json!({"method": "GET", "path": "login.php", "status": 200, "content_type": "text/html; charset=utf-8", "body": "<html><form action=\"takelogin.php\"></form></html>"}),
        ),
        (
            "redirect-301",
            "/moved/browse.php",
            json!({"method": "GET", "path": "moved/browse.php", "status": 200, "content_type": "application/json", "body": answer(&few())}),
        ),
    ];
    for (name, location, target) in redirected {
        let mut r = search_route(if name == "redirect-301" { 301 } else { 302 }, "text/html", "");
        r["headers"] = json!([["Location", location]]);
        let mut s = site_with(r);
        s["routes"].as_array_mut().expect("routes").push(target);
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: s },
                search("keyword", &[("t", "search"), ("q", "Some Show")]),
                Step::Site { site: site(&few()) },
                search("after", &[("t", "search"), ("q", "Some Show")]),
            ],
        });
    }
    // A group each: Prowlarr backs an indexer off after a failure.
    let variants: [(&'static str, &'static str, Value); 72] = [
        ("id-text", "id", json!("5101")),
        ("id-word", "id", json!("abc")),
        ("id-null", "id", Value::Null),
        ("id-missing", "id", json!("__missing__")),
        ("id-float", "id", json!(5101.5)),
        ("id-spaces", "id", json!(" 5101 ")),
        ("name-null", "name", Value::Null),
        ("name-missing", "name", json!("__missing__")),
        ("name-blank", "name", json!("   ")),
        ("name-spaces", "name", json!("  Some.Film.2024.German.720p-GRP  ")),
        ("name-number", "name", json!(42)),
        ("name-controls", "name", json!("Film\u{7f}A\u{85}B\u{1f}C\u{9f}D 2024")),
        ("cat-null", "category", Value::Null),
        ("cat-missing", "category", json!("__missing__")),
        ("cat-text", "category", json!("9")),
        ("cat-word", "category", json!("Filme")),
        ("cat-float", "category", json!(9.5)),
        ("cat-zero", "category", json!(0)),
        ("added-null", "added", Value::Null),
        ("added-missing", "added", json!("__missing__")),
        ("added-text", "added", json!("1794314096")),
        ("added-date", "added", json!("2026-11-10 12:34:56")),
        ("added-float", "added", json!(1_794_314_096.75)),
        ("added-neg", "added", json!(-86_400)),
        ("added-ms", "added", json!(1_794_314_096_000i64)),
        ("added-huge", "added", json!(400_000_000_000i64)),
        ("size-null", "size", Value::Null),
        ("size-missing", "size", json!("__missing__")),
        ("size-text", "size", json!("1234")),
        ("size-neg", "size", json!(-5)),
        ("size-float", "size", json!(5.5)),
        ("size-big", "size", json!(9_000_000_000_000_000_000u64)),
        ("files-null", "numfiles", Value::Null),
        ("files-big", "numfiles", json!(3_000_000_000u64)),
        ("seed-null", "seeders", Value::Null),
        ("seed-missing", "seeders", json!("__missing__")),
        ("seed-neg", "seeders", json!(-3)),
        ("seed-text", "seeders", json!("30")),
        ("seed-float", "seeders", json!(3.5)),
        ("seed-big", "seeders", json!(3_000_000_000u64)),
        ("leech-null", "leechers", Value::Null),
        ("leech-sum", "leechers", json!(2_147_483_640)),
        ("snatch-null", "snatched", Value::Null),
        ("snatch-neg", "snatched", json!(-1)),
        ("imdb-text", "imdbId", json!("tt0111161")),
        ("imdb-digits", "imdbId", json!("0111161")),
        ("imdb-zero", "imdbId", json!(0)),
        ("imdb-neg", "imdbId", json!(-5)),
        ("imdb-big", "imdbId", json!(3_000_000_000u64)),
        ("imdb-blank", "imdbId", json!("")),
        ("tvdb-text", "tvdbId", json!("71998")),
        ("tmdb-neg", "tmdbId", json!(-278)),
        ("poster-absolute", "poster", json!("https://img.example.test/p/5101.jpg")),
        ("poster-number", "poster", json!(5)),
        ("poster-space", "poster", json!(" /images/x.jpg")),
        ("title-number", "title", json!(7)),
        ("title-spaces", "title", json!("  Spaced Title  ")),
        ("origin-null", "title_origin", Value::Null),
        ("year-text", "year", json!("2024")),
        ("year-neg", "year", json!(-1)),
        ("year-word", "year", json!("neu")),
        ("pid-text", "pid", json!("abc")),
        ("pid-neg", "pid", json!(-3)),
        ("genres-text", "genres", json!("Drama")),
        ("genres-numbers", "genres", json!([1, 2])),
        ("genres-null-item", "genres", json!([null, "Drama"])),
        ("genres-object", "genres", json!({"a": "Drama"})),
        ("tags-nested", "tags", json!([["German"], {"a": 1}])),
        ("type-number", "release_type", json!(2)),
        ("type-blank", "release_type", json!(" ")),
        ("keys-upper", "NAME", json!("__upper__")),
        ("key-twice", "name", json!("__twice__")),
    ];
    for (case, field, value) in variants {
        let mut t = few();
        let mut body = None;
        if value == "__missing__" {
            t[0].as_object_mut().expect("torrent").remove(field);
        } else if value == "__upper__" {
            let upper: serde_json::Map<String, Value> =
                t[0].as_object().expect("torrent").iter().map(|(k, v)| (k.to_uppercase(), v.clone())).collect();
            t[0] = Value::Object(upper);
        } else if value == "__twice__" {
            let first = serde_json::to_string(&t[0]).expect("JSON");
            let twice = format!("{{\"name\":\"First.Name.2024.German.720p-GRP\",{}", &first[1..]);
            let rest: Vec<String> = t[1..].iter().map(|x| x.to_string()).collect();
            body = Some(format!(r#"{{"rows":[{twice},{}]}}"#, rest.join(",")));
        } else {
            t[0][field] = value;
        }
        let route = search_route(200, "application/json", &body.unwrap_or_else(|| answer(&t)));
        g.push(Group {
            name: case,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site_with(route) },
                search(case, &[("t", "search")]),
            ],
        });
    }
    g
}

/// The second phase, on the stepped clock: the back-off after each of the site's failures, the
/// answers during it, the search once it ran out.
fn clocked() -> Vec<Group> {
    let q = |case: &'static str| search(case, &[("t", "search"), ("q", "Some Show")]);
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
        group("c-401", failing(401, "application/json", r#"{"error":"Invalid API key"}"#, None)),
        group("c-403", failing(403, "application/json", r#"{"error":"Access denied"}"#, None)),
        group("c-429", failing(429, "application/json", r#"{"error":"Rate limit reached"}"#, None)),
        group("c-429-after", failing(429, "application/json", r#"{"error":"Rate limit reached"}"#, Some("120"))),
        group("c-503", failing(503, "application/json", r#"{"error":"Service unavailable"}"#, None)),
        group("c-error-200", refused()),
    ]
}

/// What the recording shows of Prowlarr's TorrentSyndikat (goldens `native/torrentsyndikat.json`
/// and `native/torrentsyndikat-clock.json`): the rules dredgr's follows unless a
/// difference is declared.
#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::{Phase, digest};
    use super::{API, KEY};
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
            "the model changed: `cargo xt compare native torrentsyndikat`"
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

    /// Each request's query after the key, `limit=50` and `ponly`.
    fn queries(s: &Value) -> Vec<String> {
        let head = format!("/{API}?apikey={KEY}&limit=50&ponly=");
        s["upstream"]
            .as_array()
            .expect("upstream")
            .iter()
            .map(|u| u["uri"].as_str().and_then(|x| x.strip_prefix(&head)).expect("the API's path").to_string())
            .collect()
    }

    /// The queries: the term with a standalone season given a `*`; a movie's IMDb id (seven
    /// digits) in place of its term; a show's IMDb id, TVDb id and pages past the first ask
    /// nothing; release types joined by commas; categories in the table's order.
    #[test]
    fn torrentsyndikat_asks_prowlarrs_queries() {
        let doc = golden(Phase::Cases);
        let want: &[(&str, &str, &[&str])] = &[
            ("modes-a", "rss", &["false"]),
            ("modes-a", "spaces", &["false&searchstring=lead++and+++trail"]),
            ("season-a", "q-season-two", &["false&searchstring=Show+S01*+S02+S03*"]),
            ("season-b", "q-season-nbsp", &["false&searchstring=Show%C2%A0S01*"]),
            ("season-b", "tv-season-ep", &["false&searchstring=Some+Show+S01E02"]),
            ("modes-b", "movie-imdb-q", &["false&imdbId=0111161"]),
            ("modes-b", "movie-year", &[]),
            ("modes-c", "tv-daily", &["false&searchstring=Some+Show+2024.11.05"]),
            ("modes-c", "tv-imdb", &[]),
            ("modes-c", "tv-tvdb", &[]),
            ("cats-a", "movies", &["false&cats=42%2C9%2C20%2C10%2C37"]),
            ("cats-b", "unmapped", &[]),
            ("paging", "offset-small", &[]),
            ("ponly", "rss", &["true"]),
            ("types-order", "rss", &["false&release_type=O-Scene%2CP2P"]),
            ("types-unknown", "rss", &["false&release_type=7"]),
        ];
        for (g, case, expected) in want {
            assert_eq!(
                queries(step(&doc, g, "search", Some(case))),
                expected.iter().map(|c| c.to_string()).collect::<Vec<_>>(),
                "{g} {case}"
            );
        }
        let spaced =
            step(&doc, "key-spaces", "search", Some("rss"))["upstream"][0]["uri"].as_str().expect("uri").to_string();
        assert!(spaced.contains(&format!("apikey=+{KEY}+&")), "the key as given in the search: {spaced}");
        let grab = &step(&doc, "key-spaces", "grab", None)["upstream"][0];
        assert_eq!(
            grab["uri"].as_str(),
            Some(format!("/download.php?id=5101&apikey=%20{KEY}").as_str()),
            "the key escaped in the file's link"
        );
    }

    /// Rows: the site's order; an unknown category dropped; the description's parts; which
    /// values fail the search.
    #[test]
    fn torrentsyndikat_reads_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let rss = step(&doc, "rows", "search", Some("rss"));
        let items = rss["items"].as_array().expect("items");
        assert_eq!(items.len(), 11);
        assert_eq!(
            (items[0]["pubDate"].as_str(), items[0]["attr:minimumseedtime"].as_str(), items[0]["attr:imdb"].as_str()),
            (Some("Tue, 10 Nov 2026 13:34:56 +0100"), Some("345600"), Some("0111161"))
        );
        assert!(items[2]["attr:coverurl"].as_str().is_some_and(|c| c.ends_with("/mages/no-slash.jpg")));
        assert_eq!(items[5]["description"], "");
        for case in ["cat-null", "added-ms", "seed-big", "imdb-text", "imdb-blank", "genres-text", "pid-text"] {
            assert_eq!(step(&doc, case, "search", Some(case))["status"], 429, "{case}");
        }
        for (case, n) in [("name-blank", 2), ("cat-missing", 2), ("keys-upper", 2), ("id-null", 3), ("size-neg", 3)] {
            assert_eq!(step(&doc, case, "search", Some(case))["items"].as_array().map(Vec::len), Some(n), "{case}");
        }
    }

    /// Failures: a 401 asked twice, its second answer read; redirects followed; every failure
    /// the generic ladder, 429 an hour without `Retry-After`.
    #[test]
    fn torrentsyndikat_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, status, asks) in [
            ("e401", 429, 2),
            ("e401-rows", 200, 2),
            ("e403", 429, 1),
            ("e500", 429, 3),
            ("redirect-page", 200, 2),
            ("redirect-login", 429, 2),
            ("error-200-rows", 200, 1),
            ("comment", 200, 1),
            ("trailing-comma", 200, 1),
            ("bom", 429, 1),
            ("html-json", 200, 1),
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!(
                (s["status"].as_u64(), s["upstream"].as_array().map(Vec::len)),
                (Some(status), Some(asks)),
                "{g}"
            );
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
