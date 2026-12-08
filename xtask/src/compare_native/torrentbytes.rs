//! TorrentBytes: the model of its pages and the case table. The protocol as
//! Prowlarr 2.7.0.5723's `Indexers/Definitions/TorrentBytes.cs` speaks it (read as data,
//! custom-code rule): a login by form, `POST <base>takelogin.php` with `username`, `password`,
//! `returnto=/` and `login=Log in!` (ISO-8859-1), redirects followed; logged in when the page holds
//! `my.php`, otherwise the text of `td.embedded` is the error. Every search is `GET
//! <base>browse.php?incldead=1&search=<term>&sc=1` (an IMDb id `search=<tt..>&sc=2`) and
//! `&c<site id>=1` for each site category asked; a page without `my.php` means the session ended
//! (log in, ask once more). Pages read as ISO-8859-1. Rows: `table > tbody:has(tr > td.colhead) >
//! tr:not(:has(td.colhead))`, cells by position: the category link (`browse.php?cat=<id>`), the
//! download link then the details link (its `title`, or its first child's text), files, comments,
//! the date (`yyyy-MM-ddHH:mm:ss` as its text runs together), time to live, size, snatches,
//! seeders and leechers; a green `[FL]` free leech. No account and no public page here: the
//! markup beyond what Prowlarr's parser reads is assumed.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "torrentbytes",
    implementation: "TorrentBytes",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

pub(super) const USER: &str = "dredgr-user";
/// Fake, as are the session cookies; their dashes keep them from looking like secrets to the
/// pre-push check.
pub(super) const PASS: &str = "dredgr-pass-fake-0000-0011";
const SESSION: &str = "tb_pass=dredgr-session-fake-0001";
const SESSION2: &str = "tb_pass=dredgr-session-fake-0002";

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
    /// The second cell's inside (the download link, the details link, the free leech mark).
    name: String,
    files: &'static str,
    /// The fifth cell (the date and time, a `<br>` between).
    date: &'static str,
    size: &'static str,
    grabs: &'static str,
    seeders: &'static str,
    leechers: &'static str,
}

fn cat_link(cat: &str) -> String {
    format!("<a href=\"browse.php?cat={cat}\"><img src=\"pic/caticons/{cat}.gif\" alt=\"cat\" border=\"0\"></a>")
}

fn download_link(id: u32) -> String {
    format!("<a href=\"download.php?id={id}\"><img src=\"pic/download.gif\" alt=\"Download\" border=\"0\"></a>")
}

/// The details link: the name shown, the whole name in `title` when the site shortens it.
fn details_link(id: u32, shown: &str, title: Option<&str>) -> String {
    let t = title.map_or(String::new(), |t| format!(" title=\"{t}\""));
    format!("<a href=\"details.php?id={id}&amp;hit=1\"{t}><b>{shown}</b></a>")
}

const FL: &str = " <font color=\"green\"><b>[FL]</b></font>";

fn name(id: u32, title: &str, fl: bool) -> String {
    format!("{} {}{}", download_link(id), details_link(id, title, None), if fl { FL } else { "" })
}

fn r(id: u32, cat: &str, title: &str, date: &'static str) -> R {
    R {
        id,
        cat: cat_link(cat),
        name: name(id, title, false),
        files: "<a href=\"filelist.php?id=1\">3</a>",
        date,
        size: "8.74<br>GB",
        grabs: "40<br>times",
        seeders: "<b><a href=\"peerlist.php?id=1#seeders\">12</a></b>",
        leechers: "<a href=\"peerlist.php?id=1#leechers\">3</a>",
    }
}

/// Rows of every kind: movies, TV, music, games, XXX, free leech, a shortened name.
fn rows_full() -> Vec<R> {
    let mut v = vec![
        r(1001, "49", "Some Film 2020 UHD BluRay 2160p HEVC DTS-HD MA 7.1-GRP", "2026-11-21<br>18:45:00"),
        r(1002, "5", "Some Film 2020 1080p BluRay DTS x264-GRP", "2026-11-20<br>07:05:09"),
        r(1003, "38", "Some Show S01E02 1080p WEB-DL DD5.1 H.264-GRP", "2026-11-19<br>23:59:59"),
        r(1004, "41", "Some Show S01 2160p WEB-DL DDP5.1 HEVC-GRP", "2026-10-01<br>00:00:00"),
        r(1005, "48", "Some Artist - Some Album 2020 FLAC", "2025-01-15<br>12:30:00"),
        r(1006, "4", "Some Game v1.0-GRP", "2024-12-31<br>09:00:00"),
        r(1007, "23", "Some Anime S02E05 1080p WEB-DL-GRP", "2023-02-02<br>02:02:02"),
        r(1008, "39", "Some Adult Film 1080p", "2022-03-10<br>10:10:10"),
    ];
    v[1].name = name(1002, "Some Film 2020 1080p BluRay DTS x264-GRP", true);
    v[2].name = format!(
        "{} {}",
        download_link(1003),
        details_link(1003, "Some Show S01E02 1080p WEB-DL...", Some("Some Show S01E02 1080p WEB-DL DD5.1 H.264-GRP"))
    );
    v[3].grabs = "----";
    v[5].size = "512.5<br>MB";
    v[6].files = "<a href=\"filelist.php?id=1\">1,024</a>";
    v
}

fn few() -> Vec<R> {
    rows_full().into_iter().take(3).collect()
}

fn many(n: u32) -> Vec<R> {
    (0..n).map(|i| r(2000 + i, "5", "Many Film 2020 1080p BluRay x264-GRP", "2026-11-18<br>12:00:00")).collect()
}

fn row(r: &R) -> String {
    let mut s = String::from("<tr>");
    s += &format!("<td align=\"center\" style=\"padding: 0px\">{}</td>", r.cat);
    s += &format!("<td align=\"left\">{}</td>", r.name);
    s += &format!("<td align=\"right\">{}</td>", r.files);
    s += &format!("<td align=\"right\"><a href=\"details.php?id={}&amp;tocomm=1\">0</a></td>", r.id);
    s += &format!("<td align=\"center\"><nobr>{}</nobr></td>", r.date);
    s += "<td align=\"center\">5<br>days</td>";
    s += &format!("<td align=\"center\">{}</td>", r.size);
    s += &format!("<td align=\"center\">{}</td>", r.grabs);
    s += &format!("<td align=\"right\">{}</td>", r.seeders);
    s += &format!("<td align=\"right\">{}</td>", r.leechers);
    s += "<td align=\"center\"><a href=\"userdetails.php?id=5\"><b>uploader</b></a></td>";
    s + "</tr>"
}

/// The header row (its `td.colhead` cells mark the results table).
const HEADER: &str = "<tr><td class=\"colhead\" align=\"center\">Type</td><td class=\"colhead\" align=\"left\">Name</td><td class=\"colhead\">Files</td><td class=\"colhead\">C</td><td class=\"colhead\">Added</td><td class=\"colhead\">TTL</td><td class=\"colhead\">Size</td><td class=\"colhead\">Snatched</td><td class=\"colhead\">S</td><td class=\"colhead\">L</td><td class=\"colhead\">Uploader</td></tr>";

/// The search form's table (no header row: not the results).
const FORM: &str = "<table class=\"bottom\"><tbody><tr><td><form method=\"get\" action=\"browse.php\"><input type=\"text\" name=\"search\"><input type=\"submit\" value=\"Search\"></form></td></tr></tbody></table>";

fn rows(rs: &[R]) -> String {
    rs.iter().map(row).collect()
}

/// A logged-in page (the menu's profile link, `my.php`), `content` below it.
fn logged_in(content: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><title>TorrentBytes :: Browse</title></head><body><table class=\"mainouter\"><tbody><tr><td class=\"outer\"><div id=\"menu\"><a href=\"index.php\">Home</a> <a href=\"browse.php\">Browse</a> <a href=\"my.php\">Profile</a> <a href=\"logout.php\">Logout</a></div>{FORM}{content}</td></tr></tbody></table></body></html>"
    )
}

fn table(body: &str) -> String {
    format!("<table border=\"1\" cellspacing=\"0\" cellpadding=\"5\"><tbody>{HEADER}{body}</tbody></table>")
}

fn page(rs: &[R]) -> String {
    logged_in(&table(&rows(rs)))
}

const HTML: &str = "text/html; charset=utf-8";

/// The login page, `error` in its `td.embedded` when set.
fn login_page(error: Option<&str>) -> String {
    let e = error.map_or(String::new(), |e| format!("<table width=\"750\" class=\"main\"><tr><td class=\"embedded\"><h2>Login failed!</h2>\n<p>{e}</p></td></tr></table>"));
    format!(
        "<!DOCTYPE html><html><head><title>TorrentBytes :: Login</title></head><body>{e}<form method=\"post\" action=\"takelogin.php\"><table><tr><td>Username:</td><td><input type=\"text\" name=\"username\"></td></tr><tr><td>Password:</td><td><input type=\"password\" name=\"password\"></td></tr></table><input type=\"hidden\" name=\"returnto\" value=\"/\"><input type=\"submit\" name=\"login\" value=\"Log in!\"></form></body></html>"
    )
}

fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": SEARCH, "status": status, "content_type": content_type, "body": body, "needs_session": true})
}

/// The login route: a redirect to the home page with the session cookie.
fn login_ok() -> Value {
    json!({"method": "POST", "path": LOGIN, "status": 302, "content_type": HTML, "headers": [["Location", "/"]], "body": "", "login": true})
}

/// The login page again with the error: the answer to wrong credentials (no cookie).
fn login_wrong() -> Value {
    json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": login_page(Some("Username or password incorrect"))})
}

/// Pages asked without the session are answered with the login page, as the site does.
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

fn site_with(search: Value) -> Value {
    site_full(login_ok(), SESSION, search, &[], None)
}

fn site(rs: &[R]) -> Value {
    site_full(login_ok(), SESSION, search_route(200, HTML, &page(rs)), rs, None)
}

fn groups() -> Vec<Group> {
    let q = |case: &'static str, text: &'static str| search(case, &[("t", "search"), ("q", text)]);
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
                q("keyword", "Some Film"),
                q("q-dots", "Some.Film.2020"),
                q("q-punct", "Some Film (2020) [x] a_b c-d e,f g!h #1 $2 'q' \"r\" *s+ t/u ~v :w"),
                q("q-special", "Café & co +1 a’b–c 100% 日本"),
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
                search("tv-date", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "2026"), ("ep", "11/28")]),
                search("tv-dots", &[("t", "tvsearch"), ("q", "Some.Show.US"), ("season", "1")]),
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt0111161")]),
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
                search("movie-imdb-short", &[("t", "movie"), ("imdbid", "1234")]),
                search("movie-imdb-bad", &[("t", "movie"), ("imdbid", "ttabc"), ("q", "Some Film")]),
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
        Group {
            name: "cats-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows_full()) },
                Step::Add { force: false },
                search("movies", &[("t", "search"), ("cat", "2000")]),
                search("movies-uhd", &[("t", "search"), ("cat", "2045")]),
                search("movies-hd", &[("t", "search"), ("cat", "2040")]),
                search("movies-bluray", &[("t", "search"), ("cat", "2050")]),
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
                search("audio-lossless", &[("t", "search"), ("cat", "3040")]),
                search("pc", &[("t", "search"), ("cat", "4000")]),
                search("pc-games", &[("t", "search"), ("cat", "4050")]),
                search("custom", &[("t", "search"), ("cat", "100049")]),
                search("custom-two", &[("t", "search"), ("cat", "100049,100005")]),
                search("custom-unknown", &[("t", "search"), ("cat", "100099")]),
            ],
        },
        Group {
            name: "cats-c",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows_full()) },
                Step::Add { force: false },
                search("unmapped", &[("t", "search"), ("cat", "7020")]),
                search("part-mapped", &[("t", "search"), ("cat", "3030,7020")]),
                search("custom-and-parent", &[("t", "search"), ("cat", "100049,2000")]),
                search("anime", &[("t", "search"), ("cat", "5070")]),
                search("xxx", &[("t", "search"), ("cat", "6000")]),
                search("console", &[("t", "search"), ("cat", "1000")]),
                search("console-child", &[("t", "search"), ("cat", "1040")]),
                search("movie-cat", &[("t", "movie"), ("q", "Some Film"), ("cat", "2030")]),
                search("music-cat", &[("t", "music"), ("q", "Some Album"), ("cat", "3010")]),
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
                Step::Grab { item: 1 },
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
                    site: site_full(
                        json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": logged_in("<p>Welcome</p>"), "login": true}),
                        SESSION,
                        search_route(200, HTML, &page(&few())),
                        &[],
                        None,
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
                    site: site_full(
                        json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": logged_in("<p>Welcome</p>")}),
                        SESSION,
                        search_route(200, HTML, &page(&few())),
                        &[],
                        None,
                    ),
                },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "creds-escape",
            settings: vec![("username", json!(" a&b=c d+e ")), ("password", json!("p%w&x=y ü é"))],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "creds-beyond-latin1",
            settings: vec![("username", json!("Łukasz–日本")), ("password", json!("p€w😀"))],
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
                Step::Site {
                    site: site_full(login_wrong(), SESSION, search_route(200, HTML, &page(&few())), &[], None),
                },
                Step::Add { force: false },
                Step::Site { site: site(&few()) },
                Step::Retry,
                Step::Site {
                    site: site_full(login_wrong(), SESSION2, search_route(200, HTML, &page(&few())), &[], None),
                },
                search("after", &[("t", "search"), ("q", "Some Film")]),
                Step::Test,
            ],
        },
        Group {
            name: "login-wrong-force",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_full(login_wrong(), SESSION, search_route(200, HTML, &page(&few())), &[], None),
                },
                Step::Add { force: true },
                search("rss", &[("t", "search")]),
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
    let logins: [(&'static str, Value); 12] = [
        ("login-500", post(500, "<html>Error</html>".into(), json!([]))),
        ("login-500-marker", post(500, logged_in("<p>Error</p>"), json!([]))),
        ("login-403", post(403, "<html>Forbidden</html>".into(), json!([]))),
        ("login-429", post(429, "<html>Slow down</html>".into(), json!([]))),
        ("login-no-error", post(200, login_page(None), json!([]))),
        ("login-error-blank", post(200, "<html><body><table><tr><td class=\"embedded\">   </td></tr></table></body></html>".into(), json!([]))),
        ("login-error-two", post(200, "<html><body><table><tr><td class=\"embedded\"> First </td><td class=\"embedded\">Second</td></tr></table></body></html>".into(), json!([]))),
        ("login-error-lines", post(200, login_page(Some("Wrong\n\tpassword\n\ttry again")), json!([]))),
        ("login-empty", post(200, String::new(), json!([]))),
        ("login-redirect-login", post(302, String::new(), json!([["Location", "login.php"]]))),
        ("login-marker-in-comment", post(200, "<html><body><!-- my.php --><p>Down</p></body></html>".into(), json!([]))),
        ("login-latin1-error", {
            let mut r = post(200, login_page(Some("Mot de passe erron\u{e9}")), json!([]));
            r["body_latin1"] = json!(true);
            r
        }),
    ];
    for (name, login) in logins {
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site_full(login, SESSION, search_route(200, HTML, &page(&few())), &[], None) },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("rss", &[("t", "search")]),
            ],
        });
    }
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
    let redirect = |to: &str| json!({"method": "GET", "path": SEARCH, "status": 302, "content_type": HTML, "headers": [["Location", to]], "body": "", "needs_session": true});
    let latin1 = {
        let mut route = search_route(
            200,
            "text/html",
            &page(&[r(3001, "5", "Caf\u{e9} Cr\u{e8}me 2020 1080p", "2026-11-18<br>12:00:00")]),
        );
        route["body_latin1"] = json!(true);
        route
    };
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
        ("logged-out", search_route(200, HTML, &login_page(None))),
        ("maintenance", search_route(200, HTML, "<html>Site maintenance</html>")),
        ("no-table", search_route(200, HTML, &logged_in("<p>Nothing found!</p>"))),
        ("header-only", search_route(200, HTML, &logged_in(&table("")))),
        ("rows-no-marker", search_route(200, HTML, &format!("<html><body>{}</body></html>", table(&rows(&few()))))),
        ("empty-body", search_route(200, HTML, "")),
        ("json", search_route(200, "application/json", r#"{"status":"failure","error":"bad credentials"}"#)),
        ("no-type", search_route(200, "", &page(&few()))),
        ("marker-in-comment", search_route(200, HTML, "<html><body><!-- my.php --><p>Down</p></body></html>")),
        ("latin1", latin1),
        (
            "utf8",
            search_route(
                200,
                HTML,
                &page(&[r(3002, "5", "Caf\u{e9} \u{65e5}\u{672c} 2020 1080p", "2026-11-18<br>12:00:00")]),
            ),
        ),
        (
            "utf8-type-latin1",
            search_route(
                200,
                "text/html; charset=iso-8859-1",
                &page(&[r(3003, "5", "Na\u{ef}ve 2020 1080p", "2026-11-18<br>12:00:00")]),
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
    // A group each: Prowlarr backs an indexer off after a failure.
    let variants: Vec<Variant> = vec![
        ("cat-none", |r| r.cat = String::new()),
        ("cat-text-only", |r| r.cat = "Movies".into()),
        ("cat-unknown", |r| r.cat = cat_link("999")),
        ("cat-no-href", |r| r.cat = "<a name=\"c\">x</a>".into()),
        ("cat-short", |r| r.cat = "<a href=\"browse.php\">x</a>".into()),
        ("cat-text", |r| r.cat = cat_link("abc")),
        ("cat-second-arg", |r| r.cat = "<a href=\"browse.php?cat=38&amp;incldead=1\">x</a>".into()),
        ("cat-first-arg", |r| r.cat = "<a href=\"browse.php?incldead=1&amp;cat=38\">x</a>".into()),
        ("cat-absolute", |r| r.cat = "<a href=\"https://www.torrentbytes.net/browse.php?cat=38\">x</a>".into()),
        ("cat-rooted", |r| r.cat = "<a href=\"/browse.php?cat=38\">x</a>".into()),
        ("title-attr", |r| {
            r.name = format!(
                "{} {}",
                download_link(r.id),
                details_link(r.id, "Short...", Some("Whole Title 2020 1080p BluRay x264-GRP"))
            )
        }),
        ("title-attr-blank", |r| {
            r.name = format!("{} {}", download_link(r.id), details_link(r.id, "Shown Title 2020", Some("   ")))
        }),
        ("title-attr-spaces", |r| {
            r.name = format!("{} {}", download_link(r.id), details_link(r.id, "Shown", Some("  Padded  Title  ")))
        }),
        ("title-attr-entities", |r| {
            r.name = format!(
                "{} {}",
                download_link(r.id),
                details_link(r.id, "Shown", Some("Rock &amp; Roll &quot;Live&quot; ’n 2020"))
            )
        }),
        ("title-nested", |r| {
            r.name = format!(
                "{} <a href=\"details.php?id={}&amp;hit=1\"><b>Bold</b> Rest 2020</a>",
                download_link(r.id),
                r.id
            )
        }),
        ("title-text", |r| {
            r.name = format!(
                "{} <a href=\"details.php?id={}&amp;hit=1\">  Plain  Title 2020  </a>",
                download_link(r.id),
                r.id
            )
        }),
        ("title-empty-link", |r| {
            r.name = format!("{} <a href=\"details.php?id={}&amp;hit=1\"></a>", download_link(r.id), r.id)
        }),
        ("title-entities", |r| {
            r.name = format!(
                "{} {}",
                download_link(r.id),
                details_link(r.id, "Rock &amp; Roll <i>Live</i> “Quotes” 2020", None)
            )
        }),
        ("title-blank", |r| r.name = format!("{} {}", download_link(r.id), details_link(r.id, "   ", None))),
        ("details-none", |r| r.name = download_link(r.id)),
        ("details-first", |r| r.name = format!("{} {}", details_link(r.id, "Swapped 2020", None), download_link(r.id))),
        ("details-no-href", |r| r.name = format!("{} <a title=\"No Href 2020\">No Href 2020</a>", download_link(r.id))),
        ("details-rooted", |r| {
            r.name = format!("{} <a href=\"/details.php?id={}\">Rooted 2020</a>", download_link(r.id), r.id)
        }),
        ("details-absolute", |r| {
            r.name = format!(
                "{} <a href=\"https://www.torrentbytes.net/details.php?id={}\">Absolute 2020</a>",
                download_link(r.id),
                r.id
            )
        }),
        ("details-wrapped", |r| {
            r.name = format!("{} <span>{}</span>", download_link(r.id), details_link(r.id, "Wrapped 2020", None))
        }),
        ("download-rooted", |r| {
            r.name = format!(
                "<a href=\"/download.php?id={}\">DL</a> {}",
                r.id,
                details_link(r.id, "Rooted Download 2020", None)
            )
        }),
        ("download-absolute", |r| {
            r.name = format!(
                "<a href=\"https://www.torrentbytes.net/download.php?id={}\">DL</a> {}",
                r.id,
                details_link(r.id, "Absolute Download 2020", None)
            )
        }),
        ("download-other", |r| {
            r.name = format!(
                "<a href=\"bookmark.php?id={}\">BM</a> {}",
                r.id,
                details_link(r.id, "Bookmark First 2020", None)
            )
        }),
        ("download-magnet", |r| {
            r.name = format!(
                "<a href=\"magnet:?xt=urn:btih:0000000000000000000000000000000000000077\">M</a> {}",
                details_link(r.id, "Magnet First 2020", None)
            )
        }),
        ("fl-words", |r| {
            r.name = format!("{} <font color=\"green\">Free Leech</font>", name(r.id, "Free Words 2020", false))
        }),
        ("fl-lower", |r| {
            r.name = format!("{} <font color=\"green\">[fl]</font>", name(r.id, "Lower Mark 2020", false))
        }),
        ("fl-letters-apart", |r| {
            r.name =
                format!("{} <font color=\"green\"><b>F</b>ree <b>L</b>eech</font>", name(r.id, "Apart 2020", false))
        }),
        ("fl-color-upper", |r| {
            r.name = format!("{} <font color=\"GREEN\">[FL]</font>", name(r.id, "Upper Color 2020", false))
        }),
        ("fl-color-hex", |r| {
            r.name = format!("{} <font color=\"#00ff00\">[FL]</font>", name(r.id, "Hex Color 2020", false))
        }),
        ("fl-red", |r| r.name = format!("{} <font color=\"red\">[FL]</font>", name(r.id, "Red Mark 2020", false))),
        ("fl-span", |r| {
            r.name = format!("{} <span style=\"color: green\">[FL]</span>", name(r.id, "Span Mark 2020", false))
        }),
        ("fl-other-cell", |r| r.files = "<font color=\"green\">FL</font>"),
        ("fl-title-flac", |r| {
            r.name = format!("{} <font color=\"green\">FLAC</font>", name(r.id, "Flac Album 2020", false))
        }),
        ("date-padded", |r| r.date = "\n 2026-11-21<br>18:45:00 \n"),
        ("date-space", |r| r.date = "2026-11-21 18:45:00"),
        ("date-none", |r| r.date = ""),
        ("date-no-seconds", |r| r.date = "2026-11-21<br>18:45"),
        ("date-feb-30", |r| r.date = "2026-02-30<br>10:00:00"),
        ("date-hour-24", |r| r.date = "2026-11-21<br>24:00:00"),
        ("date-dmy", |r| r.date = "21-11-2026<br>18:45:00"),
        ("date-one-digit", |r| r.date = "2026-1-21<br>18:45:00"),
        ("date-words", |r| r.date = "Today<br>18:45:00"),
        ("size-mib", |r| r.size = "1,234.56<br>MiB"),
        ("size-tb", |r| r.size = "1.5<br>TB"),
        ("size-kb", |r| r.size = "980<br>kB"),
        ("size-bytes", |r| r.size = "123456<br>bytes"),
        ("size-space", |r| r.size = "8.74 GB"),
        ("size-text", |r| r.size = "unknown"),
        ("size-blank", |r| r.size = ""),
        ("seeders-text", |r| r.seeders = "-"),
        ("leechers-text", |r| r.leechers = "n/a"),
        ("seeders-big", |r| r.seeders = "3000000000"),
        ("seeders-neg", |r| r.seeders = "-3"),
        ("counts-commas", |r| {
            r.seeders = "1,234";
            r.leechers = " 5 ";
        }),
        ("grabs-dashes", |r| r.grabs = "----"),
        ("grabs-dashes-spaced", |r| r.grabs = " ---- "),
        ("grabs-three-dashes", |r| r.grabs = "---"),
        ("grabs-commas", |r| r.grabs = "12,345<br>times"),
        ("grabs-text", |r| r.grabs = "never"),
        ("grabs-big", |r| r.grabs = "3000000000"),
        ("files-text", |r| r.files = "n/a"),
        ("files-big", |r| r.files = "3000000000"),
        ("files-blank", |r| r.files = ""),
    ];
    for (name, change) in variants {
        let mut rs = rows_full();
        change(&mut rs[0]);
        g.push(variant_group(name, site(&rs)));
    }
    let full = rows_full();
    let blank = R {
        name: format!("{} {}", download_link(9), details_link(9, "", None)),
        ..r(9, "5", "", "2026-11-18<br>12:00:00")
    };
    let shapes: [(&'static str, String); 13] = [
        ("row-twice", logged_in(&table(&format!("{}{}", rows(&full), row(&full[0]))))),
        (
            "row-short",
            logged_in(&table(&format!(
                "<tr><td>{}</td><td>{}</td><td>1</td><td>0</td><td>2026-11-18<br>12:00:00</td></tr>{}",
                cat_link("5"),
                name(9, "Short Row", false),
                rows(&full)
            ))),
        ),
        ("row-blank-first", logged_in(&table(&format!("{}{}", row(&blank), rows(&full))))),
        ("row-blank-middle", logged_in(&table(&format!("{}{}{}", rows(&full[..2]), row(&blank), rows(&full[2..]))))),
        ("row-blank-only", logged_in(&table(&row(&blank)))),
        ("no-tbody", logged_in(&format!("<table border=\"1\">{HEADER}{}</table>", rows(&full)))),
        ("thead", logged_in(&format!("<table><thead>{HEADER}</thead><tbody>{}</tbody></table>", rows(&full)))),
        (
            "th-header",
            logged_in(
                &table(&rows(&full))
                    .replace("<td class=\"colhead\"", "<th class=\"colhead\"")
                    .replace("</td><th", "</th><th")
                    .replace("Uploader</td>", "Uploader</th>"),
            ),
        ),
        ("header-repeated", logged_in(&table(&format!("{}{HEADER}{}", rows(&full[..4]), rows(&full[4..]))))),
        ("two-tables", logged_in(&format!("{}{}", table(&rows(&full[..2])), table(&rows(&full[2..]))))),
        (
            "two-tbodies",
            logged_in(&format!(
                "<table><tbody>{HEADER}{}</tbody><tbody>{}</tbody></table>",
                rows(&full[..2]),
                rows(&full[2..])
            )),
        ),
        (
            "nested-table",
            logged_in(&table(&format!(
                "<tr><td colspan=\"11\"><table><tbody><tr><td class=\"colhead\">Featured</td></tr><tr><td>x</td><td>{}</td></tr></tbody></table></td></tr>{}",
                name(9, "Nested", false),
                rows(&full)
            ))),
        ),
        (
            "header-class-second",
            logged_in(&table(&rows(&full)).replace("<td class=\"colhead\"", "<td class=\"head colhead\"")),
        ),
    ];
    for (name, body) in shapes {
        g.push(variant_group(name, site_full(login_ok(), SESSION, search_route(200, HTML, &body), &full, None)));
    }
    g
}

type Variant = (&'static str, fn(&mut R));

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
        group("c-login-wrong", site_full(login_wrong(), SESSION2, search_route(200, HTML, &page(&few())), &[], None)),
        group(
            "c-date-bad",
            site(&{
                let mut rs = few();
                rs[0].date = "2026-02-30<br>10:00:00";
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
            "the model changed: `cargo xt compare native torrentbytes`"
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

    /// Prowlarr's session: a search without `my.php`
    /// posts the form, follows the redirect and asks once more; every site category as
    /// `c<id>=1`; one request per search, no paging.
    #[test]
    fn torrentbytes_logs_in_as_observed() {
        let doc = golden(Phase::Cases);
        let s = |rest: &str| format!("GET /browse.php?incldead=1&search={rest}");
        assert_eq!(
            asked(step(&doc, "login", "search", Some("first"))),
            [
                format!("{} 200", s("&sc=1")),
                "POST /takelogin.php 302".into(),
                "GET / 200".into(),
                format!("{} 200", s("&sc=1"))
            ]
        );
        assert_eq!(asked(step(&doc, "login", "search", Some("second"))), [format!("{} 200", s("Some+Film&sc=1"))]);
        let post = &step(&doc, "login", "search", Some("first"))["upstream"][1];
        assert_eq!(
            post["body"].as_str(),
            Some(format!("username={USER}&password={PASS}&returnto=%2F&login=Log+in!").as_str())
        );
        assert_eq!(asked(step(&doc, "paging", "search", Some("page-2"))), Vec::<String>::new());
        assert_eq!(asked(step(&doc, "cats-a", "search", Some("movies-uhd"))), [format!("{} 200", s("&sc=1&c49=1"))]);
    }

    /// What Prowlarr fails and what it answers empty or otherwise (the declared differences'
    /// evidence).
    #[test]
    fn torrentbytes_failures_as_observed() {
        let doc = golden(Phase::Cases);
        let items = |g: &str, case: &str| step(&doc, g, "search", Some(case))["items"].as_array().map_or(0, Vec::len);
        assert_eq!(
            (items("row-blank-middle", "row-blank-middle"), items("row-blank-first", "row-blank-first")),
            (2, 0)
        );
        for (g, case) in [("logged-out", "keyword"), ("maintenance", "keyword"), ("redirect-login", "keyword")] {
            assert_eq!(items(g, case), 0, "{g}");
        }
    }
}
