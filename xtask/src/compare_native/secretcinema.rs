//! SecretCinema: the model of its site and the case table, the first tracker on the
//! Gazelle base itself (`GazelleBase` with `GazelleSettings`; DICMusic and BrokenStones share
//! it). The protocol as Prowlarr 2.7.0.5723's `SecretCinema.cs` and
//! `Indexers/Definitions/Gazelle/*.cs` speak it (read as data, custom-code rule): a login by
//! form, `POST <base>login.php` with `username`, `password` and `keeplogged=1`, whose cookies are
//! the session (no cookie setting here); every search is `GET <base>ajax.php?action=browse&
//! order_by=time&order_way=desc[&searchstr=..][&filter_cat[n]=1][&cataloguenumber=tt..]
//! [&artistname=..][&groupname=..][&recordlabel=..]`, redirects not followed (a redirect, `"bad
//! credentials"` or a group named `wrong-creds` means the session ended); the answer
//! `{"status": "success", "response": {"results": [..]}}` in `GazelleApi.cs`'s types read by
//! Newtonsoft: a group with `torrents` (movies, whose director is the `artist`, and music), or
//! one row a group. A torrent's link is `torrents.php?action=download&id=<id>` with `&useToken=1`
//! (capital T) whenever tokens are preferred or required, fetched with the session's cookies. No
//! account and no public API page here: Gazelle's usual answers are assumed (a login answered
//! `302` to `index.php` with the `session` cookie, a wrong one the login page again; pages
//! without a session `302` to `login.php`; numbers as numbers, the time `yyyy-MM-dd HH:mm:ss`,
//! which Prowlarr reads as UTC+2); the recording shows only what Prowlarr does with them.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::greatposterwall::{
    AJAX, FILES, LOGIN, NO_TOKENS, SESSION, SESSION2, answer, creds, login_ok, login_wrong, search_route, site_full,
};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "secretcinema",
    implementation: "SecretCinema",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

/// A movie torrent as the API sends it: every field of Prowlarr's `GazelleTorrent` (no
/// `category`: a movie's).
pub(super) fn torrent(id: u32, release: &str, media: &str, time: &str) -> Value {
    json!({
        "torrentId": id, "editionId": 1, "artists": [{"id": "77", "name": "Some Director", "aliasid": "77"}], "remastered": false, "remasterYear": "",
        "remasterTitle": "", "releaseName": release, "media": media, "encoding": "MKV", "format": "x264", "hasLog": false, "logScore": 0,
        "hasCue": false, "scene": false, "vanityHouse": false, "fileCount": 3, "time": time, "size": 4_294_967_296u64 + u64::from(id), "snatches": 140,
        "seeders": 25, "leechers": 4, "isFreeleech": false, "isNeutralLeech": false, "isFreeload": false, "isPersonalFreeleech": false, "canUseToken": true,
    })
}

/// A music torrent: `torrent` with its format, encoding and the `Music` category.
fn track(id: u32, media: &str, format: &str, encoding: &str, time: &str) -> Value {
    let mut t = torrent(id, "", media, time);
    t["format"] = json!(format);
    t["encoding"] = json!(encoding);
    t["category"] = json!("Music");
    t
}

/// A group as the API sends it: every field of Prowlarr's `GazelleRelease` a group has.
pub(super) fn group(id: u32, artist: &str, name: &str, year: u32, torrents: Vec<Value>) -> Value {
    json!({
        "groupId": id, "groupName": name, "artist": artist, "cover": format!("https://img.test/cover/{id}.jpg"), "tags": ["drama", "classic"],
        "bookmarked": false, "vanityHouse": false, "groupYear": year, "releaseType": "Feature Film", "groupTime": "1731240000", "maxSize": 8_589_934_592u64,
        "totalSnatched": 300, "totalSeeders": 50, "totalLeechers": 8, "torrents": torrents,
    })
}

/// A group of one row (no `torrents`, its fields on the group).
pub(super) fn single(group_id: u32, id: u32, name: &str, category: &str, time: u64) -> Value {
    json!({
        "groupId": group_id, "groupName": name, "torrentId": id, "tags": ["drama"], "category": category, "fileCount": 2,
        "groupTime": time.to_string(), "size": 123_456_000u64 + u64::from(id), "snatches": 10, "seeders": 5, "leechers": 1,
        "isFreeleech": false, "isNeutralLeech": false, "isFreeload": false, "isPersonalFreeleech": false, "canUseToken": true,
    })
}

/// The groups of the `rows` group, in the site's order (not by date): release names with and
/// without a year, built titles (media, remaster, `BDMV` and `SD`), every category shape, every
/// free flag, tokens, names with entities, two torrents of one time, music, one-row groups.
pub(super) fn groups_full() -> Vec<Value> {
    let mut a = vec![
        torrent(9101, "Some.Film.2024.1080p.BluRay.x264-GRP", "Blu-ray", "2026-11-10 12:34:56"),
        torrent(9102, "", "BDMV", "2026-11-12 08:00:00"),
        torrent(9103, "Some Film no year", "SD", "2026-11-01 00:00:00"),
        torrent(9104, "", "WEB", "2026-11-10 12:34:56"),
        torrent(9105, "Some Film (2024) [1080p]", "Blu-ray", "2026-11-09 09:00:00"),
        torrent(9106, "  Spaced &amp; Film.2024.720p  ", "WEB", "2026-11-08 08:00:00"),
        torrent(9107, "Film2024.1080p", "HD-DVD", "2026-11-07 07:00:00"),
        torrent(9108, "Some.Film.1999.DVD", "DVD", "2026-11-06 06:00:00"),
    ];
    let mut b = vec![
        torrent(9201, "", "bdmv", "2026-11-05 10:00:00"),
        torrent(9202, "", "DVD", "2026-11-05 11:00:00"),
        torrent(9203, "Other.Film.2023.mkv", "WEB", "2026-11-05 12:00:00"),
        torrent(9204, "Other.Film.2023.x", "WEB", "2026-11-05 13:00:00"),
        torrent(9205, "Other.Film.2023.y", "WEB", "2026-11-05 14:00:00"),
        torrent(9206, "Other.Film.2023.z", "WEB", "2026-11-05 15:00:00"),
        torrent(9207, "Other.Film.2023.sd", "SD", "2026-11-05 16:00:00"),
    ];
    let mut c = vec![
        track(9301, "CD", "FLAC", "Lossless", "2026-11-03 15:00:00"),
        track(9302, "WEB", "MP3", "320", "2026-11-04 16:00:00"),
        track(9303, "Vinyl", "FLAC &amp; x", "24bit", "2026-11-11 18:00:00"),
    ];
    a[1]["remasterTitle"] = json!(" Criterion &amp; Co ");
    a[3]["releaseName"] = Value::Null;
    a[6]["remasterTitle"] = json!("Director's Cut");
    a[7]["hasCue"] = json!(true);
    b[0]["remasterTitle"] = json!("SD Edition");
    b[1]["category"] = json!("Select Category");
    b[2]["category"] = json!("Movies");
    b[3]["category"] = json!("movies");
    b[4]["category"] = json!("Films");
    b[5]["category"] = json!("Music");
    b[6]["category"] = json!("Select Category Please");
    a[1]["isFreeleech"] = json!(true);
    a[2]["isNeutralLeech"] = json!(true);
    a[3]["isPersonalFreeleech"] = json!(true);
    c[1]["isFreeload"] = json!(true);
    a[7]["canUseToken"] = json!(false);
    b[2]["canUseToken"] = json!(false);
    b[2]["isFreeleech"] = json!(true);
    a[0]["scene"] = json!(true);
    b[1]["seeders"] = json!(0);
    b[1]["leechers"] = json!(0);
    b[1]["snatches"] = json!(0);
    b[1]["fileCount"] = json!(0);
    c[0]["hasCue"] = json!(true);
    c[1]["releaseName"] = json!("Some.Album.2022.WEB");
    let mut groups = vec![
        group(901, "Some Director", "Some Film", 2024, a),
        group(902, "Other Director", "SD Gundam &amp; bdmv Story", 2023, b),
        group(903, "Simon &amp; Garfunkel", "Caf&eacute; &lt;Live&gt; &quot;Quoted&quot;", 2022, c),
    ];
    groups[1]["groupYear"] = json!("2023");
    groups.push(single(951, 9501, "Single Film &amp; Co", "Movies", 1_762_900_000));
    groups.push(single(952, 9502, "Single Album", "Music", 1_762_800_000));
    let mut none = single(953, 9503, "Single Uncategorised", "", 1_762_700_000);
    none.as_object_mut().expect("group").remove("category");
    groups.push(none);
    groups.push(single(954, 9504, "Single App", "Applications", 1_762_600_000));
    let mut free = single(955, 9505, "Single Free", "Movies", 1_762_950_000);
    free["isFreeleech"] = json!(true);
    groups.push(free);
    let mut neutral = single(956, 9506, "Single Neutral", "Select Category", 1_762_960_000);
    neutral["isNeutralLeech"] = json!(true);
    neutral["canUseToken"] = json!(false);
    groups.push(neutral);
    groups
}

fn ids(gs: &[Value]) -> Vec<u64> {
    gs.iter()
        .flat_map(|g| match g["torrents"].as_array() {
            Some(t) => t.iter().filter_map(|t| t["torrentId"].as_u64()).collect::<Vec<_>>(),
            None => g["torrentId"].as_u64().into_iter().collect(),
        })
        .collect()
}

fn site_with(search: Value) -> Value {
    site_full(login_ok(), SESSION, search, None)
}

fn site(groups: &[Value]) -> Value {
    site_with(search_route(200, "application/json", &answer(groups)))
}

fn site_file(groups: &[Value], file: Value) -> Value {
    site_full(login_ok(), SESSION, search_route(200, "application/json", &answer(groups)), Some(file))
}

fn few() -> Vec<Value> {
    groups_full()[..1].to_vec()
}

/// `n` groups of two torrents each, a minute apart: more than one page of 50.
fn many(n: u32) -> Vec<Value> {
    (0..n)
        .map(|i| {
            let t = |k: u32| {
                torrent(
                    10_000 + i * 2 + k,
                    &format!("Many.Film.{i}.{k}.2024.1080p-GRP"),
                    "WEB",
                    &format!("2026-11-{:02} {:02}:{:02}:00", 1 + i / 60, (i % 60) / 3, (i * 2 + k) % 60),
                )
            };
            group(1000 + i, "Many Director", &format!("Many Film {i}"), 2024, vec![t(0), t(1)])
        })
        .collect()
}

/// The site serving `gs`, its files asked with a token (`useToken=1`, as SecretCinema's links
/// have it) answered `refusal` (HTML), without one the file.
fn tokens_refused(gs: &[Value], refusal: &str) -> Value {
    let mut s = site(gs);
    let routes = s["routes"].as_array_mut().expect("routes");
    for id in ids(gs) {
        routes.insert(0, json!({"method": "GET", "path": FILES, "query": format!("action=download&id={id}&useToken=1"), "status": 200, "content_type": "text/html; charset=utf-8", "body": refusal, "needs_session": true}));
    }
    s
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
                search("keyword", &[("t", "search"), ("q", "Some Film")]),
                search("q-dots", &[("t", "search"), ("q", "Some.Film.2024")]),
                search("q-special", &[("t", "search"), ("q", "Café & co +1 \"quoted\" a’b–c 100% 日本")]),
                search("spaces", &[("t", "search"), ("q", "  lead  and   trail  ")]),
                search("short", &[("t", "search"), ("q", "a")]),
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
                search("movie-q-dots", &[("t", "movie"), ("q", "Some.Film: 2024!")]),
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt0111161")]),
                search("movie-imdb-q", &[("t", "movie"), ("imdbid", "tt0111161"), ("q", "Some Film")]),
                search("movie-imdb-bare", &[("t", "movie"), ("imdbid", "111161")]),
                search("movie-tmdb", &[("t", "movie"), ("tmdbid", "278")]),
                search("movie-year", &[("t", "movie"), ("q", "Some Film"), ("year", "2024")]),
            ],
        },
        Group {
            name: "modes-c",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("music-rss", &[("t", "music")]),
                search("music-q", &[("t", "music"), ("q", "Some Album")]),
                search("music-artist", &[("t", "music"), ("artist", "Some Artist")]),
                search("music-album", &[("t", "music"), ("album", "Some Album")]),
                search("music-label", &[("t", "music"), ("label", "Some Label")]),
                search(
                    "music-all",
                    &[
                        ("t", "music"),
                        ("q", "Live"),
                        ("artist", "Some & Artist"),
                        ("album", "Some.Album"),
                        ("label", "Lab el"),
                        ("year", "2024"),
                    ],
                ),
                search("music-va", &[("t", "music"), ("artist", "VA"), ("album", "Some Album")]),
                search("music-year", &[("t", "music"), ("year", "2024")]),
            ],
        },
        Group {
            name: "modes-d",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("tv-rss", &[("t", "tvsearch")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt0111161")]),
                search("book", &[("t", "book"), ("q", "Some Book")]),
            ],
        },
        Group {
            name: "cats-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&groups_full()) },
                Step::Add { force: false },
                search("movies", &[("t", "search"), ("cat", "2000")]),
                search("movies-hd", &[("t", "movie"), ("q", "Some Film"), ("cat", "2040")]),
                search("audio", &[("t", "search"), ("cat", "3000")]),
                search("audio-mp3", &[("t", "music"), ("q", "Some Album"), ("cat", "3010")]),
                search("both", &[("t", "search"), ("cat", "2000,3000")]),
            ],
        },
        Group {
            name: "cats-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&groups_full()) },
                Step::Add { force: false },
                search("custom", &[("t", "search"), ("cat", "100001")]),
                search("custom-2", &[("t", "search"), ("cat", "100002")]),
                search("tv", &[("t", "search"), ("cat", "5000")]),
                search("part-mapped", &[("t", "search"), ("cat", "3000,5040")]),
            ],
        },
        Group {
            name: "paging",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&many(40)) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("movie-rss", &[("t", "movie")]),
                search("keyword", &[("t", "search"), ("q", "Many Film")]),
                search("limit-offset", &[("t", "search"), ("q", "Many Film"), ("limit", "20"), ("offset", "40")]),
                search("offset-only", &[("t", "search"), ("q", "Many Film"), ("offset", "50")]),
                search("limit-small", &[("t", "search"), ("q", "Many Film"), ("limit", "2")]),
                search("limit-big", &[("t", "search"), ("limit", "500")]),
            ],
        },
        Group {
            name: "rows",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&groups_full()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                Step::Grab { item: 3 },
                search("movie", &[("t", "movie"), ("q", "Some Film")]),
                search("music", &[("t", "music"), ("q", "Some Album")]),
            ],
        },
        Group {
            name: "filter",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&groups_full()) },
                Step::Add { force: false },
                search("none", &[("t", "search"), ("q", "zzz")]),
                search("movie", &[("t", "movie"), ("q", "zzz")]),
                search("movie-imdb", &[("t", "movie"), ("q", "zzz"), ("imdbid", "tt0111161")]),
                search("music", &[("t", "music"), ("artist", "zzz")]),
            ],
        },
        // Prowlarr tells a refused token by `usetoken=1` in the file's link.
        Group {
            name: "token-preferred",
            settings: creds(&[("useFreeleechToken", json!(1))]),
            steps: vec![
                Step::Site { site: site(&groups_full()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                Step::Grab { item: 2 },
                Step::Site { site: tokens_refused(&groups_full(), NO_TOKENS) },
                Step::Grab { item: 2 },
                Step::Site {
                    site: tokens_refused(&groups_full(), "<html><body>Your request is broken.</body></html>"),
                },
                Step::Grab { item: 2 },
                search("after", &[("t", "search"), ("q", "Some Film")]),
            ],
        },
        Group {
            name: "token-required",
            settings: creds(&[("useFreeleechToken", json!(2))]),
            steps: vec![
                Step::Site { site: site(&groups_full()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 2 },
                Step::Site { site: tokens_refused(&groups_full(), NO_TOKENS) },
                Step::Grab { item: 2 },
                search("after", &[("t", "search"), ("q", "Some Film")]),
            ],
        },
        Group {
            name: "login",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Stored,
                search("first", &[("t", "search")]),
                search("second", &[("t", "search"), ("q", "Some Film")]),
                Step::Site {
                    site: site_full(login_ok(), SESSION2, search_route(200, "application/json", &answer(&few())), None),
                },
                search("renewed", &[("t", "search"), ("q", "Some Film")]),
                Step::Stored,
                Step::Grab { item: 0 },
                Step::Test,
            ],
        },
        Group {
            name: "login-200",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_full(
                        json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": "text/html; charset=UTF-8", "body": "<html>ok</html>", "login": true}),
                        SESSION,
                        search_route(200, "application/json", &answer(&few())),
                        None,
                    ),
                },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Site {
                    site: site_full(login_ok(), SESSION2, search_route(200, "application/json", &answer(&few())), None),
                },
                Step::Grab { item: 0 },
            ],
        },
        Group {
            name: "creds-escape",
            settings: vec![("username", json!(" dredgr user&=+é ")), ("password", json!("p@ss w&rd=+%;é"))],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "login-wrong",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_full(
                        login_wrong(),
                        SESSION,
                        search_route(200, "application/json", &answer(&few())),
                        None,
                    ),
                },
                Step::Add { force: false },
                Step::Site { site: site(&few()) },
                Step::Retry,
                Step::Site {
                    site: site_full(
                        login_wrong(),
                        SESSION2,
                        search_route(200, "application/json", &answer(&few())),
                        None,
                    ),
                },
                search("after", &[("t", "search"), ("q", "Some Film")]),
                Step::Test,
            ],
        },
        Group {
            name: "login-wrong-force",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_full(
                        login_wrong(),
                        SESSION,
                        search_route(200, "application/json", &answer(&few())),
                        None,
                    ),
                },
                Step::Add { force: true },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "add-empty",
            settings: creds(&[]),
            steps: vec![Step::Site { site: site(&[]) }, Step::Add { force: false }],
        },
        Group {
            name: "bad-creds",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_with(search_route(
                        200,
                        "application/json",
                        r#"{"status":"failure","error":"bad credentials"}"#,
                    )),
                },
                Step::Add { force: false },
                Step::Site { site: site(&few()) },
                Step::Retry,
                Step::Site {
                    site: site_with(search_route(
                        200,
                        "application/json",
                        r#"{"status":"failure","error":"bad credentials"}"#,
                    )),
                },
                search("after", &[("t", "search"), ("q", "Some Film")]),
            ],
        },
        Group {
            name: "wrong-creds",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site {
                    site: site(&[group(
                        990,
                        "Some Director",
                        "wrong-creds",
                        2024,
                        vec![torrent(9901, "Wrong.2024.1080p", "WEB", "2026-11-10 12:00:00")],
                    )]),
                },
                search("keyword", &[("t", "search"), ("q", "Some Film")]),
                Step::Site { site: site(&few()) },
                search("after", &[("t", "search"), ("q", "Some Film")]),
            ],
        },
    ];
    // The search "first" pays the login: Prowlarr does not keep the add's session.
    let wrong = || {
        answer(&[group(
            990,
            "Some Director",
            "wrong-creds",
            2024,
            vec![torrent(9901, "Wrong.2024.1080p", "WEB", "2026-11-10 12:00:00")],
        )])
    };
    for (name, body) in [
        ("bad-creds-warm", r#"{"status":"failure","error":"bad credentials"}"#.to_string()),
        ("wrong-creds-warm", wrong()),
    ] {
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("first", &[("t", "search")]),
                Step::Site { site: site_with(search_route(200, "application/json", &body)) },
                search("keyword", &[("t", "search"), ("q", "Some Film")]),
                Step::Site { site: site(&few()) },
                search("after", &[("t", "search"), ("q", "Some Film")]),
            ],
        });
    }
    for (name, settings, force) in [
        ("add-none", Vec::new(), false),
        ("add-user-only", vec![("username", json!(super::greatposterwall::USER))], false),
        ("add-blank", vec![("username", json!("  ")), ("password", json!("  "))], false),
        ("add-none-force", Vec::new(), true),
    ] {
        g.push(Group { name, settings, steps: vec![Step::Site { site: site(&few()) }, Step::Add { force }] });
    }
    let logins: [(&'static str, Value); 5] = [
        (
            "login-500",
            json!({"method": "POST", "path": LOGIN, "status": 500, "content_type": "text/html", "body": "<html>Error</html>"}),
        ),
        (
            "login-403",
            json!({"method": "POST", "path": LOGIN, "status": 403, "content_type": "text/html", "body": "<html>Forbidden</html>"}),
        ),
        (
            "login-429",
            json!({"method": "POST", "path": LOGIN, "status": 429, "content_type": "text/html", "body": "<html>Slow down</html>"}),
        ),
        (
            "login-json",
            json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": "application/json", "body": r#"{"status":"failure","error":"bad credentials"}"#}),
        ),
        (
            "login-banned",
            json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": "text/html", "body": "<html>You are banned from logging in for a few hours.</html>"}),
        ),
    ];
    for (name, login) in logins {
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_full(login, SESSION, search_route(200, "application/json", &answer(&few())), None),
                },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("rss", &[("t", "search")]),
            ],
        });
    }
    let files: [(&'static str, Value); 8] = [
        ("grab-403", json!({"status": 403, "content_type": "text/html", "body": "<html>Forbidden</html>"})),
        ("grab-404", json!({"status": 404, "content_type": "text/html", "body": "<html>Not found</html>"})),
        ("grab-500", json!({"status": 500, "content_type": "text/html", "body": "<html>Error</html>"})),
        ("grab-html", json!({"status": 200, "content_type": "text/html; charset=utf-8", "body": "<html>login</html>"})),
        ("grab-bad", json!({"status": 200, "content_type": "application/x-bittorrent", "body": BAD_TORRENT})),
        (
            "grab-magnet",
            json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "magnet:?xt=urn:btih:0000000000000000000000000000000000000077&dn=x"]], "body": ""}),
        ),
        (
            "grab-redirect",
            json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "{BASE}files/moved.torrent"]], "body": ""}),
        ),
        (
            "grab-login",
            json!({"status": 302, "content_type": "text/html", "headers": [["Location", "login.php"]], "body": ""}),
        ),
    ];
    for (name, route) in files {
        let mut r = route.clone();
        r["path"] = json!(FILES);
        r["method"] = json!("GET");
        r["needs_session"] = json!(true);
        let mut s = site_file(&few(), r);
        if name == "grab-redirect" {
            s["routes"].as_array_mut().expect("routes").push(json!({"path": "files/moved.torrent", "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
        }
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Site { site: s },
                Step::Grab { item: 0 },
                Step::Site { site: site(&few()) },
                search("after", &[("t", "search"), ("q", "Some Film")]),
            ],
        });
    }
    let ok = |body: String| search_route(200, "application/json", &body);
    let one = || serde_json::to_string(&few()[0]).expect("JSON");
    let redirect = |to: &str| json!({"method": "GET", "path": AJAX, "status": 302, "content_type": "text/html", "headers": [["Location", to]], "body": "", "needs_session": true});
    let failing: [(&'static str, Value); 36] = [
        ("e400", search_route(400, "application/json", r#"{"status":"failure","error":"bad parameters"}"#)),
        ("e401", search_route(401, "application/json", r#"{"status":"failure","error":"bad credentials"}"#)),
        ("e403", search_route(403, "text/html", "<html>Forbidden</html>")),
        ("e404", search_route(404, "text/html", "<html>Not found</html>")),
        ("e429", search_route(429, "application/json", r#"{"status":"failure","error":"rate limit exceeded"}"#)),
        ("e500", search_route(500, "text/html", "<html>Server Error</html>")),
        ("e503", search_route(503, "application/json", r#"{"status":"failure","error":"down"}"#)),
        ("redirect-login", redirect("login.php")),
        ("redirect-login-abs", redirect("{BASE}login.php?referral=ajax.php")),
        ("redirect-other", redirect("index.php")),
        ("html", search_route(200, "text/html; charset=utf-8", "<html>maintenance</html>")),
        ("notjson", ok("{\"status\": \"success\", ".into())),
        ("failure", ok(r#"{"status":"failure","error":"bad parameters"}"#.into())),
        ("bad-creds-200", ok(r#"{"status":"failure","error":"bad credentials"}"#.into())),
        ("failure-rows", ok(format!(r#"{{"status":"failure","response":{{"results":[{}]}}}}"#, one()))),
        ("status-upper", ok(format!(r#"{{"status":"Success","response":{{"results":[{}]}}}}"#, one()))),
        ("status-missing", ok(format!(r#"{{"response":{{"results":[{}]}}}}"#, one()))),
        ("response-null", ok(r#"{"status":"success","response":null}"#.into())),
        ("response-list", ok(r#"{"status":"success","response":[]}"#.into())),
        ("results-null", ok(r#"{"status":"success","response":{"results":null}}"#.into())),
        ("results-missing", ok(r#"{"status":"success","response":{"currentPage":1,"pages":0}}"#.into())),
        ("results-empty", ok(r#"{"status":"success","response":{"results":[]}}"#.into())),
        (
            "pages-text",
            ok(format!(r#"{{"status":"success","response":{{"currentPage":"1","pages":"x","results":[{}]}}}}"#, one())),
        ),
        ("object", ok("{}".into())),
        ("list", ok("[]".into())),
        ("empty-body", ok(String::new())),
        ("trailing-comma", ok(format!(r#"{{"status":"success","response":{{"results":[{},]}},}}"#, one()))),
        ("comment", ok(format!("{{\"status\":\"success\", /* c */ \"response\":{{\"results\":[{}]}}}}", one()))),
        ("charset", search_route(200, "application/json; charset=utf-8", &answer(&few()))),
        ("text-plain", search_route(200, "text/plain", &answer(&few()))),
        ("text-javascript", search_route(200, "text/javascript", &answer(&few()))),
        ("no-type", search_route(200, "", &answer(&few()))),
        ("bom", ok(format!("\u{feff}{}", answer(&few())))),
        ("trailing-text", ok(format!("{} x", answer(&few())))),
        ("trailing-space", ok(format!("{} \r\n", answer(&few())))),
        ("latin1", {
            let mut r = search_route(
                200,
                "application/json; charset=iso-8859-1",
                &answer(&few()).replacen("\"groupName\":\"", "\"groupName\":\"Caf\u{e9} ", 1),
            );
            r["body_latin1"] = json!(true);
            r
        }),
    ];
    for (name, route) in failing {
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site_with(route) },
                search("keyword", &[("t", "search"), ("q", "Some Film")]),
                Step::Site { site: site(&few()) },
                search("after", &[("t", "search"), ("q", "Some Film")]),
            ],
        });
    }
    // A group each: Prowlarr backs an indexer off after a failure.
    let torrent_variants: [(&'static str, &'static str, Value); 64] = [
        ("id-text", "torrentId", json!("9101")),
        ("id-null", "torrentId", Value::Null),
        ("id-neg", "torrentId", json!(-1)),
        ("id-big", "torrentId", json!(4_000_000_000u64)),
        ("rel-null", "releaseName", Value::Null),
        ("rel-number", "releaseName", json!(2024)),
        ("rel-year-only", "releaseName", json!("1999")),
        ("rel-entities", "releaseName", json!("A&#39;s &amp;amp; B&nbsp;C 2024 &#x41; &unknown;")),
        ("rel-entity-year", "releaseName", json!("Film&#46;2024&#46;x")),
        ("rel-controls", "releaseName", json!("Film\u{7f}A\u{85}B 2024 \u{1f}C\u{9f}D")),
        ("rel-2100", "releaseName", json!("Film 2100 1080p")),
        ("rel-1899", "releaseName", json!("Film 1899 1080p")),
        ("rel-underscore", "releaseName", json!("Film_2024_1080p")),
        ("rel-glued", "releaseName", json!("Film 20245")),
        ("rel-blank", "releaseName", json!("   ")),
        ("rel-year-end", "releaseName", json!("Film 2024")),
        ("media-null", "media", Value::Null),
        ("media-sd-lower", "media", json!("sd")),
        ("media-bdmv-dash", "media", json!("BDMV-Remux")),
        ("media-sdr", "media", json!("SDR")),
        ("media-spaced", "media", json!("  WEB  ")),
        ("remaster", "remasterTitle", json!("  Extended &amp; SD Cut ")),
        ("remaster-null", "remasterTitle", Value::Null),
        ("remaster-blank", "remasterTitle", json!("   ")),
        ("time-null", "time", Value::Null),
        ("time-text", "time", json!("yesterday")),
        ("time-iso", "time", json!("2026-11-10T12:34:56")),
        ("time-z", "time", json!("2026-11-10T12:34:56Z")),
        ("time-offset", "time", json!("2026-11-10 12:34:56 +01:00")),
        ("time-date", "time", json!("2026-11-10")),
        ("time-number", "time", json!(1_762_770_000)),
        ("time-fraction", "time", json!("2026-11-10 12:34:56.789")),
        ("time-zero", "time", json!("0000-00-00 00:00:00")),
        ("time-empty", "time", json!("")),
        ("size-text", "size", json!("1234")),
        ("size-neg", "size", json!(-5)),
        ("size-float", "size", json!(5.5)),
        ("size-null", "size", Value::Null),
        ("size-big", "size", json!(9_000_000_000_000_000_000u64)),
        ("seed-neg", "seeders", json!(-3)),
        ("seed-text", "seeders", json!("30")),
        ("seed-null", "seeders", Value::Null),
        ("seed-float", "seeders", json!(3.0)),
        ("seed-spaced", "seeders", json!(" 30")),
        ("leech-big", "leechers", json!(3_000_000_000u64)),
        ("leech-sum", "leechers", json!(2_147_483_640)),
        ("snatch-null", "snatches", Value::Null),
        ("snatch-text", "snatches", json!("12")),
        ("files-null", "fileCount", Value::Null),
        ("flag-text", "isFreeleech", json!("1")),
        ("flag-number", "isFreeleech", json!(1)),
        ("flag-null", "isFreeleech", Value::Null),
        ("neutral-text", "isNeutralLeech", json!("true")),
        ("token-null", "canUseToken", Value::Null),
        ("scene-number", "scene", json!(1)),
        ("cue-number", "hasCue", json!(1)),
        ("cat-number", "category", json!(1)),
        ("cat-empty", "category", json!("")),
        ("cat-audio", "category", json!("Audio")),
        ("artists-null", "artists", Value::Null),
        ("extra-object", "extra", json!({"a": [1]})),
        ("missing", "seeders", json!("__missing__")),
        ("time-missing", "time", json!("__missing__")),
        ("keys-upper", "RELEASENAME", json!("__upper__")),
    ];
    for (case, field, value) in torrent_variants {
        let mut gs = few();
        let t = &mut gs[0]["torrents"][0];
        if value == "__missing__" && case == "missing" {
            for k in [
                "seeders",
                "leechers",
                "size",
                "snatches",
                "fileCount",
                "releaseName",
                "media",
                "isFreeleech",
                "canUseToken",
            ] {
                t.as_object_mut().expect("torrent").remove(k);
            }
        } else if value == "__missing__" {
            t.as_object_mut().expect("torrent").remove(field);
        } else if value == "__upper__" {
            let upper: serde_json::Map<String, Value> =
                t.as_object().expect("torrent").iter().map(|(k, v)| (k.to_uppercase(), v.clone())).collect();
            *t = Value::Object(upper);
        } else {
            t[field] = value;
        }
        // Prowlarr builds the title from its parts only without a release name to use.
        if case.starts_with("media-") || case.starts_with("remaster") {
            t["releaseName"] = json!("");
        }
        g.push(variant_group(case, &gs));
    }
    let music_variants: [(&'static str, &'static str, Value); 5] = [
        ("m-format-null", "format", Value::Null),
        ("m-encoding-entity", "encoding", json!("24bit &amp; x")),
        ("m-media-null", "media", Value::Null),
        ("m-media-sd", "media", json!("SD")),
        ("m-rel-year", "releaseName", json!("Some.Album.2022.FLAC")),
    ];
    for (case, field, value) in music_variants {
        let mut gs = vec![groups_full()[2].clone()];
        gs[0]["torrents"][0][field] = value;
        g.push(variant_group(case, &gs));
    }
    let group_variants: [(&'static str, &'static str, Value); 15] = [
        ("gid-text", "groupId", json!("901")),
        ("gid-null", "groupId", Value::Null),
        ("gid-float", "groupId", json!(901.5)),
        ("artist-null", "artist", Value::Null),
        ("artist-number", "artist", json!(7)),
        ("name-null", "groupName", Value::Null),
        ("name-blank", "groupName", json!("  ")),
        ("year-text", "groupYear", json!("2024")),
        ("year-null", "groupYear", Value::Null),
        ("year-float", "groupYear", json!(2024.0)),
        ("max-text", "maxSize", json!("big")),
        ("cover-null", "cover", Value::Null),
        ("tags-text", "tags", json!("drama")),
        ("torrents-null", "torrents", Value::Null),
        ("torrents-empty", "torrents", json!([])),
    ];
    for (case, field, value) in group_variants {
        let mut gs = few();
        gs[0][field] = value;
        g.push(variant_group(case, &gs));
    }
    let single_variants: [(&'static str, &'static str, Value); 12] = [
        ("s-gt-null", "groupTime", Value::Null),
        ("s-gt-number", "groupTime", json!(1_762_900_000)),
        ("s-gt-date", "groupTime", json!("2026-11-10 12:00:00")),
        ("s-gt-text", "groupTime", json!("yesterday")),
        ("s-gt-spaced", "groupTime", json!(" 1762900000 ")),
        ("s-gt-neg", "groupTime", json!("-5")),
        ("s-gt-big", "groupTime", json!("99999999999999")),
        ("s-gt-fraction", "groupTime", json!("1762900000.5")),
        ("s-size-null", "size", Value::Null),
        ("s-seed-text", "seeders", json!("x")),
        ("s-name-null", "groupName", Value::Null),
        ("s-cat-music", "category", json!("Music")),
    ];
    for (case, field, value) in single_variants {
        let mut gs = vec![single(951, 9501, "Single Film", "Movies", 1_762_900_000)];
        gs[0][field] = value;
        g.push(variant_group(case, &gs));
    }
    g
}

fn variant_group(case: &'static str, gs: &[Value]) -> Group {
    Group {
        name: case,
        settings: creds(&[]),
        steps: vec![
            Step::Site { site: site(&few()) },
            Step::Add { force: false },
            Step::Site { site: site(gs) },
            search(case, &[("t", "search")]),
        ],
    }
}

/// The second phase, on the stepped clock: the back-off after each of the site's failures, the
/// answers during it, the search once it ran out.
fn clocked() -> Vec<Group> {
    let q = |case: &'static str| search(case, &[("t", "search"), ("q", "Some Film")]);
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
        group("c-401", failing(401, "application/json", r#"{"status":"failure","error":"bad credentials"}"#, None)),
        group("c-403", failing(403, "text/html", "<html>Forbidden</html>", None)),
        group("c-429", failing(429, "application/json", r#"{"status":"failure","error":"rate limit exceeded"}"#, None)),
        group(
            "c-429-after",
            failing(429, "application/json", r#"{"status":"failure","error":"rate limit exceeded"}"#, Some("120")),
        ),
        group("c-503", failing(503, "application/json", r#"{"status":"failure","error":"down"}"#, None)),
        group(
            "c-login-wrong",
            site_full(login_wrong(), SESSION2, search_route(200, "application/json", &answer(&few())), None),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::{Phase, digest};
    use super::{AJAX, FILES, LOGIN};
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
            "the model changed: `cargo xt compare native secretcinema`"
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

    fn all<'a>(doc: &'a Value, g: &str, kind: &str) -> Vec<&'a Value> {
        let group = doc["groups"]
            .as_array()
            .expect("groups")
            .iter()
            .find(|x| x["name"] == g)
            .unwrap_or_else(|| panic!("no group {g}"));
        group["steps"].as_array().expect("steps").iter().filter(|s| s["step"] == kind).collect()
    }

    /// A request: its method and URI.
    type Ask = (String, String);

    fn upstream(s: &Value) -> Vec<Ask> {
        s["upstream"]
            .as_array()
            .map(|u| {
                u.iter()
                    .map(|x| {
                        (x["method"].as_str().unwrap_or("").to_string(), x["uri"].as_str().unwrap_or("").to_string())
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn items(s: &Value) -> &[Value] {
        s["items"].as_array().map_or(&[], Vec::as_slice)
    }

    fn item(s: &Value, id: i64) -> &Value {
        items(s)
            .iter()
            .find(|i| i["guid"].as_str().is_some_and(|g| g.ends_with(&format!("&torrentid={id}"))))
            .unwrap_or_else(|| panic!("no torrent {id}"))
    }

    fn order(s: &Value) -> Vec<i64> {
        items(s)
            .iter()
            .map(|i| i["guid"].as_str().and_then(|g| g.rsplit('=').next()).and_then(|x| x.parse().ok()).unwrap_or(0))
            .collect()
    }

    /// The requests: `ajax.php?action=browse&order_by=time&order_way=desc`, then `searchstr`
    /// (dots as spaces), `filter_cat[1]` (Movies) or `[2]` (Audio) for those exactly (custom ones
    /// too, subcategories ask nothing), `cataloguenumber` with the IMDb id beside the term, a
    /// music search's `artistname` (not `VA`), `groupname`, `recordlabel` (no year); TV with a
    /// term and books ask as a basic search, TMDb, a movie's year, a TV IMDb id and pages past
    /// the first nothing. The add's session is not kept: the first search is redirected, logs
    /// in (`POST login.php`, the form as given) and asks again; so does a session the site
    /// ended, a `"bad credentials"` answer and a group named `wrong-creds`. Tokens preferred or
    /// required put `useToken=1` on every link, free or not; a refusal is not asked again.
    #[test]
    fn secretcinema_asks_prowlarrs_requests() {
        let doc = golden(Phase::Cases);
        let base = format!("/{AJAX}?action=browse&order_by=time&order_way=desc");
        let one = |q: &str| vec![("GET".to_string(), format!("{base}{q}"))];
        let want: Vec<(&str, &str, Vec<Ask>)> = vec![
            ("modes-a", "q-dots", one("&searchstr=Some+Film+2024")),
            ("modes-a", "q-special", one("&searchstr=Caf%C3%A9++co+%2B1+quoted+a%27b-c+100%25+%E6%97%A5%E6%9C%AC")),
            ("modes-a", "spaces", one("&searchstr=lead++and+++trail")),
            ("modes-b", "movie-q-dots", one("&searchstr=Some+Film+2024")),
            ("modes-b", "movie-imdb", one("&cataloguenumber=tt0111161")),
            ("modes-b", "movie-imdb-q", one("&searchstr=Some+Film&cataloguenumber=tt0111161")),
            ("modes-b", "movie-imdb-bare", one("&cataloguenumber=tt0111161")),
            ("modes-b", "movie-tmdb", vec![]),
            ("modes-b", "movie-year", vec![]),
            (
                "modes-c",
                "music-all",
                one("&searchstr=Live&artistname=Some+%26+Artist&groupname=Some.Album&recordlabel=Lab+el"),
            ),
            ("modes-c", "music-va", one("&groupname=Some+Album")),
            ("modes-c", "music-year", one("")),
            ("modes-d", "tv-q", one("&searchstr=Some+Show+S01E02")),
            ("modes-d", "tv-imdb", vec![]),
            ("modes-d", "book", one("&searchstr=Some+Book")),
            ("cats-a", "movies-hd", vec![]),
            ("cats-a", "audio", one("&filter_cat[2]=1")),
            ("cats-a", "audio-mp3", vec![]),
            ("cats-a", "both", one("&filter_cat[1]=1&filter_cat[2]=1")),
            ("cats-b", "custom-2", one("&filter_cat[2]=1")),
            ("cats-b", "tv", vec![]),
            ("cats-b", "part-mapped", one("&filter_cat[2]=1")),
            ("paging", "limit-offset", vec![]),
            ("paging", "offset-only", vec![]),
        ];
        for (g, case, expected) in want {
            assert_eq!(upstream(step(&doc, g, "search", Some(case))), expected, "{g} {case}");
        }
        let login = ("POST".to_string(), format!("/{LOGIN}"));
        let relogged = |q: &str| vec![one(q)[0].clone(), login.clone(), one(q)[0].clone()];
        assert_eq!(upstream(step(&doc, "cats-b", "search", Some("custom"))), relogged("&filter_cat[1]=1"));
        assert_eq!(
            step(&doc, "modes-a", "search", Some("rss"))["upstream"][1]["body"],
            format!(
                "username={}&password={}&keeplogged=1",
                super::super::greatposterwall::USER,
                super::super::greatposterwall::PASS
            )
        );
        assert_eq!(
            step(&doc, "creds-escape", "add", None)["upstream"][1]["body"],
            "username=+dredgr+user%26%3D%2B%C3%A9+&password=p%40ss+w%26rd%3D%2B%25%3B%C3%A9&keeplogged=1"
        );
        assert_eq!(upstream(step(&doc, "login", "search", Some("second"))), one("&searchstr=Some+Film"));
        for (g, case) in [("login", "renewed"), ("bad-creds-warm", "keyword"), ("wrong-creds-warm", "keyword")] {
            assert_eq!(upstream(step(&doc, g, "search", Some(case))), relogged("&searchstr=Some+Film"), "{g}");
        }
        let file = |q: &str| vec![("GET".to_string(), format!("/{FILES}?action=download&{q}"))];
        let grabs = |g: &str| {
            all(&doc, g, "grab")
                .into_iter()
                .map(|s| (s["status"].as_u64().unwrap_or(0), upstream(s)))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            grabs("token-preferred"),
            [
                (200, file("id=9102&useToken=1")),
                (200, file("id=9101&useToken=1")),
                (500, file("id=9101&useToken=1")),
                (429, vec![])
            ]
        );
        assert_eq!(grabs("token-required"), [(200, file("id=9101&useToken=1")), (500, file("id=9101&useToken=1"))]);
        assert_eq!(grabs("rows"), [(200, file("id=9102")), (200, file("id=9104"))]);
    }

    /// Rows: newest first (ties in the site's order) by a torrent's `time` read as UTC+2 (a
    /// `Z` ignored, an offset first made Prowlarr's local time), a one-row group's `groupTime`
    /// by `CoerceLong` (its digits); every row, no RSS cut, no term filter, the requested
    /// categories kept. Categories by name in any case (none or containing "Select Category":
    /// Movies; an unknown name: left out). Movie titles: the release name decoded and trimmed
    /// when it has a 19xx/20xx year at a boundary, else `Name (Year) Media / Remaster` with
    /// `BDMV` and `SD` replaced; music `Artist - Album (Year) [Format Encoding] [Media]`; ` [Cue]`.
    #[test]
    fn secretcinema_reads_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let rss = step(&doc, "rows", "search", Some("rss"));
        assert_eq!(
            order(rss),
            [
                9102, 9303, 9101, 9104, 9105, 9106, 9107, 9108, 9207, 9206, 9204, 9203, 9202, 9201, 9302, 9301, 9103,
                9506, 9505, 9501, 9502, 9503
            ]
        );
        let titles: Vec<&str> = [9102, 9303, 9106, 9107, 9108, 9206, 9202, 9201, 9301, 9103]
            .iter()
            .map(|&id| item(rss, id)["title"].as_str().unwrap_or(""))
            .collect();
        assert_eq!(
            titles,
            [
                "Some Film (2024) COMPLETE BLURAY / Criterion & Co",
                "Simon & Garfunkel - Café <Live> \"Quoted\" (2022) [FLAC &amp; x 24bit] [Vinyl]",
                "Spaced & Film.2024.720p",
                "Some Film (2024) HD-DVD / Director's Cut",
                "Some.Film.1999.DVD [Cue]",
                "Other Director - SD Gundam & bdmv Story (2023) [x264 MKV] [WEB]",
                "DVDRip Gundam & COMPLETE BLURAY Story (2023) DVD",
                "DVDRip Gundam & COMPLETE BLURAY Story (2023) COMPLETE BLURAY / DVDRip Edition",
                "Simon & Garfunkel - Café <Live> \"Quoted\" (2022) [FLAC Lossless] [CD] [Cue]",
                "Some Film (2024) DVDRip",
            ]
        );
        assert_eq!(
            (item(rss, 9101)["pubDate"].as_str(), item(rss, 9501)["pubDate"].as_str()),
            (Some("Tue, 10 Nov 2026 10:34:56 +0000"), Some("Tue, 11 Nov 2025 22:26:40 +0000"))
        );
        assert_eq!(
            (
                item(rss, 9206)["category"].as_str(),
                item(rss, 9204)["category"].as_str(),
                item(rss, 9503)["category"].as_str()
            ),
            (Some("3000,100002"), Some("2000,100001"), Some("2000,100001"))
        );
        let factors: Vec<(&str, &str)> = [9101, 9102, 9103, 9104, 9302, 9506]
            .iter()
            .map(|&id| {
                (
                    item(rss, id)["attr:downloadvolumefactor"].as_str().unwrap_or(""),
                    item(rss, id)["attr:uploadvolumefactor"].as_str().unwrap_or(""),
                )
            })
            .collect();
        assert_eq!(factors, [("1", "1"), ("0", "1"), ("0", "0"), ("0", "1"), ("1", "1"), ("0", "0")]);
        for (g, case, n) in [
            ("paging", "rss", 80),
            ("paging", "limit-big", 80),
            ("paging", "limit-small", 80),
            ("filter", "none", 22),
            ("token-required", "rss", 22),
            ("cats-a", "movies", 17),
            ("cats-a", "audio", 5),
            ("cats-a", "both", 22),
            ("cat-empty", "cat-empty", 7),
            ("cat-audio", "cat-audio", 7),
            ("s-name-null", "s-name-null", 0),
            ("torrents-empty", "torrents-empty", 0),
        ] {
            assert_eq!(items(step(&doc, g, "search", Some(case))).len(), n, "{g} {case}");
        }
        let one = |g: &str, id: i64| item(step(&doc, g, "search", Some(g)), id).clone();
        let title = |g: &str| one(g, 9101)["title"].as_str().unwrap_or("").to_string();
        for (g, t) in [
            ("rel-number", "2024"),
            ("rel-entities", "A's &amp; B\u{a0}C 2024 A &unknown;"),
            ("rel-entity-year", "Film.2024.x"),
            ("rel-2100", "Some Film (2024) Blu-ray"),
            ("rel-glued", "Some Film (2024) Blu-ray"),
            ("rel-underscore", "Film_2024_1080p"),
            ("rel-blank", "Some Film (2024) Blu-ray"),
            ("media-null", "Some Film (2024)"),
            ("media-sd-lower", "Some Film (2024) DVDRip"),
            ("media-bdmv-dash", "Some Film (2024) COMPLETE BLURAY-Remux"),
            ("media-sdr", "Some Film (2024) SDR"),
            ("media-spaced", "Some Film (2024)   WEB"),
            ("remaster", "Some Film (2024) Blu-ray / Extended & DVDRip Cut"),
            ("remaster-blank", "Some Film (2024) Blu-ray"),
            ("cue-number", "Some.Film.2024.1080p.BluRay.x264-GRP [Cue]"),
        ] {
            assert_eq!(title(g), t, "{g}");
        }
        assert_eq!(
            one("m-media-null", 9301)["title"],
            "Simon & Garfunkel - Café <Live> \"Quoted\" (2022) [FLAC Lossless] [] [Cue]"
        );
        for (g, date) in [
            ("time-z", "Tue, 10 Nov 2026 10:34:56 +0000"),
            ("time-offset", "Tue, 10 Nov 2026 09:34:56 +0000"),
            ("time-date", "Mon, 09 Nov 2026 22:00:00 +0000"),
        ] {
            assert_eq!(one(g, 9101)["pubDate"], date, "{g}");
        }
        for (g, date) in [
            ("s-gt-text", "Thu, 01 Jan 1970 00:00:00 +0000"),
            ("s-gt-neg", "Thu, 01 Jan 1970 00:00:05 +0000"),
            ("s-gt-fraction", "Sun, 22 Aug 2528 08:26:45 +0000"),
        ] {
            assert_eq!(one(g, 9501)["pubDate"], date, "{g}");
        }
        assert_eq!(
            (one("seed-neg", 9101)["attr:seeders"].as_str(), one("seed-neg", 9101)["attr:peers"].as_str()),
            (Some("-3"), Some("1"))
        );
        assert_eq!(one("leech-sum", 9101)["attr:peers"], "-2147483631");
        assert!(one("gid-float", 9101)["guid"].as_str().is_some_and(|g| g.ends_with("?id=901.5&torrentid=9101")));
    }

    /// Failures: a status other than 200 (5xx asked again), a redirect, an answer not of
    /// `application/json` (a charset allowed), JSON Newtonsoft refuses (the wrong kind
    /// for a typed field, no `results`) fail the search and back the indexer off; a status
    /// other than `success` (case kept), no `response` or no rows are no releases. A login
    /// that brings no session refuses the add, `forceSave` too.
    #[test]
    fn secretcinema_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for g in [
            "e400",
            "e401",
            "e403",
            "e429",
            "e500",
            "redirect-login",
            "redirect-other",
            "html",
            "notjson",
            "response-list",
            "results-null",
            "results-missing",
            "list",
            "empty-body",
            "text-plain",
            "no-type",
        ] {
            assert_eq!(
                (
                    step(&doc, g, "search", Some("keyword"))["status"].as_u64(),
                    step(&doc, g, "search", Some("after"))["status"].as_u64()
                ),
                (Some(429), Some(429)),
                "{g}"
            );
        }
        assert_eq!(
            (
                step(&doc, "bom", "search", Some("keyword"))["status"].as_u64(),
                step(&doc, "bom", "search", Some("after"))["status"].as_u64()
            ),
            (Some(200), Some(200)),
            "bom: skipped on 3.1"
        );
        for g in [
            "failure",
            "bad-creds-200",
            "failure-rows",
            "status-upper",
            "status-missing",
            "response-null",
            "results-empty",
            "object",
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), items(s).len()), (Some(200), 0), "{g}");
        }
        for g in ["trailing-comma", "comment", "charset", "pages-text"] {
            assert_eq!(items(step(&doc, g, "search", Some("keyword"))).len(), 8, "{g}");
        }
        for case in [
            "id-big",
            "time-null",
            "time-text",
            "time-number",
            "time-zero",
            "time-empty",
            "size-float",
            "size-null",
            "seed-null",
            "seed-float",
            "leech-big",
            "flag-text",
            "missing",
            "time-missing",
            "gid-null",
            "max-text",
            "tags-text",
            "torrents-null",
            "s-gt-null",
            "s-gt-date",
            "s-gt-big",
            "s-size-null",
            "s-seed-text",
        ] {
            assert_eq!(step(&doc, case, "search", Some(case))["status"], 429, "{case}");
        }
        for (g, status, after) in [
            ("grab-403", 500, 429),
            ("grab-404", 410, 200),
            ("grab-500", 500, 429),
            ("grab-html", 500, 429),
            ("grab-bad", 500, 429),
            ("grab-magnet", 301, 200),
            ("grab-redirect", 200, 200),
            ("grab-login", 500, 429),
        ] {
            assert_eq!(
                (
                    step(&doc, g, "grab", None)["status"].as_u64(),
                    step(&doc, g, "search", Some("after"))["status"].as_u64()
                ),
                (Some(status), Some(after)),
                "{g}"
            );
        }
        for g in ["add-none", "add-user-only", "add-blank", "add-none-force"] {
            assert_eq!(
                (step(&doc, g, "add", None)["status"].as_u64(), upstream(step(&doc, g, "add", None)).len()),
                (Some(400), 0),
                "{g}"
            );
        }
        for g in ["login-500", "login-403", "login-429", "login-json", "login-banned"] {
            assert_eq!(step(&doc, g, "force", None)["status"], 400, "{g}");
        }
        assert_eq!(step(&doc, "login-wrong-force", "add", None)["status"], 400);
        let clock = golden(Phase::Clocked);
        for (g, backoff, asks) in [
            ("c-401", 60, 3),
            ("c-403", 60, 1),
            ("c-429", 3600, 1),
            ("c-429-after", 300, 1),
            ("c-503", 60, 3),
            ("c-login-wrong", 60, 3),
        ] {
            let s = step(&clock, g, "search", Some("limited"));
            assert_eq!((s["indexer_status"]["backoff_s"].as_i64(), upstream(s).len()), (Some(backoff), asks), "{g}");
        }
        for (g, asks) in [("c-401", 3), ("c-403", 3), ("c-429", 1), ("c-503", 1)] {
            assert_eq!(
                upstream(step(&clock, g, "search", Some("after"))).len(),
                asks,
                "{g}: a failure the parser sees (401, 403) drops the session, the next search logs in"
            );
        }
    }
}
