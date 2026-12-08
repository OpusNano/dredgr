//! TorrentsCSV: the model of its API and the case table. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/TorrentsCSV.cs` speaks it (read as data, custom-code rule):
//! a public search engine over a torrent database, no login, no RSS. A search is `GET
//! <base>service/search?size=100&q=<term>` (a term of 3 characters at least; none: not asked),
//! answered with `{"torrents": [..]}`, each torrent's `infohash`, `name`, `size_bytes`,
//! `created_unix`, `seeders`, `leechers` and `completed`. The site was not visited (no traffic
//! to a live tracker): the answer's fields beyond what Prowlarr's reader takes (`rowid`,
//! `scraped_date`, `next`) are assumed.

use serde_json::{Value, json};

use super::avistaz::search;
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "torrentscsv",
    implementation: "TorrentsCSV",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

const JSON: &str = "application/json";
const HTML: &str = "text/html; charset=utf-8";

fn torrent(id: u32, name: &str, bytes: u64, created: i64, seeders: u32, leechers: u32, completed: u32) -> Value {
    json!({
        "rowid": 1000 + id,
        "infohash": format!("{:040x}", u64::from(id) * 0x9E37_79B9),
        "name": name,
        "size_bytes": bytes,
        "created_unix": created,
        "seeders": seeders,
        "leechers": leechers,
        "completed": completed,
        "scraped_date": 1_716_192_000,
    })
}

/// The torrents most groups are served: a TV episode, a film, an album, oldest first (the
/// answer's order is not the date's).
pub(super) fn torrents() -> Vec<Value> {
    vec![
        torrent(1, "Some Artist - Some Album (2023) [FLAC]", 412_000_000, 1_704_164_645, 3, 0, 17),
        torrent(2, "Sousou no Frieren S01E28 1080p WEB H264-GRP", 1_446_036_224, 1_711_126_883, 50, 7, 1200),
        torrent(3, "Dune Part Two 2024 2160p UHD BluRay x265-GRP", 21_474_836_480, 1_715_508_000, 120, 30, 4000),
    ]
}

/// The torrents a whole search answers: dead ones, one dated as another, one in the future.
fn all() -> Vec<Value> {
    let mut v = torrents();
    v.push(torrent(4, "Dead Torrent 2020 720p", 700_000_000, 1_706_839_322, 0, 0, 0));
    v.push(torrent(5, "[Group] Some Anime - 05 (1080p)", 1_400_000_000, 1_711_126_883, 9, 1, 30));
    v.push(torrent(6, "Some Ebook Collection EPUB", 50_000_000, 1_420_070_400, 4, 0, 2));
    v.push(torrent(7, "Future Dated Thing", 1_000, 1_900_000_000, 2, 2, 0));
    v
}

pub(super) fn body(torrents: &[Value]) -> String {
    json!({"torrents": torrents, "next": 1007}).to_string()
}

fn api_route(status: u16, content_type: &str, body: &str) -> Vec<Value> {
    vec![
        json!({"method": "GET", "path": "service/search", "status": status, "content_type": content_type, "body": body}),
    ]
}

fn site_with(api: Vec<Value>) -> Value {
    let mut routes = api;
    routes.push(json!({"method": "GET", "path": "", "status": 200, "content_type": HTML, "body": "<html><body>Torrents.csv</body></html>"}));
    json!({"kind": "json", "total": 0, "routes": routes})
}

fn site(torrents: &[Value]) -> Value {
    site_with(api_route(200, JSON, &body(torrents)))
}

/// Torrents of the shapes Prowlarr is expected to read without failing, one answer: names
/// (the details link is made of them), hashes, counts, dates.
fn shapes() -> Vec<Value> {
    let base = |id: u32, name: &str| torrent(id, name, 1_000_000, 1_711_000_000 + i64::from(id), 5, 2, 1);
    let mut v = vec![
        base(1, "  Padded   Title  "),
        base(2, "Tom & Jerry #1 100% a+b=c ?x=y <3> \"q\" \\ / [z]"),
        base(3, "Caf\u{e9} \u{9032}\u{6483} \u{1f600} \u{202e}rtl"),
        base(4, "Tab\tAnd\nNewline"),
    ];
    let mut h = base(5, "Hash Upper");
    h["infohash"] = json!("ABCDEF0123456789ABCDEF0123456789ABCDEF01");
    v.push(h);
    let mut h = base(6, "Hash Empty");
    h["infohash"] = json!("");
    v.push(h);
    let mut h = base(7, "Hash Null");
    h["infohash"] = Value::Null;
    v.push(h);
    let mut h = base(8, "Hash Short");
    h["infohash"] = json!("abc");
    v.push(h);
    let mut h = base(9, "Hash Spaced");
    h["infohash"] = json!(" 00000000000000000000000000000000000000e9 ");
    v.push(h);
    let mut h = base(10, "Hash Twice A");
    h["infohash"] = json!("00000000000000000000000000000000000000aa");
    v.push(h);
    let mut h = base(11, "Hash Twice B");
    h["infohash"] = json!("00000000000000000000000000000000000000aa");
    v.push(h);
    let mut h = base(12, "Hash Twice Case");
    h["infohash"] = json!("00000000000000000000000000000000000000AA");
    v.push(h);
    let mut h = base(13, "Seeders Zero");
    h["seeders"] = json!(0);
    h["leechers"] = json!(0);
    v.push(h);
    let mut h = base(14, "Counts Null");
    h["seeders"] = Value::Null;
    h["leechers"] = Value::Null;
    h["completed"] = Value::Null;
    v.push(h);
    let mut h = base(15, "Counts Missing");
    for k in ["seeders", "leechers", "completed"] {
        h.as_object_mut().expect("object").remove(k);
    }
    v.push(h);
    let mut h = base(16, "Size Zero");
    h["size_bytes"] = json!(0);
    v.push(h);
    let mut h = base(17, "Size Missing");
    h.as_object_mut().expect("object").remove("size_bytes");
    v.push(h);
    let mut h = base(18, "Created Missing");
    h.as_object_mut().expect("object").remove("created_unix");
    v.push(h);
    let mut h = base(19, "Created Zero");
    h["created_unix"] = json!(0);
    v.push(h);
    let mut h = base(20, "Created Negative");
    h["created_unix"] = json!(-86_400);
    v.push(h);
    let mut h = base(21, "Extra Fields");
    h["extra"] = json!({"a": [1, 2], "b": null});
    h["rowid"] = Value::Null;
    v.push(h);
    let mut h = base(22, "Leechers Big");
    h["seeders"] = json!(2_000_000_000u64);
    h["leechers"] = json!(2_000_000_000u64);
    v.push(h);
    let mut h = base(23, "Size Big");
    h["size_bytes"] = json!(9_000_000_000_000_000_000u64 / 2);
    v.push(h);
    let mut h = base(24, "Completed Negative");
    h["completed"] = json!(-5);
    h["seeders"] = json!(-2);
    v.push(h);
    let mut h = base(25, "");
    h["infohash"] = json!("00000000000000000000000000000000000000f5");
    v.push(h);
    let mut h = base(26, "Name Null");
    h["name"] = Value::Null;
    h["infohash"] = json!("00000000000000000000000000000000000000f6");
    v.push(h);
    let mut h = base(27, "   ");
    h["infohash"] = json!("00000000000000000000000000000000000000f7");
    v.push(h);
    v
}

fn groups() -> Vec<Group> {
    let plain = Vec::new;
    let few = torrents;
    let mut g = vec![
        Group {
            name: "modes-a",
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Caps,
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "Frieren")]),
                search(
                    "q-special",
                    &[("t", "search"), ("q", "Café & co +1 \"quoted\" a’b–c 100% (x) [y] <z> \\ / #h ?q=1")],
                ),
                search("spaces", &[("t", "search"), ("q", "  lead  and   trail  ")]),
                search("q-tab", &[("t", "search"), ("q", "Some\tShow-Name: S.H.I.E.L.D's")]),
                search("q-blank", &[("t", "search"), ("q", "   ")]),
                search("q-two", &[("t", "search"), ("q", "ab")]),
                search("q-three", &[("t", "search"), ("q", "abc")]),
                search("q-two-padded", &[("t", "search"), ("q", "  ab  ")]),
                search("q-two-dots", &[("t", "search"), ("q", "a.b")]),
                search("q-cjk-two", &[("t", "search"), ("q", "日本")]),
                search("q-cjk-three", &[("t", "search"), ("q", "日本語")]),
                search("q-emoji", &[("t", "search"), ("q", "😀a")]),
                search("q-emoji-one", &[("t", "search"), ("q", "😀")]),
                search("q-accent", &[("t", "search"), ("q", "e\u{301}a")]),
            ],
        },
        Group {
            name: "modes-tv",
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("tv-rss", &[("t", "tvsearch")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "Some Show")]),
                search("tv-season", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1")]),
                search("tv-season-ep", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "2"), ("ep", "5")]),
                search("tv-ep-only", &[("t", "tvsearch"), ("q", "Some Show"), ("ep", "7")]),
                search("tv-daily", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "2024"), ("ep", "11/05")]),
                search("tv-season-only", &[("t", "tvsearch"), ("season", "3")]),
                search("tv-ep-no-q", &[("t", "tvsearch"), ("ep", "3")]),
                search("tv-short-q", &[("t", "tvsearch"), ("q", "Ab"), ("season", "1")]),
                search("tv-big", &[("t", "tvsearch"), ("q", "One Piece"), ("season", "21"), ("ep", "1123")]),
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt0320037"), ("q", "Some Show")]),
            ],
        },
        Group {
            name: "modes-c",
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("movie-rss", &[("t", "movie")]),
                search("movie-q", &[("t", "movie"), ("q", "Dune Part Two (2024)")]),
                search("movie-year", &[("t", "movie"), ("q", "Dune"), ("year", "2024")]),
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt15239678")]),
                search("music", &[("t", "music"), ("q", "Some Album")]),
                search("book", &[("t", "book"), ("q", "Some Ebook")]),
            ],
        },
        Group {
            name: "cats",
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&all()) },
                Step::Add { force: false },
                search("all", &[("t", "search"), ("q", "thing")]),
                search("other", &[("t", "search"), ("q", "thing"), ("cat", "8000")]),
                search("other-misc", &[("t", "search"), ("q", "thing"), ("cat", "8010")]),
                search("movies", &[("t", "search"), ("q", "thing"), ("cat", "2000")]),
                search("custom", &[("t", "search"), ("q", "thing"), ("cat", "100001")]),
                search("movies-and-other", &[("t", "search"), ("q", "thing"), ("cat", "2000,8000")]),
                search("tv-other", &[("t", "tvsearch"), ("q", "thing"), ("cat", "8000")]),
            ],
        },
        Group {
            name: "paging",
            settings: plain(),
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
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&all()) },
                Step::Add { force: false },
                search("keyword", &[("t", "search"), ("q", "thing")]),
                Step::Grab { item: 0 },
                Step::Grab { item: 1 },
                Step::Test,
            ],
        },
        Group {
            name: "shapes",
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site(&shapes()) },
                search("shapes", &[("t", "search"), ("q", "shapes")]),
            ],
        },
        Group {
            name: "add-empty",
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&[]) },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("keyword", &[("t", "search"), ("q", "Frieren")]),
            ],
        },
        Group {
            name: "add-dead",
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&all()[3..4]) },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("keyword", &[("t", "search"), ("q", "Frieren")]),
            ],
        },
        Group {
            name: "add-failing",
            settings: plain(),
            steps: vec![
                Step::Site { site: site_with(api_route(500, HTML, "<html>Server Error</html>")) },
                Step::Add { force: false },
                Step::ForceIfRefused,
                Step::Site { site: site(&few()) },
                search("keyword", &[("t", "search"), ("q", "Frieren")]),
            ],
        },
    ];
    let one = || body(&torrents()[..1]);
    let failing: Vec<(&'static str, Vec<Value>)> = vec![
        ("e400", api_route(400, JSON, "{\"error\":\"bad request\"}")),
        ("e403", api_route(403, HTML, "<html>Forbidden</html>")),
        ("e404", api_route(404, HTML, "<html>Not found</html>")),
        ("e429", api_route(429, HTML, "<html>Too many requests</html>")),
        ("e500", api_route(500, HTML, "<html>Server Error</html>")),
        ("e503", api_route(503, HTML, "<html>Service unavailable</html>")),
        ("e204", api_route(204, JSON, "")),
        (
            "redirect-away",
            vec![
                json!({"method": "GET", "path": "service/search", "status": 302, "content_type": HTML, "headers": [["Location", "/moved"]], "body": ""}),
            ],
        ),
        (
            "redirect-301",
            vec![
                json!({"method": "GET", "path": "service/search", "status": 301, "content_type": HTML, "headers": [["Location", "/moved"]], "body": ""}),
            ],
        ),
        ("json-as-html", api_route(200, HTML, &one())),
        ("json-charset", api_route(200, "application/json; charset=utf-8", &one())),
        ("text-plain", api_route(200, "text/plain", &one())),
        ("no-type", api_route(200, "", &one())),
        ("empty-body", api_route(200, JSON, "")),
        ("null-body", api_route(200, JSON, "null")),
        ("empty-object", api_route(200, JSON, "{}")),
        ("torrents-null", api_route(200, JSON, "{\"torrents\":null}")),
        ("torrents-empty", api_route(200, JSON, "{\"torrents\":[],\"next\":null}")),
        ("torrents-object", api_route(200, JSON, "{\"torrents\":{}}")),
        ("torrents-upper", api_route(200, JSON, &one().replace("\"torrents\"", "\"TORRENTS\""))),
        ("torrent-null", api_route(200, JSON, &format!("{{\"torrents\":[null,{}]}}", torrents()[0]))),
        ("torrent-number", api_route(200, JSON, &format!("{{\"torrents\":[5,{}]}}", torrents()[0]))),
        ("array-body", api_route(200, JSON, &format!("[{}]", torrents()[0]))),
        ("html", api_route(200, JSON, "<!DOCTYPE html><html><body>Just a moment...</body></html>")),
        ("truncated", api_route(200, JSON, &one()[..120])),
        (
            "trailing-comma",
            api_route(200, JSON, &{
                let b = one();
                format!("{},}}", &b[..b.len() - 1])
            }),
        ),
        ("comment", api_route(200, JSON, &format!("/* torrents */{}", one()))),
        ("bom", api_route(200, JSON, &format!("\u{feff}{}", one()))),
        ("trailing-text", api_route(200, JSON, &format!("{} x", one()))),
        ("trailing-html", api_route(200, JSON, &format!("{}<!-- 0.012s -->", one()))),
        ("trailing-space", api_route(200, JSON, &format!("{} \r\n", one()))),
        ("latin1", {
            let mut r = api_route(
                200,
                "application/json; charset=iso-8859-1",
                &one().replacen("\"name\":\"", "\"name\":\"Caf\u{e9} ", 1),
            );
            r[0]["body_latin1"] = json!(true);
            r
        }),
        ("latin1-undeclared", {
            let mut r = api_route(200, JSON, &one().replacen("\"name\":\"", "\"name\":\"Caf\u{e9} ", 1));
            r[0]["body_latin1"] = json!(true);
            r
        }),
    ];
    for (name, route) in failing {
        let mut s = site_with(route);
        if name.starts_with("redirect-") {
            s["routes"].as_array_mut().expect("routes").insert(0, json!({"method": "GET", "path": "moved", "status": 200, "content_type": JSON, "body": body(&torrents()[..2])}));
        }
        g.push(Group {
            name,
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: s },
                search("keyword", &[("t", "search"), ("q", "Frieren")]),
                Step::Site { site: site(&few()) },
                search("after", &[("t", "search"), ("q", "Frieren")]),
            ],
        });
    }
    // A group each: Prowlarr backs an indexer off after a failure.
    type Change = fn(&mut Value);
    let variants: Vec<(&'static str, Change)> = vec![
        ("seeders-text", |v| v["seeders"] = json!("50")),
        ("seeders-text-fraction", |v| v["seeders"] = json!("50.0")),
        ("seeders-text-empty", |v| v["seeders"] = json!("")),
        ("seeders-text-space", |v| v["seeders"] = json!(" 50")),
        ("seeders-text-plus", |v| v["seeders"] = json!("+50")),
        ("seeders-text-zeros", |v| v["seeders"] = json!("050")),
        ("seeders-text-exp", |v| v["seeders"] = json!("5e1")),
        ("seeders-text-neg", |v| v["seeders"] = json!("-50")),
        ("size-text-plus", |v| v["size_bytes"] = json!("+412000000")),
        ("seeders-float", |v| v["seeders"] = json!(50.0)),
        ("seeders-big", |v| v["seeders"] = json!(3_000_000_000u64)),
        ("leechers-text", |v| v["leechers"] = json!("7")),
        ("leechers-neg", |v| v["leechers"] = json!(-3)),
        ("completed-text", |v| v["completed"] = json!("17")),
        ("completed-bool", |v| v["completed"] = json!(true)),
        ("size-null", |v| v["size_bytes"] = Value::Null),
        ("size-text", |v| v["size_bytes"] = json!("412000000")),
        ("size-float", |v| v["size_bytes"] = json!(4.12e8)),
        ("size-neg", |v| v["size_bytes"] = json!(-1)),
        ("size-huge", |v| v["size_bytes"] = json!(18_000_000_000_000_000_000u64)),
        ("created-null", |v| v["created_unix"] = Value::Null),
        ("created-text", |v| v["created_unix"] = json!("1704164645")),
        ("created-float", |v| v["created_unix"] = json!(1_704_164_645.5)),
        ("created-ms", |v| v["created_unix"] = json!(1_704_164_645_000i64)),
        ("created-far", |v| v["created_unix"] = json!(253_402_300_800i64)),
        ("created-last", |v| v["created_unix"] = json!(253_402_300_799i64)),
        ("created-before-one", |v| v["created_unix"] = json!(-62_135_596_801i64)),
        ("name-number", |v| v["name"] = json!(1984)),
        ("name-missing", |v| drop(v.as_object_mut().expect("object").remove("name"))),
        ("hash-number", |v| v["infohash"] = json!(1234)),
        ("hash-missing", |v| drop(v.as_object_mut().expect("object").remove("infohash"))),
        ("key-case", |v| {
            let t = v["name"].take();
            v.as_object_mut().expect("object").remove("name");
            v["Name"] = t;
            let s = v["seeders"].take();
            v.as_object_mut().expect("object").remove("seeders");
            v["SEEDERS"] = s;
            let s = v["size_bytes"].take();
            v.as_object_mut().expect("object").remove("size_bytes");
            v["Size_Bytes"] = s;
        }),
        ("key-twice", |v| v["name"] = json!("Twice First")),
        ("not-object", |v| *v = json!("a torrent")),
    ];
    for (case, change) in variants {
        let mut e = few();
        change(&mut e[0]);
        let mut answer = body(&e);
        if case == "key-twice" {
            // System.Text.Json keeps the last of a key written twice.
            answer = answer.replacen("\"name\":\"Twice First\"", "\"name\":\"Twice First\",\"name\":\"Twice Last\"", 1);
        }
        g.push(Group {
            name: case,
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site_with(api_route(200, JSON, &answer)) },
                search(case, &[("t", "search"), ("q", "Frieren")]),
            ],
        });
    }
    g
}

/// The second phase, on the stepped clock: the back-off after each of the site's failures, the
/// answers during it, the search once it ran out.
fn clocked() -> Vec<Group> {
    let q = |case: &'static str| search(case, &[("t", "search"), ("q", "Frieren")]);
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
        settings: Vec::new(),
        steps: vec![
            Step::Site { site: site(&torrents()) },
            Step::Add { force: false },
            q("first"),
            Step::Site { site: failing },
            q("limited"),
            q("held"),
            Step::Caps,
            Step::Site { site: site(&torrents()) },
            Step::Past,
            q("after"),
        ],
    };
    let mut bad = torrents();
    bad[0]["seeders"] = json!("bad");
    vec![
        group("c-403", failing(403, "<html>Forbidden</html>", None)),
        group("c-429", failing(429, "<html>Too many requests</html>", None)),
        group("c-429-after", failing(429, "<html>Too many requests</html>", Some("120"))),
        group("c-503", failing(503, "<html>Service unavailable</html>", None)),
        group("c-bad-row", site(&bad)),
    ]
}

/// What the recording shows of Prowlarr's TorrentsCSV (goldens `native/torrentscsv.json` and
/// `native/torrentscsv-clock.json`): the rules dredgr's follows unless a difference
/// is declared.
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
            "the model changed: `cargo xt compare native torrentscsv`"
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
        s["upstream"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|u| format!("{} {}", u["method"].as_str().unwrap_or(""), u["uri"].as_str().unwrap_or("")))
            .collect()
    }

    /// Every search one GET of the term cleaned (TV's episode added), 3 characters at least;
    /// none without a term, the test searching `test`; redirects followed.
    #[test]
    fn torrentscsv_asks_as_prowlarr() {
        let doc = golden(Phase::Cases);
        for (g, kind, case, uri) in [
            ("modes-a", "add", None, "GET /service/search?size=100&q=test"),
            ("modes-a", "search", Some("spaces"), "GET /service/search?size=100&q=lead++and+++trail"),
            ("modes-a", "search", Some("q-cjk-three"), "GET /service/search?size=100&q=%E6%97%A5%E6%9C%AC%E8%AA%9E"),
            ("modes-tv", "search", Some("tv-season-ep"), "GET /service/search?size=100&q=Some+Show+S02E05"),
            ("modes-tv", "search", Some("tv-short-q"), "GET /service/search?size=100&q=Ab+S01"),
            ("rows", "test", None, "GET /service/search?size=100&q=test"),
        ] {
            assert_eq!(uris(step(&doc, g, kind, case)), [uri], "{g} {case:?}");
        }
        for (g, case) in [
            ("modes-a", "rss"),
            ("modes-a", "q-two"),
            ("modes-a", "q-two-padded"),
            ("modes-a", "q-cjk-two"),
            ("modes-a", "q-emoji"),
            ("modes-a", "q-accent"),
            ("modes-tv", "tv-ep-no-q"),
            ("modes-c", "movie-year"),
            ("modes-c", "music"),
            ("cats", "movies"),
            ("paging", "offset"),
        ] {
            assert!(uris(step(&doc, g, "search", Some(case))).is_empty(), "{g} {case}: not asked");
        }
        assert_eq!(
            uris(step(&doc, "redirect-away", "search", Some("keyword"))),
            ["GET /service/search?size=100&q=Frieren", "GET /moved"]
        );
    }

    /// Answers: read whatever the content type, 5xx asked three times; no torrents list (`{}`,
    /// null) fails; a null torrent skipped, one Prowlarr cannot read fails the search; nameless
    /// torrents and a GUID twice dropped; newest first; no link Prowlarr's server serves.
    #[test]
    fn torrentscsv_answers_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, status, asked) in [
            ("e500", 429, 3),
            ("e204", 429, 1),
            ("text-plain", 200, 1),
            ("no-type", 200, 1),
            ("empty-object", 429, 1),
            ("torrents-null", 429, 1),
            ("torrent-null", 200, 1),
            ("torrent-number", 429, 1),
            ("trailing-comma", 200, 1),
            ("comment", 429, 1),
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), uris(s).len()), (Some(status), asked), "{g}");
        }
        for g in ["size-null", "created-null", "created-far", "created-before-one", "name-number"] {
            assert_eq!(step(&doc, g, "search", Some(g))["status"], 429, "{g}");
        }
        let items =
            |g: &str, c: &str| step(&doc, g, "search", Some(c))["items"].as_array().cloned().unwrap_or_default();
        assert_eq!((items("created-last", "created-last").len(), items("name-missing", "name-missing").len()), (3, 2));
        assert_eq!(items("shapes", "shapes").len(), 22, "27 torrents: no name thrice, a GUID twice twice");
        let rows = items("rows", "keyword");
        let dates: Vec<&str> = rows.iter().map(|i| i["pubDate"].as_str().unwrap_or("")).collect();
        assert_eq!(dates[0], "Sun, 17 Mar 2030 17:46:40 +0000", "newest first");
        assert!(
            rows[0]["comments"].as_str().is_some_and(|c| c.ends_with(":18100/search?q=Future Dated Thing")),
            "the name as written"
        );
        assert!(rows.iter().all(|i| i.get("attr:magneturl").is_none()), "no magnet");
        assert_eq!(step(&doc, "rows", "grab", None)["link"], "", "an empty link");
        let clock = golden(Phase::Clocked);
        assert_eq!(step(&clock, "c-503", "search", Some("limited"))["upstream"].as_array().map(Vec::len), Some(3));
    }
}
