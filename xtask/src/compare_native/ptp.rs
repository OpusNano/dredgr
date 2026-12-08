//! PassThePopcorn: the model of its site and the case table. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/PassThePopcorn/*.cs` speaks it (read as data, custom-code
//! rule): no login; every request carries the headers `ApiUser` and `ApiKey`; a search is `GET
//! torrents.php?action=advanced&json=noredirect&grouping=0&order_by=time&order_way=desc&
//! searchstr=..[&freetorrent=1][&scene=2][&filter_cat[n]=1][&page=n]` answering `{"TotalResults":
//! "..", "Page": "..", "Movies": [groups]}`, each group (a film) with its `Torrents`; numbers are
//! texts; a file is `torrents.php?action=download&id=<id>` with the same headers. 403 is the
//! site's query limit, 429 its request limit (or, with "We are not a TV indexer", a refused
//! search). No public API documentation could be read without an account; the bad key's answer
//! (here 401) is assumed.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "ptp",
    implementation: "PassThePopcorn",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

pub(super) const TORRENTS: &str = "torrents.php";

/// Fake: the mock only checks the key is sent.
pub(super) fn keys(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("aPIUser", json!("dredgruser")), ("aPIKey", json!("dredgrkey"))];
    s.extend(extra.iter().cloned());
    s
}

/// A torrent of a film group as the API sends it (every field of Prowlarr's
/// `PassThePopcornTorrent`, numbers as texts).
pub(super) fn torrent(id: u32, release: &str, uploaded: &str) -> Value {
    json!({
        "Id": id, "Quality": "High Definition", "Source": "Blu-ray", "Container": "MKV", "Codec": "x264",
        "Resolution": "1080p", "Scene": false, "Size": "8589934592", "UploadTime": uploaded, "RemasterTitle": "",
        "Snatched": "120", "Seeders": "25", "Leechers": "3", "ReleaseName": release,
        "Checked": false, "GoldenPopcorn": false, "FreeleechType": null,
    })
}

pub(super) fn film(
    group: u32,
    category: &str,
    title: &str,
    year: &str,
    imdb: Option<&str>,
    torrents: Vec<Value>,
) -> Value {
    json!({
        "GroupId": group.to_string(), "CategoryId": category, "Title": title, "Year": year,
        "Cover": format!("https://ptpimg.test/{group}.jpg"), "Tags": ["drama", "horror"], "ImdbId": imdb,
        "Torrents": torrents,
    })
}

/// The films of the `rows` group: every field Prowlarr's parser has a branch for (freeleech
/// kinds, flags, covers, tags, ids, categories mapped or not, a group without torrents, sizes
/// and counts of 0, a date in another shape).
pub(super) fn films() -> Vec<Value> {
    let mut t101 = torrent(101, "The.Host.2006.1080p.BluRay.x264-GRP", "2026-11-10 12:34:56");
    t101["Checked"] = json!(true);
    t101["GoldenPopcorn"] = json!(true);
    let mut t102 = torrent(102, "The.Host.2006.720p.BluRay.x264-OTHER", "2026-11-11 08:00:00");
    t102["FreeleechType"] = json!("Freeleech");
    t102["Scene"] = json!(true);
    t102["Size"] = json!("4294967296");
    let mut t103 = torrent(103, "Short.Film.2019.720p.WEB-DL", "2026-11-09 23:59:59");
    t103["FreeleechType"] = json!("Half Leech");
    let mut t104 = torrent(104, "Short.Film.2019.2160p.WEB-DL", "2026-11-08 10:00:00");
    t104["FreeleechType"] = json!("Neutral Leech");
    let mut t105 = torrent(105, "Mini.Series.2020.S01.1080p", "2026-11-07 00:00:00");
    t105["FreeleechType"] = json!("freeleech");
    let mut t106 = torrent(106, "Mini.Series.2020.S01.720p", "2026-11-06 06:06:06");
    t106["FreeleechType"] = json!("Bonus");
    let mut t107 = torrent(107, "Collection.Pack.1080p", "2026-11-05 14:30:00");
    t107["GoldenPopcorn"] = json!(true);
    t107["Scene"] = json!(true);
    t107["FreeleechType"] = json!("Freeleech");
    let t108 = torrent(108, "Unknown.Category.Film.2001.DVDRip", "2026-11-04 04:04:04");
    let mut t109 = torrent(109, "Café & <Spécial> \"Quoted\" 2018 720p", "2026-11-03 03:03:03");
    t109["GoldenPopcorn"] = json!(true);
    t109["Checked"] = json!(true);
    t109["FreeleechType"] = json!("Neutral Leech");
    let mut t110 = torrent(110, "Iso.Date.Live.2017.1080p", "2026-11-02T02:02:02");
    t110["Checked"] = json!(true);
    t110["Scene"] = json!(true);
    t110["FreeleechType"] = json!("Half Leech");
    let mut t111 = torrent(111, "Zero.Size.2015.1080p", "2026-11-01 01:01:01");
    t111["Size"] = json!("0");
    let mut t112 = torrent(112, "Zero.Counts.2015.720p", "2026-10-31 00:00:00");
    for k in ["Snatched", "Seeders", "Leechers"] {
        t112[k] = json!("0");
    }
    let mut f = vec![
        film(1001, "1", "The Host", "2006", Some("0468492"), vec![t101, t102]),
        film(1002, "2", "Short Film", "2019", Some(""), vec![t103, t104]),
        film(1003, "3", "Mini Series", "2020", None, vec![t105, t106]),
        film(1004, "6", "Collection", "2010", Some("1234567"), vec![t107]),
        film(1005, "9", "Unknown Category Film", "2001", Some("0000001"), vec![t108]),
        film(1006, "4", "Stand-up Without Torrents", "2012", Some("7654321"), vec![]),
        film(1007, "5", "Café", "2018", Some("12345678"), vec![t109, t110]),
        film(1008, "1", "Zero", "2015", Some("1111111"), vec![t111, t112]),
    ];
    f[1]["Cover"] = json!("http://ptpimg.test/1002.png");
    f[2]["Cover"] = json!("/static/covers/1003.jpg");
    f[2]["Tags"] = Value::Null;
    f[3]["Cover"] = json!("ftp://ptpimg.test/1004.jpg");
    f[3]["Tags"] = json!([]);
    f[4]["Cover"] = json!("");
    f[6]["Cover"] = Value::Null;
    f
}

pub(super) fn answer(films: &[Value]) -> Value {
    let total: usize = films.iter().map(|f| f["Torrents"].as_array().map_or(0, Vec::len)).sum();
    json!({"TotalResults": total.to_string(), "Page": "1", "Movies": films, "AuthKey": "authkeyunused", "PassKey": "passkeyunused"})
}

pub(super) fn search_route(status: u16, body: &Value) -> Value {
    json!({"path": TORRENTS, "status": status, "content_type": "application/json", "body": body.to_string(), "needs_session": true})
}

pub(super) fn site_with(key: &str, search: Value) -> Value {
    let mut routes = Vec::new();
    for n in 101..=112 {
        routes.push(json!({"method": "GET", "path": TORRENTS, "query": format!("action=download&id={n}"), "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT, "needs_session": true}));
    }
    routes.push(search);
    json!({"kind": "json", "total": 0, "routes": routes,
        "session": {"cookie": "ptp_unused=1", "header": ["apikey", key],
            "logged_out": {"status": 401, "content_type": "application/json", "body": json!({"Result": "Error", "Message": "Invalid API key."}).to_string()}}})
}

pub(super) fn site(key: &str, films: &[Value]) -> Value {
    site_with(key, search_route(200, &answer(films)))
}

fn file_answer(key: &str, n: u32, route: &Value) -> Value {
    let mut s = site(key, &films()[..2]);
    let r = &mut s["routes"][(n - 101) as usize];
    let (path, query) = (r["path"].clone(), r["query"].clone());
    *r = route.clone();
    r["path"] = path;
    r["query"] = query;
    r["method"] = json!("GET");
    s
}

fn few() -> Vec<Value> {
    films()[..2].to_vec()
}

fn groups() -> Vec<Group> {
    let mut g = vec![
        // Split so they run at once: Prowlarr waits 4 s between an indexer's requests.
        Group {
            name: "modes-a",
            settings: keys(&[]),
            steps: vec![
                Step::Site { site: site("dredgrkey", &few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "The Host")]),
                search("q-special", &[("t", "search"), ("q", "Café & co +1 \"quoted\" a’b–c")]),
                search("spaces", &[("t", "search"), ("q", "  lead  and   trail  ")]),
                search("movie-q", &[("t", "movie"), ("q", "The Host")]),
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt0468492")]),
                search("movie-imdb-bare", &[("t", "movie"), ("imdbid", "468492")]),
                search("movie-imdb-q", &[("t", "movie"), ("imdbid", "tt0468492"), ("q", "ignored")]),
                search("movie-tmdb", &[("t", "movie"), ("tmdbid", "1255")]),
                search("movie-year", &[("t", "movie"), ("q", "The Host"), ("year", "2006")]),
                search("movie-genre", &[("t", "movie"), ("q", "The Host"), ("genre", "Horror")]),
            ],
        },
        Group {
            name: "modes-b",
            settings: keys(&[]),
            steps: vec![
                Step::Site { site: site("dredgrkey", &few()) },
                Step::Add { force: false },
                Step::Caps,
                search("tv-q", &[("t", "tvsearch"), ("q", "Some Show")]),
                search("tv-q-season-ep", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt0468492")]),
                search("tv-rss", &[("t", "tvsearch")]),
                search("music", &[("t", "music"), ("q", "Some Album")]),
                search("book", &[("t", "book"), ("q", "Some Book")]),
                search("movie-rss", &[("t", "movie")]),
            ],
        },
        Group {
            name: "modes-cats",
            settings: keys(&[]),
            steps: vec![
                Step::Site { site: site("dredgrkey", &few()) },
                Step::Add { force: false },
                search("rss-movies", &[("t", "search"), ("cat", "2000")]),
                search("rss-movies-hd", &[("t", "search"), ("cat", "2040")]),
                search("rss-custom", &[("t", "search"), ("cat", "100002")]),
                search("rss-custom-two", &[("t", "search"), ("cat", "100003,100001")]),
                search("rss-tv", &[("t", "search"), ("cat", "5000")]),
                search("rss-mixed", &[("t", "search"), ("cat", "5000,100004")]),
                search("keyword-custom", &[("t", "search"), ("q", "x"), ("cat", "100001")]),
                search("movie-rss-cat", &[("t", "movie"), ("cat", "2000")]),
            ],
        },
        Group {
            name: "paging",
            settings: keys(&[]),
            steps: vec![
                Step::Site { site: site("dredgrkey", &few()) },
                Step::Add { force: false },
                search("limit-offset", &[("t", "search"), ("q", "x"), ("limit", "20"), ("offset", "40")]),
                search("page-2", &[("t", "search"), ("q", "x"), ("limit", "50"), ("offset", "50")]),
                search("offset-only", &[("t", "search"), ("q", "x"), ("offset", "50")]),
                search("offset-odd", &[("t", "search"), ("q", "x"), ("limit", "30"), ("offset", "45")]),
                search("limit-big", &[("t", "search"), ("q", "x"), ("limit", "100"), ("offset", "100")]),
                search("limit-0", &[("t", "search"), ("q", "x"), ("limit", "0"), ("offset", "50")]),
                search("limit-20", &[("t", "search"), ("q", "x"), ("limit", "20")]),
                search("rss-offset", &[("t", "search"), ("offset", "100")]),
            ],
        },
        Group {
            name: "rows",
            settings: keys(&[]),
            steps: vec![
                Step::Site { site: site("dredgrkey", &films()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                Step::Grab { item: 3 },
                search("cat-custom", &[("t", "search"), ("q", "c"), ("cat", "100003")]),
                search("cat-movies", &[("t", "search"), ("q", "m"), ("cat", "2000")]),
            ],
        },
        Group {
            name: "freeleech",
            settings: keys(&[("freeleechOnly", json!(true))]),
            steps: vec![
                Step::Site { site: site("dredgrkey", &films()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "x")]),
            ],
        },
        Group {
            name: "golden",
            settings: keys(&[("goldenPopcornOnly", json!(true))]),
            steps: vec![
                Step::Site { site: site("dredgrkey", &films()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "both",
            settings: keys(&[("freeleechOnly", json!(true)), ("goldenPopcornOnly", json!(true))]),
            steps: vec![
                Step::Site { site: site("dredgrkey", &films()) },
                Step::Add { force: false },
                search("rss-cat", &[("t", "search"), ("cat", "100001")]),
            ],
        },
        Group {
            name: "key-spaces",
            settings: vec![("aPIUser", json!(" spaced user ")), ("aPIKey", json!("  dredgrkey  "))],
            steps: vec![
                Step::Site { site: site("dredgrkey", &few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "test-fails",
            settings: keys(&[]),
            steps: vec![
                Step::Site { site: site("otherkey", &few()) },
                Step::Add { force: false },
                Step::Site { site: site("dredgrkey", &few()) },
                Step::Retry,
                Step::Test,
            ],
        },
        Group {
            name: "force-fails",
            settings: keys(&[]),
            steps: vec![Step::Site { site: site("otherkey", &few()) }, Step::Add { force: true }],
        },
        Group {
            name: "add-empty",
            settings: keys(&[]),
            steps: vec![Step::Site { site: site("dredgrkey", &[]) }, Step::Add { force: false }],
        },
        Group {
            name: "key-revoked",
            settings: keys(&[]),
            steps: vec![
                Step::Site { site: site("dredgrkey", &few()) },
                Step::Add { force: false },
                Step::Site { site: site("newkey", &few()) },
                search("after", &[("t", "search"), ("q", "x")]),
                Step::Test,
            ],
        },
    ];
    for (name, settings, force) in [
        ("add-none", Vec::new(), false),
        ("add-blank", vec![("aPIUser", json!("  ")), ("aPIKey", json!(" "))], false),
        ("add-nokey", vec![("aPIUser", json!("dredgruser")), ("aPIKey", json!(""))], false),
        ("add-none-force", Vec::new(), true),
    ] {
        g.push(Group {
            name,
            settings,
            steps: vec![Step::Site { site: site("dredgrkey", &few()) }, Step::Add { force }],
        });
    }
    let files: [(&'static str, Value); 8] = [
        (
            "grab-401",
            json!({"status": 401, "content_type": "application/json", "body": json!({"Result": "Error"}).to_string(), "needs_session": true}),
        ),
        (
            "grab-403",
            json!({"status": 403, "content_type": "text/html", "body": "<html>Forbidden</html>", "needs_session": true}),
        ),
        (
            "grab-404",
            json!({"status": 404, "content_type": "text/html", "body": "<html>Not found</html>", "needs_session": true}),
        ),
        (
            "grab-500",
            json!({"status": 500, "content_type": "text/html", "body": "<html>Error</html>", "needs_session": true}),
        ),
        (
            "grab-html",
            json!({"status": 200, "content_type": "text/html; charset=utf-8", "body": "<html>login</html>", "needs_session": true}),
        ),
        (
            "grab-bad",
            json!({"status": 200, "content_type": "application/x-bittorrent", "body": BAD_TORRENT, "needs_session": true}),
        ),
        (
            "grab-magnet",
            json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "magnet:?xt=urn:btih:0000000000000000000000000000000000000066&dn=x"]], "body": "", "needs_session": true}),
        ),
        (
            "grab-redirect",
            json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "{BASE}files/moved.torrent"]], "body": "", "needs_session": true}),
        ),
    ];
    for (name, route) in files {
        // Prowlarr keeps the site's order: torrent 101 is the feed's first item.
        let mut s = file_answer("dredgrkey", 101, &route);
        if name == "grab-redirect" {
            s["routes"].as_array_mut().expect("routes").push(json!({"path": "files/moved.torrent", "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT, "needs_session": true}));
        }
        g.push(Group {
            name,
            settings: keys(&[]),
            steps: vec![
                Step::Site { site: s },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                search("after", &[("t", "search"), ("q", "after")]),
            ],
        });
    }
    let html = |status: u16, body: &str| json!({"path": TORRENTS, "status": status, "content_type": "text/html; charset=utf-8", "body": body, "needs_session": true});
    let failing: [(&'static str, Value); 14] = [
        ("e401", search_route(401, &json!({"Result": "Error", "Message": "Invalid API key."}))),
        ("e403", html(403, "<html>Query limit reached</html>")),
        ("e404", html(404, "<html>Not found</html>")),
        ("e429", search_route(429, &json!({"Result": "Error", "Message": "Too many requests."}))),
        ("e429-tv", html(429, "We are not a TV indexer. Please do not search for TV here.")),
        ("e500", html(500, "<html>Server Error</html>")),
        ("html", html(200, "<html>maintenance</html>")),
        (
            "charset",
            json!({"path": TORRENTS, "status": 200, "content_type": "application/json; charset=utf-8", "body": answer(&few()).to_string(), "needs_session": true}),
        ),
        (
            "notjson",
            json!({"path": TORRENTS, "status": 200, "content_type": "application/json", "body": "{\"Movies\": [", "needs_session": true}),
        ),
        (
            "total-zero",
            search_route(200, &{
                let mut a = answer(&few());
                a["TotalResults"] = json!("0");
                a
            }),
        ),
        (
            "total-null",
            search_route(200, &{
                let mut a = answer(&few());
                a["TotalResults"] = Value::Null;
                a
            }),
        ),
        (
            "total-number",
            search_route(200, &{
                let mut a = answer(&few());
                a["TotalResults"] = json!(4);
                a
            }),
        ),
        ("movies-null", search_route(200, &json!({"TotalResults": "4", "Page": "1", "Movies": null}))),
        ("empty", search_route(200, &json!({"TotalResults": "0", "Page": "1", "Movies": []}))),
    ];
    for (name, route) in failing {
        g.push(Group {
            name,
            settings: keys(&[]),
            steps: vec![
                Step::Site { site: site("dredgrkey", &few()) },
                Step::Add { force: false },
                Step::Site { site: site_with("dredgrkey", route) },
                search("keyword", &[("t", "search"), ("q", "x")]),
                Step::Site { site: site("dredgrkey", &few()) },
                search("after", &[("t", "search"), ("q", "after")]),
            ],
        });
    }
    // A group each: Prowlarr backs an indexer off after a failure.
    let variants: [(&'static str, bool, &'static str, Value); 22] = [
        ("year-null", false, "Year", Value::Null),
        ("year-empty", false, "Year", json!("")),
        ("year-number", false, "Year", json!(2006)),
        ("imdb-tt", false, "ImdbId", json!("tt0468492")),
        ("imdb-number", false, "ImdbId", json!(468_492)),
        ("group-null", false, "GroupId", Value::Null),
        ("category-null", false, "CategoryId", Value::Null),
        ("category-number", false, "CategoryId", json!(1)),
        ("torrents-null", false, "Torrents", Value::Null),
        ("tags-text", false, "Tags", json!("drama")),
        ("id-string", true, "Id", json!("101")),
        ("id-null", true, "Id", Value::Null),
        ("size-text", true, "Size", json!("8 GB")),
        ("size-number", true, "Size", json!(8_589_934_592_u64)),
        ("seeders-null", true, "Seeders", Value::Null),
        ("snatched-empty", true, "Snatched", json!("")),
        ("upload-null", true, "UploadTime", Value::Null),
        ("upload-zone", true, "UploadTime", json!("2026-11-10T12:34:56Z")),
        ("upload-garbage", true, "UploadTime", json!("yesterday")),
        ("release-null", true, "ReleaseName", Value::Null),
        ("release-blank", true, "ReleaseName", json!("  ")),
        ("scene-null", true, "Scene", Value::Null),
    ];
    for (case, in_torrent, field, value) in variants {
        let mut f = films()[..2].to_vec();
        if in_torrent {
            f[0]["Torrents"][0][field] = value;
        } else {
            f[0][field] = value;
        }
        g.push(Group {
            name: case,
            settings: keys(&[]),
            steps: vec![
                Step::Site { site: site("dredgrkey", &few()) },
                Step::Add { force: false },
                Step::Site { site: site("dredgrkey", &f) },
                search(case, &[("t", "search"), ("q", case)]),
            ],
        });
    }
    g
}

/// The second phase, on the stepped clock: the back-off after each of the site's limits and a
/// refused key, the answers during it, the search once it ran out.
fn clocked() -> Vec<Group> {
    let q = |case: &'static str| search(case, &[("t", "search"), ("q", case)]);
    let limited = |status: u16, body: &str, retry_after: Option<&str>| {
        let mut r = json!({"path": TORRENTS, "status": status, "content_type": "text/html; charset=utf-8", "body": body, "needs_session": true});
        if let Some(after) = retry_after {
            r["headers"] = json!([["Retry-After", after]]);
        }
        site_with("dredgrkey", r)
    };
    let group = |name: &'static str, failing: Value| Group {
        name,
        settings: keys(&[]),
        steps: vec![
            Step::Site { site: site("dredgrkey", &few()) },
            Step::Add { force: false },
            q("first"),
            Step::Site { site: failing },
            q("limited"),
            q("held"),
            Step::Caps,
            Step::Grab { item: 0 },
            Step::Site { site: site("dredgrkey", &few()) },
            Step::Past,
            q("after"),
        ],
    };
    vec![
        group("c-403", limited(403, "<html>Query limit</html>", None)),
        group("c-429-after", limited(429, "Too many requests.", Some("120"))),
        group("c-429-bare", limited(429, "Too many requests.", None)),
        group("c-429-tv", limited(429, "We are not a TV indexer.", Some("120"))),
        group("c-401", site("otherkey", &few())),
    ]
}

/// What the recording shows of Prowlarr's PassThePopcorn (goldens `native/ptp.json` and
/// `native/ptp-clock.json`): the rules dredgr's follows unless a difference is declared.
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
            "the model changed: `cargo xt compare native ptp`"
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

    fn asked(s: &Value) -> Vec<String> {
        let fixed = "/torrents.php?action=advanced&json=noredirect&grouping=0&order_by=time&order_way=desc&";
        s["upstream"]
            .as_array()
            .expect("upstream")
            .iter()
            .filter_map(|u| u["uri"].as_str()?.strip_prefix(fixed).map(str::to_string))
            .collect()
    }

    /// The query: the term trimmed, the IMDb id before it (`tt` and seven digits), a TV search
    /// with its episode though TV search is not offered; music, book, TMDb ids, a year, a genre
    /// and categories the tracker lacks (2040 too) ask nothing; categories only without a term;
    /// the page `offset / limit + 1` when both are above 0; `freetorrent=1`, `scene=2`.
    #[test]
    fn ptp_asks_prowlarrs_query() {
        let doc = golden(Phase::Cases);
        let want: &[(&str, &str, Option<&str>)] = &[
            ("modes-a", "spaces", Some("searchstr=lead++and+++trail")),
            ("modes-a", "q-special", Some("searchstr=Caf%C3%A9++co+%2B1+quoted+a%27b-c")),
            ("modes-a", "movie-imdb-bare", Some("searchstr=tt0468492")),
            ("modes-a", "movie-imdb-q", Some("searchstr=tt0468492")),
            ("modes-a", "movie-tmdb", None),
            ("modes-a", "movie-year", None),
            ("modes-a", "movie-genre", None),
            ("modes-b", "tv-q-season-ep", Some("searchstr=Some+Show+S01E02")),
            ("modes-b", "tv-imdb", None),
            ("modes-b", "music", None),
            ("modes-b", "book", None),
            ("modes-cats", "rss-movies-hd", None),
            ("modes-cats", "rss-custom-two", Some("searchstr=&filter_cat[1]=1&filter_cat[3]=1")),
            ("modes-cats", "keyword-custom", Some("searchstr=x")),
            ("paging", "limit-offset", Some("searchstr=x&page=3")),
            ("paging", "offset-only", Some("searchstr=x")),
            ("paging", "limit-big", Some("searchstr=x&page=2")),
            ("paging", "limit-0", Some("searchstr=x")),
            ("both", "rss-cat", Some("searchstr=&freetorrent=1&scene=2&filter_cat[1]=1")),
        ];
        for (g, case, query) in want {
            let s = step(&doc, g, "search", Some(case));
            assert_eq!(asked(s), query.iter().map(|q| q.to_string()).collect::<Vec<_>>(), "{g} {case}");
            assert_eq!(s["status"], 200, "{g} {case}");
        }
    }

    /// Rows: the site's order; a film's category none of the tracker's drops its torrents; the
    /// tags `golden`, `approved`, then the factors', then `scene`; a wrong JSON kind anywhere or a
    /// value that cannot be read fails the search (429: backed off), a null or blank title or
    /// category drops the torrent.
    #[test]
    fn ptp_reads_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let items = step(&doc, "rows", "search", Some("rss"))["items"].as_array().expect("items").clone();
        let ids: Vec<&str> = items.iter().map(|i| i["guid"].as_str().unwrap()).collect();
        assert_eq!(
            ids,
            ["101", "102", "103", "104", "105", "106", "107", "109", "110", "111", "112"]
                .map(|n| format!("PassThePopcorn-{n}"))
        );
        let tags: Vec<&str> = items.iter().map(|i| i["attr:tag"].as_str().unwrap_or("")).collect();
        assert_eq!(
            tags[6..9],
            ["golden,freeleech,scene", "golden,approved,freeleech,neutralleech", "approved,halfleech,scene"]
        );
        for case in [
            "year-null",
            "year-number",
            "imdb-tt",
            "group-null",
            "size-text",
            "seeders-null",
            "upload-zone",
            "scene-null",
            "torrents-null",
            "tags-text",
        ] {
            assert_eq!(step(&doc, case, "search", Some(case))["status"], 429, "{case}");
        }
        for (case, n) in [("category-null", 2), ("release-null", 3), ("release-blank", 3)] {
            assert_eq!(step(&doc, case, "search", Some(case))["items"].as_array().map(Vec::len), Some(n), "{case}");
        }
    }

    /// Failures: 401 asked twice; the content type must be exactly JSON (`charset`: declared,
    /// dredgr reads it); 403 and 429 back off an hour whatever `Retry-After` says, the "not a
    /// TV indexer" 429 and a refused key the ladder's first rung; a grab carries the key, is
    /// asked once, backs off unless the file is gone (404: 410) or a magnet.
    #[test]
    fn ptp_fails_as_observed() {
        let doc = golden(Phase::Cases);
        assert_eq!(asked(step(&doc, "e401", "search", Some("keyword"))).len(), 2);
        assert_eq!(step(&doc, "charset", "search", Some("keyword"))["status"], 429);
        for (g, status, backs_off) in [
            ("grab-401", 500, true),
            ("grab-403", 500, true),
            ("grab-404", 410, false),
            ("grab-html", 500, true),
            ("grab-bad", 500, true),
            ("grab-magnet", 301, false),
            ("grab-redirect", 200, false),
        ] {
            let grab = step(&doc, g, "grab", None);
            assert_eq!(grab["status"], status, "{g}");
            assert!(
                grab["upstream"].as_array().expect("upstream").iter().all(|u| u["headers"]
                    .as_array()
                    .expect("headers")
                    .iter()
                    .any(|kv| kv[0] == "apikey" && kv[1] == "dredgrkey")),
                "{g}"
            );
            assert_eq!(step(&doc, g, "search", Some("after"))["status"] == 429, backs_off, "{g}");
        }
        let clock = golden(Phase::Clocked);
        for (g, backoff, asks) in [
            ("c-403", 3600, 1),
            ("c-429-after", 3600, 1),
            ("c-429-bare", 3600, 1),
            ("c-429-tv", 60, 1),
            ("c-401", 60, 2),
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
