//! Orpheus: the model of its site and the case table, the third of the Gazelle base's
//! trackers, Redacted's protocol with three differences. As Prowlarr 2.7.0.5723's `Orpheus.cs`
//! and `Indexers/Definitions/Gazelle/GazelleApi.cs` speak it (read as data, custom-code rule): no
//! login; every request carries the API key as `Authorization: token <key>`; a search is `GET
//! <base>ajax.php?[artistname=..&][groupname=..&][year=..&]action=browse&order_by=time&order_way=desc
//! [&searchstr=..][&filter_cat[n]=1]` (no freeload filter) answering `{"status": "success",
//! "response": {"results": [..]}}`, a music group with its `torrents`, any other category one row
//! a group (`torrentId`, `size`, `category` on the group; its `groupTime` seconds, else a fuzzy
//! time); a file is `ajax.php?action=download&id=<id>[&usetoken=1]` with the same header.
//! `isFreeload` means nothing here. Movie and TV searches ask nothing. No account and no public
//! API page here: Gazelle's usual answers are assumed (a request without a valid key answered
//! `401` with `{"status": "failure", "error": "bad credentials"}`; numbers as numbers, the time
//! `yyyy-MM-dd HH:mm:ss`); the recording shows only what Prowlarr does with them.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "orpheus",
    implementation: "Orpheus",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

/// Fake; the dashes keep them from looking like secrets to the pre-push check.
pub(super) const KEY: &str = "dredgr-ops-key-fake-0001";
pub(super) const KEY2: &str = "dredgr-ops-key-fake-0002";

pub(super) const AJAX: &str = "ajax.php";

/// What the site says on a file asked with a token it cannot spend (one of Prowlarr's four).
pub(super) const NO_TOKENS: &str =
    "<html><body><p>You do not have any freeleech tokens left. Please use the regular DL link.</p></body></html>";

/// The site's answer to a request without a valid key (assumed, see above).
pub(super) const BAD_CREDS: &str = r#"{"status":"failure","error":"bad credentials"}"#;

pub(super) fn key(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("apikey", json!(KEY))];
    s.extend(extra.iter().cloned());
    s
}

/// A music torrent as the API sends it: every field of Prowlarr's `GazelleTorrent` and the
/// site's others.
pub(super) fn torrent(id: u32, media: &str, format: &str, encoding: &str, time: &str) -> Value {
    json!({
        "torrentId": id, "editionId": 1, "artists": [{"id": 1460, "name": "Some Artist", "aliasid": 1460}], "remastered": false, "remasterYear": 0,
        "remasterCatalogueNumber": "", "remasterTitle": "", "media": media, "encoding": encoding, "format": format, "hasLog": false, "logScore": 0,
        "hasCue": false, "scene": false, "vanityHouse": false, "fileCount": 12, "time": time, "size": 345_678_000u64 + u64::from(id), "snatches": 140,
        "seeders": 25, "leechers": 4, "isFreeleech": false, "isNeutralLeech": false, "isFreeload": false, "isPersonalFreeleech": false, "canUseToken": true,
    })
}

pub(super) fn group(id: u32, artist: &str, name: &str, year: u32, release: &str, torrents: Vec<Value>) -> Value {
    json!({
        "groupId": id, "groupName": name, "artist": artist, "cover": format!("https://img.test/cover/{id}.jpg"), "tags": ["rock", "indie"],
        "bookmarked": false, "vanityHouse": false, "groupYear": year, "releaseType": release, "groupTime": "1731240000", "maxSize": 345_678_999u64,
        "totalSnatched": 300, "totalSeeders": 50, "totalLeechers": 8, "torrents": torrents,
    })
}

/// A group of another category (one torrent, its fields on the group) as the API sends it.
pub(super) fn single(group_id: u32, id: u32, name: &str, category: &str, time: u64) -> Value {
    json!({
        "groupId": group_id, "groupName": name, "torrentId": id, "tags": ["apps.windows"], "category": category, "fileCount": 3,
        "groupTime": time.to_string(), "size": 123_456_000u64 + u64::from(id), "snatches": 10, "seeders": 5, "leechers": 1,
        "isFreeleech": false, "isNeutralLeech": false, "isFreeload": false, "isPersonalFreeleech": false, "canUseToken": true,
    })
}

/// The groups of the `rows` group, in the site's order (not by date): every flag of a title
/// (release type, remaster, log, cue), every free flag, tokens, names with entities, two
/// torrents of one time, and each other category.
pub(super) fn groups_full() -> Vec<Value> {
    let mut a = vec![
        torrent(9101, "CD", "FLAC", "Lossless", "2026-11-10 12:34:56"),
        torrent(9102, "WEB", "FLAC", "24bit Lossless", "2026-11-12 08:00:00"),
        torrent(9103, "CD", "MP3", "320", "2026-11-01 00:00:00"),
        torrent(9104, "Vinyl", "MP3", "V0 (VBR)", "2026-11-10 12:34:56"),
    ];
    let mut b = vec![
        torrent(9201, "CD", "FLAC", "Lossless", "2026-11-05 10:00:00"),
        torrent(9202, "WEB", "AAC", "256", "2026-11-06 11:00:00"),
        torrent(9203, "SACD", "DSD", "DSD64", "2026-11-07 12:00:00"),
    ];
    let mut c = vec![
        torrent(9301, "CD", "FLAC", "Lossless", "2026-11-03 15:00:00"),
        torrent(9302, "WEB", "MP3", "320", "2026-11-04 16:00:00"),
        torrent(9303, "WEB", "MP3", "V0 (VBR)", "2026-11-11 18:00:00"),
        torrent(9304, "WEB", "FLAC", "Lossless", "2026-11-11 19:00:00"),
        torrent(9305, "WEB", "FLAC", "24bit Lossless", "2026-11-11 20:00:00"),
        torrent(9306, "Cassette", "MP3", "192", "2026-11-11 21:00:00"),
    ];
    a[0]["hasLog"] = json!(true);
    a[0]["logScore"] = json!(100);
    a[0]["hasCue"] = json!(true);
    a[2]["hasLog"] = json!(true);
    a[2]["logScore"] = json!(-30);
    b[0]["remastered"] = json!(true);
    b[0]["remasterTitle"] = json!("Deluxe Edition");
    b[0]["remasterYear"] = json!(2015);
    b[1]["remasterTitle"] = json!("  Spaced &amp; Remaster ");
    b[2]["remasterYear"] = json!(1999);
    a[1]["isFreeleech"] = json!(true);
    a[2]["isNeutralLeech"] = json!(true);
    a[3]["isPersonalFreeleech"] = json!(true);
    c[2]["isFreeload"] = json!(true);
    c[3]["isFreeleech"] = json!(true);
    c[3]["isNeutralLeech"] = json!(true);
    b[0]["canUseToken"] = json!(false);
    b[1]["canUseToken"] = json!(false);
    b[1]["isFreeleech"] = json!(true);
    a[0]["scene"] = json!(true);
    b[2]["seeders"] = json!(0);
    b[2]["leechers"] = json!(0);
    b[2]["snatches"] = json!(0);
    b[2]["fileCount"] = json!(0);
    c[4]["category"] = json!("E-Books");
    c[5]["category"] = json!("Select Category");
    let mut groups = vec![
        group(901, "Some Artist", "Some Album", 2024, "Album", a),
        group(902, "Other Artist", "Other EP", 2023, "Unknown", b),
        group(903, "Simon &amp; Garfunkel", "Caf&eacute; &lt;Live&gt; &quot;Quoted&quot;", 2022, "Live album", c),
    ];
    groups[2]["groupYear"] = json!("2022");
    groups.push(single(951, 9501, "Some App 1.0 [Win]", "Applications", 1_762_900_000));
    groups.push(single(952, 9502, "Some Book &amp; More", "E-Books", 1_762_800_000));
    groups.push(single(953, 9503, "Some Audiobook", "Audiobooks", 1_762_700_000));
    groups.push(single(954, 9504, "Some Course", "E-Learning Videos", 1_762_600_000));
    groups.push(single(955, 9505, "Some Comedy", "Comedy", 1_762_500_000));
    groups.push(single(956, 9506, "Some Comic", "Comics", 1_762_400_000));
    let mut free = single(957, 9507, "Free App", "Applications", 1_762_950_000);
    free["isFreeleech"] = json!(true);
    groups.push(free);
    let mut neutral = single(958, 9508, "Neutral App", "applications", 1_762_960_000);
    neutral["isNeutralLeech"] = json!(true);
    neutral["canUseToken"] = json!(false);
    groups.push(neutral);
    groups.push(single(959, 9509, "Unknown Kind", "Podcasts", 1_762_970_000));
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

pub(super) fn answer(groups: &[Value]) -> String {
    json!({"status": "success", "response": {"currentPage": 1, "pages": 1, "results": groups}}).to_string()
}

pub(super) fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": AJAX, "status": status, "content_type": content_type, "body": body, "needs_session": true})
}

fn file_route(id: u64, token: bool, route: &Value) -> Value {
    let mut r = route.clone();
    r["method"] = json!("GET");
    r["path"] = json!(AJAX);
    r["query"] = json!(format!("action=download&id={id}{}", if token { "&usetoken=1" } else { "" }));
    r["needs_session"] = json!(true);
    r
}

fn file_ok() -> Value {
    json!({"status": 200, "content_type": "application/x-bittorrent", "body": TORRENT})
}

pub(super) fn site_full(key: &str, gs: &[Value], search: Value, files: Vec<Value>) -> Value {
    let mut routes = files;
    routes.push(json!({"method": "GET", "path": "login.php", "status": 200, "content_type": "text/html; charset=UTF-8", "body": "<html><body><form action=\"login.php\" method=\"post\"></form></body></html>"}));
    for id in ids(gs) {
        routes.push(file_route(id, false, &file_ok()));
        routes.push(file_route(id, true, &file_ok()));
    }
    routes.push(search);
    json!({"kind": "json", "total": 0, "routes": routes,
        "session": {"cookie": "ops_unused=1", "header": ["authorization", format!("token {key}")],
            "logged_out": {"status": 401, "content_type": "application/json", "body": BAD_CREDS}}})
}

pub(super) fn site_with(search: Value) -> Value {
    site_full(KEY, &few(), search, Vec::new())
}

pub(super) fn site(groups: &[Value]) -> Value {
    site_full(KEY, groups, search_route(200, "application/json", &answer(groups)), Vec::new())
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
                    "WEB",
                    "FLAC",
                    "Lossless",
                    &format!("2026-11-{:02} {:02}:{:02}:00", 1 + i / 60, (i % 60) / 3, (i * 2 + k) % 60),
                )
            };
            group(1000 + i, "Many Artist", &format!("Many Album {i}"), 2024, "Album", vec![t(0), t(1)])
        })
        .collect()
}

fn groups() -> Vec<Group> {
    let mut g = vec![
        // Split so they run at once: Prowlarr waits 3 s between an indexer's requests.
        Group {
            name: "modes-a",
            settings: key(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Caps,
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "Some Album")]),
                search("q-dots", &[("t", "search"), ("q", "Some.Album.2024")]),
                search("q-special", &[("t", "search"), ("q", "Café & co +1 \"quoted\" a’b–c 100% 日本")]),
                search("spaces", &[("t", "search"), ("q", "  lead  and   trail  ")]),
                search("short", &[("t", "search"), ("q", "a")]),
            ],
        },
        Group {
            name: "modes-b",
            settings: key(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("music-rss", &[("t", "music")]),
                search("music-q", &[("t", "music"), ("q", "Some Album")]),
                search("music-artist", &[("t", "music"), ("artist", "Some Artist")]),
                search("music-album", &[("t", "music"), ("album", "Some Album")]),
                search(
                    "music-all",
                    &[("t", "music"), ("artist", "Some Artist"), ("album", "Some Album"), ("year", "2024")],
                ),
                search("music-va", &[("t", "music"), ("artist", "VA"), ("album", "Some Album")]),
                search("music-va-lower", &[("t", "music"), ("artist", "va")]),
                search("music-artist-q", &[("t", "music"), ("q", "Live"), ("artist", "Some & Artist")]),
                search("music-year", &[("t", "music"), ("year", "2024")]),
            ],
        },
        Group {
            name: "modes-c",
            settings: key(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("book-rss", &[("t", "book")]),
                search("book-q", &[("t", "book"), ("q", "Some Book")]),
                search("book-author", &[("t", "book"), ("author", "Some Author")]),
                search("movie-q", &[("t", "movie"), ("q", "Some Film")]),
                search("movie-rss", &[("t", "movie")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "Some Show")]),
                search("music-dots", &[("t", "music"), ("q", "Some.Album: 2024!"), ("artist", "A.B.")]),
            ],
        },
        Group {
            name: "cats-a",
            settings: key(&[]),
            steps: vec![
                Step::Site { site: site(&groups_full()) },
                Step::Add { force: false },
                search("audio", &[("t", "search"), ("cat", "3000")]),
                search("audiobook", &[("t", "search"), ("cat", "3030")]),
                search("pc", &[("t", "search"), ("cat", "4000")]),
                search("books", &[("t", "search"), ("cat", "7000")]),
                search("ebook-comics", &[("t", "search"), ("cat", "7020,7030")]),
            ],
        },
        Group {
            name: "cats-b",
            settings: key(&[]),
            steps: vec![
                Step::Site { site: site(&groups_full()) },
                Step::Add { force: false },
                search("other", &[("t", "search"), ("cat", "8000")]),
                search("custom", &[("t", "search"), ("cat", "100001,100006")]),
                search("unmapped", &[("t", "search"), ("cat", "2000")]),
                search("part-mapped", &[("t", "search"), ("cat", "3000,5000")]),
                search("music-cat", &[("t", "music"), ("q", "Some Album"), ("cat", "3010")]),
            ],
        },
        Group {
            name: "paging",
            settings: key(&[]),
            steps: vec![
                Step::Site { site: site(&many(40)) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("music-rss", &[("t", "music")]),
                search("keyword", &[("t", "search"), ("q", "Many Album")]),
                search("limit-offset", &[("t", "search"), ("q", "Many Album"), ("limit", "20"), ("offset", "40")]),
                search("offset-only", &[("t", "search"), ("q", "Many Album"), ("offset", "50")]),
                search("limit-small", &[("t", "search"), ("q", "Many Album"), ("limit", "2")]),
                search("limit-big", &[("t", "search"), ("limit", "500")]),
            ],
        },
        Group {
            name: "rows",
            settings: key(&[]),
            steps: vec![
                Step::Site { site: site(&groups_full()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                Step::Grab { item: 3 },
                search("music", &[("t", "music"), ("q", "Some Album")]),
            ],
        },
        Group {
            name: "filter",
            settings: key(&[]),
            steps: vec![
                Step::Site { site: site(&groups_full()) },
                Step::Add { force: false },
                search("none", &[("t", "search"), ("q", "zzz")]),
                search("music", &[("t", "music"), ("q", "zzz")]),
                search("music-artist", &[("t", "music"), ("artist", "zzz")]),
            ],
        },
        Group {
            name: "token-preferred",
            settings: key(&[("useFreeleechToken", json!(1))]),
            steps: vec![
                Step::Site { site: site(&groups_full()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                Step::Grab { item: 1 },
                search("after", &[("t", "search"), ("q", "Some Album")]),
            ],
        },
        Group {
            name: "token-required",
            settings: key(&[("useFreeleechToken", json!(2))]),
            steps: vec![
                Step::Site { site: site(&groups_full()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 1 },
                Step::Site { site: tokens_refused(&groups_full(), NO_TOKENS) },
                Step::Grab { item: 1 },
                search("after", &[("t", "search"), ("q", "Some Album")]),
            ],
        },
        Group {
            name: "key",
            settings: key(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Stored,
                search("rss", &[("t", "search")]),
                Step::Site {
                    site: site_full(KEY2, &few(), search_route(200, "application/json", &answer(&few())), Vec::new()),
                },
                search("revoked", &[("t", "search"), ("q", "Some Album")]),
                Step::Grab { item: 0 },
                Step::Test,
            ],
        },
        Group {
            name: "key-spaces",
            settings: vec![("apikey", json!(format!("  {KEY} ")))],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "key-wrong",
            settings: key(&[]),
            steps: vec![
                Step::Site {
                    site: site_full(KEY2, &few(), search_route(200, "application/json", &answer(&few())), Vec::new()),
                },
                Step::Add { force: false },
                Step::Site { site: site(&few()) },
                Step::Retry,
                search("after", &[("t", "search"), ("q", "Some Album")]),
            ],
        },
        Group {
            name: "key-wrong-force",
            settings: key(&[]),
            steps: vec![
                Step::Site {
                    site: site_full(KEY2, &few(), search_route(200, "application/json", &answer(&few())), Vec::new()),
                },
                Step::Add { force: true },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "add-empty",
            settings: key(&[]),
            steps: vec![Step::Site { site: site(&[]) }, Step::Add { force: false }],
        },
        Group {
            name: "bad-creds",
            settings: key(&[]),
            steps: vec![
                Step::Site { site: site_with(search_route(200, "application/json", BAD_CREDS)) },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("rss", &[("t", "search")]),
            ],
        },
    ];
    // A group each: Prowlarr backs an indexer off after a failed grab.
    for (name, refusal) in [
        ("token-none-left", NO_TOKENS),
        ("token-cannot", "<html><body>You cannot use tokens here.</body></html>"),
        ("token-other-page", "<html><body>Your request is broken.</body></html>"),
    ] {
        g.push(Group {
            name,
            settings: key(&[("useFreeleechToken", json!(1))]),
            steps: vec![
                Step::Site { site: site(&groups_full()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Site { site: tokens_refused(&groups_full(), refusal) },
                Step::Grab { item: 1 },
                search("after", &[("t", "search"), ("q", "Some Album")]),
            ],
        });
    }
    for (name, settings, force) in [
        ("add-none", Vec::new(), false),
        ("add-blank", vec![("apikey", json!("  "))], false),
        ("add-none-force", Vec::new(), true),
    ] {
        g.push(Group { name, settings, steps: vec![Step::Site { site: site(&few()) }, Step::Add { force }] });
    }
    let files: [(&'static str, Value); 9] = [
        ("grab-401", json!({"status": 401, "content_type": "application/json", "body": BAD_CREDS})),
        ("grab-403", json!({"status": 403, "content_type": "text/html", "body": "<html>Forbidden</html>"})),
        ("grab-404", json!({"status": 404, "content_type": "text/html", "body": "<html>Not found</html>"})),
        ("grab-500", json!({"status": 500, "content_type": "text/html", "body": "<html>Error</html>"})),
        ("grab-html", json!({"status": 200, "content_type": "text/html; charset=utf-8", "body": "<html>login</html>"})),
        (
            "grab-json",
            json!({"status": 200, "content_type": "application/json", "body": r#"{"status":"failure","error":"bad id parameter"}"#}),
        ),
        ("grab-bad", json!({"status": 200, "content_type": "application/x-bittorrent", "body": BAD_TORRENT})),
        (
            "grab-magnet",
            json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "magnet:?xt=urn:btih:0000000000000000000000000000000000000077&dn=x"]], "body": ""}),
        ),
        (
            "grab-redirect",
            json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "{BASE}files/moved.torrent"]], "body": ""}),
        ),
    ];
    let newest_free_torrent = 9102;
    for (name, route) in files {
        let mut s = site_full(
            KEY,
            &few(),
            search_route(200, "application/json", &answer(&few())),
            vec![file_route(newest_free_torrent, false, &route)],
        );
        if name == "grab-redirect" {
            s["routes"].as_array_mut().expect("routes").insert(0, json!({"path": "files/moved.torrent", "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
        }
        g.push(Group {
            name,
            settings: key(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Site { site: s },
                Step::Grab { item: 0 },
                Step::Site { site: site(&few()) },
                search("after", &[("t", "search"), ("q", "Some Album")]),
            ],
        });
    }
    let ok = |body: String| search_route(200, "application/json", &body);
    let one = || serde_json::to_string(&few()[0]).expect("JSON");
    let redirect = |to: &str| json!({"method": "GET", "path": AJAX, "status": 302, "content_type": "text/html", "headers": [["Location", to]], "body": "", "needs_session": true});
    let failing: [(&'static str, Value); 32] = [
        ("e400", search_route(400, "application/json", r#"{"status":"failure","error":"bad parameters"}"#)),
        ("e401", search_route(401, "application/json", BAD_CREDS)),
        ("e403", search_route(403, "text/html", "<html>Forbidden</html>")),
        ("e404", search_route(404, "text/html", "<html>Not found</html>")),
        ("e429", search_route(429, "application/json", r#"{"status":"failure","error":"rate limit exceeded"}"#)),
        ("e500", search_route(500, "text/html", "<html>Server Error</html>")),
        ("e503", search_route(503, "application/json", r#"{"status":"failure","error":"down"}"#)),
        ("redirect-login", redirect("login.php")),
        ("redirect-other", redirect("{BASE}ajax.php?action=browse&page=2")),
        ("html", search_route(200, "text/html; charset=utf-8", "<html>maintenance</html>")),
        ("notjson", ok("{\"status\": \"success\", ".into())),
        ("failure", ok(r#"{"status":"failure","error":"bad parameters"}"#.into())),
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
        ("type-upper", search_route(200, "Application/JSON", &answer(&few()))),
        ("no-type", search_route(200, "", &answer(&few()))),
        ("bom", ok(format!("\u{feff}{}", answer(&few())))),
        ("dup-keys", ok(format!(r#"{{"status":"failure","status":"success","response":{{"results":[{}]}}}}"#, one()))),
    ];
    for (name, route) in failing {
        g.push(Group {
            name,
            settings: key(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site_with(route) },
                search("keyword", &[("t", "search"), ("q", "Some Album")]),
                Step::Site { site: site(&few()) },
                search("after", &[("t", "search"), ("q", "Some Album")]),
            ],
        });
    }
    // A group each: Prowlarr backs an indexer off after a failure.
    let torrent_variants: [(&'static str, &'static str, Value); 51] = [
        ("id-text", "torrentId", json!("9101")),
        ("id-null", "torrentId", Value::Null),
        ("id-neg", "torrentId", json!(-1)),
        ("id-big", "torrentId", json!(4_000_000_000u64)),
        ("time-null", "time", Value::Null),
        ("time-text", "time", json!("yesterday")),
        ("time-iso", "time", json!("2026-11-10T12:34:56")),
        ("time-z", "time", json!("2026-11-10T12:34:56Z")),
        ("time-offset", "time", json!("2026-11-10 12:34:56 +01:00")),
        ("time-date", "time", json!("2026-11-10")),
        ("time-number", "time", json!(1_762_770_000)),
        ("time-fraction", "time", json!("2026-11-10 12:34:56.789")),
        ("time-zero", "time", json!("0000-00-00 00:00:00")),
        ("size-text", "size", json!("1234")),
        ("size-neg", "size", json!(-5)),
        ("size-float", "size", json!(5.5)),
        ("size-null", "size", Value::Null),
        ("size-big", "size", json!(9_000_000_000_000_000_000u64)),
        ("size-spaced", "size", json!(" 1234")),
        ("seed-neg", "seeders", json!(-3)),
        ("seed-text", "seeders", json!("30")),
        ("seed-null", "seeders", Value::Null),
        ("seed-float", "seeders", json!(3.0)),
        ("leech-big", "leechers", json!(3_000_000_000u64)),
        ("leech-sum", "leechers", json!(2_147_483_640)),
        ("leech-null", "leechers", Value::Null),
        ("snatch-null", "snatches", Value::Null),
        ("snatch-text", "snatches", json!("7")),
        ("files-null", "fileCount", Value::Null),
        ("files-text", "fileCount", json!("5")),
        ("flag-text", "isFreeleech", json!("1")),
        ("flag-number", "isFreeleech", json!(1)),
        ("flag-null", "isFreeleech", Value::Null),
        ("neutral-text", "isNeutralLeech", json!("true")),
        ("freeload-flag", "isFreeload", json!(true)),
        ("token-null", "canUseToken", Value::Null),
        ("scene-number", "scene", json!(1)),
        ("log-score-null", "logScore", Value::Null),
        ("log-score-text", "logScore", json!("99")),
        ("remaster-null", "remasterYear", Value::Null),
        ("remaster-title-year", "remasterTitle", json!("Japan")),
        ("media-null", "media", Value::Null),
        ("format-null", "format", Value::Null),
        ("encoding-entities", "encoding", json!("24bit &amp; Lossless")),
        ("artists-null", "artists", Value::Null),
        ("artists-text", "artists", json!("Some Artist")),
        ("cat-unknown", "category", json!("Podcasts")),
        ("extra-object", "extra", json!({"a": [1]})),
        ("missing", "seeders", json!("__missing__")),
        ("time-missing", "time", json!("__missing__")),
        ("keys-upper", "TIME", json!("__upper__")),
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
                "hasLog",
                "logScore",
                "isFreeleech",
                "canUseToken",
                "media",
                "format",
                "encoding",
                "remasterTitle",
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
        g.push(variant_group(case, &gs));
    }
    let group_variants: [(&'static str, &'static str, Value); 19] = [
        ("gid-text", "groupId", json!("901")),
        ("gid-null", "groupId", Value::Null),
        ("gid-float", "groupId", json!(901.5)),
        ("year-text", "groupYear", json!("2024")),
        ("year-null", "groupYear", Value::Null),
        ("year-zero", "groupYear", json!(0)),
        ("year-float", "groupYear", json!(2024.0)),
        ("year-spaced", "groupYear", json!(" 2024")),
        ("artist-null", "artist", Value::Null),
        ("artist-empty", "artist", json!("")),
        ("name-null", "groupName", Value::Null),
        ("name-entities", "groupName", json!("A&#39;s &amp;amp; B&nbsp;C &#x41; &unknown;")),
        ("release-null", "releaseType", Value::Null),
        ("release-number", "releaseType", json!(1)),
        ("release-blank", "releaseType", json!("  ")),
        ("tags-null", "tags", Value::Null),
        ("max-text", "maxSize", json!("big")),
        ("torrents-null", "torrents", Value::Null),
        ("torrents-empty", "torrents", json!([])),
    ];
    for (case, field, value) in group_variants {
        let mut gs = few();
        gs[0][field] = value;
        g.push(variant_group(case, &gs));
    }
    let single_variants: [(&'static str, &'static str, Value); 37] = [
        ("nm-id-null", "torrentId", Value::Null),
        ("nm-id-missing", "torrentId", json!("__missing__")),
        ("nm-gid-null", "groupId", Value::Null),
        ("nm-size-null", "size", Value::Null),
        ("nm-size-text", "size", json!("1234")),
        ("nm-seed-null", "seeders", Value::Null),
        ("nm-leech-null", "leechers", Value::Null),
        ("nm-time-null", "groupTime", Value::Null),
        ("nm-time-text", "groupTime", json!("yesterday")),
        ("nm-time-number", "groupTime", json!(1_762_900_000)),
        ("nm-time-date", "groupTime", json!("2026-11-10 12:34:56")),
        ("nm-time-ms", "groupTime", json!("1762900000000")),
        // Not seconds: Orpheus reads it as a fuzzy time (Redacted as 1970).
        ("nm-time-ago", "groupTime", json!("2 hours ago")),
        ("nm-time-now", "groupTime", json!("now")),
        ("nm-time-today", "groupTime", json!("Today 12:00")),
        ("nm-time-iso", "groupTime", json!("2026-11-10T12:34:56Z")),
        ("nm-time-offset", "groupTime", json!("2026-11-10 12:34:56 +01:00")),
        ("nm-time-day", "groupTime", json!("10 Nov 2026")),
        ("nm-time-zone", "groupTime", json!("2026-11-10 12:34:56 +05:00")),
        ("nm-time-t", "groupTime", json!("2026-11-10T12:34:56")),
        ("nm-time-yesterday", "groupTime", json!("Yesterday 12:00")),
        ("nm-time-hour", "groupTime", json!("1 hour ago")),
        ("nm-time-us", "groupTime", json!("11/10/2026 12:34")),
        ("nm-time-empty", "groupTime", json!("")),
        ("nm-time-spaced", "groupTime", json!(" 1762900000 ")),
        ("nm-time-plus", "groupTime", json!("+1762900000")),
        ("nm-time-neg", "groupTime", json!("-86400")),
        ("nm-time-fraction", "groupTime", json!("1762900000.5")),
        ("nm-time-max", "groupTime", json!("253402300799")),
        ("nm-time-over", "groupTime", json!("253402300800")),
        ("nm-cat-null", "category", Value::Null),
        ("nm-cat-select", "category", json!("--Select Category--")),
        ("nm-cat-number", "category", json!(2)),
        ("nm-cat-spaced", "category", json!(" Comics ")),
        ("nm-name-null", "groupName", Value::Null),
        ("nm-name-entities", "groupName", json!("App &amp;amp; &lt;b&gt;")),
        ("nm-free", "isFreeload", json!(true)),
    ];
    for (case, field, value) in single_variants {
        let mut gs = few();
        let mut s = single(951, 9501, "Some App 1.0 [Win]", "Applications", 1_762_900_000);
        if value == "__missing__" {
            s.as_object_mut().expect("group").remove(field);
        } else {
            s[field] = value;
        }
        gs.insert(0, s);
        g.push(variant_group(case, &gs));
    }
    g
}

fn variant_group(case: &'static str, gs: &[Value]) -> Group {
    Group {
        name: case,
        settings: key(&[]),
        steps: vec![
            Step::Site { site: site(&few()) },
            Step::Add { force: false },
            Step::Site { site: site(gs) },
            search(case, &[("t", "search")]),
        ],
    }
}

fn tokens_refused(gs: &[Value], refusal: &str) -> Value {
    let refused = json!({"status": 200, "content_type": "text/html; charset=utf-8", "body": refusal});
    site_full(
        KEY,
        gs,
        search_route(200, "application/json", &answer(gs)),
        ids(gs).into_iter().map(|id| file_route(id, true, &refused)).collect(),
    )
}

/// The second phase, on the stepped clock: the back-off after each of the site's failures, the
/// answers during it, the search once it ran out.
fn clocked() -> Vec<Group> {
    let q = |case: &'static str| search(case, &[("t", "search"), ("q", "Some Album")]);
    let failing = |status: u16, content_type: &str, body: &str, retry_after: Option<&str>| {
        let mut r = search_route(status, content_type, body);
        if let Some(after) = retry_after {
            r["headers"] = json!([["Retry-After", after]]);
        }
        site_with(r)
    };
    let group = |name: &'static str, failing: Value| Group {
        name,
        settings: key(&[]),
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
        group("c-401", failing(401, "application/json", BAD_CREDS, None)),
        group("c-403", failing(403, "text/html", "<html>Forbidden</html>", None)),
        group("c-429", failing(429, "application/json", r#"{"status":"failure","error":"rate limit exceeded"}"#, None)),
        group(
            "c-429-after",
            failing(429, "application/json", r#"{"status":"failure","error":"rate limit exceeded"}"#, Some("120")),
        ),
        group("c-503", failing(503, "application/json", r#"{"status":"failure","error":"down"}"#, None)),
        group(
            "c-key-revoked",
            site_full(KEY2, &few(), search_route(200, "application/json", &answer(&few())), Vec::new()),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::{Phase, digest};
    use super::{AJAX, KEY};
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
            "the model changed: `cargo xt compare native orpheus`"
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

    fn order(s: &Value) -> Vec<i64> {
        items(s)
            .iter()
            .map(|i| {
                i["guid"].as_str().and_then(|g| g.rsplit('=').next()).and_then(|x| x.parse().ok()).unwrap_or(i64::MIN)
            })
            .collect()
    }

    fn item(s: &Value, id: i64) -> &Value {
        items(s)
            .iter()
            .find(|i| i["guid"].as_str().is_some_and(|g| g.ends_with(&format!("&torrentid={id}"))))
            .unwrap_or_else(|| panic!("no torrent {id}"))
    }

    /// The requests: `ajax.php?` with a music search's `artistname` (not `VA`, case kept),
    /// `groupname` and `year` first, then `action=browse&order_by=time&order_way=desc`,
    /// `searchstr` (the term sanitized, dots kept), each requested category's `filter_cat[n]=1`
    /// (a parent asks its children); movie and TV searches, a book's author and
    /// categories the site lacks ask nothing; no page. Every request, files too, carries the
    /// key trimmed as `Authorization: token <key>`; tokens only on a torrent that can use one and
    /// is not free.
    #[test]
    fn orpheus_asks_prowlarrs_requests() {
        let doc = golden(Phase::Cases);
        let base = "action=browse&order_by=time&order_way=desc";
        let one = |q: &str| vec![("GET".to_string(), format!("/{AJAX}?{q}"))];
        let want: Vec<(&str, &str, Vec<Ask>)> = vec![
            ("modes-a", "rss", one(base)),
            ("modes-a", "q-dots", one(&format!("{base}&searchstr=Some.Album.2024"))),
            (
                "modes-a",
                "q-special",
                one(&format!("{base}&searchstr=Caf%C3%A9++co+%2B1+quoted+a%27b-c+100%25+%E6%97%A5%E6%9C%AC")),
            ),
            ("modes-a", "spaces", one(&format!("{base}&searchstr=lead++and+++trail"))),
            ("modes-b", "music-all", one(&format!("artistname=Some+Artist&groupname=Some+Album&year=2024&{base}"))),
            ("modes-b", "music-va", one(&format!("groupname=Some+Album&{base}"))),
            ("modes-b", "music-va-lower", one(&format!("artistname=va&{base}"))),
            ("modes-b", "music-artist-q", one(&format!("artistname=Some+%26+Artist&{base}&searchstr=Live"))),
            ("modes-c", "book-q", one(&format!("{base}&searchstr=Some+Book"))),
            ("modes-c", "book-author", vec![]),
            ("modes-c", "movie-q", vec![]),
            ("modes-c", "tv-q", vec![]),
            ("modes-c", "music-dots", one(&format!("artistname=A.B.&{base}&searchstr=Some.Album+2024"))),
            ("cats-a", "audio", one(&format!("{base}&filter_cat[1]=1&filter_cat[4]=1"))),
            ("cats-a", "books", one(&format!("{base}&filter_cat[3]=1&filter_cat[7]=1"))),
            ("cats-b", "other", one(&format!("{base}&filter_cat[5]=1&filter_cat[6]=1"))),
            ("cats-b", "custom", one(&format!("{base}&filter_cat[1]=1&filter_cat[6]=1"))),
            ("cats-b", "unmapped", vec![]),
            ("cats-b", "music-cat", vec![]),
            ("paging", "limit-offset", vec![]),
        ];
        for (g, case, expected) in want {
            assert_eq!(upstream(step(&doc, g, "search", Some(case))), expected, "{g} {case}");
        }
        for g in ["modes-a", "key-spaces"] {
            assert_eq!(
                step(&doc, g, "search", Some("rss"))["upstream"][0]["headers"],
                serde_json::json!([["accept", "application/json"], ["authorization", format!("token {KEY}")]]),
                "{g}"
            );
        }
        let file = |q: &str| vec![("GET".to_string(), format!("/{AJAX}?action=download&{q}"))];
        let grabs = |g: &str| {
            all(&doc, g, "grab")
                .into_iter()
                .map(|s| (s["status"].as_u64().unwrap_or(0), upstream(s)))
                .collect::<Vec<_>>()
        };
        assert_eq!(grabs("rows"), [(200, file("id=9102")), (200, file("id=9304"))]);
        assert_eq!(grabs("token-preferred"), [(200, file("id=9102")), (200, file("id=9306&usetoken=1"))]);
        assert_eq!(grabs("token-required"), [(200, file("id=9306&usetoken=1")), (500, file("id=9306&usetoken=1"))]);
        for g in ["token-none-left", "token-cannot", "token-other-page"] {
            assert_eq!(
                grabs(g),
                [(500, file("id=9306&usetoken=1"))],
                "{g}: a refused token is never asked again without it"
            );
        }
        let redirect = step(&doc, "grab-redirect", "grab", None);
        assert_eq!(redirect["upstream"][1]["headers"], serde_json::json!([["authorization", format!("token {KEY}")]]));
    }

    /// Rows: newest first by `time` read as UTC (a zone it names read in it; none: shown as
    /// the search's time), a group of another category by `groupTime`'s seconds; ties in the
    /// site's order; an RSS search cut to 50, other searches every row (no limit, no term
    /// filter); the title `Artist - Album (Year) [Release type] [Remaster Year] [Format Encoding
    /// / Media / Log (n%) / Cue]` HTML-decoded once; categories by the torrent's `category`
    /// name (none or "Select Category": Music), an unknown one left out; requested categories
    /// filtered locally; free, neutral and personal give 0, neutral uploads 0 (freeload: nothing).
    #[test]
    fn orpheus_reads_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let rss = step(&doc, "rows", "search", Some("rss"));
        assert_eq!(
            order(rss),
            [
                9102, 9306, 9305, 9304, 9303, 9101, 9104, 9203, 9202, 9201, 9302, 9301, 9103, 9508, 9507, 9501, 9502,
                9503, 9504, 9505, 9506
            ]
        );
        let titles: Vec<&str> = [9101, 9103, 9201, 9202, 9203, 9306, 9502]
            .iter()
            .map(|&id| item(rss, id)["title"].as_str().unwrap_or(""))
            .collect();
        assert_eq!(
            titles,
            [
                "Some Artist - Some Album (2024) [Album] [FLAC Lossless / CD / Log (100%) / Cue]",
                "Some Artist - Some Album (2024) [Album] [MP3 320 / CD / Log (-30%)]",
                "Other Artist - Other EP (2023) [Deluxe Edition 2015] [FLAC Lossless / CD]",
                "Other Artist - Other EP (2023) [Spaced & Remaster  0] [AAC 256 / WEB]",
                "Other Artist - Other EP (2023) [DSD DSD64 / SACD]",
                "Simon & Garfunkel - Café <Live> \"Quoted\" (2022) [Live album] [MP3 192 / Cassette]",
                "Some Book & More",
            ]
        );
        let cats: Vec<&str> = [9101, 9305, 9306, 9501, 9502, 9503, 9504, 9505, 9506, 9508]
            .iter()
            .map(|&id| item(rss, id)["category"].as_str().unwrap_or(""))
            .collect();
        assert_eq!(
            cats,
            [
                "3000,100001",
                "7020,100003",
                "3000,100001",
                "4000,100002",
                "7020,100003",
                "3030,100004",
                "8000,100005",
                "8000,100006",
                "7030,100007",
                "4000,100002"
            ]
        );
        let factors: Vec<(&str, &str)> = [9101, 9102, 9103, 9104, 9303, 9304, 9202, 9507, 9508]
            .iter()
            .map(|&id| {
                (
                    item(rss, id)["attr:downloadvolumefactor"].as_str().unwrap_or(""),
                    item(rss, id)["attr:uploadvolumefactor"].as_str().unwrap_or(""),
                )
            })
            .collect();
        assert_eq!(
            factors,
            [
                ("1", "1"),
                ("0", "1"),
                ("0", "0"),
                ("0", "1"),
                ("1", "1"),
                ("0", "0"),
                ("0", "1"),
                ("0", "1"),
                ("0", "0")
            ],
            "9303 is freeload: nothing to Orpheus"
        );
        assert_eq!(
            (item(rss, 9101)["pubDate"].as_str(), item(rss, 9501)["pubDate"].as_str()),
            (Some("Tue, 10 Nov 2026 12:34:56 +0000"), Some("Tue, 11 Nov 2025 22:26:40 +0000"))
        );
        assert_eq!(
            (
                item(rss, 9101)["attr:artist"].as_str(),
                item(rss, 9101)["attr:album"].as_str(),
                item(rss, 9101)["attr:year"].as_str(),
                item(rss, 9101)["attr:tag"].as_str()
            ),
            (Some("Some Artist"), Some("Some Album"), Some("2024"), Some("scene"))
        );
        assert_eq!(
            item(rss, 9101)["comments"].as_str().and_then(|c| c.split_once("/torrents.php")).map(|x| x.1),
            Some("?id=901&torrentid=9101")
        );
        for (g, case, n) in [
            ("paging", "rss", 50),
            ("paging", "music-rss", 50),
            ("paging", "limit-big", 50),
            ("paging", "keyword", 80),
            ("paging", "limit-small", 80),
            ("filter", "none", 21),
            ("filter", "music-artist", 21),
            ("token-required", "rss", 18),
            ("cats-a", "audio", 13),
            ("cats-a", "audiobook", 1),
            ("cats-a", "pc", 3),
            ("cats-a", "books", 3),
            ("cats-b", "other", 2),
        ] {
            assert_eq!(items(step(&doc, g, "search", Some(case))).len(), n, "{g} {case}");
        }
        let one = |g: &str, id: i64| item(step(&doc, g, "search", Some(g)), id).clone();
        assert_eq!(one("time-offset", 9101)["pubDate"], "Tue, 10 Nov 2026 11:34:56 +0000");
        assert_eq!(one("time-date", 9101)["pubDate"], "Tue, 10 Nov 2026 00:00:00 +0000");
        assert_ne!(one("time-null", 9101)["pubDate"], one("time-iso", 9101)["pubDate"]);
        assert_eq!(
            (one("seed-neg", 9101)["attr:seeders"].as_str(), one("seed-neg", 9101)["attr:peers"].as_str()),
            (Some("-3"), Some("1"))
        );
        assert_eq!(one("leech-sum", 9101)["attr:peers"], "-2147483631");
        assert_eq!(one("size-spaced", 9101)["size"], "1234");
        assert_eq!(one("name-entities", 9101)["attr:album"], "A's &amp; B\u{a0}C A &unknown;");
        assert!(one("year-zero", 9101)["attr:year"].is_null());
        assert!(one("artist-null", 9101)["title"].as_str().is_some_and(|t| t.starts_with(" - Some Album (2024)")));
        assert_eq!(one("files-null", 9101)["attr:files"], "0");
        assert_eq!(one("id-null", 0)["title"], one("id-text", 9101)["title"]);
        for (g, n) in [
            ("cat-unknown", 3),
            ("nm-name-null", 4),
            ("nm-cat-number", 4),
            ("nm-cat-spaced", 4),
            ("nm-cat-select", 5),
            ("nm-id-null", 5),
            ("torrents-empty", 0),
        ] {
            assert_eq!(items(step(&doc, g, "search", Some(g))).len(), n, "{g}: rows left out");
        }
    }

    /// A non-music row's `groupTime`: seconds as .NET's `long.TryParse` reads them (spaces
    /// around, a sign; past year 9999 fails the search); anything else a date read as Prowlarr's
    /// wall clock (Europe/Berlin in the rig) with any zone it names ignored, `Today` and
    /// `Yesterday` both today, a `T` time with `Z` losing its seconds; what is no date
    /// (`yesterday`, `2 hours ago`, `now`, empty, a fraction) fails the search.
    #[test]
    fn orpheus_reads_group_times_as_observed() {
        let doc = golden(Phase::Cases);
        let at = |g: &str| {
            let s = step(&doc, g, "search", Some(g));
            (
                s["status"].as_u64(),
                items(s)
                    .iter()
                    .find(|i| i["guid"].as_str().is_some_and(|x| x.ends_with("&torrentid=9501")))
                    .and_then(|i| i["pubDate"].as_str()),
            )
        };
        for (g, want) in [
            ("nm-time-number", "Tue, 11 Nov 2025 22:26:40 +0000"),
            ("nm-time-spaced", "Tue, 11 Nov 2025 22:26:40 +0000"),
            ("nm-time-plus", "Tue, 11 Nov 2025 22:26:40 +0000"),
            ("nm-time-neg", "Wed, 31 Dec 1969 00:00:00 +0000"),
            ("nm-time-max", "Fri, 31 Dec 9999 23:59:59 +0000"),
            ("nm-time-date", "Tue, 10 Nov 2026 12:34:56 +0100"),
            ("nm-time-t", "Tue, 10 Nov 2026 12:34:56 +0100"),
            ("nm-time-zone", "Tue, 10 Nov 2026 12:34:56 +0100"),
            ("nm-time-offset", "Tue, 10 Nov 2026 12:34:56 +0100"),
            ("nm-time-iso", "Tue, 10 Nov 2026 12:34:00 +0100"),
            ("nm-time-us", "Tue, 10 Nov 2026 12:34:00 +0100"),
            ("nm-time-day", "Tue, 10 Nov 2026 00:00:00 +0100"),
            ("nm-time-today", "Mon, 07 Dec 2026 12:00:00 +0100"),
            ("nm-time-yesterday", "Mon, 07 Dec 2026 12:00:00 +0100"),
        ] {
            assert_eq!(at(g), (Some(200), Some(want)), "{g}");
        }
        for g in [
            "nm-time-text",
            "nm-time-ago",
            "nm-time-hour",
            "nm-time-now",
            "nm-time-empty",
            "nm-time-fraction",
            "nm-time-over",
            "nm-time-ms",
            "nm-time-null",
        ] {
            assert_eq!(at(g), (Some(429), None), "{g}");
        }
    }

    /// Failures: a status other than 200 (401 asked twice, 5xx three times), a search redirected
    /// (not followed, unlike Redacted's; a file's redirect is), a page not of `application/json`
    /// (the type's case kept, a charset allowed), JSON
    /// Newtonsoft refuses (the wrong kind for a typed field, no `results`) fail the search
    /// and back the indexer off; a status other than `success`, no `response` or no rows are no
    /// releases. A grab failing (but 404, answered 410) backs off; a magnet is answered 301.
    #[test]
    fn orpheus_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for g in [
            "e400",
            "e401",
            "e403",
            "e404",
            "e429",
            "e500",
            "e503",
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
            "type-upper",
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
        for (g, asks) in
            [("e401", 2), ("e500", 3), ("e503", 3), ("e429", 1), ("redirect-other", 1), ("redirect-login", 1)]
        {
            assert_eq!(upstream(step(&doc, g, "search", Some("keyword"))).len(), asks, "{g}");
        }
        for g in
            ["failure", "failure-rows", "status-upper", "status-missing", "response-null", "results-empty", "object"]
        {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), items(s).len()), (Some(200), 0), "{g}");
        }
        for g in ["trailing-comma", "comment", "charset", "pages-text", "dup-keys"] {
            assert_eq!(
                items(step(&doc, g, "search", Some("keyword"))).len(),
                4,
                "{g}: read (duplicate keys: the last)"
            );
        }
        for case in [
            "id-big",
            "time-text",
            "time-number",
            "time-zero",
            "size-float",
            "size-null",
            "seed-null",
            "seed-float",
            "leech-big",
            "leech-null",
            "flag-text",
            "artists-text",
            "missing",
            "gid-null",
            "year-null",
            "year-float",
            "max-text",
            "torrents-null",
            "nm-gid-null",
            "nm-size-null",
            "nm-seed-null",
            "nm-leech-null",
            "nm-time-null",
            "nm-time-ms",
        ] {
            assert_eq!(step(&doc, case, "search", Some(case))["status"], 429, "{case}");
        }
        for (g, status, after) in [
            ("grab-401", 500, 429),
            ("grab-403", 500, 429),
            ("grab-404", 410, 200),
            ("grab-500", 500, 429),
            ("grab-html", 500, 429),
            ("grab-json", 500, 429),
            ("grab-bad", 500, 429),
            ("grab-magnet", 301, 200),
            ("grab-redirect", 200, 200),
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
        for g in ["add-none", "add-blank", "add-none-force"] {
            assert_eq!(
                (step(&doc, g, "add", None)["status"].as_u64(), upstream(step(&doc, g, "add", None)).len()),
                (Some(400), 0),
                "{g}: no key asks nothing"
            );
        }
        assert_eq!(
            (
                step(&doc, "key-wrong", "add", None)["status"].as_u64(),
                upstream(step(&doc, "key-wrong", "add", None)).len()
            ),
            (Some(400), 2)
        );
        for (g, kind) in [("key-wrong-force", "add"), ("bad-creds", "force")] {
            assert_eq!(step(&doc, g, kind, None)["status"], 400, "{g}");
        }
        assert_eq!(step(&doc, "key", "search", Some("revoked"))["status"], 429);
        let clock = golden(Phase::Clocked);
        for (g, backoff, asks) in [
            ("c-401", 60, 2),
            ("c-403", 60, 1),
            ("c-429", 3600, 1),
            ("c-429-after", 300, 1),
            ("c-503", 60, 3),
            ("c-key-revoked", 60, 2),
        ] {
            let s = step(&clock, g, "search", Some("limited"));
            assert_eq!((s["indexer_status"]["backoff_s"].as_i64(), upstream(s).len()), (Some(backoff), asks), "{g}");
        }
    }
}
