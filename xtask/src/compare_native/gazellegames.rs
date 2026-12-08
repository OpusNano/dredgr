//! GazelleGames: the model of its JSON API and the case table. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/GazelleGames.cs` speaks it (not the Gazelle base): no login;
//! every request carries the API key as `X-API-Key`; the test first asks
//! `api.php?request=quick_user` for the user's passkey, which the file links carry
//! (`torrents.php?action=download&id=<id>&authkey=prowlarr&torrent_pass=<passkey>`); a search is
//! `GET <base>api.php?request=search&search_type=torrents&empty_groups=filled&order_by=time
//! &order_way=desc[&searchstr=..|&groupname=..][&artistcheck[]=<platform>..][&freetorrent=1]
//! [&sizesmall=..][&sizeslarge=..]`, answered `{"status": "success", "response": {<group id>:
//! {"Artists": [..], "Torrents": {<torrent id>: {..}}, "Year": ..}}}` (`[]` for none). No account
//! and no page of the site: its answer to a wrong key (401 with a failure object), the fields
//! Prowlarr does not read and the time without a zone are assumed.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "gazellegames",
    implementation: "GazelleGames",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

pub(super) const KEY: &str = "dredgr-ggn-key-fake-0001";
const KEY2: &str = "dredgr-ggn-key-fake-0002";
/// The passkey the site gives the user, and the one after a reset.
pub(super) const PASSKEY: &str = "dredgr-ggn-pass-fake-0001";
const PASSKEY2: &str = "dredgr-ggn-pass-fake-0002";

pub(super) const API: &str = "api.php";
const BAD_KEY: &str = r#"{"status":"failure","error":"invalid API key"}"#;

fn key(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("apikey", json!(KEY))];
    s.extend(extra.iter().cloned());
    s
}

/// A torrent as the API sends it: every field of Prowlarr's `GazelleGamesTorrent` and a few of
/// the site's others.
fn torrent(id: u32, group: u32, title: &str, time: &str) -> Value {
    json!({
        "ID": id.to_string(), "GroupID": group.to_string(), "CategoryID": 1, "Format": "", "Encoding": "", "Language": "English", "Region": "",
        "RemasterYear": "", "RemasterTitle": "", "ReleaseTitle": title, "Miscellaneous": "", "Scene": 0, "Dupable": 0, "Time": time,
        "TorrentType": "Torrent", "FileCount": 3, "Size": (1_000_000_000u64 + u64::from(id)).to_string(), "Snatched": 10, "Seeders": 20, "Leechers": 2,
        "FreeTorrent": "0", "PersonalFL": false, "LowSeedFL": false, "GameDOXType": "", "Checked": 1, "Reported": false,
    })
}

/// A group as the API sends it: its platforms as `Artists`, its torrents by id.
fn group(id: u32, name: &str, year: Value, platforms: &[&str], torrents: Vec<Value>) -> Value {
    let artists: Vec<Value> =
        platforms.iter().enumerate().map(|(i, p)| json!({"id": (i + 1).to_string(), "name": p})).collect();
    let ts: serde_json::Map<String, Value> =
        torrents.into_iter().map(|t| (t["ID"].as_str().expect("ID").to_string(), t)).collect();
    json!({"ID": id.to_string(), "Name": name, "Year": year, "Artists": artists, "Torrents": ts, "WikiImage": format!("https://img.test/{id}.jpg")})
}

/// The groups of the `rows` group: every branch of Prowlarr's title, categories, factors and
/// filters.
fn groups_full() -> Vec<(u32, Value)> {
    let t = torrent;
    let mut g101 = vec![
        t(1001, 101, "Some.Game-GROUP", "2026-11-10 12:34:56"),
        t(1002, 101, "Some Game Update v1.2", "2026-11-11 08:00:00"),
        t(1003, 101, "Some Game Link", "2026-11-12 09:00:00"),
    ];
    g101[0]["Scene"] = json!(1);
    g101[0]["Miscellaneous"] = json!("Full ISO");
    g101[1]["RemasterTitle"] = json!("GOTY &amp; Edition");
    g101[1]["RemasterYear"] = json!("2012");
    g101[1]["Format"] = json!("Archive");
    g101[1]["Dupable"] = json!(1);
    g101[1]["GameDOXType"] = json!(" Update ");
    g101[1]["FreeTorrent"] = json!("1");
    g101[2]["TorrentType"] = json!("Link");
    let mut g102 = vec![
        t(1004, 102, "Console Game", "2026-11-09 10:00:00"),
        t(1005, 102, "Console Game DLC", "2026-11-09 10:00:00"),
    ];
    g102[0]["FreeTorrent"] = json!("2");
    g102[0]["Region"] = json!("PAL");
    g102[0]["Language"] = json!("");
    g102[1]["LowSeedFL"] = json!(true);
    g102[1]["Encoding"] = json!("Lossless");
    let mut g103 = vec![t(1006, 103, "Game Soundtrack", "2026-11-08 10:00:00")];
    g103[0]["CategoryID"] = json!(4);
    g103[0]["FreeTorrent"] = json!("Neutral");
    g103[0]["Format"] = json!("FLAC");
    g103[0]["Encoding"] = json!("24bit");
    let mut g104 = vec![t(1007, 104, "Port Game 2015 Remaster", "2026-11-07 10:00:00")];
    g104[0]["FreeTorrent"] = json!("3");
    g104[0]["PersonalFL"] = json!(true);
    let mut g105 =
        vec![t(1008, 105, "Some App", "2026-11-06 10:00:00"), t(1009, 105, "Some Book", "2026-11-06 09:00:00")];
    g105[0]["CategoryID"] = json!(2);
    g105[1]["CategoryID"] = json!(3);
    let mut g106 = vec![
        t(1010, 106, "Caf&eacute; &amp; &lt;Special&gt; \"Quoted\"", "2026-11-05 10:00:00"),
        t(1011, 106, "", "2026-11-05 09:00:00"),
    ];
    g106[0]["Language"] = json!("Eng &amp; Fr");
    g106[0]["Miscellaneous"] = json!("  ");
    g106[1]["FreeTorrent"] = json!("freeleech");
    let mut g107 = vec![
        t(1012, 107, "Zero Counts", "2026-11-04 10:00:00"),
        t(1013, 107, "Strasse \u{141}\u{f3}d\u{17a} \u{2603}", "2026-11-03 10:00:00"),
    ];
    for k in ["Seeders", "Leechers", "Snatched", "FileCount"] {
        g107[0][k] = json!(0);
    }
    g107[0]["Size"] = json!("0");
    g107[1]["FreeTorrent"] = json!("5");
    vec![
        (101, group(101, "Some Game", json!(2010), &["Windows"], g101)),
        (102, group(102, "Console Game", Value::Null, &["PlayStation 4"], g102)),
        (103, group(103, "Game Soundtrack", json!(2011), &[], g103)),
        (104, group(104, "Port Game", json!(2015), &["windows", "Linux"], g104)),
        (105, group(105, "Some App", json!(0), &[], g105)),
        (106, group(106, "Special", json!(2020), &["Amiga 500"], g106)),
        (107, group(107, "Misc", json!(2019), &["Nintendo DS", "Mac"], g107)),
        (
            108,
            json!({"ID": "108", "Name": "Empty", "Year": 2001, "Artists": [{"id": "1", "name": "Windows"}], "Torrents": []}),
        ),
    ]
}

fn ids(gs: &[(u32, Value)]) -> Vec<u64> {
    gs.iter()
        .flat_map(|(_, g)| {
            g["Torrents"]
                .as_object()
                .map(|t| t.keys().filter_map(|k| k.parse().ok()).collect::<Vec<u64>>())
                .unwrap_or_default()
        })
        .collect()
}

/// The site's answer to a search: `gs` by id, `[]` for none (as Gazelle writes an empty array).
fn answer(gs: &[(u32, Value)]) -> String {
    if gs.is_empty() {
        return json!({"status": "success", "response": []}).to_string();
    }
    let o: serde_json::Map<String, Value> = gs.iter().map(|(id, g)| (id.to_string(), g.clone())).collect();
    json!({"status": "success", "response": o}).to_string()
}

fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": API, "status": status, "content_type": content_type, "body": body, "needs_session": true})
}

/// The user's data (`quick_user`) answered `status` with `body`.
fn user_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": API, "query": "request=quick_user", "status": status, "content_type": content_type, "body": body, "needs_session": true})
}

fn user_ok(passkey: &str) -> Value {
    user_route(200, "application/json", &json!({"status": "success", "response": {"id": 4242, "username": "dredgr", "passkey": passkey, "authkey": "dredgr-ggn-auth-fake"}}).to_string())
}

/// A file's route: `id`'s file with `passkey`, answered `route` (status, type, body, headers).
fn file_route(id: u64, passkey: &str, route: &Value) -> Value {
    let mut r = route.clone();
    r["method"] = json!("GET");
    r["path"] = json!("torrents.php");
    r["query"] = json!(format!("action=download&id={id}&authkey=prowlarr&torrent_pass={passkey}"));
    r
}

fn file_ok() -> Value {
    json!({"status": 200, "content_type": "application/x-bittorrent", "body": TORRENT})
}

/// The site taking `key`, giving `passkey`'s user `user`, `search` the answer to every search,
/// the routes of `files` first, then a file for every torrent of `gs` with `passkey`; a file
/// asked with any other passkey 403, a request without the key 401.
fn site_full(key: &str, passkey: &str, gs: &[(u32, Value)], search: Value, user: Value, files: Vec<Value>) -> Value {
    let mut routes = files;
    for id in ids(gs) {
        routes.push(file_route(id, passkey, &file_ok()));
    }
    routes.push(json!({"method": "GET", "path": "torrents.php", "status": 403, "content_type": "text/html; charset=utf-8", "body": "<html><body>Invalid passkey</body></html>"}));
    routes.push(user);
    routes.push(search);
    json!({"kind": "json", "total": 0, "routes": routes,
        "session": {"cookie": "ggn_unused=1", "header": ["x-api-key", key],
            "logged_out": {"status": 401, "content_type": "application/json", "body": BAD_KEY}}})
}

fn site_with(search: Value) -> Value {
    site_full(KEY, PASSKEY, &few(), search, user_ok(PASSKEY), Vec::new())
}

fn site_user(user: Value) -> Value {
    site_full(KEY, PASSKEY, &few(), search_route(200, "application/json", &answer(&few())), user, Vec::new())
}

fn site(gs: &[(u32, Value)]) -> Value {
    site_full(KEY, PASSKEY, gs, search_route(200, "application/json", &answer(gs)), user_ok(PASSKEY), Vec::new())
}

fn few() -> Vec<(u32, Value)> {
    groups_full()[..1].to_vec()
}

/// `n` groups of one torrent each, a minute apart.
fn many(n: u32) -> Vec<(u32, Value)> {
    (0..n)
        .map(|i| {
            (
                2000 + i,
                group(
                    2000 + i,
                    &format!("Many Game {i}"),
                    json!(2020),
                    &["Windows"],
                    vec![torrent(
                        20_000 + i,
                        2000 + i,
                        &format!("Many Game {i}"),
                        &format!("2026-11-{:02} {:02}:{:02}:00", 1 + i / 600, (i / 60) % 10, i % 60),
                    )],
                ),
            )
        })
        .collect()
}

fn groups() -> Vec<Group> {
    let add = |s: Value| vec![Step::Site { site: s }, Step::Add { force: false }];
    let with = |mut steps: Vec<Step>, more: Vec<Step>| {
        steps.extend(more);
        steps
    };
    let mut g = vec![
        Group {
            name: "modes-a",
            settings: key(&[]),
            steps: with(
                add(site(&few())),
                vec![
                    Step::Caps,
                    search("rss", &[("t", "search")]),
                    search("keyword", &[("t", "search"), ("q", "Some Game")]),
                    search("q-dots", &[("t", "search"), ("q", "Some.Game.2010")]),
                    search("q-special", &[("t", "search"), ("q", "Café & co +1 \"quoted\" a’b–c 100% 日本")]),
                    search("spaces", &[("t", "search"), ("q", "  lead  and   trail  ")]),
                    search("short", &[("t", "search"), ("q", "a")]),
                ],
            ),
        },
        Group {
            name: "modes-b",
            settings: key(&[]),
            steps: with(
                add(site(&few())),
                vec![
                    search("movie-q", &[("t", "movie"), ("q", "Some Film")]),
                    search("tv-q", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
                    search("tv-rss", &[("t", "tvsearch")]),
                    search("music-q", &[("t", "music"), ("q", "Some Album"), ("artist", "Some Artist")]),
                    search("book-q", &[("t", "book"), ("q", "Some Book")]),
                    search("imdb", &[("t", "movie"), ("imdbid", "tt0111161")]),
                ],
            ),
        },
        Group {
            name: "cats-a",
            settings: key(&[]),
            steps: with(
                add(site(&groups_full())),
                vec![
                    search("pc-games", &[("t", "search"), ("cat", "4050")]),
                    search("console", &[("t", "search"), ("cat", "1000")]),
                    search("ps4", &[("t", "search"), ("cat", "1180")]),
                    search("books", &[("t", "search"), ("cat", "7000")]),
                    search("audio", &[("t", "search"), ("cat", "3000")]),
                    search("mixed", &[("t", "search"), ("q", "Some Game"), ("cat", "1010,4060,7020")]),
                ],
            ),
        },
        Group {
            name: "cats-b",
            settings: key(&[]),
            steps: with(
                add(site(&groups_full())),
                vec![
                    search("custom-windows", &[("t", "search"), ("cat", "117000")]),
                    search("custom-games", &[("t", "search"), ("cat", "100001")]),
                    search("unmapped", &[("t", "search"), ("cat", "2000")]),
                    search("part-mapped", &[("t", "search"), ("cat", "1030,5000")]),
                    search("pc", &[("t", "search"), ("cat", "4000")]),
                ],
            ),
        },
        Group {
            name: "paging",
            settings: key(&[]),
            steps: with(
                add(site(&many(130))),
                vec![
                    search("rss", &[("t", "search")]),
                    search("keyword", &[("t", "search"), ("q", "Many Game")]),
                    search("limit-offset", &[("t", "search"), ("q", "Many Game"), ("limit", "20"), ("offset", "40")]),
                    search("offset-only", &[("t", "search"), ("offset", "100")]),
                    search("limit-small", &[("t", "search"), ("q", "Many Game"), ("limit", "2")]),
                    search("limit-big", &[("t", "search"), ("limit", "500")]),
                ],
            ),
        },
        Group {
            name: "sizes",
            settings: key(&[]),
            steps: with(
                add(site(&groups_full())),
                vec![
                    search("min", &[("t", "search"), ("minsize", "1048576")]),
                    search("max", &[("t", "search"), ("maxsize", "1000000012")]),
                    search("small", &[("t", "search"), ("minsize", "1000"), ("maxsize", "1000")]),
                    search(
                        "range",
                        &[("t", "search"), ("q", "Some Game"), ("minsize", "5242880"), ("maxsize", "1000000005")],
                    ),
                ],
            ),
        },
        Group {
            name: "rows",
            settings: key(&[]),
            steps: with(
                add(site(&groups_full())),
                vec![
                    search("rss", &[("t", "search")]),
                    Step::Grab { item: 0 },
                    Step::Grab { item: 4 },
                    Step::Stored,
                    search("keyword", &[("t", "search"), ("q", "zzz")]),
                ],
            ),
        },
        Group {
            name: "group-names",
            settings: key(&[("searchGroupNames", json!(true))]),
            steps: with(
                add(site(&few())),
                vec![search("keyword", &[("t", "search"), ("q", "Some.Game")]), search("rss", &[("t", "search")])],
            ),
        },
        Group {
            name: "freeleech",
            settings: key(&[("freeleechOnly", json!(true))]),
            steps: with(
                add(site(&groups_full())),
                vec![
                    search("rss", &[("t", "search")]),
                    search("keyword", &[("t", "search"), ("q", "Some Game"), ("cat", "4050")]),
                ],
            ),
        },
        Group {
            name: "key",
            settings: key(&[]),
            steps: with(
                add(site(&few())),
                vec![
                    search("rss", &[("t", "search")]),
                    Step::Site {
                        site: site_full(
                            KEY2,
                            PASSKEY,
                            &few(),
                            search_route(200, "application/json", &answer(&few())),
                            user_ok(PASSKEY),
                            Vec::new(),
                        ),
                    },
                    search("revoked", &[("t", "search"), ("q", "Some Game")]),
                    Step::Grab { item: 0 },
                    Step::Test,
                ],
            ),
        },
        Group {
            name: "key-spaces",
            settings: vec![("apikey", json!(format!("  {KEY} ")))],
            steps: with(add(site(&few())), vec![Step::ForceIfRefused, search("rss", &[("t", "search")])]),
        },
        Group {
            name: "key-wrong",
            settings: key(&[]),
            steps: with(
                add(site_full(
                    KEY2,
                    PASSKEY,
                    &few(),
                    search_route(200, "application/json", &answer(&few())),
                    user_ok(PASSKEY),
                    Vec::new(),
                )),
                vec![
                    Step::Site { site: site(&few()) },
                    Step::Retry,
                    search("after", &[("t", "search"), ("q", "Some Game")]),
                    Step::Grab { item: 0 },
                ],
            ),
        },
        Group {
            name: "key-wrong-force",
            settings: key(&[]),
            steps: vec![
                Step::Site {
                    site: site_full(
                        KEY2,
                        PASSKEY,
                        &few(),
                        search_route(200, "application/json", &answer(&few())),
                        user_ok(PASSKEY),
                        Vec::new(),
                    ),
                },
                Step::Add { force: true },
                Step::Site { site: site(&few()) },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                Step::Test,
            ],
        },
        Group {
            name: "passkey-reset",
            settings: key(&[]),
            steps: with(
                add(site(&few())),
                vec![
                    search("rss", &[("t", "search")]),
                    Step::Site {
                        site: site_full(
                            KEY,
                            PASSKEY2,
                            &few(),
                            search_route(200, "application/json", &answer(&few())),
                            user_ok(PASSKEY2),
                            Vec::new(),
                        ),
                    },
                    search("after-reset", &[("t", "search"), ("q", "Some Game")]),
                    Step::Test,
                    search("after-test", &[("t", "search"), ("q", "Some Game")]),
                    Step::Grab { item: 0 },
                ],
            ),
        },
        Group {
            name: "add-empty",
            settings: key(&[]),
            steps: with(add(site(&[])), vec![Step::ForceIfRefused, search("rss", &[("t", "search")])]),
        },
        Group {
            name: "bad-creds",
            settings: key(&[]),
            steps: with(
                add(site_with(search_route(200, "application/json", BAD_KEY))),
                vec![Step::ForceIfRefused, search("rss", &[("t", "search")])],
            ),
        },
    ];
    for (name, settings, force) in [
        ("add-none", Vec::new(), false),
        ("add-blank", vec![("apikey", json!("  "))], false),
        ("add-none-force", Vec::new(), true),
    ] {
        g.push(Group { name, settings, steps: vec![Step::Site { site: site(&few()) }, Step::Add { force }] });
    }
    let user = |body: &str| user_route(200, "application/json", body);
    let users: [(&'static str, Value); 14] = [
        ("user-401", user_route(401, "application/json", BAD_KEY)),
        ("user-403", user_route(403, "text/html", "<html>Forbidden</html>")),
        ("user-500", user_route(500, "text/html", "<html>Server Error</html>")),
        ("user-html", user_route(200, "text/html; charset=utf-8", "<html>maintenance</html>")),
        (
            "user-html-json",
            user_route(
                200,
                "text/html; charset=utf-8",
                &json!({"status": "success", "response": {"passkey": PASSKEY}}).to_string(),
            ),
        ),
        ("user-failure", user(r#"{"status":"failure","error":"bad request"}"#)),
        ("user-status-upper", user(&json!({"status": "Success", "response": {"passkey": PASSKEY}}).to_string())),
        ("user-no-passkey", user(r#"{"status":"success","response":{"id":4242}}"#)),
        ("user-blank-passkey", user(r#"{"status":"success","response":{"passkey":"  "}}"#)),
        ("user-passkey-number", user(r#"{"status":"success","response":{"passkey":12345}}"#)),
        ("user-response-list", user(r#"{"status":"success","response":[]}"#)),
        ("user-keys-upper", user(&json!({"STATUS": "success", "RESPONSE": {"PassKey": PASSKEY}}).to_string())),
        ("user-notjson", user("{\"status\": ")),
        (
            "user-passkey-spaces",
            user(&json!({"status": "success", "response": {"passkey": format!(" {PASSKEY} ")}}).to_string()),
        ),
    ];
    for (name, route) in users {
        let mut s = site_user(route);
        if name == "user-passkey-spaces" {
            s["routes"]
                .as_array_mut()
                .expect("routes")
                .insert(0, file_route(1001, &format!(" {PASSKEY} "), &file_ok()));
        }
        g.push(Group {
            name,
            settings: key(&[]),
            steps: with(add(s), vec![Step::ForceIfRefused, search("rss", &[("t", "search")]), Step::Grab { item: 0 }]),
        });
    }
    let files: [(&'static str, Value); 8] = [
        ("grab-401", json!({"status": 401, "content_type": "application/json", "body": BAD_KEY})),
        ("grab-404", json!({"status": 404, "content_type": "text/html", "body": "<html>Not found</html>"})),
        ("grab-500", json!({"status": 500, "content_type": "text/html", "body": "<html>Error</html>"})),
        ("grab-html", json!({"status": 200, "content_type": "text/html; charset=utf-8", "body": "<html>login</html>"})),
        (
            "grab-json",
            json!({"status": 200, "content_type": "application/json", "body": r#"{"status":"failure","error":"bad id"}"#}),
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
    let first_feed_item = 1002;
    for (name, route) in files {
        let mut s = site_full(
            KEY,
            PASSKEY,
            &few(),
            search_route(200, "application/json", &answer(&few())),
            user_ok(PASSKEY),
            vec![file_route(first_feed_item, PASSKEY, &route)],
        );
        if name == "grab-redirect" {
            s["routes"].as_array_mut().expect("routes").insert(0, json!({"path": "files/moved.torrent", "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
        }
        g.push(Group {
            name,
            settings: key(&[]),
            steps: with(
                add(site(&few())),
                vec![
                    search("rss", &[("t", "search")]),
                    Step::Site { site: s },
                    Step::Grab { item: 0 },
                    Step::Site { site: site(&few()) },
                    search("after", &[("t", "search"), ("q", "Some Game")]),
                ],
            ),
        });
    }
    let ok = |body: String| search_route(200, "application/json", &body);
    let one = || serde_json::to_string(&few()[0].1).expect("JSON");
    let redirect = |to: &str| json!({"method": "GET", "path": API, "status": 302, "content_type": "text/html", "headers": [["Location", to]], "body": "", "needs_session": true});
    let failing: [(&'static str, Value); 33] = [
        ("e400", search_route(400, "application/json", r#"{"status":"failure","error":"bad parameters"}"#)),
        ("e401", search_route(401, "application/json", BAD_KEY)),
        ("e403", search_route(403, "text/html", "<html>Forbidden</html>")),
        ("e404", search_route(404, "text/html", "<html>Not found</html>")),
        ("e429", search_route(429, "application/json", r#"{"status":"failure","error":"rate limit exceeded"}"#)),
        ("e500", search_route(500, "text/html", "<html>Server Error</html>")),
        ("e503", search_route(503, "application/json", r#"{"status":"failure","error":"down"}"#)),
        ("redirect-login", redirect("login.php")),
        ("html", search_route(200, "text/html; charset=utf-8", "<html>maintenance</html>")),
        ("notjson", ok("{\"status\": \"success\", ".into())),
        ("failure", ok(r#"{"status":"failure","error":"bad parameters"}"#.into())),
        ("failure-rows", ok(format!(r#"{{"status":"failure","response":{{"101":{}}}}}"#, one()))),
        ("status-upper", ok(format!(r#"{{"status":"Success","response":{{"101":{}}}}}"#, one()))),
        ("status-missing", ok(format!(r#"{{"response":{{"101":{}}}}}"#, one()))),
        ("response-null", ok(r#"{"status":"success","response":null}"#.into())),
        ("response-list", ok(format!(r#"{{"status":"success","response":[{}]}}"#, one()))),
        ("response-text", ok(r#"{"status":"success","response":"none"}"#.into())),
        ("response-empty", ok(r#"{"status":"success","response":{}}"#.into())),
        ("object", ok("{}".into())),
        ("list", ok("[]".into())),
        ("empty-body", ok(String::new())),
        ("trailing-comma", ok(format!(r#"{{"status":"success","response":{{"101":{},}},}}"#, one()))),
        ("comment", ok(format!("{{\"status\":\"success\", /* c */ \"response\":{{\"101\":{}}}}}", one()))),
        ("charset", search_route(200, "application/json; charset=utf-8", &answer(&few()))),
        ("text-plain", search_route(200, "text/plain", &answer(&few()))),
        ("type-upper", search_route(200, "Application/JSON", &answer(&few()))),
        ("no-type", search_route(200, "", &answer(&few()))),
        ("bom", ok(format!("\u{feff}{}", answer(&few())))),
        ("trailing-text", ok(format!("{} x", answer(&few())))),
        ("trailing-space", ok(format!("{} \r\n", answer(&few())))),
        ("latin1", {
            let mut r = search_route(
                200,
                "application/json; charset=iso-8859-1",
                &answer(&few()).replacen("\"Name\":\"", "\"Name\":\"Caf\u{e9} ", 1),
            );
            r["body_latin1"] = json!(true);
            r
        }),
        ("dup-keys", ok(format!(r#"{{"status":"failure","status":"success","response":{{"101":{}}}}}"#, one()))),
        ("keys-upper", ok(format!(r#"{{"STATUS":"success","Response":{{"101":{}}}}}"#, one()))),
    ];
    for (name, route) in failing {
        g.push(Group {
            name,
            settings: key(&[]),
            steps: with(
                add(site(&few())),
                vec![
                    Step::Site { site: site_with(route) },
                    search("keyword", &[("t", "search"), ("q", "Some Game")]),
                    Step::Site { site: site(&few()) },
                    search("after", &[("t", "search"), ("q", "Some Game")]),
                ],
            ),
        });
    }
    let torrent_variants: [(&'static str, &'static str, Value); 47] = [
        ("time-null", "Time", Value::Null),
        ("time-text", "Time", json!("yesterday")),
        ("time-iso", "Time", json!("2026-11-10T12:34:56")),
        ("time-z", "Time", json!("2026-11-10T12:34:56Z")),
        ("time-offset", "Time", json!("2026-11-10 12:34:56 +01:00")),
        ("time-date", "Time", json!("2026-11-10")),
        ("time-number", "Time", json!(1_762_770_000)),
        ("time-fraction", "Time", json!("2026-11-10 12:34:56.789")),
        ("time-zero", "Time", json!("0000-00-00 00:00:00")),
        ("time-missing", "Time", json!("__missing__")),
        ("size-text", "Size", json!("big")),
        ("size-number", "Size", json!(1234)),
        ("size-null", "Size", Value::Null),
        ("size-neg", "Size", json!("-5")),
        ("size-spaced", "Size", json!(" 1234 ")),
        ("size-float", "Size", json!("5.5")),
        ("size-big", "Size", json!("9000000000000000000000")),
        ("seed-text", "Seeders", json!("30")),
        ("seed-null", "Seeders", Value::Null),
        ("seed-float", "Seeders", json!(3.0)),
        ("seed-fraction", "Seeders", json!(3.5)),
        ("seed-neg", "Seeders", json!(-3)),
        ("leech-big", "Leechers", json!(3_000_000_000u64)),
        ("leech-sum", "Leechers", json!(2_147_483_640)),
        ("snatch-null", "Snatched", Value::Null),
        ("snatch-text", "Snatched", json!("7")),
        ("files-null", "FileCount", Value::Null),
        ("files-text", "FileCount", json!("5")),
        ("scene-text", "Scene", json!("1")),
        ("scene-bool", "Scene", json!(true)),
        ("dupable-text", "Dupable", json!("1")),
        ("lowseed-text", "LowSeedFL", json!("true")),
        ("lowseed-number", "LowSeedFL", json!(1)),
        ("free-number", "FreeTorrent", json!(1)),
        ("free-null", "FreeTorrent", Value::Null),
        ("free-spaced", "FreeTorrent", json!(" 2 ")),
        ("free-names", "FreeTorrent", json!("Normal, Neutral")),
        ("type-null", "TorrentType", Value::Null),
        ("type-lower", "TorrentType", json!("torrent")),
        ("cat-text", "CategoryID", json!("2")),
        ("cat-null", "CategoryID", Value::Null),
        ("title-null", "ReleaseTitle", Value::Null),
        ("title-year", "ReleaseTitle", json!("Some Game 1999 Edition")),
        ("remaster-year-only", "RemasterYear", json!(2012)),
        ("dox-null", "GameDOXType", Value::Null),
        ("extra-object", "Extra", json!({"a": [1]})),
        ("missing", "Seeders", json!("__missing__")),
    ];
    for (case, field, value) in torrent_variants {
        let mut gs = few();
        let t = &mut gs[0].1["Torrents"]["1001"];
        if case == "missing" {
            for k in [
                "Seeders",
                "Leechers",
                "Size",
                "Snatched",
                "FileCount",
                "Scene",
                "Dupable",
                "FreeTorrent",
                "LowSeedFL",
                "Format",
                "Encoding",
                "Language",
                "GameDOXType",
                "CategoryID",
            ] {
                t.as_object_mut().expect("torrent").remove(k);
            }
        } else if value == "__missing__" {
            t.as_object_mut().expect("torrent").remove(field);
        } else {
            t[field] = value;
        }
        g.push(variant_group(case, &gs));
    }
    let group_variants: [(&'static str, &'static str, Value); 15] = [
        ("year-text", "Year", json!("2010")),
        ("year-blank", "Year", json!("")),
        ("year-float", "Year", json!(2010.0)),
        ("year-neg", "Year", json!(-1)),
        ("artists-null", "Artists", Value::Null),
        ("artists-empty", "Artists", json!([])),
        ("artists-text", "Artists", json!("Windows")),
        ("artist-name-null", "Artists", json!([{"id": "1", "name": null}])),
        ("artist-unknown", "Artists", json!([{"id": "1", "name": "Amiga 500"}])),
        ("artist-object", "Artists", json!({"1": {"id": "1", "name": "Windows"}})),
        ("artist-entities", "Artists", json!([{"id": "1", "name": "Windows &amp; DOS"}])),
        ("torrents-null", "Torrents", Value::Null),
        ("torrents-text", "Torrents", json!("none")),
        ("torrent-null", "Torrents", json!({"1001": null})),
        ("torrent-key-text", "Torrents", json!("__key__")),
    ];
    for (case, field, value) in group_variants {
        let mut gs = few();
        if value == "__key__" {
            let t = gs[0].1["Torrents"]["1001"].clone();
            gs[0].1["Torrents"] = json!({"abc": t});
        } else {
            gs[0].1[field] = value;
        }
        g.push(variant_group(case, &gs));
    }
    for (case, extra) in [
        ("group-key-text", json!({"x1": few()[0].1.clone()})),
        ("group-null", json!({"099": null})),
        ("group-list", json!({"099": [1, 2]})),
    ] {
        let mut o = extra.as_object().expect("object").clone();
        o.insert("101".into(), few()[0].1.clone());
        let body = json!({"status": "success", "response": o}).to_string();
        g.push(Group {
            name: case,
            settings: key(&[]),
            steps: with(
                add(site(&few())),
                vec![Step::Site { site: site_with(ok(body)) }, search(case, &[("t", "search")])],
            ),
        });
    }
    g
}

/// A group whose second site serves `gs`: an RSS search after an add on a working site.
fn variant_group(case: &'static str, gs: &[(u32, Value)]) -> Group {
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

/// The second phase, on the stepped clock: the back-off after each of the site's failures, the
/// answers during it, the search once it ran out.
fn clocked() -> Vec<Group> {
    let q = |case: &'static str| search(case, &[("t", "search"), ("q", "Some Game")]);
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
        group("c-401", failing(401, "application/json", BAD_KEY, None)),
        group("c-403", failing(403, "text/html", "<html>Forbidden</html>", None)),
        group("c-429", failing(429, "application/json", r#"{"status":"failure","error":"rate limit exceeded"}"#, None)),
        group(
            "c-429-after",
            failing(429, "application/json", r#"{"status":"failure","error":"rate limit exceeded"}"#, Some("120")),
        ),
        group("c-503", failing(503, "application/json", r#"{"status":"failure","error":"down"}"#, None)),
        group("c-html", failing(200, "text/html; charset=utf-8", "<html>maintenance</html>", None)),
    ]
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::{Phase, digest};
    use super::{KEY, PASSKEY};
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
            "the model changed: `cargo xt compare native gazellegames`"
        );
        doc
    }

    fn steps<'a>(doc: &'a Value, g: &str, kind: &str) -> Vec<&'a Value> {
        let group = doc["groups"]
            .as_array()
            .expect("groups")
            .iter()
            .find(|x| x["name"] == g)
            .unwrap_or_else(|| panic!("no group {g}"));
        group["steps"].as_array().expect("steps").iter().filter(|s| s["step"] == kind).collect()
    }

    fn search<'a>(doc: &'a Value, g: &str, case: &str) -> &'a Value {
        steps(doc, g, "search").into_iter().find(|s| s["case"] == case).unwrap_or_else(|| panic!("{g} {case}"))
    }

    fn uris(s: &Value) -> Vec<String> {
        s["upstream"]
            .as_array()
            .map(|u| u.iter().map(|x| x["uri"].as_str().unwrap_or("").to_string()).collect())
            .unwrap_or_default()
    }

    const SEARCH: &str =
        "/api.php?request=search&search_type=torrents&empty_groups=filled&order_by=time&order_way=desc";

    /// The requests: the add's test asks `quick_user`, then the RSS search; every search one
    /// request with the key as `X-API-Key`, the term's dots spaces, the platforms of the
    /// categories (the numbered ones not asked), sizes in MiB; an offset or a parameter the caps
    /// lack asks nothing; files with the passkey and no key.
    #[test]
    fn gazellegames_asks_prowlarrs_requests() {
        let doc = golden(Phase::Cases);
        let add = steps(&doc, "rows", "add")[0];
        assert_eq!(uris(add), ["/api.php?request=quick_user", SEARCH]);
        assert_eq!(
            add["upstream"][0]["headers"],
            serde_json::json!([["accept", "application/json"], ["x-api-key", KEY]])
        );
        let want: [(&str, &str, Vec<String>); 9] = [
            ("modes-a", "q-dots", vec![format!("{SEARCH}&searchstr=Some+Game+2010")]),
            ("modes-b", "tv-q", vec![format!("{SEARCH}&searchstr=Some+Show")]),
            ("modes-b", "imdb", vec![]),
            ("cats-a", "ps4", vec![format!("{SEARCH}&artistcheck[]=PlayStation+4")]),
            ("cats-a", "books", vec![SEARCH.to_string()]),
            ("paging", "offset-only", vec![]),
            ("sizes", "range", vec![format!("{SEARCH}&searchstr=Some+Game&sizesmall=5&sizeslarge=953")]),
            ("group-names", "keyword", vec![format!("{SEARCH}&groupname=Some+Game")]),
            (
                "freeleech",
                "keyword",
                vec![format!("{SEARCH}&searchstr=Some+Game&artistcheck[]=DOS&artistcheck[]=Windows&freetorrent=1")],
            ),
        ];
        for (g, case, expected) in want {
            assert_eq!(uris(search(&doc, g, case)), expected, "{g} {case}");
        }
        let grab = steps(&doc, "rows", "grab")[0];
        assert_eq!(
            uris(grab),
            [format!("/torrents.php?action=download&id=1002&authkey=prowlarr&torrent_pass={PASSKEY}")]
        );
        assert_eq!(grab["upstream"][0]["headers"], serde_json::json!([]));
    }

    /// Rows: newest first, the title `ReleaseTitle (Year) [Remaster Year] [Format Encoding /
    /// platforms / Language / Region / Miscellaneous / Trumpable] [DOX]`; a group without
    /// platforms takes its first torrent's category for all; links skipped.
    #[test]
    fn gazellegames_reads_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let rss = search(&doc, "rows", "rss");
        let items = rss["items"].as_array().expect("items");
        let ids: Vec<&str> =
            items.iter().map(|i| i["guid"].as_str().and_then(|g| g.rsplit('=').next()).unwrap_or("")).collect();
        assert_eq!(
            ids,
            ["1002", "1001", "1004", "1005", "1006", "1007", "1008", "1009", "1010", "1011", "1012", "1013"]
        );
        assert_eq!(
            items[0]["title"],
            "Some Game Update v1.2 (2010) [GOTY & Edition 2012] [Archive / Windows / English / Trumpable] [Update]"
        );
        assert_eq!(
            (items[7]["category"].as_str(), items[2]["attr:uploadvolumefactor"].as_str()),
            (Some("4010,100002"), Some("0"))
        );
        assert_eq!(items[9]["title"], " [Amiga 500 / English]");
    }

    /// The add refused when `quick_user` gives no passkey, `forceSave` or not; the test of a
    /// saved indexer does not change the passkey its links carry.
    #[test]
    fn gazellegames_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for g in ["user-401", "user-500", "user-failure", "user-status-upper", "user-blank-passkey", "user-notjson"] {
            assert_eq!(steps(&doc, g, "add")[0]["status"], 400, "{g}");
            assert_eq!(steps(&doc, g, "force")[0]["status"], 400, "{g}");
        }
        let grab = steps(&doc, "passkey-reset", "grab")[0];
        assert_eq!(
            (grab["status"].as_u64(), uris(grab)),
            (Some(500), vec![format!("/torrents.php?action=download&id=1002&authkey=prowlarr&torrent_pass={PASSKEY}")])
        );
    }
}
