//! TorrentDay: the model of its JSON search and the case table. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/TorrentDay.cs` speaks it (read as data, custom-code rule):
//! no login; the user's browser cookie (a setting) on every request; a search is
//! `GET <base>t.json?<cat>;<cat>..[;free];q=[<imdb>+]<term>`, answered with a JSON list of
//! torrents read as Newtonsoft's `dynamic` reads them (`name`, `t`, `c`, `size`, `files`,
//! `completed`, `seeders`, `leechers`, `ctime`, `imdb-id`, `download-multiplier`). A file is
//! `download.php/<t>/<t>.torrent`, fetched with the cookie. No account and no public page of the
//! site: the refusal of a stale cookie (a redirect to `login.php`, which Prowlarr's parser names)
//! and the fields Prowlarr does not read are assumed.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "torrentday",
    implementation: "TorrentDay",
    groups,
    clocked,
    request_headers: &["cookie"],
    preset: None,
    api_host: false,
};

/// The session cookie the site takes, and the cookie setting every group adds with. Fake; the
/// dashes keep them from looking like secrets to the pre-push check.
pub(super) const PASS: &str = "pass=dredgr-pass-fake-0000-0001";
pub(super) const COOKIE: &str = "uid=1234567; pass=dredgr-pass-fake-0000-0001";

pub(super) const SEARCH: &str = "t.json";

pub(super) fn creds(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("cookie", json!(COOKIE))];
    s.extend(extra.iter().cloned());
    s
}

/// A torrent as the site's JSON gives it: every field Prowlarr reads and a few it does not.
pub(super) fn torrent(t: u64, name: &str, c: u32, ctime: i64) -> Value {
    json!({
        "t": t, "name": name, "c": c, "size": 8_589_934_592u64 + t, "files": 12, "completed": 140,
        "seeders": 25, "leechers": 4, "ctime": ctime, "imdb-id": "tt0111161", "download-multiplier": 1,
        "tags": "", "comments": 3,
    })
}

/// The torrents of the `rows` group, in the site's order (not by date): every branch of
/// Prowlarr's reader (the factor's shapes, the IMDb id's, categories, two of one date).
pub(super) fn torrents() -> Vec<Value> {
    let mut t = vec![
        torrent(3203, "Some Film 2019 1080p BluRay x264-GRP", 11, 1_794_313_296),
        torrent(3101, "Some Show S01E02 1080p WEB-DL", 7, 1_794_470_400),
        torrent(3305, "Some Film 2019 2160p Remux", 96, 1_793_491_200),
        torrent(3004, "Other Movie 2020 720p", 44, 1_794_313_296),
        torrent(3450, "Half Film 2020 1080p", 22, 1_793_872_800),
        torrent(3022, "Quarter Show S02 1080p", 14, 1_793_962_800),
        torrent(3777, "Limited Film 2018 1080p", 5, 1_794_052_800),
        torrent(3500, "Inside & Film 2022 720p", 48, 1_794_142_800),
        torrent(3600, "Music Video 2020", 16, 1_794_232_800),
        torrent(3650, "Strasse Łódź Film 2021 ☃", 1, 1_793_718_000),
        torrent(3700, "Zero Counts x_y 2020", 29, 1_793_808_000),
        torrent(3750, "Free Half Film 2020", 3, 1_793_640_000),
        torrent(3800, "Café <Spécial> \"Quoted\" 2018", 25, 1_794_420_000),
        torrent(3850, "Some Album 2019 FLAC", 27, 1_794_423_600),
        torrent(3900, "Two Shows S03 Pack", 34, 1_794_427_200),
    ];
    t[1]["download-multiplier"] = json!(0);
    t[3]["download-multiplier"] = json!(0.5);
    t[4].as_object_mut().expect("torrent").remove("download-multiplier");
    t[5]["download-multiplier"] = Value::Null;
    t[11]["download-multiplier"] = json!(0.0);
    t[1]["imdb-id"] = json!("tt0320037");
    t[3]["imdb-id"] = json!("0111161");
    t[4]["imdb-id"] = json!("");
    t[5]["imdb-id"] = Value::Null;
    t[6].as_object_mut().expect("torrent").remove("imdb-id");
    t[7]["imdb-id"] = json!("TT0111161");
    t[8]["imdb-id"] = json!("tt0111161x");
    for k in ["seeders", "leechers", "completed", "files", "size"] {
        t[10][k] = json!(0);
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
    json!({"method": "GET", "path": SEARCH, "status": status, "content_type": content_type, "body": body, "needs_session": true})
}

/// The site's login page, where a stale cookie is sent.
pub(super) const LOGIN_PAGE: &str = "<!DOCTYPE html><html><head><title>TorrentDay :: Login</title></head><body><form action=\"/tak3login.php\" method=\"post\"><input name=\"username\"><input name=\"password\" type=\"password\"></form></body></html>";

/// A stale cookie is sent to `login.php`, as Prowlarr's parser expects of the site.
pub(super) fn site_for(pass: &str, search: Value) -> Value {
    let mut routes = vec![search];
    for r in torrents() {
        let t = r["t"].as_u64().expect("t");
        routes.push(json!({"method": "GET", "path": format!("download.php/{t}/{t}.torrent"), "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT, "needs_session": true}));
    }
    routes.push(json!({"method": "GET", "path": "login.php", "status": 200, "content_type": "text/html; charset=utf-8", "body": LOGIN_PAGE}));
    json!({
        "kind": "json", "total": 0, "routes": routes,
        "session": {"cookie": pass, "logged_out": {"status": 302, "content_type": "text/html; charset=utf-8", "headers": [["Location", "{BASE}login.php"]], "body": ""}},
    })
}

pub(super) fn site_with(search: Value) -> Value {
    site_for(PASS, search)
}

pub(super) fn site(torrents: &[Value]) -> Value {
    site_with(search_route(200, "application/json", &answer(torrents)))
}

fn refused() -> Value {
    site_for("pass=dredgr-pass-fake-0000-0002", search_route(200, "application/json", &answer(&few())))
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
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt0111161")]),
                search("movie-imdb-q", &[("t", "movie"), ("imdbid", "tt0111161"), ("q", "Some Film")]),
                search("movie-imdb-bare", &[("t", "movie"), ("imdbid", "111161")]),
                search("movie-tmdb", &[("t", "movie"), ("tmdbid", "278"), ("q", "Some Film")]),
                search("music", &[("t", "music"), ("q", "Some Album: Live & Loud")]),
                search("music-rss", &[("t", "music")]),
                search("book", &[("t", "book"), ("q", "Some Book: Part 2")]),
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
                search("tv-imdb-season", &[("t", "tvsearch"), ("imdbid", "tt0320037"), ("season", "2")]),
                search("tv-tvdb", &[("t", "tvsearch"), ("tvdbid", "71998"), ("q", "Some Show")]),
                search("tv-daily-bad", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "2024"), ("ep", "13/45")]),
                search("tv-season0", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "0")]),
                search("tv-season-only", &[("t", "tvsearch"), ("season", "3")]),
                search("tv-season-ep-only", &[("t", "tvsearch"), ("season", "3"), ("ep", "4")]),
                search("tv-ep-text", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2a")]),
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
                search("underscore", &[("t", "search"), ("q", "x_y")]),
                search("accent-case", &[("t", "search"), ("q", "CAFÉ")]),
            ],
        },
        Group {
            name: "filter-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("none", &[("t", "search"), ("q", "zzz")]),
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt0111161"), ("q", "zzz")]),
                search("tv", &[("t", "tvsearch"), ("q", "zzz")]),
                search("tv-season", &[("t", "tvsearch"), ("q", "zzz"), ("season", "1")]),
                search("tv-imdb", &[("t", "tvsearch"), ("q", "zzz"), ("imdbid", "tt0320037")]),
                search("tv-two", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
                search("cleaned", &[("t", "search"), ("q", "Lodz")]),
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
                search("movies-sd", &[("t", "movie"), ("cat", "2030")]),
                search("tv-foreign", &[("t", "tvsearch"), ("cat", "5020")]),
                search("mixed", &[("t", "search"), ("cat", "5040,2050,2030")]),
            ],
        },
        Group {
            name: "cats-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("custom", &[("t", "search"), ("cat", "100011")]),
                search("unmapped", &[("t", "search"), ("cat", "6010")]),
                search("part-mapped", &[("t", "search"), ("cat", "6010,5000")]),
                search("audio", &[("t", "music"), ("cat", "3000")]),
                search("q-cat", &[("t", "search"), ("q", "film"), ("cat", "2000")]),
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
            settings: creds(&[("freeLeechOnly", json!(true))]),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "film"), ("cat", "2000")]),
            ],
        },
        Group {
            name: "cookie-spaces",
            settings: vec![("cookie", json!(format!("  uid=1234567 ;  {PASS} ; ")))],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
            ],
        },
        Group {
            name: "cookie-one",
            settings: vec![("cookie", json!(PASS))],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "cookie-equals",
            settings: vec![("cookie", json!("cf=a=b==; pass=dredgr-pass-fake-0000-0001; x"))],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "cookie-repeat",
            settings: vec![("cookie", json!("pass=old; uid=1; pass=dredgr-pass-fake-0000-0001"))],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "cookie-wide",
            settings: vec![("cookie", json!("uid=é1; pass=dredgr-pass-fake-0000-0001"))],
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
            name: "cookie-revoked",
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
        ("add-blank", vec![("cookie", json!("  "))], false),
        ("add-none-force", Vec::new(), true),
    ] {
        g.push(Group { name, settings, steps: vec![Step::Site { site: site(&few()) }, Step::Add { force }] });
    }
    let files: [(&'static str, Value); 8] = [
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
        (
            "grab-login",
            json!({"status": 302, "content_type": "text/html", "headers": [["Location", "{BASE}login.php"]], "body": ""}),
        ),
    ];
    for (name, route) in files {
        let mut s = site(&few());
        let routes = s["routes"].as_array_mut().expect("routes");
        let mut r = route.clone();
        r["path"] = json!("download.php/3203/3203.torrent");
        r["method"] = json!("GET");
        routes.insert(1, r);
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
    let html = "text/html; charset=utf-8";
    let js = "application/json";
    let failing: Vec<(&'static str, Value)> = vec![
        ("e401", search_route(401, js, "[]")),
        ("e403", search_route(403, html, "<html>Forbidden</html>")),
        ("e403-json", search_route(403, js, "[]")),
        ("e404", search_route(404, html, "<html>Not found</html>")),
        ("e404-json", search_route(404, js, &answer(&few()))),
        ("e429", search_route(429, html, "<html>Too many requests</html>")),
        ("e500", search_route(500, html, "<html>Server Error</html>")),
        ("e503", search_route(503, html, "<html>Service unavailable</html>")),
        ("login-page", search_route(200, html, LOGIN_PAGE)),
        ("html-json", search_route(200, html, &answer(&few()))),
        ("text-json", search_route(200, "text/plain", &answer(&few()))),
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
                "[{'t': 3203, 'name': 'Single Film 2019', 'c': 11, 'size': 1, 'files': 1, 'completed': 1, 'seeders': 1, 'leechers': 1, 'ctime': 1794313296}]",
            ),
        ),
        (
            "redirect-login",
            json!({"method": "GET", "path": SEARCH, "status": 302, "content_type": html, "headers": [["Location", "{BASE}login.php"]], "body": "", "needs_session": true}),
        ),
        (
            "redirect-login-case",
            json!({"method": "GET", "path": SEARCH, "status": 302, "content_type": html, "headers": [["Location", "{BASE}LOGIN.PHP?returnto=t.json"]], "body": "", "needs_session": true}),
        ),
        (
            "redirect-page",
            json!({"method": "GET", "path": SEARCH, "status": 302, "content_type": html, "headers": [["Location", "{BASE}t2.json"]], "body": "", "needs_session": true}),
        ),
        (
            "redirect-301",
            json!({"method": "GET", "path": SEARCH, "status": 301, "content_type": html, "headers": [["Location", "{BASE}t2.json"]], "body": "", "needs_session": true}),
        ),
        (
            "latin1",
            json!({"method": "GET", "path": SEARCH, "status": 200, "content_type": "application/json; charset=iso-8859-1", "body": answer(&[torrent(3203, "Caf\u{e9} Film 2019", 11, 1_794_313_296)]), "body_latin1": true, "needs_session": true}),
        ),
    ];
    for (name, route) in failing {
        let mut s = site_with(route);
        if name.starts_with("redirect") {
            let routes = s["routes"].as_array_mut().expect("routes");
            routes.push(
                json!({"method": "GET", "path": "LOGIN.PHP", "status": 200, "content_type": html, "body": LOGIN_PAGE}),
            );
            routes.push(json!({"method": "GET", "path": "t2.json", "status": 200, "content_type": js, "body": answer(&few()), "needs_session": true}));
        }
        g.push(Group {
            name,
            settings: creds(&[]),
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
        ("name-controls", |v| v["name"] = json!("Film\t2019\u{7f}\u{1}x\n")),
        ("name-spaces", |v| v["name"] = json!("  Spaced Film 2019  ")),
        ("t-missing", |v| drop(v.as_object_mut().map(|o| o.remove("t")))),
        ("t-string", |v| v["t"] = json!("3203")),
        ("t-string-spaces", |v| v["t"] = json!(" 3203 ")),
        ("t-float", |v| v["t"] = json!(3203.5)),
        ("t-neg", |v| v["t"] = json!(-5)),
        ("t-big", |v| v["t"] = json!(9_000_000_000u64)),
        ("t-text", |v| v["t"] = json!("abc")),
        ("cat-missing", |v| drop(v.as_object_mut().map(|o| o.remove("c")))),
        ("cat-null", |v| v["c"] = Value::Null),
        ("cat-string", |v| v["c"] = json!("11")),
        ("cat-unknown", |v| v["c"] = json!(999)),
        ("cat-float", |v| v["c"] = json!(11.0)),
        ("cat-list", |v| v["c"] = json!([11])),
        ("size-string", |v| v["size"] = json!("1024")),
        ("size-float", |v| v["size"] = json!(1024.5)),
        ("size-null", |v| v["size"] = Value::Null),
        ("size-missing", |v| drop(v.as_object_mut().map(|o| o.remove("size")))),
        ("size-neg", |v| v["size"] = json!(-1)),
        ("size-text", |v| v["size"] = json!("8 GB")),
        ("files-missing", |v| drop(v.as_object_mut().map(|o| o.remove("files")))),
        ("files-string", |v| v["files"] = json!("12")),
        ("files-big", |v| v["files"] = json!(3_000_000_000u64)),
        ("completed-null", |v| v["completed"] = Value::Null),
        ("completed-bool", |v| v["completed"] = json!(true)),
        ("seeders-neg", |v| v["seeders"] = json!(-3)),
        ("seeders-string", |v| v["seeders"] = json!("25")),
        ("seeders-empty", |v| v["seeders"] = json!("")),
        ("seeders-big", |v| v["seeders"] = json!(3_000_000_000u64)),
        ("leechers-missing", |v| drop(v.as_object_mut().map(|o| o.remove("leechers")))),
        ("peers-sum", |v| {
            v["seeders"] = json!(2_000_000_000);
            v["leechers"] = json!(2_000_000_000)
        }),
        ("ctime-string", |v| v["ctime"] = json!("1794313296")),
        ("ctime-float", |v| v["ctime"] = json!(1_794_313_296.6)),
        ("ctime-ms", |v| v["ctime"] = json!(1_794_313_296_000i64)),
        ("ctime-neg", |v| v["ctime"] = json!(-86_400)),
        ("ctime-zero", |v| v["ctime"] = json!(0)),
        ("ctime-missing", |v| drop(v.as_object_mut().map(|o| o.remove("ctime")))),
        ("ctime-date", |v| v["ctime"] = json!("2026-11-10 12:34:56")),
        ("imdb-number", |v| v["imdb-id"] = json!(111_161)),
        ("imdb-short", |v| v["imdb-id"] = json!("tt1")),
        ("imdb-long", |v| v["imdb-id"] = json!("tt12345678901")),
        ("imdb-neg", |v| v["imdb-id"] = json!("tt-5")),
        ("imdb-url", |v| v["imdb-id"] = json!("https://www.imdb.com/title/tt0111161/")),
        ("factor-string", |v| v["download-multiplier"] = json!("0.5")),
        ("factor-empty", |v| v["download-multiplier"] = json!("")),
        ("factor-bool", |v| v["download-multiplier"] = json!(false)),
        ("factor-text", |v| v["download-multiplier"] = json!("free")),
        ("factor-big", |v| v["download-multiplier"] = json!(2.25)),
        ("factor-neg", |v| v["download-multiplier"] = json!(-1)),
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
            settings: creds(&[]),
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
    let mut bad_row = few();
    bad_row[0]["t"] = json!("abc");
    vec![
        group("c-logged-out", refused()),
        group("c-429", failing(429, "text/html", "<html>Too many requests</html>", None)),
        group("c-429-after", failing(429, "text/html", "<html>Too many requests</html>", Some("120"))),
        group("c-503", failing(503, "text/html", "<html>Service unavailable</html>", None)),
        group("c-html", failing(200, "text/html; charset=utf-8", LOGIN_PAGE, None)),
        group("c-row-bad", site(&bad_row)),
    ]
}

/// What the recording shows of Prowlarr's TorrentDay (goldens `native/torrentday.json` and
/// `native/torrentday-clock.json`): the rules dredgr's follows unless a difference is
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
            "the model changed: `cargo xt compare native torrentday`"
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

    /// The searches: the site's categories joined by `;` (all of them when none is asked), the
    /// IMDb id and `+` before the term, a show's term cleaned with its episode, no paging; the
    /// cookie on searches and files.
    #[test]
    fn torrentday_asks_prowlarrs_queries() {
        let doc = golden(Phase::Cases);
        let all = "25;96;11;5;103;3;21;22;13;44;48;1;24;104;32;31;33;46;82;14;26;7;34;2;10;4;18;8;9;17;27;23;41;16;29;42;20;102;30;95;47;43;45;28;12;19;6;15;";
        let want: &[(&str, &str, &str)] = &[
            ("modes-a", "spaces", "q=lead++and+++trail"),
            ("modes-a", "movie-q-special", "q=Caf%C3%A9+%26+co+%2B1+%22quoted%22+a%E2%80%99b%E2%80%93c+100%25+x_y"),
            ("modes-b", "movie-imdb", "q=tt0111161+"),
            ("modes-b", "movie-imdb-q", "q=tt0111161+Some+Film"),
            ("modes-c", "tv-q-special", "q=Caf%C3%A9++co+%2B1+quoted"),
            ("modes-c", "tv-season", "q=Some+Show+S01"),
            ("modes-d", "tv-imdb-only", "q=tt0320037+S01E02"),
        ];
        for (g, case, q) in want {
            assert_eq!(
                step(&doc, g, "search", Some(case))["upstream"][0]["uri"],
                format!("/t.json?{all}{q}"),
                "{g} {case}"
            );
        }
        assert_eq!(
            step(&doc, "cats-a", "search", Some("mixed"))["upstream"][0]["uri"],
            "/t.json?25;11;5;103;21;44;1;32;7;q="
        );
        assert_eq!(
            step(&doc, "freeleech", "search", Some("keyword"))["upstream"][0]["uri"],
            "/t.json?25;96;11;5;103;3;21;22;13;44;48;1;free;q=film"
        );
        assert_eq!(step(&doc, "paging", "search", Some("offset-only"))["upstream"].as_array().map(Vec::len), Some(0));
        let grab = &step(&doc, "cookie-spaces", "grab", None)["upstream"][0];
        assert!(
            grab["headers"].as_array().expect("headers").iter().any(|h| h[0] == "cookie" && h[1] == super::COOKIE),
            "{grab}"
        );
        assert_eq!(
            step(&doc, "filter-a", "search", Some("four"))["items"].as_array().map(Vec::len),
            Some(15),
            "no term filter: a show's search keeps the films"
        );
    }

    /// Failures: a 401 asked again and its answer read; 403 and 404 read (HTML fails, JSON is
    /// read); a redirect followed (to `login.php`: not JSON, fails); Newtonsoft's comments and
    /// single quotes read, a byte-order mark and trailing text not; 429 an hour, `Retry-After`
    /// as the generic ladder has it.
    #[test]
    fn torrentday_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, status, asks) in [
            ("e401", 200, 2),
            ("e403", 429, 1),
            ("e403-json", 200, 1),
            ("e500", 429, 3),
            ("redirect-login", 429, 2),
            ("redirect-page", 200, 2),
            ("comment", 200, 1),
            ("single-quotes", 200, 1),
            ("bom", 429, 1),
            ("trailing", 429, 1),
            ("object", 429, 1),
            ("object-empty", 200, 1),
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!(
                (s["status"].as_u64(), s["upstream"].as_array().map(Vec::len)),
                (Some(status), Some(asks)),
                "{g}"
            );
        }
        for g in [
            "t-text",
            "cat-missing",
            "size-null",
            "files-big",
            "seeders-empty",
            "ctime-ms",
            "factor-empty",
            "name-object",
        ] {
            assert_eq!(step(&doc, g, "search", Some(g))["status"], 429, "{g}");
        }
        let clock = golden(Phase::Clocked);
        for (g, backoff) in [
            ("c-logged-out", 60),
            ("c-429", 3600),
            ("c-429-after", 300),
            ("c-503", 60),
            ("c-html", 60),
            ("c-row-bad", 60),
        ] {
            assert_eq!(
                step(&clock, g, "search", Some("limited"))["indexer_status"]["backoff_s"].as_i64(),
                Some(backoff),
                "{g}"
            );
        }
    }
}
