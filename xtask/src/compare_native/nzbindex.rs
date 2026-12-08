//! NZBIndex: the model of its API and the case table. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/NzbIndex.cs` speaks it (read as data, custom-code rule): a
//! public Usenet search engine, no login, an optional API key. A search is `GET
//! <base>api/search?max=<limit>[&key=<key>][&q=<term>][&p=<page>]` (Accept JSON), answered with
//! `{"data": {"content": [..]}}`, each collection's `id`, `name` (a post's subject, the title the
//! first quoted part less a file extension), `posted` (Unix seconds), `size` and `fileCount`; an
//! error as `{"error": true, "errorMessage": ..}`. A release's file is `<base>api/download/<id>.nzb`,
//! fetched and checked as an NZB by Prowlarr. The site was not visited (no traffic to a live
//! indexer): the answer's fields beyond what Prowlarr's reader takes (`poster`, `groups`,
//! `complete`, `totalElements`) and the NZB's markup are assumed.

use serde_json::{Value, json};

use super::avistaz::search;
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "nzbindex",
    implementation: "NzbIndex",
    groups,
    clocked,
    request_headers: &["accept"],
    preset: None,
    api_host: false,
};

const JSON: &str = "application/json";
const HTML: &str = "text/html; charset=utf-8";
const NZB: &str = "application/x-nzb";
/// Fake (the site was never asked).
const KEY: &str = "nzbindexkey0123";

fn row(id: u64, name: &str, posted: i64, size: u64, files: u32) -> Value {
    json!({
        "id": id,
        "name": name,
        "poster": "poster@example.invalid (Poster)",
        "posted": posted,
        "size": size,
        "fileCount": files,
        "groups": ["alt.binaries.test"],
        "complete": true,
    })
}

/// The collections most groups are served: a TV episode, a film, an album, oldest first (the
/// answer's order is not the date's).
pub(super) fn rows() -> Vec<Value> {
    vec![
        row(1001, "[01/12] - \"Some.Artist-Some.Album-2023-FLAC.rar\" yEnc (1/40)", 1_704_164_645, 412_000_000, 12),
        row(
            1002,
            "[PRiVATE]-[#a.b.teevee]-[Sousou.no.Frieren.S01E28.1080p.WEB.H264-GRP] - \"Sousou.no.Frieren.S01E28.1080p.WEB.H264-GRP.mkv\" yEnc (1/1934)",
            1_711_126_883,
            1_446_036_224,
            1,
        ),
        row(
            1003,
            "\"Dune.Part.Two.2024.2160p.UHD.BluRay.x265-GRP.par2\" yEnc (1/1)",
            1_715_508_000,
            21_474_836_480,
            61,
        ),
    ]
}

/// The collections a whole search answers: one without a quoted name, one dated as another,
/// one in the future.
fn all() -> Vec<Value> {
    let mut v = rows();
    v.push(row(1004, "Unquoted.Post.2020.720p yEnc (1/10)", 1_706_839_322, 700_000_000, 10));
    v.push(row(1005, "[Group] - \"Some.Anime.05.1080p.nzb\" yEnc", 1_711_126_883, 1_400_000_000, 3));
    v.push(row(1006, "\"Some.Ebook.Collection.EPUB.zip\" yEnc (1/1)", 1_420_070_400, 50_000_000, 1));
    v.push(row(1007, "\"Future.Dated.Thing.r01\"", 1_900_000_000, 1_000, 2));
    v
}

pub(super) fn body(content: &[Value]) -> String {
    json!({"data": {"content": content, "totalElements": content.len(), "page": 0}, "error": false}).to_string()
}

fn nzb(subject: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<nzb xmlns=\"http://www.newzbin.com/DTD/2003/nzb\">\n <head><meta type=\"title\">x</meta></head>\n <file poster=\"poster@example.invalid\" date=\"1711126883\" subject=\"{subject}\">\n  <groups><group>alt.binaries.test</group></groups>\n  <segments><segment bytes=\"768000\" number=\"1\">part1of1.abc@news.example.invalid</segment></segments>\n </file>\n</nzb>\n"
    )
}

fn api_route(status: u16, content_type: &str, body: &str) -> Vec<Value> {
    vec![json!({"method": "GET", "path": "api/search", "status": status, "content_type": content_type, "body": body})]
}

fn file_route(id: u64, status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": format!("api/download/{id}.nzb"), "status": status, "content_type": content_type, "body": body})
}

fn site_with(api: Vec<Value>) -> Value {
    site_files(api, Vec::new())
}

/// As [`site_with`], `files` asked before the plain ones.
fn site_files(api: Vec<Value>, files: Vec<Value>) -> Value {
    let mut routes = files;
    routes.extend(api);
    for id in 1001..=1007 {
        routes.push(file_route(id, 200, NZB, &nzb(&format!("file {id}"))));
    }
    routes.push(json!({"method": "GET", "path": "", "status": 200, "content_type": HTML, "body": "<html><body>NZBIndex</body></html>"}));
    json!({"kind": "json", "total": 0, "routes": routes})
}

fn site(content: &[Value]) -> Value {
    site_with(api_route(200, JSON, &body(content)))
}

/// Names of the shapes Prowlarr is expected to read without failing, one answer: how the title
/// is cut from the subject, and the rows it leaves out.
fn shapes() -> Vec<Value> {
    let base = |id: u64, name: &str| row(id, name, 1_711_000_000 + id as i64, 1_000_000, 1);
    let names = [
        "\"Plain.Title\"",
        "\"Title.With.Ext.mkv\"",
        "\"Title.With.Ext.MKV\"",
        "\"Title.Two.Exts.part01.rar\"",
        "\"Title.r99\"",
        "\"Title.7z\"",
        "\"Title.nfo.nzb\"",
        "\"Title.001\"",
        "\"Title.url\"",
        "\"  Padded Title  .par2\"",
        "\"\"",
        "\" \"",
        "\".rar\"",
        "\"Has:Colon.mkv\" then \"Second.Quoted.mkv\"",
        "\"Has/Slash.mkv\"",
        "\"First.Quoted.mkv\" and \"Second.Quoted.mkv\"",
        "One \"quote only",
        "No quotes at all",
        "\"Caf\u{e9}.\u{9032}\u{6483}.\u{1f600}.mkv\"",
        "\"Tab\tAnd\nNewline.mkv\"",
        "\"Tom & Jerry <3> [z] 100%.mkv\"",
        "\u{201c}Curly.Quotes.mkv\u{201d}",
        "\"Escaped \\\" quote.mkv\"",
        "\"Trailing.Dot.\"",
        "\"Upper.Rar.RAR\"",
        "\"Nzb.Inside.nzb.mkv\"",
    ];
    let mut v: Vec<Value> = names.iter().enumerate().map(|(i, n)| base(2001 + i as u64, n)).collect();
    let mut r = base(2101, "\"Id.Empty.mkv\"");
    r["id"] = json!("");
    v.push(r);
    let mut r = base(2102, "\"Id.Null.mkv\"");
    r["id"] = Value::Null;
    v.push(r);
    let mut r = base(2103, "\"Id.Text.mkv\"");
    r["id"] = json!("abc-103");
    v.push(r);
    let mut r = base(2104, "\"Id.Twice.A.mkv\"");
    r["id"] = json!(2001);
    v.push(r);
    let mut r = base(2105, "\"Id.Spaced.mkv\"");
    r["id"] = json!(" 2105 ");
    v.push(r);
    let mut r = base(2106, "\"Size.Zero.mkv\"");
    r["size"] = json!(0);
    v.push(r);
    let mut r = base(2107, "\"Size.Missing.mkv\"");
    r.as_object_mut().expect("object").remove("size");
    v.push(r);
    let mut r = base(2108, "\"Files.Missing.mkv\"");
    r.as_object_mut().expect("object").remove("fileCount");
    v.push(r);
    let mut r = base(2109, "\"Posted.Missing.mkv\"");
    r.as_object_mut().expect("object").remove("posted");
    v.push(r);
    let mut r = base(2110, "\"Posted.Zero.mkv\"");
    r["posted"] = json!(0);
    v.push(r);
    let mut r = base(2111, "\"Extra.Fields.mkv\"");
    r["extra"] = json!({"a": [1, 2], "b": null});
    v.push(r);
    let mut r = base(2112, "\"Size.Big.mkv\"");
    r["size"] = json!(9_000_000_000_000_000_000u64 / 2);
    v.push(r);
    v
}

fn groups() -> Vec<Group> {
    let plain = Vec::new;
    let keyed = || vec![("apiKey", json!(KEY))];
    let few = rows;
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
                search("q-one", &[("t", "search"), ("q", "a")]),
                search("q-dots", &[("t", "search"), ("q", "Some.Show.2024")]),
                search("q-cjk", &[("t", "search"), ("q", "日本語")]),
                search("q-emoji", &[("t", "search"), ("q", "😀a")]),
                search("q-accent", &[("t", "search"), ("q", "e\u{301}a")]),
                search("q-dash", &[("t", "search"), ("q", "Re—Zero ´s ‘q’")]),
                search("q-minus", &[("t", "search"), ("q", "Show -Exclude")]),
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
                search("music-artist", &[("t", "music"), ("artist", "Some Artist"), ("album", "Some Album")]),
                search("book", &[("t", "book"), ("q", "Some Ebook")]),
                search("book-author", &[("t", "book"), ("author", "Some Author"), ("title", "Some Title")]),
            ],
        },
        Group {
            name: "keyed",
            settings: keyed(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "Frieren")]),
                Step::Test,
            ],
        },
        Group {
            name: "key-spaces",
            settings: vec![("apiKey", json!(format!("  {KEY} ")))],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("keyword", &[("t", "search"), ("q", "Frieren")]),
            ],
        },
        Group {
            name: "key-blank",
            settings: vec![("apiKey", json!("   "))],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("keyword", &[("t", "search"), ("q", "Frieren")]),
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
                search("tv-tv", &[("t", "tvsearch"), ("q", "thing"), ("cat", "5000")]),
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
                search("offset-page", &[("t", "search"), ("q", "thing"), ("offset", "100")]),
                search("offset-odd", &[("t", "search"), ("q", "thing"), ("offset", "150")]),
                search("limit-offset", &[("t", "search"), ("q", "thing"), ("limit", "50"), ("offset", "100")]),
                search("limit-big", &[("t", "search"), ("q", "thing"), ("limit", "1000")]),
                search("limit-big-offset", &[("t", "search"), ("q", "thing"), ("limit", "1000"), ("offset", "2000")]),
                search("rss-offset", &[("t", "search"), ("offset", "200")]),
            ],
        },
        // Prowlarr divides the offset by the limit.
        Group {
            name: "paging-zero",
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&all()) },
                Step::Add { force: false },
                search("limit-zero", &[("t", "search"), ("q", "thing"), ("limit", "0")]),
                search("after", &[("t", "search"), ("q", "thing")]),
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
            name: "add-unquoted",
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
        Group {
            name: "add-api-error",
            settings: keyed(),
            steps: vec![
                Step::Site {
                    site: site_with(api_route(200, JSON, "{\"error\":true,\"errorMessage\":\"Invalid API key\"}")),
                },
                Step::Add { force: false },
                Step::ForceIfRefused,
                Step::Site { site: site(&few()) },
                search("keyword", &[("t", "search"), ("q", "Frieren")]),
            ],
        },
    ];
    let one = || body(&rows()[..1]);
    let failing: Vec<(&'static str, Vec<Value>)> = vec![
        ("e400", api_route(400, JSON, "{\"error\":true,\"errorMessage\":\"bad request\"}")),
        ("e401", api_route(401, JSON, "{\"error\":true,\"errorMessage\":\"Invalid API key\"}")),
        ("e403", api_route(403, HTML, "<html>Forbidden</html>")),
        ("e404", api_route(404, HTML, "<html>Not found</html>")),
        ("e429", api_route(429, HTML, "<html>Too many requests</html>")),
        ("e500", api_route(500, HTML, "<html>Server Error</html>")),
        ("e503", api_route(503, HTML, "<html>Service unavailable</html>")),
        ("e204", api_route(204, JSON, "")),
        (
            "redirect-away",
            vec![
                json!({"method": "GET", "path": "api/search", "status": 302, "content_type": HTML, "headers": [["Location", "/moved"]], "body": ""}),
            ],
        ),
        ("api-error", api_route(200, JSON, "{\"error\":true,\"errorMessage\":\"Daily limit reached\"}")),
        ("api-error-text", api_route(200, JSON, &one().replace("\"error\":false", "\"error\":\"true\""))),
        ("api-error-no-message", api_route(200, JSON, "{\"error\":true}")),
        ("api-error-false", api_route(200, JSON, &one())),
        ("api-error-null", api_route(200, JSON, &one().replace("\"error\":false", "\"error\":null"))),
        ("api-error-number", api_route(200, JSON, &one().replace("\"error\":false", "\"error\":1"))),
        ("json-as-html", api_route(200, HTML, &one())),
        ("json-charset", api_route(200, "application/json; charset=utf-8", &one())),
        ("json-upper", api_route(200, "Application/JSON", &one())),
        ("json-problem", api_route(200, "application/problem+json", &one())),
        ("text-plain", api_route(200, "text/plain", &one())),
        ("no-type", api_route(200, "", &one())),
        ("empty-body", api_route(200, JSON, "")),
        ("null-body", api_route(200, JSON, "null")),
        ("empty-object", api_route(200, JSON, "{}")),
        ("data-null", api_route(200, JSON, "{\"data\":null}")),
        ("data-array", api_route(200, JSON, "{\"data\":[]}")),
        ("content-null", api_route(200, JSON, "{\"data\":{\"content\":null}}")),
        ("content-empty", api_route(200, JSON, "{\"data\":{\"content\":[]}}")),
        ("content-object", api_route(200, JSON, "{\"data\":{\"content\":{}}}")),
        ("content-upper", api_route(200, JSON, &one().replace("\"content\"", "\"CONTENT\""))),
        ("row-null", api_route(200, JSON, &format!("{{\"data\":{{\"content\":[null,{}]}}}}", rows()[0]))),
        ("row-number", api_route(200, JSON, &format!("{{\"data\":{{\"content\":[5,{}]}}}}", rows()[0]))),
        ("array-body", api_route(200, JSON, &format!("[{}]", rows()[0]))),
        ("html", api_route(200, JSON, "<!DOCTYPE html><html><body>Just a moment...</body></html>")),
        ("truncated", api_route(200, JSON, &one()[..120])),
        (
            "trailing-comma",
            api_route(200, JSON, &{
                let b = one();
                format!("{},}}", &b[..b.len() - 1])
            }),
        ),
        ("comment", api_route(200, JSON, &format!("/* rows */{}", one()))),
        ("bom", api_route(200, JSON, &format!("\u{feff}{}", one()))),
    ];
    for (name, route) in failing {
        let mut s = site_with(route);
        if name.starts_with("redirect-") {
            s["routes"].as_array_mut().expect("routes").insert(0, json!({"method": "GET", "path": "moved", "status": 200, "content_type": JSON, "body": body(&rows()[..2])}));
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
        ("id-number-big", |v| v["id"] = json!(18_000_000_000_000_000_000u64)),
        ("id-float", |v| v["id"] = json!(1001.5)),
        ("id-bool", |v| v["id"] = json!(true)),
        ("id-object", |v| v["id"] = json!({"a": 1})),
        ("id-missing", |v| drop(v.as_object_mut().expect("object").remove("id"))),
        ("id-path", |v| v["id"] = json!("a/b?c=d e")),
        ("name-null", |v| v["name"] = Value::Null),
        ("name-number", |v| v["name"] = json!(1984)),
        ("name-missing", |v| drop(v.as_object_mut().expect("object").remove("name"))),
        ("name-array", |v| v["name"] = json!(["\"x.mkv\""])),
        ("posted-null", |v| v["posted"] = Value::Null),
        ("posted-text", |v| v["posted"] = json!("1704164645")),
        ("posted-float", |v| v["posted"] = json!(1_704_164_645.5)),
        ("posted-ms", |v| v["posted"] = json!(1_704_164_645_000i64)),
        ("posted-negative", |v| v["posted"] = json!(-86_400)),
        ("posted-far", |v| v["posted"] = json!(253_402_300_800i64)),
        ("posted-last", |v| v["posted"] = json!(253_402_300_799i64)),
        ("posted-before-one", |v| v["posted"] = json!(-62_135_596_801i64)),
        ("posted-iso", |v| v["posted"] = json!("2024-01-02T03:04:05Z")),
        ("size-null", |v| v["size"] = Value::Null),
        ("size-text", |v| v["size"] = json!("412000000")),
        ("size-float", |v| v["size"] = json!(4.12e8)),
        ("size-neg", |v| v["size"] = json!(-1)),
        ("size-huge", |v| v["size"] = json!(18_000_000_000_000_000_000u64)),
        ("files-null", |v| v["fileCount"] = Value::Null),
        ("files-text", |v| v["fileCount"] = json!("12")),
        ("files-big", |v| v["fileCount"] = json!(3_000_000_000u64)),
        ("files-neg", |v| v["fileCount"] = json!(-3)),
        ("files-float", |v| v["fileCount"] = json!(12.0)),
        ("key-case", |v| {
            for (from, to) in [("name", "Name"), ("id", "ID"), ("size", "SIZE")] {
                let t = v[from].take();
                v.as_object_mut().expect("object").remove(from);
                v[to] = t;
            }
        }),
        ("key-twice", |v| v["name"] = json!("\"Twice.First.mkv\"")),
        ("not-object", |v| *v = json!("a collection")),
    ];
    for (case, change) in variants {
        let mut e = few();
        change(&mut e[0]);
        let mut answer = body(&e);
        if case == "key-twice" {
            // Newtonsoft keeps the last of a key written twice.
            answer = answer.replacen(
                "\"name\":\"\\\"Twice.First.mkv\\\"\"",
                "\"name\":\"\\\"Twice.First.mkv\\\"\",\"name\":\"\\\"Twice.Last.mkv\\\"\"",
                1,
            );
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
    let grabs: Vec<(&'static str, Value)> = vec![
        ("grab-html", file_route(1001, 200, HTML, "<html><body>Please log in</body></html>")),
        ("grab-empty", file_route(1001, 200, NZB, "")),
        ("grab-no-files", file_route(1001, 200, NZB, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<nzb xmlns=\"http://www.newzbin.com/DTD/2003/nzb\"></nzb>\n")),
        ("grab-bad-xml", file_route(1001, 200, NZB, "<?xml version=\"1.0\"?><nzb><file subject=\"x\">")),
        ("grab-rss-root", file_route(1001, 200, NZB, "<?xml version=\"1.0\"?><rss><channel><file subject=\"x\"/></channel></rss>")),
        ("grab-no-ns", file_route(1001, 200, NZB, "<?xml version=\"1.0\"?><nzb><file subject=\"x\"><groups><group>a.b</group></groups><segments><segment bytes=\"1\" number=\"1\">a@b</segment></segments></file></nzb>")),
        ("grab-doctype", file_route(1001, 200, NZB, &nzb("doctyped").replacen("?>\n", "?>\n<!DOCTYPE nzb PUBLIC \"-//newzBin//DTD NZB 1.1//EN\" \"http://www.newzbin.com/DTD/nzb/nzb-1.1.dtd\">\n", 1))),
        ("grab-plain-type", file_route(1001, 200, "text/plain", &nzb("plain typed"))),
        ("grab-json", file_route(1001, 200, JSON, "{\"error\":true,\"errorMessage\":\"Not found\"}")),
        ("grab-404", file_route(1001, 404, HTML, "<html>Not found</html>")),
        ("grab-429", file_route(1001, 429, HTML, "<html>Too many requests</html>")),
        ("grab-500", file_route(1001, 500, HTML, "<html>Server Error</html>")),
        ("grab-redirect", json!({"method": "GET", "path": "api/download/1001.nzb", "status": 302, "content_type": HTML, "headers": [["Location", "/files/1001.nzb"]], "body": ""})),
    ];
    for (name, route) in grabs {
        let mut extra = vec![route];
        if name == "grab-redirect" {
            extra.push(json!({"method": "GET", "path": "files/1001.nzb", "status": 200, "content_type": NZB, "body": nzb("redirected")}));
        }
        g.push(Group {
            name,
            settings: plain(),
            steps: vec![
                Step::Site { site: site_files(api_route(200, JSON, &body(&rows()[..1])), extra) },
                Step::Add { force: false },
                search("keyword", &[("t", "search"), ("q", "Frieren")]),
                Step::Grab { item: 0 },
                search("after", &[("t", "search"), ("q", "Frieren")]),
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
            Step::Site { site: site(&rows()) },
            Step::Add { force: false },
            q("first"),
            Step::Site { site: failing },
            q("limited"),
            q("held"),
            Step::Caps,
            Step::Site { site: site(&rows()) },
            Step::Past,
            q("after"),
        ],
    };
    let mut bad = rows();
    bad[0]["posted"] = json!("bad");
    vec![
        group("c-403", failing(403, "<html>Forbidden</html>", None)),
        group("c-429", failing(429, "<html>Too many requests</html>", None)),
        group("c-429-after", failing(429, "<html>Too many requests</html>", Some("120"))),
        group("c-503", failing(503, "<html>Service unavailable</html>", None)),
        group(
            "c-api-error",
            site_with(api_route(200, JSON, "{\"error\":true,\"errorMessage\":\"Daily limit reached\"}")),
        ),
        group("c-bad-row", site(&bad)),
    ]
}

/// What the recording shows of Prowlarr's NZBIndex (goldens `native/nzbindex.json` and
/// `native/nzbindex-clock.json`): the rules dredgr's follows unless a difference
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
            "the model changed: `cargo xt compare native nzbindex`"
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

    /// Every search one GET of `max`, the key, the cleaned term and the page; a category, a
    /// year, an id: nothing asked; a limit of 0 fails unasked.
    #[test]
    fn nzbindex_asks_as_prowlarr() {
        let doc = golden(Phase::Cases);
        for (g, kind, case, uri) in [
            ("modes-a", "add", None, "GET /api/search?max=100"),
            ("modes-a", "search", Some("q-dash"), "GET /api/search?max=100&q=Re-Zero+%27s+%27q%27"),
            ("modes-a", "search", Some("q-accent"), "GET /api/search?max=100&q=ea"),
            ("modes-tv", "search", Some("tv-daily"), "GET /api/search?max=100&q=Some+Show+2024.11.05"),
            ("keyed", "search", Some("keyword"), "GET /api/search?max=100&key=nzbindexkey0123&q=Frieren"),
            ("key-spaces", "search", Some("keyword"), "GET /api/search?max=100&key=nzbindexkey0123&q=Frieren"),
            ("paging", "search", Some("limit-offset"), "GET /api/search?max=50&q=thing&p=2"),
            ("paging", "search", Some("limit-big"), "GET /api/search?max=1000&q=thing"),
            ("paging", "search", Some("rss-offset"), "GET /api/search?max=100&p=2"),
        ] {
            assert_eq!(uris(step(&doc, g, kind, case)), [uri], "{g} {case:?}");
        }
        for (g, case) in [
            ("cats", "other"),
            ("cats", "tv-tv"),
            ("modes-c", "movie-year"),
            ("modes-tv", "tv-imdb"),
            ("paging-zero", "limit-zero"),
        ] {
            assert!(uris(step(&doc, g, "search", Some(case))).is_empty(), "{g} {case}: not asked");
        }
        assert_eq!(step(&doc, "paging-zero", "search", Some("limit-zero"))["status"], 429, "a limit of 0 fails");
        assert_eq!(uris(step(&doc, "e401", "search", Some("keyword"))).len(), 2, "a 401 asked twice");
    }

    /// Answers: the site's order, a limit never cut; Usenet releases; grabs sent to the site's
    /// file (301), never fetched; an API error refuses the add with its message.
    #[test]
    fn nzbindex_answers_as_observed() {
        let doc = golden(Phase::Cases);
        let stored = &step(&doc, "rows", "add", None)["stored"];
        assert_eq!(
            (
                stored["protocol"].as_str(),
                stored["supportsRedirect"].as_bool(),
                stored["capabilities"]["categories"].as_array().map(Vec::len)
            ),
            (Some("usenet"), Some(false), Some(0))
        );
        let rows = step(&doc, "rows", "search", Some("keyword"))["items"].as_array().cloned().unwrap_or_default();
        let ids: Vec<&str> =
            rows.iter().map(|i| i["guid"].as_str().unwrap_or("").rsplit('/').next().unwrap_or("")).collect();
        assert_eq!(
            ids,
            ["1001", "1002", "1003", "1005", "1006", "1007"],
            "the site's order, the unquoted one left out"
        );
        assert!(rows.iter().all(|i| i["enclosure"].as_str().is_some_and(|e| e.ends_with("type=application/x-nzb"))
            && i["category"] == "8000"));
        assert_eq!(
            step(&doc, "paging", "search", Some("limit"))["items"].as_array().map(Vec::len),
            Some(6),
            "a limit of 2 not cut"
        );
        for g in ["rows", "grab-html", "grab-404", "grab-500"] {
            let grab = step(&doc, g, "grab", None);
            assert_eq!((grab["status"].as_u64(), uris(grab).len()), (Some(301), 0), "{g}");
            assert!(grab["headers"].as_array().expect("headers").iter().any(|h| h[0] == "location" && h[1].as_str().is_some_and(|l| l.ends_with("/api/download/1001.nzb"))), "{g}");
        }
        let refused = step(&doc, "add-api-error", "add", None);
        assert!(refused["errors"].to_string().contains("NZBIndex API error: Invalid API key"), "{refused}");
        let clock = golden(Phase::Clocked);
        assert_eq!(step(&clock, "c-503", "search", Some("limited"))["upstream"].as_array().map(Vec::len), Some(3));
        assert_eq!(step(&clock, "c-429", "search", Some("limited"))["indexer_status"]["backoff_s"], 3600);
    }
}
