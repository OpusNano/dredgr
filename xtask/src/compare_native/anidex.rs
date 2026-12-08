//! Anidex: the model of its pages and the case table. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/Anidex.cs` speaks it: a public site, no login. A search is
//! `GET <base>?page=search&s=upload_timestamp&o=desc&group_id=0&q=<term>[&a=1][&id=<cats>]
//! [&lang_id=<langs>]`, answered with an HTML page whose `div#content table > tbody > tr` rows
//! hold the torrents: the first cell's `a` (its `href`'s `id` the category) and `img[title]`
//! (the language, added to the title), the third cell's `a` (the details page) and
//! `span[title]` (the full name), a `/dl/` link and a magnet, then size, the date (`td[title]`,
//! `yyyy-MM-dd HH:mm:ss UTC`), seeders, leechers and completed in cells 7 to 11. A grab fetches
//! the `/dl/` link. The site was not visited: the markup beyond what Prowlarr's parser reads is
//! assumed (a header row in `thead`, cells 2, 4, 5 and 6 as below).

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "anidex",
    implementation: "Anidex",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

const HTML: &str = "text/html; charset=utf-8";

/// A torrent row of the search page, each part as the page writes it (`None`: left out).
#[derive(Clone)]
pub(super) struct Row {
    pub id: u32,
    /// The first cell's category link's `href`.
    pub cat_href: Option<String>,
    /// The first cell's flag's `title`.
    pub lang: Option<String>,
    /// The name cell's link's `href`.
    pub href: Option<String>,
    /// The name cell's `span`'s `title` (the full name).
    pub title: Option<String>,
    /// The `/dl/` link's `href` (`None`: no such link).
    pub dl: Option<String>,
    pub magnet: Option<String>,
    pub size: String,
    /// The date cell's `title`.
    pub added: Option<String>,
    pub seeders: String,
    pub leechers: String,
    pub grabs: String,
    /// The row's cells as written, in place of the generated ones.
    pub raw: Option<String>,
}

pub(super) fn row(id: u32, title: &str, cat: &str, lang: &str, added: &str) -> Row {
    Row {
        id,
        cat_href: Some(format!("/?id={cat}")),
        lang: Some(lang.to_string()),
        href: Some(format!("/torrent/{id}")),
        title: Some(title.to_string()),
        dl: Some(format!("/dl/{id}")),
        magnet: Some(format!("magnet:?xt=urn:btih:{id:040}&dn=anidex-{id}&tr=http%3A%2F%2Ftracker.test%2Fannounce")),
        size: "1.4 GB".into(),
        added: Some(added.to_string()),
        seeders: "25".into(),
        leechers: "4".into(),
        grabs: "140".into(),
        raw: None,
    }
}

fn attr(name: &str, v: &Option<String>) -> String {
    v.as_ref().map(|v| format!(" {name}=\"{v}\"")).unwrap_or_default()
}

fn row_html(r: &Row) -> String {
    if let Some(raw) = &r.raw {
        return format!("<tr>{raw}</tr>");
    }
    let cat = match &r.cat_href {
        Some(h) => format!("<a href=\"{h}\" class=\"cat\"><span class=\"label\">Anime</span></a>"),
        None => String::new(),
    };
    let flag = match &r.lang {
        Some(l) => format!("<img class=\"flag\" src=\"/images/flags/x.png\" title=\"{l}\">"),
        None => String::new(),
    };
    let name = format!(
        "<a class=\"torrent\"{}><span class=\"span-1440\"{}>{}</span></a>",
        attr("href", &r.href),
        attr("title", &r.title),
        r.title.as_deref().unwrap_or("untitled")
    );
    let dl =
        r.dl.as_ref()
            .map(|d| format!("<a href=\"{d}\"><img src=\"/images/dl.png\" alt=\"torrent\"></a>"))
            .unwrap_or_default();
    let magnet = r
        .magnet
        .as_ref()
        .map(|m| format!("<a href=\"{m}\"><img src=\"/images/magnet.png\" alt=\"magnet\"></a>"))
        .unwrap_or_default();
    format!(
        "<tr><td class=\"text-center\">{cat}{flag}</td><td class=\"text-center\"><a href=\"/?page=search&amp;group_id=7\"><img src=\"/images/auth.png\" title=\"Authorised\"></a></td><td class=\"text-left\">{name}</td><td class=\"text-center\">2</td><td class=\"text-center\">{dl}</td><td class=\"text-center\">{magnet}</td><td class=\"text-center\">{}</td><td class=\"text-center\"{}>3 days ago</td><td class=\"text-center text-success\">{}</td><td class=\"text-center text-danger\">{}</td><td class=\"text-center\">{}</td></tr>",
        r.size,
        attr("title", &r.added),
        r.seeders,
        r.leechers,
        r.grabs
    )
}

pub(super) fn page(rows: &[Row]) -> String {
    let body: String = rows.iter().map(row_html).collect();
    format!(
        "<!DOCTYPE html><html><head><title>Anidex</title></head><body><nav><a href=\"/\">Anidex</a></nav><div id=\"content\"><div class=\"table-responsive\"><table class=\"table table-striped\"><thead><tr><th>Category</th><th>Auth</th><th>Filename</th><th>Comments</th><th>Torrent</th><th>Magnet</th><th>Size</th><th>Age</th><th>S</th><th>L</th><th>D</th></tr></thead><tbody>{body}</tbody></table></div></div></body></html>"
    )
}

/// The rows most groups are served: every category's kind, languages, one without a flag.
pub(super) fn rows() -> Vec<Row> {
    let mut no_flag = row(5106, "[Group] No Flag Show - 03 [720p].mkv", "2", "", "2025-03-04 05:06:07 UTC");
    no_flag.lang = None;
    vec![
        row(5101, "[SubGroup] Attack on Titan - 01 [1080p].mkv", "1", "English", "2025-01-15 12:34:56 UTC"),
        row(
            5102,
            "[RawGroup] Shingeki no Kyojin - 01 (BD 1920x1080 x264 FLAC)",
            "2",
            "Japanese",
            "2025-01-14 23:59:59 UTC",
        ),
        row(5103, "Some Light Novel Vol. 3 (EPUB)", "6", "English", "2024-12-31 00:00:00 UTC"),
        row(5104, "Some Manga v02 [Scanlation]", "7", "Polish", "2024-06-01 08:00:00 UTC"),
        row(5105, "Some OST - Opening Theme [FLAC]", "10", "Japanese", "2024-02-29 13:14:15 UTC"),
        no_flag,
        row(5107, "Some Game v1.2", "12", "English", "2023-07-04 18:30:00 UTC"),
        row(5108, "Other Thing", "16", "German", "2023-01-01 00:00:01 UTC"),
        row(5109, "Hentai Video 4 [x264]", "15", "English", "2022-11-11 11:11:11 UTC"),
        row(5110, "[Dub] Attack on Titan S02E05 [720p]", "3", "English", "2022-05-05 05:05:05 UTC"),
    ]
}

fn few() -> Vec<Row> {
    rows()[..3].to_vec()
}

/// The search route (the site's root with a query) answered `status` with `body`.
pub(super) fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": "", "status": status, "content_type": content_type, "body": body})
}

/// The site with `search` the answer to every search (routes in `first` before the site's own):
/// the home page (no query), each row's file at `dl/<id>` and its details page.
pub(super) fn site_full(search: Value, first: Vec<Value>) -> Value {
    let home = json!({"method": "GET", "path": "", "query": "", "status": 200, "content_type": HTML, "body": "<!DOCTYPE html><html><body><div id=\"content\"><p>Welcome to Anidex</p></div></body></html>"});
    let mut routes = first;
    routes.push(home);
    for r in rows() {
        for path in [format!("dl/{}", r.id), format!("/dl/{}", r.id)] {
            routes.push(json!({"method": "GET", "path": path, "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
        }
        routes.push(json!({"method": "GET", "path": format!("torrent/{}", r.id), "status": 200, "content_type": HTML, "body": "<html><body>details</body></html>"}));
    }
    routes.push(search);
    json!({"kind": "json", "total": 0, "routes": routes})
}

pub(super) fn site_with(search: Value) -> Value {
    site_full(search, Vec::new())
}

pub(super) fn site(rows: &[Row]) -> Value {
    site_with(search_route(200, HTML, &page(rows)))
}

fn groups() -> Vec<Group> {
    let plain = || Vec::new();
    let mut g = vec![
        // Split so they run at once: Prowlarr waits 2 s between requests.
        Group {
            name: "modes-a",
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Caps,
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "Attack on Titan")]),
                search("q-special", &[("t", "search"), ("q", "Café & co +1 \"quoted\" a’b–c 100% (x) [y]")]),
                search("spaces", &[("t", "search"), ("q", "  lead  and   trail  ")]),
                search("q-episode", &[("t", "search"), ("q", "Some Show 12")]),
                search("q-tab", &[("t", "search"), ("q", "Some\tShow")]),
            ],
        },
        Group {
            name: "modes-b",
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("tv-rss", &[("t", "tvsearch")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "Some Show")]),
                search("tv-season", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1")]),
                search("tv-season-ep", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
                search("tv-ep-only", &[("t", "tvsearch"), ("q", "Some Show"), ("ep", "12")]),
                search("tv-daily", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "2024"), ("ep", "11/05")]),
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt0320037"), ("q", "Some Show")]),
                search("tv-season-only", &[("t", "tvsearch"), ("season", "3")]),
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
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt5311514")]),
                search("music", &[("t", "music"), ("q", "Some Soundtrack")]),
                search("music-rss", &[("t", "music")]),
                search("music-artist", &[("t", "music"), ("artist", "Some Artist")]),
                search("book", &[("t", "book"), ("q", "Some Manga: Part 2")]),
                search("book-rss", &[("t", "book")]),
                search("book-author", &[("t", "book"), ("author", "Some Author")]),
            ],
        },
        Group {
            name: "cats-a",
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                search("anime", &[("t", "search"), ("cat", "5070")]),
                search("tv", &[("t", "search"), ("cat", "5000")]),
                search("books", &[("t", "search"), ("cat", "7000")]),
                search("comics", &[("t", "search"), ("cat", "7030")]),
                search("audio", &[("t", "search"), ("cat", "3000")]),
                search("xxx", &[("t", "search"), ("cat", "6000")]),
                search("movies", &[("t", "search"), ("cat", "2000")]),
            ],
        },
        Group {
            name: "cats-b",
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                search("custom", &[("t", "search"), ("cat", "100003")]),
                search("two", &[("t", "search"), ("cat", "3010,5070")]),
                search("all", &[("t", "search"), ("cat", "5070,7020,7030,3010,3040,3030,4050,4010,6060,6000,8000")]),
                search("pc", &[("t", "search"), ("cat", "4000")]),
                search("other", &[("t", "search"), ("cat", "8000")]),
                search("tv-anime", &[("t", "tvsearch"), ("q", "Some Show"), ("cat", "5070")]),
                search("cat-and-term", &[("t", "search"), ("q", "titan"), ("cat", "7000,5070")]),
            ],
        },
        // The site has no pages.
        Group {
            name: "paging",
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                search("limit", &[("t", "search"), ("limit", "2")]),
                search("offset", &[("t", "search"), ("offset", "3")]),
                search("offset-past", &[("t", "search"), ("offset", "100")]),
                search("filter-none", &[("t", "search"), ("q", "zzz")]),
                search("filter-one", &[("t", "search"), ("q", "titan")]),
            ],
        },
        Group {
            name: "rows",
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                Step::Grab { item: 5 },
                Step::Test,
            ],
        },
        Group {
            name: "authorised",
            settings: vec![("authorisedOnly", json!(true))],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "titan"), ("cat", "5070")]),
            ],
        },
        Group {
            name: "lang-one",
            settings: vec![("languagesOnly", json!([1]))],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "lang-many",
            settings: vec![("languagesOnly", json!([30, 2, 1])), ("authorisedOnly", json!(true))],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("cats", &[("t", "search"), ("q", "x y"), ("cat", "5070,7020")]),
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
    ];
    // A grab answered otherwise; a search after it: whether the grab backed the indexer off.
    let dl = |status: u16, ct: &str, body: &str| {
        let mut v = Vec::new();
        for path in ["dl/5101", "/dl/5101"] {
            v.push(json!({"method": "GET", "path": path, "status": status, "content_type": ct, "body": body}));
        }
        v
    };
    let grabs: Vec<(&'static str, Vec<Value>, Vec<Row>)> = vec![
        ("grab-404", dl(404, HTML, "<html>Not found</html>"), few()),
        ("grab-500", dl(500, HTML, "<html>Error</html>"), few()),
        ("grab-html", dl(200, HTML, "<html><body>Please wait</body></html>"), few()),
        ("grab-bad-torrent", dl(200, "application/x-bittorrent", BAD_TORRENT), few()),
        ("grab-magnet-only", Vec::new(), {
            let mut r = few();
            r[0].dl = None;
            r
        }),
        ("grab-no-links", Vec::new(), {
            let mut r = few();
            r[0].dl = None;
            r[0].magnet = None;
            r
        }),
        ("grab-dl-absolute", Vec::new(), {
            let mut r = few();
            r[0].dl = Some("/dl/5101?x=1".into());
            r
        }),
    ];
    for (name, first, rows) in grabs {
        let s = site_full(search_route(200, HTML, &page(&rows)), first);
        g.push(Group {
            name,
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: s },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                Step::Site { site: site(&few()) },
                search("after", &[("t", "search"), ("q", "Attack on Titan")]),
            ],
        });
    }
    // A search answered otherwise, after an add on a working site; a search after it: whether
    // the failure backed the indexer off.
    let failing: Vec<(&'static str, Value)> = vec![
        ("e400", search_route(400, HTML, "<html>Bad request</html>")),
        ("e403", search_route(403, HTML, "<html>Forbidden</html>")),
        ("e403-rows", search_route(403, HTML, &page(&few()))),
        ("e404", search_route(404, HTML, "<html>Not found</html>")),
        ("e429", search_route(429, HTML, "<html>Too many requests</html>")),
        ("e500", search_route(500, HTML, "<html>Server Error</html>")),
        ("e503", search_route(503, HTML, "<html>Service unavailable</html>")),
        ("e204", search_route(204, HTML, "")),
        (
            "redirect-away",
            json!({"method": "GET", "path": "", "status": 302, "content_type": HTML, "headers": [["Location", "{BASE}moved"]], "body": ""}),
        ),
        ("no-table", search_route(200, HTML, "<html><body><div id=\"content\"><p>Maintenance</p></div></body></html>")),
        ("no-rows", search_route(200, HTML, &page(&[]))),
        ("empty-body", search_route(200, HTML, "")),
        ("json", search_route(200, "application/json", "{\"torrents\": []}")),
        (
            "latin1",
            json!({"method": "GET", "path": "", "status": 200, "content_type": "text/html; charset=iso-8859-1", "body": page(&[row(5101, "Caf\u{e9} Show [720p]", "1", "Fran\u{e7}ais", "2020-01-01 00:00:00 UTC")]), "body_latin1": true}),
        ),
        (
            "no-charset",
            search_route(
                200,
                "text/html",
                &page(&[row(5101, "Café Show [720p]", "1", "Français", "2020-01-01 00:00:00 UTC")]),
            ),
        ),
    ];
    for (name, route) in failing {
        let mut s = site_with(route);
        if name == "redirect-away" {
            s["routes"].as_array_mut().expect("routes").insert(
                0,
                json!({"method": "GET", "path": "moved", "status": 200, "content_type": HTML, "body": page(&few())}),
            );
        }
        g.push(Group {
            name,
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: s },
                search("keyword", &[("t", "search"), ("q", "Attack on Titan")]),
                Step::Site { site: site(&few()) },
                search("after", &[("t", "search"), ("q", "Attack on Titan")]),
            ],
        });
    }
    // Row 5101 (the first) in other shapes, each in a group of its own (a failure backs the
    // indexer off), with two others after it: which fail the search, which are read and how.
    type Change = fn(&mut Row);
    let variants: Vec<(&'static str, Change)> = vec![
        ("cat-none", |r| r.cat_href = None),
        ("cat-no-query", |r| r.cat_href = Some("/".into())),
        ("cat-unknown", |r| r.cat_href = Some("/?id=99".into())),
        ("cat-empty-id", |r| r.cat_href = Some("/?id=".into())),
        ("cat-more-params", |r| r.cat_href = Some("/?page=search&amp;id=7&amp;q=x".into())),
        ("cat-list", |r| r.cat_href = Some("/?id=1,7".into())),
        ("cat-upper", |r| r.cat_href = Some("/?ID=7".into())),
        ("cat-relative", |r| r.cat_href = Some("?id=7".into())),
        ("cat-absolute", |r| r.cat_href = Some("https://anidex.example/?id=7".into())),
        ("cat-spaces", |r| r.cat_href = Some("/?id= 7 ".into())),
        ("cat-escaped", |r| r.cat_href = Some("/?id=%37".into())),
        ("lang-empty", |r| r.lang = Some(String::new())),
        ("lang-spaces", |r| r.lang = Some("  English  ".into())),
        ("lang-html", |r| r.lang = Some("Portuguese &amp; (Brazil)".into())),
        ("title-none", |r| r.title = None),
        ("title-none-no-lang", |r| {
            r.title = None;
            r.lang = None
        }),
        ("title-empty", |r| r.title = Some(String::new())),
        ("title-empty-no-lang", |r| {
            r.title = Some(String::new());
            r.lang = None
        }),
        ("title-spaces", |r| r.title = Some("  [Grp] Padded Name - 01  ".into())),
        ("title-entities", |r| r.title = Some("Tom &amp; Jerry &lt;3&gt; &quot;q&quot;".into())),
        ("title-newline", |r| r.title = Some("Some&#10;Show\tName".into())),
        ("title-wide", |r| r.title = Some("進撃の巨人 - 01 [1080p]".into())),
        ("href-none", |r| r.href = None),
        ("href-absolute", |r| r.href = Some("https://other.example/torrent/5101".into())),
        ("href-relative", |r| r.href = Some("torrent/5101".into())),
        ("dl-none", |r| r.dl = None),
        ("magnet-none", |r| r.magnet = None),
        ("links-none", |r| {
            r.dl = None;
            r.magnet = None
        }),
        ("size-empty", |r| r.size = String::new()),
        ("size-text", |r| r.size = "big".into()),
        ("size-mib", |r| r.size = "700.5 MiB".into()),
        ("size-comma", |r| r.size = "1,5 GB".into()),
        ("size-bytes", |r| r.size = "123456 B".into()),
        ("size-tb", |r| r.size = "1.2 TB".into()),
        ("size-spaces", |r| r.size = "  2 GB  ".into()),
        ("added-none", |r| r.added = None),
        ("added-empty", |r| r.added = Some(String::new())),
        ("added-no-utc", |r| r.added = Some("2025-01-15 12:34:56".into())),
        ("added-lower-utc", |r| r.added = Some("2025-01-15 12:34:56 utc".into())),
        ("added-spaces", |r| r.added = Some("  2025-01-15 12:34:56 UTC  ".into())),
        ("added-two-spaces", |r| r.added = Some("2025-01-15  12:34:56 UTC".into())),
        ("added-iso", |r| r.added = Some("2025-01-15T12:34:56Z".into())),
        ("added-one-digit", |r| r.added = Some("2025-1-5 2:04:06 UTC".into())),
        ("added-bad-day", |r| r.added = Some("2025-02-30 12:00:00 UTC".into())),
        ("added-gmt", |r| r.added = Some("2025-01-15 12:34:56 GMT".into())),
        ("added-fraction", |r| r.added = Some("2025-01-15 12:34:56.5 UTC".into())),
        ("seeders-empty", |r| r.seeders = String::new()),
        ("seeders-text", |r| r.seeders = "many".into()),
        ("seeders-comma", |r| r.seeders = "1,234".into()),
        ("seeders-dot", |r| r.seeders = "1.5".into()),
        ("seeders-neg", |r| r.seeders = "-3".into()),
        ("seeders-big", |r| r.seeders = "3000000000".into()),
        ("seeders-spaces", |r| r.seeders = "  25  ".into()),
        ("leechers-empty", |r| r.leechers = String::new()),
        ("leechers-text", |r| r.leechers = "x".into()),
        ("leechers-comma", |r| r.leechers = "2,000".into()),
        ("grabs-empty", |r| r.grabs = String::new()),
        ("grabs-text", |r| r.grabs = "n/a".into()),
        ("grabs-comma", |r| r.grabs = "1,234".into()),
        ("grabs-neg", |r| r.grabs = "-1".into()),
        ("grabs-big", |r| r.grabs = "3000000000".into()),
        ("cells-ten", |r| {
            r.raw = Some("<td><a href=\"/?id=1\">A</a><img title=\"English\"></td><td></td><td><a href=\"/torrent/5101\"><span title=\"Ten Cells\">Ten</span></a></td><td></td><td><a href=\"/dl/5101\">dl</a></td><td></td><td>1 GB</td><td title=\"2025-01-15 12:34:56 UTC\">x</td><td>25</td><td>4</td>".into())
        }),
        ("cells-seven", |r| {
            r.raw = Some("<td><a href=\"/?id=1\">A</a></td><td></td><td><a href=\"/torrent/5101\"><span title=\"Seven Cells\">Seven</span></a></td><td></td><td><a href=\"/dl/5101\">dl</a></td><td></td><td>1 GB</td>".into())
        }),
        ("cells-th", |r| r.raw = Some("<th>Category</th><th>Auth</th><th>Filename</th>".into())),
        ("cells-colspan", |r| r.raw = Some("<td colspan=\"11\">No torrents in this category</td>".into())),
        ("flag-first-img", |r| {
            r.raw = Some("<td><a href=\"/?id=1\"><img src=\"/c.png\" title=\"Anime - Sub\"></a><img title=\"English\"></td><td></td><td><a href=\"/torrent/5101\"><span title=\"Icon First\">I</span></a></td><td></td><td><a href=\"/dl/5101\">dl</a></td><td></td><td>1 GB</td><td title=\"2025-01-15 12:34:56 UTC\">x</td><td>25</td><td>4</td><td>140</td>".into())
        }),
    ];
    for (case, change) in variants {
        let mut rows = few();
        change(&mut rows[0]);
        g.push(Group {
            name: case,
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site(&rows) },
                search(case, &[("t", "search")]),
            ],
        });
    }
    let p = page(&few());
    let shapes: Vec<(&'static str, String)> = vec![
        ("no-tbody", p.replace("<tbody>", "").replace("</tbody>", "")),
        (
            "header-in-tbody",
            p.replace("</thead><tbody>", "<tr><th>x</th></tr></thead><tbody><tr><th>Category</th><th>Auth</th></tr>"),
        ),
        ("outside-content", p.replace("<div id=\"content\">", "<div id=\"other\">")),
        ("two-tables", format!("{}{}", page(&few()[..1]), page(&few()[1..]))),
        (
            "table-in-table",
            p.replace("<div class=\"table-responsive\">", "<table><tbody><tr><td><div class=\"table-responsive\">")
                .replace("</table></div></div>", "</table></div></td></tr></tbody></table></div>"),
        ),
    ];
    for (name, body) in shapes {
        g.push(Group {
            name,
            settings: plain(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site_with(search_route(200, HTML, &body)) },
                search(name, &[("t", "search")]),
            ],
        });
    }
    g
}

/// The second phase, on the stepped clock: the back-off after each of the site's failures, the
/// answers during it, the search once it ran out.
fn clocked() -> Vec<Group> {
    let q = |case: &'static str| search(case, &[("t", "search"), ("q", "Attack on Titan")]);
    let failing = |status: u16, body: &str, retry_after: Option<&str>| {
        let mut r = search_route(status, HTML, body);
        if let Some(after) = retry_after {
            r["headers"] = json!([["Retry-After", after]]);
        }
        site_with(r)
    };
    let group = |name: &'static str, failing: Value| Group {
        name,
        settings: Vec::new(),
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
    let mut bad_row = few();
    bad_row[0].added = None;
    vec![
        group("c-403", failing(403, "<html>Forbidden</html>", None)),
        group("c-429", failing(429, "<html>Too many requests</html>", None)),
        group("c-429-after", failing(429, "<html>Too many requests</html>", Some("120"))),
        group("c-503", failing(503, "<html>Service unavailable</html>", None)),
        group("c-bad-row", site(&bad_row)),
    ]
}

/// What the recording shows of Prowlarr's Anidex (goldens `native/anidex.json` and
/// `native/anidex-clock.json`): the rules dredgr's follows unless a difference is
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
            "the model changed: `cargo xt compare native anidex`"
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

    /// The searches: the term trimmed, TV's episode added, categories only when not all, the
    /// settings' arguments in Prowlarr's order; no movie search; the `/dl/` link asked with one
    /// slash.
    #[test]
    fn anidex_asks_as_prowlarr() {
        let doc = golden(Phase::Cases);
        let s = "GET /?page=search&s=upload_timestamp&o=desc&group_id=0&q=";
        for (g, case, rest) in [
            ("modes-a", "spaces", "lead++and+++trail"),
            ("modes-b", "tv-season-ep", "Some+Show+S01E02"),
            ("modes-b", "tv-ep-only", "Some+Show"),
            ("cats-a", "books", "&id=6,7,8"),
            ("cats-b", "custom", "&id=3"),
            ("lang-many", "cats", "x+y&a=1&id=1,2,3,4,5,6&lang_id=30,2,1"),
        ] {
            assert_eq!(requests(step(&doc, g, "search", Some(case))), [format!("{s}{rest}")], "{g} {case}");
        }
        for (g, case) in [("modes-c", "movie-q"), ("modes-b", "tv-imdb"), ("cats-a", "movies"), ("paging", "offset")] {
            assert!(requests(step(&doc, g, "search", Some(case))).is_empty(), "{g} {case}: not asked");
        }
        assert_eq!(requests(step(&doc, "rows", "grab", None)), ["GET /dl/5101"]);
        let first = &step(&doc, "rows", "search", Some("rss"))["items"][0];
        assert_eq!(first["title"], "[SubGroup] Attack on Titan - 01 [1080p].mkv [English]");
        assert!(
            first["guid"].as_str().is_some_and(|g| g.ends_with("//torrent/5101")),
            "the base and the link as written"
        );
    }

    /// Answers: anything but 200 fails, 5xx asked three times; a row Prowlarr cannot read fails
    /// the search, one without a name or a mapped category is left out; a grab of the site's
    /// page for a magnet-only row fails and backs off.
    #[test]
    fn anidex_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, status, asked) in
            [("e204", 429, 1), ("e403-rows", 429, 1), ("e500", 429, 3), ("redirect-away", 200, 2), ("no-table", 200, 1)]
        {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), requests(s).len()), (Some(status), asked), "{g}");
        }
        for g in ["cat-none", "cat-no-query", "added-lower-utc", "seeders-big", "cells-ten", "header-in-tbody"] {
            assert_eq!(step(&doc, g, "search", Some(g))["status"], 429, "{g}");
        }
        for (g, n) in [
            ("cat-unknown", 2),
            ("title-empty-no-lang", 2),
            ("title-none", 3),
            ("links-none", 3),
            ("table-in-table", 3),
        ] {
            assert_eq!(items(step(&doc, g, "search", Some(g))), n, "{g}");
        }
        for (g, grab, after) in [("grab-404", 410, 200), ("grab-500", 500, 429), ("grab-magnet-only", 500, 429)] {
            assert_eq!(
                (
                    step(&doc, g, "grab", None)["status"].as_u64(),
                    step(&doc, g, "search", Some("after"))["status"].as_u64()
                ),
                (Some(grab), Some(after)),
                "{g}"
            );
        }
        assert_eq!(requests(step(&doc, "grab-magnet-only", "grab", None)), ["GET /"]);
        let clock = golden(Phase::Clocked);
        for (g, backoff) in [("c-403", 60), ("c-429", 3600), ("c-429-after", 300), ("c-503", 60), ("c-bad-row", 60)] {
            assert_eq!(step(&clock, g, "grab", None)["indexer_status"]["backoff_s"].as_i64(), Some(backoff), "{g}");
        }
    }
}
