//! GreatPosterWall: the model of its site and the case table, on the Gazelle base. The protocol
//! as Prowlarr 2.7.0.5723's `Indexers/Definitions/Gazelle/*.cs` and `GreatPosterWall.cs` speak
//! it: a login by form, `POST <base>login.php` with `username`, `password` and `keeplogged=1`,
//! whose cookies are the session (or, for an account with two-factor login, a `cookie` setting
//! sent as given); every search is
//! `GET <base>ajax.php?action=browse&order_by=time&order_way=desc[&searchstr=..]
//! [&filter_cat[1]=1][&freetorrent=1]`, redirects not followed (a redirect means the session
//! ended); the answer `{"status": "success", "response": {"results": [{group.., "torrents":
//! [..]}]}}` read by Newtonsoft. A torrent's link is `torrents.php?action=download&id=<id>`
//! (`&usetoken=1` when a freeleech token is to be spent), fetched with the session's cookies;
//! with tokens "preferred" an HTML answer saying no token can be used is asked again without
//! `usetoken`. No account and no public API page here: Gazelle's usual answers are assumed (a
//! login answered `302` to `index.php` with the `session` cookie, a wrong one the login page
//! again; pages without a session `302` to `login.php`; numbers as numbers, the time
//! `yyyy-MM-dd HH:mm:ss` in China's time as Prowlarr reads it); the recording shows only what
//! Prowlarr does with them.
//!
//! The credentials and cookies are fake; their dashes keep them from looking like secrets to the
//! pre-push check.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "greatposterwall",
    implementation: "GreatPosterWall",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

pub(super) const USER: &str = "dredgr-user";
pub(super) const PASS: &str = "dredgr-pass-fake-0000-0003";
/// The session cookie the login hands out, and another for a session renewed.
pub(super) const SESSION: &str = "session=dredgr-session-fake-0001";
pub(super) const SESSION2: &str = "session=dredgr-session-fake-0002";
/// The cookie setting of an account with two-factor login.
pub(super) const COOKIE: &str = "session=dredgr-session-fake-0009; other=x";

pub(super) const LOGIN: &str = "login.php";
pub(super) const AJAX: &str = "ajax.php";
pub(super) const FILES: &str = "torrents.php";

/// What the site says on a file asked with a token it cannot spend (one of Prowlarr's four).
pub(super) const NO_TOKENS: &str =
    "<html><body><p>You do not have any freeleech tokens left. Please use the regular DL link.</p></body></html>";

/// The settings of a login by username and password, and `extra`.
pub(super) fn creds(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("username", json!(USER)), ("password", json!(PASS))];
    s.extend(extra.iter().cloned());
    s
}

/// A torrent as the API sends it: every field of Prowlarr's `GreatPosterWallTorrent`.
pub(super) fn torrent(id: u32, file: &str, resolution: &str, time: &str) -> Value {
    json!({
        "torrentId": id, "editionId": 1, "remasterYear": 2024, "remasterTitle": "", "remasterCustomTitle": "", "scene": false, "jinzhuan": false,
        "fileCount": 3, "time": time, "size": 4_294_967_296u64 + u64::from(id), "snatches": 140, "seeders": 25, "leechers": 4,
        "isFreeleech": false, "isNeutralLeech": false, "freeType": "0", "isPersonalFreeleech": false, "canUseToken": true, "hasSnatched": false,
        "resolution": resolution, "source": "WEB", "codec": "x264", "container": "MKV", "processing": "Encode", "chineseDubbed": "", "specialSub": "",
        "subtitles": "chinese_simplified,english", "fileName": file, "releaseGroup": "GRP",
    })
}

/// A movie group as the API sends it: every field of Prowlarr's `GreatPosterWallResult`.
pub(super) fn group(id: u32, name: &str, imdb: &str, torrents: Vec<Value>) -> Value {
    json!({
        "groupId": id, "groupName": name, "groupSubName": "某电影", "cover": format!("https://img.test/cover/{id}.jpg"), "tags": ["drama", "crime"],
        "bookmarked": false, "groupYear": 2024, "releaseType": "1", "groupTime": "1731240000", "maxSize": 8_589_934_592u64,
        "totalSnatched": 300, "totalSeeders": 50, "totalLeechers": 8, "imdbId": imdb, "imdbRating": "8.1", "imdbVote": "1000",
        "doubanId": "1292052", "doubanRating": "9.7", "doubanVote": "2000", "rtRating": "91%", "region": "USA", "torrents": torrents,
    })
}

/// The groups of the `rows` group, in the site's order (not by date): every resolution's
/// category, every free type and flag, tokens, cover and IMDb shapes, names with entities and
/// spaces, two torrents of one time.
pub(super) fn groups_full() -> Vec<Value> {
    let mut a = vec![
        torrent(9101, "Some.Film.2024.1080p.WEB-DL.x264-GRP", "1080p", "2026-11-10 12:34:56"),
        torrent(9102, "Some.Film.2024.2160p.WEB-DL.x265-GRP", "2160p", "2026-11-12 08:00:00"),
        torrent(9103, "Some.Film.2024.720p.BluRay.x264-GRP", "720p", "2026-11-01 00:00:00"),
        torrent(9104, "Some.Film.2024.480p.DVDRip-GRP", "480p", "2026-11-10 12:34:56"),
    ];
    let mut b = vec![
        torrent(9201, "Other.Film.2023.1080i.HDTV-GRP", "1080i", "2026-11-05 10:00:00"),
        torrent(9202, "Other.Film.2023.576p.BDRip-GRP", "576p", "2026-11-06 11:00:00"),
        torrent(9203, "Other.Film.2023.1080P.BluRay-GRP", "1080P", "2026-11-07 12:00:00"),
        torrent(9204, "Other.Film.2023.Unknown-GRP", "", "2026-11-08 13:00:00"),
        torrent(9205, "Other.Film.2023.4K-GRP", "4K", "2026-11-09 14:00:00"),
    ];
    let mut c = vec![
        torrent(9301, "Café &amp; &lt;Spécial&gt; &quot;Quoted&quot; 2022 1080p", "1080p", "2026-11-03 15:00:00"),
        torrent(9302, "  Spaced.Film.2022.720p-GRP  ", "720p", "2026-11-04 16:00:00"),
        torrent(9303, "Plain Film 2022", "1080p", "2026-11-02 17:00:00"),
        torrent(9304, "Free.Film.2022.1080p-GRP", "1080p", "2026-11-11 18:00:00"),
        torrent(9305, "Free.Film.2022.2160p-GRP", "2160p", "2026-11-11 19:00:00"),
        torrent(9306, "Free.Film.2022.720p-GRP", "720p", "2026-11-11 20:00:00"),
        torrent(9307, "Free.Film.2022.480p-GRP", "480p", "2026-11-11 21:00:00"),
        torrent(9308, "Free.Film.2022.576p-GRP", "576p", "2026-11-11 22:00:00"),
        torrent(9309, "Free.Film.2022.1080i-GRP", "1080i", "2026-11-11 23:00:00"),
        torrent(9310, "Free.Film.2022.Remux-GRP", "1080p", "2026-11-11 23:30:00"),
    ];
    // Prowlarr's free types: 11, 12, 13 fractions, 1 free, 2 free and neutral.
    for (i, ft) in ["11", "12", "13", "1", "2", "7"].iter().enumerate() {
        c[3 + i]["freeType"] = json!(ft);
    }
    a[1]["isFreeleech"] = json!(true);
    a[2]["isNeutralLeech"] = json!(true);
    a[3]["isPersonalFreeleech"] = json!(true);
    b[0]["canUseToken"] = json!(false);
    b[1]["canUseToken"] = json!(false);
    b[1]["isFreeleech"] = json!(true);
    c[9]["isFreeleech"] = json!(true);
    c[9]["freeType"] = json!("12");
    a[0]["scene"] = json!(true);
    b[2]["seeders"] = json!(0);
    b[2]["leechers"] = json!(0);
    b[2]["snatches"] = json!(0);
    b[2]["fileCount"] = json!(0);
    let mut groups = vec![
        group(901, "Some Film", "tt0111161", a),
        group(902, "Other Film", "", b),
        group(903, "Café &amp; Film", "tt12345678", c),
    ];
    groups[1]["cover"] = json!("static/covers/902.jpg");
    groups[2]["cover"] = json!("");
    groups[1]["imdbId"] = Value::Null;
    groups
}

/// The site's answer to a search: `groups` of torrents.
pub(super) fn answer(groups: &[Value]) -> String {
    json!({"status": "success", "response": {"currentPage": 1, "pages": 1, "results": groups}}).to_string()
}

/// The route of every search answered `status` with `body`, needing the session.
pub(super) fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": AJAX, "status": status, "content_type": content_type, "body": body, "needs_session": true})
}

/// The login route: `302` to `index.php` with the session cookie, as Gazelle answers it.
pub(super) fn login_ok() -> Value {
    json!({"method": "POST", "path": LOGIN, "status": 302, "content_type": "text/html; charset=UTF-8", "headers": [["Location", "index.php"]], "body": "", "login": true})
}

/// The login page again: Gazelle's answer to wrong credentials (no cookie).
pub(super) fn login_wrong() -> Value {
    json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": "text/html; charset=UTF-8", "body": "<html><body><form action=\"login.php\" method=\"post\"><span class=\"warning\">Your username or password was incorrect.</span></form></body></html>"})
}

/// The site with `login` its login route, `cookie` its session, `search` the answer to every
/// search, a file at `torrents.php` for any torrent (`file`: its route, the session needed),
/// and pages without the session `302` to `login.php`.
pub(super) fn site_full(login: Value, cookie: &str, search: Value, file: Option<Value>) -> Value {
    let file = file.unwrap_or_else(|| json!({"method": "GET", "path": FILES, "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT, "needs_session": true}));
    let index = json!({"method": "GET", "path": "index.php", "status": 200, "content_type": "text/html; charset=UTF-8", "body": "<html><body>Welcome</body></html>", "needs_session": true});
    let login_page = json!({"method": "GET", "path": LOGIN, "status": 200, "content_type": "text/html; charset=UTF-8", "body": "<html><body><form action=\"login.php\" method=\"post\"></form></body></html>"});
    json!({"kind": "json", "total": 0, "routes": [login, login_page, index, file, search],
        "session": {"cookie": cookie, "logged_out": {"status": 302, "content_type": "text/html; charset=UTF-8", "headers": [["Location", "login.php"]], "body": ""}}})
}

/// The site answering every search with `search`.
pub(super) fn site_with(search: Value) -> Value {
    site_full(login_ok(), SESSION, search, None)
}

/// The site serving `groups` to every search.
pub(super) fn site(groups: &[Value]) -> Value {
    site_with(search_route(200, "application/json", &answer(groups)))
}

/// The site whose file route is `file` (asked with the session).
fn site_file(groups: &[Value], file: Value) -> Value {
    site_full(login_ok(), SESSION, search_route(200, "application/json", &answer(groups)), Some(file))
}

/// The first group: what most groups are served.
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
                    &format!("Many.Film.{i}.{k}.1080p-GRP"),
                    "1080p",
                    &format!("2026-11-{:02} {:02}:{:02}:00", 1 + i / 60, (i % 60) / 3, (i * 2 + k) % 60),
                )
            };
            group(1000 + i, &format!("Many Film {i}"), "tt0111161", vec![t(0), t(1)])
        })
        .collect()
}

fn groups() -> Vec<Group> {
    let (free_9102, token_spending_9309) = (0, 2);
    let mut g = vec![
        // Split so they run at once: Prowlarr waits 2 s between requests.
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
                search("tv-rss", &[("t", "tvsearch")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt0111161")]),
                search("music", &[("t", "music"), ("q", "Some Album")]),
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
                search("movies-uhd-sd", &[("t", "search"), ("cat", "2045,2030")]),
                search("custom", &[("t", "search"), ("cat", "100001")]),
            ],
        },
        Group {
            name: "cats-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&groups_full()) },
                Step::Add { force: false },
                search("tv", &[("t", "search"), ("cat", "5000")]),
                search("part-mapped", &[("t", "search"), ("cat", "2000,5040")]),
                search("movies-other", &[("t", "search"), ("cat", "2010")]),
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
            ],
        },
        Group {
            name: "free-only",
            settings: creds(&[("freeleechOnly", json!(true))]),
            steps: vec![
                Step::Site { site: site(&groups_full()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt0111161")]),
            ],
        },
        Group {
            name: "token-preferred",
            settings: creds(&[("useFreeleechToken", json!(1))]),
            steps: vec![
                Step::Site { site: site(&groups_full()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: free_9102 },
                Step::Grab { item: token_spending_9309 },
                Step::Site { site: tokens_refused(&groups_full(), NO_TOKENS) },
                Step::Grab { item: token_spending_9309 },
                Step::Site {
                    site: tokens_refused(&groups_full(), "<html><body>Your request is broken.</body></html>"),
                },
                Step::Grab { item: token_spending_9309 },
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
                Step::Grab { item: token_spending_9309 },
                Step::Site { site: tokens_refused(&groups_full(), NO_TOKENS) },
                Step::Grab { item: token_spending_9309 },
                search("after", &[("t", "search"), ("q", "Some Film")]),
            ],
        },
        Group {
            name: "cookie",
            settings: vec![("cookie", json!(COOKIE))],
            steps: vec![
                Step::Site {
                    site: site_full(
                        login_ok(),
                        "session=dredgr-session-fake-0009",
                        search_route(200, "application/json", &answer(&few())),
                        None,
                    ),
                },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                Step::Stored,
                Step::Site { site: site(&few()) },
                search("ended", &[("t", "search"), ("q", "Some Film")]),
                Step::Test,
            ],
        },
        Group {
            name: "cookie-and-creds",
            settings: creds(&[("cookie", json!(COOKIE))]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "cookie-spaces",
            settings: vec![("cookie", json!(" session=dredgr-session-fake-0009 ;  other=x ; "))],
            steps: vec![
                Step::Site {
                    site: site_full(
                        login_ok(),
                        "session=dredgr-session-fake-0009",
                        search_route(200, "application/json", &answer(&few())),
                        None,
                    ),
                },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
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
            name: "grab-session-ended",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Site {
                    site: site_full(login_ok(), SESSION2, search_route(200, "application/json", &answer(&few())), None),
                },
                Step::Grab { item: 0 },
                search("after", &[("t", "search"), ("q", "Some Film")]),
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
    ];
    for (name, settings, force) in [
        ("add-none", Vec::new(), false),
        ("add-user-only", vec![("username", json!(USER))], false),
        ("add-blank", vec![("username", json!("  ")), ("password", json!("  "))], false),
        ("add-cookie-blank", vec![("cookie", json!("  "))], false),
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
            // Latin-1 holds no Chinese: those characters are sent as JSON escapes.
            let text: String = answer(&few())
                .chars()
                .map(|c| if u32::from(c) > 0xFF { format!("\\u{:04x}", u32::from(c)) } else { c.to_string() })
                .collect();
            let mut r = search_route(
                200,
                "application/json; charset=iso-8859-1",
                &text.replacen("\"groupName\":\"", "\"groupName\":\"Caf\u{e9} ", 1),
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
    // Each in a group of its own: a failure backs the indexer off.
    let torrent_variants: [(&'static str, &'static str, Value); 52] = [
        ("id-text", "torrentId", json!("9101")),
        ("id-null", "torrentId", Value::Null),
        ("id-neg", "torrentId", json!(-1)),
        ("id-big", "torrentId", json!(4_000_000_000u64)),
        ("file-null", "fileName", Value::Null),
        ("file-empty", "fileName", json!("")),
        ("file-blank", "fileName", json!("   ")),
        ("file-number", "fileName", json!(42)),
        ("file-controls", "fileName", json!("Film\u{7f}A\u{85}B\u{1f}C\u{9f}D 2024")),
        ("file-entities", "fileName", json!("A&#39;s &amp;amp; B&nbsp;C &#x41; &unknown;")),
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
        ("seed-neg", "seeders", json!(-3)),
        ("seed-text", "seeders", json!("30")),
        ("seed-null", "seeders", Value::Null),
        ("seed-float", "seeders", json!(3.0)),
        ("leech-big", "leechers", json!(3_000_000_000u64)),
        ("leech-sum", "leechers", json!(2_147_483_640)),
        ("snatch-null", "snatches", Value::Null),
        ("files-null", "fileCount", Value::Null),
        ("free-number", "freeType", json!(11)),
        ("free-null", "freeType", Value::Null),
        ("free-spaced", "freeType", json!(" 12")),
        ("flag-text", "isFreeleech", json!("1")),
        ("flag-number", "isFreeleech", json!(1)),
        ("flag-null", "isFreeleech", Value::Null),
        ("neutral-text", "isNeutralLeech", json!("true")),
        ("token-null", "canUseToken", Value::Null),
        ("scene-number", "scene", json!(1)),
        ("res-null", "resolution", Value::Null),
        ("res-number", "resolution", json!(1080)),
        ("res-spaced", "resolution", json!(" 720p")),
        ("edition-text", "editionId", json!("x")),
        ("remaster-null", "remasterYear", Value::Null),
        ("extra-object", "extra", json!({"a": [1]})),
        ("missing", "seeders", json!("__missing__")),
        ("file-missing", "fileName", json!("__missing__")),
        ("time-missing", "time", json!("__missing__")),
        ("id-missing", "torrentId", json!("__missing__")),
        ("keys-upper", "FILENAME", json!("__upper__")),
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
                "freeType",
                "resolution",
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
        g.push(variant_group(case, &gs));
    }
    let group_variants: [(&'static str, &'static str, Value); 18] = [
        ("gid-text", "groupId", json!("901")),
        ("gid-null", "groupId", Value::Null),
        ("gid-float", "groupId", json!(901.5)),
        ("cover-null", "cover", Value::Null),
        ("cover-relative-slash", "cover", json!("/static/covers/901.jpg")),
        ("cover-http", "cover", json!("http://img.test/a b.jpg")),
        ("cover-text", "cover", json!("httpfoo")),
        ("imdb-bare", "imdbId", json!("0111161")),
        ("imdb-number", "imdbId", json!(111_161)),
        ("imdb-zero", "imdbId", json!("tt0000000")),
        ("imdb-upper", "imdbId", json!("TT0111161")),
        ("imdb-spaced", "imdbId", json!(" tt0111161")),
        ("imdb-text", "imdbId", json!("none")),
        ("year-text", "groupYear", json!("2024")),
        ("year-null", "groupYear", Value::Null),
        ("max-text", "maxSize", json!("big")),
        ("torrents-null", "torrents", Value::Null),
        ("torrents-empty", "torrents", json!([])),
    ];
    for (case, field, value) in group_variants {
        let mut gs = few();
        gs[0][field] = value;
        g.push(variant_group(case, &gs));
    }
    g
}

/// A group whose second site serves `gs`: one search of every kind after an add on a working
/// site.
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

/// The site serving `gs`, its files asked with a token answered `refusal` (HTML), without one
/// the file.
fn tokens_refused(gs: &[Value], refusal: &str) -> Value {
    let mut s = site(gs);
    let ids: Vec<u64> = gs
        .iter()
        .flat_map(|g| g["torrents"].as_array().expect("torrents").iter().map(|t| t["torrentId"].as_u64().expect("id")))
        .collect();
    let routes = s["routes"].as_array_mut().expect("routes");
    for id in ids {
        routes.insert(0, json!({"method": "GET", "path": FILES, "query": format!("action=download&id={id}&usetoken=1"), "status": 200, "content_type": "text/html; charset=utf-8", "body": refusal, "needs_session": true}));
    }
    s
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
    use super::{AJAX, FILES, LOGIN, PASS, USER};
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
            "the model changed: `cargo xt compare native greatposterwall`"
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

    /// The item of torrent `id`.
    fn item(s: &Value, id: i64) -> &Value {
        items(s)
            .iter()
            .find(|i| i["guid"].as_str().is_some_and(|g| g.ends_with(&format!("&torrentid={id}"))))
            .unwrap_or_else(|| panic!("no torrent {id}"))
    }

    /// The requests: `ajax.php?action=browse&order_by=time&order_way=desc`, then `freetorrent`,
    /// `searchstr` (dots as spaces, the IMDb id in place of the term), `filter_cat[1]` only for a
    /// category mapped to the site's one; searches the caps lack ask nothing (TV, TMDb, year), as
    /// do pages past the first. No session after the add: the first search is redirected, logs in
    /// (`POST login.php`, the form as given, spaces kept) and asks again; a cookie setting never
    /// logs in, even with credentials.
    #[test]
    fn greatposterwall_asks_prowlarrs_requests() {
        let doc = golden(Phase::Cases);
        let base = format!("/{AJAX}?action=browse&order_by=time&order_way=desc");
        let one = |q: &str| vec![("GET".to_string(), format!("{base}{q}"))];
        let want: Vec<(&str, &str, Vec<Ask>)> = vec![
            ("modes-a", "q-dots", one("&searchstr=Some+Film+2024")),
            ("modes-a", "q-special", one("&searchstr=Caf%C3%A9++co+%2B1+quoted+a%27b-c+100%25+%E6%97%A5%E6%9C%AC")),
            ("modes-a", "spaces", one("&searchstr=lead++and+++trail")),
            ("modes-b", "movie-q-dots", one("&searchstr=Some+Film%3A+2024!")),
            ("modes-b", "movie-imdb-q", one("&searchstr=tt0111161")),
            ("modes-b", "movie-imdb-bare", one("&searchstr=tt0111161")),
            ("modes-b", "movie-tmdb", vec![]),
            ("modes-b", "movie-year", vec![]),
            ("modes-c", "tv-q", one("&searchstr=Some+Show+S01E02")),
            ("modes-c", "tv-imdb", vec![]),
            ("cats-a", "movies-hd", vec![]),
            ("cats-a", "custom", one("&filter_cat[1]=1")),
            ("cats-b", "tv", vec![]),
            ("cats-b", "movies-other", vec![]),
            ("paging", "limit-offset", vec![]),
            ("paging", "offset-only", vec![]),
            ("free-only", "movie-imdb", one("&freetorrent=1&searchstr=tt0111161")),
            ("cookie", "rss", one("")),
        ];
        for (g, case, expected) in want {
            assert_eq!(upstream(step(&doc, g, "search", Some(case))), expected, "{g} {case}");
        }
        let login = ("POST".to_string(), format!("/{LOGIN}"));
        assert_eq!(
            upstream(step(&doc, "cats-b", "search", Some("part-mapped"))),
            [one("&filter_cat[1]=1")[0].clone(), login.clone(), one("&filter_cat[1]=1")[0].clone()]
        );
        let first = &step(&doc, "modes-a", "search", Some("rss"))["upstream"][1];
        assert_eq!(first["body"], format!("username={USER}&password={PASS}&keeplogged=1"));
        assert_eq!(
            step(&doc, "creds-escape", "add", None)["upstream"][1]["body"],
            "username=+dredgr+user%26%3D%2B%C3%A9+&password=p%40ss+w%26rd%3D%2B%25%3B%C3%A9&keeplogged=1"
        );
        assert_eq!(upstream(step(&doc, "cookie-and-creds", "add", None)), one(""));
        assert_eq!(
            upstream(step(&doc, "login", "search", Some("renewed"))).len(),
            3,
            "a session the site ended is logged in again"
        );
        assert_eq!(
            (
                step(&doc, "cookie", "search", Some("ended"))["status"].as_u64(),
                upstream(step(&doc, "cookie", "search", Some("ended"))).len()
            ),
            (Some(429), 1),
            "with a cookie setting an ended session fails the search"
        );
        let file = |q: &str| vec![("GET".to_string(), format!("/{FILES}?action=download&{q}"))];
        let grabs = |g: &str| {
            all(&doc, g, "grab")
                .into_iter()
                .map(|s| (s["status"].as_u64().unwrap_or(0), upstream(s)))
                .collect::<Vec<_>>()
        };
        let refusal_not_asked_again =
            "`usetoken=1` on what can use a token and is not free; a refusal not asked again without it";
        assert_eq!(
            grabs("token-preferred"),
            [
                (200, file("id=9102")),
                (200, file("id=9309&usetoken=1")),
                (500, file("id=9309&usetoken=1")),
                (429, vec![])
            ],
            "{refusal_not_asked_again}"
        );
        assert_eq!(
            grabs("token-required"),
            [(200, file("id=9309&usetoken=1")), (500, file("id=9309&usetoken=1"))],
            "{refusal_not_asked_again}"
        );
        assert_eq!(grabs("rows"), [(200, file("id=9102")), (200, file("id=9308"))]);
    }

    /// Every step of kind `kind` in group `g`, in order.
    fn all<'a>(doc: &'a Value, g: &str, kind: &str) -> Vec<&'a Value> {
        let group = doc["groups"]
            .as_array()
            .expect("groups")
            .iter()
            .find(|x| x["name"] == g)
            .unwrap_or_else(|| panic!("no group {g}"));
        group["steps"].as_array().expect("steps").iter().filter(|s| s["step"] == kind).collect()
    }

    /// Rows: newest first by `time` read as UTC+8 (ties in the site's order), an RSS search
    /// cut to 50, other searches every row (no limit, no term filter); categories Movies plus
    /// HD for `1080p`, `1080i`, `720p` exactly, UHD for `2160p`, SD for anything else; the free
    /// flags give 0/1 (neutral 0/0), a known free type overrides them; titles HTML-decoded once
    /// and trimmed, a blank one left out; the cover made absolute against the site; IMDb ids
    /// only as `tt` and digits or digits; tokens required leave out what can use none.
    #[test]
    fn greatposterwall_reads_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let rss = step(&doc, "rows", "search", Some("rss"));
        assert_eq!(items(rss).len(), 19);
        let order: Vec<i64> = items(rss)
            .iter()
            .map(|i| i["guid"].as_str().and_then(|g| g.rsplit('=').next()).and_then(|x| x.parse().ok()).unwrap_or(0))
            .collect();
        assert_eq!(
            order,
            [
                9102, 9310, 9309, 9308, 9307, 9306, 9305, 9304, 9101, 9104, 9205, 9204, 9203, 9202, 9201, 9302, 9301,
                9303, 9103
            ]
        );
        assert_eq!(item(rss, 9102)["pubDate"], "Thu, 12 Nov 2026 00:00:00 +0000");
        let cats: Vec<&str> = [9101, 9102, 9104, 9201, 9203, 9204, 9205]
            .iter()
            .map(|&id| item(rss, id)["category"].as_str().unwrap_or(""))
            .collect();
        assert_eq!(cats, ["2000,2040", "2000,2045", "2000,2030", "2000,2040", "2000,2030", "2000,2030", "2000,2030"]);
        let factors: Vec<(&str, &str)> = [9101, 9102, 9103, 9104, 9304, 9305, 9306, 9307, 9308, 9309, 9310]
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
                ("0.75", "1"),
                ("0.5", "1"),
                ("0.25", "1"),
                ("0", "1"),
                ("0", "0"),
                ("1", "1"),
                ("0.5", "1")
            ]
        );
        assert_eq!(
            (item(rss, 9301)["title"].as_str(), item(rss, 9302)["title"].as_str()),
            (Some("Café & <Spécial> \"Quoted\" 2022 1080p"), Some("Spaced.Film.2022.720p-GRP"))
        );
        assert!(item(rss, 9201)["attr:coverurl"].as_str().is_some_and(|c| c.ends_with(":18100/static/covers/902.jpg")));
        assert_eq!(
            (
                item(rss, 9301)["attr:coverurl"].as_str(),
                item(rss, 9301)["attr:imdb"].as_str(),
                item(rss, 9201)["attr:imdb"].as_str()
            ),
            (None, Some("12345678"), None)
        );
        assert_eq!(
            item(rss, 9101)["comments"].as_str().and_then(|c| c.split_once("/torrents.php")).map(|x| x.1),
            Some("?id=901&torrentid=9101")
        );
        assert_eq!(
            (item(rss, 9101)["attr:minimumratio"].as_str(), item(rss, 9101)["attr:minimumseedtime"].as_str()),
            (Some("1"), Some("172800"))
        );
        for (g, case, n) in [
            ("paging", "rss", 50),
            ("paging", "movie-rss", 50),
            ("paging", "limit-big", 50),
            ("paging", "keyword", 80),
            ("paging", "limit-small", 80),
            ("filter", "none", 19),
            ("free-only", "rss", 19),
            ("token-required", "rss", 18),
            ("cats-a", "movies", 19),
            ("file-empty", "file-empty", 3),
            ("file-blank", "file-blank", 3),
        ] {
            assert_eq!(items(step(&doc, g, "search", Some(case))).len(), n, "{g} {case}");
        }
        let one = |g: &str| item(step(&doc, g, "search", Some(g)), 9101).clone();
        assert_eq!(one("file-entities")["title"], "A's &amp; B\u{a0}C A &unknown;");
        assert_eq!(one("time-date")["pubDate"], "Mon, 09 Nov 2026 16:00:00 +0000");
        assert_eq!(one("time-offset")["pubDate"], "Tue, 10 Nov 2026 03:34:56 +0000");
        assert_eq!(one("imdb-bare")["attr:imdb"], "0111161");
        assert!(one("imdb-upper")["attr:imdb"].is_null() && one("imdb-zero")["attr:imdb"].is_null());
        assert_eq!(one("res-spaced")["category"], "2000,2030");
        assert_eq!(one("free-spaced")["attr:downloadvolumefactor"], "1");
        assert_eq!(
            (one("seed-neg")["attr:seeders"].as_str(), one("seed-neg")["attr:peers"].as_str()),
            (Some("-3"), Some("1"))
        );
        assert_eq!(one("leech-sum")["attr:peers"], "-2147483631");
    }

    /// Failures: a status other than 200 (5xx asked again), a redirect, an answer not of
    /// `application/json` (a charset allowed), JSON Newtonsoft refuses (the wrong kind
    /// for a typed field, no `results`) fail the search and back the indexer off; a status
    /// other than `success` (case kept), no `response` or no rows are no releases. A grab
    /// failing (but 404, answered 410) backs off; a magnet is answered 301.
    #[test]
    fn greatposterwall_fails_as_observed() {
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
            "pages-text",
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
        for g in ["trailing-comma", "comment", "charset"] {
            assert_eq!(items(step(&doc, g, "search", Some("keyword"))).len(), 4, "{g}");
        }
        for case in [
            "id-big",
            "file-null",
            "time-null",
            "time-text",
            "time-number",
            "time-zero",
            "seed-float",
            "leech-big",
            "flag-text",
            "edition-text",
            "file-missing",
            "time-missing",
            "gid-float",
            "torrents-null",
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
            ("grab-session-ended", 500, 429),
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
        for g in ["add-none", "add-user-only", "add-blank", "add-cookie-blank", "add-none-force"] {
            assert_eq!(
                (step(&doc, g, "add", None)["status"].as_u64(), upstream(step(&doc, g, "add", None)).len()),
                (Some(400), 0),
                "{g}: what the validator refuses asks nothing"
            );
        }
        for g in ["login-500", "login-403", "login-429", "login-json", "login-banned", "cookie-and-creds"] {
            assert_eq!(
                step(&doc, g, "force", None)["status"],
                400,
                "{g}: a login failing refuses the add, `forceSave` too"
            );
        }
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
    }
}
