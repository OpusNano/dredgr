//! BroadcasTheNet: the model of its API and the case table. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/BroadcastheNet/*.cs` speaks it, the answer's shape from the
//! recorded answer in Sonarr 3's test files
//! (`NzbDrone.Core.Test/Files/Indexers/BroadcastheNet/RecentFeed.json`): no login; every search
//! is a JSON-RPC 2.0 call `POST <base URL>` of `getTorrents` with the API key, a filter object,
//! the number of results and the offset as its `params`; the answer `{"id": "..", "result":
//! {"torrents": {"<id>": {..}}, "results": ".."}}`, numbers as texts. 401 is a refused key, 503
//! and a body saying "Call Limit Exceeded" the site's 150 calls an hour. A file is the torrent's
//! `DownloadURL` (the passkey in it), fetched as linked. No public API documentation could be
//! read without an account; a refused key's answer (here 401, or a JSON-RPC error) is assumed.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "btn",
    implementation: "BroadcastheNet",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

/// The settings every group adds with (fake: the site's answers do not depend on it).
pub(super) fn key(value: &str) -> Vec<(&'static str, Value)> {
    vec![("apiKey", json!(value))]
}

/// A torrent as the API sends it (every field of Prowlarr's `BroadcastheNetTorrent`, numbers as
/// texts, as in the recorded answer).
pub(super) fn torrent(id: u32, release: &str, resolution: &str, category: &str) -> Value {
    json!({
        "GroupName": "S01E02", "GroupID": (id + 5000).to_string(), "TorrentID": id.to_string(), "SeriesID": "1034", "Series": "Some Show",
        "SeriesBanner": "https://cdn.test/banners/71998-g.jpg", "SeriesPoster": "//cdn.test/posters/71998-3.jpg", "YoutubeTrailer": "http://www.youtube.test/v/x",
        "Category": category, "Snatched": "40", "Seeders": "30", "Leechers": "9", "Source": "HDTV", "Container": "MKV", "Codec": "x264",
        "Resolution": resolution, "Origin": "Scene", "ReleaseName": release, "Size": "505099926", "Time": (1_762_770_000 + id * 61).to_string(),
        "TvdbID": "71998", "TvrageID": "4055", "ImdbID": "0320037", "InfoHash": format!("{:040X}", u64::from(id) * 7919),
        "DownloadURL": format!("{{BASE}}torrents.php?action=download&id={id}&authkey=dredgrauth&torrent_pass=dredgrpass"),
    })
}

/// The torrents of the `rows` group, keyed by their id in an order that is not sorted (the
/// site's order is the object's): every field Prowlarr's parser has a branch for.
pub(super) fn torrents() -> Vec<(String, Value)> {
    let mut t = vec![
        torrent(1203, "Some.Show.S01E02.720p.HDTV.x264-GRP", "720p", "Episode"),
        torrent(1101, "Some.Show.S01.1080p.WEB-DL.H.264-GRP", "1080p", "Season"),
        torrent(1305, "Some.Show.S01E03.HDTV.x264-OTHER", "SD", "Episode"),
        torrent(1004, "Some.Show.S01E04.1080i.HDTV.H.264-IRISH", "1080i", "Episode"),
        torrent(1450, "Some.Show.S02.2160p.UHD.BluRay.H.265-GRP", "2160p", "Season"),
        torrent(1022, "Some.Show.S01E05.Portable.x264", "Portable Device", "Episode"),
        torrent(1777, "Some.Show.S01E06.Unmapped.Res", "4320p", "Episode"),
        torrent(1500, "Some.Show.S01.1080p.BluRay.AVC.H.264.REMUX", "1080p", "Season"),
        torrent(1600, r"Back\slash.Show.S01E01.720p\x264", "720p", "Episode"),
        torrent(1650, "Café & <Spécial> \"Quoted\" S01E01 H264", "1080p", "episode"),
        torrent(1700, "Zero.Show.S01E01.720p", "720p", "Episode"),
    ];
    t[1]["Origin"] = json!("Internal");
    t[3]["Origin"] = json!("INTERNAL");
    t[4]["Origin"] = json!("P2P");
    t[5]["Origin"] = json!("scene");
    // Containers whose codecs are renamed in the title (H.264 to AVC, H.265 to HEVC).
    t[4]["Container"] = json!("m2ts");
    t[7]["Container"] = json!("ISO");
    t[9]["Container"] = json!("M2TS");
    t[2]["TvdbID"] = Value::Null;
    t[2]["TvrageID"] = json!("0");
    t[2]["ImdbID"] = json!("");
    t[3]["TvdbID"] = json!("0");
    t[3]["TvrageID"] = Value::Null;
    t[3]["ImdbID"] = Value::Null;
    t[5]["ImdbID"] = json!("tt0320037");
    t[6]["ImdbID"] = json!("  ");
    t[10]["Size"] = json!("0");
    for k in ["Snatched", "Seeders", "Leechers"] {
        t[10][k] = json!("0");
    }
    // A link of https where the site is asked over http: the scheme follows the request's.
    t[2]["DownloadURL"] =
        json!("{SBASE}torrents.php?action=download&id=1305&authkey=dredgrauth&torrent_pass=dredgrpass");
    t[8]["InfoHash"] = Value::Null;
    t.into_iter().map(|v| (v["TorrentID"].as_str().unwrap_or("").to_string(), v)).collect()
}

/// The JSON object of `torrents` in their order (serde_json's `Value` would sort the keys).
fn object(torrents: &[(String, Value)]) -> String {
    let inner: Vec<String> = torrents.iter().map(|(k, v)| format!("{}:{v}", json!(k))).collect();
    format!("{{{}}}", inner.join(","))
}

/// The site's answer to a search, `torrents` its torrents, `results` the count it gives.
pub(super) fn answer_counted(torrents: &[(String, Value)], results: &str) -> String {
    format!(r#"{{"id":"9787693d","result":{{"torrents":{},"results":{}}}}}"#, object(torrents), json!(results))
}

pub(super) fn answer(torrents: &[(String, Value)]) -> String {
    answer_counted(torrents, &(torrents.len() + 117_900).to_string())
}

/// The route of every search (`POST` to the base URL) answered `status` with `body`.
pub(super) fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "POST", "path": "", "status": status, "content_type": content_type, "body": body})
}

/// The site with `search` the answer to every search and a file at each torrent's download link.
pub(super) fn site_with(search: Value) -> Value {
    let mut routes = Vec::new();
    for (id, _) in torrents() {
        routes.push(json!({"method": "GET", "path": "torrents.php", "query": format!("action=download&id={id}&authkey=dredgrauth&torrent_pass=dredgrpass"), "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
    }
    routes.push(search);
    json!({"kind": "json", "total": 0, "routes": routes})
}

/// The site serving `torrents` to every search.
pub(super) fn site(torrents: &[(String, Value)]) -> Value {
    site_with(search_route(200, "application/json", &answer(torrents)))
}

/// The site refusing the key: 401, as Prowlarr's parser expects.
fn refused() -> Value {
    site_with(search_route(
        401,
        "application/json",
        r#"{"id":"9787693d","result":null,"error":{"code":-32001,"message":"Invalid API Key"}}"#,
    ))
}

/// The first three torrents: what most groups are served.
fn few() -> Vec<(String, Value)> {
    torrents()[..3].to_vec()
}

/// The site's file of torrent `id` answered by `route` instead (its path and query kept).
fn file_answer(id: &str, route: &Value) -> Value {
    let mut s = site(&few());
    let r = s["routes"]
        .as_array_mut()
        .expect("routes")
        .iter_mut()
        .find(|r| r["query"].as_str().is_some_and(|q| q.contains(&format!("id={id}&"))))
        .expect("the file's route");
    let (path, query) = (r["path"].clone(), r["query"].clone());
    *r = route.clone();
    r["path"] = path;
    r["query"] = query;
    r["method"] = json!("GET");
    s
}

fn groups() -> Vec<Group> {
    let mut g = vec![
        // Split so they run at once: Prowlarr waits 5 s between requests.
        Group {
            name: "modes-a",
            settings: key("dredgrkey"),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "Some Show")]),
                search("q-special", &[("t", "search"), ("q", "Café & co +1 \"quoted\" a’b–c 100%")]),
                search("spaces", &[("t", "search"), ("q", "  lead  and   trail  ")]),
                search("q-episode", &[("t", "search"), ("q", "Some Show S01E02")]),
                search("tv-rss", &[("t", "tvsearch")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "Some Show")]),
            ],
        },
        Group {
            name: "modes-b",
            settings: key("dredgrkey"),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("tv-season", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1")]),
                search("tv-season-ep", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
                search("tv-ep-100", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "3"), ("ep", "100")]),
                search("tv-season-12", &[("t", "tvsearch"), ("season", "12"), ("ep", "7")]),
                search("tv-ep-only", &[("t", "tvsearch"), ("q", "Some Show"), ("ep", "2")]),
                search("tv-season0", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "0")]),
                search("tv-season0-ep", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "0"), ("ep", "3")]),
            ],
        },
        Group {
            name: "modes-c",
            settings: key("dredgrkey"),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("tv-daily", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "2024"), ("ep", "11/05")]),
                search("tv-daily-bad", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "2024"), ("ep", "13/45")]),
                search("tv-ep-text", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "E2")]),
                search("tv-tvdb", &[("t", "tvsearch"), ("tvdbid", "71998"), ("season", "1"), ("ep", "2")]),
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt0320037")]),
                search("tv-imdb-bare", &[("t", "tvsearch"), ("imdbid", "320037")]),
                search("tv-rid", &[("t", "tvsearch"), ("rid", "4055"), ("q", "Some Show")]),
            ],
        },
        Group {
            name: "modes-d",
            settings: key("dredgrkey"),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Caps,
                search("tv-ids", &[("t", "tvsearch"), ("tvdbid", "71998"), ("imdbid", "tt0320037"), ("rid", "4055")]),
                search("tv-abs-id", &[("t", "tvsearch"), ("q", "12"), ("tvdbid", "71998")]),
                search("tv-abs", &[("t", "tvsearch"), ("q", "12")]),
                search("tv-tvdb-0", &[("t", "tvsearch"), ("tvdbid", "0"), ("q", "Some Show")]),
                search("movie", &[("t", "movie"), ("q", "Some Film")]),
                search("music", &[("t", "music"), ("q", "Some Album")]),
                search("book", &[("t", "book"), ("q", "Some Book")]),
            ],
        },
        // No category is sent to the site.
        Group {
            name: "modes-cats",
            settings: key("dredgrkey"),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("rss-tv", &[("t", "search"), ("cat", "5000")]),
                search("rss-hd", &[("t", "search"), ("cat", "5040")]),
                search("rss-sd", &[("t", "tvsearch"), ("cat", "5030")]),
                search("rss-custom", &[("t", "search"), ("cat", "100720")]),
                search("rss-movies", &[("t", "search"), ("cat", "2000")]),
                search("keyword-uhd", &[("t", "search"), ("q", "x"), ("cat", "5045")]),
            ],
        },
        Group {
            name: "paging",
            settings: key("dredgrkey"),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("limit-offset", &[("t", "search"), ("q", "x"), ("limit", "20"), ("offset", "40")]),
                search("offset-only", &[("t", "search"), ("q", "x"), ("offset", "50")]),
                search("limit-0", &[("t", "search"), ("q", "x"), ("limit", "0"), ("offset", "50")]),
                search("limit-big", &[("t", "search"), ("q", "x"), ("limit", "5000")]),
                search("limit-1000", &[("t", "tvsearch"), ("q", "x"), ("limit", "1000"), ("offset", "1")]),
                search(
                    "tv-season-paged",
                    &[("t", "tvsearch"), ("q", "x"), ("season", "2"), ("limit", "10"), ("offset", "30")],
                ),
            ],
        },
        Group {
            name: "rows",
            settings: key("dredgrkey"),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                Step::Grab { item: 2 },
                search("tv", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
            ],
        },
        Group {
            name: "key-spaces",
            settings: key("  dredgrkey  "),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "test-fails",
            settings: key("dredgrkey"),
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
            settings: key("dredgrkey"),
            steps: vec![Step::Site { site: refused() }, Step::Add { force: true }],
        },
        Group {
            name: "add-empty",
            settings: key("dredgrkey"),
            steps: vec![Step::Site { site: site(&[]) }, Step::Add { force: false }],
        },
        Group {
            name: "key-revoked",
            settings: key("dredgrkey"),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: refused() },
                search("after", &[("t", "search"), ("q", "x")]),
                Step::Test,
            ],
        },
    ];
    for (name, settings, force) in
        [("add-none", Vec::new(), false), ("add-blank", key("  "), false), ("add-none-force", Vec::new(), true)]
    {
        g.push(Group { name, settings, steps: vec![Step::Site { site: site(&few()) }, Step::Add { force }] });
    }
    let files: [(&'static str, Value); 7] = [
        ("grab-403", json!({"status": 403, "content_type": "text/html", "body": "<html>Forbidden</html>"})),
        ("grab-404", json!({"status": 404, "content_type": "text/html", "body": "<html>Not found</html>"})),
        ("grab-500", json!({"status": 500, "content_type": "text/html", "body": "<html>Error</html>"})),
        ("grab-html", json!({"status": 200, "content_type": "text/html; charset=utf-8", "body": "<html>login</html>"})),
        ("grab-bad", json!({"status": 200, "content_type": "application/x-bittorrent", "body": BAD_TORRENT})),
        (
            "grab-magnet",
            json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "magnet:?xt=urn:btih:0000000000000000000000000000000000000066&dn=x"]], "body": ""}),
        ),
        (
            "grab-redirect",
            json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "{BASE}files/moved.torrent"]], "body": ""}),
        ),
    ];
    let feeds_first_item = "1203";
    for (name, route) in files {
        let mut s = file_answer(feeds_first_item, &route);
        if name == "grab-redirect" {
            s["routes"].as_array_mut().expect("routes").push(json!({"path": "files/moved.torrent", "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
        }
        g.push(Group {
            name,
            settings: key("dredgrkey"),
            steps: vec![
                Step::Site { site: s },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                search("after", &[("t", "search"), ("q", "after")]),
            ],
        });
    }
    let rpc =
        |result: &str| search_route(200, "application/json", &format!(r#"{{"id":"9787693d","result":{result}}}"#));
    let failing: [(&'static str, Value); 22] = [
        ("e401", search_route(401, "application/json", "{}")),
        ("e403", search_route(403, "text/html", "<html>Forbidden</html>")),
        ("e404", search_route(404, "text/html", "<html>Not found</html>")),
        ("e429", search_route(429, "text/plain", "Too many requests")),
        ("e500", search_route(500, "text/html", "<html>Server Error</html>")),
        ("e503", search_route(503, "text/html", "<html>Unavailable</html>")),
        ("html", search_route(200, "text/html; charset=utf-8", "<html>maintenance</html>")),
        (
            "call-limit",
            search_route(
                200,
                "application/json",
                r#"{"id":"9787693d","result":null,"error":{"code":-32002,"message":"Call Limit Exceeded"}}"#,
            ),
        ),
        ("call-limit-text", search_route(200, "text/plain", "call limit exceeded")),
        ("interrupted", search_route(200, "application/json", "Query execution was interrupted")),
        (
            "rpc-error",
            search_route(
                200,
                "application/json",
                r#"{"id":"9787693d","result":null,"error":{"code":-32001,"message":"Invalid API Key"}}"#,
            ),
        ),
        ("result-null", rpc("null")),
        ("no-result", search_route(200, "application/json", r#"{"id":"9787693d"}"#)),
        ("notjson", search_route(200, "application/json", r#"{"result": {"torrents": "#)),
        ("charset", search_route(200, "application/json; charset=utf-8", &answer(&few()))),
        ("text-plain", search_route(200, "text/plain", &answer(&few()))),
        ("results-zero", search_route(200, "application/json", &answer_counted(&few(), "0"))),
        ("results-number", rpc(&format!(r#"{{"torrents":{},"results":3}}"#, object(&few())))),
        ("results-null", rpc(&format!(r#"{{"torrents":{},"results":null}}"#, object(&few())))),
        ("torrents-null", rpc(r#"{"torrents":null,"results":"5"}"#)),
        ("torrents-list", rpc(r#"{"torrents":[],"results":"0"}"#)),
        ("torrents-list-counted", rpc(r#"{"torrents":[],"results":"4"}"#)),
    ];
    for (name, route) in failing {
        g.push(Group {
            name,
            settings: key("dredgrkey"),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site_with(route) },
                search("keyword", &[("t", "search"), ("q", "x")]),
                Step::Site { site: site(&few()) },
                search("after", &[("t", "search"), ("q", "after")]),
            ],
        });
    }
    // Each in a group of its own: a failure backs the indexer off.
    let variants: [(&'static str, &'static str, Value); 30] = [
        ("id-number", "TorrentID", json!(1203)),
        ("id-text", "TorrentID", json!("x1203")),
        ("group-null", "GroupID", Value::Null),
        ("group-empty", "GroupID", json!("")),
        ("size-null", "Size", Value::Null),
        ("size-number", "Size", json!(505_099_926)),
        ("size-text", "Size", json!("500 MB")),
        ("size-float", "Size", json!("5.5")),
        ("seeders-null", "Seeders", Value::Null),
        ("seeders-empty", "Seeders", json!("")),
        ("seeders-neg", "Seeders", json!("-3")),
        ("snatched-text", "Snatched", json!("many")),
        ("time-null", "Time", Value::Null),
        ("time-text", "Time", json!("yesterday")),
        ("time-float", "Time", json!(1_762_770_000.5)),
        ("tvdb-text", "TvdbID", json!("abc")),
        ("tvdb-empty", "TvdbID", json!("")),
        ("tvrage-neg", "TvrageID", json!("-5")),
        ("imdb-number", "ImdbID", json!(320_037)),
        ("origin-null", "Origin", Value::Null),
        ("container-null", "Container", Value::Null),
        ("category-null", "Category", Value::Null),
        ("release-null", "ReleaseName", Value::Null),
        ("release-blank", "ReleaseName", json!("  ")),
        ("resolution-null", "Resolution", Value::Null),
        ("download-null", "DownloadURL", Value::Null),
        (
            "download-relative",
            "DownloadURL",
            json!("torrents.php?action=download&id=1203&authkey=dredgrauth&torrent_pass=dredgrpass"),
        ),
        ("hash-number", "InfoHash", json!(12)),
        ("series-number", "Series", json!(12)),
        ("missing", "Origin", json!("__missing__")),
    ];
    for (case, field, value) in variants {
        let mut t = few();
        if value == "__missing__" {
            for k in ["Origin", "Seeders", "TvdbID", "Container"] {
                t[0].1.as_object_mut().expect("torrent").remove(k);
            }
        } else {
            t[0].1[field] = value;
        }
        g.push(Group {
            name: case,
            settings: key("dredgrkey"),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site(&t) },
                search(case, &[("t", "search"), ("q", case)]),
            ],
        });
    }
    let odd_keys: [(&'static str, String); 2] = [
        ("key-text", answer(&[("abc".to_string(), torrents()[0].1.clone()), few()[1].clone()])),
        ("key-twice", answer(&[few()[0].clone(), few()[1].clone(), (few()[0].0.clone(), few()[2].1.clone())])),
    ];
    for (case, body) in odd_keys {
        g.push(Group {
            name: case,
            settings: key("dredgrkey"),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site_with(search_route(200, "application/json", &body)) },
                search(case, &[("t", "search"), ("q", case)]),
            ],
        });
    }
    g
}

/// The second phase, on the stepped clock: the back-off after each of the site's limits, a
/// refused key and an error, the answers during it, the search once it ran out.
fn clocked() -> Vec<Group> {
    let q = |case: &'static str| search(case, &[("t", "search"), ("q", case)]);
    let failing = |status: u16, content_type: &str, body: &str, retry_after: Option<&str>| {
        let mut r = search_route(status, content_type, body);
        if let Some(after) = retry_after {
            r["headers"] = json!([["Retry-After", after]]);
        }
        site_with(r)
    };
    let group = |name: &'static str, failing: Value| Group {
        name,
        settings: key("dredgrkey"),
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
        group("c-503", failing(503, "text/html", "<html>Unavailable</html>", None)),
        group("c-503-after", failing(503, "text/html", "<html>Unavailable</html>", Some("120"))),
        group(
            "c-call-limit",
            failing(
                200,
                "application/json",
                r#"{"id":"9787693d","result":null,"error":{"code":-32002,"message":"Call Limit Exceeded"}}"#,
                None,
            ),
        ),
        group("c-429-after", failing(429, "text/plain", "Too many requests", Some("120"))),
        group("c-401", refused()),
        group("c-500", failing(500, "text/html", "<html>Server Error</html>", None)),
    ]
}

/// What the recording shows of Prowlarr's BroadcasTheNet (goldens `native/btn.json` and
/// `native/btn-clock.json`): the rules dredgr's follows unless a difference is declared.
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
            "the model changed: `cargo xt compare native btn`"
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

    /// Each call's filter and count and offset, as one line (`{"search":"x"} 100 0`).
    fn calls(s: &Value) -> Vec<String> {
        s["upstream"]
            .as_array()
            .expect("upstream")
            .iter()
            .map(|u| {
                assert_eq!((u["method"].as_str(), u["uri"].as_str()), (Some("POST"), Some("/")));
                assert_eq!(u["headers"], serde_json::json!([["content-type", "application/json"]]));
                let body: Value = serde_json::from_str(u["body"].as_str().expect("body")).expect("JSON body");
                assert_eq!(
                    (body["jsonrpc"].as_str(), body["method"].as_str(), body["id"].as_str().map(str::len)),
                    (Some("2.0"), Some("getTorrents"), Some(8))
                );
                format!("{} {} {}", body["params"][1], body["params"][2], body["params"][3])
            })
            .collect()
    }

    /// The calls: the term trimmed and its spaces `%`, nothing else changed; one id, TVDb's
    /// first, IMDb's as `tt` and seven digits; a season's packs then episodes; a daily show's
    /// date; an absolute number with an id, movie, music, book and a category the tracker lacks
    /// ask nothing; the count the limit (any, 100 for none or 0), the offset as given.
    #[test]
    fn btn_asks_prowlarrs_calls() {
        let doc = golden(Phase::Cases);
        let want: &[(&str, &str, &[&str])] = &[
            ("modes-a", "rss", &["{} 100 0"]),
            ("modes-a", "q-special", &[r#"{"search":"Café%&%co%+1%\"quoted\"%a’b–c%100%"} 100 0"#]),
            ("modes-a", "spaces", &[r#"{"search":"lead%%and%%%trail"} 100 0"#]),
            (
                "modes-b",
                "tv-season",
                &[
                    r#"{"category":"Season","name":"Season 1%","search":"Some%Show"} 100 0"#,
                    r#"{"category":"Episode","name":"S01E%","search":"Some%Show"} 100 0"#,
                ],
            ),
            ("modes-b", "tv-season-ep", &[r#"{"category":"Episode","name":"S01E%02%","search":"Some%Show"} 100 0"#]),
            ("modes-b", "tv-ep-100", &[r#"{"category":"Episode","name":"S03E100%","search":"Some%Show"} 100 0"#]),
            ("modes-b", "tv-season0-ep", &[r#"{"search":"Some%Show"} 100 0"#]),
            ("modes-c", "tv-daily", &[r#"{"category":"Episode","name":"2024.11.05%","search":"Some%Show"} 100 0"#]),
            ("modes-c", "tv-daily-bad", &[r#"{"search":"Some%Show"} 100 0"#]),
            ("modes-c", "tv-imdb-bare", &[r#"{"imdb":"tt0320037"} 100 0"#]),
            ("modes-c", "tv-rid", &[r#"{"search":"Some%Show","tvrage":"4055"} 100 0"#]),
            ("modes-d", "tv-ids", &[r#"{"tvdb":"71998"} 100 0"#]),
            ("modes-d", "tv-abs-id", &[]),
            ("modes-d", "movie", &[]),
            ("modes-d", "book", &[]),
            ("modes-cats", "rss-movies", &[]),
            ("paging", "limit-0", &[r#"{"search":"x"} 100 50"#]),
            ("paging", "limit-big", &[r#"{"search":"x"} 5000 0"#]),
        ];
        for (g, case, expected) in want {
            let s = step(&doc, g, "search", Some(case));
            assert_eq!(calls(s), expected.iter().map(|c| c.to_string()).collect::<Vec<_>>(), "{g} {case}");
            assert_eq!(s["status"], 200, "{g} {case}");
        }
        let spaced =
            step(&doc, "key-spaces", "search", Some("rss"))["upstream"][0]["body"].as_str().expect("body").to_string();
        assert!(spaced.contains("\"  dredgrkey  \""), "the key is sent as given: {spaced}");
    }

    /// Rows: the site's order; `internal` before the derived `freeleech`, `scene` after it; the
    /// resolution's category with its custom one, 5000 when unmapped; disc containers' codecs
    /// renamed; a torrent taken twice by a season's two calls kept once; a blank title dropped;
    /// which values fail the search.
    #[test]
    fn btn_reads_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let items = step(&doc, "rows", "search", Some("rss"))["items"].as_array().expect("items").clone();
        let ids: Vec<&str> = items.iter().map(|i| i["guid"].as_str().unwrap()).collect();
        assert_eq!(
            ids,
            ["1203", "1101", "1305", "1004", "1450", "1022", "1777", "1500", "1600", "1650", "1700"]
                .map(|n| format!("BTN-{n}"))
        );
        let tags: Vec<&str> = items.iter().map(|i| i["attr:tag"].as_str().unwrap_or("")).collect();
        assert_eq!(
            tags[..5],
            ["freeleech,scene", "internal,freeleech", "freeleech,scene", "internal,freeleech", "freeleech"]
        );
        assert_eq!(
            (items[4]["title"].as_str(), items[7]["title"].as_str(), items[8]["title"].as_str()),
            (
                Some("Some.Show.S02.2160p.UHD.BluRay.HEVC-GRP"),
                Some("Some.Show.S01.1080p.BluRay.AVC.AVC.REMUX"),
                Some("Backslash.Show.S01E01.720px264")
            )
        );
        assert_eq!((items[6]["category"].as_str(), items[0]["category"].as_str()), (Some("5000"), Some("5040,147970")));
        assert_eq!(step(&doc, "modes-b", "search", Some("tv-season"))["items"].as_array().map(Vec::len), Some(3));
        assert_eq!(
            step(&doc, "release-blank", "search", Some("release-blank"))["items"].as_array().map(Vec::len),
            Some(2)
        );
        for case in [
            "id-text",
            "size-text",
            "size-float",
            "snatched-text",
            "time-text",
            "tvdb-text",
            "origin-null",
            "container-null",
            "category-null",
            "release-null",
            "download-null",
            "missing",
            "key-text",
        ] {
            assert_eq!(step(&doc, case, "search", Some(case))["status"], 429, "{case}");
        }
        assert_eq!(step(&doc, "download-relative", "search", Some("download-relative"))["status"], 500);
    }

    /// Failures: 401 asked twice, 5xx three times; only HTML refused by its type; the call
    /// limit (in any answer, any case) an hour, a 429 by its `Retry-After` (else an hour), the
    /// rest the ladder's first rung; a grab asked once without headers, backing off unless the
    /// file is gone or a magnet.
    #[test]
    fn btn_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, asks) in [("e401", 2), ("e500", 3), ("e503", 3), ("e404", 1), ("html", 1)] {
            assert_eq!(
                (
                    step(&doc, g, "search", Some("keyword"))["status"].as_u64(),
                    step(&doc, g, "search", Some("keyword"))["upstream"].as_array().map(Vec::len)
                ),
                (Some(429), Some(asks)),
                "{g}"
            );
        }
        for g in ["charset", "text-plain", "results-number"] {
            assert_eq!(step(&doc, g, "search", Some("keyword"))["status"], 200, "{g}");
        }
        for (g, status, backs_off) in [
            ("grab-403", 500, true),
            ("grab-404", 410, false),
            ("grab-html", 500, true),
            ("grab-magnet", 301, false),
            ("grab-redirect", 200, false),
        ] {
            let grab = step(&doc, g, "grab", None);
            assert_eq!(grab["status"], status, "{g}");
            assert!(
                grab["upstream"]
                    .as_array()
                    .expect("upstream")
                    .iter()
                    .all(|u| u["headers"].as_array().is_some_and(Vec::is_empty)),
                "{g}"
            );
            assert_eq!(step(&doc, g, "search", Some("after"))["status"] == 429, backs_off, "{g}");
        }
        let clock = golden(Phase::Clocked);
        for (g, backoff, asks) in [
            ("c-503", 60, 3),
            ("c-503-after", 60, 3),
            ("c-call-limit", 3600, 1),
            ("c-429-after", 300, 1),
            ("c-401", 60, 2),
            ("c-500", 60, 3),
        ] {
            let s = step(&clock, g, "search", Some("limited"));
            assert_eq!(
                (s["indexer_status"]["backoff_s"].as_i64(), s["upstream"].as_array().map(Vec::len)),
                (Some(backoff), Some(asks)),
                "{g}"
            );
        }
    }
}
