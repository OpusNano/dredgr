//! MyAnonamouse: the model of its JSON search and the case table. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/MyAnonamouse.cs` speaks it: no login; the user's `mam_id` (a
//! setting) as a cookie on every request, a `mam_id` the site sets kept and sent in its place; a
//! search is `GET <base>tor/js/loadSearchJSONbasic.php?tor[text]=..&tor[searchType]=..&..`,
//! answered with `{"data": [..]}` read into Prowlarr's typed class (Newtonsoft); the user's class
//! asked at `jsonLoad.php` (VIP freeleech). A file is `tor/download.php?tid=<id>[&fl=1]`. No
//! account and no page of the site: the site's refusal of a stale `mam_id` (403), its `Set-Cookie`
//! on every search and the fields Prowlarr does not read are assumed.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "myanonamouse",
    implementation: "MyAnonamouse",
    groups,
    clocked,
    request_headers: &["cookie"],
    preset: None,
    api_host: false,
};

/// The `mam_id` every group adds with, and the session cookie the site takes.
pub(super) const MAM_ID: &str = "dredgr-mam-fake-0000-0001";

pub(super) const SEARCH: &str = "tor/js/loadSearchJSONbasic.php";

fn creds(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("mamId", json!(MAM_ID))];
    s.extend(extra.iter().cloned());
    s
}

/// A torrent as the site's JSON gives it: every field Prowlarr reads and a few it does not.
fn torrent(id: u64, title: &str, author: &str, category: u32, added: &str) -> Value {
    json!({
        "id": id, "title": title, "author_info": author, "narrator_info": "{\"9\":\"Some Narrator\"}",
        "series_info": "", "lang_code": "ENG", "filetype": "m4b", "vip": 0, "free": 0,
        "personal_freeleech": 0, "fl_vip": 0, "category": category, "catname": "Audiobooks - Fantasy",
        "main_cat": 13, "added": added, "times_completed": 140, "seeders": 25, "leechers": 4,
        "numfiles": 12, "size": "1.2 GiB", "tags": "", "description": "A <b>long</b> book.",
        "my_snatched": 0, "language": 1, "w": 0, "comments": 3,
    })
}

/// An `author_info` of these names, as the site gives it (a JSON object in a text).
fn authors(names: &[&str]) -> String {
    let o: serde_json::Map<String, Value> =
        names.iter().enumerate().map(|(i, n)| (format!("{}", 100 + i), json!(n))).collect();
    Value::Object(o).to_string()
}

/// The torrents of the `rows` group, in the site's order: every branch of Prowlarr's reader
/// (the title's authors and flags, the factor's shapes, sizes, categories, dates).
fn torrents() -> Vec<Value> {
    let a = |n: &[&str]| authors(n);
    let mut t = vec![
        torrent(4101, "Dune", &a(&["Frank Herbert"]), 41, "2026-11-20 12:34:56"),
        torrent(4102, "The Hobbit", &a(&["J. R. R. Tolkien"]), 63, "2026-11-21 08:00:00"),
        torrent(4103, "Some Book: Part 2", &a(&["Author One", "Author Two"]), 64, "2026-11-19 23:59:59"),
        torrent(4104, "Graphic Tale", &a(&["Drawer"]), 61, "2026-11-18 00:00:00"),
        torrent(4105, "Weekly News", "", 79, "2026-11-17 10:10:10"),
        torrent(4106, "Science Things", &a(&["A", "B", "C", "D", "E", "F", "G"]), 80, "2026-11-16 06:30:00"),
        torrent(4107, "Guitar Tabs Vol. 1", &a(&["Tom &amp; Jerry", "O&#39;Brien"]), 19, "2026-11-15 12:00:00"),
        torrent(4108, "Radio Comedy Hour", &a(&[]), 127, "2026-11-14 12:00:00"),
        torrent(4109, "Caf\u{e9} &amp; <Sp\u{e9}cial> \"Quoted\"", &a(&["  "]), 39, "2026-11-13 12:00:00"),
        torrent(4110, "Zero Counts", &a(&["Nobody"]), 14, "2026-11-12 12:00:00"),
        torrent(4111, "VIP Book", &a(&["Vip Author"]), 13, "2026-11-11 12:00:00"),
        torrent(4112, "Free Book", &a(&["Free Author"]), 42, "2026-11-10 12:00:00"),
        torrent(4113, "Personal Free", &a(&["P Author"]), 42, "2026-11-09 12:00:00"),
        torrent(4114, "VIP Free", &a(&["V Author"]), 42, "2026-11-08 12:00:00"),
        torrent(4115, "Strasse \u{141}\u{f3}d\u{17a} \u{2603}", &a(&["\u{141}ukasz"]), 16, "2026-11-07 12:00:00"),
    ];
    t[1]["lang_code"] = json!("");
    t[2]["filetype"] = json!("");
    t[3]["lang_code"] = Value::Null;
    t[3]["filetype"] = json!("cbz");
    t[4]["lang_code"] = json!("");
    t[4]["filetype"] = json!("");
    t[5]["filetype"] = json!("epub pdf");
    t[6]["lang_code"] = json!("ger");
    t[8].as_object_mut().expect("torrent").remove("filetype");
    for (i, s) in [
        (1, "512.5 MiB"),
        (2, "1,024.25 KiB"),
        (3, "3 GB"),
        (4, "100 bytes"),
        (5, "2.5 TiB"),
        (6, "1 MB"),
        (7, "12345"),
        (8, "0.99 kB"),
    ] {
        t[i]["size"] = json!(s);
    }
    for k in ["seeders", "leechers", "times_completed", "numfiles"] {
        t[9][k] = json!(0);
    }
    t[9]["size"] = json!("0 B");
    // A VIP freeleech is free to a VIP only.
    t[10]["vip"] = json!(1);
    t[11]["free"] = json!(1);
    t[12]["personal_freeleech"] = json!(true);
    t[13]["fl_vip"] = json!(1);
    t[2]["category"] = json!("64");
    t
}

fn answer(torrents: &[Value]) -> String {
    if torrents.is_empty() {
        return json!({"error": "Nothing returned, out of 0"}).to_string();
    }
    json!({"perpage": 100, "start": 0, "data": torrents, "total": torrents.len(), "found": torrents.len()}).to_string()
}

fn few() -> Vec<Value> {
    torrents()[..3].to_vec()
}

/// The route of every search answered `status` with `body`; the site's `Set-Cookie` with the
/// session's `mam_id` on it.
fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": SEARCH, "status": status, "content_type": content_type, "body": body, "needs_session": true, "login": true})
}

/// The `mam_id` the site hands out in `cookie-rotated`.
const ROTATED: &str = "dredgr-mam-fake-0000-0003";

fn rotating() -> Value {
    json!({"method": "GET", "path": SEARCH, "status": 200, "content_type": "application/json", "body": answer(&few()), "headers": [["Set-Cookie", format!("mam_id={ROTATED}; expires=Tue, 29-Dec-2026 00:00:00 GMT; path=/; HttpOnly")]]})
}

fn user_route(class: &str) -> Value {
    user_answer(
        200,
        "application/json",
        &json!({"uid": 1, "username": "dredgr", "classname": class, "ratio": 2.5}).to_string(),
    )
}

fn user_answer(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": "jsonLoad.php", "status": status, "content_type": content_type, "body": body, "needs_session": true})
}

/// The site's answer to a stale `mam_id` (assumed: Prowlarr names a 403 so).
const REFUSED: &str = "<html><body>Error, you are not signed in</body></html>";

const LOGIN_PAGE: &str = "<!DOCTYPE html><html><head><title>MyAnonamouse :: Login</title></head><body><form action=\"/takelogin.php\" method=\"post\"><input name=\"email\"><input name=\"password\" type=\"password\"></form></body></html>";

/// The site taking the session `mam_id`, with `search` the answer to every search, the user
/// `user`, and a file at every `tor/download.php?tid=<id>[&fl=1]` the rows link.
fn site_full(mam_id: &str, search: Value, user: Value) -> Value {
    let mut routes = vec![search, user];
    for r in torrents() {
        let id = r["id"].as_u64().expect("id");
        for q in [format!("tid={id}"), format!("tid={id}&fl=1")] {
            routes.push(json!({"method": "GET", "path": "tor/download.php", "query": q, "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT, "needs_session": true}));
        }
    }
    routes.push(json!({"method": "GET", "path": "login.php", "status": 200, "content_type": "text/html; charset=utf-8", "body": LOGIN_PAGE}));
    json!({
        "kind": "json", "total": 0, "routes": routes,
        "session": {"cookie": format!("mam_id={mam_id}"), "logged_out": {"status": 403, "content_type": "text/html; charset=utf-8", "body": REFUSED}},
    })
}

fn site_with(search: Value) -> Value {
    site_full(MAM_ID, search, user_route("Power User"))
}

fn site(torrents: &[Value]) -> Value {
    site_with(search_route(200, "application/json", &answer(torrents)))
}

fn site_for_class(class: &str, torrents: &[Value]) -> Value {
    site_full(MAM_ID, search_route(200, "application/json", &answer(torrents)), user_route(class))
}

/// The site taking another `mam_id` than the indexer has: every request refused (403).
fn refused() -> Value {
    site_full(
        "dredgr-mam-fake-0000-0002",
        search_route(200, "application/json", &answer(&few())),
        user_route("Power User"),
    )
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
                search("keyword", &[("t", "search"), ("q", "Dune")]),
                search(
                    "q-special",
                    &[("t", "search"), ("q", "Ender's Game: Part 2 (x) & co +1 \"quoted\" a’b–c 100% [y] ;=")],
                ),
                search("spaces", &[("t", "search"), ("q", "  lead  and   trail  ")]),
                search("q-symbols", &[("t", "search"), ("q", "!!! ---")]),
                search("q-accent", &[("t", "search"), ("q", "Caf\u{e9} \u{141}\u{f3}d\u{17a} x_y 2\u{b2}")]),
                search("q-wild", &[("t", "search"), ("q", "Dun* ?ne")]),
            ],
        },
        Group {
            name: "modes-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Caps,
                search("book-rss", &[("t", "book")]),
                search("book-q", &[("t", "book"), ("q", "Some Book: Part 2")]),
                search("book-author", &[("t", "book"), ("author", "Frank Herbert")]),
                search("book-title", &[("t", "book"), ("title", "Dune")]),
                search("book-q-author", &[("t", "book"), ("q", "Dune"), ("author", "Frank Herbert")]),
            ],
        },
        Group {
            name: "modes-c",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("movie-q", &[("t", "movie"), ("q", "Dune")]),
                search("movie-rss", &[("t", "movie")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "Dune")]),
                search("music-q", &[("t", "music"), ("q", "Dune")]),
                search("music-rss", &[("t", "music")]),
                search("imdb", &[("t", "movie"), ("imdbid", "tt0111161")]),
            ],
        },
        Group {
            name: "cats-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("books", &[("t", "search"), ("cat", "7000")]),
                search("audio", &[("t", "search"), ("cat", "3030")]),
                search("ebook-comics", &[("t", "search"), ("cat", "7020,7030")]),
                search("mixed", &[("t", "book"), ("cat", "7030,3030,7030")]),
            ],
        },
        Group {
            name: "cats-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("custom", &[("t", "search"), ("cat", "100041,100013")]),
                search("unmapped", &[("t", "search"), ("cat", "2000")]),
                search("unmapped-mixed", &[("t", "search"), ("cat", "2000,7010")]),
                search("music-parent", &[("t", "search"), ("cat", "3000"), ("q", "tabs")]),
            ],
        },
        Group {
            name: "paging",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("limit", &[("t", "search"), ("limit", "50")]),
                search("offset", &[("t", "search"), ("limit", "100"), ("offset", "100")]),
                search("offset-only", &[("t", "search"), ("offset", "20")]),
                search("limit-big", &[("t", "search"), ("limit", "500")]),
                search("limit-zero", &[("t", "search"), ("limit", "0")]),
                search("size-range", &[("t", "search"), ("minsize", "1000"), ("maxsize", "2000")]),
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
            ],
        },
        Group {
            name: "search-in",
            settings: creds(&[
                ("searchInDescription", json!(true)),
                ("searchInSeries", json!(true)),
                ("searchInFilenames", json!(true)),
                ("searchLanguages", json!([37, 1, 52])),
            ]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("keyword", &[("t", "search"), ("q", "Dune"), ("cat", "7020")]),
            ],
        },
        Group {
            name: "search-in-one",
            settings: creds(&[("searchInSeries", json!(true)), ("searchLanguages", json!([1]))]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("keyword", &[("t", "search"), ("q", "Dune")]),
            ],
        },
        // The wedge is asked for on the files of torrents not free to this user.
        Group {
            name: "wedge",
            settings: creds(&[("useFreeleechWedge", json!(true))]),
            steps: vec![
                Step::Site { site: site(&torrents()[10..14]) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                Step::Grab { item: 1 },
            ],
        },
        Group {
            name: "wedge-vip",
            settings: creds(&[("useFreeleechWedge", json!(true))]),
            steps: vec![
                Step::Site { site: site_for_class("VIP", &torrents()[10..14]) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 3 },
            ],
        },
        Group {
            name: "cookie-rotated",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site_full(ROTATED, rotating(), user_route("Power User")) },
                search("rotating", &[("t", "search"), ("q", "Dune")]),
                Step::Stored,
                Step::Site {
                    site: site_full(
                        ROTATED,
                        search_route(200, "application/json", &answer(&few())),
                        user_route("Power User"),
                    ),
                },
                search("after", &[("t", "search"), ("q", "Dune")]),
                Step::Grab { item: 0 },
                Step::Stored,
                Step::Test,
            ],
        },
        Group {
            name: "cookie-none",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_with(
                        json!({"method": "GET", "path": SEARCH, "status": 200, "content_type": "application/json", "body": answer(&few()), "needs_session": true}),
                    ),
                },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Stored,
                search("again", &[("t", "search"), ("q", "Dune")]),
            ],
        },
        Group {
            name: "cookie-spaces",
            settings: vec![("mamId", json!(format!("  {MAM_ID}  ")))],
            steps: vec![Step::Site { site: site(&few()) }, Step::Add { force: false }],
        },
        Group {
            name: "cookie-named",
            settings: vec![("mamId", json!(format!("mam_id={MAM_ID}")))],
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
                search("after", &[("t", "search"), ("q", "Dune")]),
                Step::Test,
            ],
        },
    ];
    for (name, settings, force) in [
        ("add-none", Vec::new(), false),
        ("add-blank", vec![("mamId", json!("  "))], false),
        ("add-none-force", Vec::new(), true),
    ] {
        g.push(Group { name, settings, steps: vec![Step::Site { site: site(&few()) }, Step::Add { force }] });
    }
    let types: [(&'static str, i64); 6] =
        [("type-0", 0), ("type-1", 1), ("type-2", 2), ("type-3", 3), ("type-4", 4), ("type-5", 5)];
    for (name, v) in types {
        g.push(Group {
            name,
            settings: creds(&[("searchType", json!(v))]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        });
    }
    // Prowlarr saves a search type none of the options and searches `all`.
    g.push(Group {
        name: "add-sort-bad",
        settings: creds(&[("searchType", json!(9))]),
        steps: vec![Step::Site { site: site(&few()) }, Step::Add { force: false }],
    });
    let vip_rows = || torrents()[10..14].to_vec();
    let classes: [(&'static str, Value); 10] = [
        ("class-vip", user_route("VIP")),
        ("class-elite", user_route("Elite VIP")),
        ("class-case", user_route("  vip ")),
        ("class-other", user_route("Power User")),
        ("class-none", user_answer(200, "application/json", "{\"uid\": 1}")),
        ("class-403", user_answer(403, "text/html; charset=utf-8", REFUSED)),
        ("class-500", user_answer(500, "text/html", "<html>Error</html>")),
        ("class-html", user_answer(200, "text/html; charset=utf-8", LOGIN_PAGE)),
        ("class-number", user_answer(200, "application/json", "{\"classname\": 5}")),
        ("class-list", user_answer(200, "application/json", "[]")),
    ];
    for (name, user) in classes {
        // Prowlarr's add test asks the user's data first and keeps its class; one that fails it
        // fails the add, even forced.
        let s = site_full(MAM_ID, search_route(200, "application/json", &answer(&vip_rows())), user);
        let mut steps = vec![Step::Site { site: s }, Step::Add { force: false }];
        if !matches!(name, "class-403" | "class-500" | "class-html" | "class-list" | "class-number") {
            steps.extend([search("rss", &[("t", "search")]), search("again", &[("t", "search"), ("q", "Book")])]);
        }
        g.push(Group { name, settings: creds(&[]), steps });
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
        r["path"] = json!("tor/download.php");
        r["query"] = json!("tid=4101");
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
                search("after", &[("t", "search"), ("q", "Dune")]),
            ],
        });
    }
    let html = "text/html; charset=utf-8";
    let js = "application/json";
    let data = |rows: &[Value]| json!({"data": rows}).to_string();
    let failing: Vec<(&'static str, Value)> = vec![
        ("e401", search_route(401, js, &answer(&few()))),
        ("e403", search_route(403, html, REFUSED)),
        ("e403-json", search_route(403, js, &answer(&few()))),
        ("e404", search_route(404, html, "<html>Not found</html>")),
        ("e404-json", search_route(404, js, &answer(&few()))),
        ("e429", search_route(429, html, "<html>Too many requests</html>")),
        ("e500", search_route(500, html, "<html>Server Error</html>")),
        ("e503", search_route(503, html, "<html>Service unavailable</html>")),
        ("login-page", search_route(200, html, LOGIN_PAGE)),
        ("html-json", search_route(200, html, &answer(&few()))),
        ("text-json", search_route(200, "text/plain", &answer(&few()))),
        ("json-charset", search_route(200, "application/json; charset=utf-8", &answer(&few()))),
        ("json-upper", search_route(200, "Application/JSON", &answer(&few()))),
        ("empty-body", search_route(200, js, "")),
        ("null", search_route(200, js, "null")),
        ("object-empty", search_route(200, js, "{}")),
        ("list", search_route(200, js, &Value::Array(few()).to_string())),
        ("nothing", search_route(200, js, "{\"error\": \"Nothing returned, out of 0\"}")),
        ("nothing-case", search_route(200, js, "{\"error\": \"NOTHING RETURNED, OUT OF 12\", \"data\": null}")),
        (
            "nothing-with-data",
            search_route(200, js, &json!({"error": "Nothing returned, out of 3", "data": few()}).to_string()),
        ),
        ("error-other", search_route(200, js, "{\"error\": \"Error, you are not signed in\"}")),
        ("message", search_route(200, js, "{\"data\": null, \"message\": \"Too many searches\"}")),
        ("error-with-data", search_route(200, js, &json!({"error": "Something odd", "data": few()}).to_string())),
        ("data-empty", search_route(200, js, "{\"data\": []}")),
        ("data-only", search_route(200, js, &data(&few()))),
        ("data-object", search_route(200, js, "{\"data\": {\"id\": 1}}")),
        ("data-numbers", search_route(200, js, "{\"data\": [1, 2]}")),
        ("data-null-row", search_route(200, js, &format!("{{\"data\": [null, {}]}}", few()[0]))),
        ("trailing", search_route(200, js, &format!("{} x", answer(&few())))),
        (
            "trailing-comma",
            search_route(200, js, &{
                let b = answer(&few());
                format!("{},}}", &b[..b.len() - 1])
            }),
        ),
        ("bom", search_route(200, js, &format!("\u{feff}{}", answer(&few())))),
        ("comment", search_route(200, js, &format!("/* x */{}", answer(&few())))),
        (
            "single-quotes",
            search_route(
                200,
                js,
                "{'data': [{'id': 4101, 'title': 'Single Book', 'category': 41, 'added': '2026-11-20 12:34:56', 'size': '1 GiB'}]}",
            ),
        ),
        (
            "keys-case",
            search_route(200, js, &answer(&few()).replace("\"data\"", "\"DATA\"").replace("\"title\"", "\"Title\"")),
        ),
        (
            "redirect-login",
            json!({"method": "GET", "path": SEARCH, "status": 302, "content_type": html, "headers": [["Location", "{BASE}login.php"]], "body": "", "needs_session": true}),
        ),
        (
            "redirect-page",
            json!({"method": "GET", "path": SEARCH, "status": 302, "content_type": html, "headers": [["Location", "{BASE}tor/js/moved.php"]], "body": "", "needs_session": true}),
        ),
        (
            "latin1",
            json!({"method": "GET", "path": SEARCH, "status": 200, "content_type": "application/json; charset=iso-8859-1", "body": answer(&[torrent(4101, "Caf\u{e9} Book", &authors(&["Andr\u{e9}"]), 41, "2026-11-20 12:34:56")]), "body_latin1": true, "needs_session": true}),
        ),
    ];
    for (name, route) in failing {
        let mut s = site_with(route);
        if name.starts_with("redirect") {
            let routes = s["routes"].as_array_mut().expect("routes");
            routes.push(json!({"method": "GET", "path": "tor/js/moved.php", "status": 200, "content_type": js, "body": answer(&few()), "needs_session": true}));
        }
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: s },
                search("keyword", &[("t", "search"), ("q", "Dune")]),
                Step::Site { site: site(&few()) },
                search("after", &[("t", "search"), ("q", "Dune")]),
            ],
        });
    }
    // Each shape in a group of its own: a failure backs the indexer off.
    type Change = fn(&mut Value);
    let variants: Vec<(&'static str, Change)> = vec![
        ("id-missing", |v| drop(v.as_object_mut().map(|o| o.remove("id")))),
        ("id-string", |v| v["id"] = json!("4101")),
        ("id-float", |v| v["id"] = json!(4101.5)),
        ("id-text", |v| v["id"] = json!("abc")),
        ("id-big", |v| v["id"] = json!(9_000_000_000u64)),
        ("id-null", |v| v["id"] = Value::Null),
        ("title-missing", |v| drop(v.as_object_mut().map(|o| o.remove("title")))),
        ("title-null", |v| v["title"] = Value::Null),
        ("title-empty", |v| v["title"] = json!("")),
        ("title-number", |v| v["title"] = json!(1984)),
        ("title-big", |v| v["title"] = json!(12_345_678_901_234_567_890u64)),
        ("title-bool", |v| v["title"] = json!(true)),
        ("title-object", |v| v["title"] = json!({"x": 1})),
        ("title-entities", |v| v["title"] = json!("Tom &amp; Jerry &lt;3 &#39;x&#39;")),
        ("title-spaces", |v| v["title"] = json!("  Spaced Book  ")),
        ("title-controls", |v| v["title"] = json!("Book\t2019\u{7f}\u{1}x\n")),
        ("author-missing", |v| drop(v.as_object_mut().map(|o| o.remove("author_info")))),
        ("author-null", |v| v["author_info"] = Value::Null),
        ("author-empty-list", |v| v["author_info"] = json!("[]")),
        ("author-empty-object", |v| v["author_info"] = json!("{}")),
        ("author-not-json", |v| v["author_info"] = json!("Frank Herbert")),
        ("author-object", |v| v["author_info"] = json!({"1": "Frank Herbert"})),
        ("author-number-value", |v| v["author_info"] = json!("{\"1\": 5}")),
        ("author-null-value", |v| v["author_info"] = json!("{\"1\": null, \"2\": \"Second\"}")),
        ("author-list", |v| v["author_info"] = json!("[\"Frank Herbert\"]")),
        ("author-blank", |v| v["author_info"] = json!("{\"1\": \" \"}")),
        ("author-twice", |v| v["author_info"] = json!("{\"1\": \"First\", \"1\": \"Second\"}")),
        ("author-nested", |v| v["author_info"] = json!("{\"1\": {\"name\": \"x\"}}")),
        ("lang-number", |v| v["lang_code"] = json!(1)),
        ("lang-spaces", |v| v["lang_code"] = json!(" ENG ")),
        ("filetype-case", |v| v["filetype"] = json!("Mp3 straße")),
        ("filetype-blank", |v| v["filetype"] = json!(" ")),
        ("vip-true", |v| v["vip"] = json!(true)),
        ("vip-string", |v| v["vip"] = json!("1")),
        ("vip-string-true", |v| v["vip"] = json!("true")),
        ("vip-two", |v| v["vip"] = json!(2)),
        ("vip-null", |v| v["vip"] = Value::Null),
        ("vip-text", |v| v["vip"] = json!("yes")),
        ("free-float", |v| v["free"] = json!(1.0)),
        ("free-string-zero", |v| v["free"] = json!("0")),
        ("free-missing", |v| drop(v.as_object_mut().map(|o| o.remove("free")))),
        ("cat-missing", |v| drop(v.as_object_mut().map(|o| o.remove("category")))),
        ("cat-null", |v| v["category"] = Value::Null),
        ("cat-unknown", |v| v["category"] = json!(999)),
        ("cat-float", |v| v["category"] = json!(41.0)),
        ("cat-padded", |v| v["category"] = json!(" 41")),
        ("cat-list", |v| v["category"] = json!([41])),
        ("added-missing", |v| drop(v.as_object_mut().map(|o| o.remove("added")))),
        ("added-iso", |v| v["added"] = json!("2026-11-20T12:34:56")),
        ("added-zone", |v| v["added"] = json!("2026-11-20 12:34:56+02:00")),
        ("added-short", |v| v["added"] = json!("2026-11-20 1:34:56")),
        ("added-date", |v| v["added"] = json!("2026-11-20")),
        ("added-number", |v| v["added"] = json!(1_794_313_296)),
        ("added-spaces", |v| v["added"] = json!(" 2026-11-20 12:34:56 ")),
        ("completed-string", |v| v["times_completed"] = json!("140")),
        ("completed-null", |v| v["times_completed"] = Value::Null),
        ("completed-text", |v| v["times_completed"] = json!("many")),
        ("seeders-neg", |v| v["seeders"] = json!(-3)),
        ("seeders-big", |v| v["seeders"] = json!(3_000_000_000u64)),
        ("seeders-empty", |v| v["seeders"] = json!("")),
        ("peers-sum", |v| {
            v["seeders"] = json!(2_000_000_000);
            v["leechers"] = json!(2_000_000_000)
        }),
        ("files-missing", |v| drop(v.as_object_mut().map(|o| o.remove("numfiles")))),
        ("size-number", |v| v["size"] = json!(1024)),
        ("size-empty", |v| v["size"] = json!("")),
        ("size-null", |v| v["size"] = Value::Null),
        ("size-text", |v| v["size"] = json!("big")),
        ("size-comma", |v| v["size"] = json!("1,5 GiB")),
        ("size-pb", |v| v["size"] = json!("1.5 PiB")),
        ("size-neg", |v| v["size"] = json!("-1 GiB")),
        ("size-nospace", |v| v["size"] = json!("700MB")),
        ("description-missing", |v| drop(v.as_object_mut().map(|o| o.remove("description")))),
        ("description-number", |v| v["description"] = json!(12)),
    ];
    for (case, change) in variants {
        let mut rows = few();
        change(&mut rows[0]);
        g.push(Group {
            name: case,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site_with(search_route(200, "application/json", &answer(&rows))) },
                search(case, &[("t", "search")]),
            ],
        });
    }
    g
}

/// The second phase, on the stepped clock: the back-off after each of the site's failures, the
/// answers during it, the search once it ran out; the user's class asked again an hour later.
fn clocked() -> Vec<Group> {
    let q = |case: &'static str| search(case, &[("t", "search"), ("q", "Dune")]);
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
    bad_row[0]["id"] = json!("abc");
    vec![
        group("c-logged-out", refused()),
        group("c-429", failing(429, "text/html", "<html>Too many requests</html>", None)),
        group("c-429-after", failing(429, "text/html", "<html>Too many requests</html>", Some("120"))),
        group("c-503", failing(503, "text/html", "<html>Service unavailable</html>", None)),
        group("c-html", failing(200, "text/html; charset=utf-8", LOGIN_PAGE, None)),
        group("c-row-bad", site(&bad_row)),
    ]
}

/// What the recording shows of Prowlarr's MyAnonamouse (goldens `native/myanonamouse.json` and
/// `native/myanonamouse-clock.json`): the rules dredgr's follows unless a difference is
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
            "the model changed: `cargo xt compare native myanonamouse`"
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

    fn cookie(request: &Value) -> Option<&str> {
        request["headers"].as_array().expect("headers").iter().find(|h| h[0] == "cookie").and_then(|h| h[1].as_str())
    }

    /// The searches: brackets as written, the term's non-words one space, `tor[cat][]=0` for
    /// all; films, shows and music ask nothing; the user's class asked by the add's test and
    /// kept; the `mam_id` the site set sent from then on, the setting's by the test.
    #[test]
    fn myanonamouse_asks_prowlarrs_queries() {
        let doc = golden(Phase::Cases);
        let uri = |g: &str, case: &str| {
            step(&doc, g, "search", Some(case))["upstream"][0]["uri"].as_str().map(str::to_string)
        };
        assert!(uri("modes-a", "q-special").expect("asked").starts_with("/tor/js/loadSearchJSONbasic.php?tor[text]=Ender+s+Game+Part+2+x+co+1+quoted+a+b+c+100+y&tor[searchType]=all&"));
        assert!(uri("modes-a", "rss").expect("asked").ends_with("&thumbnails=1&description=1&tor[cat][]=0"));
        assert_eq!(uri("modes-a", "q-symbols"), None);
        assert_eq!(uri("modes-c", "movie-q"), None);
        assert!(uri("cats-b", "unmapped-mixed").expect("asked").ends_with("&tor[cat][0]=79"));
        let add = &step(&doc, "modes-b", "add", None)["upstream"];
        assert_eq!(add[1]["uri"], "/jsonLoad.php");
        assert_eq!(step(&doc, "modes-b", "search", Some("book-rss"))["upstream"].as_array().map(Vec::len), Some(1));
        assert_eq!(
            cookie(&step(&doc, "cookie-rotated", "search", Some("after"))["upstream"][0]),
            Some("mam_id=dredgr-mam-fake-0000-0003")
        );
        assert_eq!(
            cookie(&step(&doc, "cookie-rotated", "test", None)["upstream"][0]),
            Some(format!("mam_id={}", super::MAM_ID).as_str())
        );
        assert_eq!(step(&doc, "wedge", "grab", None)["upstream"][0]["uri"], "/tor/download.php?tid=4111&fl=1");
    }

    /// Failures: a 403 the `mam_id`'s; any other status but 200, or a type without
    /// `application/json`, fails; `Nothing returned` is no torrents; a conversion that fails
    /// fails the search; the user's class failing fails the add.
    #[test]
    fn myanonamouse_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, status, items) in [
            ("e403-json", 429, 0),
            ("json-upper", 429, 0),
            ("json-charset", 200, 3),
            ("nothing-with-data", 200, 0),
            ("error-with-data", 200, 3),
            ("object-empty", 429, 0),
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), s["items"].as_array().map_or(0, Vec::len)), (Some(status), items), "{g}");
        }
        for g in ["vip-string", "added-iso", "author-empty-list", "size-null", "seeders-empty"] {
            assert_eq!(step(&doc, g, "search", Some(g))["status"], 429, "{g}");
        }
        for g in ["class-403", "class-list", "cookie-spaces"] {
            assert_eq!(step(&doc, g, "add", None)["status"], 400, "{g}");
        }
        let clock = golden(Phase::Clocked);
        assert_eq!(step(&clock, "c-429", "search", Some("after"))["upstream"][1]["uri"], "/jsonLoad.php");
    }
}
