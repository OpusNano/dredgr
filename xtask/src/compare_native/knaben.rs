//! Knaben: the model of its API and the case table. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/Knaben.cs` speaks it: a public meta-search engine, no login. Every search
//! is `POST https://api.knaben.org/v1` whatever address the indexer is added at (the harness's
//! [`super::FIXED_API`]: the groups run one after another at that name), a JSON body
//! (`order_by`, `order_direction`, `from`, `size`, `hide_unsafe`, then `search_type`,
//! `search_field`, `query` for a term and `categories`), answered with `{"hits": [..]}`. The site
//! was not visited: the answer's fields beyond what Prowlarr's reader takes (`id`, `tracker`,
//! `category`, `total`) and the dates' form are assumed.

use serde_json::{Value, json};

use super::avistaz::{TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "knaben",
    implementation: "Knaben",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: true,
};

const JSON: &str = "application/json";
const HTML: &str = "text/html; charset=utf-8";

#[allow(clippy::too_many_arguments)]
fn hit(
    id: u32,
    title: &str,
    cats: &[u64],
    bytes: u64,
    seeders: u32,
    peers: u32,
    date: &str,
    link: bool,
    magnet: bool,
) -> Value {
    let hash = format!("{:040X}", u64::from(id) * 0x9E37_79B9);
    let dn = title.replace(' ', "+");
    json!({
        "id": format!("{hash}-{id}"),
        "bytes": bytes,
        "cachedOrigin": "1337x",
        "category": cats.iter().map(|c| format!("cat-{c}")).collect::<Vec<_>>(),
        "categoryId": cats,
        "date": date,
        "details": format!("https://1337x.example/torrent/{id}/{}/", title.to_lowercase().replace(' ', "-")),
        "hash": hash,
        "lastSeen": "2024-05-20T08:00:00+00:00",
        "link": if link { json!(format!("{{API}}dl/{id}.torrent")) } else { Value::Null },
        "magnetUrl": if magnet { json!(format!("magnet:?xt=urn:btih:{hash}&dn={dn}&tr=udp%3A%2F%2Ftracker.test%3A1337%2Fannounce")) } else { Value::Null },
        "peers": peers,
        "seeders": seeders,
        "title": title,
        "tracker": "1337x",
        "trackerId": "x1337",
        "virusDetection": 0,
    })
}

/// The hits most groups are served: a TV episode (file and magnet), a film (magnet only, a
/// date without its offset), an album (file only, a fraction and another offset).
pub(super) fn hits() -> Vec<Value> {
    vec![
        hit(
            1,
            "Sousou no Frieren S01E28 1080p WEB H264-GRP",
            &[2_001_000],
            1_446_036_224,
            50,
            7,
            "2024-03-22T17:01:23+00:00",
            true,
            true,
        ),
        hit(
            2,
            "Dune Part Two 2024 2160p UHD BluRay x265-GRP",
            &[3_003_000],
            21_474_836_480,
            120,
            30,
            "2024-05-12T10:00:00",
            false,
            true,
        ),
        hit(
            3,
            "Some Artist - Some Album (2023) [FLAC]",
            &[1_002_000],
            412_000_000,
            3,
            0,
            "2024-01-02T03:04:05.123+02:00",
            true,
            false,
        ),
    ]
}

/// The hits of every category shape a whole search answers.
fn all() -> Vec<Value> {
    let mut v = hits();
    v.push(hit(4, "Dead Torrent 2020 720p", &[3_001_000], 700_000_000, 0, 4, "2024-02-02T02:02:02+00:00", true, true));
    v.push(hit(
        5,
        "[Group] Some Anime - 05 (1080p)",
        &[6_001_000],
        1_400_000_000,
        9,
        1,
        "2024-03-01T00:00:00+00:00",
        false,
        true,
    ));
    v.push(hit(6, "Unknown Category Thing", &[99], 1_000, 2, 2, "2024-03-02T00:00:00+00:00", false, true));
    v.push(hit(
        7,
        "Two Categories Show S02 1080p",
        &[2_000_000, 6_000_000],
        9_000_000_000,
        11,
        3,
        "2024-03-03T00:00:00+00:00",
        true,
        true,
    ));
    v.push(hit(8, "Adult Video 2024", &[5_001_000], 2_000_000_000, 5, 5, "2024-03-04T00:00:00+00:00", false, true));
    v.push(hit(
        9,
        "Some Ebook Collection EPUB",
        &[9_001_000],
        50_000_000,
        4,
        0,
        "2024-03-05T00:00:00+00:00",
        true,
        true,
    ));
    v.push(hit(10, "Some Game PS2 PAL", &[7_003_000], 4_000_000_000, 1, 0, "2024-03-06T00:00:00+00:00", true, true));
    v.push(hit(11, "No Categories Hit", &[], 1_000, 1, 0, "2024-03-07T00:00:00+00:00", false, true));
    v
}

pub(super) fn body(hits: &[Value]) -> String {
    json!({"total": {"value": hits.len(), "relation": "eq"}, "max_score": 1.0, "hits": hits}).to_string()
}

fn api_route(status: u16, content_type: &str, body: &str) -> Vec<Value> {
    vec![json!({"method": "POST", "path": "v1", "status": status, "content_type": content_type, "body": body})]
}

fn site_with(api: Vec<Value>) -> Value {
    let mut routes = api;
    routes
        .push(json!({"method": "GET", "path": "", "status": 200, "content_type": JSON, "body": "{\"status\":\"ok\"}"}));
    for id in 1..=12 {
        routes.push(json!({"method": "GET", "path": format!("dl/{id}.torrent"), "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
    }
    json!({"kind": "json", "total": 0, "routes": routes})
}

fn site(hits: &[Value]) -> Value {
    site_with(api_route(200, JSON, &body(hits)))
}

/// Hits of the shapes Prowlarr is expected to read without failing, one answer: titles,
/// links, magnets, hashes, counts that are kept or dropped.
fn shapes() -> Vec<Value> {
    let base =
        |id: u32, title: &str| hit(id, title, &[2_001_000], 1_000_000, 5, 2, "2024-04-01T12:00:00+00:00", true, true);
    let mut v = Vec::new();
    let mut h = base(1, "Link Null Magnet Set");
    h["link"] = Value::Null;
    v.push(h);
    let mut h = base(2, "Link Empty");
    h["link"] = json!("");
    v.push(h);
    let mut h = base(3, "Link Spaces");
    h["link"] = json!("   ");
    v.push(h);
    let mut h = base(4, "Magnet Empty");
    h["magnetUrl"] = json!("");
    v.push(h);
    let mut h = base(5, "Neither Link Nor Magnet");
    h["link"] = Value::Null;
    h["magnetUrl"] = Value::Null;
    v.push(h);
    let mut h = base(7, "Magnet Is Http");
    h["link"] = Value::Null;
    h["magnetUrl"] = json!("https://itorrents.example/torrent/7.torrent");
    v.push(h);
    let mut h = base(8, "Hash Empty");
    h["hash"] = json!("");
    v.push(h);
    let mut h = base(9, "Hash Lower");
    h["hash"] = json!("abcdef0123456789abcdef0123456789abcdef01");
    v.push(h);
    v.push(base(10, "  Padded   Title  "));
    v.push(base(11, "Tom &amp; Jerry <3> \"q\" \u{e9}\u{9032}\u{6483} \\ /"));
    let mut h = base(12, "Seeders Zero Dropped");
    h["seeders"] = json!(0);
    v.push(h);
    let mut h = base(13, "Peers Zero");
    h["peers"] = json!(0);
    v.push(h);
    let mut h = base(14, "Bytes Zero");
    h["bytes"] = json!(0);
    v.push(h);
    let mut h = base(15, "Details Elsewhere");
    h["details"] = json!("https://thepiratebay.example/description.php?id=15");
    v.push(h);
    let mut h = base(16, "Details Same As Link Null");
    h["details"] = v[0]["details"].clone();
    v.push(h);
    let mut h = base(17, "Extra Fields");
    h["extra"] = json!({"a": [1, 2], "b": null});
    h["tracker"] = json!(null);
    v.push(h);
    let mut h = base(18, "Category Missing");
    h.as_object_mut().expect("object").remove("categoryId");
    v.push(h);
    let mut h = base(19, "Category Empty");
    h["categoryId"] = json!([]);
    v.push(h);
    let mut h = base(20, "Category Twice");
    h["categoryId"] = json!([2_001_000, 2_001_000, 2_000_000]);
    v.push(h);
    let mut h = base(21, "Date Minus Five");
    h["date"] = json!("2024-04-01T12:00:00-05:00");
    v.push(h);
    let mut h = base(22, "Peers Big");
    h["peers"] = json!(2_000_000_000u64);
    h["seeders"] = json!(2_000_000_000u64);
    v.push(h);
    let mut h = base(23, "Bytes Big");
    h["bytes"] = json!(9_000_000_000_000_000_000u64 / 2);
    v.push(h);
    let mut h = base(24, "");
    h["hash"] = json!("00000000000000000000000000000000000000E4");
    v.push(h);
    v
}

fn groups() -> Vec<Group> {
    let plain = Vec::new;
    let few = hits;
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
                search("q-special", &[("t", "search"), ("q", "Café & co +1 \"quoted\" a’b–c 100% (x) [y] <z> \\ /")]),
                search("spaces", &[("t", "search"), ("q", "  lead  and   trail  ")]),
                search("q-tab", &[("t", "search"), ("q", "Some\tShow-Name: S.H.I.E.L.D's")]),
                search("q-blank", &[("t", "search"), ("q", "   ")]),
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
                search("music-artist", &[("t", "music"), ("artist", "Some Artist")]),
                search("book", &[("t", "book"), ("q", "Some Ebook")]),
                search("book-author", &[("t", "book"), ("author", "Someone")]),
            ],
        },
        Group {
            name: "cats",
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&all()) },
                Step::Add { force: false },
                search("all", &[("t", "search")]),
                search("movies", &[("t", "search"), ("cat", "2000")]),
                search("movies-hd", &[("t", "search"), ("cat", "2040")]),
                search("tv-anime", &[("t", "search"), ("cat", "5070")]),
                search("console-ps3", &[("t", "search"), ("cat", "1080")]),
                search("custom", &[("t", "search"), ("cat", "2102000")]),
                search("custom-and-std", &[("t", "search"), ("cat", "2102000,3000")]),
                search("unknown", &[("t", "search"), ("cat", "9999")]),
                search("two", &[("t", "search"), ("q", "x"), ("cat", "5000,1000")]),
                search("other", &[("t", "search"), ("cat", "8000")]),
            ],
        },
        Group {
            name: "paging",
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&all()) },
                Step::Add { force: false },
                search("limit", &[("t", "search"), ("limit", "2")]),
                search("offset", &[("t", "search"), ("offset", "3")]),
                search("offset-past", &[("t", "search"), ("offset", "100")]),
            ],
        },
        Group {
            name: "rows",
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&all()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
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
                search("shapes", &[("t", "search")]),
            ],
        },
        Group {
            name: "add-empty",
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&[]) },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "add-dead",
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&all()[3..4]) },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("rss", &[("t", "search")]),
            ],
        },
    ];
    let one = || body(&hits()[..1]);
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
                json!({"method": "POST", "path": "v1", "status": 302, "content_type": HTML, "headers": [["Location", "{API}moved"]], "body": ""}),
            ],
        ),
        (
            "redirect-307",
            vec![
                json!({"method": "POST", "path": "v1", "status": 307, "content_type": HTML, "headers": [["Location", "{API}moved"]], "body": ""}),
            ],
        ),
        ("json-as-html", api_route(200, HTML, &one())),
        ("json-charset", api_route(200, "application/json; charset=utf-8", &one())),
        ("text-plain", api_route(200, "text/plain", &one())),
        ("json-upper", api_route(200, "Application/JSON", &one())),
        ("empty-body", api_route(200, JSON, "")),
        ("null-body", api_route(200, JSON, "null")),
        ("empty-object", api_route(200, JSON, "{}")),
        ("hits-null", api_route(200, JSON, "{\"hits\":null}")),
        ("hits-empty", api_route(200, JSON, "{\"hits\":[]}")),
        ("hits-object", api_route(200, JSON, "{\"hits\":{}}")),
        ("hit-null", api_route(200, JSON, &format!("{{\"hits\":[null,{}]}}", hits()[0]))),
        ("array-body", api_route(200, JSON, &format!("[{}]", hits()[0]))),
        ("html", api_route(200, JSON, "<!DOCTYPE html><html><body>Just a moment...</body></html>")),
        ("truncated", api_route(200, JSON, &one()[..120])),
        (
            "trailing-comma",
            api_route(200, JSON, &{
                let b = one();
                format!("{},}}", &b[..b.len() - 1])
            }),
        ),
        ("comment", api_route(200, JSON, &format!("/* hits */{}", one()))),
        ("bom", api_route(200, JSON, &format!("\u{feff}{}", one()))),
    ];
    for (name, route) in failing {
        let mut s = site_with(route);
        if name.starts_with("redirect-") {
            // A GET answers one hit, a POST all three: which the redirect was followed with.
            for (m, n) in [("POST", 3), ("GET", 1)] {
                s["routes"].as_array_mut().expect("routes").insert(0, json!({"method": m, "path": "moved", "status": 200, "content_type": JSON, "body": body(&hits()[..n])}));
            }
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
    // Each in a group of its own: a failure backs the indexer off.
    type Change = fn(&mut Value);
    let variants: Vec<(&'static str, Change)> = vec![
        ("seeders-null", |v| v["seeders"] = Value::Null),
        ("seeders-missing", |v| drop(v.as_object_mut().expect("object").remove("seeders"))),
        ("seeders-text", |v| v["seeders"] = json!("50")),
        ("seeders-float", |v| v["seeders"] = json!(50.0)),
        ("seeders-big", |v| v["seeders"] = json!(3_000_000_000u64)),
        ("peers-null", |v| v["peers"] = Value::Null),
        ("peers-missing", |v| drop(v.as_object_mut().expect("object").remove("peers"))),
        ("peers-neg", |v| v["peers"] = json!(-3)),
        ("bytes-null", |v| v["bytes"] = Value::Null),
        ("bytes-missing", |v| drop(v.as_object_mut().expect("object").remove("bytes"))),
        ("bytes-text", |v| v["bytes"] = json!("1446036224")),
        ("bytes-float", |v| v["bytes"] = json!(1.5e9)),
        ("bytes-neg", |v| v["bytes"] = json!(-1)),
        ("title-null", |v| v["title"] = Value::Null),
        ("title-missing", |v| drop(v.as_object_mut().expect("object").remove("title"))),
        ("title-number", |v| v["title"] = json!(1984)),
        ("details-null", |v| v["details"] = Value::Null),
        ("details-empty", |v| v["details"] = json!("")),
        ("hash-null", |v| v["hash"] = Value::Null),
        ("hash-number", |v| v["hash"] = json!(1234)),
        ("link-number", |v| v["link"] = json!(5)),
        // Prowlarr's API fails the whole search on it (500, `UriFormatException`): alone.
        ("link-relative", |v| v["link"] = json!("dl/1.torrent")),
        ("magnet-relative", |v| {
            v["link"] = Value::Null;
            v["magnetUrl"] = json!("dl/1.torrent");
        }),
        ("cats-null", |v| v["categoryId"] = Value::Null),
        ("cats-number", |v| v["categoryId"] = json!(2_001_000)),
        ("cats-text", |v| v["categoryId"] = json!(["2001000"])),
        ("cats-null-item", |v| v["categoryId"] = json!([null, 2_001_000])),
        ("date-null", |v| v["date"] = Value::Null),
        ("date-missing", |v| drop(v.as_object_mut().expect("object").remove("date"))),
        ("date-empty", |v| v["date"] = json!("")),
        ("date-z", |v| v["date"] = json!("2024-03-22T17:01:23Z")),
        ("date-text", |v| v["date"] = json!("soon")),
        ("date-number", |v| v["date"] = json!(1_711_126_883)),
        ("date-space", |v| v["date"] = json!("2024-03-22 17:01:23")),
        ("date-day", |v| v["date"] = json!("2024-03-22")),
        ("date-short-offset", |v| v["date"] = json!("2024-03-22T17:01:23+0200")),
        ("date-rfc", |v| v["date"] = json!("Fri, 22 Mar 2024 17:01:23")),
        ("date-us", |v| v["date"] = json!("03/22/2024 17:01")),
        ("date-bad-day", |v| v["date"] = json!("2024-02-30T10:00:00+00:00")),
        ("key-case", |v| {
            let t = v["title"].take();
            v.as_object_mut().expect("object").remove("title");
            v["Title"] = t;
            let s = v["seeders"].take();
            v.as_object_mut().expect("object").remove("seeders");
            v["SEEDERS"] = s;
        }),
        ("key-twice", |v| {
            let text = v.to_string();
            *v = serde_json::from_str(&text).expect("JSON");
            v["title"] = json!("Twice First");
        }),
    ];
    for (case, change) in variants {
        let mut e = few();
        change(&mut e[0]);
        let mut answer = body(&e);
        if case == "key-twice" {
            // A key written twice (System.Text.Json keeps the last).
            answer =
                answer.replacen("\"title\":\"Twice First\"", "\"title\":\"Twice First\",\"title\":\"Twice Last\"", 1);
        }
        g.push(Group {
            name: case,
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site_with(api_route(200, JSON, &answer)) },
                search(case, &[("t", "search")]),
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
            Step::Site { site: site(&hits()) },
            Step::Add { force: false },
            q("first"),
            Step::Site { site: failing },
            q("limited"),
            q("held"),
            Step::Caps,
            Step::Grab { item: 0 },
            Step::Site { site: site(&hits()) },
            Step::Past,
            q("after"),
        ],
    };
    let mut bad = hits();
    bad[0]["seeders"] = Value::Null;
    vec![
        group("c-403", failing(403, "<html>Forbidden</html>", None)),
        group("c-429", failing(429, "<html>Too many requests</html>", None)),
        group("c-429-after", failing(429, "<html>Too many requests</html>", Some("120"))),
        group("c-503", failing(503, "<html>Service unavailable</html>", None)),
        group("c-bad-row", site(&bad)),
    ]
}

/// What the recording shows of Prowlarr's Knaben (goldens `native/knaben.json` and
/// `native/knaben-clock.json`): the rules dredgr's follows unless a difference is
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
            "the model changed: `cargo xt compare native knaben`"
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

    fn requests(s: &Value) -> Vec<(String, String, Value)> {
        s["upstream"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|u| {
                (
                    u["method"].as_str().unwrap_or("").to_string(),
                    u["uri"].as_str().unwrap_or("").to_string(),
                    u["body"].as_str().and_then(|b| serde_json::from_str(b).ok()).unwrap_or(Value::Null),
                )
            })
            .collect()
    }

    /// Every search a POST to the fixed API: the term cleaned and trimmed with TV's episode,
    /// the site's categories for a parent's children and custom ones; a 302 followed with a
    /// GET, a 307 with the POST; no music, books, years, ids or pages past the first.
    #[test]
    fn knaben_asks_as_prowlarr() {
        let doc = golden(Phase::Cases);
        for (g, case, query) in [
            ("modes-a", "spaces", "lead  and   trail"),
            ("modes-tv", "tv-season-ep", "Some Show S02E05"),
            ("modes-tv", "tv-daily", "Some Show 2024.11.05"),
            ("modes-tv", "tv-season-only", "S03"),
        ] {
            let r = requests(step(&doc, g, "search", Some(case)));
            assert_eq!(
                (r.len(), r[0].0.as_str(), r[0].1.as_str(), r[0].2["query"].as_str()),
                (1, "POST", "/v1", Some(query)),
                "{g} {case}"
            );
        }
        let cats = |case: &str| requests(step(&doc, "cats", "search", Some(case)))[0].2["categories"].clone();
        assert_eq!(cats("console-ps3"), serde_json::json!([7_002_000, 7_003_000, 7_004_000]));
        assert_eq!(cats("custom"), serde_json::json!([2_002_000]));
        for (g, case) in [
            ("cats", "unknown"),
            ("modes-c", "movie-year"),
            ("modes-c", "music-artist"),
            ("modes-tv", "tv-imdb"),
            ("paging", "offset"),
        ] {
            assert!(requests(step(&doc, g, "search", Some(case))).is_empty(), "{g} {case}: not asked");
        }
        let follow = |g: &str| {
            requests(step(&doc, g, "search", Some("keyword")))
                .into_iter()
                .map(|(m, u, _)| format!("{m} {u}"))
                .collect::<Vec<_>>()
        };
        assert_eq!(follow("redirect-away"), ["POST /v1", "GET /moved"]);
        assert_eq!(follow("redirect-307"), ["POST /v1", "POST /moved"]);
    }

    /// Answers: anything but 200 with `application/json` (case kept) fails, 5xx asked three
    /// times; null, `{}` and null hits are none; trailing commas read, comments not; a hit
    /// Prowlarr cannot read fails the search; hits without seeders, title or a known category,
    /// and a GUID twice, dropped.
    #[test]
    fn knaben_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, status, asked) in [
            ("e500", 429, 3),
            ("e204", 429, 1),
            ("json-upper", 429, 1),
            ("json-charset", 200, 1),
            ("null-body", 200, 1),
            ("hits-null", 200, 1),
            ("trailing-comma", 200, 1),
            ("comment", 429, 1),
            ("hit-null", 429, 1),
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), requests(s).len()), (Some(status), asked), "{g}");
        }
        for g in ["seeders-null", "cats-null", "date-null", "date-z", "date-short-offset"] {
            assert_eq!(step(&doc, g, "search", Some(g))["status"], 429, "{g}");
        }
        for g in ["link-relative", "magnet-relative"] {
            assert_eq!(step(&doc, g, "search", Some(g))["status"], 500, "{g}: Prowlarr's API fails");
        }
        let n = |g: &str| step(&doc, g, "search", Some(g))["items"].as_array().map_or(0, Vec::len);
        assert_eq!((n("seeders-missing"), n("title-null"), n("date-day"), n("key-twice")), (2, 2, 3, 3));
        assert_eq!(
            step(&doc, "shapes", "search", None)["items"].as_array().map(Vec::len),
            Some(18),
            "23 hits: no seeders, no title, no category (twice), a GUID twice dropped"
        );
        let clock = golden(Phase::Clocked);
        assert_eq!(step(&clock, "c-503", "search", Some("limited"))["upstream"].as_array().map(Vec::len), Some(3));
    }
}
