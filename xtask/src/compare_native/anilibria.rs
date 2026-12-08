//! Anilibria: the model of its JSON API (v1) and the case table, recorded against Jackett only
//! (Prowlarr dropped it). The API as its OpenAPI document and py-aniliberty's recorded answers
//! (2026-10-16) show it, read outside the site: `GET api/v1/anime/torrents?limit=..` the newest
//! torrents as `{"data": [..], "meta": ..}`; `GET api/v1/anime/torrents/rss?limit=..` RSS 2.0 whose
//! items carry `torrentId`; `GET api/v1/anime/torrents/<id>` one torrent; `GET
//! api/v1/app/search/releases?query=..` a bare list of releases; `GET
//! api/v1/anime/torrents/release/<id>` a release's torrents; files at
//! `api/v1/anime/torrents/<hash>/file`. Every torrent holds its release. Jackett asks the RSS feed
//! and then each torrent, dredgr the list; both are served the same torrents.
//!
//! Labels as the site writes them (`<name> - AniLiberty.TOP [<type>
//! <quality>][<codec>][<episodes>]`, some without episodes); names as the site has them (`english`
//! mostly romaji, a sequel's with `2nd Season`). Hashes are fake.

use serde_json::{Value, json};

use super::avistaz::{TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "anilibria",
    implementation: "Anilibria",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

const API: &str = "api/v1/";

/// A release as the API sends it (the fields Jackett and dredgr read, and a few they leave).
fn release(id: u64, kind: &str, main: &str, english: Option<&str>, alias: &str, year: u32) -> Value {
    json!({
        "id": id, "type": {"value": kind, "description": kind}, "year": year,
        "name": {"main": main, "english": english, "alternative": null}, "alias": alias,
        "season": {"value": "autumn", "description": "Осень"},
        "poster": {"src": format!("/storage/releases/posters/{id}/poster.jpg"), "preview": null, "thumbnail": null},
        "is_ongoing": false, "episodes_total": 12, "description": "Описание.",
    })
}

/// A torrent of `release` (fake hash from its id), updated at `updated` (Unix seconds).
fn torrent(id: u64, release: &Value, label: &str, size: u64, updated: u64) -> Value {
    let hash = hash(id);
    let date = |s: u64| jiff_like(s);
    json!({
        "id": id, "hash": hash, "size": size,
        "type": {"value": "WEBRip", "description": "WEBRip"}, "label": label,
        "quality": {"value": "1080p", "description": "1080p"},
        "codec": {"value": "x265/HEVC", "label": "HEVC", "description": "x265/HEVC"},
        "magnet": format!("magnet:?xt=urn:btih:{hash}&dn=x"),
        "seeders": 12 + id % 7, "leechers": 1 + id % 3, "completed_times": 500 + id,
        "filename": format!("{label}.torrent"), "sort_order": 0, "is_hardsub": false, "description": "1-12",
        "created_at": date(updated - 86_400), "updated_at": date(updated),
        "release": release, "torrent_members": [],
    })
}

fn hash(id: u64) -> String {
    format!("{:040x}", 0xa11b_0000_0000u64 + id)
}

/// Unix seconds as the API writes a date (`2026-10-16T04:50:14+00:00`).
fn jiff_like(s: u64) -> String {
    let days = (s / 86_400) as i64;
    let secs = s % 86_400;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}+00:00", secs / 3600, secs / 60 % 60, secs % 60)
}

struct Data {
    releases: Vec<(Value, Vec<Value>)>,
}

impl Data {
    /// Every torrent, newest first (the list's and the feed's order).
    fn latest(&self) -> Vec<Value> {
        let mut all: Vec<Value> = self.releases.iter().flat_map(|(_, t)| t.iter().cloned()).collect();
        all.sort_by(|a, b| b["updated_at"].as_str().cmp(&a["updated_at"].as_str()));
        all
    }
}

/// The RSS feed of `torrents` as the site writes it (its comment and white space kept).
fn rss(torrents: &[Value]) -> String {
    let mut x = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n <!-- Should be this (with ?) for valid RSS -->\n\n<rss version=\"2.0\">\n    <channel>\n        <title>AniLiberty</title>\n        <description>Новые эпизоды на AniLiberty</description>\n        <language>ru</language>\n",
    );
    for t in torrents {
        let r = &t["release"];
        x.push_str(&format!(
            "        <item>\n            <title><![CDATA[{} | WEBRip 1080p | HEVC | 1-12]]></title>\n            <guid>{}</guid>\n            <pubDate>Fri, 16 Oct 2026 04:50:14 +0000</pubDate>\n            <torrentId>{}</torrentId>\n            <releaseId>{}</releaseId>\n            <enclosure url=\"https://aniliberty.top/api/v1/anime/torrents/{}/file\" type=\"application/x-bittorrent\" length=\"{}\"></enclosure>\n        </item>\n",
            r["name"]["main"].as_str().unwrap_or(""), t["hash"].as_str().unwrap_or(""), t["id"], r["id"], t["hash"].as_str().unwrap_or(""), t["size"]
        ));
    }
    x.push_str("    </channel>\n</rss>\n");
    x
}

fn route(path: String, query: Option<&str>, status: u16, content_type: &str, body: String) -> Value {
    let mut r = json!({"method": "GET", "path": path, "status": status, "content_type": content_type, "body": body});
    if let Some(q) = query {
        r["query"] = json!(q);
    }
    r
}

/// How a site answers on top of its data: (path under the API, its answer) put first.
type Override = (String, u16, &'static str, String);

/// The mock site serving `data`: the list, the feed (Jackett's test asks for one item, its
/// searches for 15), each torrent, the search (every term finds every release), each release's
/// torrents, each file; `overrides` before them.
fn site_of(data: &Data, overrides: Vec<Override>) -> Value {
    const JSON: &str = "application/json";
    let latest = data.latest();
    let mut routes: Vec<Value> =
        overrides.into_iter().map(|(p, s, ct, b)| route(format!("{API}{p}"), None, s, ct, b)).collect();
    let list = json!({"data": latest, "meta": {"pagination": {"total": latest.len(), "count": latest.len(), "per_page": 50, "current_page": 1, "total_pages": 1, "links": {}}}});
    routes.push(route(format!("{API}anime/torrents"), Some("limit=50"), 200, JSON, list.to_string()));
    routes.push(route(
        format!("{API}anime/torrents/rss"),
        Some("limit=1"),
        200,
        "application/xml",
        rss(&latest[..latest.len().min(1)]),
    ));
    routes.push(route(
        format!("{API}anime/torrents/rss"),
        Some("limit=15"),
        200,
        "application/xml",
        rss(&latest[..latest.len().min(15)]),
    ));
    let found: Vec<&Value> = data.releases.iter().map(|(r, _)| r).collect();
    routes.push(route(format!("{API}app/search/releases"), None, 200, JSON, json!(found).to_string()));
    for (r, torrents) in &data.releases {
        routes.push(route(
            format!("{API}anime/torrents/release/{}", r["id"]),
            None,
            200,
            JSON,
            json!(torrents).to_string(),
        ));
    }
    for t in &latest {
        routes.push(route(format!("{API}anime/torrents/{}", t["id"]), None, 200, JSON, t.to_string()));
        routes.push(route(
            format!("{API}anime/torrents/{}/file", t["hash"].as_str().unwrap_or("")),
            None,
            200,
            "application/x-bittorrent",
            TORRENT.to_string(),
        ));
    }
    let missing = json!({"message": "The route could not be found."}).to_string();
    json!({"kind": "json", "total": 0, "routes": routes, "fallback": {"status": 404, "content_type": JSON, "body": missing}})
}

fn site(data: &Data) -> Value {
    site_of(data, Vec::new())
}

const NOV_2026: u64 = 1_795_000_000;

/// Three releases on which Jackett's reading and dredgr's agree: a TV series with two torrents,
/// an ONA, a dorama.
fn clean() -> Data {
    let frieren = release(
        9001,
        "TV",
        "Провожающая в последний путь Фрирен",
        Some("Sousou no Frieren"),
        "sousou-no-frieren",
        2023,
    );
    let explorer =
        release(9002, "ONA", "Магический★исследователь", Some("Magical\u{2605}Explorer"), "magical-explorer", 2024);
    let dorama = release(9003, "DORAMA", "Какая-то дорама", Some("Some Dorama"), "some-dorama", 2025);
    Data {
        releases: vec![
            (
                frieren.clone(),
                vec![
                    torrent(
                        101,
                        &frieren,
                        "Sousou no Frieren - AniLiberty.TOP [WEBRip 1080p][HEVC][1-28]",
                        40_535_930_212,
                        NOV_2026,
                    ),
                    torrent(
                        102,
                        &frieren,
                        "Sousou no Frieren - AniLiberty.TOP [WEBRip 720p][AVC][1-28]",
                        18_000_000_000,
                        NOV_2026 - 3_600,
                    ),
                ],
            ),
            (
                explorer.clone(),
                vec![torrent(
                    103,
                    &explorer,
                    "Magical\u{2605}Explorer - AniLiberty.TOP [WEB-DL 1080p][AVC][1-2]",
                    2_100_000_000,
                    NOV_2026 - 7_200,
                )],
            ),
            (
                dorama.clone(),
                vec![torrent(
                    104,
                    &dorama,
                    "Some Dorama - AniLiberty.TOP [WEB-DL 720p][AVC][5]",
                    900_000_000,
                    NOV_2026 - 10_800,
                )],
            ),
        ],
    }
}

/// One release with one torrent: the labels and names the two readings differ on.
fn one(kind: &str, english: Option<&str>, label: &str) -> Data {
    let r = release(9101, kind, "Русское название", english, "russkoe-nazvanie", 2021);
    Data { releases: vec![(r.clone(), vec![torrent(201, &r, label, 3_000_000_000, NOV_2026)])] }
}

/// The settings of every group: each title setting set, so neither side's defaults count.
fn titles(english: bool, season: bool, russian: bool) -> Vec<(&'static str, Value)> {
    vec![
        ("englishTitleOnly", json!(english)),
        ("addSeasonToTitle", json!(season)),
        ("addRussianToTitle", json!(russian)),
    ]
}

fn defaults() -> Vec<(&'static str, Value)> {
    titles(true, true, false)
}

fn variant(name: &'static str, settings: Vec<(&'static str, Value)>, site: Value, steps: Vec<Step>) -> Group {
    let mut all = vec![Step::Site { site }, Step::Add { force: false }];
    all.extend(steps);
    Group { name, settings, steps: all }
}

/// A group added while the site answers well, which then answers as `site` does.
fn turned(name: &'static str, site: Value, steps: Vec<Step>) -> Group {
    let mut all = vec![Step::Site { site: self::site(&clean()) }, Step::Add { force: false }, Step::Site { site }];
    all.extend(steps);
    Group { name, settings: defaults(), steps: all }
}

fn groups() -> Vec<Group> {
    let latest = || search("rss", &[("t", "search")]);
    let keyword = || search("keyword", &[("t", "search"), ("q", "Sousou no Frieren")]);
    let html = "text/html; charset=UTF-8";
    vec![
        variant(
            "modes",
            defaults(),
            site(&clean()),
            vec![
                Step::Caps,
                Step::Test,
                latest(),
                keyword(),
                search("q-dots", &[("t", "search"), ("q", "Sousou.no.Frieren")]),
                search("q-special", &[("t", "search"), ("q", "Re:Zero kara & co +1 \"quoted\" a’b–c 100% 日本")]),
                search("spaces", &[("t", "search"), ("q", "  lead  and   trail  ")]),
                search("cyrillic", &[("t", "search"), ("q", "Фрирен")]),
                search("limit", &[("t", "search"), ("q", "Sousou no Frieren"), ("limit", "1")]),
            ],
        ),
        variant(
            "modes-tv",
            defaults(),
            site(&clean()),
            vec![
                search("tv-q", &[("t", "tvsearch"), ("q", "Sousou no Frieren")]),
                search("tv-season", &[("t", "tvsearch"), ("q", "Sousou no Frieren"), ("season", "1")]),
                search("tv-ep", &[("t", "tvsearch"), ("q", "Sousou no Frieren"), ("season", "1"), ("ep", "3")]),
                search("tv-rss", &[("t", "tvsearch")]),
            ],
        ),
        variant(
            "cats",
            defaults(),
            site(&clean()),
            vec![
                search("anime", &[("t", "search"), ("cat", "5070")]),
                search("tv", &[("t", "search"), ("cat", "5000")]),
                search("anime-q", &[("t", "tvsearch"), ("q", "Sousou no Frieren"), ("cat", "5070")]),
                search("movies", &[("t", "search"), ("cat", "2000")]),
            ],
        ),
        // Jackett's defaults are all off.
        variant("titles-off", titles(false, false, false), site(&clean()), vec![latest()]),
        variant("titles-english", titles(true, false, false), site(&clean()), vec![latest()]),
        variant("titles-season", titles(false, true, false), site(&clean()), vec![latest()]),
        variant("titles-russian", titles(true, true, true), site(&clean()), vec![latest()]),
        variant("rows", defaults(), site(&clean()), vec![latest(), Step::Grab { item: 0 }, Step::Grab { item: 3 }]),
        variant(
            "season",
            defaults(),
            site(&one(
                "TV",
                Some("Sousou no Frieren 2nd Season"),
                "Sousou no Frieren 2nd Season - AniLiberty.TOP [WEBRip 1080p][HEVC][1-10]",
            )),
            vec![latest()],
        ),
        variant(
            "no-episodes",
            defaults(),
            site(&one("MOVIE", Some("Shaman King"), "Shaman King (2021) - AniLiberty.TOP [WEB-Rip 1080p]")),
            vec![latest()],
        ),
        variant(
            "no-english",
            defaults(),
            site(&one("TV", None, "Russkoe Nazvanie - AniLiberty.TOP [WEBRip 1080p][AVC][1-12]")),
            vec![latest()],
        ),
        variant(
            "unknown-type",
            defaults(),
            site(&one("CLIP", Some("Some Clip"), "Some Clip - AniLiberty.TOP [WEBRip 1080p][AVC][1]")),
            vec![latest()],
        ),
        turned(
            "release-404",
            site_of(
                &clean(),
                vec![(
                    "anime/torrents/release/9002".into(),
                    404,
                    "application/json",
                    r#"{"message":"No query results for model [App\\Modules\\Anime\\Releases\\Models\\Release] 9002"}"#
                        .into(),
                )],
            ),
            vec![keyword()],
        ),
        turned(
            "release-500",
            site_of(
                &clean(),
                vec![(
                    "anime/torrents/release/9002".into(),
                    500,
                    "application/json",
                    r#"{"message":"Server Error"}"#.into(),
                )],
            ),
            vec![keyword()],
        ),
        turned(
            "row-bad",
            site_of(&clean(), vec![("anime/torrents/release/9001".into(), 200, "application/json", row_bad())]),
            vec![keyword()],
        ),
        turned(
            "search-500",
            site_of(
                &clean(),
                vec![("app/search/releases".into(), 500, "application/json", r#"{"message":"Server Error"}"#.into())],
            ),
            vec![keyword()],
        ),
        turned(
            "search-html",
            site_of(
                &clean(),
                vec![(
                    "app/search/releases".into(),
                    200,
                    html,
                    "<html><body>Checking your browser</body></html>".into(),
                )],
            ),
            vec![keyword()],
        ),
        turned(
            "search-none",
            site_of(&clean(), vec![("app/search/releases".into(), 200, "application/json", "[]".into())]),
            vec![keyword()],
        ),
        turned(
            "latest-503",
            site_of(
                &clean(),
                vec![
                    ("anime/torrents".into(), 503, html, "<html><body>Maintenance</body></html>".into()),
                    ("anime/torrents/rss".into(), 503, html, "<html><body>Maintenance</body></html>".into()),
                ],
            ),
            vec![latest()],
        ),
        variant("add-empty", defaults(), site(&Data { releases: Vec::new() }), Vec::new()),
    ]
}

fn row_bad() -> String {
    let data = clean();
    let mut torrents = data.releases[0].1.clone();
    torrents[1]["size"] = json!("not a number");
    json!(torrents).to_string()
}

fn clocked() -> Vec<Group> {
    Vec::new()
}
