//! ImmortalSeed: the model of its pages and the case table. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/ImmortalSeed.cs` speaks it: a login by form, `POST <base>takelogin.php`
//! with `username` and `password`, redirects followed; logged in when the page holds `logout.php`,
//! otherwise "ImmortalSeed Auth Failed". Every search is `GET
//! <base>browse.php?category=0&include_dead_torrents=yes&sort=added &order=desc`, a term adding
//! `do=search&keywords=<term>&search_type=t_name` (the term's runs of space to `.` and `_` one
//! space), the site categories asked `selectedcats2=<id>,<id>`; a page without `logout.php` means
//! the session ended (log in, ask once more). Rows: `table#sortabletable > tbody > tr` with a
//! details link, cells by position: the category link (`browse.php?category=<id>`), the name cell
//! (the details link in a `div`, the tooltip's first `div` the whole name and its second the
//! genres, the free leech images, the date in the last `div`, `yyyy-MM-dd hh:mm tt`), the download
//! link, comments, size, snatches, seeders and leechers; free leech, silver and x2 from images'
//! `title`. No account and no public page here: the markup beyond what Prowlarr's parser reads is
//! assumed.
//!
//! The credentials and cookies are fake.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "immortalseed",
    implementation: "ImmortalSeed",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

pub(super) const USER: &str = "dredgr-user";
pub(super) const PASS: &str = "dredgr-pass-fake-0000-0013";
const SESSION: &str = "tsue_member=dredgr-session-fake-0001";
const SESSION2: &str = "tsue_member=dredgr-session-fake-0002";

pub(super) const LOGIN: &str = "takelogin.php";
pub(super) const SEARCH: &str = "browse.php";

fn creds(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("username", json!(USER)), ("password", json!(PASS))];
    s.extend(extra.iter().cloned());
    s
}

/// A torrent row: its cells' contents as the site writes them.
#[derive(Clone)]
struct R {
    id: u32,
    /// The first cell's inside (the category link).
    cat: String,
    /// The second cell's inside (the details link, the tooltip, the images, the date).
    name: String,
    /// The third cell's inside (the download link).
    download: String,
    size: &'static str,
    grabs: &'static str,
    seeders: &'static str,
    leechers: &'static str,
}

fn cat_link(cat: &str) -> String {
    format!(
        "<a href=\"browse.php?category={cat}\"><img src=\"{{BASE}}pic/categories/{cat}.png\" alt=\"cat\" border=\"0\"></a>"
    )
}

fn download_link(id: u32) -> String {
    format!(
        "<a href=\"{{BASE}}download.php?id={id}\"><img src=\"{{BASE}}pic/download.png\" title=\"Download\" alt=\"DL\"></a>"
    )
}

/// The details link in its `div`, the name shortened as the site shows it.
fn details(id: u32, shown: &str) -> String {
    format!("<div style=\"float: left;\"><a href=\"{{BASE}}details.php?id={id}\" class=\"tooltip\">{shown}</a></div>")
}

fn tooltip(title: &str, genres: &str) -> String {
    format!("<div class=\"tooltip-content\"><div>{title}</div><div>{genres}</div></div>")
}

fn img(title: &str) -> String {
    format!("<img src=\"{{BASE}}pic/flag.png\" title=\"{title}\" alt=\"flag\">")
}

const FREE: &str = "Free Torrent";
const DATE: &str = "2026-11-21 06:45 PM";

fn date_div(date: &str) -> String {
    format!("<div>{date} by <a href=\"{{BASE}}userdetails.php?id=5\">uploader</a></div>")
}

fn name_full(id: u32, title: &str, genres: &str, extra: &str, date: &str) -> String {
    let shown: String = title.chars().take(30).collect();
    format!(
        "{}{}<div style=\"float: right;\">{extra}</div>{}",
        details(id, &shown),
        tooltip(title, genres),
        date_div(date)
    )
}

fn name(id: u32, title: &str, extra: &str) -> String {
    name_full(id, title, "Drama | Action", extra, DATE)
}

fn r(id: u32, cat: &str, title: &str, date: &str) -> R {
    R {
        id,
        cat: cat_link(cat),
        name: name_full(id, title, "Drama | Action", "", date),
        download: download_link(id),
        size: "8.74 GB",
        grabs: "40",
        seeders: "12",
        leechers: "3",
    }
}

fn rows_full() -> Vec<R> {
    let mut v = vec![
        r(1001, "59", "Some Film 2020 2160p UHD BluRay HEVC DTS-HD MA 7.1-GRP", "2026-11-21 06:45 PM"),
        r(1002, "16", "Some Film 2020 1080p BluRay DTS x264-GRP", "2026-11-20 07:05 AM"),
        r(1003, "8", "Some Show S01E02 1080p WEB-DL DD5.1 H.264-GRP", "2026-11-19 11:59 PM"),
        r(1004, "4", "Some Show S01 1080p WEB-DL DDP5.1 H.264-GRP", "2026-10-01 12:00 AM"),
        r(1005, "37", "Some Artist - Some Album 2020 FLAC", "2025-01-15 12:30 PM"),
        r(1006, "26", "Some Game v1.0-GRP", "2024-12-31 09:00 AM"),
        r(1007, "22", "Some Author - Some Book 2023 EPUB", "2023-02-02 02:02 AM"),
        r(1008, "3", "Some Nuked Release 2022", "2022-03-10 10:10 PM"),
    ];
    v[0].name = name(1001, "Some Film 2020 2160p UHD BluRay HEVC DTS-HD MA 7.1-GRP", &img("Free Torrent"));
    v[1].name = name(1002, "Some Film 2020 1080p BluRay DTS x264-GRP", &img("Silver Torrent"));
    v[2].name = name(
        1003,
        "Some Show S01E02 1080p WEB-DL DD5.1 H.264-GRP",
        &format!("{}{}", img("Sitewide Free Torrent"), img("x2 Torrent")),
    );
    v[3].name = name(1004, "Some Show S01 1080p WEB-DL DDP5.1 H.264-GRP", &img("x2 Torrent"));
    v[3].grabs = "0";
    v[5].size = "512.5 MB";
    v
}

fn few() -> Vec<R> {
    rows_full().into_iter().take(3).collect()
}

fn many(n: u32) -> Vec<R> {
    (0..n).map(|i| r(2000 + i, "16", "Many Film 2020 1080p BluRay x264-GRP", "2026-11-18 12:00 PM")).collect()
}

fn row(r: &R) -> String {
    let mut s = String::from("<tr>");
    s += &format!("<td class=\"unsortable2\" align=\"center\" width=\"36\">{}</td>", r.cat);
    s += &format!("<td class=\"unsortable2\" align=\"left\">{}</td>", r.name);
    s += &format!("<td class=\"unsortable2\" align=\"center\">{}</td>", r.download);
    s += "<td class=\"unsortable2\" align=\"center\">0</td>";
    s += &format!("<td class=\"unsortable2\" align=\"center\">{}</td>", r.size);
    s += &format!("<td class=\"unsortable2\" align=\"center\">{}</td>", r.grabs);
    s += &format!("<td class=\"unsortable2\" align=\"center\">{}</td>", r.seeders);
    s += &format!("<td class=\"unsortable2\" align=\"center\">{}</td>", r.leechers);
    s + "</tr>"
}

/// The header row (no details link: passed over).
const HEADER: &str = "<tr><td class=\"thead\">Type</td><td class=\"thead\">Name</td><td class=\"thead\">DL</td><td class=\"thead\">C</td><td class=\"thead\">Size</td><td class=\"thead\">Snatched</td><td class=\"thead\">Seeders</td><td class=\"thead\">Leechers</td></tr>";

fn rows(rs: &[R]) -> String {
    rs.iter().map(row).collect()
}

/// A logged-in page (the menu's `logout.php`), `content` below it.
fn logged_in(content: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><title>ImmortalSeed :: Browse</title></head><body><div id=\"menu\"><a href=\"{{BASE}}index.php\">Home</a> <a href=\"{{BASE}}browse.php\">Browse</a> <a href=\"{{BASE}}usercp.php\">Control Panel</a> <a href=\"{{BASE}}logout.php\">Logout</a></div>{content}</body></html>"
    )
}

fn table(body: &str) -> String {
    format!(
        "<table id=\"sortabletable\" border=\"0\" cellspacing=\"0\" cellpadding=\"5\" width=\"100%\"><tbody>{HEADER}{body}</tbody></table>"
    )
}

fn page(rs: &[R]) -> String {
    logged_in(&table(&rows(rs)))
}

const HTML: &str = "text/html; charset=utf-8";

fn login_page(error: Option<&str>) -> String {
    let e = error.map_or(String::new(), |e| format!("<div class=\"error\">{e}</div>"));
    format!(
        "<!DOCTYPE html><html><head><title>ImmortalSeed :: Login</title></head><body>{e}<form method=\"post\" action=\"takelogin.php\"><input type=\"text\" name=\"username\"><input type=\"password\" name=\"password\"><input type=\"submit\" value=\"Login\"></form><a href=\"recover.php\">Recover</a></body></html>"
    )
}

/// The route of every search answered `status` with `body`, needing the session.
fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": SEARCH, "status": status, "content_type": content_type, "body": body, "needs_session": true})
}

/// The login route: a redirect to the home page with the session cookie.
fn login_ok() -> Value {
    json!({"method": "POST", "path": LOGIN, "status": 302, "content_type": HTML, "headers": [["Location", "index.php"]], "body": "", "login": true})
}

/// The login page again with the error: the answer to wrong credentials (no cookie).
fn login_wrong() -> Value {
    json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": login_page(Some("Invalid username or password!"))})
}

/// The site: `login` its login route, `cookie` its session, `search` the answer to every search,
/// a file at `download.php?id=<id>` for every row of `rs` and the full rows (`file`: those routes'
/// answer, the session needed), the home and login pages, pages without the session the login
/// page.
fn site_full(login: Value, cookie: &str, search: Value, rs: &[R], file: Option<Value>) -> Value {
    let mut routes = vec![login];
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
    routes.push(
        json!({"method": "GET", "path": "login.php", "status": 200, "content_type": HTML, "body": login_page(None)}),
    );
    routes.push(json!({"method": "GET", "path": "", "status": 200, "content_type": HTML, "body": logged_in("<p>News</p>"), "needs_session": true}));
    routes.push(json!({"method": "GET", "path": "index.php", "status": 200, "content_type": HTML, "body": logged_in("<p>News</p>"), "needs_session": true}));
    routes.push(search);
    json!({"kind": "json", "total": 0, "routes": routes,
        "session": {"cookie": cookie, "logged_out": {"status": 200, "content_type": HTML, "body": login_page(None)}}})
}

fn site_login(login: Value, cookie: &str) -> Value {
    site_full(login, cookie, search_route(200, HTML, &page(&few())), &[], None)
}

fn site_with(search: Value) -> Value {
    site_full(login_ok(), SESSION, search, &[], None)
}

fn site(rs: &[R]) -> Value {
    site_full(login_ok(), SESSION, search_route(200, HTML, &page(rs)), rs, None)
}

fn groups() -> Vec<Group> {
    let q = |case: &'static str, text: &'static str| search(case, &[("t", "search"), ("q", text)]);
    let mut g = vec![
        // Split so they run at once: Prowlarr waits 5 s between requests.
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
                q("q-punct", "Some Film (2020) [x] a_b c-d e,f g!h #1 $2 'q' \"r\" *s+ t/u ~v :w"),
            ],
        },
        Group {
            name: "modes-a2",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                q("q-special", "Café & co +1 a’b–c 100% 日本"),
                q("q-range", "a!b\"c#d$e%f&g'h(i)j*k+l,m-n.o/p:q;r<s=t>u?v@w[x]y^z_{|}~"),
                q("spaces", "  lead  and   trail  "),
                q("short", "a"),
                q("only-punct", " -._ "),
                search("search-imdb", &[("t", "search"), ("imdbid", "tt0111161")]),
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
            ],
        },
        Group {
            name: "modes-b2",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("tv-date", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "2026"), ("ep", "11/28")]),
                search("tv-dots", &[("t", "tvsearch"), ("q", "Some.Show.US"), ("season", "1")]),
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt0111161")]),
                search("tv-tvdb", &[("t", "tvsearch"), ("tvdbid", "81189"), ("season", "1")]),
                search(
                    "tv-imdb-q-ep",
                    &[("t", "tvsearch"), ("imdbid", "tt0111161"), ("q", "Some Show"), ("season", "1"), ("ep", "2")],
                ),
            ],
        },
        Group {
            name: "modes-c",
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
            ],
        },
        Group {
            name: "modes-d",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("music-rss", &[("t", "music")]),
                search("music-q", &[("t", "music"), ("q", "Some Album")]),
                search("music-artist", &[("t", "music"), ("artist", "Some Artist")]),
                search("book-rss", &[("t", "book")]),
                search("book-q", &[("t", "book"), ("q", "Some Book")]),
                search("book-author", &[("t", "book"), ("author", "Some Author")]),
            ],
        },
        // Every site id is asked, a parent's children too, as `selectedcats2=<id>,<id>`.
        Group {
            name: "cats-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows_full()) },
                Step::Add { force: false },
                search("movies", &[("t", "search"), ("cat", "2000")]),
                search("movies-uhd", &[("t", "search"), ("cat", "2045")]),
                search("movies-foreign", &[("t", "search"), ("cat", "2010")]),
                search("tv", &[("t", "search"), ("cat", "5000")]),
                search("tv-hd", &[("t", "tvsearch"), ("q", "Some Show"), ("cat", "5040")]),
                search("tv-and-movies", &[("t", "search"), ("cat", "5000,2000")]),
            ],
        },
        Group {
            name: "cats-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows_full()) },
                Step::Add { force: false },
                search("audio", &[("t", "search"), ("cat", "3000")]),
                search("pc", &[("t", "search"), ("cat", "4000")]),
                search("books", &[("t", "search"), ("cat", "7000")]),
                search("console", &[("t", "search"), ("cat", "1000")]),
                search("other", &[("t", "search"), ("cat", "8000")]),
                search("custom", &[("t", "search"), ("cat", "100016")]),
            ],
        },
        Group {
            name: "cats-c",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows_full()) },
                Step::Add { force: false },
                search("custom-two", &[("t", "search"), ("cat", "100016,100008")]),
                search("custom-unknown", &[("t", "search"), ("cat", "100099")]),
                search("unmapped", &[("t", "search"), ("cat", "6000")]),
                search("part-mapped", &[("t", "search"), ("cat", "3030,6000")]),
                search("custom-and-parent", &[("t", "search"), ("cat", "100016,2000")]),
                search("movie-cat", &[("t", "movie"), ("q", "Some Film"), ("cat", "2030")]),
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
                search("movies", &[("t", "movie"), ("cat", "2000")]),
                Step::Grab { item: 1 },
            ],
        },
        // Free leech only asks no filter of the site: the rows that are not free are left out.
        Group {
            name: "freeleech",
            settings: creds(&[("freeleechOnly", json!(true))]),
            steps: vec![
                Step::Site { site: site(&rows_full()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "Some Film"), ("cat", "2000")]),
            ],
        },
        Group {
            name: "login",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Stored,
                search("first", &[("t", "search")]),
                search("second", &[("t", "search"), ("q", "Some Film")]),
                Step::Site { site: site_full(login_ok(), SESSION2, search_route(200, HTML, &page(&few())), &[], None) },
                search("renewed", &[("t", "search"), ("q", "Some Film")]),
                Step::Stored,
                Step::Grab { item: 0 },
                Step::Test,
            ],
        },
        Group {
            name: "login-200",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_login(
                        json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": logged_in("<p>Welcome</p>"), "login": true}),
                        SESSION,
                    ),
                },
                Step::Add { force: false },
                Step::Stored,
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "login-no-cookie",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_login(
                        json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": logged_in("<p>Welcome</p>")}),
                        SESSION,
                    ),
                },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "creds-escape",
            settings: vec![("username", json!(" a&b=c d+e ")), ("password", json!("p%w&x=y ü é Ł日本😀"))],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "login-wrong",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site_login(login_wrong(), SESSION) },
                Step::Add { force: false },
                Step::Site { site: site(&few()) },
                Step::Retry,
                Step::Site { site: site_login(login_wrong(), SESSION2) },
                search("after", &[("t", "search"), ("q", "Some Film")]),
                Step::Test,
            ],
        },
        Group {
            name: "login-wrong-force",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site_login(login_wrong(), SESSION) },
                Step::Add { force: true },
                search("rss", &[("t", "search")]),
                Step::Stored,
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
        ("add-user-only", vec![("username", json!(USER))], false),
        ("add-blank", vec![("username", json!("  ")), ("password", json!("  "))], false),
        ("add-none-force", Vec::new(), true),
    ] {
        g.push(Group { name, settings, steps: vec![Step::Site { site: site(&few()) }, Step::Add { force }] });
    }
    let post = |status: u16, body: String, headers: Value| json!({"method": "POST", "path": LOGIN, "status": status, "content_type": HTML, "headers": headers, "body": body});
    let logins: [(&'static str, Value); 9] = [
        ("login-500", post(500, "<html>Error</html>".into(), json!([]))),
        ("login-500-marker", post(500, logged_in("<p>Error</p>"), json!([]))),
        ("login-403", post(403, "<html>Forbidden</html>".into(), json!([]))),
        ("login-429", post(429, "<html>Slow down</html>".into(), json!([]))),
        ("login-empty", post(200, String::new(), json!([]))),
        ("login-redirect-login", post(302, String::new(), json!([["Location", "login.php"]]))),
        ("login-redirect-loop", post(302, String::new(), json!([["Location", "takelogin.php"]]))),
        (
            "login-marker-in-comment",
            post(200, "<html><body><!-- logout.php --><p>Down</p></body></html>".into(), json!([])),
        ),
        (
            "login-500-cookie",
            json!({"method": "POST", "path": LOGIN, "status": 500, "content_type": HTML, "body": "<html>Error</html>", "login": true}),
        ),
    ];
    for (name, login) in logins {
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site_login(login, SESSION) },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("rss", &[("t", "search")]),
            ],
        });
    }
    // A file answered otherwise; a search after it: whether the grab backed the indexer off.
    let files: [(&'static str, Value); 8] = [
        ("grab-403", json!({"status": 403, "content_type": "text/html", "body": "<html>Forbidden</html>"})),
        ("grab-404", json!({"status": 404, "content_type": "text/html", "body": "<html>Not found</html>"})),
        ("grab-500", json!({"status": 500, "content_type": "text/html", "body": "<html>Error</html>"})),
        ("grab-html", json!({"status": 200, "content_type": HTML, "body": login_page(None)})),
        ("grab-bad", json!({"status": 200, "content_type": "application/x-bittorrent", "body": BAD_TORRENT})),
        (
            "grab-magnet",
            json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "magnet:?xt=urn:btih:0000000000000000000000000000000000000077&dn=x"]], "body": ""}),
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
        let mut s = site_full(login_ok(), SESSION, search_route(200, HTML, &page(&few())), &few(), Some(route));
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
    // A search answered otherwise, after an add on a working site; a search after it: whether
    // the failure backed the indexer off, and whether it logged in again first.
    let redirect = |to: &str| json!({"method": "GET", "path": SEARCH, "status": 302, "content_type": HTML, "headers": [["Location", to]], "body": "", "needs_session": true});
    let failing: [(&'static str, Value); 22] = [
        ("e400", search_route(400, HTML, &page(&few()))),
        ("e403", search_route(403, HTML, "<html>Forbidden</html>")),
        ("e404", search_route(404, HTML, &page(&few()))),
        ("e429", search_route(429, HTML, "<html>Slow down</html>")),
        ("e500", search_route(500, HTML, "<html>Server Error</html>")),
        ("e500-page", search_route(500, HTML, &page(&few()))),
        ("e503", search_route(503, HTML, "<html>Down</html>")),
        ("redirect-login", redirect("login.php")),
        ("redirect-other", redirect("index.php")),
        ("redirect-loop", redirect("browse.php")),
        ("logged-out", search_route(200, HTML, &login_page(None))),
        ("maintenance", search_route(200, HTML, "<html>Site maintenance</html>")),
        ("no-table", search_route(200, HTML, &logged_in("<p>Nothing found!</p>"))),
        ("header-only", search_route(200, HTML, &logged_in(&table("")))),
        ("rows-no-marker", search_route(200, HTML, &format!("<html><body>{}</body></html>", table(&rows(&few()))))),
        ("empty-body", search_route(200, HTML, "")),
        ("json", search_route(200, "application/json", r#"{"status":"failure","error":"bad credentials"}"#)),
        ("no-type", search_route(200, "", &page(&few()))),
        ("marker-in-comment", search_route(200, HTML, "<html><body><!-- logout.php --><p>Down</p></body></html>")),
        (
            "utf8",
            search_route(
                200,
                HTML,
                &page(&[r(3002, "16", "Caf\u{e9} \u{65e5}\u{672c} 2020 1080p", "2026-11-18 12:00 PM")]),
            ),
        ),
        (
            "latin1-type",
            search_route(
                200,
                "text/html; charset=iso-8859-1",
                &page(&[r(3003, "16", "Na\u{ef}ve Caf\u{e9} 2020 1080p", "2026-11-18 12:00 PM")]),
            ),
        ),
        (
            "cloudflare",
            json!({"method": "GET", "path": SEARCH, "status": 503, "content_type": HTML, "headers": [["Server", "cloudflare"]], "body": "<html><head><title>Just a moment...</title></head><body>Checking your browser</body></html>", "needs_session": true}),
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
    // The rows in other shapes, each in a group of its own (a failure backs the indexer off):
    // the first row changed, the others after it.
    let variants: Vec<Variant> = vec![
        ("cat-none", |r| r.cat = String::new()),
        ("cat-text-only", |r| r.cat = "Movies".into()),
        ("cat-unknown", |r| r.cat = cat_link("999")),
        ("cat-no-href", |r| r.cat = "<a name=\"c\">x</a>".into()),
        ("cat-no-arg", |r| r.cat = "<a href=\"browse.php\">x</a>".into()),
        ("cat-empty-arg", |r| r.cat = "<a href=\"browse.php?category=\">x</a>".into()),
        ("cat-text", |r| r.cat = cat_link("abc")),
        ("cat-second-arg", |r| r.cat = "<a href=\"browse.php?sort=added&amp;category=16\">x</a>".into()),
        ("cat-two", |r| r.cat = "<a href=\"browse.php?category=16&amp;category=8\">x</a>".into()),
        ("cat-upper", |r| r.cat = "<a href=\"browse.php?CATEGORY=16\">x</a>".into()),
        ("cat-absolute", |r| r.cat = "<a href=\"https://immortalseed.me/browse.php?category=16\">x</a>".into()),
        ("cat-padded", |r| r.cat = "<a href=\"browse.php?category= 16 \">x</a>".into()),
        ("cat-second-link", |r| r.cat = format!("<a href=\"index.php\">x</a>{}", cat_link("8"))),
        ("title-no-tooltip", |r| r.name = format!("{}{}", details(r.id, "  Shown Only 2020  "), date_div(DATE))),
        ("title-tooltip-blank", |r| {
            r.name = format!("{}{}{}", details(r.id, "Shown 2020"), tooltip("   ", "Drama"), date_div(DATE))
        }),
        ("title-tooltip-empty", |r| {
            r.name = format!("{}<div class=\"tooltip-content\"></div>{}", details(r.id, "Shown 2020"), date_div(DATE))
        }),
        ("title-spaces", |r| r.name = name(r.id, "  Padded  Title  ", "")),
        ("title-nbsp", |r| r.name = name(r.id, "\u{a0}Nbsp Title 2020\u{a0}", "")),
        ("title-entities", |r| r.name = name(r.id, "Rock &amp; Roll &quot;Live&quot; ’n 2020", "")),
        ("title-tags", |r| r.name = name(r.id, "<b>Bold</b> <i>Rest</i> 2020", "")),
        ("title-tooltip-in-link", |r| {
            r.name = format!(
                "<div><a href=\"{{BASE}}details.php?id={}\">Short<span class=\"tooltip-content\"><div>Whole In Link 2020</div><div>Drama</div></span></a></div>{}",
                r.id,
                date_div(DATE)
            )
        }),
        ("title-tooltip-elsewhere", |r| {
            r.name = format!("{}{}", details(r.id, "Shown Elsewhere 2020"), date_div(DATE));
            r.download = format!("{}{}", download_link(r.id), tooltip("Tooltip In Other Cell 2020", "Drama"));
        }),
        ("details-none", |r| r.name = format!("{}{}", tooltip("No Details 2020", "Drama"), date_div(DATE))),
        ("details-not-in-div", |r| {
            r.name = format!(
                "<a href=\"{{BASE}}details.php?id={}\">Bare</a>{}{}",
                r.id,
                tooltip("Not In Div 2020", "Drama"),
                date_div(DATE)
            )
        }),
        ("details-relative", |r| {
            r.name = format!(
                "<div><a href=\"details.php?id={}\">Rel</a></div>{}{}",
                r.id,
                tooltip("Relative Details 2020", "Drama"),
                date_div(DATE)
            )
        }),
        ("details-rooted", |r| {
            r.name = format!(
                "<div><a href=\"/details.php?id={}\">Root</a></div>{}{}",
                r.id,
                tooltip("Rooted Details 2020", "Drama"),
                date_div(DATE)
            )
        }),
        ("details-hit", |r| {
            r.name = format!(
                "<div><a href=\"{{BASE}}details.php?id={}&amp;hit=1\">Hit</a></div>{}{}",
                r.id,
                tooltip("Hit Details 2020", "Drama"),
                date_div(DATE)
            )
        }),
        ("details-other-host", |r| {
            r.name = format!(
                "<div><a href=\"https://elsewhere.test/details.php?id={}\">X</a></div>{}{}",
                r.id,
                tooltip("Other Host 2020", "Drama"),
                date_div(DATE)
            )
        }),
        ("download-none", |r| r.download = String::new()),
        ("download-relative", |r| r.download = format!("<a href=\"download.php?id={}\">DL</a>", r.id)),
        ("download-rooted", |r| r.download = format!("<a href=\"/download.php?id={}\">DL</a>", r.id)),
        ("download-in-name", |r| {
            r.name = name(
                r.id,
                "Download In Name 2020",
                &format!("<a href=\"{{BASE}}download.php?id={}&amp;type=zip\">Z</a>", r.id),
            );
        }),
        ("download-magnet-first", |r| {
            r.download = format!(
                "<a href=\"magnet:?xt=urn:btih:0000000000000000000000000000000000000077\">M</a>{}",
                download_link(r.id)
            )
        }),
        ("desc-none", |r| {
            r.name = format!(
                "{}<div class=\"tooltip-content\"><div>One Div Tooltip 2020</div></div>{}",
                details(r.id, "One Div"),
                date_div(DATE)
            )
        }),
        ("desc-spaces", |r| r.name = name_full(r.id, "Spaced Genres 2020", " Drama | Action |  Sci Fi ", "", DATE)),
        ("desc-blank", |r| r.name = name_full(r.id, "Blank Genres 2020", "   ", "", DATE)),
        ("desc-commas", |r| r.name = name_full(r.id, "Comma Genres 2020", "Drama, Action,,Thriller", "", DATE)),
        ("desc-tags", |r| {
            r.name = name_full(
                r.id,
                "Tag Genres 2020",
                "<a href=\"browse.php?genre=1\">Drama</a> | <a href=\"browse.php?genre=2\">Action</a>",
                "",
                DATE,
            )
        }),
        ("fl-free", |r| r.name = name(r.id, "Free 2020", &img(FREE))),
        ("fl-free-until", |r| r.name = name(r.id, "Free Until 2020", &img("Free Torrent (until 2026-12-01)"))),
        ("fl-sitewide", |r| r.name = name(r.id, "Sitewide 2020", &img("Sitewide Free Torrent"))),
        ("fl-silver", |r| r.name = name(r.id, "Silver 2020", &img("Silver Torrent"))),
        ("fl-x2", |r| r.name = name(r.id, "Double 2020", &img("x2 Torrent"))),
        ("fl-free-x2", |r| r.name = name(r.id, "Free Double 2020", &format!("{}{}", img(FREE), img("x2 Torrent")))),
        ("fl-silver-free", |r| {
            r.name = name(r.id, "Silver Free 2020", &format!("{}{}", img("Silver Torrent"), img(FREE)))
        }),
        ("fl-lower", |r| r.name = name(r.id, "Lower 2020", &img("free torrent"))),
        ("fl-x2-upper", |r| r.name = name(r.id, "Upper X 2020", &img("X2 Torrent"))),
        ("fl-padded", |r| r.name = name(r.id, "Padded Flag 2020", &img(" Free Torrent"))),
        ("fl-alt-only", |r| r.name = name(r.id, "Alt 2020", "<img src=\"pic/free.png\" alt=\"Free Torrent\">")),
        ("fl-other-cell", |r| r.download = format!("{}{}", download_link(r.id), img(FREE))),
        ("fl-span", |r| r.name = name(r.id, "Span 2020", "<span title=\"Free Torrent\">F</span>")),
        ("date-am", |r| r.name = name_full(r.id, "Morning 2020", "Drama", "", "2026-11-21 06:45 AM")),
        ("date-12am", |r| r.name = name_full(r.id, "Midnight 2020", "Drama", "", "2026-11-21 12:30 AM")),
        ("date-12pm", |r| r.name = name_full(r.id, "Noon 2020", "Drama", "", "2026-11-21 12:30 PM")),
        ("date-lower", |r| r.name = name_full(r.id, "Lower 2020", "Drama", "", "2026-11-21 06:45 pm")),
        ("date-mixed-case", |r| r.name = name_full(r.id, "Mixed 2020", "Drama", "", "2026-11-21 06:45 Pm")),
        ("date-hour-13", |r| r.name = name_full(r.id, "Thirteen 2020", "Drama", "", "2026-11-21 13:45 PM")),
        ("date-hour-00", |r| r.name = name_full(r.id, "Zero 2020", "Drama", "", "2026-11-21 00:45 AM")),
        ("date-feb-30", |r| r.name = name_full(r.id, "Feb 2020", "Drama", "", "2026-02-30 10:00 AM")),
        ("date-24h", |r| r.name = name_full(r.id, "Clock 2020", "Drama", "", "2026-11-21 18:45")),
        ("date-seconds", |r| r.name = name_full(r.id, "Seconds 2020", "Drama", "", "2026-11-21 06:45:10 PM")),
        ("date-words", |r| r.name = name_full(r.id, "Words 2020", "Drama", "", "Today 06:45 PM")),
        ("date-blank", |r| r.name = name_full(r.id, "Blank Date 2020", "Drama", "", "")),
        ("date-prefixed", |r| r.name = name_full(r.id, "Prefixed 2020", "Drama", "", "Added: 2026-11-21 06:45 PM")),
        ("date-two", |r| {
            r.name = name_full(r.id, "Two Dates 2020", "Drama", "", "2026-11-21 06:45 PM edited 2026-11-22 07:00 AM")
        }),
        ("date-no-div", |r| {
            r.name =
                format!("{}{}<span>{DATE}</span>", details(r.id, "No Date Div"), tooltip("No Date Div 2020", "Drama"))
        }),
        ("date-last-not-div", |r| {
            r.name = format!(
                "{}{}{}<span>x</span>",
                details(r.id, "Span Last"),
                tooltip("Span Last 2020", "Drama"),
                date_div(DATE)
            )
        }),
        ("date-nested", |r| {
            r.name = format!(
                "{}{}<div><div>{DATE}</div></div>",
                details(r.id, "Nested Date"),
                tooltip("Nested Date 2020", "Drama")
            )
        }),
        ("size-mib", |r| r.size = "1,234.56 MiB"),
        ("size-tb", |r| r.size = "1.5 TB"),
        ("size-kb", |r| r.size = "980 KB"),
        ("size-bytes", |r| r.size = "512 bytes"),
        ("size-comma-decimal", |r| r.size = "8,74 GB"),
        ("size-br", |r| r.size = "8.74<br>GB"),
        ("size-text", |r| r.size = "unknown"),
        ("size-blank", |r| r.size = ""),
        ("seeders-text", |r| r.seeders = "-"),
        ("leechers-text", |r| r.leechers = "n/a"),
        ("seeders-big", |r| r.seeders = "3000000000"),
        ("seeders-neg", |r| r.seeders = "-3"),
        ("seeders-link", |r| r.seeders = "<a href=\"peerlist.php?id=1#seeders\"><font color=\"green\">12</font></a>"),
        ("counts-commas", |r| {
            r.seeders = "1,234";
            r.leechers = " 5 ";
        }),
        ("grabs-text", |r| r.grabs = "never"),
        ("grabs-blank", |r| r.grabs = ""),
        ("grabs-big", |r| r.grabs = "3000000000"),
        ("grabs-commas", |r| r.grabs = "12,345"),
        ("grabs-times", |r| r.grabs = "40<br>times"),
    ];
    for (name, change) in variants {
        let mut rs = rows_full();
        change(&mut rs[0]);
        g.push(variant_group(name, site(&rs)));
    }
    let full = rows_full();
    let th_first = row(&full[0]).replacen("<tr>", "<tr><th>*</th>", 1);
    let shapes: [(&'static str, String); 10] = [
        ("row-twice", logged_in(&table(&format!("{}{}", rows(&full), row(&full[0]))))),
        (
            "row-short",
            logged_in(&table(&format!(
                "<tr><td>{}</td><td>{}</td></tr>{}",
                cat_link("16"),
                name(9, "Short Row 2020", ""),
                rows(&full)
            ))),
        ),
        ("row-th-first", logged_in(&table(&format!("{th_first}{}", rows(&full[1..]))))),
        ("no-header", logged_in(&format!("<table id=\"sortabletable\"><tbody>{}</tbody></table>", rows(&full)))),
        ("no-tbody", logged_in(&format!("<table id=\"sortabletable\">{HEADER}{}</table>", rows(&full)))),
        (
            "thead",
            logged_in(&format!(
                "<table id=\"sortabletable\"><thead>{HEADER}</thead><tbody>{}</tbody></table>",
                rows(&full)
            )),
        ),
        (
            "two-tbodies",
            logged_in(&format!(
                "<table id=\"sortabletable\"><tbody>{HEADER}{}</tbody><tbody>{}</tbody></table>",
                rows(&full[..2]),
                rows(&full[2..])
            )),
        ),
        (
            "nested-table",
            logged_in(&table(&format!(
                "<tr><td colspan=\"8\"><table><tbody><tr><td>x</td><td>{}</td></tr></tbody></table></td></tr>{}",
                name(9, "Nested 2020", ""),
                rows(&full)
            ))),
        ),
        (
            "other-table-first",
            logged_in(&format!(
                "<table class=\"main\"><tbody>{HEADER}{}</tbody></table>{}",
                rows(&full[..2]),
                table(&rows(&full[2..]))
            )),
        ),
        ("table-id-upper", logged_in(&table(&rows(&full)).replace("sortabletable", "SortableTable"))),
    ];
    for (name, body) in shapes {
        g.push(variant_group(name, site_full(login_ok(), SESSION, search_route(200, HTML, &body), &full, None)));
    }
    g
}

/// A case's name and its change to the first row.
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
        group("c-login-wrong", site_login(login_wrong(), SESSION2)),
        group(
            "c-date-bad",
            site(&{
                let mut rs = few();
                rs[0].name = name_full(rs[0].id, "Bad Date 2020", "Drama", "", "2026-02-30 10:00 AM");
                rs
            }),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::{Phase, digest};
    use super::{PASS, USER};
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
            "the model changed: `cargo xt compare native immortalseed`"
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

    /// Prowlarr's session (what dredgr's ImmortalSeed is built on): a search without
    /// `logout.php` posts the form, follows its redirect and asks once more; the site categories
    /// in one `selectedcats2`, commas encoded; no paging, no IMDb or TVDB search.
    #[test]
    fn immortalseed_logs_in_as_observed() {
        let doc = golden(Phase::Cases);
        let s = |rest: &str| {
            format!("GET /browse.php?category=0&include_dead_torrents=yes&sort=added&order=desc{rest} 200")
        };
        assert_eq!(
            asked(step(&doc, "login", "search", Some("first"))),
            [s(""), "POST /takelogin.php 302".into(), "GET /index.php 200".into(), s("")]
        );
        assert_eq!(
            asked(step(&doc, "login", "search", Some("second"))),
            [s("&do=search&keywords=Some+Film&search_type=t_name")]
        );
        let post = &step(&doc, "login", "search", Some("first"))["upstream"][1];
        assert_eq!(post["body"].as_str(), Some(format!("username={USER}&password={PASS}").as_str()));
        assert_eq!(
            asked(step(&doc, "modes-b2", "search", Some("tv-date")))[0],
            s("&do=search&keywords=Some+Show+2026+11+28&search_type=t_name"),
            "a group's first search logs in again: Prowlarr keeps no session from the add"
        );
        assert_eq!(asked(step(&doc, "cats-a", "search", Some("movies-uhd"))), [s("&selectedcats2=59")]);
        for (g, case) in [("paging", "page-2"), ("modes-c", "movie-imdb"), ("modes-b2", "tv-tvdb")] {
            assert_eq!(asked(step(&doc, g, "search", Some(case))), Vec::<String>::new(), "{case}");
        }
    }

    /// What Prowlarr fails and what it answers otherwise (the declared differences' evidence):
    /// a relative download link fails the search; free leech only leaves the other rows out.
    #[test]
    fn immortalseed_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let items = |g: &str, case: &str| step(&doc, g, "search", Some(case))["items"].as_array().map_or(0, Vec::len);
        assert_eq!(step(&doc, "download-relative", "search", Some("download-relative"))["status"], 500);
        assert_eq!((items("rows", "rss"), items("freeleech", "rss")), (8, 2));
        assert_eq!((items("cat-unknown", "cat-unknown"), items("cat-upper", "cat-upper")), (7, 8));
        for (g, case) in [("logged-out", "keyword"), ("maintenance", "keyword"), ("redirect-login", "keyword")] {
            assert_eq!(items(g, case), 0, "{g}");
        }
    }
}
