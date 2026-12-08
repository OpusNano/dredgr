//! IPTorrents: the model of its pages and the case table. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/IPTorrents.cs` speaks it: no login; the user's browser cookie (a setting)
//! and user agent (a setting) on every request; a search is `GET
//! <base>t?<cat>=&..[&free=on][&o=<sort>][&q=+(<imdb>)&qf=all][&q=+(<term>)][&p=<page>]`, answered
//! with an HTML page whose `table#torrents` holds the rows. A page without `lout.php` (the logout
//! link) is a refused cookie. Rows: the title link `a.hv`, the file link
//! `a[href^="/download.php/"]`, `div.sub` (`<tags> | <time ago> by <uploader>`), the category
//! icon's link `?<id>` in the first cell, size, files, snatches, seeders and leechers in cells
//! found by the header's `Sort by ..` texts or by position. No account and no public page of the
//! site: the markup beyond what Prowlarr's parser reads is assumed.
//!
//! The cookie is fake.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "iptorrents",
    implementation: "IPTorrents",
    groups,
    clocked,
    request_headers: &["cookie", "user-agent"],
    preset: None,
    api_host: false,
};

pub(super) const PASS: &str = "pass=dredgr-pass-fake-0000-0001";
pub(super) const COOKIE: &str = "uid=1234567; pass=dredgr-pass-fake-0000-0001";
pub(super) const AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) dredgr-test/1.0";

pub(super) const SEARCH: &str = "t";

pub(super) fn creds(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("cookie", json!(COOKIE)), ("userAgent", json!(AGENT))];
    s.extend(extra.iter().cloned());
    s
}

/// A row of the torrents table as the model writes it.
#[derive(Clone)]
pub(super) struct Row {
    pub id: u32,
    /// The title link's inner HTML.
    pub title: String,
    /// The category icon's link (`?72`); `None`: the category as text (no link).
    pub cat: Option<String>,
    pub size: String,
    /// The files cell's text before its "Go to files" label; `None`: no files cell.
    pub files: Option<String>,
    pub snatches: String,
    pub seeders: String,
    pub leechers: String,
    /// `div.sub`'s inner HTML; `None`: no such element.
    pub sub: Option<String>,
    pub free: bool,
    /// The title link's `href`; `None`: `/t/<id>`.
    pub href: Option<String>,
    /// The file link's `href`; `None`: `/download.php/<id>/<name>.torrent`; empty: no file link.
    pub download: Option<String>,
}

pub(super) fn row(id: u32, title: &str, cat: &str, sub: &str) -> Row {
    Row {
        id,
        title: title.to_string(),
        cat: Some(cat.to_string()),
        size: "8.00 GB".into(),
        files: Some("12".into()),
        snatches: "140".into(),
        seeders: "25".into(),
        leechers: "4".into(),
        sub: Some(sub.to_string()),
        free: false,
        href: None,
        download: None,
    }
}

/// The header's cells: (text, sort key) of a page with every column.
pub(super) const HEAD: &[&str] = &[
    "Type",
    "Name",
    "DL",
    "Comments",
    "Bookmark",
    "Sort by size",
    "Sort by files",
    "Sort by snatches",
    "Sort by seeders",
    "Sort by leechers",
];

/// A row's cells in `HEAD`'s order (without files when the row has none).
fn cells(r: &Row) -> Vec<String> {
    let cat = match &r.cat {
        Some(c) => format!("<a href=\"{c}\"><img class=\"catIcon\" src=\"/pic/cat.png\" alt=\"cat\"></a>"),
        None => "Movie/Web-DL".into(),
    };
    let href = r.href.clone().unwrap_or_else(|| format!("/t/{}", r.id));
    let free = if r.free { "<span class=\"free\">FreeLeech</span>" } else { "" };
    let sub = r.sub.as_ref().map(|s| format!("<div class=\"sub\">{s}</div>")).unwrap_or_default();
    let download = match r.download.as_deref() {
        Some("") => String::new(),
        Some(d) => format!("<a href=\"{d}\"><i class=\"fa fa-download\"></i></a>"),
        None => {
            format!("<a href=\"/download.php/{}/torrent{}.torrent\"><i class=\"fa fa-download\"></i></a>", r.id, r.id)
        }
    };
    let mut c = vec![
        format!("<td class=\"ac\">{cat}</td>"),
        format!("<td class=\"al\"><a class=\"hv\" href=\"{href}\">{}</a>{free}{sub}</td>", r.title),
        format!("<td class=\"ac\">{download}</td>"),
        format!("<td class=\"ac\"><a href=\"/t/{}#startcomments\">3</a></td>", r.id),
        format!("<td class=\"ac\"><a href=\"/bookmarks.php?id={}\">+</a></td>", r.id),
        format!("<td class=\"ac\">{}</td>", r.size),
    ];
    if let Some(f) = &r.files {
        c.push(format!(
            "<td class=\"ac\"><a href=\"/t/{}?files\">{f}<span class=\"sr\">Go to files</span></a></td>",
            r.id
        ));
    }
    c.push(format!("<td class=\"ac\">{}</td>", r.snatches));
    c.push(format!("<td class=\"ac\">{}</td>", r.seeders));
    c.push(format!("<td class=\"ac\">{}</td>", r.leechers));
    c
}

/// A page of `rows` under a header of `head` (none: no `thead`), with the logout link.
pub(super) fn page_with(head: Option<&[&str]>, rows: &[Row]) -> String {
    let mut out = String::from(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>IPTorrents</title></head><body>\n<div id=\"nav\"><a href=\"/u/1234567\">dredgruser</a> <a href=\"/lout.php\">Log out</a></div>\n<table id=\"torrents\">\n",
    );
    if let Some(h) = head {
        out.push_str("<thead><tr>");
        for th in h {
            if th.starts_with("Sort by") {
                out.push_str(&format!(
                    "<th class=\"ac\"><a href=\"?o={}\"><span>{th}</span></a> <i class=\"fa fa-sort\"></i></th>",
                    th.trim_start_matches("Sort by ")
                ));
            } else {
                out.push_str(&format!("<th>{th}</th>"));
            }
        }
        out.push_str("</tr></thead>\n");
    }
    out.push_str("<tbody>\n");
    if rows.is_empty() {
        out.push_str("<tr><td colspan=\"10\">Nothing found!</td></tr>\n");
    }
    for r in rows {
        out.push_str("<tr>");
        out.push_str(&cells(r).concat());
        out.push_str("</tr>\n");
    }
    out.push_str("</tbody></table>\n</body></html>\n");
    out
}

pub(super) fn page(rows: &[Row]) -> String {
    page_with(Some(HEAD), rows)
}

/// The site's login page: what a refused cookie gets (no `lout.php`).
pub(super) const LOGIN_PAGE: &str = "<!DOCTYPE html><html><head><title>IPTorrents :: Login</title></head><body><form action=\"/take_login.php\" method=\"post\"><input name=\"username\"><input name=\"password\" type=\"password\"></form></body></html>";

/// The rows of the `rows` group, in the site's order: every branch of Prowlarr's parser (free,
/// tags or none, the time-ago texts, titles it cleans, the category icons).
pub(super) fn rows() -> Vec<Row> {
    let mut r = vec![
        row(3203, "Some Film 2019 1080p BluRay x264-GRP", "?48", "Drama Thriller | 1.2 hours ago by uploader"),
        row(3101, "Some Show S01E02 1080p WEB-DL", "?22", "| 3.5 days ago by uploader"),
        row(3305, "Some Film 2019 2160p Remux", "?101", "4.1 weeks ago"),
        row(3004, "Other Movie 2020 720p [REQ]", "?20", "Tag | 2 months ago by x"),
        row(3450, "[eng] Half Film 2020 1080p-GRP", "?72", "a | b | 1 year ago by y"),
        row(3022, "Quarter Show S02 1080p (Requested)", "?65", "12 minutes ago by someone by other"),
        row(3777, "- Limited: Film 2018 1080p -", "?89", "  Spaced  |  5 hours ago  by  z "),
        row(3500, "Inside &amp; Film 2022 720p", "?62", "30 seconds ago"),
        row(3600, "Music Video 2020 <b>bold</b>", "?37", "1.0 hours ago by u"),
        row(3650, "Strasse Łódź Film 2021 ☃", "?7", "6.6 hours ago by u"),
        row(3700, "Zero Counts x_y 2020", "?60", "2 days ago"),
        row(3750, "Free Half Film 2020", "?6", "1 week ago"),
        row(3800, "Café &lt;Spécial&gt; \"Quoted\" 2018", "?87", "3 hours ago"),
        row(3850, "Some Album 2019 FLAC", "?80", "1.5 days ago"),
        row(3900, "Two Cats Film 2020", "?38", "7 hours ago"),
    ];
    r[1].free = true;
    r[11].free = true;
    r[3].size = "700.5 MB".into();
    r[4].size = "1,024.40 KB".into();
    r[5].size = "1.5 TB".into();
    r[6].size = "999 B".into();
    r[10].size = "0 B".into();
    r[10].files = Some("0".into());
    r[10].snatches = "0".into();
    r[10].seeders = "0".into();
    r[10].leechers = "0".into();
    r[7].snatches = "1,234".into();
    r[7].seeders = "2,000".into();
    r[2].href = Some("/t/3305/some-film".into());
    r
}

fn few() -> Vec<Row> {
    rows()[..3].to_vec()
}

pub(super) fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": SEARCH, "status": status, "content_type": content_type, "body": body, "needs_session": true})
}

/// The site taking the session cookie `pass`, with `search` the answer to every search and a
/// file at any `download.php/..` path the rows link (ids 3203, 3101, 3305 and the rest).
pub(super) fn site_for(pass: &str, search: Value) -> Value {
    let mut routes = vec![search];
    for r in rows() {
        routes.push(json!({"method": "GET", "path": format!("download.php/{}/torrent{}.torrent", r.id, r.id), "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT, "needs_session": true}));
    }
    json!({
        "kind": "json", "total": 0, "routes": routes,
        "session": {"cookie": pass, "logged_out": {"status": 200, "content_type": "text/html; charset=utf-8", "body": LOGIN_PAGE}},
    })
}

pub(super) fn site_with(search: Value) -> Value {
    site_for(PASS, search)
}

pub(super) fn site(rows: &[Row]) -> Value {
    site_with(search_route(200, "text/html; charset=utf-8", &page(rows)))
}

/// The site taking another cookie than the indexer has: every request gets the login page.
fn refused() -> Value {
    site_for("pass=dredgr-pass-fake-0000-0002", search_route(200, "text/html; charset=utf-8", &page(&few())))
}

fn groups() -> Vec<Group> {
    let mut g = vec![
        // Split so they run at once: Prowlarr waits 2 s between requests.
        Group {
            name: "modes-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "Some Film")]),
                search("q-special", &[("t", "search"), ("q", "Café & co +1 \"quoted\" a’b–c 100% (x) [y]")]),
                search("spaces", &[("t", "search"), ("q", "  lead  and   trail  ")]),
                search("movie-rss", &[("t", "movie")]),
                search("movie-q", &[("t", "movie"), ("q", "Some Film: The Return (2019)")]),
                search("movie-q-special", &[("t", "movie"), ("q", "Café & co +1 \"quoted\" a’b–c 100% x_y")]),
            ],
        },
        Group {
            name: "modes-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt0111161")]),
                search("movie-imdb-q", &[("t", "movie"), ("imdbid", "tt0111161"), ("q", "Some Film")]),
                search("movie-imdb-bare", &[("t", "movie"), ("imdbid", "111161")]),
                search("movie-tmdb", &[("t", "movie"), ("tmdbid", "278"), ("q", "Some Film")]),
                search("music", &[("t", "music"), ("q", "Some Album")]),
                search("music-rss", &[("t", "music")]),
                search("book", &[("t", "book"), ("q", "Some Book: Part 2")]),
                search("book-rss", &[("t", "book")]),
            ],
        },
        Group {
            name: "modes-c",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Caps,
                search("tv-rss", &[("t", "tvsearch")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "Some Show")]),
                search("tv-q-special", &[("t", "tvsearch"), ("q", "Café & co: +1 \"quoted\"")]),
                search("tv-season", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1")]),
                search("tv-season-ep", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
                search("tv-daily", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "2024"), ("ep", "11/05")]),
                search("tv-ep-only", &[("t", "tvsearch"), ("q", "Some Show"), ("ep", "2")]),
            ],
        },
        Group {
            name: "modes-d",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt0320037"), ("q", "Some Show")]),
                search("tv-imdb-only", &[("t", "tvsearch"), ("imdbid", "tt0320037"), ("season", "1"), ("ep", "2")]),
                search("tv-imdb-season", &[("t", "tvsearch"), ("imdbid", "tt0320037"), ("season", "2")]),
                search("tv-tvdb", &[("t", "tvsearch"), ("tvdbid", "71998"), ("q", "Some Show")]),
                search("tv-daily-bad", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "2024"), ("ep", "13/45")]),
                search("tv-season0", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "0")]),
                search("tv-season-only", &[("t", "tvsearch"), ("season", "3")]),
                search("tv-season-ep-only", &[("t", "tvsearch"), ("season", "3"), ("ep", "4")]),
                search("tv-ep-text", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2a")]),
            ],
        },
        Group {
            name: "filter-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                search("one", &[("t", "search"), ("q", "film")]),
                search("common", &[("t", "search"), ("q", "the FILM")]),
                search("four", &[("t", "search"), ("q", "Some Film 2019 GRP")]),
                search("short", &[("t", "search"), ("q", "a b")]),
                search("underscore", &[("t", "search"), ("q", "x_y")]),
                search("accent-case", &[("t", "search"), ("q", "CAFÉ")]),
            ],
        },
        Group {
            name: "filter-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                search("none", &[("t", "search"), ("q", "zzz")]),
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt0111161"), ("q", "zzz")]),
                search("tv", &[("t", "tvsearch"), ("q", "zzz")]),
                search("tv-season", &[("t", "tvsearch"), ("q", "zzz"), ("season", "1")]),
                search("tv-imdb", &[("t", "tvsearch"), ("q", "zzz"), ("imdbid", "tt0320037")]),
                search("tv-two", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
                search("cleaned", &[("t", "search"), ("q", "Lodz")]),
            ],
        },
        Group {
            name: "cats-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                search("movies", &[("t", "search"), ("cat", "2000")]),
                search("tv", &[("t", "search"), ("cat", "5000")]),
                search("movies-hd", &[("t", "movie"), ("cat", "2040")]),
                search("tv-foreign", &[("t", "tvsearch"), ("cat", "5020")]),
                search("mixed", &[("t", "search"), ("cat", "5040,2040,2030")]),
            ],
        },
        Group {
            name: "cats-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                search("custom", &[("t", "search"), ("cat", "100048")]),
                search("unmapped", &[("t", "search"), ("cat", "6010")]),
                search("part-mapped", &[("t", "search"), ("cat", "6010,5000")]),
                search("audio", &[("t", "music"), ("cat", "3000")]),
                search("q-cat", &[("t", "search"), ("q", "film"), ("cat", "2000")]),
            ],
        },
        Group {
            name: "paging",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("limit-offset", &[("t", "search"), ("limit", "20"), ("offset", "40")]),
                search("offset-only", &[("t", "search"), ("offset", "50")]),
                search("limit-0", &[("t", "search"), ("limit", "0"), ("offset", "50")]),
                search("limit-small", &[("t", "search"), ("q", "film"), ("limit", "2")]),
                search("offset-small", &[("t", "tvsearch"), ("limit", "100"), ("offset", "1")]),
                search("offset-q", &[("t", "search"), ("q", "film"), ("limit", "50"), ("offset", "120")]),
            ],
        },
        Group {
            name: "rows",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                Step::Grab { item: 2 },
                search("tv", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
            ],
        },
        Group {
            name: "freeleech",
            settings: creds(&[("freeLeechOnly", json!(true))]),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "film"), ("cat", "2000")]),
            ],
        },
        Group {
            name: "cookie-spaces",
            settings: vec![
                ("cookie", json!(format!("  uid=1234567 ;  {PASS} ; "))),
                ("userAgent", json!(format!(" {AGENT} "))),
            ],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
            ],
        },
        Group {
            name: "cookie-one",
            settings: vec![("cookie", json!(PASS)), ("userAgent", json!(AGENT))],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "cookie-equals",
            settings: vec![
                ("cookie", json!("cf=a=b==; pass=dredgr-pass-fake-0000-0001; x")),
                ("userAgent", json!(AGENT)),
            ],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "cookie-repeat",
            settings: vec![
                ("cookie", json!("pass=old; uid=1; pass=dredgr-pass-fake-0000-0001")),
                ("userAgent", json!(AGENT)),
            ],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "cookie-wide",
            settings: vec![("cookie", json!("uid=é1; pass=dredgr-pass-fake-0000-0001")), ("userAgent", json!(AGENT))],
            steps: vec![Step::Site { site: site(&few()) }, Step::Add { force: false }],
        },
        // Prowlarr's add fails on a cookie or user agent beyond ASCII ("Request headers must
        // contain only ASCII characters", "The format of value .. is invalid").
        Group {
            name: "agent-wide",
            settings: vec![("cookie", json!(COOKIE)), ("userAgent", json!("Agént/1"))],
            steps: vec![Step::Site { site: site(&few()) }, Step::Add { force: false }],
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
            name: "cookie-revoked",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: refused() },
                search("after", &[("t", "search"), ("q", "film")]),
                Step::Test,
            ],
        },
    ];
    // The sort setting is sent on searches, not on RSS.
    for (name, sort) in [("sort-1", 1), ("sort-2", 2), ("sort-3", 3), ("sort-4", 4), ("sort-5", 5)] {
        g.push(Group {
            name,
            settings: creds(&[("searchSortBy", json!(sort))]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "film")]),
            ],
        });
    }
    for (name, settings, force) in [
        ("add-none", Vec::new(), false),
        ("add-blank", vec![("cookie", json!("  ")), ("userAgent", json!("  "))], false),
        ("add-no-agent", vec![("cookie", json!(COOKIE))], false),
        ("add-no-cookie", vec![("userAgent", json!(AGENT))], false),
        ("add-none-force", Vec::new(), true),
        ("add-sort-bad", creds(&[("searchSortBy", json!(9))]), false),
    ] {
        g.push(Group { name, settings, steps: vec![Step::Site { site: site(&few()) }, Step::Add { force }] });
    }
    let files: [(&'static str, Value); 7] = [
        ("grab-403", json!({"status": 403, "content_type": "text/html", "body": "<html>Forbidden</html>"})),
        ("grab-404", json!({"status": 404, "content_type": "text/html", "body": "<html>Not found</html>"})),
        ("grab-500", json!({"status": 500, "content_type": "text/html", "body": "<html>Error</html>"})),
        ("grab-html", json!({"status": 200, "content_type": "text/html; charset=utf-8", "body": LOGIN_PAGE})),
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
        r["path"] = json!("download.php/3203/torrent3203.torrent");
        r["method"] = json!("GET");
        routes.insert(1, r);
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
                search("after", &[("t", "search"), ("q", "film")]),
            ],
        });
    }
    let html = "text/html; charset=utf-8";
    let lout = |body: &str| format!("<html><body><a href=\"/lout.php\">Log out</a>{body}</body></html>");
    let failing: Vec<(&'static str, Value)> = vec![
        ("e401", search_route(401, html, LOGIN_PAGE)),
        ("e403", search_route(403, html, "<html>Forbidden</html>")),
        ("e403-lout", search_route(403, html, &lout("Forbidden"))),
        ("e404", search_route(404, html, "<html>Not found</html>")),
        ("e429", search_route(429, html, "<html>Too many requests</html>")),
        ("e429-lout", search_route(429, html, &lout("Too many requests"))),
        ("e500", search_route(500, html, "<html>Server Error</html>")),
        ("e500-lout", search_route(500, html, &lout("Server Error"))),
        ("e503-lout", search_route(503, html, &lout("Service unavailable"))),
        ("login-page", search_route(200, html, LOGIN_PAGE)),
        ("lout-only", search_route(200, html, &lout("Maintenance"))),
        ("lout-text", search_route(200, html, "<html><body>see lout.php</body></html>")),
        ("lout-case", search_route(200, html, "<html><body><a href=\"/LOUT.PHP\">x</a></body></html>")),
        ("empty-body", search_route(200, html, "")),
        (
            "redirect-login",
            json!({"method": "GET", "path": SEARCH, "status": 302, "content_type": "text/html", "headers": [["Location", "{BASE}login.php"]], "body": "", "needs_session": true}),
        ),
        (
            "redirect-page",
            json!({"method": "GET", "path": SEARCH, "status": 302, "content_type": "text/html", "headers": [["Location", "{BASE}t2"]], "body": "", "needs_session": true}),
        ),
        ("json", search_route(200, "application/json", &format!("{{\"x\": \"{}\"}}", "lout.php"))),
        (
            "no-table",
            search_route(
                200,
                html,
                &lout(
                    "<table id=\"other\"><tbody><tr><td><a class=\"hv\" href=\"/t/1\">x</a></td></tr></tbody></table>",
                ),
            ),
        ),
        (
            "latin1",
            json!({"method": "GET", "path": SEARCH, "status": 200, "content_type": "text/html; charset=iso-8859-1", "body": page(&[row(3203, "Caf\u{e9} Film 2019", "?48", "1 hour ago")]), "body_latin1": true, "needs_session": true}),
        ),
        ("no-charset", search_route(200, "text/html", &page(&few()))),
    ];
    for (name, route) in failing {
        let mut s = site_with(route);
        if name.starts_with("redirect") {
            let routes = s["routes"].as_array_mut().expect("routes");
            routes.push(
                json!({"method": "GET", "path": "login.php", "status": 200, "content_type": html, "body": LOGIN_PAGE}),
            );
            routes.push(json!({"method": "GET", "path": "t2", "status": 200, "content_type": html, "body": page(&few()), "needs_session": true}));
        }
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: s },
                search("keyword", &[("t", "search"), ("q", "film")]),
                Step::Site { site: site(&few()) },
                search("after", &[("t", "search"), ("q", "film")]),
            ],
        });
    }
    let nine = |rows: Vec<Row>| {
        rows.into_iter()
            .map(|mut r| {
                r.files = None;
                r
            })
            .collect::<Vec<_>>()
    };
    let moved: &[&str] = &[
        "Type",
        "Name",
        "DL",
        "Comments",
        "Bookmark",
        "Sort by seeders",
        "Sort by leechers",
        "Sort by snatches",
        "Sort by size",
        "Sort by files",
    ];
    let shapes: Vec<(&'static str, String)> = vec![
        ("head-none", page_with(None, &few())),
        ("head-none-9", page_with(None, &nine(few()))),
        ("head-none-mixed", page_with(None, &[few()[0].clone(), nine(few())[1].clone()])),
        (
            "head-no-files",
            page_with(
                Some(&[
                    "Type",
                    "Name",
                    "DL",
                    "Comments",
                    "Bookmark",
                    "Sort by size",
                    "Sort by snatches",
                    "Sort by seeders",
                    "Sort by leechers",
                ]),
                &nine(few()),
            ),
        ),
        (
            "head-no-files-10",
            page_with(
                Some(&[
                    "Type",
                    "Name",
                    "DL",
                    "Comments",
                    "Bookmark",
                    "Sort by size",
                    "Files",
                    "Sort by snatches",
                    "Sort by seeders",
                    "Sort by leechers",
                ]),
                &few(),
            ),
        ),
        ("head-moved", moved_page(moved, &few())),
        (
            "head-spaces",
            page_with(
                Some(&[
                    "Type",
                    "Name",
                    "DL",
                    "Comments",
                    "Bookmark",
                    "Sort by  size",
                    "Sort by files",
                    "sort by snatches",
                    "Sort by seeders",
                    "Sort by leechers",
                ]),
                &few(),
            ),
        ),
        ("no-rows", page(&[])),
        ("two-tables", format!("{}{}", page(&few()[..1]), page(&few()[1..]))),
    ];
    for (name, body) in shapes {
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site_with(search_route(200, html, &body)) },
                search(name, &[("t", "search")]),
            ],
        });
    }
    // Each in a group of its own: a failure backs the indexer off.
    type Change = fn(&mut Row);
    let variants: Vec<(&'static str, Change)> = vec![
        ("cat-text", |r| r.cat = None),
        ("cat-unknown", |r| r.cat = Some("?999".into())),
        ("cat-empty", |r| r.cat = Some("?".into())),
        ("cat-query", |r| r.cat = Some("?48&x=1".into())),
        ("cat-path", |r| r.cat = Some("/browse?48".into())),
        ("sub-none", |r| r.sub = None),
        ("sub-empty", |r| r.sub = Some(String::new())),
        ("sub-tags-only", |r| r.sub = Some("Drama |".into())),
        ("sub-no-by", |r| r.sub = Some("Drama | 1.2 hours ago".into())),
        ("sub-html", |r| {
            r.sub = Some("<b>Drama</b> &amp; War | <span>2 hours</span> ago by <a href=\"/u/1\">u</a>".into())
        }),
        ("ago-now", |r| r.sub = Some("Just now".into())),
        ("ago-yesterday", |r| r.sub = Some("yesterday".into())),
        ("ago-text", |r| r.sub = Some("sometime ago".into())),
        ("ago-date", |r| r.sub = Some("Tag | 2026-11-10 12:34:56 by u".into())),
        ("ago-comma", |r| r.sub = Some("1,5 hours ago".into())),
        ("ago-min", |r| r.sub = Some("5 min ago by u".into())),
        ("ago-mixed", |r| r.sub = Some("1 day 2 hours ago".into())),
        ("ago-future", |r| r.sub = Some("in 2 hours".into())),
        ("ago-decimal-month", |r| r.sub = Some("1.5 months ago".into())),
        ("title-empty", |r| r.title = String::new()),
        ("title-blank", |r| r.title = " - : ".into()),
        ("title-wide", |r| r.title = "日本語 Film 2019".into()),
        ("title-emoji", |r| r.title = "Film 😀 2019".into()),
        ("title-lang-nogroup", |r| r.title = "[eng] Film 2019".into()),
        ("title-lang-dots", |r| r.title = "[en.de_x-y 1] Film-GRP".into()),
        ("title-request", |r| r.title = "Film {request} (REQUESTED) [Req] 2019".into()),
        ("title-tab", |r| r.title = "Film\t2019\u{7f}".into()),
        ("title-newline", |r| r.title = "Film\n2019".into()),
        ("size-empty", |r| r.size = String::new()),
        ("size-text", |r| r.size = "big".into()),
        ("size-comma", |r| r.size = "1,5 GB".into()),
        ("size-gib", |r| r.size = "2 GiB".into()),
        ("files-empty", |r| r.files = Some(String::new())),
        ("files-text", |r| r.files = Some("many".into())),
        ("files-big", |r| r.files = Some("3000000000".into())),
        ("seeders-dash", |r| r.seeders = "-".into()),
        ("seeders-neg", |r| r.seeders = "-3".into()),
        ("seeders-big", |r| r.seeders = "3000000000".into()),
        ("leechers-dot", |r| r.leechers = "1.234".into()),
        ("snatches-times", |r| r.snatches = "140 times".into()),
        ("href-relative", |r| r.href = Some("t/3203".into())),
        ("href-dots", |r| r.href = Some("/a/../t/3203?x=1 2".into())),
        ("href-absolute", |r| r.href = Some("https://other.example/t/3203".into())),
        ("download-none", |r| r.download = Some(String::new())),
        ("download-relative", |r| r.download = Some("download.php/3203/torrent3203.torrent".into())),
        ("download-spaces", |r| r.download = Some("/download.php/3203/Some Film [x].torrent".into())),
        ("free-and-more", |r| {
            r.free = true;
            r.title = "Film <span class=\"free\">x</span>".into()
        }),
    ];
    for (case, change) in variants {
        let mut rows = few();
        change(&mut rows[0]);
        g.push(Group {
            name: case,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site(&rows) },
                search(case, &[("t", "search")]),
            ],
        });
    }
    g
}

/// A page whose header is in `head`'s order and whose rows' cells follow it.
fn moved_page(head: &[&str], rows: &[Row]) -> String {
    let base = page_with(Some(head), &[]);
    let mut body = String::new();
    for r in rows {
        let c = cells(r);
        let by =
            |name: &str| -> String { HEAD.iter().position(|h| *h == name).map(|i| c[i].clone()).unwrap_or_default() };
        body.push_str("<tr>");
        for h in head {
            body.push_str(&by(h));
        }
        body.push_str("</tr>\n");
    }
    base.replace("<tr><td colspan=\"10\">Nothing found!</td></tr>\n", &body)
}

/// The second phase, on the stepped clock: the back-off after each of the site's failures, the
/// answers during it, the search once it ran out.
fn clocked() -> Vec<Group> {
    let q = |case: &'static str| search(case, &[("t", "search"), ("q", "film")]);
    let failing = |status: u16, body: &str, retry_after: Option<&str>| {
        let mut r = search_route(status, "text/html; charset=utf-8", body);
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
    let lout = |body: &str| format!("<html><body><a href=\"/lout.php\">Log out</a>{body}</body></html>");
    let mut cat_text = few();
    cat_text[0].cat = None;
    vec![
        group("c-logged-out", refused()),
        group("c-429", failing(429, "<html>Too many requests</html>", None)),
        group("c-429-lout", failing(429, &lout("Too many requests"), None)),
        group("c-429-after", failing(429, &lout("Too many requests"), Some("120"))),
        group("c-503-lout", failing(503, &lout("Service unavailable"), None)),
        group("c-cat-text", site(&cat_text)),
    ]
}

/// What the recording shows of Prowlarr's IPTorrents (goldens `native/iptorrents.json` and
/// `native/iptorrents-clock.json`): the rules dredgr's follows unless a difference is
/// declared.
#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::{Phase, digest};
    use super::AGENT;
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
            "the model changed: `cargo xt compare native iptorrents`"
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

    fn header<'a>(u: &'a Value, name: &str) -> Option<&'a str> {
        u["headers"].as_array().expect("headers").iter().find(|h| h[0] == name).and_then(|h| h[1].as_str())
    }

    /// The searches: one `q` for an id and a term, `*` after a season alone, categories as keys
    /// without values, the sort order on searches only, the page; the cookie's pairs and the
    /// agent on searches, the cookie alone on files.
    #[test]
    fn iptorrents_asks_prowlarrs_queries() {
        let doc = golden(Phase::Cases);
        let want: &[(&str, &str, &str)] = &[
            ("modes-a", "spaces", "/t?q=%2B(lead++and+++trail)"),
            (
                "modes-a",
                "movie-q-special",
                "/t?q=%2B(Caf%C3%A9+%26+co+%2B1+%22quoted%22+a%E2%80%99b%E2%80%93c+100%25+x_y)",
            ),
            ("modes-b", "movie-imdb-q", "/t?q=%2B(tt0111161)%2C%2B(Some+Film)&qf=all"),
            ("modes-c", "tv-season", "/t?q=%2B(Some+Show+S01*)"),
            ("modes-d", "tv-imdb-only", "/t?q=%2B(tt0320037)%2C%2B(S01E02)&qf=all"),
            ("cats-a", "movies-hd", "/t?89="),
            ("paging", "limit-offset", "/t?p=3"),
            ("sort-3", "keyword", "/t?o=completed&q=%2B(film)"),
            ("sort-3", "rss", "/t"),
            (
                "freeleech",
                "keyword",
                "/t?72=&87=&77=&101=&89=&90=&96=&6=&48=&54=&62=&38=&68=&20=&7=&100=&free=on&q=%2B(film)",
            ),
        ];
        for (g, case, uri) in want {
            let s = step(&doc, g, "search", Some(case));
            assert_eq!(s["upstream"][0]["uri"], *uri, "{g} {case}");
            assert_eq!(header(&s["upstream"][0], "user-agent"), Some(AGENT), "{g} {case}");
        }
        assert_eq!(
            header(&step(&doc, "cookie-repeat", "search", Some("rss"))["upstream"][0], "cookie"),
            Some("pass=dredgr-pass-fake-0000-0001; uid=1")
        );
        assert_eq!(
            header(&step(&doc, "cookie-equals", "search", Some("rss"))["upstream"][0], "cookie"),
            Some("cf=a=b==; pass=dredgr-pass-fake-0000-0001")
        );
        let grab = &step(&doc, "cookie-spaces", "grab", None)["upstream"][0];
        assert_eq!(header(grab, "cookie"), Some(super::COOKIE));
        assert_ne!(header(grab, "user-agent"), Some(AGENT));
    }

    /// Failures: a page without `lout.php` is a refused cookie whatever its status (a generic
    /// back-off, even for a 429); with it a 429 is an hour, a 403 or 404 a page without rows;
    /// redirects followed; rows without the category icon, the description or the file link,
    /// a time-ago text with an unknown unit, and counts above 2^31 fail the search.
    #[test]
    fn iptorrents_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, status, asks) in [
            ("e429", 429, 1),
            ("e403-lout", 200, 1),
            ("e500", 429, 3),
            ("lout-case", 429, 1),
            ("redirect-page", 200, 2),
            ("redirect-login", 429, 2),
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!(
                (s["status"].as_u64(), s["upstream"].as_array().map(Vec::len)),
                (Some(status), Some(asks)),
                "{g}"
            );
        }
        for g in [
            "cat-text",
            "cat-path",
            "sub-none",
            "ago-date",
            "files-big",
            "seeders-big",
            "download-none",
            "download-relative",
        ] {
            assert_eq!(step(&doc, g, "search", Some(g))["status"], 429, "{g}");
        }
        let clock = golden(Phase::Clocked);
        for (g, backoff) in [
            ("c-logged-out", 60),
            ("c-429", 60),
            ("c-429-lout", 3600),
            ("c-429-after", 300),
            ("c-503-lout", 60),
            ("c-cat-text", 60),
        ] {
            assert_eq!(
                step(&clock, g, "search", Some("limited"))["indexer_status"]["backoff_s"].as_i64(),
                Some(backoff),
                "{g}"
            );
        }
    }
}
