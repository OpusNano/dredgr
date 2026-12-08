//! Nebulance: the model of its API and the case table. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/Nebulance.cs` speaks it (read as data, custom-code rule):
//! no login; every search is `GET <base>api.php?action=search&age=%3E0[&tvmaze=..|&imdb=..]
//! [&release=..][&name=..][&season=..][&episode=..]&api_key=..&per_page=..[&page=..]`, the API
//! key in the query; the answer `{"total_results": n, "items": [..]}` read by System.Text.Json
//! (keys without case, trailing commas allowed), `{"error": {"message": ..}}` a failure. A
//! torrent's category is not the site's: Prowlarr guesses it from the release name
//! (`TvCategoryFromQualityParser`). Files at the torrent's `download` link, fetched as linked
//! (no cookie). No account and no public API page: the fields' kinds (numbers for counts, a list
//! of file names, a list of tags) and the refusal of a wrong key (`{"error": {"message": ..}}`
//! with 200) are assumed from Prowlarr's classes.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "nebulance",
    implementation: "Nebulance",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

/// Fake; its dashes keep it from looking like a secret to the pre-push check.
pub(super) const KEY: &str = "dredgr-apikey-fake-0000-0001";

pub(super) const API: &str = "api.php";

pub(super) fn creds(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("apiKey", json!(KEY))];
    s.extend(extra.iter().cloned());
    s
}

/// A torrent as the API sends it: every field of Prowlarr's `NebulanceTorrent` and a few it
/// does not read.
pub(super) fn torrent(id: u32, name: &str, cat: &str, utc: &str) -> Value {
    json!({
        "rls_name": name, "cat": cat, "size": 2_147_483_648u64 + u64::from(id), "seed": 25, "leech": 4, "snatch": 140,
        "download": format!("{{BASE}}torrents.php?action=download&id={id}&authkey=dredgr-auth-fake&torrent_pass={KEY}"),
        "file_list": ["a.mkv", "b.nfo"], "group_name": format!("Some Show {id}"), "group_id": id, "torrent_id": id + 100_000,
        "imdb_id": "tt0320037", "tvmaze_id": 83, "rls_utc": utc, "tags": ["hd", "web"], "series_banner": "x.jpg",
    })
}

/// The torrents of the `rows` group, in the site's order (not by date): every branch of
/// Prowlarr's category guess from the name (web, HDTV, Blu-ray with and without Xvid, DVD, PDTV
/// with and without `hr.ws`, raw HD, none), a season and an episode, the IMDb and TVmaze ids'
/// shapes, tags.
pub(super) fn torrents() -> Vec<Value> {
    let mut t = vec![
        torrent(5101, "Some.Show.S01E02.1080p.WEB-DL.DD5.1.H.264-GRP", "Episode", "2026-11-10 12:34:56"),
        torrent(5102, "Some.Show.S01.2160p.WEB-DL.DDP5.1.HEVC-GRP", "Season", "2026-11-12 08:00:00"),
        torrent(5103, "Some.Show.S01E03.480p.WEBRip.x264-GRP", "Episode", "2026-11-01 00:00:00"),
        torrent(5104, "Other.Show.S02E01.WEB-DL-GRP", "Episode", "2026-11-10 12:34:56"),
        torrent(5105, "Other.Show.S02E02.720p.HDTV.x264-GRP", "Episode", "2026-11-05 10:00:00"),
        torrent(5106, "Other.Show.S02E03.HDTV.x264-GRP", "Episode", "2026-11-06 11:00:00"),
        torrent(5107, "Other.Show.S02E04.1080i.HDTV.MPEG2-GRP", "Episode", "2026-11-07 12:00:00"),
        torrent(5108, "Old.Show.S03.BluRay.XviD-GRP", "Season", "2026-11-08 13:00:00"),
        torrent(5109, "Old.Show.S03.2160p.BluRay.x265-GRP", "Season", "2026-11-09 14:00:00"),
        torrent(5110, "Old_Show_S03E01_576p_BDRip", "Episode", "2026-11-03 15:00:00"),
        torrent(5111, "Old.Show.S04.DVDRip.XviD-GRP", "Season", "2026-11-04 16:00:00"),
        torrent(5112, "Old.Show.S04E02.PDTV.hr.ws-GRP", "Episode", "2026-11-02 17:00:00"),
        torrent(5113, "Old.Show.S04E03.DSR.x264-GRP", "Episode", "2026-11-11 18:00:00"),
        torrent(5114, "Raw.Show.S01E01.RawHD-GRP", "Episode", "2026-11-11 19:00:00"),
        torrent(5115, "Plain Show S01E01", "Episode", "2026-11-11 20:00:00"),
        torrent(5116, "Café & <Spécial> \"Quoted\" S01E01 WEB-DL 1080p", "Episode", "2026-11-11 21:00:00"),
        torrent(5117, "Mixed.Show.S01E01.DVD.WEB-DL.1080p-GRP", "Episode", "2026-11-11 22:00:00"),
        torrent(5118, "Some.Show.S01E04.1920x1080.WEBDL-GRP", "Episode", "2026-11-11 23:00:00"),
    ];
    t[1]["imdb_id"] = json!("0320037");
    t[2]["imdb_id"] = json!("tt123456789");
    t[3]["imdb_id"] = json!("TT0320037");
    t[4]["imdb_id"] = json!("");
    t[5]["imdb_id"] = Value::Null;
    t[6]["imdb_id"] = json!("tt0000000");
    t[7]["imdb_id"] = json!(" tt0320037");
    t[3]["tvmaze_id"] = Value::Null;
    t[4]["tvmaze_id"] = json!(0);
    t[5]["tvmaze_id"] = json!(-4);
    t[2]["tags"] = json!(["Scene"]);
    t[3]["tags"] = json!(["SCENE", "x"]);
    t[4]["tags"] = json!(["scenery"]);
    t[5]["tags"] = Value::Null;
    t[6]["tags"] = json!([]);
    t[8]["rls_name"] = json!("");
    t[9]["group_name"] = Value::Null;
    t[10]["rls_name"] = json!("   ");
    t[11]["seed"] = json!(0);
    t[11]["leech"] = json!(0);
    t[11]["snatch"] = json!(0);
    t[11]["size"] = json!(0);
    t[11]["file_list"] = json!([]);
    t[12]["cat"] = json!("season");
    t[13]["cat"] = json!("Pack");
    t
}

pub(super) fn answer(torrents: &[Value]) -> String {
    json!({"total_results": torrents.len(), "items": torrents}).to_string()
}

pub(super) fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": API, "status": status, "content_type": content_type, "body": body})
}

pub(super) fn site_with(search: Value) -> Value {
    let file = json!({"method": "GET", "path": "torrents.php", "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT});
    json!({"kind": "json", "total": 0, "routes": [file, search]})
}

pub(super) fn site(torrents: &[Value]) -> Value {
    site_with(search_route(200, "application/json", &answer(torrents)))
}

fn refused() -> Value {
    site_with(search_route(200, "application/json", r#"{"error":{"code":-32001,"message":"Invalid API key"}}"#))
}

fn few() -> Vec<Value> {
    torrents()[..3].to_vec()
}

fn groups() -> Vec<Group> {
    let mut g = vec![
        // Split so they run at once: Prowlarr waits 2 s between an indexer's requests.
        Group {
            name: "modes-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Caps,
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "Some Show")]),
                search("q-special", &[("t", "search"), ("q", "Café & co +1 \"quoted\" a’b–c 100%")]),
                search("spaces", &[("t", "search"), ("q", "  lead  and   trail  ")]),
                search("short", &[("t", "search"), ("q", "ab")]),
                search("short-3", &[("t", "search"), ("q", "abc")]),
                search("short-wide", &[("t", "search"), ("q", "日本")]),
                search("short-cleaned", &[("t", "search"), ("q", "ab!!!")]),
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
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt0111161")]),
                search("music", &[("t", "music"), ("q", "Some Album")]),
                search("book", &[("t", "book"), ("q", "Some Book")]),
                search("tv-rss", &[("t", "tvsearch")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "Some Show")]),
                search("tv-q-special", &[("t", "tvsearch"), ("q", "Café & co: +1 \"quoted\"")]),
            ],
        },
        Group {
            name: "modes-c",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("tv-season", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1")]),
                search("tv-season-ep", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
                search("tv-ep-only", &[("t", "tvsearch"), ("q", "Some Show"), ("ep", "2")]),
                search("tv-ep-text", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2a")]),
                search("tv-ep-plus", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "+02")]),
                search("tv-ep-neg", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "-1")]),
                search("tv-season0", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "0")]),
                search("tv-season-only", &[("t", "tvsearch"), ("season", "3"), ("ep", "4")]),
                search("tv-abs", &[("t", "tvsearch"), ("q", "Some Show 12")]),
            ],
        },
        Group {
            name: "modes-d",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("tv-daily", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "2024"), ("ep", "11/05")]),
                search("tv-daily-blank", &[("t", "tvsearch"), ("season", "2024"), ("ep", "11/05")]),
                search("tv-daily-bad", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "2024"), ("ep", "13/45")]),
                search("tv-daily-short", &[("t", "tvsearch"), ("q", "ab"), ("season", "2024"), ("ep", "11/05")]),
                search(
                    "tv-daily-imdb",
                    &[("t", "tvsearch"), ("imdbid", "tt0320037"), ("season", "2024"), ("ep", "11/05")],
                ),
                search("tv-short-season", &[("t", "tvsearch"), ("q", "ab"), ("season", "1")]),
            ],
        },
        Group {
            name: "modes-e",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt0320037"), ("q", "Some Show")]),
                search("tv-imdb-only", &[("t", "tvsearch"), ("imdbid", "tt0320037"), ("season", "1"), ("ep", "2")]),
                search("tv-imdb-bare", &[("t", "tvsearch"), ("imdbid", "320037")]),
                search("tv-tvmaze", &[("t", "tvsearch"), ("tvmazeid", "83"), ("season", "1")]),
                search(
                    "tv-tvmaze-imdb",
                    &[("t", "tvsearch"), ("tvmazeid", "83"), ("imdbid", "tt0320037"), ("q", "Some Show")],
                ),
                search("tv-tvmaze-0", &[("t", "tvsearch"), ("tvmazeid", "0"), ("imdbid", "tt0320037")]),
                search("tv-tvdb", &[("t", "tvsearch"), ("tvdbid", "71998"), ("q", "Some Show")]),
                search("tv-tvdb-only", &[("t", "tvsearch"), ("tvdbid", "71998"), ("season", "1")]),
            ],
        },
        Group {
            name: "cats-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("tv", &[("t", "search"), ("cat", "5000")]),
                search("tv-hd", &[("t", "tvsearch"), ("cat", "5040")]),
                search("tv-sd-uhd", &[("t", "search"), ("cat", "5030,5045")]),
                search("movies", &[("t", "search"), ("cat", "2000")]),
            ],
        },
        Group {
            name: "cats-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("custom", &[("t", "search"), ("cat", "100003")]),
                search("part-mapped", &[("t", "search"), ("cat", "2000,5040")]),
                search("tv-other", &[("t", "search"), ("cat", "5050")]),
            ],
        },
        Group {
            name: "paging",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("limit-offset", &[("t", "search"), ("q", "Some Show"), ("limit", "20"), ("offset", "40")]),
                search("offset-only", &[("t", "search"), ("q", "Some Show"), ("offset", "50")]),
                search("limit-0", &[("t", "search"), ("q", "Some Show"), ("limit", "0"), ("offset", "50")]),
                search("limit-small", &[("t", "search"), ("q", "Some Show"), ("limit", "2")]),
                search("offset-small", &[("t", "tvsearch"), ("q", "Some Show"), ("limit", "100"), ("offset", "1")]),
                search("offset-odd", &[("t", "tvsearch"), ("q", "Some Show"), ("limit", "30"), ("offset", "70")]),
                search("limit-big", &[("t", "search"), ("limit", "500")]),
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
                search("tv", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
            ],
        },
        Group {
            name: "filter",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&torrents()) },
                Step::Add { force: false },
                search("none", &[("t", "search"), ("q", "zzz")]),
                search("tv", &[("t", "tvsearch"), ("q", "zzz"), ("season", "1")]),
                search("tv-imdb", &[("t", "tvsearch"), ("q", "zzz"), ("imdbid", "tt0320037")]),
            ],
        },
        Group {
            name: "key-spaces",
            settings: vec![("apiKey", json!(format!(" {KEY} ")))],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
            ],
        },
        Group {
            name: "key-wide",
            settings: vec![("apiKey", json!("dredgr-apikey-fake-é&=+ 1"))],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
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
            name: "key-revoked",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: refused() },
                search("after", &[("t", "search"), ("q", "Some Show")]),
                Step::Test,
            ],
        },
    ];
    for (name, settings, force) in [
        ("add-none", Vec::new(), false),
        ("add-blank", vec![("apiKey", json!("  "))], false),
        ("add-none-force", Vec::new(), true),
    ] {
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
    for (name, route) in files {
        let mut s = site(&few());
        let routes = s["routes"].as_array_mut().expect("routes");
        let mut r = route.clone();
        r["path"] = json!("torrents.php");
        r["method"] = json!("GET");
        routes[0] = r;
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
                search("after", &[("t", "search"), ("q", "Some Show")]),
            ],
        });
    }
    let ok = |body: String| search_route(200, "application/json", &body);
    let few_json = || answer(&few());
    let one = || serde_json::to_string(&few()[0]).expect("JSON");
    let failing: [(&'static str, Value); 34] = [
        ("e400", search_route(400, "application/json", r#"{"error":{"message":"Bad request"}}"#)),
        ("e401", search_route(401, "application/json", r#"{"error":{"message":"Invalid API key"}}"#)),
        ("e403", search_route(403, "application/json", r#"{"error":{"message":"Access denied"}}"#)),
        ("e403-html", search_route(403, "text/html", "<html>Forbidden</html>")),
        ("e404", search_route(404, "text/html", "<html>Not found</html>")),
        ("e429", search_route(429, "application/json", r#"{"error":{"message":"Rate limit reached"}}"#)),
        ("e500", search_route(500, "text/html", "<html>Server Error</html>")),
        ("e503", search_route(503, "application/json", r#"{"error":{"message":"Service unavailable"}}"#)),
        ("html", search_route(200, "text/html; charset=utf-8", "<html>blocked</html>")),
        ("notjson", ok("{\"total_results\": 1, ".into())),
        ("error-200", ok(r#"{"error":{"message":"Invalid API key"}}"#.into())),
        ("error-200-code", ok(r#"{"error":{"code":-32001,"message":"Invalid API key"},"total_results":0}"#.into())),
        ("error-200-text", ok(r#"{"error":"Invalid API key"}"#.into())),
        ("error-200-empty", ok(r#"{"error":{}}"#.into())),
        ("error-200-null", ok(format!(r#"{{"error":null,"total_results":1,"items":[{}]}}"#, one()))),
        ("error-200-rows", ok(format!(r#"{{"error":{{"message":"Partial"}},"total_results":1,"items":[{}]}}"#, one()))),
        ("result-text", ok(r#"{"result":"Invalid API key"}"#.into())),
        ("object", ok("{}".into())),
        ("list", ok("[]".into())),
        ("empty-body", ok(String::new())),
        ("null", ok("null".into())),
        ("total-zero", ok(format!(r#"{{"total_results":0,"items":[{}]}}"#, one()))),
        ("total-more", ok(format!(r#"{{"total_results":250,"items":[{}]}}"#, one()))),
        ("total-text", ok(format!(r#"{{"total_results":"1","items":[{}]}}"#, one()))),
        ("total-missing", ok(format!(r#"{{"items":[{}]}}"#, one()))),
        ("items-null", ok(r#"{"total_results":3,"items":null}"#.into())),
        ("items-empty", ok(r#"{"total_results":3,"items":[]}"#.into())),
        ("items-object", ok(format!(r#"{{"total_results":1,"items":{{"a":{}}}}}"#, one()))),
        ("trailing-comma", ok(format!(r#"{{"total_results":1,"items":[{},],}}"#, one()))),
        ("comment", ok(format!("{{\"total_results\":1, /* c */ \"items\":[{}]}}", one()))),
        ("charset", search_route(200, "application/json; charset=utf-8", &few_json())),
        ("text-plain", search_route(200, "text/plain", &few_json())),
        ("no-type", search_route(200, "", &few_json())),
        ("bom", ok(format!("\u{feff}{}", few_json()))),
    ];
    for (name, route) in failing {
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site_with(route) },
                search("keyword", &[("t", "search"), ("q", "Some Show")]),
                Step::Site { site: site(&few()) },
                search("after", &[("t", "search"), ("q", "Some Show")]),
            ],
        });
    }
    // A group each: Prowlarr backs an indexer off after a failure.
    let variants: [(&'static str, &'static str, Value); 66] = [
        ("rls-null", "rls_name", Value::Null),
        ("rls-number", "rls_name", json!(42)),
        ("rls-spaces", "rls_name", json!("  Some.Show.S01E02.720p.HDTV-GRP  ")),
        ("rls-controls", "rls_name", json!("Show\u{7f}A\u{85}B\u{1f}C\u{9f}D S01E01")),
        ("group-null", "group_name", Value::Null),
        ("group-number", "group_name", json!(7)),
        ("cat-null", "cat", Value::Null),
        ("cat-upper", "cat", json!("SEASON")),
        ("cat-number", "cat", json!(2)),
        ("cat-empty", "cat", json!("")),
        ("size-text", "size", json!("1234")),
        ("size-neg", "size", json!(-5)),
        ("size-float", "size", json!(5.5)),
        ("size-null", "size", Value::Null),
        ("size-big", "size", json!(9_000_000_000_000_000_000u64)),
        ("seed-neg", "seed", json!(-3)),
        ("seed-text", "seed", json!("30")),
        ("seed-null", "seed", Value::Null),
        ("seed-float", "seed", json!(3.0)),
        ("leech-big", "leech", json!(3_000_000_000u64)),
        ("leech-sum", "leech", json!(2_147_483_640)),
        ("snatch-neg", "snatch", json!(-1)),
        ("snatch-null", "snatch", Value::Null),
        ("download-null", "download", Value::Null),
        ("download-relative", "download", json!("torrents.php?action=download&id=5101")),
        ("download-empty", "download", json!("")),
        ("files-null", "file_list", Value::Null),
        ("files-numbers", "file_list", json!([1, 2])),
        ("files-object", "file_list", json!({"a": "b"})),
        ("files-many", "file_list", json!(["a", "b", "c", "d", "e"])),
        ("files-null-item", "file_list", json!(["a", null])),
        ("id-text", "group_id", json!("5101")),
        ("id-big", "group_id", json!(4_000_000_000u64)),
        ("id-neg", "group_id", json!(-1)),
        ("id-null", "group_id", Value::Null),
        ("imdb-number", "imdb_id", json!(320_037)),
        ("imdb-eight", "imdb_id", json!("tt12345678")),
        ("imdb-plus", "imdb_id", json!("tt+320037")),
        ("imdb-wide", "imdb_id", json!("tt٣٢٠٠٣٧")),
        ("imdb-tail", "imdb_id", json!("tt0320037 ")),
        ("tvmaze-text", "tvmaze_id", json!("83")),
        ("tvmaze-float", "tvmaze_id", json!(83.5)),
        ("tvmaze-big", "tvmaze_id", json!(3_000_000_000u64)),
        ("utc-null", "rls_utc", Value::Null),
        ("utc-text", "rls_utc", json!("yesterday")),
        ("utc-iso", "rls_utc", json!("2026-11-10T12:34:56")),
        ("utc-z", "rls_utc", json!("2026-11-10T12:34:56Z")),
        ("utc-offset", "rls_utc", json!("2026-11-10 12:34:56 +01:00")),
        ("utc-date", "rls_utc", json!("2026-11-10")),
        ("utc-number", "rls_utc", json!(1_762_770_000)),
        ("utc-dst", "rls_utc", json!("2026-07-10 12:34:56")),
        ("utc-fraction", "rls_utc", json!("2026-11-10 12:34:56.789")),
        ("tags-text", "tags", json!("scene")),
        ("tags-numbers", "tags", json!([1])),
        ("tags-null-item", "tags", json!([null, "scene"])),
        ("extra-object", "extra", json!({"a": [1]})),
        ("missing", "seed", json!("__missing__")),
        ("rls-missing", "rls_name", json!("__missing__")),
        ("cat-missing", "cat", json!("__missing__")),
        ("utc-missing", "rls_utc", json!("__missing__")),
        ("files-missing", "file_list", json!("__missing__")),
        ("tags-missing", "tags", json!("__missing__")),
        ("download-missing", "download", json!("__missing__")),
        ("id-missing", "group_id", json!("__missing__")),
        ("keys-upper", "RLS_NAME", json!("__upper__")),
        ("key-twice", "rls_name", json!("__twice__")),
    ];
    for (case, field, value) in variants {
        let mut t = few();
        let mut body = None;
        if value == "__missing__" && case == "missing" {
            for k in ["seed", "leech", "size", "snatch", "imdb_id", "tvmaze_id", "group_name"] {
                t[0].as_object_mut().expect("torrent").remove(k);
            }
        } else if value == "__missing__" {
            t[0].as_object_mut().expect("torrent").remove(field);
        } else if value == "__upper__" {
            let upper: serde_json::Map<String, Value> =
                t[0].as_object().expect("torrent").iter().map(|(k, v)| (k.to_uppercase(), v.clone())).collect();
            t[0] = Value::Object(upper);
        } else if value == "__twice__" {
            let first = serde_json::to_string(&t[0]).expect("JSON");
            let twice = format!("{{\"rls_name\":\"First.Name.S01E01.720p.HDTV-GRP\",{}", &first[1..]);
            let rest: Vec<String> = t[1..].iter().map(|x| x.to_string()).collect();
            body = Some(format!(r#"{{"total_results":3,"items":[{twice},{}]}}"#, rest.join(",")));
        } else {
            t[0][field] = value;
        }
        let route = search_route(200, "application/json", &body.unwrap_or_else(|| answer(&t)));
        g.push(Group {
            name: case,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site_with(route) },
                search(case, &[("t", "search")]),
            ],
        });
    }
    g
}

/// The second phase, on the stepped clock: the back-off after each of the site's failures, the
/// answers during it, the search once it ran out.
fn clocked() -> Vec<Group> {
    let q = |case: &'static str| search(case, &[("t", "search"), ("q", "Some Show")]);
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
        group("c-401", failing(401, "application/json", r#"{"error":{"message":"Invalid API key"}}"#, None)),
        group("c-403", failing(403, "application/json", r#"{"error":{"message":"Access denied"}}"#, None)),
        group("c-429", failing(429, "application/json", r#"{"error":{"message":"Rate limit reached"}}"#, None)),
        group(
            "c-429-after",
            failing(429, "application/json", r#"{"error":{"message":"Rate limit reached"}}"#, Some("120")),
        ),
        group("c-503", failing(503, "application/json", r#"{"error":{"message":"Service unavailable"}}"#, None)),
        group("c-error-200", refused()),
    ]
}

/// What the recording shows of Prowlarr's Nebulance (goldens `native/nebulance.json` and
/// `native/nebulance-clock.json`): the rules dredgr's follows unless a difference is
/// declared.
#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::{Phase, digest};
    use super::KEY;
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
            "the model changed: `cargo xt compare native nebulance`"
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

    /// Each request's query after `api.php?action=search&age=%3E0`, before `&api_key=<key>`.
    fn queries(s: &Value) -> Vec<String> {
        s["upstream"]
            .as_array()
            .expect("upstream")
            .iter()
            .map(|u| {
                assert_eq!(u["method"], "GET");
                let rest = u["uri"]
                    .as_str()
                    .and_then(|x| x.strip_prefix("/api.php?action=search&age=%3E0"))
                    .expect("the API's path");
                let (query, tail) = rest.split_once(&format!("&api_key={KEY}")).expect("the key");
                format!("{query}|{tail}")
            })
            .collect()
    }

    fn titles(s: &Value) -> Vec<String> {
        s["items"]
            .as_array()
            .map(|i| i.iter().map(|x| x["title"].as_str().unwrap_or("").to_string()).collect())
            .unwrap_or_default()
    }

    /// The queries: no categories; the TVmaze id before the IMDb id; a daily show's date as
    /// `release`, its term as `name`; a season without a term or id, a term of two characters,
    /// movies and ids the caps lack ask nothing; `per_page` the limit (100 without), `page` the
    /// offset over it.
    #[test]
    fn nebulance_asks_prowlarrs_queries() {
        let doc = golden(Phase::Cases);
        let want: &[(&str, &str, &[&str])] = &[
            ("modes-a", "rss", &["|&per_page=100"]),
            ("modes-a", "keyword", &["&release=Some+Show|&per_page=100"]),
            ("modes-a", "short", &[]),
            ("modes-a", "short-wide", &[]),
            ("modes-b", "movie-q", &[]),
            ("modes-b", "music", &[]),
            ("modes-c", "tv-season-ep", &["&release=Some+Show&season=1&episode=2|&per_page=100"]),
            ("modes-c", "tv-ep-text", &["&release=Some+Show&season=1|&per_page=100"]),
            ("modes-c", "tv-season-only", &[]),
            ("modes-d", "tv-daily", &["&release=2024.11.05&name=Some+Show|&per_page=100"]),
            ("modes-d", "tv-daily-imdb", &["&imdb=tt0320037&release=2024.11.05|&per_page=100"]),
            ("modes-d", "tv-daily-short", &[]),
            ("modes-e", "tv-tvmaze-imdb", &["&tvmaze=83&release=Some+Show|&per_page=100"]),
            ("modes-e", "tv-tvmaze-0", &["&imdb=tt0320037|&per_page=100"]),
            ("modes-e", "tv-tvdb", &[]),
            ("cats-a", "tv-hd", &["|&per_page=100"]),
            ("cats-b", "custom", &[]),
            ("paging", "limit-offset", &["&release=Some+Show|&per_page=20&page=2"]),
            ("paging", "offset-only", &["&release=Some+Show|&per_page=100"]),
            ("paging", "limit-0", &["&release=Some+Show|&per_page=0"]),
            ("paging", "offset-small", &["&release=Some+Show|&per_page=100&page=0"]),
        ];
        for (g, case, expected) in want {
            assert_eq!(
                queries(step(&doc, g, "search", Some(case))),
                expected.iter().map(|c| c.to_string()).collect::<Vec<_>>(),
                "{g} {case}"
            );
        }
        let spaced =
            step(&doc, "key-spaces", "search", Some("rss"))["upstream"][0]["uri"].as_str().expect("uri").to_string();
        assert!(spaced.contains(&format!("&api_key=+{KEY}+&")), "the key as given: {spaced}");
        let grab = &step(&doc, "rows", "grab", None)["upstream"][0];
        assert_eq!(
            (grab["uri"].as_str(), grab["headers"].as_array().map(Vec::len)),
            (
                Some(
                    format!("/torrents.php?action=download&id=5101&authkey=dredgr-auth-fake&torrent_pass={KEY}")
                        .as_str()
                ),
                Some(0)
            ),
            "files fetched as linked, with no header of the tracker's"
        );
    }

    /// Rows: the site's order, no term filter; the category from the release name; requested
    /// categories filtered; a total of 0 is no releases; which values fail the search.
    #[test]
    fn nebulance_reads_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let rss = step(&doc, "rows", "search", Some("rss"));
        assert_eq!(titles(rss).len(), 18);
        let cats: Vec<&str> =
            rss["items"].as_array().expect("items").iter().map(|i| i["category"].as_str().unwrap_or("")).collect();
        assert_eq!(
            cats,
            [
                "5040", "5045", "5030", "5000", "5040", "5030", "5030", "5030", "5000", "5030", "5000", "5040", "5030",
                "5040", "5000", "5040", "5030", "5040"
            ]
        );
        assert_eq!(
            (rss["items"][0]["pubDate"].as_str(), rss["items"][1]["attr:minimumseedtime"].as_str()),
            (Some("Tue, 10 Nov 2026 13:34:56 +0100"), Some("432000"))
        );
        assert_eq!(titles(step(&doc, "filter", "search", Some("none"))).len(), 18);
        for (g, case, n) in [
            ("cats-a", "tv-hd", 6),
            ("cats-a", "tv-sd-uhd", 8),
            ("total-zero", "keyword", 0),
            ("total-more", "keyword", 1),
            ("trailing-comma", "keyword", 1),
            ("object", "keyword", 0),
        ] {
            assert_eq!(titles(step(&doc, g, "search", Some(case))).len(), n, "{g} {case}");
        }
        for case in
            ["rls-null", "cat-null", "files-null", "utc-null", "imdb-wide", "seed-float", "leech-big", "tags-text"]
        {
            assert_eq!(step(&doc, case, "search", Some(case))["status"], 429, "{case}");
        }
        assert_eq!(step(&doc, "download-relative", "search", Some("download-relative"))["status"], 500);
    }

    /// Failures: asked once (5xx three times); every failure the generic ladder, 429 an hour
    /// without `Retry-After`; the site's error object fails, a text in its place too.
    #[test]
    fn nebulance_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, asks) in [
            ("e401", 1),
            ("e500", 3),
            ("e503", 3),
            ("e404", 1),
            ("error-200", 1),
            ("error-200-text", 1),
            ("error-200-empty", 1),
            ("comment", 1),
            ("bom", 1),
            ("list", 1),
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), s["upstream"].as_array().map(Vec::len)), (Some(429), Some(asks)), "{g}");
        }
        for g in ["text-plain", "no-type", "error-200-null", "result-text"] {
            assert_eq!(step(&doc, g, "search", Some("keyword"))["status"], 200, "{g}");
        }
        let clock = golden(Phase::Clocked);
        for (g, backoff, asks) in [
            ("c-401", 60, 1),
            ("c-403", 60, 1),
            ("c-429", 3600, 1),
            ("c-429-after", 300, 1),
            ("c-503", 60, 3),
            ("c-error-200", 60, 1),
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
