//! TorrentPotato: the model of its API and the case table. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/TorrentPotato/*.cs` speaks it (read as data, custom-code
//! rule): CouchPotato's torrent provider API, no site of its own (the indexer's address is the
//! API URL, `{BASE}api/potato` here), no login. A search is `GET <API URL>?passkey=..&user=..
//! [&imdbid=tt..]&search=<term>`, answered with `{"results": [..], "total_results": n}` or
//! `{"error": ".."}`, each result's `release_name`, `torrent_id`, `details_url`,
//! `download_url`, `imdb_id`, `freeleech`, `type`, `size` (MB), `leechers`, `seeders` and
//! `publish_date`. No live provider was asked (no traffic to a live tracker): the dates'
//! form (`yyyy-MM-dd HH:mm:ss`, CouchPotato's), the extra fields and the error's text are
//! assumed; the recording shows what Prowlarr does with them.

use serde_json::{Value, json};

use super::avistaz::{TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "torrentpotato",
    implementation: "TorrentPotato",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

const JSON: &str = "application/json";
const HTML: &str = "text/html; charset=utf-8";

const API: &str = "api/potato";

/// The user and passkey are fakes.
fn creds() -> Vec<(&'static str, Value)> {
    vec![
        ("baseUrl", json!(format!("{{BASE}}{API}"))),
        ("user", json!("dredgr-user")),
        ("passkey", json!("pk-fake-0001")),
    ]
}

fn with(changes: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = creds();
    for (k, v) in changes {
        match s.iter_mut().find(|(n, _)| n == k) {
            Some(slot) => slot.1 = v.clone(),
            None => s.push((k, v.clone())),
        }
    }
    s
}

/// One result of the API's answer; even ids link a file on the site, odd ones a magnet.
fn result(id: u32, name: &str, mb: u64, date: &str, seeders: u32, leechers: u32) -> Value {
    let hash = format!("{:040x}", u64::from(id) * 0x9E37_79B9);
    let link = if id.is_multiple_of(2) {
        format!("{{BASE}}dl/{id}.torrent")
    } else {
        format!("magnet:?xt=urn:btih:{hash}&dn=potato{id}")
    };
    json!({
        "release_name": name,
        "torrent_id": id.to_string(),
        "details_url": format!("{{BASE}}details/{id}"),
        "download_url": link,
        "imdb_id": "tt15239678",
        "freeleech": id.is_multiple_of(3),
        "type": "movie",
        "size": mb,
        "leechers": leechers,
        "seeders": seeders,
        "publish_date": date,
    })
}

/// The results most groups are served, oldest first (the answer's order is not the date's).
fn results() -> Vec<Value> {
    vec![
        result(1, "Dune Part One 2021 1080p BluRay x264-GRP", 9_800, "2022-01-05 10:00:00", 40, 3),
        result(2, "Dune Part Two 2024 2160p UHD BluRay x265-GRP", 21_474, "2024-05-12 09:30:00", 120, 30),
        result(3, "Dune 1984 720p BluRay x264-OLD", 4_400, "2023-02-28 23:59:59", 5, 0),
    ]
}

/// The results a whole search answers: a dead one, one dated as another, one in the future.
fn all() -> Vec<Value> {
    let mut v = results();
    v.push(result(4, "Dead Movie 2020 720p", 700, "2020-02-01 00:00:00", 0, 0));
    v.push(result(5, "Same Date Movie 2023 1080p", 1_400, "2023-02-28 23:59:59", 9, 1));
    v.push(result(6, "Future Dated Movie 2031 1080p", 1, "2031-01-01 00:00:00", 2, 2));
    v
}

fn body(results: &[Value]) -> String {
    json!({"results": results, "total_results": results.len()}).to_string()
}

fn api_route(status: u16, content_type: &str, body: &str) -> Vec<Value> {
    vec![json!({"method": "GET", "path": API, "status": status, "content_type": content_type, "body": body})]
}

fn site_with(api: Vec<Value>) -> Value {
    let mut routes = api;
    for id in [2, 4, 6] {
        routes.push(json!({"method": "GET", "path": format!("dl/{id}.torrent"), "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
    }
    routes.push(json!({"method": "GET", "path": "", "status": 200, "content_type": HTML, "body": "<html><body>potato</body></html>"}));
    json!({"kind": "json", "total": 0, "routes": routes})
}

fn site(results: &[Value]) -> Value {
    site_with(api_route(200, JSON, &body(results)))
}

/// Results of the shapes Prowlarr is expected to read without failing, one answer.
fn shapes() -> Vec<Value> {
    let base = |id: u32, name: &str| result(id, name, 100, &format!("2024-03-{:02} 12:00:00", id), 5, 2);
    let mut v = vec![
        base(1, "  Padded   Title  "),
        base(2, "Tom &amp; Jerry &#39;n&#39; &lt;3&gt; &quot;q&quot; &eacute;"),
        base(3, "Caf\u{e9} \u{9032}\u{6483} \u{1f600}"),
        base(4, "Tab\tAnd\nNewline"),
    ];
    let mut h = base(5, "Hash Upper");
    h["download_url"] = json!("magnet:?xt=urn:btih:ABCDEF0123456789ABCDEF0123456789ABCDEF01&dn=x");
    v.push(h);
    let mut h = base(6, "Hash Mixed");
    h["download_url"] = json!("magnet:?xt=urn:btih:abcdefABCDEF0123456789abcdef0123456789ab");
    v.push(h);
    let mut h = base(7, "Magnet Other");
    h["download_url"] = json!("magnet:?dn=x&xt=urn:btih:00000000000000000000000000000000000000e7");
    v.push(h);
    let mut h = base(8, "Same Link A");
    h["download_url"] = json!("{BASE}dl/2.torrent");
    v.push(h);
    let mut h = base(9, "Same Link B");
    h["download_url"] = json!("{BASE}dl/2.torrent");
    v.push(h);
    let mut h = base(10, "Link Query");
    h["download_url"] = json!("{BASE}dl/4.torrent?id=4&k=a%20b");
    v.push(h);
    let mut h = base(11, "Details Missing");
    h.as_object_mut().expect("object").remove("details_url");
    v.push(h);
    let mut h = base(12, "Imdb Plain");
    h["imdb_id"] = json!("1234567");
    v.push(h);
    let mut h = base(13, "Imdb Other");
    h["imdb_id"] = json!("nm0000001");
    v.push(h);
    let mut h = base(14, "Imdb Empty");
    h["imdb_id"] = json!("");
    v.push(h);
    let mut h = base(15, "Counts Zero");
    h["seeders"] = json!(0);
    h["leechers"] = json!(0);
    v.push(h);
    let mut h = base(16, "Size Zero");
    h["size"] = json!(0);
    v.push(h);
    let mut h = base(17, "Extra Fields");
    h["extra"] = json!({"a": [1, 2], "b": null});
    v.push(h);
    let mut h = base(18, "Leechers Big");
    h["seeders"] = json!(2_000_000_000u64);
    h["leechers"] = json!(2_000_000_000u64);
    v.push(h);
    let mut h = base(19, "Counts Negative");
    h["seeders"] = json!(-2);
    h["leechers"] = json!(-5);
    v.push(h);
    v.push(base(20, ""));
    v.push(base(21, "   "));
    let mut h = base(22, "Name Null");
    h["release_name"] = Value::Null;
    v.push(h);
    let mut h = base(23, "Date Zulu");
    h["publish_date"] = json!("2024-03-23T12:00:00Z");
    v.push(h);
    let mut h = base(24, "Date Offset");
    h["publish_date"] = json!("2024-03-24T12:00:00+02:00");
    v.push(h);
    v
}

fn groups() -> Vec<Group> {
    let few = results;
    let mut g = vec![
        Group {
            name: "modes-a",
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Caps,
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "Dune")]),
                search(
                    "q-special",
                    &[("t", "search"), ("q", "Café & co +1 \"quoted\" a’b–c 100% (x) [y] <z> \\ / #h ?q=1")],
                ),
                search("spaces", &[("t", "search"), ("q", "  lead  and   trail  ")]),
                search("q-tab", &[("t", "search"), ("q", "Some\tMovie-Name: S.H.I.E.L.D's")]),
                search("q-blank", &[("t", "search"), ("q", "   ")]),
                search("q-cjk", &[("t", "search"), ("q", "日本語")]),
            ],
        },
        Group {
            name: "modes-movie",
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("movie-rss", &[("t", "movie")]),
                search("movie-q", &[("t", "movie"), ("q", "Dune Part Two")]),
                search("movie-year", &[("t", "movie"), ("q", "Dune"), ("year", "2024")]),
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt15239678")]),
                search("movie-imdb-q", &[("t", "movie"), ("imdbid", "tt15239678"), ("q", "Dune")]),
                search("movie-imdb-short", &[("t", "movie"), ("imdbid", "1234")]),
                search("movie-imdb-bare", &[("t", "movie"), ("imdbid", "15239678")]),
                search("movie-tmdb", &[("t", "movie"), ("tmdbid", "693134")]),
            ],
        },
        Group {
            name: "modes-other",
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("tv-rss", &[("t", "tvsearch")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1")]),
                search("music", &[("t", "music"), ("q", "Some Album")]),
                search("book", &[("t", "book"), ("q", "Some Book")]),
            ],
        },
        Group {
            name: "url-root",
            settings: with(&[("baseUrl", json!("{BASE}"))]),
            steps: vec![
                Step::Site { site: root_site(&few()) },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("keyword", &[("t", "search"), ("q", "Dune")]),
            ],
        },
        Group {
            name: "url-slash",
            settings: with(&[("baseUrl", json!(format!("{{BASE}}{API}/")))]),
            steps: vec![
                Step::Site { site: slash_site(&few()) },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("keyword", &[("t", "search"), ("q", "Dune")]),
            ],
        },
        Group {
            name: "url-query",
            settings: with(&[("baseUrl", json!(format!("{{BASE}}{API}?format=json")))]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("keyword", &[("t", "search"), ("q", "Dune")]),
            ],
        },
        Group {
            name: "url-chars",
            settings: with(&[("user", json!("me & you+1/é")), ("passkey", json!("pk=fake?&#1"))]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("keyword", &[("t", "search"), ("q", "Dune")]),
            ],
        },
        // Prowlarr refuses these adds without asking the API.
        Group {
            name: "add-no-user",
            settings: with(&[("user", json!(""))]),
            steps: vec![Step::Site { site: site(&few()) }, Step::Add { force: false }],
        },
        Group {
            name: "add-no-key",
            settings: with(&[("passkey", json!(""))]),
            steps: vec![Step::Site { site: site(&few()) }, Step::Add { force: false }],
        },
        Group {
            name: "cats",
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&all()) },
                Step::Add { force: false },
                search("all", &[("t", "search"), ("q", "thing")]),
                search("movies", &[("t", "search"), ("q", "thing"), ("cat", "2000")]),
                search("movies-hd", &[("t", "search"), ("q", "thing"), ("cat", "2040")]),
                search("tv", &[("t", "search"), ("q", "thing"), ("cat", "5000")]),
                search("custom", &[("t", "search"), ("q", "thing"), ("cat", "100001")]),
                search("movies-and-tv", &[("t", "search"), ("q", "thing"), ("cat", "2000,5000")]),
                search("movie-tv-cat", &[("t", "movie"), ("q", "thing"), ("cat", "5000")]),
            ],
        },
        Group {
            name: "paging",
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&all()) },
                Step::Add { force: false },
                search("limit", &[("t", "search"), ("q", "thing"), ("limit", "2")]),
                search("offset", &[("t", "search"), ("q", "thing"), ("offset", "3")]),
                search("offset-past", &[("t", "search"), ("q", "thing"), ("offset", "100")]),
            ],
        },
        Group {
            name: "rows",
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&all()) },
                Step::Add { force: false },
                search("keyword", &[("t", "search"), ("q", "thing")]),
                Step::Grab { item: 0 },
                Step::Grab { item: 1 },
                Step::Grab { item: 2 },
                Step::Test,
            ],
        },
        Group {
            name: "shapes",
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site(&shapes()) },
                search("shapes", &[("t", "search"), ("q", "shapes")]),
            ],
        },
        Group {
            name: "add-empty",
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&[]) },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("keyword", &[("t", "search"), ("q", "Dune")]),
            ],
        },
        Group {
            name: "add-error",
            settings: creds(),
            steps: vec![
                Step::Site { site: site_with(api_route(200, JSON, "{\"error\":\"Invalid passkey\"}")) },
                Step::Add { force: false },
                Step::ForceIfRefused,
                Step::Site { site: site(&few()) },
                search("keyword", &[("t", "search"), ("q", "Dune")]),
            ],
        },
        Group {
            name: "add-failing",
            settings: creds(),
            steps: vec![
                Step::Site { site: site_with(api_route(500, HTML, "<html>Server Error</html>")) },
                Step::Add { force: false },
                Step::ForceIfRefused,
                Step::Site { site: site(&few()) },
                search("keyword", &[("t", "search"), ("q", "Dune")]),
            ],
        },
    ];
    let one = || body(&results()[..1]);
    let failing: Vec<(&'static str, Vec<Value>)> = vec![
        ("e400", api_route(400, JSON, "{\"error\":\"bad request\"}")),
        ("e401", api_route(401, JSON, "{\"error\":\"Invalid passkey\"}")),
        ("e403", api_route(403, HTML, "<html>Forbidden</html>")),
        ("e404", api_route(404, HTML, "<html>Not found</html>")),
        ("e429", api_route(429, HTML, "<html>Too many requests</html>")),
        ("e500", api_route(500, HTML, "<html>Server Error</html>")),
        ("e503", api_route(503, HTML, "<html>Service unavailable</html>")),
        ("e204", api_route(204, JSON, "")),
        (
            "redirect-away",
            vec![
                json!({"method": "GET", "path": API, "status": 302, "content_type": HTML, "headers": [["Location", "/moved"]], "body": ""}),
            ],
        ),
        ("json-as-html", api_route(200, HTML, &one())),
        ("text-plain", api_route(200, "text/plain", &one())),
        ("empty-body", api_route(200, JSON, "")),
        ("null-body", api_route(200, JSON, "null")),
        ("empty-object", api_route(200, JSON, "{}")),
        ("results-null", api_route(200, JSON, "{\"results\":null,\"total_results\":0}")),
        ("results-empty", api_route(200, JSON, "{\"results\":[],\"total_results\":0}")),
        ("results-object", api_route(200, JSON, "{\"results\":{}}")),
        ("results-upper", api_route(200, JSON, &one().replace("\"results\"", "\"RESULTS\""))),
        ("error", api_route(200, JSON, "{\"error\":\"Invalid passkey\"}")),
        ("error-empty", api_route(200, JSON, &format!("{{\"error\":\"\",\"results\":{}}}", json!(&results()[..1])))),
        ("error-null", api_route(200, JSON, &format!("{{\"error\":null,\"results\":{}}}", json!(&results()[..1])))),
        ("error-number", api_route(200, JSON, &format!("{{\"error\":0,\"results\":{}}}", json!(&results()[..1])))),
        (
            "error-with-results",
            api_route(200, JSON, &format!("{{\"error\":\"partial\",\"results\":{}}}", json!(&results()[..1]))),
        ),
        (
            "total-text",
            api_route(200, JSON, &format!("{{\"total_results\":\"many\",\"results\":{}}}", json!(&results()[..1]))),
        ),
        ("result-null", api_route(200, JSON, &format!("{{\"results\":[null,{}]}}", results()[0]))),
        ("result-number", api_route(200, JSON, &format!("{{\"results\":[5,{}]}}", results()[0]))),
        ("array-body", api_route(200, JSON, &format!("[{}]", results()[0]))),
        ("html", api_route(200, JSON, "<!DOCTYPE html><html><body>Just a moment...</body></html>")),
        ("truncated", api_route(200, JSON, &one()[..120])),
        (
            "trailing-comma",
            api_route(200, JSON, &{
                let b = one();
                format!("{},}}", &b[..b.len() - 1])
            }),
        ),
        ("comment", api_route(200, JSON, &format!("/* results */{}", one()))),
        ("bom", api_route(200, JSON, &format!("\u{feff}{}", one()))),
        ("trailing-text", api_route(200, JSON, &format!("{} x", one()))),
        ("trailing-html", api_route(200, JSON, &format!("{}<!-- 0.012s -->", one()))),
        ("trailing-space", api_route(200, JSON, &format!("{} \r\n", one()))),
        ("latin1", {
            let mut r = api_route(
                200,
                "application/json; charset=iso-8859-1",
                &one().replacen("\"release_name\":\"", "\"release_name\":\"Caf\u{e9} ", 1),
            );
            r[0]["body_latin1"] = json!(true);
            r
        }),
        ("charset-unknown", {
            let mut r = api_route(
                200,
                "application/json; charset=x-unknown",
                &one().replacen("\"release_name\":\"", "\"release_name\":\"Caf\u{e9} ", 1),
            );
            r[0]["body_latin1"] = json!(true);
            r
        }),
        ("latin1-undeclared", {
            let mut r =
                api_route(200, JSON, &one().replacen("\"release_name\":\"", "\"release_name\":\"Caf\u{e9} ", 1));
            r[0]["body_latin1"] = json!(true);
            r
        }),
    ];
    for (name, route) in failing {
        let mut s = site_with(route);
        if name.starts_with("redirect-") {
            s["routes"].as_array_mut().expect("routes").insert(0, json!({"method": "GET", "path": "moved", "status": 200, "content_type": JSON, "body": body(&results()[..2])}));
        }
        g.push(Group {
            name,
            settings: creds(),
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
    // A group each: Prowlarr backs an indexer off after a failure.
    type Change = fn(&mut Value);
    let variants: Vec<(&'static str, Change)> = vec![
        ("seeders-text", |v| v["seeders"] = json!("50")),
        ("seeders-text-fraction", |v| v["seeders"] = json!("50.0")),
        ("seeders-text-empty", |v| v["seeders"] = json!("")),
        ("seeders-text-space", |v| v["seeders"] = json!(" 50 ")),
        ("seeders-text-plus", |v| v["seeders"] = json!("+50")),
        ("seeders-float", |v| v["seeders"] = json!(50.0)),
        ("seeders-null", |v| v["seeders"] = Value::Null),
        ("seeders-big", |v| v["seeders"] = json!(3_000_000_000u64)),
        ("leechers-text", |v| v["leechers"] = json!("x")),
        ("size-text", |v| v["size"] = json!("9800")),
        ("size-float", |v| v["size"] = json!(9800.5)),
        ("size-null", |v| v["size"] = Value::Null),
        ("size-neg", |v| v["size"] = json!(-1)),
        ("size-huge", |v| v["size"] = json!(9_300_000_000_000_000i64)),
        ("size-missing", |v| drop(v.as_object_mut().expect("object").remove("size"))),
        ("date-null", |v| v["publish_date"] = Value::Null),
        ("date-missing", |v| drop(v.as_object_mut().expect("object").remove("publish_date"))),
        ("date-number", |v| v["publish_date"] = json!(1_711_126_883)),
        ("date-text", |v| v["publish_date"] = json!("yesterday")),
        ("date-empty", |v| v["publish_date"] = json!("")),
        ("date-iso-ms", |v| v["publish_date"] = json!("2022-01-05T10:00:00.123Z")),
        ("date-ms-json", |v| v["publish_date"] = json!("/Date(1641376800000)/")),
        ("date-us", |v| v["publish_date"] = json!("01/05/2022 10:00:00")),
        ("date-rfc", |v| v["publish_date"] = json!("Wed, 05 Jan 2022 10:00:00 GMT")),
        ("date-only", |v| v["publish_date"] = json!("2022-01-05")),
        ("name-number", |v| v["release_name"] = json!(1984)),
        ("name-missing", |v| drop(v.as_object_mut().expect("object").remove("release_name"))),
        ("link-missing", |v| drop(v.as_object_mut().expect("object").remove("download_url"))),
        ("link-null", |v| v["download_url"] = Value::Null),
        ("link-empty", |v| v["download_url"] = json!("")),
        ("link-number", |v| v["download_url"] = json!(42)),
        ("link-relative", |v| v["download_url"] = json!("dl/2.torrent")),
        ("details-null", |v| v["details_url"] = Value::Null),
        ("imdb-number", |v| v["imdb_id"] = json!(15_239_678)),
        ("imdb-null", |v| v["imdb_id"] = Value::Null),
        ("freeleech-text", |v| v["freeleech"] = json!("yes")),
        ("freeleech-number", |v| v["freeleech"] = json!(1)),
        ("freeleech-null", |v| v["freeleech"] = Value::Null),
        ("id-number", |v| v["torrent_id"] = json!(5)),
        ("id-object", |v| v["torrent_id"] = json!({"n": 5})),
        ("type-list", |v| v["type"] = json!(["movie"])),
        ("key-case", |v| {
            let o = v.as_object_mut().expect("object");
            for (from, to) in [("release_name", "Release_Name"), ("seeders", "SEEDERS"), ("size", "Size")] {
                let x = o.remove(from).expect("key");
                o.insert(to.into(), x);
            }
        }),
        ("key-camel", |v| {
            let o = v.as_object_mut().expect("object");
            let x = o.remove("release_name").expect("key");
            o.insert("releaseName".into(), x);
        }),
        ("not-object", |v| *v = json!("a result")),
    ];
    for (case, change) in variants {
        let mut e = few();
        change(&mut e[0]);
        g.push(Group {
            name: case,
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site_with(api_route(200, JSON, &body(&e))) },
                search(case, &[("t", "search"), ("q", "Dune")]),
            ],
        });
    }
    g
}

fn slash_site(results: &[Value]) -> Value {
    let mut s = site(results);
    s["routes"].as_array_mut().expect("routes").insert(
        0,
        json!({"method": "GET", "path": format!("{API}/"), "status": 200, "content_type": JSON, "body": body(results)}),
    );
    s
}

fn root_site(results: &[Value]) -> Value {
    let mut s = site_with(Vec::new());
    let routes = s["routes"].as_array_mut().expect("routes");
    routes.retain(|r| r["path"] != "");
    routes.push(json!({"method": "GET", "path": "", "status": 200, "content_type": JSON, "body": body(results)}));
    s
}

/// The second phase, on the stepped clock: the back-off after each of the API's failures, the
/// answers during it, the search once it ran out.
fn clocked() -> Vec<Group> {
    let q = |case: &'static str| search(case, &[("t", "search"), ("q", "Dune")]);
    let failing = |status: u16, body: &str, retry_after: Option<&str>| {
        let mut r = api_route(status, HTML, body);
        if let Some(after) = retry_after {
            for route in &mut r {
                route["headers"] = json!([["Retry-After", after]]);
            }
        }
        site_with(r)
    };
    let group = |name: &'static str, failing: Value| Group {
        name,
        settings: creds(),
        steps: vec![
            Step::Site { site: site(&results()) },
            Step::Add { force: false },
            q("first"),
            Step::Site { site: failing },
            q("limited"),
            q("held"),
            Step::Caps,
            Step::Site { site: site(&results()) },
            Step::Past,
            q("after"),
        ],
    };
    let mut bad = results();
    bad[0]["seeders"] = json!("bad");
    vec![
        group("c-403", failing(403, "<html>Forbidden</html>", None)),
        group("c-429", failing(429, "<html>Too many requests</html>", None)),
        group("c-429-after", failing(429, "<html>Too many requests</html>", Some("120"))),
        group("c-503", failing(503, "<html>Service unavailable</html>", None)),
        group("c-error", site_with(api_route(200, JSON, "{\"error\":\"Invalid passkey\"}"))),
        group("c-bad-row", site(&bad)),
    ]
}

/// What the recording shows of Prowlarr's TorrentPotato (goldens `native/torrentpotato.json` and
/// `native/torrentpotato-clock.json`): the rules dredgr's follows unless a
/// difference is declared.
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
            "the model changed: `cargo xt compare native torrentpotato`"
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

    fn uris(s: &Value) -> Vec<String> {
        s["upstream"].as_array().into_iter().flatten().map(|u| u["uri"].as_str().unwrap_or("").to_string()).collect()
    }

    /// Every basic or movie search one GET of the API URL (its own query kept, a trailing slash
    /// too) with the key, the user, a movie's IMDb id and the term trimmed only, all as
    /// `Uri.EscapeDataString` writes them (a space `%20` when there is no term); TV, music, book
    /// searches, a parameter or category the caps lack ask nothing; redirects not followed.
    #[test]
    fn torrentpotato_asks_as_prowlarr() {
        let doc = golden(Phase::Cases);
        let at = |rest: &str| format!("/api/potato?passkey=pk-fake-0001&user=dredgr-user{rest}");
        for (g, kind, case, uri) in [
            ("modes-a", "add", None, at("&search=%20")),
            ("modes-a", "search", Some("spaces"), at("&search=lead%20%20and%20%20%20trail")),
            ("modes-a", "search", Some("q-tab"), at("&search=Some%09Movie-Name%3A%20S.H.I.E.L.D%27s")),
            ("modes-movie", "search", Some("movie-imdb-q"), at("&imdbid=tt15239678&search=Dune")),
            ("modes-movie", "search", Some("movie-imdb-short"), at("&imdbid=tt0001234&search=%20")),
            ("url-root", "search", Some("keyword"), "/?passkey=pk-fake-0001&user=dredgr-user&search=Dune".into()),
            (
                "url-slash",
                "search",
                Some("keyword"),
                "/api/potato/?passkey=pk-fake-0001&user=dredgr-user&search=Dune".into(),
            ),
            (
                "url-query",
                "search",
                Some("keyword"),
                "/api/potato?format=json&passkey=pk-fake-0001&user=dredgr-user&search=Dune".into(),
            ),
            (
                "url-chars",
                "search",
                Some("keyword"),
                "/api/potato?passkey=pk%3Dfake%3F%26%231&user=me%20%26%20you%2B1%2F%C3%A9&search=Dune".into(),
            ),
            ("redirect-away", "search", Some("keyword"), at("&search=Dune")),
        ] {
            assert_eq!(uris(step(&doc, g, kind, case)), [uri], "{g} {case:?}");
        }
        for (g, case) in [
            ("modes-movie", "movie-year"),
            ("modes-movie", "movie-tmdb"),
            ("modes-other", "tv-q"),
            ("modes-other", "music"),
            ("modes-other", "book"),
            ("cats", "movies-hd"),
            ("cats", "custom"),
        ] {
            assert!(uris(step(&doc, g, "search", Some(case))).is_empty(), "{g} {case}: not asked");
        }
    }

    /// Answers: anything but 200 fails (a redirect too), whatever the content type; no body,
    /// null, `{}` or no `results` no releases; an `error` (empty too, not null) fails; Newtonsoft's
    /// conversions fail the search on a value it cannot take, where dredgr leaves the row out.
    #[test]
    fn torrentpotato_answers_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, status, items) in [
            ("e204", 429, 0),
            ("redirect-away", 429, 0),
            ("text-plain", 200, 1),
            ("empty-body", 200, 0),
            ("null-body", 200, 0),
            ("results-null", 200, 0),
            ("results-object", 429, 0),
            ("error", 429, 0),
            ("error-empty", 429, 0),
            ("error-null", 200, 1),
            ("total-text", 429, 0),
            ("result-null", 429, 0),
            ("trailing-comma", 200, 1),
            ("bom", 200, 1),
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), s["items"].as_array().map_or(0, Vec::len)), (Some(status), items), "{g}");
        }
        for (g, status) in [
            ("seeders-text", 200),
            ("seeders-float", 429),
            ("size-float", 200),
            ("date-empty", 200),
            ("date-number", 429),
            ("date-text", 429),
            ("link-null", 429),
            ("link-relative", 500),
            ("freeleech-text", 429),
            ("key-case", 200),
        ] {
            assert_eq!(step(&doc, g, "search", Some(g))["status"], status, "{g}");
        }
        let rows = step(&doc, "rows", "search", Some("keyword"))["items"].as_array().cloned().unwrap_or_default();
        let dates: Vec<&str> = rows.iter().map(|i| i["pubDate"].as_str().unwrap_or("")).collect();
        assert_eq!(
            dates[..2],
            ["Wed, 01 Jan 2031 00:00:00 +0000", "Sun, 12 May 2024 09:30:00 +0000"],
            "newest first, UTC"
        );
        let first = &rows[1];
        assert!(
            first["guid"].as_str().is_some_and(|g| g.starts_with("potato-http") && g.ends_with("/dl/2.torrent")),
            "a file's GUID its link: {}",
            first["guid"]
        );
        assert_eq!(
            (first["size"].as_str(), first["attr:peers"].as_str()),
            (Some("21474000000"), Some("150")),
            "MB as 10^6 bytes; peers the sum"
        );
        assert!(
            rows.iter().any(|i| i["guid"].as_str().is_some_and(|g| g.len() == 47 && g.starts_with("potato-0"))),
            "a magnet's GUID its hash"
        );
        let huge = &step(&doc, "size-huge", "search", Some("size-huge"))["items"][2];
        assert_eq!(huge["size"], "2840986850385985536", "MB times 10^6 wrapped at 64 bits");
    }
}
