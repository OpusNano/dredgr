//! DICMusic: the model of its site and the case table, read by the Gazelle base's own
//! `GazelleParser` (BrokenStones shares both). The protocol as Prowlarr 2.7.0.5723's `DICMusic.cs`
//! and `Indexers/Definitions/Gazelle/*.cs` speak it: a login by form, `POST <base>login.php` with
//! `username`, `password` and `keeplogged=1`, whose cookies are the session, or, for an account
//! with two-factor login, a `cookie` setting sent as given and never logged in again
//! (`GazelleUserPassOrCookieSettings`, GreatPosterWall's); every search is `GET
//! <base>ajax.php?action=browse&order_by=time&order_way=desc[&searchstr=..]
//! [&filter_cat[n]=1][&cataloguenumber=tt..][&artistname=..][&groupname=..][&recordlabel=..]`,
//! redirects not followed (a redirect, `"bad credentials"` or a group named `wrong-creds` means the
//! session ended, unless a cookie is set); the answer `{"status": "success", "response":
//! {"results": [..]}}` in `GazelleApi.cs`'s types read by Newtonsoft: a group with `torrents`, or
//! one row a group. Categories `1` Music (Audio) and `2` Applications (PC), by name in the rows;
//! caps for music searches only. A torrent's title is `Artist - Album (Year) [Format Encoding]
//! [Media]` HTML-decoded whole, its poster the group's `cover`; its link is
//! `torrents.php?action=download&id=<id>` with `&usetoken=1` when tokens are preferred or required
//! and the torrent can use one and is not free (Prowlarr's retry without it, for an HTML refusal
//! with tokens preferred, comes after the file is checked and never runs); with tokens required a
//! torrent that can use none and is not free is left out. No account and no public API page here:
//! Gazelle's usual answers are assumed (GreatPosterWall's model of the login and session; numbers
//! as numbers, the time `yyyy-MM-dd HH:mm:ss`); the recording shows only what Prowlarr does with
//! them.
//!
//! The credentials and cookies are GreatPosterWall's fakes. The model and table are shared with
//! BrokenStones ([`Site`]: its category names, no cookie setting, its category searches).

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::greatposterwall::{
    AJAX, COOKIE, FILES, LOGIN, NO_TOKENS, SESSION, SESSION2, USER, answer, creds, login_ok, login_wrong, search_route,
    site_full,
};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "dicmusic",
    implementation: "DICMusic",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

/// What sets apart the trackers on the Gazelle base read by its own `GazelleParser`
/// (DICMusic, BrokenStones): their category names in the rows, a `cookie` setting, the
/// category searches. The rest of the model and the table is shared ([`table`], [`clock`]).
pub(super) struct Site {
    /// A torrent's category unless a row says otherwise: the site's first.
    pub first: &'static str,
    /// The second group's third torrent's: the first category in another case.
    pub other_case: &'static str,
    /// The second group's fourth torrent's, the third group's two torrents'.
    pub named: [&'static str; 3],
    /// The one-row groups 951, 952, 955 and 957's (951 also the one-row variants' group).
    pub singles: [&'static str; 4],
    /// The one-row variant of a category in another case: (its case, the name).
    pub single_case: (&'static str, &'static str),
    /// A `cookie` setting (`GazelleUserPassOrCookieSettings`): its groups and blank add.
    pub cookie: bool,
    /// The groups of category searches.
    pub cats: fn(&Site) -> Vec<Group>,
}

/// DICMusic: categories `1` Music (Audio) and `2` Applications (PC).
const SITE: Site = Site {
    first: "Music",
    other_case: "music",
    named: ["Applications"; 3],
    singles: ["Music", "Applications", "Music", "Music"],
    single_case: ("s-cat-apps", "applications"),
    cookie: true,
    cats,
};

fn groups() -> Vec<Group> {
    table(&SITE)
}

fn clocked() -> Vec<Group> {
    clock(&SITE)
}

/// The session a cookie setting carries (`COOKIE`'s first pair).
const COOKIE_SESSION: &str = "session=dredgr-session-fake-0009";

/// A music torrent as the API sends it: every field of Prowlarr's `GazelleTorrent`.
fn torrent(s: &Site, id: u32, media: &str, format: &str, encoding: &str, time: &str) -> Value {
    json!({
        "torrentId": id, "editionId": 1, "artists": [{"id": "77", "name": "Some Artist", "aliasid": "77"}], "remastered": false, "remasterYear": "",
        "remasterTitle": "", "releaseName": "", "media": media, "encoding": encoding, "format": format, "hasLog": true, "logScore": 100,
        "hasCue": false, "scene": false, "vanityHouse": false, "fileCount": 12, "time": time, "size": 412_345_678u64 + u64::from(id), "snatches": 140,
        "seeders": 25, "leechers": 4, "category": s.first, "isFreeleech": false, "isNeutralLeech": false, "isFreeload": false, "isPersonalFreeleech": false,
        "canUseToken": true,
    })
}

/// A group as the API sends it: every field of Prowlarr's `GazelleRelease` a group has.
fn group(id: u32, artist: &str, name: &str, year: u32, torrents: Vec<Value>) -> Value {
    json!({
        "groupId": id, "groupName": name, "artist": artist, "cover": format!("https://img.test/cover/{id}.jpg"), "tags": ["rock", "chinese"],
        "bookmarked": false, "vanityHouse": false, "groupYear": year, "releaseType": "Album", "groupTime": "1731240000", "maxSize": 1_073_741_824u64,
        "totalSnatched": 300, "totalSeeders": 50, "totalLeechers": 8, "torrents": torrents,
    })
}

/// A group of one row (no `torrents`, its fields on the group).
fn single(group_id: u32, id: u32, name: &str, category: &str, time: u64) -> Value {
    json!({
        "groupId": group_id, "groupName": name, "torrentId": id, "tags": ["software"], "category": category, "fileCount": 2, "cover": "",
        "groupTime": time.to_string(), "size": 123_456_000u64 + u64::from(id), "snatches": 10, "seeders": 5, "leechers": 1,
        "isFreeleech": false, "isNeutralLeech": false, "isFreeload": false, "isPersonalFreeleech": false, "canUseToken": true,
    })
}

/// The groups of the `rows` group, in the site's order (not by date): formats, encodings and
/// media, cues, every category shape, every free flag, tokens, names and covers of every shape,
/// two torrents of one time, an application group, one-row groups.
pub(super) fn groups_full(s: &Site) -> Vec<Value> {
    let mut a = vec![
        torrent(s, 9101, "CD", "FLAC", "Lossless", "2026-11-10 12:34:56"),
        torrent(s, 9102, "WEB", "MP3", "320", "2026-11-12 08:00:00"),
        torrent(s, 9103, "Vinyl", "FLAC", "24bit Lossless", "2026-11-01 00:00:00"),
        torrent(s, 9104, "CD", "MP3", "V0 (VBR)", "2026-11-10 12:34:56"),
        torrent(s, 9105, "SACD", "DSD", "DSD64", "2026-11-09 09:00:00"),
        torrent(s, 9106, "Cassette", "AAC", "256", "2026-11-08 08:00:00"),
    ];
    let mut b = vec![
        torrent(s, 9201, "CD", "FLAC &amp; x", "Lossless", "2026-11-05 10:00:00"),
        torrent(s, 9202, "WEB", "FLAC", "24bit Lossless", "2026-11-05 11:00:00"),
        torrent(s, 9203, "WEB", "MP3", "320", "2026-11-05 12:00:00"),
        torrent(s, 9204, "WEB", "MP3", "V2 (VBR)", "2026-11-05 13:00:00"),
        torrent(s, 9205, "WEB", "Ogg Vorbis", "q8.x (VBR)", "2026-11-05 14:00:00"),
        torrent(s, 9206, "DVD", "FLAC", "Lossless", "2026-11-05 15:00:00"),
        torrent(s, 9207, "Blu-Ray", "FLAC", "24bit Lossless", "2026-11-05 16:00:00"),
    ];
    let mut c =
        vec![torrent(s, 9301, "", "", "", "2026-11-03 15:00:00"), torrent(s, 9302, "", "", "", "2026-11-04 16:00:00")];
    a[0]["hasCue"] = json!(true);
    // The base's parser does not read `releaseName`.
    a[2]["releaseName"] = json!("Some.Artist-Some.Album-2024-FLAC");
    b[5]["hasCue"] = json!(true);
    b[1]["category"] = json!("Select Category");
    b[2]["category"] = json!(s.other_case);
    b[3]["category"] = json!(s.named[0]);
    b[4]["category"] = json!("Software");
    b[5]["category"] = json!("Select Category Please");
    b[6].as_object_mut().expect("torrent").remove("category");
    c[0]["category"] = json!(s.named[1]);
    c[1]["category"] = json!(s.named[2]);
    a[1]["isFreeleech"] = json!(true);
    a[2]["isNeutralLeech"] = json!(true);
    a[3]["isPersonalFreeleech"] = json!(true);
    a[4]["isFreeload"] = json!(true);
    a[5]["canUseToken"] = json!(false);
    b[2]["canUseToken"] = json!(false);
    b[2]["isFreeleech"] = json!(true);
    c[1]["canUseToken"] = json!(false);
    a[0]["scene"] = json!(true);
    b[1]["seeders"] = json!(0);
    b[1]["leechers"] = json!(0);
    b[1]["snatches"] = json!(0);
    b[1]["fileCount"] = json!(0);
    let mut groups = vec![
        group(901, "Some Artist", "Some Album", 2024, a),
        group(902, "Simon &amp; Garfunkel", "Caf&eacute; &lt;Live&gt; &quot;Quoted&quot;", 2022, b),
        group(903, "Some Vendor", "Some App 2.0", 2025, c),
    ];
    groups[1]["cover"] = json!("static/covers/902.jpg");
    groups[1]["groupYear"] = json!("2022");
    groups[2]["cover"] = json!("");
    groups.push(single(951, 9501, "Single Album &amp; Co", s.singles[0], 1_762_900_000));
    groups.push(single(952, 9502, "Single App", s.singles[1], 1_762_800_000));
    let mut none = single(953, 9503, "Single Uncategorised", "", 1_762_700_000);
    none.as_object_mut().expect("group").remove("category");
    groups.push(none);
    groups.push(single(954, 9504, "Single Book", "E-Books", 1_762_600_000));
    let mut free = single(955, 9505, "Single Free", s.singles[2], 1_762_950_000);
    free["isFreeleech"] = json!(true);
    groups.push(free);
    let mut neutral = single(956, 9506, "Single Neutral", "Select Category", 1_762_960_000);
    neutral["isNeutralLeech"] = json!(true);
    neutral["canUseToken"] = json!(false);
    groups.push(neutral);
    let mut no_token = single(957, 9507, "Single No Token", s.singles[3], 1_762_970_000);
    no_token["canUseToken"] = json!(false);
    no_token["cover"] = json!("https://img.test/cover/957.jpg");
    groups.push(no_token);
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

pub(super) fn site(groups: &[Value]) -> Value {
    site_with(search_route(200, "application/json", &answer(groups)))
}

fn site_cookie(groups: &[Value]) -> Value {
    site_full(login_ok(), COOKIE_SESSION, search_route(200, "application/json", &answer(groups)), None)
}

/// The site whose file route is `file` (asked with the session).
fn site_file(groups: &[Value], file: Value) -> Value {
    site_full(login_ok(), SESSION, search_route(200, "application/json", &answer(groups)), Some(file))
}

pub(super) fn few(s: &Site) -> Vec<Value> {
    groups_full(s)[..1].to_vec()
}

/// `n` groups of two torrents each, a minute apart: more than one page of 50.
pub(super) fn many(s: &Site, n: u32) -> Vec<Value> {
    (0..n)
        .map(|i| {
            let t = |k: u32| {
                torrent(
                    s,
                    10_000 + i * 2 + k,
                    "WEB",
                    "FLAC",
                    "Lossless",
                    &format!("2026-11-{:02} {:02}:{:02}:00", 1 + i / 60, (i % 60) / 3, (i * 2 + k) % 60),
                )
            };
            group(1000 + i, "Many Artist", &format!("Many Album {i}"), 2024, vec![t(0), t(1)])
        })
        .collect()
}

/// The site serving `gs`, its files asked with a token (`usetoken=1`) answered `refusal`
/// (HTML), without one the file.
fn tokens_refused(gs: &[Value], refusal: &str) -> Value {
    let mut s = site(gs);
    let routes = s["routes"].as_array_mut().expect("routes");
    for id in ids(gs) {
        routes.insert(0, json!({"method": "GET", "path": FILES, "query": format!("action=download&id={id}&usetoken=1"), "status": 200, "content_type": "text/html; charset=utf-8", "body": refusal, "needs_session": true}));
    }
    s
}

pub(super) fn table(s: &Site) -> Vec<Group> {
    let mut g = vec![
        // Split so they run at once: Prowlarr waits 2 s between requests.
        Group {
            name: "modes-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few(s)) },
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
        // Music searches are in DICMusic's caps, not in BrokenStones', which lists only `q`.
        Group {
            name: "modes-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few(s)) },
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
            name: "modes-c",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few(s)) },
                Step::Add { force: false },
                search("movie-rss", &[("t", "movie")]),
                search("movie-q", &[("t", "movie"), ("q", "Some Film")]),
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt0111161")]),
                search("tv-rss", &[("t", "tvsearch")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt0111161")]),
                search("book", &[("t", "book"), ("q", "Some Book")]),
            ],
        },
    ];
    g.extend((s.cats)(s));
    g.extend([
        // No page is asked of the site.
        Group {
            name: "paging",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&many(s, 40)) },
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
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&groups_full(s)) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                Step::Grab { item: 3 },
                search("music", &[("t", "music"), ("q", "Some Album")]),
            ],
        },
        Group {
            name: "filter",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&groups_full(s)) },
                Step::Add { force: false },
                search("none", &[("t", "search"), ("q", "zzz")]),
                search("music", &[("t", "music"), ("artist", "zzz")]),
                search("music-album", &[("t", "music"), ("album", "zzz")]),
            ],
        },
        // Tokens preferred: `usetoken=1` on what can use one and is not free (the feed's second
        // row, 9101; the first is free, the fifteenth, 9507, can use none); a file the site
        // refuses with "no tokens left" (one of Prowlarr's four sentences that ask again without
        // the token; the others in groups of their own below, as a failed grab backs off).
        Group {
            name: "token-preferred",
            settings: creds(&[("useFreeleechToken", json!(1))]),
            steps: vec![
                Step::Site { site: site(&groups_full(s)) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                Step::Grab { item: 1 },
                Step::Grab { item: 14 },
                Step::Site { site: tokens_refused(&groups_full(s), NO_TOKENS) },
                Step::Grab { item: 1 },
                search("after", &[("t", "search"), ("q", "Some Album")]),
            ],
        },
        // Tokens required: what can use none and is not free left out; a refused token (9101,
        // the feed's second row).
        Group {
            name: "token-required",
            settings: creds(&[("useFreeleechToken", json!(2))]),
            steps: vec![
                Step::Site { site: site(&groups_full(s)) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 1 },
                Step::Site { site: tokens_refused(&groups_full(s), NO_TOKENS) },
                Step::Grab { item: 1 },
                search("after", &[("t", "search"), ("q", "Some Album")]),
            ],
        },
    ]);
    if s.cookie {
        g.extend([
            // The cookie of a two-factor account: no login, the cookie sent as given; the session
            // ended (a redirect, "bad credentials", a `wrong-creds` group) is not logged in again.
            Group {
                name: "cookie",
                settings: vec![("cookie", json!(COOKIE))],
                steps: vec![
                    Step::Site { site: site_cookie(&few(s)) },
                    Step::Add { force: false },
                    search("rss", &[("t", "search")]),
                    Step::Grab { item: 0 },
                    Step::Stored,
                    Step::Site { site: site(&few(s)) },
                    search("ended", &[("t", "search"), ("q", "Some Album")]),
                    Step::Test,
                ],
            },
            Group {
                name: "cookie-bad-creds",
                settings: vec![("cookie", json!(COOKIE))],
                steps: vec![
                    Step::Site { site: site_cookie(&few(s)) },
                    Step::Add { force: false },
                    Step::Site {
                        site: site_full(
                            login_ok(),
                            COOKIE_SESSION,
                            search_route(200, "application/json", r#"{"status":"failure","error":"bad credentials"}"#),
                            None,
                        ),
                    },
                    search("bad-creds", &[("t", "search"), ("q", "Some Album")]),
                    Step::Site {
                        site: site_cookie(&[group(
                            990,
                            "Some Artist",
                            "wrong-creds",
                            2024,
                            vec![torrent(s, 9901, "WEB", "FLAC", "Lossless", "2026-11-10 12:00:00")],
                        )]),
                    },
                    search("wrong-creds", &[("t", "search"), ("q", "Some Album")]),
                ],
            },
            Group {
                // The cookie wins over the credentials: no login, the add refused on this site
                // whose session is the login's; saved anyway, its search still not logging in.
                name: "cookie-and-creds",
                settings: creds(&[("cookie", json!(COOKIE))]),
                steps: vec![
                    Step::Site { site: site(&few(s)) },
                    Step::Add { force: false },
                    Step::ForceIfRefused,
                    search("rss", &[("t", "search")]),
                ],
            },
            Group {
                name: "cookie-spaces",
                settings: vec![("cookie", json!(" session=dredgr-session-fake-0009 ;  other=x ; "))],
                steps: vec![
                    Step::Site { site: site_cookie(&few(s)) },
                    Step::Add { force: false },
                    search("rss", &[("t", "search")]),
                ],
            },
        ]);
    }
    g.extend([
        Group {
            name: "login",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few(s)) },
                Step::Add { force: false },
                Step::Stored,
                search("first", &[("t", "search")]),
                search("second", &[("t", "search"), ("q", "Some Album")]),
                Step::Site { site: site_full(login_ok(), SESSION2, search_route(200, "application/json", &answer(&few(s))), None) },
                search("renewed", &[("t", "search"), ("q", "Some Album")]),
                Step::Stored,
                Step::Grab { item: 0 },
                Step::Test,
            ],
        },
        Group {
            name: "login-200",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site_full(json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": "text/html; charset=UTF-8", "body": "<html>ok</html>", "login": true}), SESSION, search_route(200, "application/json", &answer(&few(s))), None) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Site { site: site_full(login_ok(), SESSION2, search_route(200, "application/json", &answer(&few(s))), None) },
                Step::Grab { item: 0 },
            ],
        },
        Group {
            name: "creds-escape",
            settings: vec![("username", json!(" dredgr user&=+é ")), ("password", json!("p@ss w&rd=+%;é"))],
            steps: vec![Step::Site { site: site(&few(s)) }, Step::Add { force: false }, search("rss", &[("t", "search")])],
        },
        Group {
            name: "login-wrong",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site_full(login_wrong(), SESSION, search_route(200, "application/json", &answer(&few(s))), None) },
                Step::Add { force: false },
                Step::Site { site: site(&few(s)) },
                Step::Retry,
                Step::Site { site: site_full(login_wrong(), SESSION2, search_route(200, "application/json", &answer(&few(s))), None) },
                search("after", &[("t", "search"), ("q", "Some Album")]),
                Step::Test,
            ],
        },
        Group { name: "login-wrong-force", settings: creds(&[]), steps: vec![Step::Site { site: site_full(login_wrong(), SESSION, search_route(200, "application/json", &answer(&few(s))), None) }, Step::Add { force: true }, search("rss", &[("t", "search")])] },
        Group { name: "add-empty", settings: creds(&[]), steps: vec![Step::Site { site: site(&[]) }, Step::Add { force: false }] },
        // The site's error object at the add (`bad credentials` in the answer: a login asked).
        Group {
            name: "bad-creds",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site_with(search_route(200, "application/json", r#"{"status":"failure","error":"bad credentials"}"#)) },
                Step::Add { force: false },
                Step::Site { site: site(&few(s)) },
                Step::Retry,
                Step::Site { site: site_with(search_route(200, "application/json", r#"{"status":"failure","error":"bad credentials"}"#)) },
                search("after", &[("t", "search"), ("q", "Some Album")]),
            ],
        },
        // A group named `wrong-creds` (Gazelle's other sign of an ended session): a login asked,
        // then the same answer read.
        Group {
            name: "wrong-creds",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few(s)) },
                Step::Add { force: false },
                Step::Site { site: site(&[group(990, "Some Artist", "wrong-creds", 2024, vec![torrent(s, 9901, "WEB", "FLAC", "Lossless", "2026-11-10 12:00:00")])]) },
                search("keyword", &[("t", "search"), ("q", "Some Album")]),
                Step::Site { site: site(&few(s)) },
                search("after", &[("t", "search"), ("q", "Some Album")]),
            ],
        },
    ]);
    // The same two signs of an ended session on a search after a first one (whose login the
    // add's lost session costs): whether each alone logs in and asks again.
    let wrong = || {
        answer(&[group(
            990,
            "Some Artist",
            "wrong-creds",
            2024,
            vec![torrent(s, 9901, "WEB", "FLAC", "Lossless", "2026-11-10 12:00:00")],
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
                Step::Site { site: site(&few(s)) },
                Step::Add { force: false },
                search("first", &[("t", "search")]),
                Step::Site { site: site_with(search_route(200, "application/json", &body)) },
                search("keyword", &[("t", "search"), ("q", "Some Album")]),
                Step::Site { site: site(&few(s)) },
                search("after", &[("t", "search"), ("q", "Some Album")]),
            ],
        });
    }
    // Prowlarr's other three refusals of a token, and another page, each on a fresh indexer.
    for (name, refusal) in [
        ("token-enough", "<html><body>You do not have enough freeleech tokens to download this torrent.</body></html>"),
        ("token-large", "<html><body>This torrent is too large. Please use the regular DL link.</body></html>"),
        ("token-here", "<html><body>You cannot use tokens here (leeching disabled).</body></html>"),
        ("token-broken", "<html><body>Your request is broken.</body></html>"),
    ] {
        g.push(Group {
            name,
            settings: creds(&[("useFreeleechToken", json!(1))]),
            steps: vec![
                Step::Site { site: tokens_refused(&groups_full(s), refusal) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 1 },
            ],
        });
    }
    for (name, settings, force) in [
        ("add-none", Vec::new(), false),
        ("add-user-only", vec![("username", json!(USER))], false),
        ("add-blank", vec![("username", json!("  ")), ("password", json!("  "))], false),
        ("add-cookie-blank", vec![("cookie", json!("  "))], false),
        ("add-none-force", Vec::new(), true),
    ]
    .into_iter()
    .filter(|(name, ..)| s.cookie || *name != "add-cookie-blank")
    {
        g.push(Group { name, settings, steps: vec![Step::Site { site: site(&few(s)) }, Step::Add { force }] });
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
                    site: site_full(login, SESSION, search_route(200, "application/json", &answer(&few(s))), None),
                },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("rss", &[("t", "search")]),
            ],
        });
    }
    // A file answered otherwise; a search after it: whether the grab backed the indexer off.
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
        let mut file = site_file(&few(s), r);
        if name == "grab-redirect" {
            file["routes"].as_array_mut().expect("routes").push(json!({"path": "files/moved.torrent", "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
        }
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few(s)) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Site { site: file },
                Step::Grab { item: 0 },
                Step::Site { site: site(&few(s)) },
                search("after", &[("t", "search"), ("q", "Some Album")]),
            ],
        });
    }
    // A search answered otherwise, after an add on a working site; a search after it: whether
    // the failure backed the indexer off (and, for a login redirect, whether it logs in again).
    let ok = |body: String| search_route(200, "application/json", &body);
    let one = || serde_json::to_string(&few(s)[0]).expect("JSON");
    let redirect = |to: &str| json!({"method": "GET", "path": AJAX, "status": 302, "content_type": "text/html", "headers": [["Location", to]], "body": "", "needs_session": true});
    let failing: [(&'static str, Value); 33] = [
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
        ("charset", search_route(200, "application/json; charset=utf-8", &answer(&few(s)))),
        ("text-plain", search_route(200, "text/plain", &answer(&few(s)))),
        ("text-javascript", search_route(200, "text/javascript", &answer(&few(s)))),
        ("no-type", search_route(200, "", &answer(&few(s)))),
        ("bom", ok(format!("\u{feff}{}", answer(&few(s))))),
    ];
    for (name, route) in failing {
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few(s)) },
                Step::Add { force: false },
                Step::Site { site: site_with(route) },
                search("keyword", &[("t", "search"), ("q", "Some Album")]),
                Step::Site { site: site(&few(s)) },
                search("after", &[("t", "search"), ("q", "Some Album")]),
            ],
        });
    }
    // The first torrent in other shapes, each in a group of its own (a failure backs the
    // indexer off), with the group's other torrents after it: which fail the search, which are
    // read and how.
    let torrent_variants: [(&'static str, &'static str, Value); 53] = [
        ("id-text", "torrentId", json!("9101")),
        ("id-null", "torrentId", Value::Null),
        ("id-neg", "torrentId", json!(-1)),
        ("id-big", "torrentId", json!(4_000_000_000u64)),
        ("format-null", "format", Value::Null),
        ("format-entities", "format", json!("A&#39;s &amp;amp; B&nbsp;C &#x41; &unknown;")),
        ("format-controls", "format", json!("FL\u{7f}A\u{85}C")),
        ("format-number", "format", json!(7)),
        ("encoding-null", "encoding", Value::Null),
        ("encoding-spaced", "encoding", json!("  24bit  ")),
        ("media-null", "media", Value::Null),
        ("media-entity", "media", json!("CD &lt;Promo&gt;")),
        ("rel-year", "releaseName", json!("Some.Artist-Some.Album-2024-FLAC")),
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
        ("keys-upper", "FORMAT", json!("__upper__")),
    ];
    for (case, field, value) in torrent_variants {
        let mut gs = few(s);
        let t = &mut gs[0]["torrents"][0];
        if value == "__missing__" && case == "missing" {
            for k in [
                "seeders",
                "leechers",
                "size",
                "snatches",
                "fileCount",
                "format",
                "encoding",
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
        g.push(variant_group(s, case, &gs));
    }
    let group_variants: [(&'static str, &'static str, Value); 22] = [
        ("gid-text", "groupId", json!("901")),
        ("gid-null", "groupId", Value::Null),
        ("gid-float", "groupId", json!(901.5)),
        ("artist-null", "artist", Value::Null),
        ("artist-number", "artist", json!(7)),
        ("artist-entities", "artist", json!("A&#39;s &amp;amp; B&nbsp;C")),
        ("name-null", "groupName", Value::Null),
        ("name-blank", "groupName", json!("  ")),
        ("year-text", "groupYear", json!("2024")),
        ("year-null", "groupYear", Value::Null),
        ("year-float", "groupYear", json!(2024.0)),
        ("max-text", "maxSize", json!("big")),
        ("cover-null", "cover", Value::Null),
        ("cover-relative", "cover", json!("static/covers/901.jpg")),
        ("cover-rooted", "cover", json!("/static/covers/901.jpg")),
        ("cover-upper", "cover", json!("HTTPS://img.test/cover/901.jpg")),
        ("cover-spaced", "cover", json!(" https://img.test/cover/a b.jpg")),
        ("cover-number", "cover", json!(7)),
        ("cover-query", "cover", json!("https://img.test/cover.php?id=901&s=2")),
        ("tags-text", "tags", json!("rock")),
        ("torrents-null", "torrents", Value::Null),
        ("torrents-empty", "torrents", json!([])),
    ];
    for (case, field, value) in group_variants {
        let mut gs = few(s);
        gs[0][field] = value;
        g.push(variant_group(s, case, &gs));
    }
    // A one-row group's shapes; its `groupTime` read as whole seconds, else as fuzzy time.
    let single_variants: [(&'static str, &'static str, Value); 16] = [
        ("s-gt-null", "groupTime", Value::Null),
        ("s-gt-number", "groupTime", json!(1_762_900_000)),
        ("s-gt-date", "groupTime", json!("2026-11-10 12:00:00")),
        ("s-gt-text", "groupTime", json!("yesterday")),
        ("s-gt-ago", "groupTime", json!("2 hours ago")),
        ("s-gt-spaced", "groupTime", json!(" 1762900000 ")),
        ("s-gt-neg", "groupTime", json!("-5")),
        ("s-gt-big", "groupTime", json!("99999999999999")),
        ("s-gt-fraction", "groupTime", json!("1762900000.5")),
        ("s-gt-empty", "groupTime", json!("")),
        ("s-size-null", "size", Value::Null),
        ("s-seed-text", "seeders", json!("x")),
        ("s-name-null", "groupName", Value::Null),
        ("s-name-entities", "groupName", json!("A&#39;s &amp;amp; B&nbsp;C")),
        (s.single_case.0, "category", json!(s.single_case.1)),
        ("s-cover", "cover", json!("static/covers/951.jpg")),
    ];
    for (case, field, value) in single_variants {
        let mut gs = vec![single(951, 9501, "Single Album", s.singles[0], 1_762_900_000)];
        gs[0][field] = value;
        g.push(variant_group(s, case, &gs));
    }
    g
}

/// DICMusic's category searches: its two (`filter_cat[n]`), subcategories, others, custom ones.
fn cats(s: &Site) -> Vec<Group> {
    vec![
        Group {
            name: "cats-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&groups_full(s)) },
                Step::Add { force: false },
                search("audio", &[("t", "search"), ("cat", "3000")]),
                search("audio-mp3", &[("t", "music"), ("q", "Some Album"), ("cat", "3010")]),
                search("pc", &[("t", "search"), ("cat", "4000")]),
                search("pc-sub", &[("t", "search"), ("cat", "4050")]),
                search("both", &[("t", "search"), ("cat", "3000,4000")]),
            ],
        },
        Group {
            name: "cats-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&groups_full(s)) },
                Step::Add { force: false },
                search("custom", &[("t", "search"), ("cat", "100001")]),
                search("custom-2", &[("t", "search"), ("cat", "100002")]),
                search("movies", &[("t", "search"), ("cat", "2000")]),
                search("part-mapped", &[("t", "search"), ("cat", "3000,5040")]),
            ],
        },
    ]
}

/// A group whose second site serves `gs`: one search after an add on a working site.
fn variant_group(s: &Site, case: &'static str, gs: &[Value]) -> Group {
    Group {
        name: case,
        settings: creds(&[]),
        steps: vec![
            Step::Site { site: site(&few(s)) },
            Step::Add { force: false },
            Step::Site { site: site(gs) },
            search(case, &[("t", "search")]),
        ],
    }
}

/// The second phase, on the stepped clock: the back-off after each of the site's failures, the
/// answers during it, the search once it ran out.
pub(super) fn clock(s: &Site) -> Vec<Group> {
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
        settings: creds(&[]),
        steps: vec![
            Step::Site { site: site(&few(s)) },
            Step::Add { force: false },
            q("first"),
            Step::Site { site: failing },
            q("limited"),
            q("held"),
            Step::Caps,
            Step::Grab { item: 0 },
            Step::Site { site: site(&few(s)) },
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
            site_full(login_wrong(), SESSION2, search_route(200, "application/json", &answer(&few(s))), None),
        ),
    ]
}

#[cfg(test)]
pub(super) mod tests {
    //! DICMusic's recording; the checks of what the Gazelle base's own parser does the same on
    //! every site (`common_*`) are BrokenStones' too.

    use serde_json::Value;

    use super::super::greatposterwall::{PASS, USER};
    use super::super::{Phase, Tracker, digest};
    use super::{AJAX, FILES, LOGIN};
    use crate::rig;

    /// A tracker's golden of `phase`, its digest the model's.
    pub(in super::super) fn golden(t: &Tracker, phase: Phase) -> Value {
        let path = rig::root().join(format!(
            "verify/golden/prowlarr-{}/native/{}.json",
            rig::pin("PROWLARR_VERSION"),
            phase.stem(t)
        ));
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).expect("golden")).expect("JSON");
        assert_eq!(doc["digest"], digest(t, phase).as_str(), "the model changed: `cargo xt compare native {}`", t.name);
        doc
    }

    fn group<'a>(doc: &'a Value, g: &str) -> &'a Value {
        doc["groups"]
            .as_array()
            .expect("groups")
            .iter()
            .find(|x| x["name"] == g)
            .unwrap_or_else(|| panic!("no group {g}"))
    }

    pub(in super::super) fn step<'a>(doc: &'a Value, g: &str, kind: &str, case: Option<&str>) -> &'a Value {
        group(doc, g)["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .find(|s| s["step"] == kind && case.is_none_or(|c| s["case"] == c))
            .unwrap_or_else(|| panic!("{g} {kind} {case:?}"))
    }

    fn all<'a>(doc: &'a Value, g: &str, kind: &str) -> Vec<&'a Value> {
        group(doc, g)["steps"].as_array().expect("steps").iter().filter(|s| s["step"] == kind).collect()
    }

    /// A request: its method and URI.
    pub(in super::super) type Ask = (String, String);

    pub(in super::super) fn upstream(s: &Value) -> Vec<Ask> {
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

    fn cookies(s: &Value) -> Vec<String> {
        s["upstream"]
            .as_array()
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .map(|u| {
                u["headers"]
                    .as_array()
                    .and_then(|h| h.iter().find(|p| p[0] == "cookie"))
                    .and_then(|p| p[1].as_str())
                    .unwrap_or("")
                    .to_string()
            })
            .collect()
    }

    pub(in super::super) fn items(s: &Value) -> &[Value] {
        s["items"].as_array().map_or(&[], Vec::as_slice)
    }

    pub(in super::super) fn item(s: &Value, id: i64) -> &Value {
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

    /// The browse request with `q` after the base's parameters, alone.
    pub(in super::super) fn one(q: &str) -> Vec<Ask> {
        vec![("GET".to_string(), format!("/{AJAX}?action=browse&order_by=time&order_way=desc{q}"))]
    }

    /// The browse request with `q`, redirected, the login, the request again.
    pub(in super::super) fn relogged(q: &str) -> Vec<Ask> {
        vec![one(q)[0].clone(), ("POST".to_string(), format!("/{LOGIN}")), one(q)[0].clone()]
    }

    /// The requests every site on the base asks alike: `searchstr` (dots as spaces); movie, TV
    /// and book searches (not in the caps) ask as a basic search, with an IMDb id nothing; no
    /// page asked. The add's session is not kept: the first search is redirected, logs in
    /// (`POST login.php`, the form as given) and asks again; so does a session the site ended,
    /// a `"bad credentials"` answer and a group named `wrong-creds`. Tokens preferred or
    /// required put `usetoken=1` on what can use one and is not free; a refusal is never asked
    /// again (the file is checked first, Prowlarr's retry comes after).
    pub(in super::super) fn common_asks(doc: &Value) {
        let want: Vec<(&str, &str, Vec<Ask>)> = vec![
            ("modes-a", "q-dots", one("&searchstr=Some+Album+2024")),
            ("modes-a", "q-special", one("&searchstr=Caf%C3%A9++co+%2B1+quoted+a%27b-c+100%25+%E6%97%A5%E6%9C%AC")),
            ("modes-a", "spaces", one("&searchstr=lead++and+++trail")),
            ("modes-c", "movie-q", one("&searchstr=Some+Film")),
            ("modes-c", "movie-imdb", vec![]),
            ("modes-c", "tv-rss", one("")),
            ("modes-c", "tv-q", one("&searchstr=Some+Show+S01E02")),
            ("modes-c", "tv-imdb", vec![]),
            ("modes-c", "book", one("&searchstr=Some+Book")),
            ("paging", "limit-offset", vec![]),
            ("paging", "offset-only", vec![]),
        ];
        for (g, case, expected) in want {
            assert_eq!(upstream(step(doc, g, "search", Some(case))), expected, "{g} {case}");
        }
        assert_eq!(
            step(doc, "modes-a", "search", Some("rss"))["upstream"][1]["body"],
            format!("username={USER}&password={PASS}&keeplogged=1")
        );
        assert_eq!(
            step(doc, "creds-escape", "add", None)["upstream"][1]["body"],
            "username=+dredgr+user%26%3D%2B%C3%A9+&password=p%40ss+w%26rd%3D%2B%25%3B%C3%A9&keeplogged=1"
        );
        assert_eq!(upstream(step(doc, "login", "search", Some("second"))), one("&searchstr=Some+Album"));
        for (g, case) in [("login", "renewed"), ("bad-creds-warm", "keyword"), ("wrong-creds-warm", "keyword")] {
            assert_eq!(upstream(step(doc, g, "search", Some(case))), relogged("&searchstr=Some+Album"), "{g}");
        }
        let file = |q: &str| vec![("GET".to_string(), format!("/{FILES}?action=download&{q}"))];
        let grabs = |g: &str| {
            all(doc, g, "grab")
                .into_iter()
                .map(|s| (s["status"].as_u64().unwrap_or(0), upstream(s)))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            grabs("token-preferred"),
            [
                (200, file("id=9102")),
                (200, file("id=9101&usetoken=1")),
                (200, file("id=9507")),
                (500, file("id=9101&usetoken=1"))
            ]
        );
        assert_eq!(grabs("token-required"), [(200, file("id=9101&usetoken=1")), (500, file("id=9101&usetoken=1"))]);
        for g in ["token-enough", "token-large", "token-here", "token-broken"] {
            assert_eq!(grabs(g), [(500, file("id=9101&usetoken=1"))], "{g}");
        }
        assert_eq!(grabs("rows"), [(200, file("id=9102")), (200, file("id=9105"))]);
    }

    /// The requests: `ajax.php?action=browse&order_by=time&order_way=desc`, then `searchstr`,
    /// `filter_cat[1]` (Audio) or `[2]` (PC) for those exactly (custom ones too, subcategories
    /// ask nothing), a music search's `artistname` (not `VA`), `groupname`, `recordlabel` (no
    /// year); the rest as every site on the base ([`common_asks`]). A cookie setting is sent as
    /// given, never logs in, and wins over credentials.
    #[test]
    fn dicmusic_asks_prowlarrs_requests() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        common_asks(&doc);
        let want: Vec<(&str, &str, Vec<Ask>)> = vec![
            ("modes-b", "music-artist", one("&artistname=Some+Artist")),
            ("modes-b", "music-label", one("&recordlabel=Some+Label")),
            (
                "modes-b",
                "music-all",
                one("&searchstr=Live&artistname=Some+%26+Artist&groupname=Some.Album&recordlabel=Lab+el"),
            ),
            ("modes-b", "music-va", one("&groupname=Some+Album")),
            ("modes-b", "music-year", one("")),
            ("cats-a", "audio-mp3", vec![]),
            ("cats-a", "pc", one("&filter_cat[2]=1")),
            ("cats-a", "pc-sub", vec![]),
            ("cats-a", "both", one("&filter_cat[1]=1&filter_cat[2]=1")),
            ("cats-b", "custom-2", one("&filter_cat[2]=1")),
            ("cats-b", "movies", vec![]),
            ("cats-b", "part-mapped", one("&filter_cat[1]=1")),
        ];
        for (g, case, expected) in want {
            assert_eq!(upstream(step(&doc, g, "search", Some(case))), expected, "{g} {case}");
        }
        assert_eq!(upstream(step(&doc, "cats-a", "search", Some("audio"))), relogged("&filter_cat[1]=1"));
        for (g, kind, case) in [
            ("cookie", "add", None),
            ("cookie", "search", Some("rss")),
            ("cookie", "grab", None),
            ("cookie-spaces", "search", Some("rss")),
            ("cookie-and-creds", "add", None),
        ] {
            let s = step(&doc, g, kind, case);
            assert_eq!(
                cookies(s),
                ["session=dredgr-session-fake-0009; other=x"],
                "{g} {kind}: a cookie setting sent as given, spaces too"
            );
            assert!(upstream(s).iter().all(|(m, _)| m == "GET"), "{g} {kind}: no login");
        }
        assert_eq!(
            (
                step(&doc, "cookie", "search", Some("ended"))["status"].as_u64(),
                upstream(step(&doc, "cookie", "search", Some("ended"))).len()
            ),
            (Some(429), 1)
        );
        for case in ["bad-creds", "wrong-creds"] {
            assert_eq!(
                upstream(step(&doc, "cookie-bad-creds", "search", Some(case))),
                one("&searchstr=Some+Album"),
                "{case}"
            );
        }
    }

    /// Rows as every site on the base reads them: newest first (ties in the site's order) by a
    /// torrent's `time` read as UTC (a `Z` or an offset honoured), a one-row group's `groupTime`
    /// as whole seconds (spaces and a sign allowed), else as a date in Prowlarr's local time;
    /// every row, no RSS cut, no term filter. Categories by name in any case (an unknown name,
    /// an empty one or a number: left out). Titles `Artist - Album (Year) [Format Encoding]
    /// [Media]` HTML-decoded once, whole, ` [Cue]`; a one-row group its name. Posters: the
    /// group's `cover`, absolute when it starts `http` (case kept), else joined to the address.
    /// Tokens required leave out what can use none and is not free.
    pub(in super::super) fn common_rows(doc: &Value) {
        let rss = step(doc, "rows", "search", Some("rss"));
        assert_eq!(
            order(rss),
            [
                9102, 9101, 9104, 9105, 9106, 9207, 9206, 9204, 9203, 9202, 9201, 9302, 9301, 9103, 9507, 9506, 9505,
                9501, 9502, 9503
            ]
        );
        let titles: Vec<&str> =
            [9101, 9201, 9204, 9301, 9501].iter().map(|&id| item(rss, id)["title"].as_str().unwrap_or("")).collect();
        assert_eq!(
            titles,
            [
                "Some Artist - Some Album (2024) [FLAC Lossless] [CD] [Cue]",
                "Simon & Garfunkel - Café <Live> \"Quoted\" (2022) [FLAC & x Lossless] [CD]",
                "Simon & Garfunkel - Café <Live> \"Quoted\" (2022) [MP3 V2 (VBR)] [WEB]",
                "Some Vendor - Some App 2.0 (2025) [ ] []",
                "Single Album & Co",
            ]
        );
        assert_eq!(
            (item(rss, 9101)["pubDate"].as_str(), item(rss, 9501)["pubDate"].as_str()),
            (Some("Tue, 10 Nov 2026 12:34:56 +0000"), Some("Tue, 11 Nov 2025 22:26:40 +0000"))
        );
        let base =
            item(rss, 9101)["guid"].as_str().and_then(|g| g.split("torrents.php").next()).unwrap_or("").to_string();
        let covers: Vec<Option<&str>> =
            [9101, 9201, 9301, 9501, 9507].iter().map(|&id| item(rss, id)["attr:coverurl"].as_str()).collect();
        assert_eq!(
            covers,
            [
                Some("https://img.test/cover/901.jpg"),
                Some(format!("{base}static/covers/902.jpg").as_str()),
                None,
                None,
                Some("https://img.test/cover/957.jpg")
            ]
        );
        let factors: Vec<(&str, &str)> = [9101, 9102, 9103, 9104, 9105, 9203, 9506]
            .iter()
            .map(|&id| {
                (
                    item(rss, id)["attr:downloadvolumefactor"].as_str().unwrap_or(""),
                    item(rss, id)["attr:uploadvolumefactor"].as_str().unwrap_or(""),
                )
            })
            .collect();
        assert_eq!(factors, [("1", "1"), ("0", "1"), ("0", "0"), ("0", "1"), ("1", "1"), ("0", "1"), ("0", "0")]);
        assert_eq!(
            order(step(doc, "token-required", "search", Some("rss"))),
            [9102, 9101, 9104, 9105, 9207, 9206, 9204, 9203, 9202, 9201, 9301, 9103, 9506, 9505, 9501, 9502, 9503]
        );
        for (g, case, n) in [
            ("paging", "rss", 80),
            ("paging", "limit-big", 80),
            ("paging", "limit-small", 80),
            ("filter", "none", 20),
            ("cat-empty", "cat-empty", 5),
            ("cat-number", "cat-number", 5),
            ("s-name-null", "s-name-null", 0),
            ("torrents-empty", "torrents-empty", 0),
        ] {
            assert_eq!(items(step(doc, g, "search", Some(case))).len(), n, "{g} {case}");
        }
        let one = |g: &str, id: i64| item(step(doc, g, "search", Some(g)), id).clone();
        let title = |g: &str| one(g, 9101)["title"].as_str().unwrap_or("").to_string();
        for (g, t) in [
            ("format-null", "Some Artist - Some Album (2024) [ Lossless] [CD] [Cue]"),
            ("format-entities", "Some Artist - Some Album (2024) [A's &amp; B\u{a0}C A &unknown; Lossless] [CD] [Cue]"),
            ("format-number", "Some Artist - Some Album (2024) [7 Lossless] [CD] [Cue]"),
            ("encoding-spaced", "Some Artist - Some Album (2024) [FLAC   24bit  ] [CD] [Cue]"),
            ("media-null", "Some Artist - Some Album (2024) [FLAC Lossless] [] [Cue]"),
            ("media-entity", "Some Artist - Some Album (2024) [FLAC Lossless] [CD <Promo>] [Cue]"),
            ("rel-year", "Some Artist - Some Album (2024) [FLAC Lossless] [CD] [Cue]"),
            ("artist-null", " - Some Album (2024) [FLAC Lossless] [CD] [Cue]"),
            ("artist-entities", "A's &amp; B\u{a0}C - Some Album (2024) [FLAC Lossless] [CD] [Cue]"),
            ("name-blank", "Some Artist -    (2024) [FLAC Lossless] [CD] [Cue]"),
            ("year-null", "Some Artist - Some Album () [FLAC Lossless] [CD] [Cue]"),
            ("year-float", "Some Artist - Some Album (2024.0) [FLAC Lossless] [CD] [Cue]"),
        ] {
            assert_eq!(title(g), t, "{g}");
        }
        assert_eq!(one("s-name-entities", 9501)["title"], "A's &amp; B\u{a0}C");
        for (g, date) in [
            ("time-iso", "Tue, 10 Nov 2026 12:34:56 +0000"),
            ("time-z", "Tue, 10 Nov 2026 12:34:56 +0000"),
            ("time-offset", "Tue, 10 Nov 2026 11:34:56 +0000"),
            ("time-date", "Tue, 10 Nov 2026 00:00:00 +0000"),
            ("time-fraction", "Tue, 10 Nov 2026 12:34:56 +0000"),
        ] {
            assert_eq!(one(g, 9101)["pubDate"], date, "{g}");
        }
        for (g, date) in [
            ("s-gt-spaced", "Tue, 11 Nov 2025 22:26:40 +0000"),
            ("s-gt-neg", "Wed, 31 Dec 1969 23:59:55 +0000"),
            ("s-gt-date", "Tue, 10 Nov 2026 12:00:00 +0100"),
        ] {
            assert_eq!(one(g, 9501)["pubDate"], date, "{g}");
        }
        let cover = |g: &str| one(g, 9101)["attr:coverurl"].as_str().unwrap_or("").to_string();
        let at = |g: &str| {
            item(step(doc, g, "search", Some(g)), 9101)["guid"]
                .as_str()
                .and_then(|u| u.split("torrents.php").next())
                .unwrap_or("")
                .to_string()
        };
        assert_eq!(one("cover-null", 9101)["attr:coverurl"], Value::Null);
        for (g, rest) in [
            ("cover-relative", "static/covers/901.jpg"),
            ("cover-rooted", "static/covers/901.jpg"),
            ("cover-upper", "HTTPS://img.test/cover/901.jpg"),
            ("cover-number", "7"),
        ] {
            assert_eq!(cover(g), format!("{}{rest}", at(g)), "{g}");
        }
        assert_eq!(cover("cover-query"), "https://img.test/cover.php?id=901&s=2");
        assert_eq!(
            (one("seed-neg", 9101)["attr:seeders"].as_str(), one("seed-neg", 9101)["attr:peers"].as_str()),
            (Some("-3"), Some("1"))
        );
        assert_eq!(one("leech-sum", 9101)["attr:peers"], "-2147483631");
        assert_eq!(one("size-neg", 9101)["size"], "-5");
        assert!(one("gid-float", 9101)["guid"].as_str().is_some_and(|g| g.ends_with("?id=901.5&torrentid=9101")));
    }

    /// Rows as every site on the base reads them ([`common_rows`]); DICMusic's categories: none
    /// or containing "Select Category" Music, `Audio` (not its name) left out, the requested
    /// categories kept.
    #[test]
    fn dicmusic_reads_rows_as_observed() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        common_rows(&doc);
        let rss = step(&doc, "rows", "search", Some("rss"));
        let cats: Vec<&str> = [9202, 9203, 9204, 9206, 9207, 9302, 9502, 9503]
            .iter()
            .map(|&id| item(rss, id)["category"].as_str().unwrap_or(""))
            .collect();
        assert_eq!(
            cats,
            [
                "3000,100001",
                "3000,100001",
                "4000,100002",
                "3000,100001",
                "3000,100001",
                "4000,100002",
                "4000,100002",
                "3000,100001"
            ]
        );
        for (g, case, n) in
            [("cats-a", "audio", 16), ("cats-a", "pc", 4), ("cats-a", "both", 20), ("cat-audio", "cat-audio", 5)]
        {
            assert_eq!(items(step(&doc, g, "search", Some(case))).len(), n, "{g} {case}");
        }
    }

    /// Failures every site on the base meets alike: a status other than 200 (5xx asked again),
    /// a redirect, an answer not of `application/json` (a charset allowed), JSON Newtonsoft
    /// refuses (the wrong kind for a typed field, no `results`) fail the search and back
    /// the indexer off; a status other than `success` (case kept), no `response` or no rows are
    /// no releases. A one-row group's `groupTime` neither whole seconds nor a date
    /// ("yesterday", "2 hours ago", a fraction, empty) fails the search. A login that brings no
    /// session refuses the add, `forceSave` too; so do the adds of `adds` (no credentials) and
    /// the forced adds of `forced`.
    pub(in super::super) fn common_fails(doc: &Value, clock: &Value, adds: &[&str], forced: &[&str]) {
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
                    step(doc, g, "search", Some("keyword"))["status"].as_u64(),
                    step(doc, g, "search", Some("after"))["status"].as_u64()
                ),
                (Some(429), Some(429)),
                "{g}"
            );
        }
        assert_eq!(
            (
                step(doc, "bom", "search", Some("keyword"))["status"].as_u64(),
                step(doc, "bom", "search", Some("after"))["status"].as_u64()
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
            let s = step(doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), items(s).len()), (Some(200), 0), "{g}");
        }
        for g in ["trailing-comma", "comment", "charset", "pages-text"] {
            assert_eq!(items(step(doc, g, "search", Some("keyword"))).len(), 6, "{g}");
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
            "flag-text",
            "missing",
            "gid-null",
            "max-text",
            "tags-text",
            "torrents-null",
            "s-gt-null",
            "s-gt-text",
            "s-gt-ago",
            "s-gt-big",
            "s-gt-fraction",
            "s-gt-empty",
            "s-size-null",
            "s-seed-text",
        ] {
            assert_eq!(step(doc, case, "search", Some(case))["status"], 429, "{case}");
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
                    step(doc, g, "grab", None)["status"].as_u64(),
                    step(doc, g, "search", Some("after"))["status"].as_u64()
                ),
                (Some(status), Some(after)),
                "{g}"
            );
        }
        for g in adds {
            assert_eq!(
                (step(doc, g, "add", None)["status"].as_u64(), upstream(step(doc, g, "add", None)).len()),
                (Some(400), 0),
                "{g}"
            );
        }
        for g in forced {
            assert_eq!(step(doc, g, "force", None)["status"], 400, "{g}");
        }
        assert_eq!(step(doc, "login-wrong-force", "add", None)["status"], 400);
        for (g, backoff, asks) in [
            ("c-401", 60, 3),
            ("c-403", 60, 1),
            ("c-429", 3600, 1),
            ("c-429-after", 300, 1),
            ("c-503", 60, 3),
            ("c-login-wrong", 60, 3),
        ] {
            let s = step(clock, g, "search", Some("limited"));
            assert_eq!((s["indexer_status"]["backoff_s"].as_i64(), upstream(s).len()), (Some(backoff), asks), "{g}");
        }
        for (g, asks) in [("c-401", 3), ("c-403", 3), ("c-429", 1), ("c-503", 1)] {
            assert_eq!(
                upstream(step(clock, g, "search", Some("after"))).len(),
                asks,
                "{g}: a failure the parser sees (401, 403) drops the session"
            );
        }
    }

    /// Failures as every site on the base ([`common_fails`]); a blank cookie refuses the add,
    /// and a cookie and credentials on a site the cookie is not a session of.
    #[test]
    fn dicmusic_fails_as_observed() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        let clock = golden(&super::TRACKER, Phase::Clocked);
        common_fails(
            &doc,
            &clock,
            &["add-none", "add-user-only", "add-blank", "add-cookie-blank", "add-none-force"],
            &["login-500", "login-403", "login-429", "login-json", "login-banned", "cookie-and-creds"],
        );
    }
}
