//! The SpeedApp family: SpeedApp.io and RetroFlix, the model of their JSON API and
//! the case tables. The protocol as Prowlarr 2.7.0.5723's `Indexers/Definitions/SpeedApp/
//! SpeedAppBase.cs`, `SpeedApp.cs` and `RetroFlix.cs` speak it (read as data, custom-code rule):
//! a JSON login (`POST api/login`, `{"username": <email>, "password": ..}`) answering
//! `{"token": ..}`, kept in the hidden setting `apiKey`; searches `GET api/torrent?itemsPerPage=
//! ..&sort=torrent.createdAt&direction=desc[&page=..](&imdbId=..|&search=..)[&season=..]
//! [&episode=..][&categories[]=..]` with `Authorization: Bearer <token>`, a 401 logging in again;
//! a JSON list of torrents; files at `api/torrent/<id>/download` with the token. No account and
//! no public API documentation: the site's answer to a missing or wrong token (401 with a JSON
//! message), to a wrong login and the shapes of its values are assumed.
//!
//! RetroFlix is the base with its own categories, a spacing of 2.1 s and a seed time of 120 h:
//! a smaller table shows it is the base's.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "speedapp",
    implementation: "SpeedApp",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};
pub const RETROFLIX: Tracker = Tracker {
    name: "retroflix",
    implementation: "RetroFlix",
    groups: retroflix,
    clocked: none,
    request_headers: &[],
    preset: None,
    api_host: false,
};

pub(super) const LOGIN: &str = "api/login";
pub(super) const SEARCH: &str = "api/torrent";

/// Fake: the mock only checks the token it handed out.
pub(super) fn creds() -> Vec<(&'static str, Value)> {
    vec![("email", json!("dredgr@example.test")), ("password", json!("dredgrpass"))]
}

/// A torrent as the site's API sends it: the fields Prowlarr's `SpeedAppTorrent` reads, and
/// those it reads but does not use (`description`, `season`, `episode`, `tags`,
/// `uploaded_by`, whose passkey is fake).
pub(super) fn torrent(id: u64, name: &str, category: u32, created: &str) -> Value {
    json!({
        "id": id, "name": name, "url": format!("{{BASE}}browse/{id}/some-slug"),
        "short_description": format!("Short description {id}"), "description": "<p>A longer description</p>",
        "category": {"id": category, "name": "Some Category"}, "size": 4_294_967_296_u64, "created_at": created,
        "times_completed": 120, "seeders": 25, "leechers": 3, "download_volume_factor": 1.0, "upload_volume_factor": 1.0,
        "poster": format!("https://img.example.test/{id}.jpg"), "imdb_id": "tt0111161", "season": 0, "episode": 0,
        "tags": [{"translated_name": "Romanian", "id": 1, "name": "ro", "match_list": [], "created_at": "2020-01-01T00:00:00+00:00"}],
        "uploaded_by": {"id": 7, "username": "uploader", "passkey": "dredgr-fake-speedapp-passkey-0", "email": "uploader@example.test"},
    })
}

fn few() -> Vec<Value> {
    vec![
        torrent(4201, "Some Film 2019 1080p BluRay x264-GRP", 8, "2026-11-10T12:34:56+02:00"),
        torrent(4202, "Other Film 2020 720p WEB-DL", 29, "2026-11-09T08:00:00+00:00"),
        torrent(4203, "Show Film S01E02 720p HDTV", 43, "2026-11-08T23:59:59+00:00"),
    ]
}

/// The rows of the `rows` group: every category kind, the title's tags and trimming, the dates,
/// IMDb ids and factors Prowlarr's parser has a branch for.
fn rows() -> Vec<Value> {
    let mut r = vec![
        torrent(101, "The Host 2006 1080p BluRay x264-GRP", 8, "2026-11-10T12:34:56+02:00"),
        torrent(102, "Running.Man.E323.720p.WEB-DL", 43, "2026-11-11T08:00:00+00:00"),
        torrent(103, "Unknown Category Thing", 999, "2026-11-09T23:59:59Z"),
        torrent(104, "[REQUEST] Some Film 2020 720p", 29, "2026-11-08T10:00:00-05:00"),
        torrent(105, "Some Film [requested] 2021 [Request]ed", 61, "2026-11-07T00:00:00+00:00"),
        torrent(106, " ..Dotted Name 2019.. ", 10, "2026-11-05T14:30:00"),
        torrent(107, "Fraction Date 2018", 17, "2026-11-04T04:04:04.123Z"),
        torrent(108, "Café & <Spécial> \"Quoted\"  Twice", 35, "2026-11-03 03:03:03"),
        torrent(109, "No Tt Imdb 2017", 2, "2026-11-02T02:02:02+00:00"),
        torrent(110, "Empty Imdb 2016", 7, "2026-11-01T01:01:01+00:00"),
        torrent(111, "Null Imdb 2015", 5, "2026-10-31T00:00:00+00:00"),
        torrent(112, "Text Imdb 2014", 64, "2026-10-30T00:00:00+00:00"),
        torrent(113, "Half Free 2013", 3, "2026-10-29T00:00:00+00:00"),
        torrent(114, "Zero Size 2012", 6, "2026-10-28T00:00:00+00:00"),
        torrent(115, "Huge Pack S01-S10 1080p", 41, "2026-10-27T00:00:00+00:00"),
        torrent(116, "Adult Thing", 15, "2026-10-26T00:00:00+00:00"),
        torrent(117, "Long Imdb 2011", 8, "2026-10-25T00:00:00+00:00"),
        torrent(118, "Null Poster 2010", 8, "2026-10-24T00:00:00+00:00"),
    ];
    r[1]["download_volume_factor"] = json!(0);
    r[1]["upload_volume_factor"] = json!(2);
    r[1]["size"] = json!(64_424_509_440_u64);
    r[8]["imdb_id"] = json!("0111161");
    r[9]["imdb_id"] = json!("");
    r[10]["imdb_id"] = Value::Null;
    r[11]["imdb_id"] = json!("abc");
    r[12]["download_volume_factor"] = json!(0.5);
    r[12]["upload_volume_factor"] = json!(1.5);
    r[13]["size"] = json!(0);
    r[14]["size"] = json!(644_245_094_400_u64);
    r[16]["imdb_id"] = json!("tt12345678");
    r[17]["poster"] = Value::Null;
    r[17]["short_description"] = Value::Null;
    r
}

pub(super) fn answer(torrents: &[Value]) -> String {
    Value::Array(torrents.to_vec()).to_string()
}

/// The search route answering `status` with `body` (`content_type`), the session required.
pub(super) fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": SEARCH, "status": status, "content_type": content_type, "body": body, "needs_session": true})
}

fn login_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "POST", "path": LOGIN, "status": status, "content_type": content_type, "body": body})
}

/// The site whose login hands out `token`, answering searches with `search` (a route) and a
/// request without the token with 401; a torrent file at every row's link (the token required).
pub(super) fn site_with(token: &str, search: Value) -> Value {
    let mut routes = vec![login_route(200, "application/json", &json!({"token": token}).to_string()), search];
    for n in (4201..=4203).chain(101..=118) {
        routes.push(json!({"method": "GET", "path": format!("api/torrent/{n}/download"), "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT, "needs_session": true}));
    }
    json!({"kind": "json", "total": 0, "routes": routes,
        "session": {"cookie": "speedapp_unused=1", "header": ["authorization", format!("Bearer {token}")],
            "logged_out": {"status": 401, "content_type": "application/json", "body": json!({"code": 401, "message": "JWT Token not found"}).to_string()}}})
}

pub(super) fn site(token: &str, torrents: &[Value]) -> Value {
    site_with(token, search_route(200, "application/json", &answer(torrents)))
}

/// The site whose login answers `status` with `body`.
fn site_login(token: &str, status: u16, content_type: &str, body: &str) -> Value {
    let mut s = site(token, &few());
    s["routes"][0] = login_route(status, content_type, body);
    s
}

fn add(token: &str) -> Vec<Step> {
    vec![Step::Site { site: site(token, &few()) }, Step::Add { force: false }]
}

fn group(name: &'static str, steps: Vec<Step>) -> Group {
    Group { name, settings: creds(), steps }
}

fn groups() -> Vec<Group> {
    let mut g = vec![
        // Split so they run at once: Prowlarr waits 2 s between an indexer's requests.
        group("modes-tv", {
            let mut s = add("tok1");
            s.extend([
                search("rss", &[("t", "search")]),
                search("tv-q-season-ep", &[("t", "tvsearch"), ("q", "Show Film"), ("season", "1"), ("ep", "2")]),
                search("tv-q-ep-only", &[("t", "tvsearch"), ("q", "Show Film"), ("ep", "323")]),
                search("tv-q-season", &[("t", "tvsearch"), ("q", "Show Film"), ("season", "2")]),
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt0111161"), ("season", "1"), ("ep", "2")]),
                search("tv-imdb-q", &[("t", "tvsearch"), ("imdbid", "tt0111161"), ("q", "Show Film")]),
                search("tv-daily", &[("t", "tvsearch"), ("q", "Show Film"), ("season", "2024"), ("ep", "05/12")]),
                search("tv-tvdb", &[("t", "tvsearch"), ("tvdbid", "81189"), ("season", "1")]),
                search("tv-season-0", &[("t", "tvsearch"), ("q", "Show Film"), ("season", "0")]),
            ]);
            s
        }),
        group("modes-movie", {
            let mut s = add("tok2");
            s.extend([
                search("movie-q", &[("t", "movie"), ("q", "Some Film")]),
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt0111161")]),
                search("movie-imdb-bare", &[("t", "movie"), ("imdbid", "0111161")]),
                search("movie-imdb-short", &[("t", "movie"), ("imdbid", "12345")]),
                search("movie-imdb-q", &[("t", "movie"), ("imdbid", "tt0111161"), ("q", "Some Film")]),
                search("movie-tmdb", &[("t", "movie"), ("tmdbid", "278")]),
                search("music", &[("t", "music"), ("q", "Some Film")]),
                search("book", &[("t", "book"), ("q", "Some Film")]),
                search("search-imdb", &[("t", "search"), ("q", "Some Film"), ("imdbid", "tt0111161")]),
            ]);
            s
        }),
        group("modes-cats", {
            let mut s = add("tok3");
            s.extend([
                Step::Caps,
                search("cat-movies-hd", &[("t", "search"), ("q", "film"), ("cat", "2040")]),
                search("cat-tv", &[("t", "search"), ("q", "film"), ("cat", "5000")]),
                search("cat-mixed", &[("t", "search"), ("q", "film"), ("cat", "2040,5040,3000")]),
                search("cat-other", &[("t", "search"), ("q", "film"), ("cat", "8000")]),
                search("cat-unmapped", &[("t", "search"), ("q", "film"), ("cat", "3030")]),
                search("cat-custom", &[("t", "search"), ("q", "film"), ("cat", "100008")]),
                search("cat-tv-mode", &[("t", "tvsearch"), ("q", "film"), ("cat", "5040")]),
            ]);
            s
        }),
        group("paging", {
            let mut s = add("tok4");
            s.extend([
                search("limit-offset", &[("t", "search"), ("q", "film"), ("limit", "20"), ("offset", "40")]),
                search("limit-big", &[("t", "search"), ("q", "film"), ("limit", "500")]),
                search("offset-only", &[("t", "search"), ("q", "film"), ("offset", "100")]),
                search("offset-odd", &[("t", "search"), ("q", "film"), ("limit", "30"), ("offset", "45")]),
                search("limit-one", &[("t", "search"), ("q", "film"), ("limit", "1")]),
                search("limit-zero", &[("t", "search"), ("q", "film"), ("limit", "0")]),
                search("rss-offset", &[("t", "search"), ("offset", "100")]),
            ]);
            s
        }),
        group("terms", {
            let mut s = add("tok5");
            s.extend([
                search("q-special", &[("t", "search"), ("q", "Film & co +1 \"quoted\"")]),
                search("spaces", &[("t", "search"), ("q", "  lead  film   trail  ")]),
                search("q-unicode", &[("t", "search"), ("q", "Café Film")]),
                search("q-dots", &[("t", "search"), ("q", "Some.Film.2019")]),
                search("q-blank", &[("t", "search"), ("q", "   ")]),
            ]);
            s
        }),
        group(
            "rows",
            vec![
                Step::Site { site: site("tok6", &rows()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                Step::Grab { item: 5 },
            ],
        ),
        group("filter", {
            let mut t = vec![
                torrent(301, "Alpha Beta Gamma 2019", 8, "2026-11-10T10:00:00+00:00"),
                torrent(302, "Alpha Only 2019", 8, "2026-11-10T09:00:00+00:00"),
                torrent(303, "Nothing Here 2019", 8, "2026-11-10T08:00:00+00:00"),
                torrent(304, "Beta Only 2019", 8, "2026-11-10T07:00:00+00:00"),
                torrent(305, "Neither 2019", 8, "2026-11-10T06:00:00+00:00"),
                torrent(306, "ALPHA upper 2019", 43, "2026-11-10T05:00:00+00:00"),
            ];
            t[1]["short_description"] = json!("about beta things");
            t[2]["short_description"] = json!("alpha and beta");
            t[3]["short_description"] = Value::Null;
            let mut s = vec![Step::Site { site: site("tok7", &t) }, Step::Add { force: false }];
            s.extend([
                search("alpha", &[("t", "search"), ("q", "alpha")]),
                search("alpha-beta", &[("t", "search"), ("q", "alpha beta")]),
                search("beta", &[("t", "search"), ("q", "beta")]),
                search("three", &[("t", "search"), ("q", "alpha beta gamma")]),
                search("common", &[("t", "search"), ("q", "the of an")]),
                search("short", &[("t", "search"), ("q", "a b")]),
                search("tv-alpha", &[("t", "tvsearch"), ("q", "alpha"), ("season", "1")]),
                search("movie-alpha", &[("t", "movie"), ("q", "alpha")]),
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt0111161")]),
                search("rss", &[("t", "search")]),
            ]);
            s
        }),
        group("grab-bad", {
            let mut s = site("tok8", &few());
            s["routes"][2]["body"] = json!(BAD_TORRENT);
            vec![
                Step::Site { site: s },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                Step::Grab { item: 1 },
            ]
        }),
        group("grab-401", {
            let mut s = site("tok9", &few());
            s["routes"][2] = json!({"method": "GET", "path": "api/torrent/4201/download", "status": 401, "content_type": "application/json", "body": "{\"code\":401,\"message\":\"Expired JWT Token\"}"});
            vec![
                Step::Site { site: s },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                search("after", &[("t", "search")]),
            ]
        }),
        group("expired", {
            let mut s = add("tok10a");
            s.extend([
                search("before", &[("t", "search"), ("q", "film")]),
                Step::Site { site: site("tok10b", &few()) },
                search("after", &[("t", "search"), ("q", "film")]),
                Step::Test,
                search("again", &[("t", "search"), ("q", "other")]),
            ]);
            s
        }),
        group("e401-always", {
            let mut s = add("tok11");
            s.extend([
                Step::Site {
                    site: site_with(
                        "tok11",
                        search_route(401, "application/json", "{\"code\":401,\"message\":\"Invalid JWT Token\"}"),
                    ),
                },
                search("refused", &[("t", "search"), ("q", "film")]),
                Step::Site { site: site("tok11", &few()) },
                search("after", &[("t", "search"), ("q", "film")]),
            ]);
            s
        }),
        group("kept", {
            let mut s = add("tokk1");
            s.extend([
                Step::Stored,
                search("first", &[("t", "search"), ("q", "film")]),
                Step::Stored,
                Step::Site { site: site("tokk2", &few()) },
                Step::Test,
                Step::Stored,
                search("after", &[("t", "search"), ("q", "other")]),
                Step::Stored,
            ]);
            s
        }),
        group(
            "test-fails",
            vec![
                Step::Site {
                    site: site_with("tok12", search_route(500, "application/json", "{\"message\":\"Server Error\"}")),
                },
                Step::Add { force: false },
                Step::Site { site: site("tok12", &few()) },
                Step::Retry,
            ],
        ),
        group(
            "force-fails",
            vec![
                Step::Site {
                    site: site_with("tok13", search_route(500, "application/json", "{\"message\":\"Server Error\"}")),
                },
                Step::Add { force: true },
            ],
        ),
        group("add-empty", vec![Step::Site { site: site("tok14", &[]) }, Step::Add { force: false }]),
    ];
    for (name, settings, force) in [
        ("add-none", Vec::new(), false),
        ("add-blank", vec![("email", json!("  ")), ("password", json!(" "))], false),
        ("add-nopass", vec![("email", json!("dredgr@example.test")), ("password", json!(""))], false),
        ("add-none-force", Vec::new(), true),
        (
            "add-email-odd",
            vec![("email", json!(" Odd \"user\"@example.test ")), ("password", json!("p\\a\"ss é"))],
            false,
        ),
    ] {
        g.push(Group { name, settings, steps: vec![Step::Site { site: site("tokadd", &few()) }, Step::Add { force }] });
    }
    let html = "text/html; charset=utf-8";
    let js = "application/json";
    let logins: Vec<(&'static str, Value)> = vec![
        ("login-401", site_login("tokl", 401, js, "{\"code\":401,\"message\":\"Invalid credentials.\"}")),
        ("login-403", site_login("tokl", 403, js, "{\"message\":\"Forbidden\"}")),
        ("login-html", site_login("tokl", 200, html, "<html><body>Login</body></html>")),
        ("login-no-token", site_login("tokl", 200, js, "{\"message\":\"ok\"}")),
        ("login-null-token", site_login("tokl", 200, js, "{\"token\":null}")),
        ("login-empty-token", site_login("tokl", 200, js, "{\"token\":\"\"}")),
        ("login-number-token", site_login("tokl", 200, js, "{\"token\":12345}")),
        ("login-500", site_login("tokl", 500, js, "{\"message\":\"Server Error\"}")),
        ("login-list", site_login("tokl", 200, js, "[]")),
        ("login-redirect", {
            let mut s = site_login("tokl", 302, html, "");
            s["routes"][0]["headers"] = json!([["Location", "{BASE}api/login2"]]);
            s["routes"]
                .as_array_mut()
                .expect("routes")
                .push(json!({"path": "api/login2", "status": 200, "content_type": js, "body": "{\"token\":\"tokl\"}"}));
            s
        }),
    ];
    for (name, s) in logins {
        g.push(group(
            name,
            vec![
                Step::Site { site: s },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("search", &[("t", "search"), ("q", "film")]),
                Step::Site { site: site("tokl", &few()) },
                search("after", &[("t", "search"), ("q", "other")]),
            ],
        ));
    }
    let failing: Vec<(&'static str, Value)> = vec![
        ("e403", search_route(403, html, "<html>Forbidden</html>")),
        ("e403-json", search_route(403, js, &answer(&few()))),
        ("e404", search_route(404, js, "{\"message\":\"Not found\"}")),
        ("e500", search_route(500, html, "<html>Server Error</html>")),
        ("e400", search_route(400, js, "{\"message\":\"Bad request\"}")),
        ("html-200", search_route(200, html, "<html><body>Maintenance</body></html>")),
        ("json-object", search_route(200, js, "{\"data\":[]}")),
        ("json-empty", search_route(200, js, "[]")),
        ("json-bad", search_route(200, js, "[{\"id\": 1,")),
        ("json-null", search_route(200, js, "null")),
        ("bom", search_route(200, js, &format!("\u{feff}{}", answer(&few())))),
        ("comment", search_route(200, js, &format!("/* x */{}", answer(&few())))),
        ("ctype-charset", search_route(200, "application/json; charset=utf-8", &answer(&few()))),
        ("ctype-ld", search_route(200, "application/ld+json", &answer(&few()))),
        ("ctype-text", search_route(200, "text/json", &answer(&few()))),
        ("ctype-upper", search_route(200, "Application/JSON", &answer(&few()))),
        (
            "redirect-page",
            json!({"method": "GET", "path": SEARCH, "status": 302, "content_type": html, "headers": [["Location", "{BASE}api/torrent2"]], "body": "", "needs_session": true}),
        ),
        ("list-of-lists", search_route(200, js, "[[1]]")),
    ];
    for (name, route) in failing {
        let mut s = site_with("tokf", route);
        if name == "redirect-page" {
            s["routes"].as_array_mut().expect("routes").push(json!({"method": "GET", "path": "api/torrent2", "status": 200, "content_type": js, "body": answer(&few())}));
        }
        g.push(group(
            name,
            vec![
                Step::Site { site: site("tokf", &few()) },
                Step::Add { force: false },
                Step::Site { site: s },
                search("keyword", &[("t", "search"), ("q", "film")]),
                Step::Site { site: site("tokf", &few()) },
                search("after", &[("t", "search"), ("q", "film")]),
            ],
        ));
    }
    // A group each: Prowlarr backs an indexer off after a failure.
    type Change = fn(&mut Value);
    let variants: Vec<(&'static str, Change)> = vec![
        ("name-missing", |v| drop(v.as_object_mut().map(|o| o.remove("name")))),
        ("name-null", |v| v["name"] = Value::Null),
        ("name-empty", |v| v["name"] = json!("")),
        ("name-request-only", |v| v["name"] = json!("[REQUESTED]")),
        ("name-number", |v| v["name"] = json!(2019)),
        ("name-object", |v| v["name"] = json!({"x": 1})),
        ("name-date", |v| v["name"] = json!("2026-11-10T12:34:56")),
        ("name-tabs", |v| v["name"] = json!("\tTabbed Film 2019\t")),
        ("id-missing", |v| drop(v.as_object_mut().map(|o| o.remove("id")))),
        ("id-null", |v| v["id"] = Value::Null),
        ("id-text", |v| v["id"] = json!("4201")),
        ("id-float", |v| v["id"] = json!(4201.5)),
        ("id-big", |v| v["id"] = json!(9_000_000_000u64)),
        ("id-neg", |v| v["id"] = json!(-5)),
        ("url-missing", |v| drop(v.as_object_mut().map(|o| o.remove("url")))),
        ("url-null", |v| v["url"] = Value::Null),
        ("url-relative", |v| v["url"] = json!("/browse/4201")),
        ("url-number", |v| v["url"] = json!(4201)),
        ("cat-missing", |v| drop(v.as_object_mut().map(|o| o.remove("category")))),
        ("cat-null", |v| v["category"] = Value::Null),
        ("cat-id-null", |v| v["category"] = json!({"id": null, "name": "x"})),
        ("cat-id-text", |v| v["category"] = json!({"id": "8", "name": "x"})),
        ("cat-number", |v| v["category"] = json!(8)),
        ("cat-no-id", |v| v["category"] = json!({"name": "x"})),
        ("size-null", |v| v["size"] = Value::Null),
        ("size-missing", |v| drop(v.as_object_mut().map(|o| o.remove("size")))),
        ("size-text", |v| v["size"] = json!("1024")),
        ("size-float", |v| v["size"] = json!(1024.5)),
        ("size-neg", |v| v["size"] = json!(-1)),
        ("created-missing", |v| drop(v.as_object_mut().map(|o| o.remove("created_at")))),
        ("created-null", |v| v["created_at"] = Value::Null),
        ("created-date", |v| v["created_at"] = json!("2026-11-10")),
        ("created-bad", |v| v["created_at"] = json!("abc")),
        ("created-number", |v| v["created_at"] = json!(1_794_313_296)),
        ("created-us", |v| v["created_at"] = json!("11/10/2026 12:34:56")),
        ("created-offset-half", |v| v["created_at"] = json!("2026-11-10T12:34:56+05:30")),
        ("created-nanos", |v| v["created_at"] = json!("2026-11-10T12:34:56.1234567+00:00")),
        ("seeders-null", |v| v["seeders"] = Value::Null),
        ("seeders-missing", |v| drop(v.as_object_mut().map(|o| o.remove("seeders")))),
        ("seeders-text", |v| v["seeders"] = json!("25")),
        ("seeders-neg", |v| v["seeders"] = json!(-2)),
        ("seeders-float", |v| v["seeders"] = json!(2.5)),
        ("leechers-null", |v| v["leechers"] = Value::Null),
        ("peers-sum", |v| {
            v["seeders"] = json!(2_000_000_000);
            v["leechers"] = json!(2_000_000_000);
        }),
        ("grabs-null", |v| v["times_completed"] = Value::Null),
        ("grabs-big", |v| v["times_completed"] = json!(3_000_000_000u64)),
        ("dvf-null", |v| v["download_volume_factor"] = Value::Null),
        ("dvf-missing", |v| drop(v.as_object_mut().map(|o| o.remove("download_volume_factor")))),
        ("dvf-text", |v| v["download_volume_factor"] = json!("0.5")),
        ("dvf-big", |v| v["download_volume_factor"] = json!(3)),
        ("uvf-null", |v| v["upload_volume_factor"] = Value::Null),
        ("imdb-number", |v| v["imdb_id"] = json!(111_161)),
        ("imdb-url", |v| v["imdb_id"] = json!("https://www.imdb.com/title/tt0111161/")),
        ("imdb-spaces", |v| v["imdb_id"] = json!(" tt0111161 ")),
        ("poster-number", |v| v["poster"] = json!(5)),
        ("desc-number", |v| v["short_description"] = json!(5)),
        ("tags-null", |v| v["tags"] = Value::Null),
        ("tags-bad", |v| v["tags"] = json!("ro")),
        ("uploader-null", |v| v["uploaded_by"] = Value::Null),
        ("season-text", |v| v["season"] = json!("S01")),
        ("key-case", |v| {
            let n = v["name"].take();
            v.as_object_mut().map(|o| o.remove("name"));
            v["Name"] = n
        }),
        ("extra-field", |v| v["something_new"] = json!({"nested": [1, 2]})),
    ];
    for (case, change) in variants {
        let mut rows = few();
        change(&mut rows[0]);
        g.push(group(
            case,
            vec![
                Step::Site { site: site("tokv", &few()) },
                Step::Add { force: false },
                Step::Site { site: site("tokv", &rows) },
                search(case, &[("t", "search")]),
            ],
        ));
    }
    // Prowlarr's guid is the torrent's `url`.
    let mut twice = few();
    twice.push(twice[0].clone());
    let mut same_url = few();
    same_url[1]["url"] = same_url[0]["url"].clone();
    g.push(group(
        "dup-row",
        vec![Step::Site { site: site("tokd", &twice) }, Step::Add { force: false }, search("rss", &[("t", "search")])],
    ));
    g.push(group(
        "dup-url",
        vec![
            Step::Site { site: site("tokd", &same_url) },
            Step::Add { force: false },
            search("rss", &[("t", "search")]),
        ],
    ));
    g
}

fn clocked() -> Vec<Group> {
    let q = |case: &'static str| search(case, &[("t", "search"), ("q", "film")]);
    let failing = |token: &str, status: u16, body: &str, retry_after: Option<&str>| {
        let mut r = search_route(status, "application/json", body);
        if let Some(after) = retry_after {
            r["headers"] = json!([["Retry-After", after]]);
        }
        site_with(token, r)
    };
    let held = |name: &'static str, token: &'static str, failing: Value| {
        group(
            name,
            vec![
                Step::Site { site: site(token, &few()) },
                Step::Add { force: false },
                q("first"),
                Step::Site { site: failing },
                q("limited"),
                q("held"),
                Step::Caps,
                Step::Grab { item: 0 },
                Step::Site { site: site(token, &few()) },
                Step::Past,
                q("after"),
            ],
        )
    };
    let mut bad_row = few();
    bad_row[0]["category"] = Value::Null;
    let mut login_limited = site_login("tokc5b", 429, "application/json", "{\"message\":\"Too Many Attempts.\"}");
    login_limited["routes"][0]["headers"] = json!([["Retry-After", "600"]]);
    vec![
        held("c-429-after", "tokc1", failing("tokc1", 429, "{\"message\":\"Too Many Attempts.\"}", Some("120"))),
        held("c-429-bare", "tokc2", failing("tokc2", 429, "{\"message\":\"Too Many Attempts.\"}", None)),
        held("c-503", "tokc3", failing("tokc3", 503, "{\"message\":\"Unavailable\"}", None)),
        held("c-403", "tokc4", failing("tokc4", 403, "{\"message\":\"Forbidden\"}", None)),
        held("c-row-bad", "tokc6", site("tokc6", &bad_row)),
        group(
            "c-login-429",
            vec![
                Step::Site { site: site("tokc5", &few()) },
                Step::Add { force: false },
                q("first"),
                Step::Site { site: login_limited },
                q("limited"),
                q("held"),
                Step::Site { site: site("tokc5b", &few()) },
                Step::Past,
                q("after"),
            ],
        ),
        group(
            "c-login-401",
            vec![
                Step::Site { site: site("tokc7", &few()) },
                Step::Add { force: false },
                q("first"),
                Step::Site {
                    site: site_login(
                        "tokc7b",
                        401,
                        "application/json",
                        "{\"code\":401,\"message\":\"Invalid credentials.\"}",
                    ),
                },
                q("refused"),
                q("held"),
                Step::Site { site: site("tokc7b", &few()) },
                Step::Past,
                q("after"),
            ],
        ),
        group("c-grab-429", {
            let mut s = site("tokc8", &few());
            s["routes"][2] = json!({"method": "GET", "path": "api/torrent/4201/download", "status": 429, "content_type": "application/json", "headers": [["Retry-After", "300"]], "body": "{\"message\":\"Too Many Attempts.\"}"});
            vec![
                Step::Site { site: s },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                q("held"),
                Step::Site { site: site("tokc8", &few()) },
                Step::Past,
                q("after"),
            ]
        }),
    ]
}

/// RetroFlix: the base with its own categories (the modes and rows once more to show they are
/// the base's), its 2.1 s spacing and its seed time.
fn retroflix() -> Vec<Group> {
    let mut t = few();
    t[0]["category"] = json!({"id": 401, "name": "Movies"});
    t[1]["category"] = json!({"id": 409, "name": "Books"});
    t[2]["category"] = json!({"id": 402, "name": "TV Series"});
    let rsite = |token: &str| site(token, &t);
    vec![
        group(
            "modes",
            vec![
                Step::Site { site: rsite("tokr1") },
                Step::Add { force: false },
                Step::Caps,
                search("rss", &[("t", "search")]),
                search("tv-q-season-ep", &[("t", "tvsearch"), ("q", "Show Film"), ("season", "1"), ("ep", "2")]),
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt0111161")]),
                search("music", &[("t", "music"), ("q", "Some Film")]),
                search("book", &[("t", "book"), ("q", "Some Film")]),
                search("cat-movies", &[("t", "search"), ("q", "film"), ("cat", "2000")]),
                search("cat-tv-hd", &[("t", "search"), ("q", "film"), ("cat", "5040")]),
                search("cat-books", &[("t", "search"), ("q", "film"), ("cat", "7000,3000")]),
                search("limit-offset", &[("t", "search"), ("q", "film"), ("limit", "20"), ("offset", "40")]),
            ],
        ),
        group(
            "rows",
            vec![
                Step::Site { site: rsite("tokr2") },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
            ],
        ),
        group(
            "expired",
            vec![
                Step::Site { site: rsite("tokr3a") },
                Step::Add { force: false },
                Step::Stored,
                Step::Site { site: site("tokr3b", &t) },
                search("after", &[("t", "search"), ("q", "film")]),
                Step::Stored,
            ],
        ),
    ]
}

fn none() -> Vec<Group> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::{Phase, Tracker, digest};
    use crate::rig;

    fn golden(t: &Tracker, phase: Phase) -> Value {
        let path = rig::root().join(format!(
            "verify/golden/prowlarr-{}/native/{}.json",
            rig::pin("PROWLARR_VERSION"),
            phase.stem(t)
        ));
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).expect("golden")).expect("JSON");
        assert_eq!(doc["digest"], digest(t, phase).as_str(), "the model changed: `cargo xt compare native {}`", t.name);
        doc
    }

    fn group<'a>(doc: &'a Value, name: &str) -> &'a Value {
        doc["groups"]
            .as_array()
            .expect("groups")
            .iter()
            .find(|g| g["name"] == name)
            .unwrap_or_else(|| panic!("no group {name}"))
    }

    #[test]
    fn the_goldens_are_of_these_models() {
        golden(&super::TRACKER, Phase::Cases);
        golden(&super::TRACKER, Phase::Clocked);
        golden(&super::RETROFLIX, Phase::Cases);
    }

    /// Prowlarr keeps the token of the indexer's last login in the stored setting `apiKey`
    /// (`kept`: after the add, and after the site's new token met by a test), always the token
    /// the last search sent; what the import reads (`dredgr_native::stored_session`).
    #[test]
    fn the_token_is_kept_in_api_key() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        let kept: Vec<&str> = group(&doc, "kept")["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .filter(|s| s["step"] == "stored")
            .map(|s| s["kept"]["settings_api_key"].as_str().expect("a token"))
            .collect();
        assert_eq!(kept, ["tokk1", "tokk1", "tokk2", "tokk2"]);
        let (name, session) = dredgr_native::stored_session("SpeedApp", &serde_json::json!({"apiKey": "tokk2"}))
            .expect("SpeedApp keeps one");
        assert!(doc["stored_settings"].as_array().expect("names").contains(&serde_json::json!(name)), "{name}");
        assert_eq!(session, Some(vec![("token".to_string(), "tokk2".to_string())]));
        assert_eq!(
            dredgr_native::stored_session("RetroFlix", &serde_json::json!({"apiKey": null})),
            Some(("apiKey", None))
        );
    }

    /// The login and the searches as Prowlarr sends them (`modes-tv`'s add): a bare `Bearer`
    /// first, turned away, then the JSON login and the search with its token.
    #[test]
    fn prowlarr_searches_before_it_logs_in() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        let add = &group(&doc, "modes-tv")["steps"][1]["upstream"];
        let asked: Vec<(&str, &str, u64)> = add
            .as_array()
            .expect("upstream")
            .iter()
            .map(|u| {
                (u["method"].as_str().unwrap_or(""), u["uri"].as_str().unwrap_or(""), u["status"].as_u64().unwrap_or(0))
            })
            .collect();
        let search = "/api/torrent?itemsPerPage=100&sort=torrent.createdAt&direction=desc&search=";
        assert_eq!(asked, [("GET", search, 401), ("POST", "/api/login", 200), ("GET", search, 200)]);
        assert_eq!(add[1]["body"], r#"{"username":"dredgr@example.test","password":"dredgrpass"}"#);
    }
}
