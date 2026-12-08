//! XSpeeds: the model of its pages and the case table. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/XSpeeds.cs` speaks it (read as data, custom-code rule): a
//! login by form, `GET <base>login.php` (the landing page, its cookies kept) then `POST
//! <base>takelogin.php` with `username` and `password`, redirects followed; logged in when the
//! page holds `logout.php`, otherwise the text of `.left_side table:nth-of-type(1)
//! tr:nth-of-type(2)` or `div.notification-body` is the error. Every search is `GET
//! <base>browse.php?category=<one site id or 0>&include_dead_torrents=yes&sort=added&order=desc`,
//! with `&do=search&keywords=<term>&search_type=t_name` for a term; a page without `logout.php`
//! means the session ended (log in, ask once more). Rows: `table#sortabletable > tbody >
//! tr:has(a[href*="details.php?id="])`: the category link in the first cell, the details link in
//! a `div` of the second (the icons' titles: `Free Torrent`, `Silver Torrent`, `x2 Torrent`), its
//! tooltip's second `div` the genre, its last `div` the date (`dd-MM-yyyy HH:mm`), the download
//! link, the size in the fifth cell, snatches, seeders and leechers in the sixth to eighth. No
//! account and no public page here: the markup beyond what Prowlarr's parser reads is assumed.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "xspeeds",
    implementation: "XSpeeds",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

pub(super) const USER: &str = "dredgr-user";
/// Fake, as are the cookies; their dashes keep them from looking like secrets to the pre-push
/// check.
pub(super) const PASS: &str = "dredgr-pass-fake-0000-0007";
const SESSION: &str = "xs_session=dredgr-session-fake-0001";
const SESSION2: &str = "xs_session=dredgr-session-fake-0002";
/// The landing page's cookie (Prowlarr sends it with the form).
const LANDING: &str = "PHPSESSID=dredgr-landing-fake-0001";

pub(super) const LANDING_PAGE: &str = "login.php";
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
    title: &'static str,
    details: String,
    /// The titles of the icons after the title (`Free Torrent`).
    icons: Vec<&'static str>,
    /// The tooltip's second `div` (`None`: no tooltip).
    genre: Option<&'static str>,
    /// The second cell's last `div` (`None`: none).
    date: Option<&'static str>,
    /// The fourth cell (the download link).
    download: String,
    /// The query of the file's address (`download.php?<file>`).
    file: String,
    size: &'static str,
    grabs: &'static str,
    seeders: &'static str,
    leechers: &'static str,
}

fn r(id: u32, cat: &str, title: &'static str, date: &'static str) -> R {
    let file = format!("id={id}&name={}.torrent", title.replace(' ', "."));
    R {
        id,
        cat: format!("<a href=\"browse.php?category={cat}\"><img src=\"pic/caticons/{cat}.png\" alt=\"cat\"></a>"),
        title,
        details: format!("{{BASE}}details.php?id={id}"),
        icons: vec![],
        genre: Some("Action | Drama"),
        date: Some(date),
        download: format!(
            "<a href=\"{{BASE}}download.php?{}\"><img src=\"pic/download.png\" alt=\"Download\"></a>",
            file.replace('&', "&amp;")
        ),
        file,
        size: "8.74 GB",
        grabs: "40",
        seeders: "12",
        leechers: "3",
    }
}

/// Rows of every kind: movies, TV, music, games, the icons.
fn rows_full() -> Vec<R> {
    let mut v = vec![
        r(1001, "117", "Some Film 2020 UHD BluRay 2160p HEVC DTS-HD MA 7.1-GRP", "21-11-2026 18:45"),
        r(1002, "145", "Some Film 2020 1080p BluRay DTS x264-GRP", "20-11-2026 07:05"),
        r(1003, "129", "Some Show S01E02 1080p WEB-DL DD5.1 H.264-GRP", "19-11-2026 23:59"),
        r(1004, "127", "Some Show S01 2160p WEB-DL DDP5.1 HEVC-GRP", "01-10-2026 00:00"),
        r(1005, "135", "Some Artist - Some Album 2020 FLAC", "15-01-2025 12:30"),
        r(1006, "6", "Some Game v1.0-GRP", "31-12-2024 09:00"),
        r(1007, "139", "Some Film 2021 1080p WEB-DL-GRP", "02-02-2023 02:02"),
        r(1008, "70", "Some Anime S02E05 1080p WEB-DL-GRP", "10-03-2022 10:10"),
    ];
    v[1].icons = vec!["Free Torrent"];
    v[1].genre = None;
    v[2].icons = vec!["Silver Torrent", "x2 Torrent"];
    v[3].icons = vec!["Sitewide Free Torrent"];
    v[4].icons = vec!["x2 Torrent"];
    v[7].size = "512.5 MB";
    v
}

fn few() -> Vec<R> {
    rows_full().into_iter().take(3).collect()
}

fn many(n: u32) -> Vec<R> {
    (0..n).map(|i| r(2000 + i, "145", "Many Film 2020 1080p BluRay x264-GRP", "18-11-2026 12:00")).collect()
}

fn row(r: &R) -> String {
    let icons: String = r.icons.iter().map(|i| format!(" <img src=\"pic/icon.png\" title=\"{i}\" alt=\"\">")).collect();
    let tip = r.genre.map_or(String::new(), |g| {
        format!("<div class=\"tooltip-content\"><div>{}</div><div>{g}</div></div>", r.title)
    });
    let date = r.date.map_or(String::new(), |d| format!("<div class=\"added\">{d}</div>"));
    let mut s = String::from("<tr>");
    s += &format!("<td class=\"cat\">{}</td>", r.cat);
    s += &format!(
        "<td class=\"name\"><div class=\"title\"><a href=\"{}\">{}</a>{icons}</div>{tip}{date}</td>",
        r.details, r.title
    );
    s += &format!("<td><a href=\"comment.php?id={}\">0</a></td>", r.id);
    s += &format!("<td>{}</td>", r.download);
    s += &format!("<td>{}</td>", r.size);
    s += &format!("<td>{}</td>", r.grabs);
    s += &format!("<td>{}</td>", r.seeders);
    s += &format!("<td>{}</td>", r.leechers);
    s += "<td><a href=\"userdetails.php?id=5\">uploader</a></td>";
    s + "</tr>"
}

/// The header row (no details link: not a torrent).
const HEADER: &str = "<tr><td class=\"colhead\">Type</td><td class=\"colhead\"><a href=\"browse.php?sort=name\">Name</a></td><td class=\"colhead\">C</td><td class=\"colhead\">DL</td><td class=\"colhead\">Size</td><td class=\"colhead\">Snatched</td><td class=\"colhead\">S</td><td class=\"colhead\">L</td><td class=\"colhead\">Uploader</td></tr>";

fn rows(rs: &[R]) -> String {
    rs.iter().map(row).collect()
}

/// A logged-in page (the menu's logout link), `content` below it.
fn logged_in(content: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><title>XSpeeds - Browse</title></head><body><div id=\"menu\"><a href=\"index.php\">Home</a> <a href=\"browse.php\">Browse</a> <a href=\"logout.php\">Logout</a></div><div class=\"content\">{content}</div></body></html>"
    )
}

fn table(body: &str) -> String {
    format!("<table id=\"sortabletable\" class=\"sortable\" width=\"100%\"><tbody>{HEADER}{body}</tbody></table>")
}

fn page(rs: &[R]) -> String {
    logged_in(&table(&rows(rs)))
}

const HTML: &str = "text/html; charset=utf-8";

/// The login page, `error` in the left side's table when set.
fn login_page(error: Option<&str>) -> String {
    let e = error.map_or(String::new(), |e| format!("<div class=\"left_side\"><table class=\"main\"><tr><td class=\"colhead\">Login failed!</td></tr><tr><td>{e}</td></tr></table></div>"));
    format!(
        "<!DOCTYPE html><html><head><title>XSpeeds - Login</title></head><body>{e}<form method=\"post\" action=\"takelogin.php\"><table><tr><td>Username:</td><td><input type=\"text\" name=\"username\"></td></tr><tr><td>Password:</td><td><input type=\"password\" name=\"password\"></td></tr></table><input type=\"submit\" value=\"Log in!\"></form></body></html>"
    )
}

fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": SEARCH, "status": status, "content_type": content_type, "body": body, "needs_session": true})
}

/// The login route: a redirect to the home page with the session cookie.
fn login_ok() -> Value {
    json!({"method": "POST", "path": LOGIN, "status": 302, "content_type": HTML, "headers": [["Location", "index.php"]], "body": "", "login": true})
}

/// The login page again with the error: the answer to wrong credentials (no cookie).
fn login_wrong() -> Value {
    json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": login_page(Some("Username or password incorrect"))})
}

/// The landing page: the login page with a cookie of its own.
fn landing() -> Value {
    json!({"method": "GET", "path": LANDING_PAGE, "status": 200, "content_type": HTML, "headers": [["Set-Cookie", format!("{LANDING}; path=/")]], "body": login_page(None)})
}

/// Pages asked without the session are answered with the login page, as the site does.
fn site_all(landing: Value, login: Value, cookie: &str, search: Value, rs: &[R], file: Option<Value>) -> Value {
    let mut routes = vec![landing, login];
    let mut files: Vec<String> = rs.iter().chain(&rows_full()).map(|r| r.file.clone()).collect();
    files.sort();
    files.dedup();
    for query in files {
        let mut f = file
            .clone()
            .unwrap_or_else(|| json!({"status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
        f["method"] = json!("GET");
        f["path"] = json!("download.php");
        f["query"] = json!(query);
        f["needs_session"] = json!(true);
        routes.push(f);
    }
    routes.push(json!({"method": "GET", "path": "index.php", "status": 200, "content_type": HTML, "body": logged_in("<p>News</p>"), "needs_session": true}));
    routes.push(search);
    json!({"kind": "json", "total": 0, "routes": routes,
        "session": {"cookie": cookie, "logged_out": {"status": 200, "content_type": HTML, "body": login_page(None)}}})
}

fn site_full(login: Value, cookie: &str, search: Value, rs: &[R], file: Option<Value>) -> Value {
    site_all(landing(), login, cookie, search, rs, file)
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
                q("q-punct", "Some Film (2020) [x] a_b c-d e,f g!h #1 $2 'q' \"r\" *s+ t/u ~v"),
                q("q-special", "Café & co +1 a’b–c 100% 日本"),
                q("spaces", "  lead  and   trail  "),
                q("short", "a"),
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
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt0111161")]),
                search("tv-dots", &[("t", "tvsearch"), ("q", "Some.Show.US"), ("season", "1")]),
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
                search("book-q", &[("t", "book"), ("q", "Some Book")]),
                search("book-author", &[("t", "book"), ("author", "Some Author")]),
                search("search-imdb", &[("t", "search"), ("imdbid", "tt0111161")]),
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
                search("movies-dvd", &[("t", "search"), ("cat", "2070")]),
                search("movies-bluray", &[("t", "search"), ("cat", "2050")]),
                search("tv", &[("t", "search"), ("cat", "5000")]),
                search("tv-doc", &[("t", "tvsearch"), ("q", "Some Show"), ("cat", "5080")]),
            ],
        },
        Group {
            name: "cats-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows_full()) },
                Step::Add { force: false },
                search("audio-lossless", &[("t", "search"), ("cat", "3040")]),
                search("audiobook", &[("t", "search"), ("cat", "3030")]),
                search("pc-mac", &[("t", "search"), ("cat", "4030")]),
                search("custom", &[("t", "search"), ("cat", "100117")]),
                search("custom-two", &[("t", "search"), ("cat", "100117,100145")]),
                search("custom-totm", &[("t", "search"), ("cat", "100139")]),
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
                search("custom-and-parent", &[("t", "search"), ("cat", "100117,2045")]),
                search("anime", &[("t", "search"), ("cat", "5070")]),
                search("xbox", &[("t", "search"), ("cat", "1040")]),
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
            name: "freeleech",
            settings: creds(&[("freeleechOnly", json!(true))]),
            steps: vec![
                Step::Site { site: site(&rows_full()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "Some Film"), ("cat", "2040")]),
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
            settings: vec![("username", json!(" a&b=c d+e ")), ("password", json!("p%w&x=y ü"))],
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
    let logins: [(&'static str, Value); 11] = [
        ("login-500", post(500, "<html>Error</html>".into(), json!([]))),
        ("login-500-logout", post(500, logged_in("<p>Error</p>"), json!([]))),
        ("login-403", post(403, "<html>Forbidden</html>".into(), json!([]))),
        ("login-429", post(429, "<html>Slow down</html>".into(), json!([]))),
        ("login-no-error", post(200, login_page(None), json!([]))),
        ("login-error-notification", post(200, "<html><body><div class=\"notification\"><div class=\"notification-body\">\n\tToo many failed logins\n\t</div></div></body></html>".into(), json!([]))),
        ("login-error-both", post(200, format!("<html><body><div class=\"notification-body\">Second</div>{}</body></html>", login_page(Some("First"))), json!([]))),
        ("login-error-blank", post(200, "<html><body><div class=\"left_side\"><table><tr><td>x</td></tr><tr><td>   </td></tr></table></div><div class=\"notification-body\"> Banned </div></body></html>".into(), json!([]))),
        ("login-error-tabs", post(200, login_page(Some("Wrong\n\tpassword\n\ttry again")), json!([]))),
        ("login-empty", post(200, String::new(), json!([]))),
        ("login-redirect-login", post(302, String::new(), json!([["Location", "login.php"]]))),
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
    let lands: [(&'static str, Value); 3] = [
        (
            "landing-500",
            json!({"method": "GET", "path": LANDING_PAGE, "status": 500, "content_type": HTML, "body": "<html>Error</html>"}),
        ),
        (
            "landing-404",
            json!({"method": "GET", "path": LANDING_PAGE, "status": 404, "content_type": HTML, "body": "<html>Not found</html>"}),
        ),
        (
            "landing-redirect",
            json!({"method": "GET", "path": LANDING_PAGE, "status": 302, "content_type": HTML, "headers": [["Location", "index.php"]], "body": ""}),
        ),
    ];
    for (name, land) in lands {
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_all(land, login_ok(), SESSION, search_route(200, HTML, &page(&few())), &[], None),
                },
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
    let failing: [(&'static str, Value); 19] = [
        ("e400", search_route(400, HTML, &page(&few()))),
        ("e403", search_route(403, HTML, "<html>Forbidden</html>")),
        ("e404", search_route(404, HTML, &page(&few()))),
        ("e429", search_route(429, HTML, "<html>Slow down</html>")),
        ("e500", search_route(500, HTML, "<html>Server Error</html>")),
        ("e500-logged-in", search_route(500, HTML, &logged_in("<p>Error</p>"))),
        ("e503", search_route(503, HTML, "<html>Down</html>")),
        ("redirect-login", redirect("login.php")),
        ("redirect-other", redirect("index.php")),
        ("logged-out", search_route(200, HTML, &login_page(None))),
        ("maintenance", search_route(200, HTML, "<html>Site maintenance</html>")),
        ("no-table", search_route(200, HTML, &logged_in("<p>Nothing found!</p>"))),
        ("header-only", search_route(200, HTML, &logged_in(&table("")))),
        ("rows-no-logout", search_route(200, HTML, &format!("<html><body>{}</body></html>", table(&rows(&few()))))),
        ("empty-body", search_route(200, HTML, "")),
        ("json", search_route(200, "application/json", r#"{"status":"failure","error":"bad credentials"}"#)),
        ("no-type", search_route(200, "", &page(&few()))),
        ("latin1-type", search_route(200, "text/html; charset=iso-8859-1", &page(&rows_full()))),
        ("logout-in-comment", search_route(200, HTML, "<html><body><!-- logout.php --><p>Down</p></body></html>")),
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
        ("cat-unknown", |r| r.cat = "<a href=\"browse.php?category=999\">x</a>".into()),
        ("cat-no-query", |r| r.cat = "<a href=\"browse.php\">x</a>".into()),
        ("cat-no-href", |r| r.cat = "<a name=\"c\">x</a>".into()),
        ("cat-text", |r| r.cat = "<a href=\"browse.php?category=abc\">x</a>".into()),
        ("cat-second-arg", |r| r.cat = "<a href=\"browse.php?incldead=1&amp;category=129\">x</a>".into()),
        ("cat-absolute", |r| r.cat = "<a href=\"https://www.xspeeds.eu/browse.php?category=129\">x</a>".into()),
        ("cat-totm", |r| r.cat = "<a href=\"browse.php?category=139\">x</a>".into()),
        ("cat-totw", |r| r.cat = "<a href=\"browse.php?category=138\">x</a>".into()),
        ("title-entities", |r| r.title = "Rock &amp; Roll <b>Live</b> “Quotes” ’n 2020 1080p"),
        ("title-spaces", |r| r.title = "  Some  Film   2020 1080p  "),
        ("title-blank", |r| r.title = "   "),
        ("details-relative", |r| r.details = format!("details.php?id={}", r.id)),
        ("details-rooted", |r| r.details = format!("/details.php?id={}&amp;hit=1", r.id)),
        ("details-other-host", |r| r.details = format!("https://mirror.test/details.php?id={}", r.id)),
        ("genre-none", |r| r.genre = None),
        ("genre-blank", |r| r.genre = Some("   ")),
        ("genre-spaces", |r| r.genre = Some(" Action &amp; Adventure | Sci-Fi |  Drama ")),
        ("genre-nbsp", |r| r.genre = Some("Action\u{a0}|\u{a0}Drama")),
        ("download-none", |r| r.download = String::new()),
        ("download-relative", |r| {
            r.download = format!("<a href=\"download.php?{}\">DL</a>", r.file.replace('&', "&amp;"))
        }),
        ("download-elsewhere", |r| r.download = "<span>n/a</span>".into()),
        ("size-mib", |r| r.size = "1,234.56 MiB"),
        ("size-tb", |r| r.size = "1.5 TB"),
        ("size-bytes", |r| r.size = "123456 B"),
        ("size-text", |r| r.size = "unknown"),
        ("size-blank", |r| r.size = ""),
        ("size-br", |r| r.size = "8.74<br>GB"),
        ("date-none", |r| r.date = None),
        ("date-other", |r| r.date = Some("21/11/2026 18:45")),
        ("date-seconds", |r| r.date = Some("21-11-2026 18:45:59")),
        ("date-words", |r| r.date = Some("Added: 21-11-2026 18:45 by someone")),
        ("date-one-digit", |r| r.date = Some("1-11-2026 18:45")),
        ("date-feb-30", |r| r.date = Some("30-02-2026 10:00")),
        ("date-hour-25", |r| r.date = Some("21-11-2026 25:00")),
        ("date-two", |r| r.date = Some("21-11-2026 18:45 / 01-01-2020 00:00")),
        ("date-nested", |r| r.date = Some("<span>21-11-2026</span> <b>18:45</b>")),
        ("seeders-text", |r| r.seeders = "-"),
        ("leechers-text", |r| r.leechers = "n/a"),
        ("grabs-text", |r| r.grabs = "---"),
        ("counts-commas", |r| {
            r.seeders = "1,234";
            r.leechers = " 5 ";
            r.grabs = "12,345";
        }),
        ("counts-linked", |r| {
            r.seeders = "<a href=\"peerlist.php?id=1\"><font color=\"#00ff00\">7</font></a>";
            r.leechers = "<a href=\"peerlist.php?id=1\">2</a>";
        }),
        ("seeders-big", |r| r.seeders = "3000000000"),
        ("seeders-neg", |r| r.seeders = "-3"),
        ("icon-free", |r| r.icons = vec!["Free Torrent"]),
        ("icon-free-suffix", |r| r.icons = vec!["Free Torrent (24h)"]),
        ("icon-sitewide", |r| r.icons = vec!["Sitewide Free Torrent"]),
        ("icon-silver", |r| r.icons = vec!["Silver Torrent"]),
        ("icon-free-silver", |r| r.icons = vec!["Silver Torrent", "Free Torrent"]),
        ("icon-x2", |r| r.icons = vec!["x2 Torrent"]),
        ("icon-x2-free", |r| r.icons = vec!["x2 Torrent", "Free Torrent"]),
        ("icon-lower", |r| r.icons = vec!["free torrent", "X2 Torrent"]),
        ("icon-other", |r| r.icons = vec!["Not Free Torrent"]),
    ];
    for (name, change) in variants {
        let mut rs = rows_full();
        change(&mut rs[0]);
        g.push(variant_group(name, site(&rs)));
    }
    let full = rows_full();
    let shapes: [(&'static str, String); 10] = [
        ("row-twice", logged_in(&table(&format!("{}{}", rows(&full), row(&full[0]))))),
        (
            "row-short",
            logged_in(&table(&format!(
                "<tr><td><a href=\"browse.php?category=145\">x</a></td><td><div><a href=\"details.php?id=9\">Short</a></div><div>18-11-2026 12:00</div></td></tr>{}",
                rows(&full)
            ))),
        ),
        (
            "row-link-elsewhere",
            logged_in(&table(&format!(
                "<tr><td colspan=\"9\">Featured: <a href=\"details.php?id=9\">Short</a></td></tr>{}",
                rows(&full)
            ))),
        ),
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
                "<tr><td><table class=\"x\"><tr><td><div><a href=\"details.php?id=9\">nested</a></div></td></tr></table></td></tr>{}",
                rows(&full)
            ))),
        ),
        (
            "other-table",
            logged_in(&format!(
                "<table id=\"featured\"><tbody>{}</tbody></table>{}",
                rows(&full[..1]),
                table(&rows(&full[1..]))
            )),
        ),
        ("class-not-id", logged_in(&format!("<table class=\"sortabletable\"><tbody>{}</tbody></table>", rows(&full)))),
        (
            "th-cells",
            logged_in(&table(&rows(&full).replacen("<td class=\"cat\">", "<th class=\"cat\">", 1).replacen(
                "</td><td class=\"name\">",
                "</th><td class=\"name\">",
                1,
            ))),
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
        group("c-logged-out", failing(200, &login_page(None), None)),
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
            "the model changed: `cargo xt compare native xspeeds`"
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

    /// Prowlarr's session: a search without `logout.php`
    /// fetches the login page, posts the form with its cookies, follows the redirect and asks once
    /// more; one category or `0`; one request per search, no paging; a landing page answered 404
    /// fails the login.
    #[test]
    fn xspeeds_logs_in_as_observed() {
        let doc = golden(Phase::Cases);
        let s =
            |rest: &str| format!("GET /browse.php?category=0&include_dead_torrents=yes&sort=added&order=desc{rest}");
        assert_eq!(
            asked(step(&doc, "login", "search", Some("first"))),
            [
                format!("{} 200", s("")),
                "GET /login.php 200".into(),
                "POST /takelogin.php 302".into(),
                "GET /index.php 200".into(),
                format!("{} 200", s(""))
            ]
        );
        assert_eq!(
            asked(step(&doc, "login", "search", Some("second"))),
            [format!("{} 200", s("&do=search&keywords=Some+Film&search_type=t_name"))]
        );
        let post = &step(&doc, "login", "search", Some("first"))["upstream"][2];
        assert_eq!(post["body"].as_str(), Some(format!("username={USER}&password={PASS}").as_str()));
        assert!(
            post["headers"]
                .as_array()
                .expect("headers")
                .iter()
                .any(|h| h[0] == "cookie" && h[1].as_str().is_some_and(|c| c.starts_with("PHPSESSID=dredgr-landing")))
        );
        assert_eq!(asked(step(&doc, "paging", "search", Some("page-2"))), Vec::<String>::new());
        assert_eq!(
            asked(step(&doc, "cats-a", "search", Some("movies-dvd"))),
            ["GET /browse.php?category=10&include_dead_torrents=yes&sort=added&order=desc 200"]
        );
        assert_eq!(
            asked(step(&doc, "landing-404", "add", None)).last().map(String::as_str),
            Some("GET /login.php 404")
        );
    }

    /// What Prowlarr fails and what it answers empty or otherwise (the declared differences'
    /// evidence).
    #[test]
    fn xspeeds_failures_as_observed() {
        let doc = golden(Phase::Cases);
        let status = |g: &str, case: &str| step(&doc, g, "search", Some(case))["status"].as_u64();
        for (g, case, want) in [
            ("cat-none", "cat-none", 429),
            ("cat-no-query", "cat-no-query", 429),
            ("date-feb-30", "date-feb-30", 429),
            ("download-relative", "download-relative", 500),
            ("download-none", "download-none", 200),
            ("e403", "keyword", 200),
            ("e500", "keyword", 429),
            ("rows-no-logout", "keyword", 200),
        ] {
            assert_eq!(status(g, case), Some(want), "{g}");
        }
        for (g, case) in
            [("e403", "keyword"), ("logged-out", "keyword"), ("maintenance", "keyword"), ("redirect-login", "keyword")]
        {
            assert!(step(&doc, g, "search", Some(case))["items"].as_array().is_none_or(Vec::is_empty), "{g}");
        }
        let items = |g: &str, case: &str| step(&doc, g, "search", Some(case))["items"].as_array().map(Vec::len);
        assert_eq!(
            (
                items("download-none", "download-none"),
                items("row-twice", "row-twice"),
                items("rows-no-logout", "keyword")
            ),
            (Some(8), Some(8), Some(3))
        );
        assert_eq!(
            step(&doc, "cat-totm", "search", Some("cat-totm"))["items"][0]["category"].as_str(),
            Some("5000,100139,2000,100139")
        );
    }
}
