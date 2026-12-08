//! SceneHD: the model of its JSON API and the case table. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/SceneHD.cs` speaks it (read as data, custom-code rule): no
//! login; the user's passkey (32 characters) in every search's query; a search is
//! `GET <base>browse.php?api=&passkey=<key>&search=[<imdb> ]<term>[&cat=<id>,<id>..]`, answered
//! with a JSON list of torrents read field by field as Newtonsoft's `Value<T>` converts them
//! (`id`, `name`, `added`, `is_freeleech`, `category`, `size`, `times_completed`, `numfiles`,
//! `seeders`, `leechers`, `imdbid`). A file is `download.php?id=<id>&passkey=<key>`, no cookie.
//! No account and no public page of the site: the shapes of the site's values (texts or numbers)
//! and its answer to a wrong passkey (a text naming it, which Prowlarr's parser looks for) are
//! assumed.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "scenehd",
    implementation: "SceneHD",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

/// 32 characters, as Prowlarr's validator asks; fake, its dashes keep it from looking like a
/// secret to the pre-push check.
pub(super) const PASSKEY: &str = "dredgr-fake-scenehd-key-00000001";

pub(super) const SEARCH: &str = "browse.php";
const FILES: &str = "download.php";

/// What the site answers a search with a wrong passkey (the text Prowlarr's parser looks for).
pub(super) const REFUSED: &str = "User not found or passkey not set";

pub(super) fn creds() -> Vec<(&'static str, Value)> {
    vec![("passkey", json!(PASSKEY))]
}

/// A torrent as the site's JSON gives it: every field Prowlarr reads, as a PHP site's rows come
/// (texts), and a few it does not.
pub(super) fn torrent(id: u64, name: &str, category: &str, added: &str) -> Value {
    json!({
        "id": id.to_string(), "name": name, "added": added, "is_freeleech": "0", "category": category,
        "size": (8_589_934_592u64 + id).to_string(), "times_completed": "140", "numfiles": "12",
        "seeders": "25", "leechers": "4", "imdbid": "tt0111161", "comments": "3", "descr": "x",
    })
}

/// The torrents of the `rows` group, in the site's order (not by date): every category, values
/// as texts and as numbers, the freeleech flag's and the IMDb id's shapes.
pub(super) fn torrents() -> Vec<Value> {
    let mut t = vec![
        torrent(4203, "Some Film 2019 1080p BluRay x264-GRP", "1", "2026-11-10 12:34:56"),
        torrent(4101, "Some Show S01E02 1080p WEB-DL", "5", "2026-11-12 08:00:00"),
        torrent(4305, "Some Film 2019 2160p Remux", "2", "2026-11-01 00:00:00"),
        torrent(4004, "Other Movie 2020 720p", "4", "2026-11-10 12:34:56"),
        torrent(4450, "Some Show S02 2160p WEB", "6", "2026-11-05 23:59:59"),
        torrent(4022, "Other Show S03E04 720p HDTV", "7", "2026-11-06 01:02:03"),
        torrent(4777, "Some Film 2019 BD50 COMPLETE BLURAY", "8", "2026-11-07 10:00:00"),
        torrent(4500, "Some Film 2019 Complete Bluray", "22", "2026-11-08 11:00:00"),
        torrent(4600, "Adult Film 2020", "10", "2026-11-09 12:00:00"),
        torrent(4650, "Some Film 2019 Subpack", "16", "2026-11-09 13:00:00"),
        torrent(4700, "Some Band Live 2020 1080p MVID", "13", "2026-11-09 14:00:00"),
        torrent(4750, "Strasse Łódź Other 2021 ☃", "9", "2026-11-09 15:00:00"),
        torrent(4800, "Café <Spécial> \"Quoted\" 2018 x_y", "1", "2026-11-09 16:00:00"),
        torrent(4850, "Zero Counts 2020 1080p", "1", "2026-11-09 17:00:00"),
        torrent(4900, "Numbers Film 2020 1080p", "1", "2026-11-09 18:00:00"),
    ];
    t[1]["is_freeleech"] = json!("1");
    t[3]["is_freeleech"] = json!(1);
    t[4]["is_freeleech"] = json!(0);
    t[5].as_object_mut().expect("torrent").remove("is_freeleech");
    t[1]["imdbid"] = json!("tt0320037");
    t[3]["imdbid"] = json!("0111161");
    t[4]["imdbid"] = json!("");
    t[5]["imdbid"] = Value::Null;
    t[6].as_object_mut().expect("torrent").remove("imdbid");
    t[7]["imdbid"] = json!("tt0");
    for k in ["seeders", "leechers", "times_completed", "numfiles", "size"] {
        t[13][k] = json!("0");
    }
    for k in ["id", "size", "times_completed", "numfiles", "seeders", "leechers", "category", "is_freeleech"] {
        let n: i64 = t[14][k].as_str().expect("text").parse().expect("a number");
        t[14][k] = json!(n);
    }
    t
}

pub(super) fn answer(torrents: &[Value]) -> String {
    Value::Array(torrents.to_vec()).to_string()
}

fn few() -> Vec<Value> {
    torrents()[..3].to_vec()
}

pub(super) fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": SEARCH, "status": status, "content_type": content_type, "body": body})
}

/// The site's login page (where a browser without a session is sent).
pub(super) const LOGIN_PAGE: &str = "<!DOCTYPE html><html><head><title>SceneHD :: Login</title></head><body><form action=\"takelogin.php\" method=\"post\"><input name=\"username\"><input name=\"password\" type=\"password\"></form></body></html>";

pub(super) fn site_with(search: Value) -> Value {
    let routes = vec![
        search,
        json!({"method": "GET", "path": FILES, "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}),
        json!({"method": "GET", "path": "login.php", "status": 200, "content_type": "text/html; charset=utf-8", "body": LOGIN_PAGE}),
    ];
    json!({"kind": "json", "total": 0, "routes": routes})
}

pub(super) fn site(torrents: &[Value]) -> Value {
    site_with(search_route(200, "application/json", &answer(torrents)))
}

fn refused() -> Value {
    site_with(search_route(200, "text/html; charset=utf-8", REFUSED))
}

fn groups() -> Vec<Group> {
    let mut g = vec![
        // Split so they run at once: Prowlarr waits 2 s between an indexer's requests.
        Group {
            name: "modes-a",
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "Some Film")]),
                search("q-special", &[("t", "search"), ("q", "Café & co +1 \"quoted\" a’b–c 100% (x) [y] ;=")]),
                search("spaces", &[("t", "search"), ("q", "  lead  and   trail  ")]),
                search("movie-rss", &[("t", "movie")]),
                search("movie-q", &[("t", "movie"), ("q", "Some Film: The Return (2019)")]),
                search("movie-q-special", &[("t", "movie"), ("q", "Café & co +1 \"quoted\" a’b–c 100% x_y")]),
            ],
        },
        Group {
            name: "modes-b",
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt0111161")]),
                search("movie-imdb-q", &[("t", "movie"), ("imdbid", "tt0111161"), ("q", "Some Film")]),
                search("movie-imdb-bare", &[("t", "movie"), ("imdbid", "111161")]),
                search("movie-tmdb", &[("t", "movie"), ("tmdbid", "278"), ("q", "Some Film")]),
                search("music", &[("t", "music"), ("q", "Some Band: Live & Loud")]),
                search("music-rss", &[("t", "music")]),
                search("book", &[("t", "book"), ("q", "Some Book: Part 2")]),
                search("book-rss", &[("t", "book")]),
            ],
        },
        Group {
            name: "modes-c",
            settings: creds(),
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
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt0320037"), ("q", "Some Show")]),
                search("tv-imdb-only", &[("t", "tvsearch"), ("imdbid", "tt0320037"), ("season", "1"), ("ep", "2")]),
                search("tv-tvdb", &[("t", "tvsearch"), ("tvdbid", "71998"), ("q", "Some Show")]),
                search("tv-season0", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "0")]),
                search("tv-season-only", &[("t", "tvsearch"), ("season", "3")]),
                search("tv-season-ep-only", &[("t", "tvsearch"), ("season", "3"), ("ep", "4")]),
                search("tv-ep-text", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2a")]),
            ],
        },
        Group {
            name: "filter",
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("one", &[("t", "search"), ("q", "film")]),
                search("four", &[("t", "search"), ("q", "Some Film 2019 GRP")]),
                search("none", &[("t", "search"), ("q", "zzz")]),
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt0111161"), ("q", "zzz")]),
                search("tv-two", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
                search("cleaned", &[("t", "search"), ("q", "Lodz")]),
            ],
        },
        Group {
            name: "cats-a",
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("movies", &[("t", "search"), ("cat", "2000")]),
                search("tv", &[("t", "search"), ("cat", "5000")]),
                search("movies-hd", &[("t", "movie"), ("cat", "2040")]),
                search("tv-uhd", &[("t", "tvsearch"), ("cat", "5045")]),
                search("mixed", &[("t", "search"), ("cat", "5040,2050,2045")]),
            ],
        },
        Group {
            name: "cats-b",
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("custom", &[("t", "search"), ("cat", "100001")]),
                search("unmapped", &[("t", "search"), ("cat", "7000")]),
                search("part-mapped", &[("t", "search"), ("cat", "7000,6000")]),
                search("audio", &[("t", "music"), ("cat", "3000")]),
                search("other", &[("t", "search"), ("cat", "8000")]),
                search("q-cat", &[("t", "search"), ("q", "film"), ("cat", "2000")]),
            ],
        },
        Group {
            name: "paging",
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("limit-offset", &[("t", "search"), ("limit", "20"), ("offset", "40")]),
                search("offset-only", &[("t", "search"), ("offset", "50")]),
                search("limit-small", &[("t", "search"), ("q", "film"), ("limit", "2")]),
            ],
        },
        Group {
            name: "rows",
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Stored,
                Step::Grab { item: 0 },
                Step::Grab { item: 14 },
                Step::Test,
            ],
        },
        Group {
            name: "passkey-odd",
            settings: vec![("passkey", json!("dredgr-fake-scenehd key+000/0=1&"))],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search"), ("q", "Some Film")]),
                Step::Grab { item: 0 },
            ],
        },
        Group {
            name: "passkey-padded",
            settings: vec![("passkey", json!(" dredgr-fake-scenehd-key-000001 "))],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
            ],
        },
        Group {
            name: "test-fails",
            settings: creds(),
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
            settings: creds(),
            steps: vec![Step::Site { site: refused() }, Step::Add { force: true }, search("rss", &[("t", "search")])],
        },
        Group {
            name: "add-empty",
            settings: creds(),
            steps: vec![Step::Site { site: site(&[]) }, Step::Add { force: false }],
        },
        Group {
            name: "passkey-revoked",
            settings: creds(),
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
        ("add-blank", vec![("passkey", json!("  "))], false),
        ("add-short", vec![("passkey", json!("dredgr-fake-scenehd-key-0000001"))], false),
        ("add-long", vec![("passkey", json!("dredgr-fake-scenehd-key-000000001"))], false),
        ("add-none-force", Vec::new(), true),
        ("add-short-force", vec![("passkey", json!("dredgr-fake-scenehd-key-0000001"))], true),
    ] {
        g.push(Group { name, settings, steps: vec![Step::Site { site: site(&few()) }, Step::Add { force }] });
    }
    let files: [(&'static str, Value); 7] = [
        ("grab-403", json!({"status": 403, "content_type": "text/html", "body": "<html>Forbidden</html>"})),
        ("grab-404", json!({"status": 404, "content_type": "text/html", "body": "<html>Not found</html>"})),
        ("grab-500", json!({"status": 500, "content_type": "text/html", "body": "<html>Error</html>"})),
        ("grab-html", json!({"status": 200, "content_type": "text/html; charset=utf-8", "body": LOGIN_PAGE})),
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
        r["path"] = json!(FILES);
        r["method"] = json!("GET");
        routes.insert(1, r);
        if name == "grab-redirect" {
            routes.push(json!({"path": "files/moved.torrent", "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
        }
        g.push(Group {
            name,
            settings: creds(),
            steps: vec![
                Step::Site { site: s },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                search("after", &[("t", "search"), ("q", "film")]),
            ],
        });
    }
    let html = "text/html; charset=utf-8";
    let js = "application/json";
    let failing: Vec<(&'static str, Value)> = vec![
        ("e401", search_route(401, js, "[]")),
        ("e403", search_route(403, html, "<html>Forbidden</html>")),
        ("e403-json", search_route(403, js, &answer(&few()))),
        ("e404", search_route(404, html, "<html>Not found</html>")),
        ("e429", search_route(429, html, "<html>Too many requests</html>")),
        ("e500", search_route(500, html, "<html>Server Error</html>")),
        ("e503", search_route(503, html, "<html>Service unavailable</html>")),
        ("refused", search_route(200, html, REFUSED)),
        ("refused-json", search_route(200, js, &json!({"error": REFUSED}).to_string())),
        (
            "refused-in-list",
            search_route(200, js, &answer(&[torrent(4203, &format!("Film {REFUSED}"), "1", "2026-11-10 12:34:56")])),
        ),
        ("login-page", search_route(200, html, LOGIN_PAGE)),
        ("html-json", search_route(200, html, &answer(&few()))),
        ("empty-body", search_route(200, js, "")),
        ("null", search_route(200, js, "null")),
        ("object", search_route(200, js, "{\"error\": \"Too many requests\"}")),
        ("object-empty", search_route(200, js, "{}")),
        ("list-empty", search_route(200, js, "[]")),
        ("list-numbers", search_route(200, js, "[1, 2]")),
        ("list-null", search_route(200, js, "[null]")),
        ("list-lists", search_route(200, js, "[[1]]")),
        ("string", search_route(200, js, "\"x\"")),
        ("trailing", search_route(200, js, &format!("{} x", answer(&few())))),
        ("two-lists", search_route(200, js, &format!("{}{}", answer(&few()[..1]), answer(&few()[1..])))),
        ("bom", search_route(200, js, &format!("\u{feff}{}", answer(&few())))),
        ("comment", search_route(200, js, &format!("/* x */{}", answer(&few())))),
        (
            "single-quotes",
            search_route(
                200,
                js,
                "[{'id': '4203', 'name': 'Single Film 2019', 'added': '2026-11-10 12:34:56', 'category': '1', 'size': '1', 'seeders': '1', 'leechers': '1'}]",
            ),
        ),
        (
            "redirect-page",
            json!({"method": "GET", "path": SEARCH, "status": 302, "content_type": html, "headers": [["Location", "{BASE}browse2.php"]], "body": ""}),
        ),
        (
            "redirect-login",
            json!({"method": "GET", "path": SEARCH, "status": 302, "content_type": html, "headers": [["Location", "{BASE}login.php"]], "body": ""}),
        ),
        (
            "latin1",
            json!({"method": "GET", "path": SEARCH, "status": 200, "content_type": "application/json; charset=iso-8859-1", "body": answer(&[torrent(4203, "Caf\u{e9} Film 2019", "1", "2026-11-10 12:34:56")]), "body_latin1": true}),
        ),
    ];
    for (name, route) in failing {
        let mut s = site_with(route);
        if name.starts_with("redirect") {
            s["routes"].as_array_mut().expect("routes").push(json!({"method": "GET", "path": "browse2.php", "status": 200, "content_type": js, "body": answer(&few())}));
        }
        g.push(Group {
            name,
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: s },
                search("keyword", &[("t", "search"), ("q", "film")]),
                Step::Site { site: site(&few()) },
                search("after", &[("t", "search"), ("q", "film")]),
            ],
        });
    }
    // A group each: Prowlarr backs an indexer off after a failure.
    type Change = fn(&mut Value);
    let variants: Vec<(&'static str, Change)> = vec![
        ("name-missing", |v| drop(v.as_object_mut().map(|o| o.remove("name")))),
        ("name-null", |v| v["name"] = Value::Null),
        ("name-empty", |v| v["name"] = json!("")),
        ("name-blank", |v| v["name"] = json!("  ")),
        ("name-number", |v| v["name"] = json!(2019)),
        ("name-float", |v| v["name"] = json!(1.50)),
        ("name-bool", |v| v["name"] = json!(true)),
        ("name-object", |v| v["name"] = json!({"x": 1})),
        ("name-spaces", |v| v["name"] = json!("  Spaced Film 2019  ")),
        ("name-date", |v| v["name"] = json!("2026-11-10T12:34:56")),
        ("id-missing", |v| drop(v.as_object_mut().map(|o| o.remove("id")))),
        ("id-null", |v| v["id"] = Value::Null),
        ("id-spaces", |v| v["id"] = json!(" 4203 ")),
        ("id-float", |v| v["id"] = json!(4203.5)),
        ("id-neg", |v| v["id"] = json!("-5")),
        ("id-big", |v| v["id"] = json!(9_000_000_000u64)),
        ("id-text", |v| v["id"] = json!("abc")),
        ("id-empty", |v| v["id"] = json!("")),
        ("added-missing", |v| drop(v.as_object_mut().map(|o| o.remove("added")))),
        ("added-null", |v| v["added"] = Value::Null),
        ("added-iso", |v| v["added"] = json!("2026-11-10T12:34:56")),
        ("added-iso-z", |v| v["added"] = json!("2026-11-10T12:34:56Z")),
        ("added-date", |v| v["added"] = json!("2026-11-10")),
        ("added-fraction", |v| v["added"] = json!("2026-11-10 12:34:56.789")),
        ("added-spaces", |v| v["added"] = json!(" 2026-11-10 12:34:56 ")),
        ("added-one-digit", |v| v["added"] = json!("2026-11-10 2:34:56")),
        ("added-bad-day", |v| v["added"] = json!("2026-02-30 12:34:56")),
        ("added-number", |v| v["added"] = json!(1_794_313_296)),
        ("added-zero", |v| v["added"] = json!("0000-00-00 00:00:00")),
        ("free-bool", |v| v["is_freeleech"] = json!(true)),
        ("free-two", |v| v["is_freeleech"] = json!("2")),
        ("free-null", |v| v["is_freeleech"] = Value::Null),
        ("free-empty", |v| v["is_freeleech"] = json!("")),
        ("free-text", |v| v["is_freeleech"] = json!("yes")),
        ("free-float", |v| v["is_freeleech"] = json!(0.5)),
        ("cat-missing", |v| drop(v.as_object_mut().map(|o| o.remove("category")))),
        ("cat-null", |v| v["category"] = Value::Null),
        ("cat-unknown", |v| v["category"] = json!("999")),
        ("cat-float", |v| v["category"] = json!(1.0)),
        ("cat-spaces", |v| v["category"] = json!(" 1 ")),
        ("cat-list", |v| v["category"] = json!([1])),
        ("size-float", |v| v["size"] = json!(1024.5)),
        ("size-null", |v| v["size"] = Value::Null),
        ("size-missing", |v| drop(v.as_object_mut().map(|o| o.remove("size")))),
        ("size-neg", |v| v["size"] = json!("-1")),
        ("size-text", |v| v["size"] = json!("8 GB")),
        ("size-empty", |v| v["size"] = json!("")),
        ("grabs-missing", |v| drop(v.as_object_mut().map(|o| o.remove("times_completed")))),
        ("grabs-null", |v| v["times_completed"] = Value::Null),
        ("grabs-big", |v| v["times_completed"] = json!("3000000000")),
        ("grabs-neg", |v| v["times_completed"] = json!(-3)),
        ("files-missing", |v| drop(v.as_object_mut().map(|o| o.remove("numfiles")))),
        ("files-bool", |v| v["numfiles"] = json!(true)),
        ("seeders-neg", |v| v["seeders"] = json!("-3")),
        ("seeders-empty", |v| v["seeders"] = json!("")),
        ("seeders-big", |v| v["seeders"] = json!(3_000_000_000u64)),
        ("leechers-missing", |v| drop(v.as_object_mut().map(|o| o.remove("leechers")))),
        ("peers-sum", |v| {
            v["seeders"] = json!(2_000_000_000);
            v["leechers"] = json!(2_000_000_000)
        }),
        ("imdb-number", |v| v["imdbid"] = json!(111_161)),
        ("imdb-short", |v| v["imdbid"] = json!("tt1")),
        ("imdb-long", |v| v["imdbid"] = json!("tt123456789")),
        ("imdb-upper", |v| v["imdbid"] = json!("TT0111161")),
        ("imdb-url", |v| v["imdbid"] = json!("https://www.imdb.com/title/tt0111161/")),
        ("imdb-newline", |v| v["imdbid"] = json!("tt0111161\n")),
        ("imdb-spaces", |v| v["imdbid"] = json!(" tt0111161")),
        ("imdb-object", |v| v["imdbid"] = json!({"id": "tt0111161"})),
        ("keys-case", |v| {
            let n = v["name"].take();
            v.as_object_mut().map(|o| o.remove("name"));
            v["Name"] = n
        }),
        ("key-twice", |v| v["name"] = json!("Twice Film 2019")),
    ];
    for (case, change) in variants {
        let mut rows = few();
        change(&mut rows[0]);
        let mut body = answer(&rows);
        if case == "key-twice" {
            body = body.replacen("{", "{\"name\":\"First Film 2019\",", 1);
        }
        g.push(Group {
            name: case,
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site_with(search_route(200, "application/json", &body)) },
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
        settings: creds(),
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
    let mut bad_row = few();
    bad_row[0]["added"] = json!("abc");
    vec![
        group("c-refused", refused()),
        group("c-429", failing(429, "text/html", "<html>Too many requests</html>", None)),
        group("c-429-after", failing(429, "text/html", "<html>Too many requests</html>", Some("120"))),
        group("c-503", failing(503, "text/html", "<html>Service unavailable</html>", None)),
        group("c-html", failing(200, "text/html; charset=utf-8", LOGIN_PAGE, None)),
        group("c-row-bad", site(&bad_row)),
    ]
}

/// What the recording shows of Prowlarr's SceneHD (goldens `native/scenehd.json` and
/// `native/scenehd-clock.json`): the rules dredgr's follows unless a difference is
/// declared.
#[cfg(test)]
mod tests {
    use serde_json::Value;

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
            "the model changed: `cargo xt compare native scenehd`"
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

    /// The searches: the passkey, the IMDb id (movies) before the term trimmed and cleaned, a
    /// show's episode, the site's categories joined by `,`; books asked; no paging, no term
    /// filter; the file's link with the passkey as written.
    #[test]
    fn scenehd_asks_prowlarrs_queries() {
        let doc = golden(Phase::Cases);
        let at = |rest: &str| format!("/browse.php?api=&passkey={}&search={rest}", super::PASSKEY);
        let want: &[(&str, &str, &str)] = &[
            ("modes-a", "spaces", "lead++and+++trail"),
            ("modes-b", "movie-imdb-q", "tt0111161+Some+Film"),
            ("modes-b", "book", "Some+Book+Part+2"),
            ("modes-c", "tv-season-ep", "Some+Show+S01E02"),
            ("modes-d", "tv-season-only", "S03"),
            ("cats-a", "mixed", "&cat=2%2C8%2C5%2C7%2C22"),
        ];
        for (g, case, rest) in want {
            assert_eq!(step(&doc, g, "search", Some(case))["upstream"][0]["uri"], at(rest), "{g} {case}");
        }
        for (g, case) in [("modes-d", "tv-imdb"), ("cats-b", "unmapped"), ("paging", "offset-only")] {
            assert_eq!(step(&doc, g, "search", Some(case))["upstream"].as_array().map(Vec::len), Some(0), "{g} {case}");
        }
        assert_eq!(step(&doc, "filter", "search", Some("none"))["items"].as_array().map(Vec::len), Some(15));
        assert_eq!(
            step(&doc, "passkey-odd", "grab", None)["upstream"][0]["uri"],
            "/download.php?id=4203&passkey=dredgr-fake-scenehd%20key+000/0=1&"
        );
    }

    /// Failures: any status but 429 and 5xx read (a 401's `[]` is no releases, a 403's list
    /// read); a redirect followed; the refusal, a byte-order mark and `{}` fail; an empty answer
    /// refuses the add; the refusal backs off a minute, 429 an hour, `Retry-After` as the
    /// generic ladder has it.
    #[test]
    fn scenehd_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, status, asks) in [
            ("e401", 200, 1),
            ("e403-json", 200, 1),
            ("e500", 429, 3),
            ("redirect-page", 200, 2),
            ("redirect-login", 429, 2),
            ("refused", 429, 1),
            ("refused-in-list", 429, 1),
            ("bom", 429, 1),
            ("object-empty", 429, 1),
            ("comment", 200, 1),
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!(
                (s["status"].as_u64(), s["upstream"].as_array().map(Vec::len)),
                (Some(status), Some(asks)),
                "{g}"
            );
        }
        assert_eq!(step(&doc, "add-empty", "add", None)["status"], 400);
        let clock = golden(Phase::Clocked);
        for (g, backoff) in
            [("c-refused", 60), ("c-429", 3600), ("c-429-after", 300), ("c-503", 60), ("c-html", 60), ("c-row-bad", 60)]
        {
            assert_eq!(
                step(&clock, g, "search", Some("limited"))["indexer_status"]["backoff_s"].as_i64(),
                Some(backoff),
                "{g}"
            );
        }
    }
}
