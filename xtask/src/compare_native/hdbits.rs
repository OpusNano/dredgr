//! HDBits: the model of its API and the case table. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/HDBits/*.cs` speaks it: no login; every search is `POST
//! <base>api/torrents` with a JSON body holding the user name and passkey, the term or ids, the
//! filters (category, codec, medium, origin) and `limit`/`page`; the answer `{"status": 0, "data":
//! [torrents]}`, a status other than 0 a failure with its `message`; 403 the site's query limit. A
//! file is `download.php?id=<id>&passkey=<passkey>`, fetched as linked. The answer's shape (field
//! names, the `added` date with `+0000`) from Prowlarr's classes and HDBits' public API page as
//! Prowlarr's classes name it; no account: a refused passkey's answer (status 5, "auth failed") is
//! assumed.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "hdbits",
    implementation: "HDBits",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

pub(super) const TORRENTS: &str = "api/torrents";

/// The settings every group adds with, and `extra` (fake: the site's answers do not depend on
/// them).
pub(super) fn creds(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("username", json!("dredgruser")), ("apiKey", json!("dredgrpass"))];
    s.extend(extra.iter().cloned());
    s
}

/// A torrent as the API sends it: every field of Prowlarr's `TorrentQueryResponse` and a few it
/// does not read.
#[allow(clippy::too_many_arguments)]
pub(super) fn torrent(
    id: u32,
    name: &str,
    filename: Option<&str>,
    category: u32,
    medium: u32,
    origin: u32,
    freeleech: &str,
) -> Value {
    json!({
        "id": id, "hash": format!("{:040x}", u64::from(id) * 7919), "leechers": 4, "seeders": 25, "name": name,
        "descr": "A description Prowlarr does not read", "times_completed": 140, "size": 8_589_934_592u64 + u64::from(id),
        "utadded": 1_762_770_000 + id * 61, "added": format!("2026-11-{:02}T{:02}:34:56+0000", 1 + id % 28, id % 24),
        "comments": 3, "numfiles": 2, "filename": filename, "freeleech": freeleech,
        "type_category": category, "type_codec": 1, "type_medium": medium, "type_origin": origin, "type_exclusive": 0,
        "torrent_status": "", "bookmarked": false, "wishlisted": false, "tags": [],
        "imdb": {"id": 111_161, "englishTitle": "Some Film", "originalTitle": "Some Film", "year": 2019, "genres": ["Drama"], "rating": 9.3},
        "tvdb": null,
    })
}

/// The torrents of the `rows` group, in the site's order (not sorted): every branch of
/// Prowlarr's parser (the title from the file name or the name, the factors by category,
/// medium, origin and freeleech, the flags, the ids).
pub(super) fn torrents() -> Vec<Value> {
    let mut t = vec![
        torrent(
            2203,
            "Some Film 2019 1080p BluRay x264-GRP",
            Some("Some.Film.2019.1080p.BluRay.x264-GRP.torrent"),
            1,
            3,
            0,
            "no",
        ),
        torrent(
            2101,
            "Some Show S01E02 1080p WEB-DL",
            Some("Some.Show.S01E02.1080p.WEB-DL-GRP.TORRENT"),
            2,
            6,
            0,
            "no",
        ),
        torrent(
            2305,
            "Some Film 2019 1080p Blu-ray AVC",
            Some("Some.Film.2019.COMPLETE.BLURAY-GRP.torrent"),
            1,
            1,
            0,
            "no",
        ),
        torrent(2004, "Some Film 2019 2160p Remux", Some("Some.Film.2019.2160p.REMUX-GRP.torrent"), 1, 5, 0, "yes"),
        torrent(2450, "Adult Film 2020 1080p", Some("Adult.Film.2020.1080p-XXX.torrent"), 7, 3, 0, "no"),
        torrent(2022, "Nature Doc 2021 1080p", Some("Nature.Doc.2021.1080p-HDB.torrent"), 3, 3, 1, "no"),
        torrent(2777, "Live Concert 2018 1080i", Some("Live.Concert.2018.1080i.Capture.torrent"), 4, 4, 0, "no"),
        torrent(2500, "Big Match 2022 720p", Some(""), 5, 3, 0, "no"),
        torrent(2600, "Audio Track 2020", None, 6, 3, 0, "no"),
        torrent(2650, "Demo Reel", Some("demo.torrent.reel.torrent"), 8, 3, 0, "no"),
        torrent(2700, "Unmapped Category 2020", Some("Unmapped.Category.2020.torrent"), 9, 3, 0, "no"),
        torrent(2750, "Capital Freeleech 2020", Some("Capital.Freeleech.2020.torrent"), 1, 6, 0, "Yes"),
        torrent(
            2800,
            "Café & <Spécial> \"Quoted\" 2018",
            Some("Café & <Spécial> \"Quoted\" 2018 720p.torrent"),
            1,
            3,
            0,
            "no",
        ),
    ];
    t[1]["tvdb"] = json!({"id": 71998, "season": 1, "episode": "2"});
    t[1]["imdb"] = Value::Null;
    t[5]["type_exclusive"] = json!(1);
    t[6]["type_exclusive"] = json!(1);
    t[11]["type_origin"] = json!(1);
    t[7]["imdb"] = json!({"id": 0, "englishTitle": "", "year": null});
    t[8]["imdb"] = Value::Null;
    t[9]["hash"] = Value::Null;
    t[10]["seeders"] = json!(0);
    t[10]["leechers"] = json!(0);
    t[10]["times_completed"] = json!(0);
    t[10]["size"] = json!(0);
    t
}

pub(super) fn answer(torrents: &[Value]) -> String {
    json!({"status": 0, "data": torrents}).to_string()
}

pub(super) fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "POST", "path": TORRENTS, "status": status, "content_type": content_type, "body": body})
}

/// The site with `search` the answer to every search and a file at each torrent's download link.
pub(super) fn site_with(search: Value) -> Value {
    let mut routes = Vec::new();
    for t in torrents() {
        routes.push(json!({"method": "GET", "path": "download.php", "query": format!("id={}&passkey=dredgrpass", t["id"]), "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
    }
    routes.push(search);
    json!({"kind": "json", "total": 0, "routes": routes})
}

pub(super) fn site(torrents: &[Value]) -> Value {
    site_with(search_route(200, "application/json", &answer(torrents)))
}

fn refused() -> Value {
    site_with(search_route(200, "application/json", r#"{"status":5,"message":"Invalid authentication credentials"}"#))
}

fn few() -> Vec<Value> {
    torrents()[..3].to_vec()
}

/// The site's file of torrent `id` answered by `route` instead (its path and query kept).
fn file_answer(id: u32, route: &Value) -> Value {
    let mut s = site(&few());
    let r = s["routes"]
        .as_array_mut()
        .expect("routes")
        .iter_mut()
        .find(|r| r["query"].as_str().is_some_and(|q| q.starts_with(&format!("id={id}&"))))
        .expect("the file's route");
    let (path, query) = (r["path"].clone(), r["query"].clone());
    *r = route.clone();
    r["path"] = path;
    r["query"] = query;
    r["method"] = json!("GET");
    s
}

fn groups() -> Vec<Group> {
    let mut g = vec![
        // Prowlarr leaves 2 s between an indexer's requests: the modes are split to run at once.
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
                search("movie-imdb-0", &[("t", "movie"), ("imdbid", "tt0000000"), ("q", "Some Film")]),
                search("movie-tmdb", &[("t", "movie"), ("tmdbid", "278"), ("q", "Some Film")]),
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
                search("tv-tvdb", &[("t", "tvsearch"), ("tvdbid", "71998"), ("season", "1"), ("ep", "2")]),
                search("tv-tvdb-season", &[("t", "tvsearch"), ("tvdbid", "71998"), ("season", "1")]),
                search("tv-tvdb-q", &[("t", "tvsearch"), ("tvdbid", "71998"), ("q", "Some Show")]),
                search("tv-tvdb-daily", &[("t", "tvsearch"), ("tvdbid", "71998"), ("season", "2024"), ("ep", "11/05")]),
                search(
                    "tv-tvdb-daily-bad",
                    &[("t", "tvsearch"), ("tvdbid", "71998"), ("season", "2024"), ("ep", "13/45")],
                ),
                search("tv-tvdb-ep-text", &[("t", "tvsearch"), ("tvdbid", "71998"), ("season", "1"), ("ep", "E2")]),
                search("tv-tvdb-0", &[("t", "tvsearch"), ("tvdbid", "0"), ("q", "Some Show"), ("season", "1")]),
            ],
        },
        Group {
            name: "modes-e",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt0320037"), ("q", "Some Show")]),
                search("tv-ids", &[("t", "tvsearch"), ("tvdbid", "71998"), ("imdbid", "tt0320037"), ("rid", "4055")]),
                search("tv-rid", &[("t", "tvsearch"), ("rid", "4055"), ("q", "Some Show")]),
                search("tv-season0", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "0")]),
                search("tv-tvdb-season0", &[("t", "tvsearch"), ("tvdbid", "71998"), ("season", "0"), ("ep", "3")]),
                search("tv-abs", &[("t", "tvsearch"), ("q", "Some Show 12")]),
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
                search("tv-doc", &[("t", "tvsearch"), ("cat", "5070")]),
                search("audio", &[("t", "search"), ("cat", "3000")]),
                search("mixed", &[("t", "search"), ("cat", "2000,5040,8000")]),
            ],
        },
        Group {
            name: "cats-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("custom", &[("t", "search"), ("cat", "100001")]),
                search("unmapped", &[("t", "search"), ("cat", "7000")]),
                search("movie-hd", &[("t", "movie"), ("q", "x"), ("cat", "2040")]),
                search("xxx", &[("t", "search"), ("q", "x"), ("cat", "6000")]),
                search("sport", &[("t", "tvsearch"), ("q", "x"), ("cat", "5060")]),
            ],
        },
        Group {
            name: "paging",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("limit-offset", &[("t", "search"), ("q", "x"), ("limit", "20"), ("offset", "40")]),
                search("offset-only", &[("t", "search"), ("q", "x"), ("offset", "50")]),
                search("limit-0", &[("t", "search"), ("q", "x"), ("limit", "0"), ("offset", "50")]),
                search("limit-uneven", &[("t", "search"), ("q", "x"), ("limit", "30"), ("offset", "45")]),
                search("limit-big", &[("t", "search"), ("q", "x"), ("limit", "5000"), ("offset", "100")]),
                search("offset-small", &[("t", "tvsearch"), ("q", "x"), ("limit", "100"), ("offset", "1")]),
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
            name: "filters",
            settings: creds(&[
                ("codecs", json!([1, 5])),
                ("mediums", json!([3])),
                ("origins", json!([0, 1])),
                ("freeleechOnly", json!(true)),
            ]),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "x"), ("cat", "2000")]),
            ],
        },
        Group {
            name: "filenames-off",
            settings: creds(&[("useFilenames", json!(false))]),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "creds-spaces",
            settings: vec![("username", json!("  dredgr\"user  ")), ("apiKey", json!("  dredgrpass  "))],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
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
                search("after", &[("t", "search"), ("q", "x")]),
                Step::Test,
            ],
        },
    ];
    for (name, settings, force) in [
        ("add-none", Vec::new(), false),
        ("add-blank", vec![("username", json!("  ")), ("apiKey", json!("  "))], false),
        ("add-no-user", vec![("apiKey", json!("dredgrpass"))], false),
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
    let first_feed_item = 2203;
    for (name, route) in files {
        let mut s = file_answer(first_feed_item, &route);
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
                Step::Grab { item: 0 },
                search("after", &[("t", "search"), ("q", "after")]),
            ],
        });
    }
    let ok = |body: String| search_route(200, "application/json", &body);
    let few_json = || serde_json::to_string(&few()).expect("JSON");
    let failing: [(&'static str, Value); 26] = [
        (
            "e401",
            search_route(401, "application/json", r#"{"status":5,"message":"Invalid authentication credentials"}"#),
        ),
        ("e403", search_route(403, "text/html", "<html>Forbidden</html>")),
        ("e404", search_route(404, "text/html", "<html>Not found</html>")),
        ("e429", search_route(429, "text/plain", "Too many requests")),
        ("e500", search_route(500, "text/html", "<html>Server Error</html>")),
        ("e503", search_route(503, "text/html", "<html>Unavailable</html>")),
        ("html", search_route(200, "text/html; charset=utf-8", "<html>maintenance</html>")),
        ("notjson", ok(r#"{"status": 0, "data": ["#.into())),
        ("status-1", ok(r#"{"status":1,"message":"Failure"}"#.into())),
        ("status-5", ok(r#"{"status":5,"message":"Invalid authentication credentials","data":null}"#.into())),
        ("status-9", ok(r#"{"status":9}"#.into())),
        ("status-99", ok(format!(r#"{{"status":99,"data":{}}}"#, few_json()))),
        ("status-text", ok(format!(r#"{{"status":"0","data":{}}}"#, few_json()))),
        ("status-name", ok(format!(r#"{{"status":"Success","data":{}}}"#, few_json()))),
        ("status-null", ok(format!(r#"{{"status":null,"data":{}}}"#, few_json()))),
        ("status-missing", ok(format!(r#"{{"data":{}}}"#, few_json()))),
        ("data-null", ok(r#"{"status":0,"data":null}"#.into())),
        ("data-missing", ok(r#"{"status":0}"#.into())),
        ("data-object", ok(r#"{"status":0,"data":{"id":1}}"#.into())),
        ("data-empty", ok(r#"{"status":0,"data":[]}"#.into())),
        ("data-not-objects", ok(r#"{"status":0,"data":[1,2]}"#.into())),
        ("charset", search_route(200, "application/json; charset=utf-8", &answer(&few()))),
        ("text-plain", search_route(200, "text/plain", &answer(&few()))),
        ("message-ok", ok(format!(r#"{{"status":0,"message":"All good","data":{}}}"#, few_json()))),
        ("keys-case", ok(format!(r#"{{"Status":0,"DATA":{}}}"#, few_json()))),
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
                search("keyword", &[("t", "search"), ("q", "x")]),
                Step::Site { site: site(&few()) },
                search("after", &[("t", "search"), ("q", "after")]),
            ],
        });
    }
    // Each shape in a group of its own: a failure backs the indexer off.
    let variants: [(&'static str, &'static str, Value); 48] = [
        ("id-text", "id", json!("2203")),
        ("id-null", "id", Value::Null),
        ("hash-null", "hash", Value::Null),
        ("hash-number", "hash", json!(12)),
        ("seeders-text", "seeders", json!("30")),
        ("seeders-bad", "seeders", json!("many")),
        ("seeders-null", "seeders", Value::Null),
        ("seeders-neg", "seeders", json!(-3)),
        ("seeders-float", "seeders", json!(2.5)),
        ("leechers-big", "leechers", json!(3_000_000_000u64)),
        ("times-neg", "times_completed", json!(-1)),
        ("times-text", "times_completed", json!("40")),
        ("size-text", "size", json!("500 MB")),
        ("size-number-text", "size", json!("1234")),
        ("size-float", "size", json!(5.5)),
        ("size-null", "size", Value::Null),
        ("added-null", "added", Value::Null),
        ("added-z", "added", json!("2026-11-10T12:34:56Z")),
        ("added-local", "added", json!("2026-11-10T12:34:56")),
        ("added-space", "added", json!("2026-11-10 12:34:56")),
        ("added-offset", "added", json!("2026-11-10T12:34:56+05:30")),
        ("added-text", "added", json!("yesterday")),
        ("added-number", "added", json!(1_762_770_000)),
        ("utadded-text", "utadded", json!("soon")),
        ("comments-neg", "comments", json!(-1)),
        ("numfiles-text", "numfiles", json!("3")),
        ("filename-null", "filename", Value::Null),
        ("filename-blank", "filename", json!("  ")),
        ("filename-number", "filename", json!(42)),
        ("name-null", "name", Value::Null),
        ("freeleech-bool", "freeleech", json!(true)),
        ("freeleech-null", "freeleech", Value::Null),
        ("category-text", "type_category", json!("2")),
        ("category-null", "type_category", Value::Null),
        ("medium-text", "type_medium", json!("1")),
        ("exclusive-text", "type_exclusive", json!("1")),
        ("origin-2", "type_origin", json!(2)),
        ("imdb-null", "imdb", Value::Null),
        ("imdb-id-text", "imdb", json!({"id": "tt0111161", "year": 2019})),
        ("imdb-id-null", "imdb", json!({"id": null, "year": 2019})),
        ("imdb-year-text", "imdb", json!({"id": 111_161, "year": "2019"})),
        ("imdb-genres-text", "imdb", json!({"id": 111_161, "genres": "Drama"})),
        ("imdb-text", "imdb", json!("tt0111161")),
        ("tvdb-episode-number", "tvdb", json!({"id": 71998, "season": "1", "episode": 2})),
        ("tvdb-id-text", "tvdb", json!({"id": "x"})),
        ("missing", "seeders", json!("__missing__")),
        ("id-missing", "id", json!("__missing__")),
        ("title-none", "name", json!("__none__")),
    ];
    for (case, field, value) in variants {
        let mut t = few();
        if value == "__missing__" && case == "missing" {
            for k in [
                "seeders",
                "leechers",
                "added",
                "size",
                "filename",
                "type_category",
                "type_medium",
                "imdb",
                "freeleech",
            ] {
                t[0].as_object_mut().expect("torrent").remove(k);
            }
        } else if value == "__missing__" {
            t[0].as_object_mut().expect("torrent").remove(field);
        } else if value == "__none__" {
            t[0]["name"] = Value::Null;
            t[0]["filename"] = Value::Null;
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
                search(case, &[("t", "search"), ("q", case)]),
            ],
        });
    }
    g
}

/// The second phase, on the stepped clock: the back-off after each of the site's limits, a
/// refused passkey and an error, the answers during it, the search once it ran out.
fn clocked() -> Vec<Group> {
    let q = |case: &'static str| search(case, &[("t", "search"), ("q", case)]);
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
        group("c-403-after", failing(403, "text/html", "<html>Forbidden</html>", Some("120"))),
        group("c-429-after", failing(429, "text/plain", "Too many requests", Some("120"))),
        group("c-503", failing(503, "text/html", "<html>Unavailable</html>", None)),
        group("c-status-5", refused()),
        group("c-status-1", failing(200, "application/json", r#"{"status":1,"message":"Failure"}"#, None)),
    ]
}

/// What the recording shows of Prowlarr's HDBits (goldens `native/hdbits.json` and
/// `native/hdbits-clock.json`): the rules dredgr's follows unless a difference is declared.
#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::super::{Phase, digest};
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
            "the model changed: `cargo xt compare native hdbits`"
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

    /// Each request's body without the credentials, as compact JSON.
    fn bodies(s: &Value) -> Vec<String> {
        s["upstream"]
            .as_array()
            .expect("upstream")
            .iter()
            .map(|u| {
                assert_eq!((u["method"].as_str(), u["uri"].as_str()), (Some("POST"), Some("/api/torrents")));
                assert_eq!(u["headers"], json!([["accept", "application/json"], ["content-type", "application/json"]]));
                let mut body: Value = serde_json::from_str(u["body"].as_str().expect("body")).expect("JSON body");
                let o = body.as_object_mut().expect("object");
                assert_eq!(
                    (o.remove("username"), o.remove("passkey")),
                    (Some(json!("dredgruser")), Some(json!("dredgrpass")))
                );
                body.to_string()
            })
            .collect()
    }

    /// The bodies: the term cleaned and trimmed (a film's non-word runs a space, a show's with
    /// its episode); one id (a film's IMDb, a show's TVDb with season and episode, a daily show's
    /// date as the term); categories mapped; `limit` 100, `page` the offset's; music, book and an
    /// id or category the caps lack ask nothing.
    #[test]
    fn hdbits_asks_prowlarrs_bodies() {
        let doc = golden(Phase::Cases);
        let want: &[(&str, &str, &[&str])] = &[
            ("modes-a", "spaces", &[r#"{"limit":100,"search":"lead  and   trail"}"#]),
            ("modes-a", "movie-q", &[r#"{"limit":100,"search":"Some Film The Return 2019"}"#]),
            ("modes-b", "movie-imdb-q", &[r#"{"imdb":{"id":111161},"limit":100}"#]),
            ("modes-b", "movie-tmdb", &[]),
            ("modes-b", "music", &[]),
            ("modes-c", "tv-daily", &[r#"{"limit":100,"search":"Some Show 2024.11.05"}"#]),
            ("modes-c", "tv-ep-only", &[r#"{"limit":100,"search":"Some Show"}"#]),
            ("modes-d", "tv-tvdb-q", &[r#"{"limit":100,"tvdb":{"id":71998}}"#]),
            ("modes-d", "tv-tvdb-daily", &[r#"{"limit":100,"search":"2024-11-05","tvdb":{"id":71998}}"#]),
            ("modes-e", "tv-imdb", &[]),
            ("modes-e", "tv-tvdb-season0", &[r#"{"limit":100,"tvdb":{"episode":"3","id":71998,"season":0}}"#]),
            ("cats-a", "tv", &[r#"{"category":[2,3,5],"limit":100}"#]),
            ("cats-a", "tv-doc", &[]),
            ("cats-b", "custom", &[r#"{"category":[1],"limit":100}"#]),
            ("paging", "limit-offset", &[r#"{"limit":100,"page":2,"search":"x"}"#]),
            ("paging", "offset-only", &[r#"{"limit":100,"search":"x"}"#]),
            ("paging", "limit-big", &[r#"{"limit":100,"page":0,"search":"x"}"#]),
            (
                "filters",
                "keyword",
                &[r#"{"category":[1],"codec":[1,5],"limit":100,"medium":[3],"origin":[0,1],"search":"x"}"#],
            ),
        ];
        for (g, case, expected) in want {
            let s = step(&doc, g, "search", Some(case));
            assert_eq!(bodies(s), expected.iter().map(|c| c.to_string()).collect::<Vec<_>>(), "{g} {case}");
            assert_eq!(s["status"], 200, "{g} {case}");
        }
        assert_eq!(step(&doc, "modes-b", "search", Some("movie-imdb-0"))["status"], 400);
    }

    /// Rows: the site's order; the file name without `.torrent` as the title, the name for XXX,
    /// full discs or no file name; an unmapped category or no title dropped; `internal`,
    /// `exclusive` before the factor tags; which values fail the search.
    #[test]
    fn hdbits_reads_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let items = step(&doc, "rows", "search", Some("rss"))["items"].as_array().expect("items").clone();
        let ids: Vec<&str> = items.iter().map(|i| i["guid"].as_str().unwrap()).collect();
        assert_eq!(
            ids,
            ["2203", "2101", "2305", "2004", "2450", "2022", "2777", "2500", "2600", "2650", "2750", "2800"]
                .map(|n| format!("HDBits-{n}"))
        );
        let titles: Vec<&str> = items.iter().map(|i| i["title"].as_str().unwrap()).collect();
        assert_eq!(
            titles[..5],
            [
                "Some.Film.2019.1080p.BluRay.x264-GRP",
                "Some.Show.S01E02.1080p.WEB-DL-GRP",
                "Some Film 2019 1080p Blu-ray AVC",
                "Some.Film.2019.2160p.REMUX-GRP",
                "Adult Film 2020 1080p"
            ]
        );
        assert_eq!(titles[9], "demo.reel");
        assert_eq!(items[5]["attr:tag"], "internal,exclusive,halfleech");
        assert_eq!(
            (items[4]["attr:downloadvolumefactor"].as_str(), items[4]["attr:uploadvolumefactor"].as_str()),
            (Some("0"), Some("0"))
        );
        for case in [
            "id-null",
            "id-missing",
            "seeders-null",
            "seeders-bad",
            "leechers-big",
            "times-neg",
            "size-text",
            "size-null",
            "added-null",
            "added-text",
            "added-number",
            "utadded-text",
            "comments-neg",
            "category-null",
            "imdb-id-text",
            "imdb-id-null",
            "imdb-genres-text",
            "imdb-text",
            "tvdb-id-text",
        ] {
            assert_eq!(step(&doc, case, "search", Some(case))["status"], 429, "{case}");
        }
        for (case, items) in [("title-none", 2), ("missing", 2), ("freeleech-bool", 3)] {
            assert_eq!(step(&doc, case, "search", Some(case))["items"].as_array().map(Vec::len), Some(items), "{case}");
        }
        assert_eq!(step(&doc, "filters", "search", Some("rss"))["items"].as_array().map(Vec::len), Some(1));
    }

    /// Failures: 401 asked twice, 5xx three times; a status other than success fails, a name or
    /// a text of 0 is success; only HTML refused by its type; 403 an hour whatever `Retry-After`
    /// says, 429 the generic rule, the rest the ladder's first rung.
    #[test]
    fn hdbits_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, asks) in [("e401", 2), ("e500", 3), ("e503", 3), ("e403", 1), ("html", 1), ("status-5", 1)] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), s["upstream"].as_array().map(Vec::len)), (Some(429), Some(asks)), "{g}");
        }
        for g in ["status-text", "status-name", "data-empty", "charset", "text-plain", "keys-case"] {
            assert_eq!(step(&doc, g, "search", Some("keyword"))["status"], 200, "{g}");
        }
        assert!(
            step(&doc, "test-fails", "add", None)["errors"][0]["errorMessage"]
                .as_str()
                .is_some_and(|m| m.contains("AuthFailed: Invalid authentication credentials"))
        );
        let clock = golden(Phase::Clocked);
        for (g, backoff, asks) in [
            ("c-403", 3600, 1),
            ("c-403-after", 3600, 1),
            ("c-429-after", 300, 1),
            ("c-503", 60, 3),
            ("c-status-5", 60, 1),
            ("c-status-1", 60, 1),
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
