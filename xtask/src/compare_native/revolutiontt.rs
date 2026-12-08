//! RevolutionTT: the model of its pages and the case table. The protocol as
//! Prowlarr 2.7.0.5723's `Indexers/Definitions/RevolutionTT.cs` speaks it (read as data,
//! custom-code rule): a login by form, `GET <base>login.php` (its cookies kept) then `POST
//! <base>takelogin.php` with `username` and `password`, redirects followed; logged in when the
//! page holds `/logout.php`, otherwise "RevolutionTT authentication failed" (no reason read).
//! Every search is `GET <base>browse.php?incldead=1&titleonly=1&search=<term>` (an IMDb id
//! `titleonly=0&search=<tt..>`) and `&c<site id>=1` for each site category asked, its redirects
//! not followed: a redirect or a page without `/logout.php` means the session ended (log in, ask
//! once more). Rows: `#torrents-table > tbody > tr` after the first: the category link in
//! `.br_type`, the details link in `.br_right` (its `b` the title, a `[REQ] ` cut), the download
//! link in the fourth cell (none: a banner, passed over), the date in the sixth's `nobr`
//! (`yyyy-MM-ddHH:mm:ss` as its text runs together), the size before the seventh's first tag and
//! the files its link, snatches, seeders and leechers in the eighth to tenth, an IMDb link
//! anywhere. No account and no public page here: the markup beyond what Prowlarr's parser reads
//! is assumed.
//!
//! The credentials and cookies are fake; their dashes keep them from looking like secrets to the
//! pre-push check.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "revolutiontt",
    implementation: "RevolutionTT",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

pub(super) const USER: &str = "dredgr-user";
pub(super) const PASS: &str = "dredgr-pass-fake-0000-0012";
const SESSION: &str = "rtt_pass=dredgr-session-fake-0001";
const SESSION2: &str = "rtt_pass=dredgr-session-fake-0002";
/// The login page's cookie (Prowlarr sends it with the form).
const LANDING: &str = "PHPSESSID=dredgr-landing-fake-0001";

pub(super) const LANDING_PAGE: &str = "login.php";
pub(super) const LOGIN: &str = "takelogin.php";
pub(super) const SEARCH: &str = "browse.php";

fn creds(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("username", json!(USER)), ("password", json!(PASS))];
    s.extend(extra.iter().cloned());
    s
}

#[derive(Clone)]
struct R {
    id: u32,
    /// The first cell's inside (the category link).
    cat: String,
    /// The second cell's inside (the details link, the IMDb link).
    name: String,
    /// The fourth cell's inside (the download link).
    download: String,
    file: String,
    /// The sixth cell's inside (the date in a `nobr`).
    date: String,
    /// The seventh cell's inside (the size, then the files' link).
    size: String,
    grabs: &'static str,
    seeders: &'static str,
    leechers: &'static str,
}

fn cat_link(cat: &str) -> String {
    format!("<a href=\"browse.php?cat={cat}\"><img src=\"/pic/cats/{cat}.png\" alt=\"cat\" border=\"0\"></a>")
}

fn details(id: u32, title: &str) -> String {
    format!("<a href=\"details.php?id={id}\"><b>{title}</b></a>")
}

fn imdb(tt: &str) -> String {
    format!(
        " <a href=\"https://www.imdb.com/title/{tt}\" target=\"_blank\"><img src=\"/pic/imdb.png\" alt=\"IMDb\"></a>"
    )
}

fn nobr(date: &str, time: &str) -> String {
    format!("<nobr>{date}<br>{time}</nobr>")
}

fn r(id: u32, cat: &str, title: &str, date: &str) -> R {
    let file = format!("download.php/{id}/{}.torrent", title.replace(' ', "."));
    let (d, t) = date.split_once(' ').expect("a date and a time");
    R {
        id,
        cat: cat_link(cat),
        name: details(id, title),
        download: format!("<a href=\"{file}\"><img src=\"/pic/download.png\" alt=\"Download\"></a>"),
        file,
        date: nobr(d, t),
        size: format!("8.74 GB<br><a href=\"filelist.php?id={id}\">12</a>"),
        grabs: "40",
        seeders: "12",
        leechers: "3",
    }
}

/// Rows of every kind: movies, TV, music, books, games, an IMDb link, a fulfilled request.
fn rows_full() -> Vec<R> {
    let mut v = vec![
        r(1001, "12", "Some Film 2020 1080p BluRay DTS x264-GRP", "2026-11-21 18:45:12"),
        r(1002, "10", "Some Film 2020 COMPLETE BLURAY-GRP", "2026-11-20 07:05:00"),
        r(1003, "42", "Some Show S01E02 1080p WEB-DL DD5.1 H.264-GRP", "2026-11-19 23:59:59"),
        r(1004, "41", "Some Show S01 480p WEB-DL-GRP", "2026-10-01 00:00:00"),
        r(1005, "8", "Some Artist - Some Album 2020 FLAC", "2025-01-15 12:30:00"),
        r(1006, "36", "Some Author - Some Book 2020 EPUB", "2024-12-31 09:00:00"),
        r(1007, "21", "Some Game v1.0-GRP", "2023-02-02 02:02:02"),
        r(1008, "23", "Some Anime S02E05 1080p WEB-DL-GRP", "2022-03-10 10:10:10"),
    ];
    v[0].name += &imdb("tt0111161");
    v[1].name = details(1002, "[REQ] Some Film 2020 COMPLETE BLURAY-GRP");
    v[4].size = "512.5 MB<br><a href=\"filelist.php?id=1005\">14</a>".into();
    v
}

fn few() -> Vec<R> {
    rows_full().into_iter().take(3).collect()
}

fn many(n: u32) -> Vec<R> {
    (0..n).map(|i| r(2000 + i, "12", "Many Film 2020 1080p BluRay x264-GRP", "2026-11-18 12:00:00")).collect()
}

fn row(r: &R) -> String {
    let mut s = String::from("<tr>");
    s += &format!("<td class=\"br_type\">{}</td>", r.cat);
    s += &format!("<td class=\"br_right\">{}</td>", r.name);
    s += &format!("<td><a href=\"bookmark.php?id={}\"><img src=\"/pic/bookmark.png\" alt=\"B\"></a></td>", r.id);
    s += &format!("<td>{}</td>", r.download);
    s += &format!("<td><a href=\"details.php?id={}#comments\">0</a></td>", r.id);
    s += &format!("<td>{}</td>", r.date);
    s += &format!("<td>{}</td>", r.size);
    s += &format!("<td>{}</td>", r.grabs);
    s += &format!("<td>{}</td>", r.seeders);
    s += &format!("<td>{}</td>", r.leechers);
    s += "<td><a href=\"userdetails.php?id=5\">uploader</a></td>";
    s + "</tr>"
}

/// The header row (Prowlarr passes over the first row, whatever it is).
const HEADER: &str = "<tr><td class=\"colhead\">Type</td><td class=\"colhead\"><a href=\"browse.php?sort=1\">Name</a></td><td class=\"colhead\">B</td><td class=\"colhead\">DL</td><td class=\"colhead\">C</td><td class=\"colhead\">Added</td><td class=\"colhead\">Size</td><td class=\"colhead\">Snatched</td><td class=\"colhead\">S</td><td class=\"colhead\">L</td><td class=\"colhead\">Uploader</td></tr>";

fn rows(rs: &[R]) -> String {
    rs.iter().map(row).collect()
}

/// A logged-in page (the menu's logout link), `content` below it.
fn logged_in(content: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><title>RevolutionTT :: Browse</title></head><body><div id=\"menu\"><a href=\"/index.php\">Home</a> <a href=\"/browse.php\">Browse</a> <a href=\"/logout.php\">Logout</a></div><div class=\"content\">{content}</div></body></html>"
    )
}

fn table(body: &str) -> String {
    format!("<table id=\"torrents-table\" class=\"torrents\" width=\"100%\"><tbody>{HEADER}{body}</tbody></table>")
}

fn page(rs: &[R]) -> String {
    logged_in(&table(&rows(rs)))
}

const HTML: &str = "text/html; charset=utf-8";

fn login_page(error: Option<&str>) -> String {
    let e = error.map_or(String::new(), |e| format!("<div class=\"error\"><h2>Login failed!</h2><p>{e}</p></div>"));
    format!(
        "<!DOCTYPE html><html><head><title>RevolutionTT :: Login</title></head><body>{e}<form method=\"post\" action=\"takelogin.php\"><table><tr><td>Username:</td><td><input type=\"text\" name=\"username\"></td></tr><tr><td>Password:</td><td><input type=\"password\" name=\"password\"></td></tr></table><input type=\"submit\" value=\"Log in\"></form><a href=\"/signup.php\">Sign up</a></body></html>"
    )
}

fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": SEARCH, "status": status, "content_type": content_type, "body": body, "needs_session": true})
}

fn login_ok() -> Value {
    json!({"method": "POST", "path": LOGIN, "status": 302, "content_type": HTML, "headers": [["Location", "/index.php"]], "body": "", "login": true})
}

/// The login page again with the error: the answer to wrong credentials (no cookie).
fn login_wrong() -> Value {
    json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": login_page(Some("Username or password incorrect"))})
}

fn landing() -> Value {
    json!({"method": "GET", "path": LANDING_PAGE, "status": 200, "content_type": HTML, "headers": [["Set-Cookie", format!("{LANDING}; path=/")]], "body": login_page(None)})
}

fn redirect(to: &str) -> Value {
    json!({"method": "GET", "path": SEARCH, "status": 302, "content_type": HTML, "headers": [["Location", to]], "body": "", "needs_session": true})
}

fn site_all(
    landing: Value,
    login: Value,
    cookie: &str,
    search: Value,
    rs: &[R],
    file: Option<Value>,
    logged_out: Option<Value>,
) -> Value {
    let mut routes = vec![landing, login];
    let mut files: Vec<String> = rs.iter().chain(&rows_full()).map(|r| r.file.clone()).collect();
    files.sort();
    files.dedup();
    for path in files {
        let mut f = file
            .clone()
            .unwrap_or_else(|| json!({"status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
        f["method"] = json!("GET");
        f["path"] = json!(path);
        f["needs_session"] = json!(true);
        routes.push(f);
    }
    routes.push(json!({"method": "GET", "path": "index.php", "status": 200, "content_type": HTML, "body": logged_in("<p>News</p>"), "needs_session": true}));
    routes.push(
        json!({"method": "GET", "path": "welcome.php", "status": 200, "content_type": HTML, "body": login_page(None)}),
    );
    routes.push(search);
    let logged_out = logged_out.unwrap_or_else(
        || json!({"status": 302, "content_type": HTML, "headers": [["Location", "/login.php"]], "body": ""}),
    );
    json!({"kind": "json", "total": 0, "routes": routes, "session": {"cookie": cookie, "logged_out": logged_out}})
}

fn site_full(login: Value, cookie: &str, search: Value, rs: &[R], file: Option<Value>) -> Value {
    site_all(landing(), login, cookie, search, rs, file, None)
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
                search("book-title", &[("t", "book"), ("q", "Some Book"), ("title", "Other Title")]),
            ],
        },
        Group {
            name: "cats-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows_full()) },
                Step::Add { force: false },
                search("movies", &[("t", "search"), ("cat", "2000")]),
                search("movies-sd", &[("t", "search"), ("cat", "2030")]),
                search("movies-bluray", &[("t", "search"), ("cat", "2050")]),
                search("tv", &[("t", "search"), ("cat", "5000")]),
                search("tv-other", &[("t", "search"), ("cat", "5050")]),
                search("tv-and-movies", &[("t", "search"), ("cat", "5000,2000")]),
                search("anime", &[("t", "search"), ("cat", "5070")]),
            ],
        },
        Group {
            name: "cats-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows_full()) },
                Step::Add { force: false },
                search("books", &[("t", "search"), ("cat", "7000")]),
                search("ebook", &[("t", "search"), ("cat", "7020")]),
                search("books-and-ebook", &[("t", "search"), ("cat", "7000,7020")]),
                search("audio", &[("t", "search"), ("cat", "3000")]),
                search("audio-lossless", &[("t", "search"), ("cat", "3040")]),
                search("pc", &[("t", "search"), ("cat", "4000")]),
                search("pc-games", &[("t", "search"), ("cat", "4050")]),
            ],
        },
        Group {
            name: "cats-c",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows_full()) },
                Step::Add { force: false },
                search("console", &[("t", "search"), ("cat", "1000")]),
                search("xxx", &[("t", "search"), ("cat", "6000")]),
                search("custom", &[("t", "search"), ("cat", "100012")]),
                search("unmapped", &[("t", "search"), ("cat", "8000")]),
                search("part-mapped", &[("t", "search"), ("cat", "2040,8000")]),
                search("movie-cat", &[("t", "movie"), ("q", "Some Film"), ("cat", "2040")]),
                search("music-cat", &[("t", "music"), ("q", "Some Album"), ("cat", "3040")]),
            ],
        },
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
                search("books", &[("t", "book"), ("cat", "7020")]),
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
            name: "login-page-200",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("first", &[("t", "search")]),
                Step::Site {
                    site: site_all(
                        landing(),
                        login_ok(),
                        SESSION2,
                        search_route(200, HTML, &page(&few())),
                        &[],
                        None,
                        Some(json!({"status": 200, "content_type": HTML, "body": login_page(None)})),
                    ),
                },
                search("renewed", &[("t", "search"), ("q", "Some Film")]),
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
            settings: vec![("username", json!(" a&b=c d+e ")), ("password", json!("p%w&x=y ü 日本"))],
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
    let logins: [(&'static str, Value); 10] = [
        ("login-500", post(500, "<html>Error</html>".into(), json!([]))),
        ("login-500-logout", post(500, logged_in("<p>Error</p>"), json!([]))),
        ("login-403", post(403, "<html>Forbidden</html>".into(), json!([]))),
        ("login-429", post(429, "<html>Slow down</html>".into(), json!([]))),
        ("login-no-error", post(200, login_page(None), json!([]))),
        ("login-empty", post(200, String::new(), json!([]))),
        ("login-redirect-login", post(302, String::new(), json!([["Location", "/login.php"]]))),
        (
            "login-logout-relative",
            post(200, "<html><body><a href=\"logout.php\">Logout</a></body></html>".into(), json!([])),
        ),
        (
            "login-logout-absolute",
            post(
                200,
                "<html><body><a href=\"https://revott.me/logout.php\">Logout</a></body></html>".into(),
                json!([]),
            ),
        ),
        (
            "login-logout-in-comment",
            post(200, "<html><body><!-- /logout.php --><p>Banned</p></body></html>".into(), json!([])),
        ),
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
            json!({"method": "GET", "path": LANDING_PAGE, "status": 302, "content_type": HTML, "headers": [["Location", "/welcome.php"]], "body": ""}),
        ),
    ];
    for (name, land) in lands {
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_all(land, login_ok(), SESSION, search_route(200, HTML, &page(&few())), &[], None, None),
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
            json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "magnet:?xt=urn:btih:0000000000000000000000000000000000000078&dn=x"]], "body": ""}),
        ),
        (
            "grab-redirect",
            json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "{BASE}files/moved.torrent"]], "body": ""}),
        ),
        (
            "grab-login",
            json!({"status": 302, "content_type": HTML, "headers": [["Location", "/login.php"]], "body": ""}),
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
    let failing: [(&'static str, Value); 20] = [
        ("e400", search_route(400, HTML, &page(&few()))),
        ("e403", search_route(403, HTML, "<html>Forbidden</html>")),
        ("e404", search_route(404, HTML, &page(&few()))),
        ("e429", search_route(429, HTML, "<html>Slow down</html>")),
        ("e500", search_route(500, HTML, "<html>Server Error</html>")),
        ("e500-logged-in", search_route(500, HTML, &logged_in("<p>Error</p>"))),
        ("e503", search_route(503, HTML, "<html>Down</html>")),
        ("redirect-login", redirect("/login.php")),
        ("redirect-other", redirect("/index.php")),
        (
            "redirect-none",
            json!({"method": "GET", "path": SEARCH, "status": 302, "content_type": HTML, "body": logged_in(&table(&rows(&few()))), "needs_session": true}),
        ),
        ("logged-out", search_route(200, HTML, &login_page(None))),
        ("maintenance", search_route(200, HTML, "<html>Site maintenance</html>")),
        ("no-table", search_route(200, HTML, &logged_in("<p>Nothing found!</p>"))),
        ("header-only", search_route(200, HTML, &logged_in(&table("")))),
        ("rows-no-logout", search_route(200, HTML, &format!("<html><body>{}</body></html>", table(&rows(&few()))))),
        ("logout-relative", search_route(200, HTML, &page(&few()).replace("/logout.php", "logout.php"))),
        ("empty-body", search_route(200, HTML, "")),
        ("json", search_route(200, "application/json", r#"{"status":"failure","error":"bad credentials"}"#)),
        ("latin1-type", search_route(200, "text/html; charset=iso-8859-1", &page(&rows_full()))),
        ("logout-in-comment", search_route(200, HTML, "<html><body><!-- /logout.php --><p>Down</p></body></html>")),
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
        ("cat-text", |r| r.cat = cat_link("abc")),
        ("cat-second-arg", |r| r.cat = "<a href=\"browse.php?cat=42&amp;incldead=1\">x</a>".into()),
        ("cat-first-arg", |r| r.cat = "<a href=\"browse.php?incldead=1&amp;cat=42\">x</a>".into()),
        ("cat-rooted", |r| r.cat = "<a href=\"/browse.php?cat=42\">x</a>".into()),
        ("cat-absolute", |r| r.cat = "<a href=\"https://revott.me/browse.php?cat=42\">x</a>".into()),
        ("cat-books", |r| r.cat = cat_link("36")),
        ("title-req", |r| r.name = details(r.id, "[REQ] Some Film 2020 720p")),
        ("title-req-twice", |r| r.name = details(r.id, "[REQ] [REQ] Some Film 2020 720p")),
        ("title-req-nospace", |r| r.name = details(r.id, "[REQ]Some Film 2020 720p")),
        ("title-req-lower", |r| r.name = details(r.id, "[req] Some Film 2020 720p")),
        ("title-req-only", |r| r.name = details(r.id, "[REQ] ")),
        ("title-entities", |r| r.name = details(r.id, "Rock &amp; Roll <i>Live</i> “Quotes” ’n 2020 1080p")),
        ("title-spaces", |r| r.name = details(r.id, "  Some  Film   2020 1080p  ")),
        ("title-blank", |r| r.name = details(r.id, "   ")),
        ("title-no-b", |r| r.name = format!("<a href=\"details.php?id={}\">Some Film 2020</a>", r.id)),
        ("title-b-outside", |r| r.name = format!("<b><a href=\"details.php?id={}\">Some Film 2020</a></b>", r.id)),
        ("title-two-b", |r| r.name = format!("<a href=\"details.php?id={}\"><b>Some Film</b> <b>2020</b></a>", r.id)),
        ("title-span", |r| {
            r.name = format!("<span><a href=\"details.php?id={}\"><b>Some Film 2020</b></a></span>", r.id)
        }),
        ("details-rooted", |r| {
            r.name = format!("<a href=\"/details.php?id={}&amp;hit=1\"><b>Some Film 2020</b></a>", r.id)
        }),
        ("details-absolute", |r| {
            r.name = format!("<a href=\"https://revott.me/details.php?id={}\"><b>Some Film 2020</b></a>", r.id)
        }),
        ("details-no-href", |r| r.name = "<a name=\"x\"><b>Some Film 2020</b></a>".into()),
        ("imdb-slash", |r| {
            r.name = format!(
                "{} <a href=\"https://www.imdb.com/title/tt0111161/\">IMDb</a>",
                details(r.id, "Some Film 2020")
            )
        }),
        ("imdb-http", |r| {
            r.name =
                format!("{} <a href=\"http://www.imdb.com/title/tt0068646\">IMDb</a>", details(r.id, "Some Film 2020"))
        }),
        ("imdb-short", |r| {
            r.name =
                format!("{} <a href=\"https://www.imdb.com/title/tt123\">IMDb</a>", details(r.id, "Some Film 2020"))
        }),
        ("imdb-long", |r| {
            r.name = format!(
                "{} <a href=\"https://www.imdb.com/title/tt12345678\">IMDb</a>",
                details(r.id, "Some Film 2020")
            )
        }),
        ("imdb-query", |r| {
            r.name = format!(
                "{} <a href=\"https://www.imdb.com/title/tt0111161?ref=x\">IMDb</a>",
                details(r.id, "Some Film 2020")
            )
        }),
        ("imdb-no-www", |r| {
            r.name =
                format!("{} <a href=\"https://imdb.com/title/tt0111161\">IMDb</a>", details(r.id, "Some Film 2020"))
        }),
        ("imdb-text", |r| {
            r.name = format!(
                "{} <a href=\"https://www.imdb.com/find?q=Some+Film\">IMDb</a>",
                details(r.id, "Some Film 2020")
            )
        }),
        ("download-none", |r| r.download = String::new()),
        ("download-rooted", |r| r.download = format!("<a href=\"/{}\">DL</a>", r.file)),
        ("download-absolute", |r| r.download = format!("<a href=\"https://revott.me/{}\">DL</a>", r.file)),
        ("download-nested", |r| r.download = format!("<span><a href=\"{}\">DL</a></span>", r.file)),
        ("download-no-href", |r| r.download = "<a name=\"x\">DL</a>".into()),
        ("size-mib", |r| r.size = "1,234.56 MiB<br><a href=\"filelist.php?id=1\">12</a>".into()),
        ("size-tb", |r| r.size = "1.5 TB<br><a href=\"filelist.php?id=1\">12</a>".into()),
        ("size-bytes", |r| r.size = "123456 bytes<br><a href=\"filelist.php?id=1\">12</a>".into()),
        ("size-text", |r| r.size = "unknown<br><a href=\"filelist.php?id=1\">12</a>".into()),
        ("size-span", |r| r.size = "<span>8.74 GB</span><br><a href=\"filelist.php?id=1\">12</a>".into()),
        ("size-entity", |r| r.size = "8.74&nbsp;GB<br><a href=\"filelist.php?id=1\">12</a>".into()),
        ("size-no-files", |r| r.size = "8.74 GB".into()),
        ("files-text", |r| r.size = "8.74 GB<br><a href=\"filelist.php?id=1\">12 files</a>".into()),
        ("files-commas", |r| r.size = "8.74 GB<br><a href=\"filelist.php?id=1\">1,234</a>".into()),
        ("files-none-text", |r| r.size = "8.74 GB<br><a href=\"filelist.php?id=1\">n/a</a>".into()),
        ("files-nested", |r| r.size = "8.74 GB<br><span><a href=\"filelist.php?id=1\">12</a></span>".into()),
        ("date-space", |r| r.date = "<nobr>2026-11-21 18:45:12</nobr>".into()),
        ("date-no-nobr", |r| r.date = "2026-11-21<br>18:45:12".into()),
        ("date-padded", |r| r.date = "<nobr> 2026-11-21<br>18:45:12 </nobr>".into()),
        ("date-no-seconds", |r| r.date = nobr("2026-11-21", "18:45")),
        ("date-one-digit", |r| r.date = nobr("2026-1-2", "8:45:12")),
        ("date-feb-30", |r| r.date = nobr("2026-02-30", "10:00:00")),
        ("date-hour-24", |r| r.date = nobr("2026-11-21", "24:00:00")),
        ("date-dmy", |r| r.date = nobr("21-11-2026", "18:45:12")),
        ("date-words", |r| r.date = nobr("Today", "18:45:12")),
        ("date-nested", |r| r.date = "<nobr><span>2026-11-21</span><br><b>18:45:12</b></nobr>".into()),
        ("grabs-times", |r| r.grabs = "40<br>times"),
        ("grabs-text", |r| r.grabs = "---"),
        ("grabs-commas", |r| r.grabs = "12,345"),
        ("grabs-linked", |r| r.grabs = "<a href=\"viewsnatches.php?id=1\">40</a>"),
        ("seeders-text", |r| r.seeders = "-"),
        ("leechers-text", |r| r.leechers = "n/a"),
        ("counts-commas", |r| {
            r.seeders = "1,234";
            r.leechers = " 5 ";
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
    let banner = "<tr><td class=\"br_right\" colspan=\"11\"><a href=\"donate.php\"><b>Please donate!</b></a></td></tr>";
    let shapes: [(&'static str, String); 14] = [
        ("row-twice", logged_in(&table(&format!("{}{}", rows(&full), row(&full[0]))))),
        ("banner", logged_in(&table(&format!("{banner}{}", rows(&full))))),
        ("banner-plain", logged_in(&table(&format!("<tr><td colspan=\"11\">Please donate!</td></tr>{}", rows(&full))))),
        ("banner-last", logged_in(&table(&format!("{}{banner}", rows(&full))))),
        (
            "row-short",
            logged_in(&table(&format!(
                "<tr><td class=\"br_type\">{}</td><td class=\"br_right\">{}</td></tr>{}",
                cat_link("12"),
                details(9, "Short"),
                rows(&full)
            ))),
        ),
        ("no-header", logged_in(&format!("<table id=\"torrents-table\"><tbody>{}</tbody></table>", rows(&full)))),
        (
            "thead",
            logged_in(&format!(
                "<table id=\"torrents-table\"><thead>{HEADER}</thead><tbody>{}</tbody></table>",
                rows(&full)
            )),
        ),
        ("no-tbody", logged_in(&format!("<table id=\"torrents-table\">{HEADER}{}</table>", rows(&full)))),
        (
            "two-tbodies",
            logged_in(&format!(
                "<table id=\"torrents-table\"><tbody>{HEADER}{}</tbody><tbody>{}</tbody></table>",
                rows(&full[..2]),
                rows(&full[2..])
            )),
        ),
        (
            "nested-table",
            logged_in(&table(&format!(
                "<tr><td colspan=\"11\"><table class=\"x\"><tr><td class=\"br_right\"><a href=\"details.php?id=9\"><b>nested</b></a></td></tr></table></td></tr>{}",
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
        (
            "class-not-id",
            logged_in(&format!("<table class=\"torrents-table\"><tbody>{HEADER}{}</tbody></table>", rows(&full))),
        ),
        (
            "th-cells",
            logged_in(&table(&rows(&full).replacen("<td class=\"br_type\">", "<th class=\"br_type\">", 1).replacen(
                "</td><td class=\"br_right\">",
                "</th><td class=\"br_right\">",
                1,
            ))),
        ),
        ("two-tables", logged_in(&format!("{}{}", table(&rows(&full[..2])), table(&rows(&full[2..]))))),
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
        group("c-logged-out", site_with(redirect("/login.php"))),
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
            "the model changed: `cargo xt compare native revolutiontt`"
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

    /// Prowlarr's session (what dredgr's RevolutionTT is built on): a search redirected (not
    /// followed) fetches the login page, posts the form with its cookie and no Referer, follows
    /// the redirect and asks once more; logged in on `/logout.php` only; a parent's children in
    /// the mapping's order; one request per search, no paging; TV with an IMDb id not asked.
    #[test]
    fn revolutiontt_logs_in_as_observed() {
        let doc = golden(Phase::Cases);
        let s = |rest: &str| format!("GET /browse.php?incldead=1&titleonly=1&search={rest}");
        assert_eq!(
            asked(step(&doc, "login", "search", Some("first"))),
            [
                format!("{} 302", s("")),
                "GET /login.php 200".into(),
                "POST /takelogin.php 302".into(),
                "GET /index.php 200".into(),
                format!("{} 200", s(""))
            ]
        );
        assert_eq!(asked(step(&doc, "login", "search", Some("second"))), [format!("{} 200", s("Some+Film"))]);
        let post = &step(&doc, "login", "search", Some("first"))["upstream"][2];
        assert_eq!(post["body"].as_str(), Some(format!("username={USER}&password={PASS}").as_str()));
        let headers = post["headers"].as_array().expect("headers");
        assert!(
            headers
                .iter()
                .any(|h| h[0] == "cookie" && h[1].as_str().is_some_and(|c| c.starts_with("PHPSESSID=dredgr-landing")))
        );
        assert!(!headers.iter().any(|h| h[0] == "referer"));
        assert_eq!(step(&doc, "login-logout-relative", "add", None)["status"], 400);
        assert_eq!(
            asked(step(&doc, "cats-a", "search", Some("tv-and-movies"))),
            [format!("{} 200", s("&c23=1&c10=1&c20=1&c12=1&c44=1&c11=1&c19=1&c43=1&c42=1&c45=1&c41=1&c7=1"))]
        );
        assert_eq!(
            asked(step(&doc, "modes-c", "search", Some("movie-imdb-q"))),
            ["GET /browse.php?incldead=1&titleonly=0&search=tt0111161 200"]
        );
        assert_eq!(asked(step(&doc, "modes-b", "search", Some("tv-imdb"))), Vec::<String>::new());
        assert_eq!(asked(step(&doc, "paging", "search", Some("page-2"))), Vec::<String>::new());
        assert_eq!(
            asked(step(&doc, "landing-404", "add", None)).last().map(String::as_str),
            Some("GET /login.php 404")
        );
    }

    /// What Prowlarr fails and what it answers empty or otherwise (the declared differences'
    /// evidence).
    #[test]
    fn revolutiontt_failures_as_observed() {
        let doc = golden(Phase::Cases);
        let status = |g: &str| step(&doc, g, "search", Some(g))["status"].as_u64();
        for (g, want) in [
            ("cat-none", 429),
            ("title-no-b", 429),
            ("banner-plain", 429),
            ("two-tables", 429),
            ("date-space", 429),
            ("banner", 200),
            ("download-none", 200),
        ] {
            assert_eq!(status(g), Some(want), "{g}");
        }
        for g in ["e403", "logged-out", "maintenance", "redirect-login"] {
            assert!(step(&doc, g, "search", Some("keyword"))["items"].as_array().is_none_or(Vec::is_empty), "{g}");
        }
        let items = |g: &str, case: &str| step(&doc, g, "search", Some(case))["items"].as_array().map(Vec::len);
        assert_eq!(
            (
                items("no-header", "no-header"),
                items("thead", "thead"),
                items("cat-rooted", "cat-rooted"),
                items("redirect-none", "keyword")
            ),
            (Some(7), Some(7), Some(7), Some(3))
        );
        let first =
            |g: &str, field: &str| step(&doc, g, "search", Some(g))["items"][0][field].as_str().map(str::to_string);
        assert_eq!(
            (
                first("files-commas", "attr:files"),
                first("grabs-commas", "attr:grabs"),
                first("details-rooted", "guid").map(|g| g.contains("//details.php"))
            ),
            (Some("1".into()), Some("12".into()), Some(true))
        );
    }
}
