//! SubsPlease: the model of its API and the case table. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/SubsPlease.cs` speaks it (read as data, custom-code rule):
//! a public site, no login. A search is `GET <base>api/?tz=UTC&f=search&s=<term>` (the latest
//! releases: `f=latest`), answered with a JSON object keyed by release (`[]` or nothing when
//! there are none) whose values hold `show`, `episode`, `release_date`, `image_url`, `page` and
//! `downloads`, one `{res, magnet}` per resolution; each download is a release, its magnet the
//! only link. The site was not visited (no traffic to a live tracker): the values beyond what
//! Prowlarr's reader takes (`time`, `xdcc`) and the date's form are assumed.

use serde_json::{Value, json};

use super::avistaz::search;
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "subsplease",
    implementation: "SubsPlease",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

const JSON: &str = "application/json; charset=UTF-8";
const HTML: &str = "text/html; charset=utf-8";

/// A magnet for `hash` (40 hex digits made from it), `name`, with `&xl=<size>` when given.
fn magnet(hash: u32, name: &str, xl: Option<u64>) -> String {
    let dn = name.replace(' ', "+").replace('[', "%5B").replace(']', "%5D").replace('(', "%28").replace(')', "%29");
    let xl = xl.map(|n| format!("&xl={n}")).unwrap_or_default();
    format!(
        "magnet:?xt=urn:btih:{hash:040X}&dn={dn}{xl}&tr=http%3A%2F%2Fnyaa.tracker.test%3A7777%2Fannounce&tr=udp%3A%2F%2Ftracker.test%3A1337%2Fannounce"
    )
}

/// One release of the API's answer: its key and its value.
#[derive(Clone)]
pub(super) struct Entry {
    pub key: String,
    pub value: Value,
}

/// A release with its downloads (`(res, xl)`: the resolution and the size its magnet carries).
fn entry(id: u32, show: &str, episode: &str, date: &str, downloads: &[(&str, Option<u64>)]) -> Entry {
    let slug: String = show.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let downloads: Vec<Value> = downloads
        .iter()
        .enumerate()
        .map(|(i, (res, xl))| json!({"res": res, "magnet": magnet(id * 10 + i as u32, &format!("[SubsPlease] {show} - {episode} ({res}p) [{id:08X}].mkv"), *xl)}))
        .collect();
    Entry {
        key: format!("{show} - {episode}"),
        value: json!({
            "time": "New",
            "release_date": date,
            "show": show,
            "episode": episode,
            "downloads": downloads,
            "xdcc": format!("{show} - {episode}"),
            "image_url": format!("/wp-content/uploads/2024/01/{slug}.jpg"),
            "page": slug,
        }),
    }
}

/// The releases most groups are served: an episode with three resolutions (sizes in the
/// magnets), a film (no sizes), a version-two episode with an odd resolution.
pub(super) fn entries() -> Vec<Entry> {
    vec![
        entry(
            1,
            "Sousou no Frieren",
            "28",
            "Fri, 22 Mar 2024 17:01:23 +0000",
            &[("480", Some(367_001_600)), ("720", Some(734_003_201)), ("1080", Some(1_446_036_224))],
        ),
        entry(
            2,
            "Kimi no Na wa",
            "Movie",
            "Sat, 02 Mar 2024 09:30:00 +0000",
            &[("1080", None), ("720", None), ("480", None)],
        ),
        entry(
            3,
            "Dungeon Meshi",
            "12v2",
            "Thu, 21 Mar 2024 15:30:00 +0000",
            &[("1080", Some(1_400_000_000)), ("2160", None)],
        ),
    ]
}

/// The releases of every shape a whole search answers.
fn all() -> Vec<Entry> {
    let mut v = entries();
    v.push(entry(
        4,
        "Kusuriya no Hitorigoto",
        "S2 - 05",
        "Sat, 16 Nov 2024 16:31:00 +0000",
        &[("1080", Some(1_500_000_000))],
    ));
    v.push(entry(5, "Attack on Titan (The Final Season)", "64", "Sun, 05 Nov 2023 04:00:00 +0000", &[("720", None)]));
    v.push(entry(6, "Shingeki no Kyojin Movie", "movie", "Mon, 06 Nov 2023 04:00:00 +0000", &[("1080", None)]));
    v
}

fn one() -> Vec<Entry> {
    entries()[..1].to_vec()
}

pub(super) fn body(entries: &[Entry]) -> String {
    let parts: Vec<String> = entries.iter().map(|e| format!("{}:{}", Value::String(e.key.clone()), e.value)).collect();
    format!("{{{}}}", parts.join(","))
}

pub(super) fn api_route(status: u16, content_type: &str, body: &str) -> Vec<Value> {
    ["api/", "api"]
        .iter()
        .map(|p| json!({"method": "GET", "path": p, "status": status, "content_type": content_type, "body": body}))
        .collect()
}

/// The site with `api` the answer to every search (routes in `first` before the site's own):
/// the home page, a show's page, a poster.
pub(super) fn site_full(api: Vec<Value>, first: Vec<Value>) -> Value {
    let mut routes = first;
    routes.push(json!({"method": "GET", "path": "", "status": 200, "content_type": HTML, "body": "<!DOCTYPE html><html><body><p>SubsPlease</p></body></html>"}));
    routes.extend(api);
    json!({"kind": "json", "total": 0, "routes": routes})
}

pub(super) fn site_with(api: Vec<Value>) -> Value {
    site_full(api, Vec::new())
}

pub(super) fn site(entries: &[Entry]) -> Value {
    site_with(api_route(200, JSON, &body(entries)))
}

fn groups() -> Vec<Group> {
    let plain = || Vec::new();
    let few = entries;
    let mut g = vec![
        // Split so they run at once: Prowlarr waits 2 s between an indexer's requests.
        Group {
            name: "modes-a",
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Caps,
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "Frieren")]),
                search("q-special", &[("t", "search"), ("q", "Café & co +1 \"quoted\" a’b–c 100% (x) [y]")]),
                search("spaces", &[("t", "search"), ("q", "  lead  and   trail  ")]),
                search("q-group", &[("t", "search"), ("q", "[SubsPlease] Frieren")]),
                search("q-group-plain", &[("t", "search"), ("q", "subsplease  Frieren SUBSPLEASE] x")]),
                search("q-res", &[("t", "search"), ("q", "Frieren 1080p")]),
            ],
        },
        Group {
            name: "modes-b",
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("q-res-twice", &[("t", "search"), ("q", "Show 720p x 720p 1080p")]),
                search("q-res-upper", &[("t", "search"), ("q", "Show 1080P")]),
                search("q-res-wide", &[("t", "search"), ("q", "Show 10800p")]),
                search("q-res-only", &[("t", "search"), ("q", "1080p")]),
                search("q-group-only", &[("t", "search"), ("q", "[SubsPlease]")]),
                search("q-episode", &[("t", "search"), ("q", "Some Show 12")]),
                search("q-tab", &[("t", "search"), ("q", "Some\tShow")]),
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
                search("tv-season-2", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "2")]),
                search("tv-season-ep", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "2"), ("ep", "5")]),
                search("tv-ep-only", &[("t", "tvsearch"), ("q", "Some Show"), ("ep", "7")]),
                search("tv-ep-big", &[("t", "tvsearch"), ("q", "One Piece"), ("ep", "1123")]),
            ],
        },
        Group {
            name: "modes-tv2",
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("tv-ep-zero", &[("t", "tvsearch"), ("q", "Some Show"), ("ep", "0")]),
                search("tv-ep-text", &[("t", "tvsearch"), ("q", "Some Show"), ("ep", "7a")]),
                search("tv-daily", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "2024"), ("ep", "11/05")]),
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt0320037"), ("q", "Some Show")]),
                search("tv-season-only", &[("t", "tvsearch"), ("season", "3")]),
                search("tv-ep-no-q", &[("t", "tvsearch"), ("ep", "3")]),
                search("tv-res", &[("t", "tvsearch"), ("q", "Some Show 720p"), ("season", "2"), ("ep", "1")]),
            ],
        },
        Group {
            name: "modes-c",
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("movie-rss", &[("t", "movie")]),
                search("movie-q", &[("t", "movie"), ("q", "Your Name (2016)")]),
                search("movie-year", &[("t", "movie"), ("q", "Your Name"), ("year", "2016")]),
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt5311514")]),
                search("music", &[("t", "music"), ("q", "Some Soundtrack")]),
                search("music-rss", &[("t", "music")]),
                search("book", &[("t", "book"), ("q", "Some Manga")]),
                search("book-rss", &[("t", "book")]),
            ],
        },
        Group {
            name: "cats",
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&all()) },
                Step::Add { force: false },
                search("anime", &[("t", "search"), ("cat", "5070")]),
                search("tv", &[("t", "search"), ("cat", "5000")]),
                search("movies", &[("t", "search"), ("cat", "2000")]),
                search("movies-other", &[("t", "search"), ("cat", "2030")]),
                search("custom-1", &[("t", "search"), ("cat", "100001")]),
                search("custom-2", &[("t", "search"), ("cat", "100002")]),
                search("audio", &[("t", "search"), ("cat", "3000")]),
                search("tv-movies", &[("t", "tvsearch"), ("q", "Some Show"), ("cat", "2000")]),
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
                search("filter-none", &[("t", "search"), ("q", "zzz")]),
                search("filter-one", &[("t", "search"), ("q", "frieren")]),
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
                Step::Grab { item: 3 },
                Step::Test,
            ],
        },
        Group {
            name: "add-empty",
            settings: plain(),
            steps: vec![
                Step::Site { site: site_with(api_route(200, JSON, "[]")) },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("rss", &[("t", "search")]),
            ],
        },
    ];
    let failing: Vec<(&'static str, Vec<Value>)> = vec![
        ("e400", api_route(400, JSON, "{\"error\":\"bad request\"}")),
        ("e403", api_route(403, HTML, "<html>Forbidden</html>")),
        ("e403-json", api_route(403, JSON, &body(&few()))),
        ("e404", api_route(404, HTML, "<html>Not found</html>")),
        ("e429", api_route(429, HTML, "<html>Too many requests</html>")),
        ("e500", api_route(500, HTML, "<html>Server Error</html>")),
        ("e503", api_route(503, HTML, "<html>Service unavailable</html>")),
        ("e204", api_route(204, JSON, "")),
        (
            "redirect-away",
            vec![
                json!({"method": "GET", "path": "api/", "status": 302, "content_type": HTML, "headers": [["Location", "{BASE}moved/"]], "body": ""}),
            ],
        ),
        ("empty-body", api_route(200, JSON, "")),
        ("spaces-body", api_route(200, JSON, " \r\n\t ")),
        ("empty-array", api_route(200, JSON, "[]")),
        ("array-spaced", api_route(200, JSON, "[ ]")),
        ("array-newline", api_route(200, JSON, "[]\n")),
        ("array-items", api_route(200, JSON, &format!("[{}]", entries()[0].value))),
        ("null-body", api_route(200, JSON, "null")),
        ("empty-object", api_route(200, JSON, "{}")),
        ("html", api_route(200, HTML, "<!DOCTYPE html><html><body>Just a moment...</body></html>")),
        ("truncated", api_route(200, JSON, &body(&few())[..120])),
        (
            "trailing-comma",
            api_route(200, JSON, &{
                let b = body(&one());
                format!("{},}}", &b[..b.len() - 1])
            }),
        ),
        ("trailing-text", api_route(200, JSON, &format!("{} x", body(&one())))),
        ("comment", api_route(200, JSON, &format!("/* latest */{}", body(&one())))),
        ("bom", api_route(200, JSON, &format!("\u{feff}{}", body(&one())))),
        ("trailing-space", api_route(200, JSON, &format!("{} \r\n", body(&one())))),
        ("latin1", {
            let mut r = api_route(
                200,
                "application/json; charset=iso-8859-1",
                &body(&one()).replacen("\"show\":\"", "\"show\":\"Caf\u{e9} ", 1),
            );
            r[0]["body_latin1"] = json!(true);
            r
        }),
        ("text-plain", api_route(200, "text/plain", &body(&one()))),
        ("number-body", api_route(200, JSON, "42")),
        (
            "dup-key",
            api_route(200, JSON, &{
                let mut e = entries();
                e[2].key = e[0].key.clone();
                body(&e)
            }),
        ),
        (
            "same-magnet",
            api_route(200, JSON, &{
                let mut e = entries();
                e[1].value["downloads"][0]["magnet"] = e[0].value["downloads"][2]["magnet"].clone();
                body(&e)
            }),
        ),
        ("value-null", api_route(200, JSON, &body(&one()).replacen("{\"downloads\"", "null,\"x\":{\"downloads\"", 1))),
        ("value-array", api_route(200, JSON, &format!("{{\"A - 01\":[],{}", &body(&one())[1..]))),
        ("value-text", api_route(200, JSON, &format!("{{\"A - 01\":\"x\",{}", &body(&one())[1..]))),
    ];
    for (name, route) in failing {
        let mut s = site_with(route);
        if name == "redirect-away" {
            for p in ["moved/", "moved"] {
                s["routes"].as_array_mut().expect("routes").insert(
                    0,
                    json!({"method": "GET", "path": p, "status": 200, "content_type": JSON, "body": body(&few())}),
                );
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
    // A group each: Prowlarr backs an indexer off after a failure.
    type Change = fn(&mut Value);
    let variants: Vec<(&'static str, Change)> = vec![
        ("show-null", |v| v["show"] = Value::Null),
        ("show-missing", |v| drop(v.as_object_mut().expect("object").remove("show"))),
        ("show-empty", |v| v["show"] = json!("")),
        ("show-spaces", |v| v["show"] = json!("  Padded  Show ")),
        ("show-escapes", |v| v["show"] = json!("Tom & Jerry <3> \"q\" \u{e9}\u{9032}\u{6483} \\ /")),
        ("show-newline", |v| v["show"] = json!("Some\nShow\tName")),
        ("show-number", |v| v["show"] = json!(86)),
        ("show-float", |v| v["show"] = json!(1.50)),
        ("show-bool", |v| v["show"] = json!(true)),
        ("show-object", |v| v["show"] = json!({"name": "x"})),
        ("episode-null", |v| v["episode"] = Value::Null),
        ("episode-missing", |v| drop(v.as_object_mut().expect("object").remove("episode"))),
        ("episode-empty", |v| v["episode"] = json!("")),
        ("episode-number", |v| v["episode"] = json!(28)),
        ("episode-movie-upper", |v| v["episode"] = json!("MOVIE")),
        ("episode-movie-spaced", |v| v["episode"] = json!(" Movie ")),
        ("episode-movie-part", |v| v["episode"] = json!("Movie 2")),
        ("episode-range", |v| v["episode"] = json!("01-12 (Batch)")),
        ("downloads-null", |v| v["downloads"] = Value::Null),
        ("downloads-missing", |v| drop(v.as_object_mut().expect("object").remove("downloads"))),
        ("downloads-empty", |v| v["downloads"] = json!([])),
        ("downloads-object", |v| v["downloads"] = json!({"res": "1080", "magnet": "magnet:?xt=urn:btih:AB"})),
        ("download-null", |v| v["downloads"][1] = Value::Null),
        ("res-null", |v| v["downloads"][2]["res"] = Value::Null),
        ("res-missing", |v| drop(v["downloads"][2].as_object_mut().expect("object").remove("res"))),
        ("res-number", |v| v["downloads"][2]["res"] = json!(1080)),
        ("res-p", |v| v["downloads"][2]["res"] = json!("1080p")),
        ("res-empty", |v| v["downloads"][2]["res"] = json!("")),
        ("res-sizes", |v| {
            for (i, r) in ["1080", "720", "480"].iter().enumerate() {
                v["downloads"][i]["res"] = json!(r);
                let m = v["downloads"][i]["magnet"].as_str().expect("magnet");
                let cut = m
                    .find("&xl=")
                    .map(|at| format!("{}{}", &m[..at], m[at..].find("&tr").map(|e| &m[at + e..]).unwrap_or("")))
                    .expect("xl");
                v["downloads"][i]["magnet"] = json!(cut);
            }
        }),
        ("magnet-null", |v| v["downloads"][2]["magnet"] = Value::Null),
        ("magnet-missing", |v| drop(v["downloads"][2].as_object_mut().expect("object").remove("magnet"))),
        ("magnet-empty", |v| v["downloads"][2]["magnet"] = json!("")),
        ("magnet-spaces", |v| v["downloads"][2]["magnet"] = json!("  ")),
        ("magnet-http", |v| v["downloads"][2]["magnet"] = json!("https://subsplease.example/torrent/1.torrent")),
        ("magnet-no-hash", |v| v["downloads"][2]["magnet"] = json!("magnet:?dn=Some+Name&xl=1000")),
        ("xl-zero", |v| {
            v["downloads"][2]["magnet"] =
                json!("magnet:?xt=urn:btih:00000000000000000000000000000000000000AA&xl=0&dn=x")
        }),
        ("xl-neg", |v| {
            v["downloads"][2]["magnet"] =
                json!("magnet:?xt=urn:btih:00000000000000000000000000000000000000AA&xl=-5&dn=x")
        }),
        ("xl-upper", |v| {
            v["downloads"][2]["magnet"] =
                json!("magnet:?xt=urn:btih:00000000000000000000000000000000000000AA&XL=2000000000&dn=x")
        }),
        ("xl-first", |v| {
            v["downloads"][2]["magnet"] =
                json!("magnet:?xl=2000000000&xt=urn:btih:00000000000000000000000000000000000000AA")
        }),
        ("xl-twice", |v| {
            v["downloads"][2]["magnet"] =
                json!("magnet:?xt=urn:btih:00000000000000000000000000000000000000AA&xl=111&xl=222")
        }),
        ("xl-big", |v| {
            v["downloads"][2]["magnet"] =
                json!("magnet:?xt=urn:btih:00000000000000000000000000000000000000AA&xl=99999999999999999999")
        }),
        ("xl-max", |v| {
            v["downloads"][2]["magnet"] =
                json!("magnet:?xt=urn:btih:00000000000000000000000000000000000000AA&xl=9223372036854775807")
        }),
        ("xl-escaped", |v| {
            v["downloads"][2]["magnet"] =
                json!("magnet:?xt=urn:btih:00000000000000000000000000000000000000AA&amp;xl=3000")
        }),
        ("xl-wide-digits", |v| {
            v["downloads"][2]["magnet"] =
                json!("magnet:?xt=urn:btih:00000000000000000000000000000000000000AA&xl=\u{661}\u{662}\u{663}")
        }),
        ("image-null", |v| v["image_url"] = Value::Null),
        ("image-missing", |v| drop(v.as_object_mut().expect("object").remove("image_url"))),
        ("image-empty", |v| v["image_url"] = json!("")),
        ("image-spaces", |v| v["image_url"] = json!("   ")),
        ("image-relative", |v| v["image_url"] = json!("wp-content/x.jpg")),
        ("image-slashes", |v| v["image_url"] = json!("///wp-content/x.jpg")),
        ("image-absolute", |v| v["image_url"] = json!("https://cdn.subsplease.example/x.jpg")),
        ("image-spaced", |v| v["image_url"] = json!(" /wp-content/x y.jpg ")),
        ("page-null", |v| v["page"] = Value::Null),
        ("page-missing", |v| drop(v.as_object_mut().expect("object").remove("page"))),
        ("page-special", |v| v["page"] = json!("tom & jerry/é?x=1")),
        ("page-number", |v| v["page"] = json!(42)),
        ("date-null", |v| v["release_date"] = Value::Null),
        ("date-missing", |v| drop(v.as_object_mut().expect("object").remove("release_date"))),
        ("date-empty", |v| v["release_date"] = json!("")),
        ("date-text", |v| v["release_date"] = json!("soon")),
        ("date-number", |v| v["release_date"] = json!(1_711_126_883)),
        ("date-iso-z", |v| v["release_date"] = json!("2024-03-22T17:01:23Z")),
        ("date-iso-offset", |v| v["release_date"] = json!("2024-03-22T17:01:23+09:00")),
        ("date-iso-plain", |v| v["release_date"] = json!("2024-03-22T17:01:23")),
        ("date-iso-fraction", |v| v["release_date"] = json!("2024-03-22T17:01:23.4567+00:00")),
        ("date-space", |v| v["release_date"] = json!("2024-03-22 17:01:23")),
        ("date-rfc-gmt", |v| v["release_date"] = json!("Fri, 22 Mar 2024 17:01:23 GMT")),
        ("date-rfc-offset", |v| v["release_date"] = json!("Fri, 22 Mar 2024 17:01:23 -0500")),
        ("date-rfc-wrong-day", |v| v["release_date"] = json!("Mon, 22 Mar 2024 17:01:23 +0000")),
        ("date-us", |v| v["release_date"] = json!("03/22/2024 17:01")),
        ("date-day-only", |v| v["release_date"] = json!("2024-03-22")),
        ("date-month-name", |v| v["release_date"] = json!("March 22, 2024")),
        ("date-time-only", |v| v["release_date"] = json!("17:01")),
        ("date-bad-day", |v| v["release_date"] = json!("2024-02-30T10:00:00+00:00")),
        ("date-year-one", |v| v["release_date"] = json!("0001-01-01T00:00:00+00:00")),
        ("date-future", |v| v["release_date"] = json!("2099-01-01T00:00:00+00:00")),
        ("time-number", |v| v["time"] = json!(5)),
        ("time-object", |v| v["time"] = json!({"a": 1})),
        ("xdcc-object", |v| v["xdcc"] = json!({"bot": "x"})),
        ("xdcc-array", |v| v["xdcc"] = json!(["x"])),
        ("extra-field", |v| v["batch"] = json!({"res": [1, 2], "ok": true})),
        ("key-case", |v| {
            let show = v["show"].take();
            v.as_object_mut().expect("object").remove("show");
            v["Show"] = show;
            let ep = v["episode"].take();
            v.as_object_mut().expect("object").remove("episode");
            v["EPISODE"] = ep;
        }),
        ("res-key-case", |v| {
            let res = v["downloads"][2]["res"].take();
            v["downloads"][2].as_object_mut().expect("object").remove("res");
            v["downloads"][2]["Res"] = res;
        }),
    ];
    for (case, change) in variants {
        let mut e = few();
        change(&mut e[0].value);
        g.push(Group {
            name: case,
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site(&e) },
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
            Step::Site { site: site(&entries()) },
            Step::Add { force: false },
            q("first"),
            Step::Site { site: failing },
            q("limited"),
            q("held"),
            Step::Caps,
            Step::Grab { item: 0 },
            Step::Site { site: site(&entries()) },
            Step::Past,
            q("after"),
        ],
    };
    let mut bad = entries();
    bad[0].value["episode"] = Value::Null;
    vec![
        group("c-403", failing(403, "<html>Forbidden</html>", None)),
        group("c-429", failing(429, "<html>Too many requests</html>", None)),
        group("c-429-after", failing(429, "<html>Too many requests</html>", Some("120"))),
        group("c-503", failing(503, "<html>Service unavailable</html>", None)),
        group("c-bad-row", site(&bad)),
    ]
}

/// What the recording shows of Prowlarr's SubsPlease (goldens `native/subsplease.json` and
/// `native/subsplease-clock.json`): the rules dredgr's follows unless a difference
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
            "the model changed: `cargo xt compare native subsplease`"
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

    fn requests(s: &Value) -> Vec<String> {
        s["upstream"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|u| format!("{} {}", u["method"].as_str().unwrap_or(""), u["uri"].as_str().unwrap_or("")))
            .collect()
    }

    fn items(s: &Value) -> usize {
        s["items"].as_array().map_or(0, Vec::len)
    }

    /// The searches: `f=latest` without a term, else the cleaned term with `[SubsPlease]` and the
    /// first resolution taken out, TV's season from 2 and episode added; no music, books or ids.
    #[test]
    fn subsplease_asks_as_prowlarr() {
        let doc = golden(Phase::Cases);
        let s = "GET /api/?tz=UTC&f=search&s=";
        for (g, case, rest) in [
            ("modes-a", "q-group-plain", "Frieren+x"),
            ("modes-b", "q-res-twice", "Show++x++1080p"),
            ("modes-b", "q-res-wide", "Show+1"),
            ("modes-b", "q-res-only", ""),
            ("modes-tv", "tv-season", "Some+Show"),
            ("modes-tv", "tv-season-ep", "Some+Show+S2+05"),
            ("modes-tv2", "tv-daily", "Some+Show+S2024"),
            ("modes-tv2", "tv-res", "Some+Show++S2+01"),
        ] {
            assert_eq!(requests(step(&doc, g, "search", Some(case))), [format!("{s}{rest}")], "{g} {case}");
        }
        for (g, case) in [("modes-tv2", "tv-season-only"), ("modes-tv2", "tv-ep-no-q"), ("modes-c", "movie-rss")] {
            assert_eq!(requests(step(&doc, g, "search", Some(case))), ["GET /api/?tz=UTC&f=latest"], "{g} {case}");
        }
        for (g, case) in [
            ("modes-c", "music"),
            ("modes-c", "movie-year"),
            ("modes-tv2", "tv-imdb"),
            ("cats", "custom-1"),
            ("paging", "offset"),
        ] {
            assert!(requests(step(&doc, g, "search", Some(case))).is_empty(), "{g} {case}: not asked");
        }
        let first = &step(&doc, "rows", "search", Some("rss"))["items"][0];
        assert_eq!(first["title"], "[SubsPlease] Sousou no Frieren - 28 (480p)");
        assert!(first["guid"].as_str().is_some_and(|g| g.starts_with("magnet:?")), "the magnet is the GUID");
        assert_eq!(
            (items(step(&doc, "cats", "search", Some("movies"))), items(step(&doc, "cats", "search", Some("anime")))),
            (4, 11)
        );
    }

    /// Answers: anything but 200 fails, 5xx asked three times; nothing or `[]` exactly is no
    /// release, other non-objects fail; a value Prowlarr cannot read fails the search; a grab
    /// during a back-off is refused, magnet or not.
    #[test]
    fn subsplease_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, status, asked) in [
            ("e204", 429, 1),
            ("e403-json", 429, 1),
            ("e500", 429, 3),
            ("redirect-away", 200, 2),
            ("empty-array", 200, 1),
            ("array-newline", 429, 1),
            ("null-body", 429, 1),
            ("comment", 200, 1),
            ("bom", 200, 1),
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), requests(s).len()), (Some(status), asked), "{g}");
        }
        for g in ["episode-null", "downloads-null", "date-text", "date-rfc-wrong-day", "xdcc-object", "show-object"] {
            assert_eq!(step(&doc, g, "search", Some(g))["status"], 429, "{g}");
        }
        for g in ["date-null", "episode-empty", "magnet-null", "key-case", "show-bool"] {
            assert_eq!(step(&doc, g, "search", Some(g))["status"], 200, "{g}");
        }
        let clock = golden(Phase::Clocked);
        for g in ["c-403", "c-429", "c-503"] {
            assert_eq!(step(&clock, g, "grab", None)["status"], 429, "{g}: the magnet refused in the back-off");
        }
    }
}
