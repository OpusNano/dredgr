//! AvistaZ: the model of its site and the first case table. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/Avistaz/*.cs` and `AvistaZ.cs` speak it: a form login (`POST
//! api/v1/jackett/auth`: `username`, `password`, `pid`) answering `{"token": ...}`, then `GET
//! api/v1/jackett/torrents?...` with `Authorization: Bearer <token>` answering `{"data": [rows]}`;
//! 401 or 412 means log in again, 404 no releases, 429 the site's own limit. No public API
//! documentation could be read without an account. The rest of the family (CinemaZ, PrivateHD,
//! ExoticaZ, AnimeZ) is recorded apart (`family.rs`).

use serde_json::{Value, json};

use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "avistaz",
    implementation: "AvistaZ",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

/// Not a torrent: a length that runs past the end (Prowlarr refuses it, `grab-bad`).
pub(super) const BAD_TORRENT: &str = "d8:announce24:http://tracker.test/annce4:infod4:name1:xee";

pub(super) const AUTH: &str = "api/v1/jackett/auth";
pub(super) const TORRENTS: &str = "api/v1/jackett/torrents";

/// A small, well-formed torrent file the site serves for a grab (one piece: Prowlarr checks the
/// piece hashes cover the length).
pub(super) const TORRENT: &str = "d8:announce25:http://tracker.test/annce4:infod6:lengthi262144e4:name12:avistaz1.mkv12:piece lengthi262144e6:pieces20:aaaaaaaaaaaaaaaaaaaaee";

pub(super) fn login(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("username", json!("dredgruser")), ("password", json!("dredgrpass")), ("pid", json!("dredgrpid"))];
    s.extend(extra.iter().cloned());
    s
}

/// A row as the site's API sends it (the fields Prowlarr's `AvistazRelease` reads, and two it
/// does not: `category`, `release_title`, `format`).
pub(super) fn row(n: u32, kind: &str, quality: Option<&str>, title: &str, created: &str) -> Value {
    json!({
        "id": n, "url": format!("{{BASE}}torrents/{n}"),
        "download": format!("{{BASE}}rss/download/{n}/fakerow{n}.torrent"),
        "category": {"1": "Movie"}, "movie_tv": {"tmdb": "278", "tvdb": null, "imdb": "tt0111161"},
        "created_at_iso": created, "file_name": title, "release_title": format!("{title} (release title)"),
        "info_hash": format!("{n:040x}"), "leech": 3, "completed": 120, "seed": 25,
        "file_size": 4_294_967_296_u64, "file_count": 3, "download_multiply": 1.0, "upload_multiply": 1.0,
        "video_quality": quality, "type": kind, "format": "MKV",
        "audio": [{"id": 1, "language": "English"}, {"id": 9, "language": "Korean"}],
        "subtitle": [{"id": 1, "language": "English"}],
    })
}

/// The rows of the `rows` group: every type, quality and missing or odd field Prowlarr's parser
/// has a branch for.
pub(super) fn rows() -> Vec<Value> {
    let mut r = vec![
        row(101, "Movie", Some("1080p"), "The Host 2006 1080p BluRay x264-GRP", "2026-11-10T12:34:56+00:00"),
        row(102, "TV-Show", Some("720p"), "Running Man E323 720p WEB-DL", "2026-11-11T08:00:00+09:00"),
        row(103, "Movie", Some("2160p"), "Parasite 2019 2160p UHD", "2026-11-09T23:59:59Z"),
        row(104, "TV-Show", Some("480p"), "Old Show S01E01 480p", "2026-11-08T10:00:00-05:00"),
        row(105, "Music", None, "Some Album 2020 FLAC", "2026-11-07T00:00:00+00:00"),
        row(106, "movie", Some("1080i"), "Lower Case Type 1080i", "2026-11-06T06:06:06+00:00"),
        row(107, "TV-SHOW", Some("2160p"), "Upper Case Show S02 2160p", "2026-11-05 14:30:00"),
        row(108, "Movie", Some("720p"), "Café & <Spécial> \"Quoted\" 720p", "2026-11-04T04:04:04.123+01:00"),
        row(109, "TV-Show", Some("1080p"), "Huge Pack S01-S10 1080p", "2026-11-03T03:03:03+00:00"),
        row(110, "Movie", Some("SD"), "Nothing Known", "2026-11-02T02:02:02+00:00"),
        row(111, "Movie", Some("1080p"), "Zero Size", "2026-11-01T01:01:01+00:00"),
        row(112, "TV-Show", None, "No Quality At All", "2026-10-31T00:00:00+00:00"),
    ];
    r[1]["movie_tv"] = json!({"imdb": "1234567", "tvdb": "81189", "tmdb": ""});
    r[1]["download_multiply"] = json!(0);
    r[1]["upload_multiply"] = json!(2);
    r[1]["file_size"] = json!(64_424_509_440_u64);
    r[2]["movie_tv"] = Value::Null;
    r[2]["audio"] = Value::Null;
    r[2]["subtitle"] = Value::Null;
    for k in ["file_size", "file_count", "seed", "leech", "completed"] {
        r[2][k] = Value::Null;
    }
    r[3]["download_multiply"] = json!(0.5);
    r[3]["movie_tv"] = json!({"imdb": "tt12345678", "tvdb": "abc", "tmdb": "12x"});
    r[5]["audio"] = json!([]);
    r[5]["subtitle"] = json!([]);
    // 600 GiB: the seed time's formula for large sizes.
    r[8]["file_size"] = json!(644_245_094_400_u64);
    r[9]["download_multiply"] = Value::Null;
    r[9]["upload_multiply"] = Value::Null;
    r[9]["info_hash"] = Value::Null;
    r[9]["movie_tv"] = json!({"imdb": null, "tvdb": null, "tmdb": null});
    r[10]["file_size"] = json!(0);
    r
}

pub(super) fn json_route(method: Option<&str>, path: &str, status: u16, body: &Value, needs_session: bool) -> Value {
    json!({"method": method, "path": path, "status": status, "content_type": "application/json", "body": body.to_string(), "needs_session": needs_session})
}

/// The site with `token` its session, `data` its rows for every search, and a torrent file at
/// each row's download link.
pub(super) fn site(token: &str, data: &[Value]) -> Value {
    site_with(token, json_route(None, TORRENTS, 200, &json!({"data": data}), true), 401)
}

/// The site answering searches with `search` (a route), and a request without the session with
/// `logged_out` (401 as the site does, or 412).
pub(super) fn site_with(token: &str, search: Value, logged_out: u16) -> Value {
    let mut routes =
        vec![json_route(Some("POST"), AUTH, 200, &json!({"token": token, "expires_in": 3600}), false), search];
    for n in 101..=112 {
        routes.push(json!({"path": format!("rss/download/{n}/fakerow{n}.torrent"), "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
    }
    json!({"kind": "json", "total": 0, "routes": routes,
        "session": {"cookie": "avistaz_unused=1", "header": ["authorization", format!("Bearer {token}")],
            "logged_out": {"status": logged_out, "content_type": "application/json", "body": json!({"message": "Unauthenticated."}).to_string()}}})
}

/// Where [`site_with`] puts row 101's file among its routes: after the login and the search.
const ROW_101_FILE: usize = 2;

/// The site whose login answers `status` with `body` (`content_type`).
pub(super) fn site_login_fails(status: u16, content_type: &str, body: &str) -> Value {
    let mut s = site("tokgood", &rows()[..2]);
    s["routes"][0] =
        json!({"method": "POST", "path": AUTH, "status": status, "content_type": content_type, "body": body});
    s
}

pub(super) fn search(case: &'static str, params: &[(&'static str, &'static str)]) -> Step {
    Step::Search { case, params: params.to_vec() }
}

fn groups() -> Vec<Group> {
    let few = || rows()[..3].to_vec();
    let mut g = vec![
        // Split in three groups so they run at once: Prowlarr waits 6.1 s between requests.
        Group {
            name: "modes-tv",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: site("tok1", &few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("tv-q-season-ep", &[("t", "tvsearch"), ("q", "Running Man"), ("season", "1"), ("ep", "2")]),
                search("tv-q-ep-only", &[("t", "tvsearch"), ("q", "Running Man"), ("ep", "323")]),
                search("tv-q-season", &[("t", "tvsearch"), ("q", "Old Show"), ("season", "2")]),
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt1234567"), ("season", "1"), ("ep", "2")]),
                search("tv-tvdb", &[("t", "tvsearch"), ("tvdbid", "81189"), ("season", "1")]),
                search("tv-tvdb-q", &[("t", "tvsearch"), ("tvdbid", "81189"), ("q", "ignored")]),
                search("tv-genre", &[("t", "tvsearch"), ("q", "Drama Show"), ("genre", "Drama")]),
            ],
        },
        Group {
            name: "modes-movie",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: site("tok2", &few()) },
                Step::Add { force: false },
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt0111161")]),
                search("movie-imdb-bare", &[("t", "movie"), ("imdbid", "0111161")]),
                search("movie-tmdb", &[("t", "movie"), ("tmdbid", "278")]),
                search("movie-imdb-tmdb", &[("t", "movie"), ("imdbid", "tt0111161"), ("tmdbid", "278")]),
                search("movie-q", &[("t", "movie"), ("q", "The Host")]),
                search("movie-genre", &[("t", "movie"), ("q", "The Host"), ("genre", "Horror")]),
                search("music", &[("t", "music"), ("q", "Some Album")]),
                search("book", &[("t", "book"), ("q", "Some Book")]),
            ],
        },
        Group {
            name: "modes-cats",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: site("tok3", &few()) },
                Step::Add { force: false },
                Step::Caps,
                search("cat-movies-hd", &[("t", "search"), ("q", "x"), ("cat", "2040")]),
                search("cat-uhd-tvhd", &[("t", "search"), ("q", "x"), ("cat", "2045,5040")]),
                search("cat-movies", &[("t", "search"), ("q", "x"), ("cat", "2000")]),
                search("cat-movies-sd-tv", &[("t", "search"), ("q", "x"), ("cat", "2030,5000")]),
                search("cat-tv-sd", &[("t", "tvsearch"), ("q", "x"), ("cat", "5030")]),
                search("cat-other", &[("t", "search"), ("q", "x"), ("cat", "8000")]),
                search("limit-offset", &[("t", "search"), ("q", "x"), ("limit", "20"), ("offset", "40")]),
                search("limit-big", &[("t", "search"), ("q", "x"), ("limit", "100")]),
                search("q-special", &[("t", "search"), ("q", "Café & co +1 \"quoted\"")]),
            ],
        },
        Group {
            name: "rows",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: site("tok4", &rows()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                Step::Grab { item: 5 },
            ],
        },
        Group {
            name: "grab-bad",
            settings: login(&[]),
            steps: vec![
                Step::Site {
                    site: {
                        let mut s = site("tok11", &few());
                        // Prowlarr's feed is newest first: row 101 is its second item.
                        s["routes"][ROW_101_FILE]["body"] = json!(BAD_TORRENT);
                        s
                    },
                },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                Step::Grab { item: 1 },
            ],
        },
        // Row 103, with all of them null, is not in Prowlarr's feed. Each search asks for the
        // field's name, so no answer is shared.
        Group {
            name: "nulls",
            settings: login(&[]),
            steps: {
                let mut s = vec![Step::Site { site: site("tok12", &few()) }, Step::Add { force: false }];
                for field in [
                    "movie_tv",
                    "audio",
                    "subtitle",
                    "file_size",
                    "file_count",
                    "seed",
                    "leech",
                    "completed",
                    "info_hash",
                    "download_multiply",
                ] {
                    let mut r = rows()[0].clone();
                    r[field] = Value::Null;
                    s.push(Step::Site { site: site("tok12", &[r, rows()[1].clone()]) });
                    s.push(search(field, &[("t", "search"), ("q", field)]));
                }
                s
            },
        },
        Group {
            name: "row-type",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: site("tok5", &few()) },
                Step::Add { force: false },
                Step::Site {
                    site: site(
                        "tok5",
                        &[rows()[0].clone(), {
                            let mut r = rows()[1].clone();
                            r["type"] = json!("Anime");
                            r
                        }],
                    ),
                },
                search("keyword", &[("t", "search"), ("q", "x")]),
            ],
        },
        Group {
            name: "freeleech",
            settings: login(&[("freeleechOnly", json!(true))]),
            steps: vec![
                Step::Site { site: site("tok6", &few()) },
                Step::Add { force: false },
                search("keyword", &[("t", "search"), ("q", "x"), ("cat", "5040")]),
            ],
        },
        Group {
            name: "pid-spaces",
            settings: vec![
                ("username", json!(" spaced user ")),
                ("password", json!(" spaced pass ")),
                ("pid", json!("  pid123  ")),
            ],
            steps: vec![
                Step::Site { site: site("tok7", &few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "expired",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: site("tok8a", &few()) },
                Step::Add { force: false },
                search("before", &[("t", "search"), ("q", "x")]),
                Step::Site { site: site("tok8b", &few()) },
                search("after", &[("t", "search"), ("q", "x")]),
                Step::Test,
                search("again", &[("t", "search"), ("q", "y")]),
            ],
        },
        Group {
            name: "expired412",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: site("tok9a", &few()) },
                Step::Add { force: false },
                Step::Site {
                    site: site_with("tok9b", json_route(None, TORRENTS, 200, &json!({"data": few()}), true), 412),
                },
                search("after", &[("t", "search"), ("q", "x")]),
            ],
        },
        Group {
            name: "kept",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: site("tokk1", &few()) },
                Step::Add { force: false },
                Step::Stored,
                search("first", &[("t", "search"), ("q", "x")]),
                Step::Stored,
                Step::Site { site: site("tokk2", &few()) },
                Step::Test,
                Step::Stored,
                search("after", &[("t", "search"), ("q", "y")]),
                Step::Stored,
            ],
        },
        Group {
            name: "test-fails",
            settings: login(&[]),
            steps: vec![
                Step::Site {
                    site: site_with(
                        "tok10",
                        json_route(None, TORRENTS, 500, &json!({"message": "Server Error"}), true),
                        401,
                    ),
                },
                Step::Add { force: false },
                Step::Site { site: site("tok10", &few()) },
                Step::Retry,
            ],
        },
        Group {
            name: "force-fails",
            settings: login(&[]),
            steps: vec![
                Step::Site {
                    site: site_with(
                        "tokff",
                        json_route(None, TORRENTS, 500, &json!({"message": "Server Error"}), true),
                        401,
                    ),
                },
                Step::Add { force: true },
            ],
        },
        Group {
            name: "add-empty",
            settings: login(&[("freeleechOnly", json!(true))]),
            steps: vec![Step::Site { site: site("tokae", &[]) }, Step::Add { force: false }],
        },
    ];
    for (name, settings, force) in [
        ("add-none", Vec::new(), false),
        ("add-blank", vec![("username", json!("  ")), ("password", json!(" ")), ("pid", json!("   "))], false),
        (
            "add-nopid",
            vec![("username", json!("dredgruser")), ("password", json!("dredgrpass")), ("pid", json!(""))],
            false,
        ),
        ("add-none-force", Vec::new(), true),
    ] {
        g.push(Group {
            name,
            settings,
            steps: vec![Step::Site { site: site(&format!("tok{name}"), &few()) }, Step::Add { force }],
        });
    }
    g.push(Group {
        name: "terms-a",
        settings: login(&[]),
        steps: vec![
            Step::Site { site: site("tokta", &few()) },
            Step::Add { force: false },
            search("punct", &[("t", "search"), ("q", "a!b#c$d%e'f(g)h*i,j-k.l/m:n;o<p=q>r?s@t[u\\v]w^x_y`z{1|2}3~4")]),
            search("unicode", &[("t", "search"), ("q", "Ünïcödé 日本語 ٣５ ß")]),
            search("spaces", &[("t", "search"), ("q", "  lead  and   trail  ")]),
            search("limit-20", &[("t", "search"), ("q", "x"), ("limit", "20")]),
            search("limit-0", &[("t", "search"), ("q", "x"), ("limit", "0")]),
            search("tv-daily", &[("t", "tvsearch"), ("q", "Show"), ("season", "2024"), ("ep", "01/15")]),
            search("tv-season0", &[("t", "tvsearch"), ("q", "Show"), ("season", "0"), ("ep", "5")]),
            search("tv-season0-only", &[("t", "tvsearch"), ("q", "Show"), ("season", "0")]),
        ],
    });
    g.push(Group {
        name: "terms-b",
        settings: login(&[]),
        steps: vec![
            Step::Site { site: site("toktb", &few()) },
            Step::Add { force: false },
            search("music-extras", &[("t", "music"), ("q", "Some"), ("artist", "Artist"), ("album", "Album")]),
            search("movie-year", &[("t", "movie"), ("q", "The Host"), ("year", "2006")]),
            search("movie-imdb-bad", &[("t", "movie"), ("imdbid", "abc")]),
            search("movie-tmdb-bad", &[("t", "movie"), ("tmdbid", "12x")]),
            search("tv-tvdb-bad", &[("t", "tvsearch"), ("tvdbid", "x1"), ("season", "1")]),
            search("tv-ep-text", &[("t", "tvsearch"), ("q", "Show"), ("season", "1"), ("ep", "2a")]),
            search("tv-season-text", &[("t", "tvsearch"), ("q", "Show"), ("season", "one")]),
        ],
    });
    g.push(Group {
        name: "terms-c",
        settings: login(&[]),
        steps: vec![
            Step::Site { site: site("toktc", &few()) },
            Step::Add { force: false },
            search("unicode-punct", &[("t", "search"), ("q", "a’b–c…d«e»f¿g¡h·i©j€k§l°m×n†o")]),
            search("controls", &[("t", "search"), ("q", "a\tb\u{7f}c\u{a0}d")]),
        ],
    });
    // Each in a group of its own: a failure backs the indexer off.
    let variants: [(&'static str, &'static str, Value); 9] = [
        ("date-null", "created_at_iso", Value::Null),
        ("date-garbage", "created_at_iso", json!("yesterday-ish")),
        ("date-only", "created_at_iso", json!("2026-11-10")),
        ("date-nozone-t", "created_at_iso", json!("2026-11-10T12:34:56")),
        ("date-offset", "created_at_iso", json!("2026-11-10T12:34:56+05:30")),
        ("date-us", "created_at_iso", json!("11/10/2026 12:34:56")),
        ("type-null", "type", Value::Null),
        ("quality-upper", "video_quality", json!("1080P")),
        ("title-null", "file_name", Value::Null),
    ];
    for (n, (case, field, value)) in variants.into_iter().enumerate() {
        let token = format!("tokd{n}");
        let mut r = rows()[0].clone();
        r[field] = value;
        g.push(Group {
            name: case,
            settings: login(&[]),
            steps: vec![
                Step::Site { site: site(&token, &few()) },
                Step::Add { force: false },
                Step::Site { site: site(&token, &[r, rows()[1].clone()]) },
                search(case, &[("t", "search"), ("q", case)]),
            ],
        });
    }
    for (name, status, ctype, body) in [
        ("auth401", 401, "application/json", r#"{"message":"Invalid username or password."}"#),
        ("auth422", 422, "application/json", r#"{"message":"The pid field is required."}"#),
        ("auth401-bare", 401, "text/html", "<html><body>Unauthorized</body></html>"),
        ("auth500", 500, "text/html", "<html><body>Server Error</body></html>"),
        ("auth-notjson", 200, "text/html", "<html><body>Login</body></html>"),
        ("auth-notoken", 200, "application/json", r#"{"message":"ok"}"#),
    ] {
        g.push(Group {
            name,
            settings: login(&[]),
            steps: vec![
                Step::Site { site: site_login_fails(status, ctype, body) },
                Step::Add { force: false },
                Step::Site { site: site(&format!("tok{name}"), &few()) },
                Step::Retry,
                search("keyword", &[("t", "search"), ("q", "x")]),
            ],
        });
    }
    let failing: [(&'static str, Value); 9] = [
        ("e404", json_route(None, TORRENTS, 404, &json!({"message": "Not found"}), true)),
        ("e429", json_route(None, TORRENTS, 429, &json!({"message": "Too Many Attempts."}), true)),
        ("e500", json_route(None, TORRENTS, 500, &json!({"message": "Server Error"}), true)),
        (
            "e503-html",
            json!({"path": TORRENTS, "status": 503, "content_type": "text/html", "body": "<html>down</html>", "needs_session": true}),
        ),
        (
            "html",
            json!({"path": TORRENTS, "status": 200, "content_type": "text/html; charset=utf-8", "body": "<html>maintenance</html>", "needs_session": true}),
        ),
        (
            "notjson",
            json!({"path": TORRENTS, "status": 200, "content_type": "application/json", "body": "{\"data\": [", "needs_session": true}),
        ),
        ("nodata", json_route(None, TORRENTS, 200, &json!({"message": "nothing"}), true)),
        ("empty", json_route(None, TORRENTS, 200, &json!({"data": []}), true)),
        (
            "json-upper",
            json!({"path": TORRENTS, "status": 200, "content_type": "Application/JSON", "body": json!({"data": few()}).to_string(), "needs_session": true}),
        ),
    ];
    for (n, (name, route)) in failing.into_iter().enumerate() {
        let token = format!("tokf{n}");
        g.push(Group {
            name,
            settings: login(&[]),
            steps: vec![
                Step::Site { site: site(&token, &few()) },
                Step::Add { force: false },
                Step::Site { site: site_with(&token, route, 401) },
                search("keyword", &[("t", "search"), ("q", "x")]),
            ],
        });
    }
    g
}

/// The site answering searches with its own limit: 429 with `Retry-After` when given.
fn site_limited(token: &str, retry_after: Option<&str>) -> Value {
    let mut route = json_route(None, TORRENTS, 429, &json!({"message": "Too Many Attempts."}), true);
    if let Some(after) = retry_after {
        route["headers"] = json!([["Retry-After", after]]);
    }
    site_with(token, route, 401)
}

/// The site whose session is now `token`, its login answering `status` with `body` (and
/// `Retry-After` when given): the indexer's token no longer holds, and logging in fails.
fn site_login_answers(token: &str, status: u16, body: &Value, retry_after: Option<&str>) -> Value {
    let mut s = site(token, &rows()[..3]);
    s["routes"][0] = json_route(Some("POST"), AUTH, status, body, false);
    if let Some(after) = retry_after {
        s["routes"][0]["headers"] = json!([["Retry-After", after]]);
    }
    s
}

/// The second phase, on the stepped clock: what follows a failure over time. Each
/// group adds on a working site, makes it fail, reads the back-off Prowlarr sets (every step
/// keeps its status), asks during it, then moves the clock past it and asks again.
fn clocked() -> Vec<Group> {
    let few = || rows()[..3].to_vec();
    let q = |case: &'static str| search(case, &[("t", "search"), ("q", case)]);
    vec![
        Group {
            name: "c-429-after",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: site("tokc1", &few()) },
                Step::Add { force: false },
                q("first"),
                Step::Site { site: site_limited("tokc1", Some("120")) },
                q("limited"),
                q("held"),
                Step::Caps,
                Step::Grab { item: 0 },
                Step::Site { site: site("tokc1", &few()) },
                Step::Past,
                q("after"),
            ],
        },
        Group {
            name: "c-429-bare",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: site("tokc2", &few()) },
                Step::Add { force: false },
                Step::Site { site: site_limited("tokc2", None) },
                q("limited"),
                Step::Site { site: site("tokc2", &few()) },
                Step::Past,
                q("after"),
            ],
        },
        Group {
            name: "c-429-long",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: site("tokc3", &few()) },
                Step::Add { force: false },
                Step::Site { site: site_limited("tokc3", Some("7200")) },
                q("limited"),
                Step::Site { site: site("tokc3", &few()) },
                Step::Past,
                q("after"),
            ],
        },
        Group {
            name: "c-500",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: site("tokc4", &few()) },
                Step::Add { force: false },
                Step::Site {
                    site: site_with(
                        "tokc4",
                        json_route(None, TORRENTS, 500, &json!({"message": "Server Error"}), true),
                        401,
                    ),
                },
                q("fail1"),
                Step::Past,
                q("fail2"),
                Step::Past,
                q("fail3"),
                Step::Site { site: site("tokc4", &few()) },
                Step::Past,
                q("works"),
                Step::Site {
                    site: site_with(
                        "tokc4",
                        json_route(None, TORRENTS, 500, &json!({"message": "Server Error"}), true),
                        401,
                    ),
                },
                q("fail4"),
            ],
        },
        Group {
            name: "c-login-429",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: site("tokc5", &few()) },
                Step::Add { force: false },
                q("first"),
                Step::Site {
                    site: site_login_answers("tokc5b", 429, &json!({"message": "Too Many Attempts."}), Some("600")),
                },
                q("limited"),
                Step::Site { site: site("tokc5b", &few()) },
                Step::Past,
                q("after"),
            ],
        },
        Group {
            name: "c-login-401",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: site("tokc6", &few()) },
                Step::Add { force: false },
                q("first"),
                Step::Site {
                    site: site_login_answers("tokc6b", 401, &json!({"message": "Invalid username or password."}), None),
                },
                q("refused"),
                Step::Past,
                q("again"),
                Step::Site { site: site("tokc6b", &few()) },
                Step::Past,
                q("after"),
            ],
        },
        Group {
            name: "c-logged-out",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: site("tokc7", &few()) },
                Step::Add { force: false },
                Step::Site {
                    site: {
                        let mut s = site("tokc7never", &few());
                        s["routes"][0] =
                            json_route(Some("POST"), AUTH, 200, &json!({"token": "tokc7x", "expires_in": 3600}), false);
                        s
                    },
                },
                q("turned-away"),
                Step::Past,
                q("again"),
            ],
        },
        Group {
            name: "c-grab-429",
            settings: login(&[]),
            steps: vec![
                Step::Site { site: site("tokc8", &few()) },
                Step::Add { force: false },
                q("first"),
                Step::Site {
                    site: {
                        let mut s = site("tokc8", &few());
                        // Prowlarr's feed is newest first: row 101 is its second item.
                        s["routes"][ROW_101_FILE] = json!({"path": "rss/download/101/fakerow101.torrent", "status": 429, "content_type": "application/json", "headers": [["Retry-After", "300"]], "body": json!({"message": "Too Many Attempts."}).to_string()});
                        s
                    },
                },
                Step::Grab { item: 1 },
                q("held"),
                Step::Grab { item: 1 },
                Step::Site { site: site("tokc8", &few()) },
                Step::Past,
                Step::Grab { item: 1 },
            ],
        },
    ]
}

/// What the recording shows of Prowlarr's AvistaZ (golden `native/avistaz.json`): the rule
/// dredgr's AvistaZ follows unless a difference is declared.
#[cfg(test)]
mod tests {
    use serde_json::Value;

    use crate::rig;

    fn golden() -> Value {
        let path =
            rig::root().join(format!("verify/golden/prowlarr-{}/native/avistaz.json", rig::pin("PROWLARR_VERSION")));
        serde_json::from_str(&std::fs::read_to_string(path).expect("avistaz.json")).expect("JSON")
    }

    fn group<'a>(doc: &'a Value, name: &str) -> &'a Value {
        doc["groups"]
            .as_array()
            .expect("groups")
            .iter()
            .find(|g| g["name"] == name)
            .unwrap_or_else(|| panic!("no group {name}"))
    }

    fn steps<'a>(g: &'a Value, kind: &'a str) -> impl Iterator<Item = &'a Value> + 'a {
        g["steps"].as_array().expect("steps").iter().filter(move |s| s["step"] == kind)
    }

    fn header<'a>(u: &'a Value, name: &str) -> Option<&'a str> {
        u["headers"].as_array().expect("headers").iter().find(|kv| kv[0] == name).and_then(|kv| kv[1].as_str())
    }

    /// What Prowlarr keeps of the session (`kept`): the token of the indexer's last login in its
    /// stored settings (`token`), from the add on and after the site's new token met by a test;
    /// always the token the last search sent; its `IndexerStatus` row, once there, holds no
    /// cookies. What the import reads (`dredgr_native::stored_session`).
    #[test]
    fn the_token_is_kept_in_the_stored_settings() {
        let doc = golden();
        let g = group(&doc, "kept");
        let mut last_sent: Option<String> = None;
        let mut kept = Vec::new();
        for s in g["steps"].as_array().expect("steps") {
            for u in s["upstream"].as_array().into_iter().flatten().filter(|u| {
                u["uri"].as_str().is_some_and(|x| x.starts_with("/api/v1/jackett/torrents?")) && u["status"] == 200
            }) {
                last_sent = header(u, "authorization").and_then(|a| a.strip_prefix("Bearer ")).map(str::to_string);
            }
            if s["step"] == "stored" {
                let k = &s["kept"];
                assert_eq!(k["settings_token"].as_str(), last_sent.as_deref(), "{k}");
                assert!(k["status_cookies"].is_null() || k["status_cookies"] == serde_json::json!({}), "{k}");
                kept.push(k["settings_token"].as_str().expect("token").to_string());
            }
        }
        assert_eq!(kept, ["tokk1", "tokk1", "tokk2", "tokk2"]);
        // The import reads it by the name Prowlarr stores it under, as the session dredgr's
        // tracker sends.
        let (name, session) = dredgr_native::stored_session("AvistaZ", &serde_json::json!({"token": "tokk2"}))
            .expect("AvistaZ keeps one");
        assert!(doc["stored_settings"].as_array().expect("names").contains(&serde_json::json!(name)), "{name}");
        assert_eq!(session, Some(vec![("token".to_string(), "tokk2".to_string())]));
    }

    /// The golden was recorded from today's model and table.
    #[test]
    fn the_golden_is_of_this_model() {
        assert_eq!(
            golden()["digest"],
            super::super::digest(&super::TRACKER, super::super::Phase::Cases).as_str(),
            "the model changed: `cargo xt compare native avistaz`"
        );
    }

    /// A login is a form POST of `username`, `password` and the PID (only the PID trimmed),
    /// asking for JSON; every search carries `Authorization: Bearer <token>` of the indexer's
    /// last login (bare `Bearer` before any; a test's own first login is not the indexer's, its
    /// search's is), asks for JSON and has no body. Downloads carry neither.
    #[test]
    fn logins_are_forms_and_searches_carry_the_last_token() {
        let doc = golden();
        let mut searches = 0;
        for g in doc["groups"].as_array().expect("groups") {
            let mut token: Option<String> = None;
            for s in g["steps"].as_array().expect("steps") {
                // A test action logs in with settings of its own: that token is not the
                // indexer's; the one its search's login got is (stored, `kept`).
                let before_test = token.clone();
                let mut search_login: Option<String> = None;
                // An add's or test's first search goes out before any token is kept.
                let mut bare_first = matches!(s["step"].as_str(), Some("add" | "retry" | "test"));
                for u in s["upstream"].as_array().into_iter().flatten() {
                    let uri = u["uri"].as_str().expect("uri");
                    if uri == "/api/v1/jackett/auth" {
                        assert_eq!(
                            (u["method"].as_str(), header(u, "accept"), header(u, "content-type")),
                            (Some("POST"), Some("application/json"), Some("application/x-www-form-urlencoded")),
                            "{}",
                            g["name"]
                        );
                        let want = if g["name"] == "pid-spaces" {
                            "username=+spaced+user+&password=+spaced+pass+&pid=pid123"
                        } else {
                            "username=dredgruser&password=dredgrpass&pid=dredgrpid"
                        };
                        assert_eq!(u["body"], want, "{}", g["name"]);
                        if u["status"] == 200 && u["content_type"] == "application/json" {
                            let dir = rig::root()
                                .join(format!("verify/golden/prowlarr-{}/native", rig::pin("PROWLARR_VERSION")));
                            let answer: Value = serde_json::from_str(
                                &std::fs::read_to_string(dir.join(u["body_file"].as_str().expect("file")))
                                    .expect("body"),
                            )
                            .expect("JSON");
                            token = answer["token"].as_str().map(str::to_string);
                            if !bare_first {
                                search_login.clone_from(&token);
                            }
                        }
                    } else if uri.starts_with("/api/v1/jackett/torrents?") {
                        searches += 1;
                        let sent = header(u, "authorization").expect("authorization");
                        let ours = token.as_deref().filter(|_| !std::mem::take(&mut bare_first));
                        assert_eq!(
                            sent,
                            ours.map_or("Bearer".to_string(), |t| format!("Bearer {t}")),
                            "{} {}",
                            g["name"],
                            s["step"]
                        );
                        assert_eq!(
                            (u["method"].as_str(), header(u, "accept"), &u["body"]),
                            (Some("GET"), Some("application/json"), &Value::Null),
                            "{}",
                            g["name"]
                        );
                    } else {
                        assert!(uri.starts_with("/rss/download/"), "{uri}");
                        assert_eq!(
                            u["headers"].as_array().map(Vec::len),
                            Some(0),
                            "a download sends no token: {}",
                            g["name"]
                        );
                    }
                }
                if s["step"] == "test" {
                    token = search_login.or(before_test).or(token);
                }
            }
        }
        assert!(searches > 60, "{searches}");
    }

    /// An add (and the test action) logs in, then searches with a bare `Bearer` (the login's
    /// token is not kept), is turned away (401), logs in again and searches once more: four
    /// requests. A login refused (401, 422) or broken ends it after one request with the site's
    /// `message`, or Prowlarr's own words.
    #[test]
    fn an_add_logs_in_twice() {
        let doc = golden();
        let ok = |q: &str| {
            [
                "POST /api/v1/jackett/auth 200".to_string(),
                format!("GET /api/v1/jackett/torrents?{q} 401"),
                "POST /api/v1/jackett/auth 200".to_string(),
                format!("GET /api/v1/jackett/torrents?{q} 200"),
            ]
        };
        let seq = |s: &Value| -> Vec<String> {
            s["upstream"]
                .as_array()
                .expect("upstream")
                .iter()
                .map(|u| format!("{} {} {}", u["method"].as_str().unwrap(), u["uri"].as_str().unwrap(), u["status"]))
                .collect()
        };
        for g in doc["groups"].as_array().expect("groups") {
            for s in steps(g, "add")
                .chain(steps(g, "retry"))
                .chain(steps(g, "test"))
                .filter(|s| s["status"] == 201 || s["status"] == 200)
            {
                let q = if g["name"] == "freeleech" {
                    "in=1&type=0&limit=50&discount[]=1&search="
                } else {
                    "in=1&type=0&limit=50&search="
                };
                assert_eq!(seq(s), ok(q), "{}", g["name"]);
            }
        }
        for (name, message) in [
            ("auth401", "Invalid username or password."),
            ("auth422", "The pid field is required."),
            ("auth401-bare", "Unauthorized request to indexer"),
            (
                "auth-notjson",
                "Unable to connect to indexer, check the log above the ValidationFailure for more details. Invalid response from AvistaZ, the response is not valid JSON",
            ),
        ] {
            let add = steps(group(&doc, name), "add").next().expect("add");
            assert_eq!(
                (
                    add["status"].as_u64(),
                    add["upstream"].as_array().map(Vec::len),
                    add["errors"][0]["errorMessage"].as_str()
                ),
                (Some(400), Some(1), Some(message)),
                "{name}"
            );
        }
        // A login answering 200 without a token: the searches go out with a bare `Bearer`.
        let add = steps(group(&doc, "auth-notoken"), "add").next().expect("add");
        assert_eq!(
            add["errors"][0]["errorMessage"],
            "Indexer returned result for RSS URL, Credentials appears to be invalid. Response: Unauthenticated."
        );
        assert_eq!(seq(add).len(), 4);
    }

    /// The search request of each case (Prowlarr's 50 a page, no paging: an offset asks nothing;
    /// a category outside the caps asks nothing; a book search asks nothing).
    #[test]
    fn each_case_asks_its_query() {
        let doc = golden();
        let base = "/api/v1/jackett/torrents?in=1&";
        let want: &[(&str, &str, Option<&str>)] = &[
            ("modes-tv", "rss", Some("type=0&limit=50&search=")),
            ("modes-tv", "tv-q-season-ep", Some("type=0&limit=50&search=Running+Man+S01E02")),
            ("modes-tv", "tv-q-ep-only", Some("type=0&limit=50&search=Running+Man+E323")),
            ("modes-tv", "tv-q-season", Some("type=0&limit=50&search=Old+Show+S02")),
            ("modes-tv", "tv-imdb", Some("type=0&limit=50&imdb=tt1234567&search=S01E02")),
            ("modes-tv", "tv-tvdb", Some("type=0&limit=50&tvdb=81189&search=S01")),
            ("modes-tv", "tv-tvdb-q", Some("type=0&limit=50&tvdb=81189&search=")),
            ("modes-tv", "tv-genre", Some("type=0&limit=50&tags=Drama&search=Drama+Show")),
            ("terms-a", "tv-season0", Some("type=0&limit=50&search=Show+E5")),
            ("terms-a", "tv-season0-only", Some("type=0&limit=50&search=Show")),
            ("modes-movie", "movie-imdb", Some("type=0&limit=50&imdb=tt0111161")),
            ("modes-movie", "movie-imdb-bare", Some("type=0&limit=50&imdb=tt0111161")),
            ("modes-movie", "movie-tmdb", Some("type=0&limit=50&tmdb=278")),
            ("modes-movie", "movie-imdb-tmdb", Some("type=0&limit=50&imdb=tt0111161")),
            ("modes-movie", "movie-q", Some("type=0&limit=50&search=The+Host")),
            ("modes-movie", "movie-genre", Some("type=0&limit=50&tags=Horror&search=The+Host")),
            ("modes-movie", "music", Some("type=0&limit=50&search=Some+Album")),
            ("modes-movie", "book", None),
            (
                "modes-cats",
                "cat-movies-hd",
                Some("type=1&limit=50&video_quality[]=2&video_quality[]=7&video_quality[]=3&search=x"),
            ),
            (
                "modes-cats",
                "cat-uhd-tvhd",
                Some(
                    "type=0&limit=50&video_quality[]=6&video_quality[]=2&video_quality[]=7&video_quality[]=3&search=x",
                ),
            ),
            ("modes-cats", "cat-movies", Some("type=1&limit=50&search=x")),
            ("modes-cats", "cat-movies-sd-tv", Some("type=0&limit=50&search=x")),
            ("modes-cats", "cat-tv-sd", Some("type=2&limit=50&video_quality[]=1&search=x")),
            ("modes-cats", "cat-other", None),
            ("modes-cats", "limit-offset", None),
            ("modes-cats", "limit-big", Some("type=0&limit=50&search=x")),
            ("modes-cats", "q-special", Some("type=0&limit=50&search=Caf%C3%A9++co+%2B1+quoted")),
            (
                "freeleech",
                "keyword",
                Some("type=2&limit=50&discount[]=1&video_quality[]=2&video_quality[]=7&video_quality[]=3&search=x"),
            ),
        ];
        for (g, case, query) in want {
            let s =
                steps(group(&doc, g), "search").find(|s| s["case"] == *case).unwrap_or_else(|| panic!("{g} {case}"));
            let asked: Vec<&str> =
                s["upstream"].as_array().expect("upstream").iter().filter_map(|u| u["uri"].as_str()).collect();
            assert_eq!(asked, query.map(|q| format!("{base}{q}")).into_iter().collect::<Vec<_>>(), "{g} {case}");
            assert_eq!(s["status"], 200, "{g} {case}");
        }
    }

    /// An add without a required credential (none, spaces only, the PID empty) is
    /// refused naming each one, before the site is asked, `forceSave` or not; with them, an add
    /// whose test fails is refused even with `forceSave`, and so is one whose test finds no
    /// releases (freeleech only).
    #[test]
    fn an_add_needs_its_credentials_and_a_test_with_releases() {
        let doc = golden();
        let add = |name: &str| steps(group(&doc, name), "add").next().unwrap_or_else(|| panic!("{name}: add")).clone();
        let fields = |s: &Value| -> Vec<String> {
            s["errors"]
                .as_array()
                .expect("errors")
                .iter()
                .map(|e| e["propertyName"].as_str().unwrap().to_string())
                .collect()
        };
        for (name, force, want) in [
            ("add-none", false, &["Username", "Password", "Pid"][..]),
            ("add-blank", false, &["Username", "Password", "Pid"]),
            ("add-nopid", false, &["Pid"]),
            ("add-none-force", true, &["Username", "Password", "Pid"]),
        ] {
            let s = add(name);
            assert_eq!(
                (s["status"].as_u64(), s["force"].as_bool(), s["upstream"].as_array().map(Vec::len)),
                (Some(400), Some(force), Some(0)),
                "{name}"
            );
            assert_eq!(fields(&s), want, "{name}");
        }
        let forced = add("force-fails");
        assert_eq!(
            (forced["status"].as_u64(), forced["force"].as_bool(), forced["upstream"].as_array().map(Vec::len)),
            (Some(400), Some(true), Some(4)),
            "tested and refused despite forceSave"
        );
        let empty = add("add-empty");
        assert_eq!(empty["status"], 400);
        assert!(
            empty["errors"][0]["errorMessage"]
                .as_str()
                .is_some_and(|m| m.starts_with("Query successful, but no results were returned")),
            "{}",
            empty["errors"]
        );
    }

    /// A row without a size is not in the feed (row 103, and row 101 with only `file_size`
    /// null); no other null drops one. Rows are newest first.
    #[test]
    fn a_row_without_a_size_is_dropped() {
        let doc = golden();
        let rows = steps(group(&doc, "rows"), "search").next().expect("rss");
        let titles: Vec<&str> =
            rows["items"].as_array().expect("items").iter().filter_map(|i| i["title"].as_str()).collect();
        assert_eq!(titles.len(), 11);
        assert!(!titles.contains(&"Parasite 2019 2160p UHD"));
        for s in steps(group(&doc, "nulls"), "search") {
            let n = s["items"].as_array().expect("items").len();
            assert_eq!(n, if s["case"] == "file_size" { 1 } else { 2 }, "{}", s["case"]);
        }
    }

    /// Failures: 404 is no releases; a 500 or 503 is asked three times; anything else (429,
    /// HTML, a broken or `data`-less document, an unknown row type, JSON typed `Application/JSON`)
    /// fails at once. Every failure answers 429 "Indexer is disabled till ..." with `Retry-After`.
    #[test]
    fn failures_answer_as_a_back_off() {
        let doc = golden();
        for (name, asked) in [
            ("e404", 1),
            ("e429", 1),
            ("e500", 3),
            ("e503-html", 3),
            ("html", 1),
            ("notjson", 1),
            ("nodata", 1),
            ("row-type", 1),
            ("empty", 1),
            ("json-upper", 1),
        ] {
            let s = steps(group(&doc, name), "search").next().expect("search");
            assert_eq!(s["upstream"].as_array().map(Vec::len), Some(asked), "{name}");
            let ok = matches!(name, "e404" | "empty");
            assert_eq!(s["status"], if ok { 200 } else { 429 }, "{name}");
            let retry_after = s["headers"].as_array().expect("headers").iter().any(|h| h[0] == "retry-after");
            assert_eq!(retry_after, !ok, "{name}");
        }
    }

    /// The clocked groups (golden `native/avistaz-clock.json`), on a Prowlarr past its
    /// start-up window: the site's 429 backs off to the first rung at or above its
    /// `Retry-After` (120 s: 300; 7200 s: 10800), an hour without one; a login answered 429 the
    /// same (600 s: 900); other failures (5xx, a refused login, a token turned away after a
    /// login) climb the ladder 60, 300, 900, and a success between leaves the rung (the next
    /// failure 900 again). In back-off, searches, caps and grabs are answered 429 without asking
    /// the site; once it ran out the site is asked again.
    #[test]
    fn the_back_off_follows_the_sites_limit_and_the_ladder() {
        let path = rig::root()
            .join(format!("verify/golden/prowlarr-{}/native/avistaz-clock.json", rig::pin("PROWLARR_VERSION")));
        let doc: Value =
            serde_json::from_str(&std::fs::read_to_string(path).expect("avistaz-clock.json")).expect("JSON");
        assert_eq!(
            doc["digest"],
            super::super::digest(&super::TRACKER, super::super::Phase::Clocked).as_str(),
            "the clocked model changed: `cargo xt compare native avistaz`"
        );
        // A step after the add: its kind or case, status, requests, back-off in seconds.
        type Row = (&'static str, u64, usize, Option<i64>);
        let want: &[(&str, &[Row])] = &[
            (
                "c-429-after",
                &[
                    ("first", 200, 1, None),
                    ("limited", 429, 1, Some(300)),
                    ("held", 429, 0, Some(300)),
                    ("caps", 429, 0, Some(300)),
                    ("grab", 429, 0, Some(300)),
                    ("past", 0, 0, None),
                    ("after", 200, 1, None),
                ],
            ),
            ("c-429-bare", &[("limited", 429, 1, Some(3600)), ("past", 0, 0, None), ("after", 200, 1, None)]),
            ("c-429-long", &[("limited", 429, 1, Some(10_800)), ("past", 0, 0, None), ("after", 200, 1, None)]),
            (
                "c-500",
                &[
                    ("fail1", 429, 3, Some(60)),
                    ("past", 0, 0, None),
                    ("fail2", 429, 3, Some(300)),
                    ("past", 0, 0, None),
                    ("fail3", 429, 3, Some(900)),
                    ("past", 0, 0, None),
                    ("works", 200, 1, None),
                    ("fail4", 429, 3, Some(900)),
                ],
            ),
            (
                "c-login-429",
                &[
                    ("first", 200, 1, None),
                    ("limited", 429, 2, Some(900)),
                    ("past", 0, 0, None),
                    ("after", 200, 3, None),
                ],
            ),
            (
                "c-login-401",
                &[
                    ("first", 200, 1, None),
                    ("refused", 429, 2, Some(60)),
                    ("past", 0, 0, None),
                    ("again", 429, 2, Some(300)),
                    ("past", 0, 0, None),
                    ("after", 200, 3, None),
                ],
            ),
            ("c-logged-out", &[("turned-away", 429, 3, Some(60)), ("past", 0, 0, None), ("again", 429, 3, Some(300))]),
            (
                "c-grab-429",
                &[
                    ("first", 200, 1, None),
                    ("grab", 429, 1, Some(300)),
                    ("held", 429, 0, Some(300)),
                    ("grab", 429, 0, Some(300)),
                    ("past", 0, 0, None),
                    ("grab", 200, 1, None),
                ],
            ),
        ];
        for (name, steps) in want {
            let g = group(&doc, name);
            let got: Vec<(String, u64, usize, Option<i64>)> = g["steps"]
                .as_array()
                .expect("steps")
                .iter()
                .filter(|s| !matches!(s["step"].as_str(), Some("site" | "add")))
                .map(|s| {
                    let st = &s["indexer_status"];
                    (
                        s["case"].as_str().or(s["step"].as_str()).unwrap_or("").to_string(),
                        s["status"].as_u64().unwrap_or(0),
                        s["upstream"].as_array().map_or(0, Vec::len),
                        st["backoff_s"].as_i64().filter(|_| st["disabled"] == true),
                    )
                })
                .collect();
            let want: Vec<(String, u64, usize, Option<i64>)> =
                steps.iter().map(|(c, st, n, b)| ((*c).to_string(), *st, *n, *b)).collect();
            assert_eq!(got, want, "{name}");
            assert!(
                g["steps"]
                    .as_array()
                    .expect("steps")
                    .iter()
                    .filter(|s| s["step"] == "past")
                    .all(|s| s["moved"] == true),
                "{name}: a step past a back-off found none to move past"
            );
        }
    }
}
