//! BitHDTV: the model of its pages and the case table. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/BitHDTV.cs` speaks it: no login, the user's browser cookie (a setting) on
//! every request, never a check of being logged in; every search is `GET
//! <base>torrents.php?cat=<one site id or 0>&search=<term>&options=0`, an IMDb id
//! `search=<tt..>&options=4` instead; pages read as ISO-8859-1. Rows: the element rows of
//! `table[align=center] + br + table > tbody` after the first, once every `#needseed` is removed;
//! cells by position: the category link (`cat`) in the second, the title link (its `title`, an
//! absolute details address) in the third, files, comments, the date (`yyyy-MM-ddHH:mm:ss` as its
//! text runs together), size, snatches, seeders and leechers; a `download.php` link anywhere in the
//! row; the row's `bgcolor` the volume factors. No account and no public page here: the markup
//! beyond what Prowlarr's parser reads is assumed.
//!
//! The cookie is fake.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "bithdtv",
    implementation: "BitHDTV",
    groups,
    clocked,
    request_headers: &["cookie"],
    preset: None,
    api_host: false,
};

pub(super) const PASS: &str = "pass=dredgr-pass-fake-0000-0009";
pub(super) const COOKIE: &str = "uid=4321; pass=dredgr-pass-fake-0000-0009";

pub(super) const SEARCH: &str = "torrents.php";

fn creds(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("cookie", json!(COOKIE))];
    s.extend(extra.iter().cloned());
    s
}

/// A torrent row: its cells' contents as the site writes them.
#[derive(Clone)]
struct R {
    id: u32,
    bg: Option<&'static str>,
    /// The second cell's inside (the category link).
    cat: String,
    /// The third cell's inside (the title link, then the download link).
    name: String,
    files: &'static str,
    date: &'static str,
    size: &'static str,
    grabs: &'static str,
    seeders: &'static str,
    leechers: &'static str,
}

fn cat_link(cat: &str) -> String {
    format!("<a href=\"torrents.php?cat={cat}\"><img src=\"pic/cats/{cat}.gif\" alt=\"cat\" border=\"0\"></a>")
}

fn title_link(id: u32, title: &str) -> String {
    format!("<a href=\"{{BASE}}details.php?id={id}\" title=\"{title}\"><b>{title}</b></a>")
}

fn download_link(id: u32) -> String {
    format!(" <a href=\"download.php?id={id}\"><img src=\"pic/dl.gif\" alt=\"Download\" border=\"0\"></a>")
}

fn r(id: u32, cat: &str, title: &str, date: &'static str) -> R {
    R {
        id,
        bg: None,
        cat: cat_link(cat),
        name: format!("{}{}", title_link(id, title), download_link(id)),
        files: "3",
        date,
        size: "8.74<br>GB",
        grabs: "40",
        seeders: "12",
        leechers: "3",
    }
}

/// Rows of every kind: movies, TV, music, the colours.
fn rows_full() -> Vec<R> {
    let mut v = vec![
        r(1001, "2", "Some Film 2020 1080p BluRay DTS x264-GRP", "2026-11-21<br>18:45:00"),
        r(1002, "7", "Some Film 2020 720p WEB-DL DD5.1 H.264-GRP", "2026-11-20<br>07:05:09"),
        r(1003, "10", "Some Show S01E02 1080p WEB-DL DD5.1 H.264-GRP", "2026-11-19<br>23:59:59"),
        r(1004, "12", "Some Show S01 1080p BluRay x264-GRP", "2026-10-01<br>00:00:00"),
        r(1005, "6", "Some Artist - Some Album 2020 FLAC", "2025-01-15<br>12:30:00"),
        r(1006, "4", "Some Documentary 2021 1080p HDTV x264-GRP", "2024-12-31<br>09:00:00"),
        r(1007, "5", "Some Sport 2026 11 20 1080p HDTV-GRP", "2023-02-02<br>02:02:02"),
        r(1008, "1", "Some Anime S02E05 1080p WEB-DL-GRP", "2022-03-10<br>10:10:10"),
    ];
    v[1].bg = Some("#FFFF99");
    v[2].bg = Some("#CCFF99");
    v[3].bg = Some("#DDDDDD");
    v[7].size = "512.5<br>MB";
    v
}

fn few() -> Vec<R> {
    rows_full().into_iter().take(3).collect()
}

fn many(n: u32) -> Vec<R> {
    (0..n).map(|i| r(2000 + i, "7", "Many Film 2020 1080p BluRay x264-GRP", "2026-11-18<br>12:00:00")).collect()
}

fn row(r: &R) -> String {
    let bg = r.bg.map_or(String::new(), |b| format!(" bgcolor=\"{b}\""));
    let mut s = format!("<tr{bg}>");
    s += &format!("<td class=\"lista\"><input type=\"checkbox\" name=\"t[]\" value=\"{}\"></td>", r.id);
    s += &format!("<td class=\"lista\">{}</td>", r.cat);
    s += &format!("<td class=\"lista\">{}</td>", r.name);
    s += &format!("<td class=\"lista\">{}</td>", r.files);
    s += &format!("<td class=\"lista\"><a href=\"details.php?id={}#comments\">0</a></td>", r.id);
    s += &format!("<td class=\"lista\">{}</td>", r.date);
    s += &format!("<td class=\"lista\">{}</td>", r.size);
    s += &format!("<td class=\"lista\">{}</td>", r.grabs);
    s += &format!("<td class=\"lista\">{}</td>", r.seeders);
    s += &format!("<td class=\"lista\">{}</td>", r.leechers);
    s += "<td class=\"lista\"><a href=\"userdetails.php?id=5\">uploader</a></td>";
    s + "</tr>"
}

/// The header row (by position: Prowlarr skips the table's first row).
const HEADER: &str = "<tr><td class=\"colhead\">&nbsp;</td><td class=\"colhead\">Type</td><td class=\"colhead\">Name</td><td class=\"colhead\">Files</td><td class=\"colhead\">C</td><td class=\"colhead\">Added</td><td class=\"colhead\">Size</td><td class=\"colhead\">Snatched</td><td class=\"colhead\">S</td><td class=\"colhead\">L</td><td class=\"colhead\">Uploader</td></tr>";

/// The search form's table, centred, before the results.
const FORM: &str = "<table align=\"center\" class=\"search\"><tr><td><form method=\"get\" action=\"torrents.php\"><input type=\"text\" name=\"search\"><input type=\"submit\" value=\"Search\"></form></td></tr></table>";

fn rows(rs: &[R]) -> String {
    rs.iter().map(row).collect()
}

/// A logged-in page (the menu's logout link), `content` below it.
fn logged_in(content: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><title>BIT-HDTV :: Torrents</title></head><body><div id=\"menu\"><a href=\"index.php\">Home</a> <a href=\"torrents.php\">Torrents</a> <a href=\"logout.php\">Logout</a></div>{content}</body></html>"
    )
}

/// The form, a break, the results table around `body` (the header first).
fn table(body: &str) -> String {
    format!("{FORM}<br><table width=\"100%\" class=\"torrents\" cellpadding=\"4\">{HEADER}{body}</table>")
}

fn page(rs: &[R]) -> String {
    logged_in(&table(&rows(rs)))
}

const HTML: &str = "text/html; charset=utf-8";

/// The page every request without the cookie gets: the login form.
const LOGIN_PAGE: &str = "<!DOCTYPE html><html><head><title>BIT-HDTV :: Login</title></head><body><form method=\"post\" action=\"takelogin.php\"><table><tr><td>Username:</td><td><input type=\"text\" name=\"username\"></td></tr><tr><td>Password:</td><td><input type=\"password\" name=\"password\"></td></tr></table><input type=\"submit\" value=\"Log in!\"></form></body></html>";

/// The route of every search answered `status` with `body`, needing the cookie.
fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": SEARCH, "status": status, "content_type": content_type, "body": body, "needs_session": true})
}

/// The site taking the session cookie `pass`, `search` the answer to every search, a file at
/// `download.php?id=<id>` for every row of `rs` and the full rows (`file`: those routes' answer,
/// the cookie needed), `login.php` and `index.php`, pages without the cookie the login page.
fn site_all(pass: &str, search: Value, rs: &[R], file: Option<Value>) -> Value {
    let mut routes = Vec::new();
    let mut ids: Vec<u32> = rs.iter().chain(&rows_full()).map(|r| r.id).collect();
    ids.sort_unstable();
    ids.dedup();
    for id in ids {
        let mut f = file
            .clone()
            .unwrap_or_else(|| json!({"status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
        f["method"] = json!("GET");
        f["path"] = json!("download.php");
        f["query"] = json!(format!("id={id}"));
        f["needs_session"] = json!(true);
        routes.push(f);
    }
    routes.push(json!({"method": "GET", "path": "login.php", "status": 200, "content_type": HTML, "body": LOGIN_PAGE}));
    routes.push(json!({"method": "GET", "path": "index.php", "status": 200, "content_type": HTML, "body": logged_in("<p>News</p>"), "needs_session": true}));
    routes.push(search);
    json!({"kind": "json", "total": 0, "routes": routes,
        "session": {"cookie": pass, "logged_out": {"status": 200, "content_type": HTML, "body": LOGIN_PAGE}}})
}

fn site_with(search: Value) -> Value {
    site_all(PASS, search, &[], None)
}

fn site(rs: &[R]) -> Value {
    site_all(PASS, search_route(200, HTML, &page(rs)), rs, None)
}

/// The site taking another cookie than the indexer has: every request gets the login page.
fn refused() -> Value {
    site_all("pass=dredgr-pass-fake-0000-0010", search_route(200, HTML, &page(&few())), &few(), None)
}

fn groups() -> Vec<Group> {
    let q = |case: &'static str, text: &'static str| search(case, &[("t", "search"), ("q", text)]);
    let mut g = vec![
        // Split so they run at once: Prowlarr waits 2 s between requests.
        Group {
            name: "modes-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Caps,
                search("rss", &[("t", "search")]),
                q("keyword", "Some Film"),
                q("q-dots", "Some.Film.2020"),
                q("q-punct", "Some Film (2020) [x] a_b c-d e,f g!h #1 $2 'q' \"r\" *s+ t/u ~v @w"),
                q("q-special", "Café & co +1 a’b–c 100% 日本"),
                q("spaces", "  lead  and   trail  "),
                q("only-punct", " -._ "),
            ],
        },
        Group {
            name: "modes-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("tv-rss", &[("t", "tvsearch")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "Some Show")]),
                search("tv-season", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1")]),
                search("tv-ep", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
                search("tv-ep-only", &[("t", "tvsearch"), ("q", "Some Show"), ("ep", "2")]),
                search("tv-date", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "2026"), ("ep", "11/28")]),
                search("tv-season-only", &[("t", "tvsearch"), ("season", "3")]),
                search("tv-dots", &[("t", "tvsearch"), ("q", "Some.Show.US"), ("season", "1")]),
            ],
        },
        Group {
            name: "modes-c",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt0320037")]),
                search(
                    "tv-imdb-q",
                    &[("t", "tvsearch"), ("imdbid", "tt0320037"), ("q", "Some Show"), ("season", "1"), ("ep", "2")],
                ),
                search("tv-imdb-bare", &[("t", "tvsearch"), ("imdbid", "320037")]),
                search("tv-imdb-long", &[("t", "tvsearch"), ("imdbid", "tt12345678")]),
                search("tv-tvdb", &[("t", "tvsearch"), ("tvdbid", "71998"), ("q", "Some Show")]),
                search("tv-imdb-bad", &[("t", "tvsearch"), ("imdbid", "ttabc"), ("q", "Some Show")]),
            ],
        },
        Group {
            name: "modes-d",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("movie-rss", &[("t", "movie")]),
                search("movie-q", &[("t", "movie"), ("q", "Some Film")]),
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt0111161")]),
                search("movie-imdb-q", &[("t", "movie"), ("imdbid", "tt0111161"), ("q", "Some Film")]),
                search("movie-q-dots", &[("t", "movie"), ("q", "Some.Film (2020)")]),
                search("movie-year", &[("t", "movie"), ("q", "Some Film"), ("year", "2020")]),
                search("movie-tmdb", &[("t", "movie"), ("tmdbid", "278"), ("q", "Some Film")]),
            ],
        },
        Group {
            name: "modes-e",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("music-rss", &[("t", "music")]),
                search("music-q", &[("t", "music"), ("q", "Some Album")]),
                search("music-artist", &[("t", "music"), ("artist", "Some Artist")]),
                search("book-q", &[("t", "book"), ("q", "Some Book")]),
                search("book-author", &[("t", "book"), ("author", "Some Author")]),
                search("search-imdb", &[("t", "search"), ("imdbid", "tt0111161")]),
            ],
        },
        // One site id is sent, several are `0` (a child asks its parent too).
        Group {
            name: "cats-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows_full()) },
                Step::Add { force: false },
                search("movies", &[("t", "search"), ("cat", "2000")]),
                search("movies-bluray", &[("t", "search"), ("cat", "2050")]),
                search("movies-hd", &[("t", "search"), ("cat", "2040")]),
                search("tv", &[("t", "search"), ("cat", "5000")]),
                search("tv-hd", &[("t", "tvsearch"), ("q", "Some Show"), ("cat", "5040")]),
                search("anime", &[("t", "search"), ("cat", "5070")]),
            ],
        },
        Group {
            name: "cats-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows_full()) },
                Step::Add { force: false },
                search("doc", &[("t", "search"), ("cat", "5080")]),
                search("sport", &[("t", "search"), ("cat", "5060")]),
                search("lossless", &[("t", "search"), ("cat", "3040")]),
                search("music-video", &[("t", "search"), ("cat", "3030")]),
                search("audio", &[("t", "music"), ("cat", "3000")]),
                search("xxx", &[("t", "search"), ("cat", "6000")]),
                search("xxx-child", &[("t", "search"), ("cat", "6010")]),
            ],
        },
        Group {
            name: "cats-c",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows_full()) },
                Step::Add { force: false },
                search("other", &[("t", "search"), ("cat", "8000")]),
                search("custom", &[("t", "search"), ("cat", "100010")]),
                search("custom-two", &[("t", "search"), ("cat", "100010,100012")]),
                search("custom-unknown", &[("t", "search"), ("cat", "100099")]),
                search("unmapped", &[("t", "search"), ("cat", "7020")]),
                search("part-mapped", &[("t", "search"), ("cat", "7020,3040")]),
                search("custom-and-parent", &[("t", "search"), ("cat", "100002,2000")]),
                search("movie-cat", &[("t", "movie"), ("q", "Some Film"), ("cat", "2050")]),
            ],
        },
        // The site has no paging.
        Group {
            name: "paging",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&many(60)) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("page-2", &[("t", "search"), ("offset", "50"), ("limit", "50")]),
                search("offset-only", &[("t", "search"), ("offset", "50")]),
                search("limit-10", &[("t", "search"), ("limit", "10")]),
            ],
        },
        Group {
            name: "rows",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows_full()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "Some Film")]),
                search("tv", &[("t", "tvsearch"), ("q", "Some Show")]),
                search("movies", &[("t", "movie"), ("cat", "2000")]),
                Step::Stored,
                Step::Grab { item: 1 },
                Step::Test,
            ],
        },
        Group {
            name: "cookie-spaces",
            settings: vec![("cookie", json!(format!("  uid=4321 ;  {PASS} ; ")))],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
            ],
        },
        Group {
            name: "cookie-one",
            settings: vec![("cookie", json!(PASS))],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "cookie-attrs",
            settings: vec![(
                "cookie",
                json!(format!("uid=4321; path=/; {PASS}; domain=.bit-hdtv.com; expires=Thu, 01 Jan 2030 00:00:00 GMT")),
            )],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "cookie-equals",
            settings: vec![("cookie", json!(format!("cf=a=b==; {PASS}; x")))],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "cookie-repeat",
            settings: vec![("cookie", json!(format!("pass=old; uid=1; {PASS}")))],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "cookie-refused",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: refused() },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("rss", &[("t", "search")]),
                Step::Site { site: site(&few()) },
                search("after", &[("t", "search"), ("q", "Some Film")]),
                Step::Test,
            ],
        },
        Group {
            name: "cookie-ended",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("first", &[("t", "search")]),
                Step::Site { site: refused() },
                search("ended", &[("t", "search"), ("q", "Some Film")]),
                Step::Grab { item: 0 },
                Step::Test,
            ],
        },
        Group {
            name: "add-empty",
            settings: creds(&[]),
            steps: vec![Step::Site { site: site(&[]) }, Step::Add { force: false }],
        },
    ];
    for (name, settings, force) in [
        ("add-none", Vec::new(), false),
        ("add-blank", vec![("cookie", json!("  "))], false),
        ("add-none-force", Vec::new(), true),
    ] {
        g.push(Group { name, settings, steps: vec![Step::Site { site: site(&few()) }, Step::Add { force }] });
    }
    let files: [(&'static str, Value); 8] = [
        ("grab-403", json!({"status": 403, "content_type": "text/html", "body": "<html>Forbidden</html>"})),
        ("grab-404", json!({"status": 404, "content_type": "text/html", "body": "<html>Not found</html>"})),
        ("grab-500", json!({"status": 500, "content_type": "text/html", "body": "<html>Error</html>"})),
        ("grab-html", json!({"status": 200, "content_type": HTML, "body": LOGIN_PAGE})),
        ("grab-bad", json!({"status": 200, "content_type": "application/x-bittorrent", "body": BAD_TORRENT})),
        (
            "grab-magnet",
            json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "magnet:?xt=urn:btih:0000000000000000000000000000000000000079&dn=x"]], "body": ""}),
        ),
        (
            "grab-redirect",
            json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "{BASE}files/moved.torrent"]], "body": ""}),
        ),
        (
            "grab-login",
            json!({"status": 302, "content_type": HTML, "headers": [["Location", "login.php"]], "body": ""}),
        ),
    ];
    for (name, route) in files {
        let mut s = site_all(PASS, search_route(200, HTML, &page(&few())), &few(), Some(route));
        if name == "grab-redirect" {
            s["routes"].as_array_mut().expect("routes").insert(0, json!({"path": "files/moved.torrent", "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
        }
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Site { site: s },
                Step::Grab { item: 0 },
                Step::Site { site: site(&few()) },
                search("after", &[("t", "search"), ("q", "Some Film")]),
            ],
        });
    }
    let redirect = |to: &str| json!({"method": "GET", "path": SEARCH, "status": 302, "content_type": HTML, "headers": [["Location", to]], "body": "", "needs_session": true});
    let latin1 = {
        let mut route = search_route(
            200,
            "text/html",
            &page(&[r(3001, "7", "Caf\u{e9} Cr\u{e8}me 2020 1080p", "2026-11-18<br>12:00:00")]),
        );
        route["body_latin1"] = json!(true);
        route
    };
    let failing: [(&'static str, Value); 20] = [
        ("e400", search_route(400, HTML, &page(&few()))),
        ("e403", search_route(403, HTML, "<html>Forbidden</html>")),
        ("e404", search_route(404, HTML, &page(&few()))),
        ("e429", search_route(429, HTML, "<html>Slow down</html>")),
        ("e500", search_route(500, HTML, "<html>Server Error</html>")),
        ("e500-page", search_route(500, HTML, &page(&few()))),
        ("e503", search_route(503, HTML, "<html>Down</html>")),
        ("redirect-login", redirect("login.php")),
        ("redirect-other", redirect("index.php")),
        ("logged-out", search_route(200, HTML, LOGIN_PAGE)),
        ("maintenance", search_route(200, HTML, "<html>Site maintenance</html>")),
        ("no-table", search_route(200, HTML, &logged_in(&format!("{FORM}<br><p>Nothing found!</p>")))),
        ("header-only", search_route(200, HTML, &logged_in(&table("")))),
        ("empty-body", search_route(200, HTML, "")),
        ("json", search_route(200, "application/json", r#"{"status":"failure","error":"bad cookie"}"#)),
        ("no-type", search_route(200, "", &page(&few()))),
        ("latin1", latin1),
        (
            "utf8",
            search_route(
                200,
                HTML,
                &page(&[r(3002, "7", "Caf\u{e9} \u{65e5}\u{672c} 2020 1080p", "2026-11-18<br>12:00:00")]),
            ),
        ),
        (
            "utf8-type-latin1",
            search_route(
                200,
                "text/html; charset=iso-8859-1",
                &page(&[r(3003, "7", "Na\u{ef}ve 2020 1080p", "2026-11-18<br>12:00:00")]),
            ),
        ),
        (
            "login-form-and-table",
            search_route(
                200,
                HTML,
                &format!(
                    "<html><body>{}{}</body></html>",
                    LOGIN_PAGE.replace("<!DOCTYPE html>", ""),
                    table(&rows(&few()))
                ),
            ),
        ),
    ];
    for (name, route) in failing {
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site_with(route) },
                search("keyword", &[("t", "search"), ("q", "Some Film")]),
                Step::Site { site: site(&few()) },
                search("after", &[("t", "search"), ("q", "Some Film")]),
            ],
        });
    }
    // Each in a group of its own: a failure backs the indexer off.
    let variants: Vec<Variant> = vec![
        ("bg-free", |r| r.bg = Some("#FFFF99")),
        ("bg-free-double", |r| r.bg = Some("#CCFF99")),
        ("bg-double", |r| r.bg = Some("#DDDDDD")),
        ("bg-lower", |r| r.bg = Some("#ffff99")),
        ("bg-spaces", |r| r.bg = Some(" #FFFF99 ")),
        ("bg-other", |r| r.bg = Some("#FFFFFF")),
        ("cat-none", |r| r.cat = String::new()),
        ("cat-text-only", |r| r.cat = "Movies".into()),
        ("cat-unknown", |r| r.cat = cat_link("99")),
        ("cat-no-query", |r| r.cat = "<a href=\"torrents.php\">x</a>".into()),
        ("cat-no-href", |r| r.cat = "<a name=\"c\">x</a>".into()),
        ("cat-span", |r| r.cat = format!("<span>Movies</span>{}", cat_link("7"))),
        ("cat-text", |r| r.cat = cat_link("abc")),
        ("cat-second-arg", |r| r.cat = "<a href=\"torrents.php?incldead=1&amp;cat=10\">x</a>".into()),
        ("cat-absolute", |r| r.cat = "<a href=\"https://www.bit-hdtv.com/torrents.php?cat=10\">x</a>".into()),
        ("cat-rooted", |r| r.cat = "<a href=\"/torrents.php?cat=10\">x</a>".into()),
        ("cat-xxx", |r| r.cat = cat_link("11")),
        ("cat-other", |r| r.cat = cat_link("9")),
        ("title-entities", |r| {
            r.name = format!(
                "<a href=\"{{BASE}}details.php?id={}\" title=\"Rock &amp; Roll &quot;Live&quot; “Quotes” ’n 2020 1080p\">Rock</a>",
                r.id
            ) + &download_link(r.id)
        }),
        ("title-spaces", |r| r.name = title_link(r.id, "  Some  Film   2020 1080p  ") + &download_link(r.id)),
        ("title-blank", |r| r.name = title_link(r.id, "   ") + &download_link(r.id)),
        ("title-none", |r| {
            r.name =
                format!("<a href=\"{{BASE}}details.php?id={}\"><b>Some Film 2020</b></a>", r.id) + &download_link(r.id)
        }),
        ("title-text-differs", |r| {
            r.name = format!(
                "<a href=\"{{BASE}}details.php?id={}\" title=\"Some Film 2020 1080p BluRay\"><b>Some Film 2020...</b></a>",
                r.id
            ) + &download_link(r.id)
        }),
        ("title-no-link", |r| r.name = format!("<b>Some Film 2020</b>{}", download_link(r.id))),
        ("title-download-first", |r| r.name = download_link(r.id) + &title_link(r.id, "Some Film 2020 1080p")),
        ("details-relative", |r| {
            r.name = format!(
                "<a href=\"details.php?id={}\" title=\"Some Film 2020 1080p\">x</a>{}",
                r.id,
                download_link(r.id)
            )
        }),
        ("details-rooted", |r| {
            r.name = format!(
                "<a href=\"/details.php?id={}&amp;hit=1\" title=\"Some Film 2020 1080p\">x</a>{}",
                r.id,
                download_link(r.id)
            )
        }),
        ("details-other-host", |r| {
            r.name = format!(
                "<a href=\"https://mirror.test/details.php?id={}\" title=\"Some Film 2020 1080p\">x</a>{}",
                r.id,
                download_link(r.id)
            )
        }),
        ("details-none", |r| r.name = format!("<a title=\"Some Film 2020 1080p\">x</a>{}", download_link(r.id))),
        ("download-none", |r| r.name = title_link(r.id, "Some Film 2020 1080p")),
        ("download-rooted", |r| {
            r.name = format!("{}<a href=\"/download.php?id={}\">DL</a>", title_link(r.id, "Some Film 2020 1080p"), r.id)
        }),
        ("download-absolute", |r| {
            r.name = format!(
                "{}<a href=\"{{BASE}}download.php?id={}\">DL</a>",
                title_link(r.id, "Some Film 2020 1080p"),
                r.id
            )
        }),
        ("download-elsewhere", |r| {
            r.name = title_link(r.id, "Some Film 2020 1080p");
            r.files = "<a href=\"download.php?id=1001\">3</a>";
        }),
        ("download-case", |r| {
            r.name = format!("{}<a href=\"Download.php?id={}\">DL</a>", title_link(r.id, "Some Film 2020 1080p"), r.id)
        }),
        ("files-text", |r| r.files = "n/a"),
        ("files-big", |r| r.files = "3000000000"),
        ("size-mib", |r| r.size = "1,234.56 MiB"),
        ("size-tb", |r| r.size = "1.5 TB"),
        ("size-bytes", |r| r.size = "123456 bytes"),
        ("size-text", |r| r.size = "unknown"),
        ("size-blank", |r| r.size = ""),
        ("size-space", |r| r.size = "8.74 GB"),
        ("date-space", |r| r.date = "2026-11-21 18:45:00"),
        ("date-none", |r| r.date = ""),
        ("date-no-seconds", |r| r.date = "2026-11-21<br>18:45"),
        ("date-padded", |r| r.date = "  2026-11-21<br>18:45:00  "),
        ("date-feb-30", |r| r.date = "2026-02-30<br>10:00:00"),
        ("date-hour-24", |r| r.date = "2026-11-21<br>24:00:00"),
        ("date-dmy", |r| r.date = "21-11-2026<br>18:45:00"),
        ("date-nested", |r| r.date = "<span>2026-11-21</span><br><b>18:45:00</b>"),
        ("seeders-text", |r| r.seeders = "-"),
        ("leechers-text", |r| r.leechers = "n/a"),
        ("grabs-text", |r| r.grabs = "---"),
        ("counts-commas", |r| {
            r.seeders = "1,234";
            r.leechers = " 5 ";
            r.grabs = "12,345";
        }),
        ("counts-dots", |r| {
            r.seeders = "1.234";
            r.grabs = "2.5";
        }),
        ("counts-linked", |r| {
            r.seeders = "<a href=\"peerlist.php?id=1\"><font color=\"#00ff00\">7</font></a>";
            r.leechers = "<a href=\"peerlist.php?id=1\">2</a>";
        }),
        ("seeders-big", |r| r.seeders = "3000000000"),
        ("seeders-neg", |r| r.seeders = "-3"),
    ];
    for (name, change) in variants {
        let mut rs = rows_full();
        change(&mut rs[0]);
        g.push(variant_group(name, site(&rs)));
    }
    let full = rows_full();
    let needseed_table = format!(
        "<table id=\"needseed\" width=\"100%\"><tr><td>Needs seed</td></tr>{}</table>",
        row(&r(3101, "7", "Needs Seed 2019 1080p", "2026-11-01<br>00:00:00"))
    );
    let shapes: [(&'static str, String); 14] = [
        ("row-twice", logged_in(&table(&format!("{}{}", rows(&full), row(&full[0]))))),
        (
            "row-short",
            logged_in(&table(&format!(
                "<tr><td></td><td>{}</td><td>{}</td></tr>{}",
                cat_link("7"),
                title_link(9, "Short 2020"),
                rows(&full)
            ))),
        ),
        ("row-spacer", logged_in(&table(&format!("<tr><td colspan=\"11\">&nbsp;</td></tr>{}", rows(&full))))),
        ("no-header", logged_in(&format!("{FORM}<br><table width=\"100%\">{}</table>", rows(&full)))),
        (
            "thead",
            logged_in(&format!(
                "{FORM}<br><table width=\"100%\"><thead>{HEADER}</thead><tbody>{}</tbody></table>",
                rows(&full)
            )),
        ),
        (
            "two-tbodies",
            logged_in(&format!(
                "{FORM}<br><table width=\"100%\"><tbody>{HEADER}{}</tbody><tbody>{}</tbody></table>",
                rows(&full[..2]),
                rows(&full[2..])
            )),
        ),
        ("th-header", logged_in(&table(&rows(&full)).replace("<td class=\"colhead\">", "<th class=\"colhead\">"))),
        (
            "needseed-inside",
            logged_in(&format!("<div id=\"needseed\">{FORM}<br>{needseed_table}</div>{}", table(&rows(&full)))),
        ),
        (
            "needseed-between",
            logged_in(&format!("{FORM}{needseed_table}<br><table width=\"100%\">{HEADER}{}</table>", rows(&full))),
        ),
        ("needseed-row", logged_in(&table(&rows(&full).replacen("<tr>", "<tr id=\"needseed\">", 1)))),
        ("no-break", logged_in(&format!("{FORM}<table width=\"100%\">{HEADER}{}</table>", rows(&full)))),
        ("text-break", logged_in(&format!("{FORM}\n<br>\n<table width=\"100%\">{HEADER}{}</table>", rows(&full)))),
        ("align-upper", logged_in(&table(&rows(&full)).replacen("align=\"center\"", "align=\"CENTER\"", 1))),
        (
            "two-forms",
            logged_in(&format!(
                "{FORM}<br><table class=\"news\"><tr><td>News</td></tr></table>{}",
                table(&rows(&full))
            )),
        ),
    ];
    for (name, body) in shapes {
        g.push(variant_group(name, site_all(PASS, search_route(200, HTML, &body), &full, None)));
    }
    g
}

type Variant = (&'static str, fn(&mut R));

/// A group whose search gets `site` (the add on a working site first).
fn variant_group(case: &'static str, site_then: Value) -> Group {
    Group {
        name: case,
        settings: creds(&[]),
        steps: vec![
            Step::Site { site: site(&few()) },
            Step::Add { force: false },
            Step::Site { site: site_then },
            search(case, &[("t", "search")]),
        ],
    }
}

fn clocked() -> Vec<Group> {
    let q = |case: &'static str| search(case, &[("t", "search"), ("q", "Some Film")]);
    let failing = |status: u16, body: &str, retry_after: Option<&str>| {
        let mut r = search_route(status, HTML, body);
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
        group("c-403", failing(403, "<html>Forbidden</html>", None)),
        group("c-429", failing(429, "<html>Slow down</html>", None)),
        group("c-429-after", failing(429, "<html>Slow down</html>", Some("120"))),
        group("c-503", failing(503, "<html>Down</html>", None)),
        group("c-refused", refused()),
        group("c-date-bad", {
            let mut rs = few();
            rs[0].date = "2026-02-30<br>10:00:00";
            site(&rs)
        }),
    ]
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::{Phase, digest};
    use super::PASS;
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
            "the model changed: `cargo xt compare native bithdtv`"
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
        s["upstream"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|u| {
                format!("{} {} {}", u["method"].as_str().unwrap_or(""), u["uri"].as_str().unwrap_or(""), u["status"])
            })
            .collect()
    }

    /// Prowlarr's requests (what dredgr's BitHDTV is built on): the term's dots and spaces kept,
    /// an IMDb id instead of the term with `options=4`, one category or `0` (2050 asks its
    /// parent's `7` too), no paging; the cookie without a `Set-Cookie`'s attributes.
    #[test]
    fn bithdtv_asks_as_observed() {
        let doc = golden(Phase::Cases);
        let one = |g: &str, case: &str| asked(step(&doc, g, "search", Some(case)));
        assert_eq!(one("modes-a", "q-dots"), ["GET /torrents.php?cat=0&search=Some.Film.2020&options=0 200"]);
        assert_eq!(one("modes-c", "tv-imdb-q"), ["GET /torrents.php?cat=0&search=tt0320037&options=4 200"]);
        assert_eq!(one("cats-a", "movies-bluray"), ["GET /torrents.php?cat=0&search=&options=0 200"]);
        assert_eq!(one("cats-b", "lossless"), ["GET /torrents.php?cat=6&search=&options=0 200"]);
        assert_eq!(one("paging", "page-2"), Vec::<String>::new());
        let rss = &step(&doc, "cookie-attrs", "search", Some("rss"))["upstream"][0];
        assert!(
            rss["headers"]
                .as_array()
                .expect("headers")
                .iter()
                .any(|h| h[0] == "cookie" && h[1].as_str() == Some(format!("uid=4321; {PASS}").as_str()))
        );
    }

    /// What Prowlarr fails and what it answers empty (the declared differences' evidence).
    #[test]
    fn bithdtv_failures_as_observed() {
        let doc = golden(Phase::Cases);
        let status = |g: &str, case: &str| step(&doc, g, "search", Some(case))["status"].as_u64();
        for (g, want) in [
            ("details-relative", 429),
            ("download-none", 429),
            ("date-space", 429),
            ("row-spacer", 429),
            ("details-rooted", 200),
            ("align-upper", 200),
        ] {
            assert_eq!(status(g, g), Some(want), "{g}");
        }
        for (g, case) in [("logged-out", "keyword"), ("redirect-login", "keyword"), ("cookie-ended", "ended")] {
            assert_eq!(status(g, case), Some(200), "{g}");
            assert!(step(&doc, g, "search", Some(case))["items"].as_array().is_none_or(Vec::is_empty), "{g}");
        }
        assert_eq!(
            step(&doc, "details-rooted", "search", Some("details-rooted"))["items"][0]["guid"].as_str(),
            Some("file:///details.php%3Fid=1001&hit=1")
        );
        assert_eq!(step(&doc, "cookie-refused", "add", None)["status"].as_u64(), Some(400));
    }
}
