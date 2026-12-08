//! M-Team - TP: the model of its API and the case table. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/MTeamTp.cs` speaks it: no login; the API at another host than the site,
//! `https://api.<the address past its first dot>` ([`super::api_of`]); every search is `POST
//! /api/torrent/search` with the API key in an `x-api-key` header, a fixed browser user agent and a
//! JSON body (`mode` normal or adult, `categories`, `discount`, `imdb`, `keyword`, `pageNumber`,
//! `pageSize`); a basic search asks twice, the normal torrents and the adult ones. The answer
//! `{"code", "message", "data": {"data": [..]}}` read by System.Text.Json, every count and id a
//! string; a message other than `SUCCESS` with no torrents a failure. A grab is a `POST
//! /api/torrent/genDlToken?id=<id>` whose answer's `data` is the file's address, then that file. No
//! account and no public API page here: the answer's shape (strings for numbers, `status` holding
//! the counts and the date, `code` and `message` beside `data`) is assumed from Prowlarr's classes
//! and the API's public clients' descriptions; the recording shows only what Prowlarr does with it.
//!
//! The API key is fake.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "mteamtp",
    implementation: "MTeamTp",
    groups,
    clocked,
    request_headers: &["user-agent"],
    preset: None,
    api_host: true,
};

pub(super) const KEY: &str = "dredgr-apikey-fake-0000-0002";

pub(super) const SEARCH: &str = "api/torrent/search";
pub(super) const TOKEN: &str = "api/torrent/genDlToken";
pub(super) const FILE: &str = "api/rss/dlv2";

/// What tells an adult search's body from a normal one's (its `mode`).
const ADULT: &str = "dult";

pub(super) fn creds(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("apiKey", json!(KEY))];
    s.extend(extra.iter().cloned());
    s
}

/// A torrent as the API sends it: every field of Prowlarr's `MTeamTpApiTorrent` and its
/// `status`, and others it does not read (a creation date outside `status` unlike the one in
/// it, the IMDb link, labels).
pub(super) fn torrent(id: u32, name: &str, cat: &str, created: &str) -> Value {
    json!({
        "id": id.to_string(), "createdDate": "2020-01-01 00:00:00", "lastModifiedDate": created, "name": name,
        "smallDescr": format!("小描述 {id} | Some description"), "imdb": "https://www.imdb.com/title/tt0111161/", "imdbRating": "9.3",
        "douban": "", "doubanRating": null, "category": cat, "source": "1", "medium": "1", "standard": "1", "videoCodec": "1", "audioCodec": "1",
        "team": "9", "numfiles": "3", "size": (2_147_483_648u64 + u64::from(id)).to_string(), "labels": "0", "labelsNew": ["中字"],
        "anonymous": true, "infoHash": null,
        "status": {
            "id": id.to_string(), "createdDate": created, "lastModifiedDate": created, "pickType": "normal", "toppingLevel": "0",
            "discount": "NORMAL", "discountEndTime": null, "timesCompleted": "140", "comments": "0", "views": "0", "hits": "0",
            "seeders": "25", "leechers": "4", "banned": false, "visible": true,
        },
        "collection": false, "inRss": false, "imageList": [],
    })
}

/// The normal torrents of the `rows` group, in the site's order (not by date): every category
/// of Prowlarr's map but the adult ones, one it lacks, every discount, names with spaces of
/// every kind, two torrents of one date.
pub(super) fn torrents() -> Vec<Value> {
    let rows: &[(&str, &str, &str)] = &[
        ("Some.Film.2024.1080p.BluRay.x264-GRP", "419", "2026-11-10 12:34:56"),
        ("Some.Film.2024.480p.DVDRip-GRP", "401", "2026-11-12 08:00:00"),
        ("Some.Film.2024.DVD9-GRP", "420", "2026-11-01 00:00:00"),
        ("Some.Film.2024.2160p.UHD.BluRay-GRP", "421", "2026-11-10 12:34:56"),
        ("Some.Film.2024.1080p.Remux-GRP", "439", "2026-11-05 10:00:00"),
        ("Some.Show.S01E02.720p.HDTV-GRP", "402", "2026-11-06 11:00:00"),
        ("Some.Show.S01.SD-GRP", "403", "2026-11-07 12:00:00"),
        ("Some.Show.S01.BD-GRP", "438", "2026-11-08 13:00:00"),
        ("Some.Show.S01.DVD-GRP", "435", "2026-11-09 14:00:00"),
        ("紀錄片 Documentary 2024", "404", "2026-11-03 15:00:00"),
        ("Some Album 2024 FLAC", "434", "2026-11-04 16:00:00"),
        ("Some Concert 2024 MV", "406", "2026-11-02 17:00:00"),
        ("Some Game PC", "423", "2026-11-11 18:00:00"),
        ("Some Game Switch", "448", "2026-11-11 19:00:00"),
        ("Some Anime S01", "405", "2026-11-11 20:00:00"),
        ("Some Anime BD", "453", "2026-11-11 21:00:00"),
        ("Some Sport 2024", "407", "2026-11-11 22:00:00"),
        ("Some Ebook", "427", "2026-11-11 23:00:00"),
        ("Some Software", "422", "2026-11-12 00:00:00"),
        ("Some Audiobook", "442", "2026-11-12 01:00:00"),
        ("教育影片 Lecture", "451", "2026-11-12 02:00:00"),
        ("Misc Thing", "409", "2026-11-12 03:00:00"),
        ("Unknown Category Thing", "999", "2026-11-12 04:00:00"),
        ("  Spaced\tName\nWith\r\nBreaks\u{3000}Ideographic\u{a0}No-break\u{2003}Em  ", "419", "2026-11-12 05:00:00"),
        ("Café & <Spécial> \"Quoted\" 2024 1080p", "419", "2026-11-12 06:00:00"),
        ("\u{1f}Trim\u{85}Next\u{1c}", "419", "2026-11-12 07:00:00"),
    ];
    let mut t: Vec<Value> =
        rows.iter().enumerate().map(|(i, (name, cat, date))| torrent(5101 + i as u32, name, cat, date)).collect();
    // Every discount Prowlarr reads, in other cases, one it does not know.
    for (i, d) in
        ["FREE", "_2X_FREE", "PERCENT_50", "_2X_PERCENT_50", "PERCENT_70", "_2X", "free", "_2x_free", "PERCENT_30", ""]
            .iter()
            .enumerate()
    {
        t[1 + i]["status"]["discount"] = json!(d);
    }
    t[11]["status"]["seeders"] = json!("0");
    t[11]["status"]["leechers"] = json!("0");
    t[11]["status"]["timesCompleted"] = json!("0");
    t[11]["size"] = json!("0");
    t[11]["numfiles"] = json!("0");
    t[12]["smallDescr"] = json!("");
    t[13]["smallDescr"] = Value::Null;
    t
}

/// The adult torrents the `rows` group serves to an adult search: every adult category of
/// Prowlarr's map.
pub(super) fn adult() -> Vec<Value> {
    ["410", "424", "437", "431", "429", "430", "426", "432", "436", "440", "425", "433", "411", "412", "413"]
        .iter()
        .enumerate()
        .map(|(i, cat)| {
            torrent(
                6101 + i as u32,
                &format!("Adult.Thing.{i:02}.1080p"),
                cat,
                &format!("2026-11-{:02} 09:30:00", 1 + i),
            )
        })
        .collect()
}

pub(super) fn answer(torrents: &[Value]) -> String {
    json!({"code": "0", "message": "SUCCESS", "data": {"pageNumber": "1", "pageSize": "100", "total": torrents.len().to_string(), "totalPages": "1", "data": torrents}}).to_string()
}

/// The route of every normal search (every search, when `adult` is none) answered `status`
/// with `body`.
pub(super) fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "POST", "path": SEARCH, "status": status, "content_type": content_type, "body": body})
}

fn adult_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "POST", "path": SEARCH, "body_has": ADULT, "status": status, "content_type": content_type, "body": body})
}

pub(super) fn token_answer() -> String {
    json!({"code": "0", "message": "SUCCESS", "data": format!("{{API}}{FILE}?sign=dredgr-sign-fake&t=1&tid=5101&uid=1")}).to_string()
}

/// A site: its token and file routes, then `searches` (the adult route first where there is
/// one: the mock takes the first route that fits).
pub(super) fn site_with(searches: &[Value]) -> Value {
    let token = json!({"method": "POST", "path": TOKEN, "status": 200, "content_type": "application/json", "body": token_answer()});
    let file = json!({"method": "GET", "path": FILE, "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT});
    let mut routes = vec![token, file];
    routes.extend(searches.iter().cloned());
    json!({"kind": "json", "total": 0, "routes": routes})
}

pub(super) fn site(normal: &[Value], adult: &[Value]) -> Value {
    site_with(&[
        adult_route(200, "application/json", &answer(adult)),
        search_route(200, "application/json", &answer(normal)),
    ])
}

fn refused() -> Value {
    site_with(&[search_route(
        200,
        "application/json",
        r#"{"code":"1","message":"key無效 Invalid API key","data":null}"#,
    )])
}

fn few() -> Vec<Value> {
    torrents()[..3].to_vec()
}

fn few_adult() -> Vec<Value> {
    adult()[..1].to_vec()
}

fn served() -> Value {
    site(&few(), &few_adult())
}

/// Sets the value at `path` (`status.seeders`) in `v`, or removes it for `None`.
fn set_at(v: &mut Value, path: &str, value: Option<Value>) {
    let (parent, key) = match path.rsplit_once('.') {
        Some((p, k)) => (p.split('.').fold(&mut *v, |acc, part| &mut acc[part]), k),
        None => (&mut *v, path),
    };
    let o = parent.as_object_mut().expect("an object");
    match value {
        Some(x) => {
            o.insert(key.to_string(), x);
        }
        None => {
            o.remove(key);
        }
    }
}

fn groups() -> Vec<Group> {
    let mut g = vec![
        // Split so they run at once: Prowlarr waits 5 s between requests.
        Group {
            name: "modes-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: served() },
                Step::Add { force: false },
                Step::Caps,
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "Some Film")]),
                search("q-special", &[("t", "search"), ("q", "Café & co +1 \"quoted\" a’b–c 100%")]),
                search("spaces", &[("t", "search"), ("q", "  lead  and   trail  ")]),
                search("wide", &[("t", "search"), ("q", "日本 映画")]),
            ],
        },
        Group {
            name: "modes-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: served() },
                Step::Add { force: false },
                search("movie-rss", &[("t", "movie")]),
                search("movie-q", &[("t", "movie"), ("q", "Some Film")]),
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt0111161")]),
                search("movie-imdb-q", &[("t", "movie"), ("imdbid", "111161"), ("q", "Some Film")]),
                search("music", &[("t", "music"), ("q", "Some Album")]),
                search("book", &[("t", "book"), ("q", "Some Book")]),
            ],
        },
        Group {
            name: "modes-c",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: served() },
                Step::Add { force: false },
                search("tv-rss", &[("t", "tvsearch")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "Some Show")]),
                search("tv-season", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1")]),
                search("tv-season-ep", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
                search("tv-ep-only", &[("t", "tvsearch"), ("q", "Some Show"), ("ep", "2")]),
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt0320037"), ("season", "1"), ("ep", "2")]),
            ],
        },
        Group {
            name: "modes-d",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: served() },
                Step::Add { force: false },
                search("tv-daily", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "2024"), ("ep", "11/05")]),
                search("tv-season-only", &[("t", "tvsearch"), ("season", "3")]),
                search("tv-tvdb", &[("t", "tvsearch"), ("tvdbid", "71998"), ("q", "Some Show")]),
                search("tv-imdb-bare", &[("t", "tvsearch"), ("imdbid", "320037")]),
                search("movie-tmdb", &[("t", "movie"), ("tmdbid", "278")]),
            ],
        },
        Group {
            name: "cats-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&torrents(), &adult()) },
                Step::Add { force: false },
                search("movies", &[("t", "search"), ("cat", "2000")]),
                search("movies-hd", &[("t", "search"), ("cat", "2040")]),
                search("xxx", &[("t", "search"), ("cat", "6000")]),
                search("mixed", &[("t", "search"), ("cat", "2040,6000")]),
            ],
        },
        Group {
            name: "cats-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&torrents(), &adult()) },
                Step::Add { force: false },
                search("movie-xxx", &[("t", "movie"), ("cat", "6000")]),
                search("tv-anime", &[("t", "tvsearch"), ("cat", "5070")]),
                search("custom", &[("t", "search"), ("cat", "100419")]),
                search("unmapped", &[("t", "search"), ("cat", "7010")]),
                search("movie-mixed", &[("t", "movie"), ("cat", "2040,6000")]),
            ],
        },
        // Prowlarr always asks page 1 of 100.
        Group {
            name: "paging",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: served() },
                Step::Add { force: false },
                search("limit-offset", &[("t", "movie"), ("q", "Some Film"), ("limit", "20"), ("offset", "40")]),
                search("offset-only", &[("t", "movie"), ("q", "Some Film"), ("offset", "100")]),
                search("limit-small", &[("t", "movie"), ("q", "Some Film"), ("limit", "2")]),
                search("limit-big", &[("t", "movie"), ("limit", "500")]),
            ],
        },
        Group {
            name: "rows",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&torrents(), &adult()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                Step::Grab { item: 2 },
                search("movie", &[("t", "movie")]),
            ],
        },
        Group {
            name: "filter",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&torrents(), &adult()) },
                Step::Add { force: false },
                search("none", &[("t", "movie"), ("q", "zzz")]),
                search("tv", &[("t", "tvsearch"), ("q", "zzz"), ("season", "1")]),
            ],
        },
        Group {
            name: "freeleech",
            settings: creds(&[("freeleechOnly", json!(true))]),
            steps: vec![
                Step::Site { site: site(&torrents(), &adult()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("movie", &[("t", "movie"), ("q", "Some Film")]),
            ],
        },
        Group {
            name: "key-spaces",
            settings: vec![("apiKey", json!(format!(" {KEY} ")))],
            steps: vec![
                Step::Site { site: served() },
                Step::Add { force: false },
                search("rss", &[("t", "movie")]),
                Step::Grab { item: 0 },
            ],
        },
        // Prowlarr's test refuses a header that is not ASCII; then saved anyway.
        Group {
            name: "key-wide",
            settings: vec![("apiKey", json!("dredgr-apikey-fake-é&=+ 1"))],
            steps: vec![
                Step::Site { site: served() },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("rss", &[("t", "movie")]),
            ],
        },
        Group {
            name: "test-fails",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: refused() },
                Step::Add { force: false },
                Step::Site { site: served() },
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
            steps: vec![Step::Site { site: site(&[], &[]) }, Step::Add { force: false }],
        },
        Group {
            name: "add-adult-only",
            settings: creds(&[]),
            steps: vec![Step::Site { site: site(&[], &few_adult()) }, Step::Add { force: false }],
        },
        Group {
            name: "key-revoked",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: served() },
                Step::Add { force: false },
                Step::Site { site: refused() },
                search("after", &[("t", "movie"), ("q", "Some Film")]),
                Step::Test,
            ],
        },
    ];
    for (name, settings, force) in [
        ("add-none", Vec::new(), false),
        ("add-blank", vec![("apiKey", json!("  "))], false),
        ("add-none-force", Vec::new(), true),
    ] {
        g.push(Group { name, settings, steps: vec![Step::Site { site: served() }, Step::Add { force }] });
    }
    // The token or the file answered otherwise; a search after it: whether the grab backed the
    // indexer off.
    let ok_token = |body: &str| json!({"status": 200, "content_type": "application/json", "body": body});
    let grabs: [(&'static str, &'static str, Value); 17] = [
        ("token-html", TOKEN, json!({"status": 200, "content_type": "text/html", "body": "<html>login</html>"})),
        ("token-error", TOKEN, ok_token(r#"{"code":"1","message":"Invalid API key","data":null}"#)),
        ("token-empty", TOKEN, ok_token(r#"{"code":"0","message":"SUCCESS","data":""}"#)),
        ("token-spaces", TOKEN, ok_token(r#"{"code":"0","message":"SUCCESS","data":"   "}"#)),
        ("token-number", TOKEN, ok_token(r#"{"code":"0","message":"SUCCESS","data":5101}"#)),
        ("token-object", TOKEN, ok_token(r#"{"code":"0","message":"SUCCESS","data":{"url":"x"}}"#)),
        ("token-relative", TOKEN, ok_token(&format!(r#"{{"code":"0","message":"SUCCESS","data":"{FILE}?tid=5101"}}"#))),
        (
            "token-401",
            TOKEN,
            json!({"status": 401, "content_type": "application/json", "body": r#"{"code":"401","message":"Unauthorized","data":null}"#}),
        ),
        ("token-500", TOKEN, json!({"status": 500, "content_type": "text/html", "body": "<html>Error</html>"})),
        (
            "token-upper",
            TOKEN,
            ok_token(&format!(r#"{{"CODE":"0","MESSAGE":"SUCCESS","DATA":"{{API}}{FILE}?tid=5101"}}"#)),
        ),
        ("file-403", FILE, json!({"status": 403, "content_type": "text/html", "body": "<html>Forbidden</html>"})),
        ("file-404", FILE, json!({"status": 404, "content_type": "text/html", "body": "<html>Not found</html>"})),
        ("file-500", FILE, json!({"status": 500, "content_type": "text/html", "body": "<html>Error</html>"})),
        (
            "file-html",
            FILE,
            json!({"status": 200, "content_type": "text/html; charset=utf-8", "body": "<html>login</html>"}),
        ),
        ("file-bad", FILE, json!({"status": 200, "content_type": "application/x-bittorrent", "body": BAD_TORRENT})),
        (
            "file-magnet",
            FILE,
            json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "magnet:?xt=urn:btih:0000000000000000000000000000000000000066&dn=x"]], "body": ""}),
        ),
        (
            "file-redirect",
            FILE,
            json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "{API}files/moved.torrent"]], "body": ""}),
        ),
    ];
    for (name, path, route) in grabs {
        let mut s = served();
        let routes = s["routes"].as_array_mut().expect("routes");
        let mut r = route.clone();
        r["path"] = json!(path);
        r["method"] = json!(if path == TOKEN { "POST" } else { "GET" });
        routes[usize::from(path != TOKEN)] = r;
        if name == "file-redirect" {
            routes.push(json!({"path": "files/moved.torrent", "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
        }
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: s },
                Step::Add { force: false },
                search("movie", &[("t", "movie")]),
                Step::Grab { item: 0 },
                search("after", &[("t", "movie"), ("q", "Some Film")]),
            ],
        });
    }
    // A search answered otherwise, after an add on a working site; a search after it: whether
    // the failure backed the indexer off.
    let ok = |body: String| search_route(200, "application/json", &body);
    let few_json = || answer(&few());
    let one = || serde_json::to_string(&few()[0]).expect("JSON");
    let failing: [(&'static str, Value); 38] = [
        ("e400", search_route(400, "application/json", r#"{"code":"400","message":"Bad request","data":null}"#)),
        ("e401", search_route(401, "application/json", r#"{"code":"401","message":"Unauthorized","data":null}"#)),
        ("e403", search_route(403, "application/json", r#"{"code":"403","message":"Forbidden","data":null}"#)),
        ("e403-html", search_route(403, "text/html", "<html>Forbidden</html>")),
        ("e404", search_route(404, "text/html", "<html>Not found</html>")),
        ("e429", search_route(429, "application/json", r#"{"code":"429","message":"Too many requests","data":null}"#)),
        ("e500", search_route(500, "text/html", "<html>Server Error</html>")),
        (
            "e503",
            search_route(503, "application/json", r#"{"code":"503","message":"Service unavailable","data":null}"#),
        ),
        ("html", search_route(200, "text/html; charset=utf-8", "<html>blocked</html>")),
        ("text-plain", search_route(200, "text/plain", &few_json())),
        ("no-type", search_route(200, "", &few_json())),
        ("charset", search_route(200, "application/json; charset=utf-8", &few_json())),
        ("type-upper", search_route(200, "Application/JSON", &few_json())),
        ("type-problem", search_route(200, "application/problem+json", &few_json())),
        ("notjson", ok("{\"code\":\"0\", ".into())),
        ("message-error", ok(r#"{"code":"1","message":"Invalid API key","data":null}"#.into())),
        ("message-success-lower", ok(r#"{"code":"0","message":"success","data":null}"#.into())),
        ("message-empty", ok(r#"{"code":"1","message":"","data":null}"#.into())),
        ("message-spaces", ok(r#"{"code":"1","message":"  ","data":null}"#.into())),
        ("message-number", ok(r#"{"code":"1","message":7,"data":null}"#.into())),
        ("message-none", ok(r#"{"code":"1","data":null}"#.into())),
        ("message-error-rows", ok(format!(r#"{{"code":"1","message":"Partial","data":{{"data":[{}]}}}}"#, one()))),
        ("message-error-empty-rows", ok(r#"{"code":"1","message":"Partial","data":{"data":[]}}"#.into())),
        ("data-data-null", ok(r#"{"code":"0","message":"SUCCESS","data":{"data":null}}"#.into())),
        ("data-error-inner", ok(r#"{"code":"1","message":"Bad","data":{"total":"0"}}"#.into())),
        ("data-list", ok(format!(r#"{{"code":"0","message":"SUCCESS","data":[{}]}}"#, one()))),
        ("data-data-object", ok(format!(r#"{{"code":"0","message":"SUCCESS","data":{{"data":{{"a":{}}}}}}}"#, one()))),
        ("object", ok("{}".into())),
        ("list", ok("[]".into())),
        ("empty-body", ok(String::new())),
        ("null", ok("null".into())),
        ("total-zero", ok(format!(r#"{{"code":"0","message":"SUCCESS","data":{{"total":"0","data":[{}]}}}}"#, one()))),
        ("trailing-comma", ok(format!(r#"{{"code":"0","message":"SUCCESS","data":{{"data":[{},],}},}}"#, one()))),
        (
            "comment",
            ok(format!("{{\"code\":\"0\", /* c */ \"message\":\"SUCCESS\",\"data\":{{\"data\":[{}]}}}}", one())),
        ),
        ("bom", ok(format!("\u{feff}{}", few_json()))),
        ("keys-upper-top", ok(format!(r#"{{"CODE":"0","MESSAGE":"SUCCESS","DATA":{{"DATA":[{}]}}}}"#, one()))),
        ("code-error-success", ok(format!(r#"{{"code":"1","message":"SUCCESS","data":{{"data":[{}]}}}}"#, one()))),
        ("utf16-escape", ok(few_json().replace("Some.Film", "\\u0053ome.Film"))),
    ];
    for (name, route) in failing {
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: served() },
                Step::Add { force: false },
                Step::Site { site: site_with(&[route]) },
                search("keyword", &[("t", "movie"), ("q", "Some Film")]),
                Step::Site { site: served() },
                search("after", &[("t", "movie"), ("q", "Some Film")]),
            ],
        });
    }
    // A basic search of normal and adult categories (two requests) whose one request fails: the
    // adult one, the normal one.
    for (name, routes) in [
        (
            "adult-fails",
            vec![
                adult_route(500, "text/html", "<html>Server Error</html>"),
                search_route(200, "application/json", &answer(&few())),
            ],
        ),
        (
            "normal-fails",
            vec![
                adult_route(200, "application/json", &answer(&few_adult())),
                search_route(500, "text/html", "<html>Server Error</html>"),
            ],
        ),
        (
            "adult-error",
            vec![
                adult_route(200, "application/json", r#"{"code":"1","message":"No adult access","data":null}"#),
                search_route(200, "application/json", &answer(&few())),
            ],
        ),
    ] {
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: served() },
                Step::Add { force: false },
                Step::Site { site: site_with(&routes) },
                search("basic", &[("t", "search"), ("q", "Some Film"), ("cat", "2040,6000")]),
            ],
        });
    }
    // Torrent 5101 (the first) in other shapes, each in a group of its own (a failure backs the
    // indexer off), with two others after it: which fail the search, which are read and how.
    let variants: [(&'static str, &'static str, Option<Value>); 64] = [
        ("id-number", "id", Some(json!(5101))),
        ("id-padded", "id", Some(json!("05101"))),
        ("id-spaces", "id", Some(json!(" 5101 "))),
        ("id-plus", "id", Some(json!("+5101"))),
        ("id-neg", "id", Some(json!("-5"))),
        ("id-big", "id", Some(json!("3000000000"))),
        ("id-float", "id", Some(json!("5101.0"))),
        ("id-text", "id", Some(json!("abc"))),
        ("id-null", "id", Some(Value::Null)),
        ("id-missing", "id", None),
        ("name-null", "name", Some(Value::Null)),
        ("name-number", "name", Some(json!(42))),
        ("name-empty", "name", Some(json!(""))),
        ("name-blank", "name", Some(json!(" \t "))),
        ("name-missing", "name", None),
        ("descr-number", "smallDescr", Some(json!(5))),
        ("descr-missing", "smallDescr", None),
        ("descr-html", "smallDescr", Some(json!("<b>Bold</b> &amp; \"quoted\"\nline"))),
        ("cat-null", "category", Some(Value::Null)),
        ("cat-number", "category", Some(json!(419))),
        ("cat-padded", "category", Some(json!("0419"))),
        ("cat-empty", "category", Some(json!(""))),
        ("cat-missing", "category", None),
        ("files-null", "numfiles", Some(Value::Null)),
        ("files-number", "numfiles", Some(json!(3))),
        ("files-neg", "numfiles", Some(json!("-1"))),
        ("files-big", "numfiles", Some(json!("3000000000"))),
        ("files-missing", "numfiles", None),
        ("size-number", "size", Some(json!(1234))),
        ("size-neg", "size", Some(json!("-5"))),
        ("size-float", "size", Some(json!("1.5"))),
        ("size-big", "size", Some(json!("9300000000000000000"))),
        ("size-spaces", "size", Some(json!(" 1234 "))),
        ("size-null", "size", Some(Value::Null)),
        ("status-null", "status", Some(Value::Null)),
        ("status-missing", "status", None),
        ("discount-null", "status.discount", Some(Value::Null)),
        ("discount-missing", "status.discount", None),
        ("discount-spaces", "status.discount", Some(json!(" FREE "))),
        ("times-null", "status.timesCompleted", Some(Value::Null)),
        ("times-neg", "status.timesCompleted", Some(json!("-1"))),
        ("times-number", "status.timesCompleted", Some(json!(140))),
        ("seeders-null", "status.seeders", Some(Value::Null)),
        ("seeders-neg", "status.seeders", Some(json!("-3"))),
        ("seeders-number", "status.seeders", Some(json!(25))),
        ("seeders-big", "status.seeders", Some(json!("3000000000"))),
        ("leechers-null", "status.leechers", Some(Value::Null)),
        ("leechers-sum", "status.leechers", Some(json!("2147483640"))),
        ("leechers-missing", "status.leechers", None),
        ("date-null", "status.createdDate", Some(Value::Null)),
        ("date-missing", "status.createdDate", None),
        ("date-iso", "status.createdDate", Some(json!("2026-11-10T12:34:56"))),
        ("date-z", "status.createdDate", Some(json!("2026-11-10T12:34:56Z"))),
        ("date-fraction", "status.createdDate", Some(json!("2026-11-10 12:34:56.789"))),
        ("date-short", "status.createdDate", Some(json!("2026-11-10"))),
        ("date-digits", "status.createdDate", Some(json!("2026-1-5 1:02:03"))),
        ("date-spaces", "status.createdDate", Some(json!(" 2026-11-10 12:34:56 "))),
        ("date-text", "status.createdDate", Some(json!("yesterday"))),
        ("date-number", "status.createdDate", Some(json!(1_762_770_000))),
        ("date-offset", "status.createdDate", Some(json!("2026-11-10 12:34:56 +01:00"))),
        ("extra-object", "extra", Some(json!({"a": [1]}))),
        ("keys-upper", "", Some(json!("__upper__"))),
        ("key-twice", "name", Some(json!("__twice__"))),
        ("status-keys-upper", "status", Some(json!("__upper__"))),
    ];
    for (case, field, value) in variants {
        let mut t = few();
        let mut body = None;
        match value {
            Some(v) if v == "__upper__" => {
                let upper = |o: &Value| {
                    Value::Object(
                        o.as_object().expect("object").iter().map(|(k, v)| (k.to_uppercase(), v.clone())).collect(),
                    )
                };
                if field.is_empty() {
                    t[0] = upper(&t[0]);
                } else {
                    t[0][field] = upper(&t[0][field]);
                }
            }
            Some(v) if v == "__twice__" => {
                let first = serde_json::to_string(&t[0]).expect("JSON");
                let twice = format!("{{\"name\":\"First.Name.2024.720p-GRP\",{}", &first[1..]);
                let rest: Vec<String> = t[1..].iter().map(Value::to_string).collect();
                body = Some(format!(
                    r#"{{"code":"0","message":"SUCCESS","data":{{"data":[{twice},{}]}}}}"#,
                    rest.join(",")
                ));
            }
            v => set_at(&mut t[0], field, v),
        }
        let route = search_route(200, "application/json", &body.unwrap_or_else(|| answer(&t)));
        g.push(Group {
            name: case,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: served() },
                Step::Add { force: false },
                Step::Site { site: site_with(&[route]) },
                search(case, &[("t", "movie")]),
            ],
        });
    }
    g
}

/// The second phase, on the stepped clock: the back-off after each of the site's failures, the
/// answers during it, the search once it ran out.
fn clocked() -> Vec<Group> {
    let q = |case: &'static str| search(case, &[("t", "tvsearch"), ("q", "Some Show")]);
    let failing = |status: u16, content_type: &str, body: &str, retry_after: Option<&str>| {
        let mut r = search_route(status, content_type, body);
        if let Some(after) = retry_after {
            r["headers"] = json!([["Retry-After", after]]);
        }
        site_with(&[r])
    };
    let group = |name: &'static str, failing: Value| Group {
        name,
        settings: creds(&[]),
        steps: vec![
            Step::Site { site: served() },
            Step::Add { force: false },
            q("first"),
            Step::Site { site: failing },
            q("limited"),
            q("held"),
            Step::Caps,
            Step::Grab { item: 0 },
            Step::Site { site: served() },
            Step::Past,
            q("after"),
        ],
    };
    vec![
        group(
            "c-401",
            failing(401, "application/json", r#"{"code":"401","message":"Unauthorized","data":null}"#, None),
        ),
        group("c-403", failing(403, "application/json", r#"{"code":"403","message":"Forbidden","data":null}"#, None)),
        group(
            "c-429",
            failing(429, "application/json", r#"{"code":"429","message":"Too many requests","data":null}"#, None),
        ),
        group(
            "c-429-after",
            failing(
                429,
                "application/json",
                r#"{"code":"429","message":"Too many requests","data":null}"#,
                Some("120"),
            ),
        ),
        group(
            "c-503",
            failing(503, "application/json", r#"{"code":"503","message":"Service unavailable","data":null}"#, None),
        ),
        group("c-message", refused()),
    ]
}

/// What the recording shows of Prowlarr's M-Team - TP (goldens `native/mteamtp.json` and
/// `native/mteamtp-clock.json`): the rules dredgr's is to follow unless a difference
/// is declared.
#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::super::{Phase, digest};
    use super::{FILE, KEY, SEARCH, TOKEN};
    use crate::rig;

    const AGENT: &str =
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/87.0.4280.88 Safari/537.35";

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
            "the model changed: `cargo xt compare native mteamtp`"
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

    fn upstream(s: &Value) -> &Vec<Value> {
        s["upstream"].as_array().expect("upstream")
    }

    /// Each search request's body, parsed (Prowlarr writes it indented).
    fn bodies(s: &Value) -> Vec<Value> {
        upstream(s)
            .iter()
            .map(|u| {
                assert_eq!(
                    (u["method"].as_str(), u["uri"].as_str()),
                    (Some("POST"), Some(format!("/{SEARCH}").as_str()))
                );
                serde_json::from_str(u["body"].as_str().expect("a body")).expect("JSON body")
            })
            .collect()
    }

    fn titles(s: &Value) -> Vec<String> {
        s["items"]
            .as_array()
            .map(|i| i.iter().map(|x| x["title"].as_str().unwrap_or("").to_string()).collect())
            .unwrap_or_default()
    }

    /// The requests: the API's host, the key in `x-api-key` with the fixed agent; the body's
    /// fields in Prowlarr's order, `categories` always, the term and IMDb id only when given,
    /// `discount` for freeleech only, page 1 of 100 always; adult categories in a request of
    /// their own (`mode: adult`), only when asked for and only by a basic search; searches the
    /// caps lack, of categories the tracker lacks, or past the first page ask nothing.
    #[test]
    fn mteamtp_asks_prowlarrs_requests() {
        let doc = golden(Phase::Cases);
        let n = |cats: &[&str], extra: Value| {
            let mut b = json!({"mode": "normal", "categories": cats});
            for (k, v) in extra.as_object().expect("object") {
                b[k] = v.clone();
            }
            b["pageNumber"] = json!(1);
            b["pageSize"] = json!(100);
            b
        };
        let adult =
            ["410", "424", "437", "431", "429", "430", "426", "432", "436", "440", "425", "433", "411", "412", "413"];
        let mut adult_body = n(&adult, json!({}));
        adult_body["mode"] = json!("adult");
        let want: Vec<(&str, &str, Vec<Value>)> = vec![
            ("modes-a", "rss", vec![n(&[], json!({}))]),
            ("modes-a", "q-special", vec![n(&[], json!({"keyword": "Café  co +1 quoted a'b-c 100%"}))]),
            ("modes-a", "spaces", vec![n(&[], json!({"keyword": "lead  and   trail"}))]),
            ("modes-b", "movie-imdb-q", vec![n(&[], json!({"imdb": "tt0111161", "keyword": "Some Film"}))]),
            ("modes-c", "tv-season-ep", vec![n(&[], json!({"keyword": "Some Show S01E02"}))]),
            ("modes-c", "tv-imdb", vec![n(&[], json!({"imdb": "tt0320037", "keyword": "S01E02"}))]),
            ("modes-d", "tv-daily", vec![n(&[], json!({"keyword": "Some Show 2024.11.05"}))]),
            ("modes-d", "tv-tvdb", vec![]),
            ("modes-d", "movie-tmdb", vec![]),
            ("cats-a", "movies", vec![n(&["401", "419", "420", "421", "439", "451"], json!({}))]),
            ("cats-a", "xxx", vec![adult_body.clone()]),
            ("cats-a", "mixed", vec![n(&["419", "439"], json!({})), adult_body]),
            ("cats-b", "movie-xxx", vec![]),
            ("cats-b", "movie-mixed", vec![n(&["419", "439"], json!({}))]),
            ("cats-b", "custom", vec![n(&["419"], json!({}))]),
            ("cats-b", "unmapped", vec![]),
            ("paging", "limit-offset", vec![]),
            ("paging", "limit-big", vec![n(&[], json!({}))]),
            ("freeleech", "movie", vec![n(&[], json!({"discount": "FREE", "keyword": "Some Film"}))]),
        ];
        for (g, case, expected) in want {
            assert_eq!(bodies(step(&doc, g, "search", Some(case))), expected, "{g} {case}");
        }
        let u = &upstream(step(&doc, "modes-a", "search", Some("rss")))[0];
        assert_eq!(
            u["headers"],
            json!([
                ["accept", "application/json"],
                ["x-api-key", KEY],
                ["user-agent", AGENT],
                ["content-type", "application/json"]
            ])
        );
        assert!(u["body"].as_str().expect("body").starts_with("{\n  \"mode\": \"normal\",\n  \"categories\": [],\n"));
        let grab = upstream(step(&doc, "rows", "grab", None));
        assert_eq!(
            grab[0],
            json!({"method": "POST", "uri": format!("/{TOKEN}?id=5102"), "headers": [["accept", "application/json"], ["x-api-key", KEY], ["user-agent", AGENT]], "body": null, "status": 200, "content_type": "application/json", "response_headers": [], "body_file": grab[0]["body_file"]}),
            "the token asked with the key and no body"
        );
        assert_eq!(
            (grab[1]["method"].as_str(), grab[1]["uri"].as_str(), &grab[1]["headers"]),
            (
                Some("GET"),
                Some(format!("/{FILE}?sign=dredgr-sign-fake&t=1&tid=5101&uid=1").as_str()),
                &json!([["user-agent", AGENT]])
            ),
            "the file asked with the agent only"
        );
        assert_eq!(step(&doc, "modes-a", "add", None)["stored"]["supportsPagination"], false);
    }

    /// Rows: newest first by `status.createdDate` read as UTC+8 in exactly `yyyy-MM-dd
    /// HH:mm:ss` (else the time of the search), ties in the site's order; titles' white space
    /// collapsed and trimmed; requested categories filtered, a torrent of no known category or
    /// no title left out; no term or freeleech filter; every discount's factors.
    #[test]
    fn mteamtp_reads_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let rss = step(&doc, "rows", "search", Some("rss"));
        let t = titles(rss);
        assert_eq!(t.len(), 25);
        assert!(!t.iter().any(|x| x.contains("Unknown Category")));
        assert_eq!(
            &t[..4],
            [
                "Some.Film.2024.480p.DVDRip-GRP",
                "Trim Next",
                "Café & <Spécial> \"Quoted\" 2024 1080p",
                "Spaced Name With Breaks Ideographic No-break Em"
            ]
        );
        let item = |id: u32| {
            rss["items"]
                .as_array()
                .expect("items")
                .iter()
                .find(|i| i["guid"].as_str().is_some_and(|g| g.ends_with(&format!("/detail/{id}"))))
                .unwrap_or_else(|| panic!("{id}"))
        };
        assert_eq!(
            (item(5101)["pubDate"].as_str(), item(5101)["category"].as_str()),
            (Some("Tue, 10 Nov 2026 05:34:56 +0100"), Some("2040,100419"))
        );
        let factors: Vec<(&str, &str)> = (5102..=5111)
            .map(|id| {
                (
                    item(id)["attr:downloadvolumefactor"].as_str().unwrap_or(""),
                    item(id)["attr:uploadvolumefactor"].as_str().unwrap_or(""),
                )
            })
            .collect();
        assert_eq!(
            factors,
            [
                ("0", "1"),
                ("0", "2"),
                ("0.5", "1"),
                ("0.5", "2"),
                ("0.3", "1"),
                ("1", "1"),
                ("0", "1"),
                ("0", "2"),
                ("1", "1"),
                ("1", "1")
            ]
        );
        assert_eq!(
            (item(5101)["attr:minimumratio"].as_str(), item(5101)["attr:minimumseedtime"].as_str()),
            (Some("1"), Some("172800"))
        );
        for (g, case, n) in [
            ("filter", "none", 25),
            ("freeleech", "rss", 25),
            ("cats-a", "movies", 9),
            ("cats-b", "movie-mixed", 5),
            ("cats-a", "mixed", 20),
            ("paging", "limit-small", 3),
            ("name-blank", "name-blank", 2),
            ("cat-padded", "cat-padded", 2),
            ("message-error-rows", "keyword", 1),
            ("total-zero", "keyword", 1),
            ("message-error-empty-rows", "keyword", 0),
            ("null", "keyword", 0),
        ] {
            assert_eq!(titles(step(&doc, g, "search", Some(case))).len(), n, "{g} {case}");
        }
        let last = |g: &str| {
            step(&doc, g, "search", Some(g))["items"].as_array().and_then(|i| i.last()).cloned().unwrap_or_default()
        };
        for g in ["date-null", "date-iso", "date-digits", "date-spaces", "date-offset"] {
            let t = last(g);
            assert!(
                t["guid"].as_str().is_some_and(|x| x.ends_with("/detail/5101"))
                    && t["pubDate"].as_str().is_some_and(|d| d.starts_with("Mon, 07 Dec 2026")),
                "{g}: a torrent without a date it reads sorts last but shows the search's time: {t}"
            );
        }
        let twice = step(&doc, "key-twice", "search", Some("key-twice"))["items"]
            .as_array()
            .expect("items")
            .iter()
            .find(|i| i["guid"].as_str().is_some_and(|x| x.ends_with("/detail/5101")))
            .cloned()
            .unwrap_or_default();
        assert_eq!(twice["title"], "Some.Film.2024.1080p.BluRay.x264-GRP", "a key twice: the last value read");
    }

    /// Failures: a status other than 200, an answer not of `application/json` (as written,
    /// case kept), JSON System.Text.Json refuses (a BOM, a comment, a number for a string), no
    /// torrents with a message other than `SUCCESS` fail the search (asked once, a 5xx three
    /// times); either request of a basic search failing fails it; a grab whose token fails.
    #[test]
    fn mteamtp_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, asks) in [
            ("e401", 1),
            ("e500", 3),
            ("html", 1),
            ("text-plain", 1),
            ("type-upper", 1),
            ("bom", 1),
            ("comment", 1),
            ("message-error", 1),
            ("message-number", 1),
            ("data-error-inner", 1),
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), upstream(s).len()), (Some(429), asks), "{g}");
        }
        for g in [
            "charset",
            "message-success-lower",
            "message-empty",
            "message-none",
            "object",
            "keys-upper-top",
            "code-error-success",
            "trailing-comma",
        ] {
            assert_eq!(step(&doc, g, "search", Some("keyword"))["status"], 200, "{g}");
        }
        for (g, asks) in [("adult-fails", 4), ("normal-fails", 3), ("adult-error", 2)] {
            let s = step(&doc, g, "search", Some("basic"));
            assert_eq!((s["status"].as_u64(), upstream(s).len()), (Some(429), asks), "{g}");
        }
        for case in [
            "id-number",
            "id-big",
            "name-null",
            "cat-number",
            "files-null",
            "size-float",
            "status-null",
            "discount-null",
            "seeders-number",
            "date-number",
        ] {
            assert_eq!(step(&doc, case, "search", Some(case))["status"], 429, "{case}");
        }
        for (g, status) in [
            ("token-html", 500),
            ("token-error", 500),
            ("token-relative", 500),
            ("token-upper", 200),
            ("file-404", 410),
            ("file-redirect", 200),
        ] {
            assert_eq!(step(&doc, g, "grab", None)["status"], status, "{g}");
        }
        let clock = golden(Phase::Clocked);
        for (g, backoff, asks) in
            [("c-401", 60, 1), ("c-429", 3600, 1), ("c-429-after", 300, 1), ("c-503", 60, 3), ("c-message", 60, 1)]
        {
            let s = step(&clock, g, "search", Some("limited"));
            assert_eq!((s["indexer_status"]["backoff_s"].as_i64(), upstream(s).len()), (Some(backoff), asks), "{g}");
        }
    }
}
