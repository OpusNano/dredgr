//! Speed.CD: the model of its pages and the case table. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/SpeedCD.cs` speaks it (read as data, custom-code rule): a
//! login in two steps, `POST <base>checkpoint/API` with `username` answering JSON whose escaped
//! HTML holds the form's token (`name=\"a\" value=\"<token>\"`), then `POST <base>checkpoint/`
//! with `pwd` and `a`; logged in when the answer holds `/browse.php`, otherwise the first `h5`
//! (or `Wrong Captcha!`) is the error. Every search is `GET <base>browse/<segments>`: the site's
//! category ids, `freeleech`, `norar`, `deep` (an IMDb id), `q/<term>`, `p/<page>`, answered
//! with an HTML page; a page without `/browse.php` means the session ended (log in, ask once
//! more). Rows: `div.boxContent > table > tbody > tr`, fields by `td:nth-child(n)`: the
//! category link's last path segment, the title link `/t/<id>` and the date's `title`
//! (`dddd, MMMM d, yyyy at h:mmtt`, UTC) in the second, the download link in the fourth, size,
//! snatches, seeders and leechers in the sixth to ninth; `[Freeleech]` in a span of the second.
//! No account and no public page here: the markup beyond what Prowlarr's parser reads is
//! assumed. The searches' paths vary, so the site answers them as its `fallback` (any path no
//! route has, the session needed).

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "speedcd",
    implementation: "SpeedCD",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

pub(super) const USER: &str = "dredgr-user";
/// Fake, like the token and cookies; their dashes keep them from looking like secrets to the
/// pre-push check.
pub(super) const PASS: &str = "dredgr-pass-fake-0000-0007";
const SESSION: &str = "PHPSESSID=dredgr-session-fake-0001";
const SESSION2: &str = "PHPSESSID=dredgr-session-fake-0002";
const TOKEN: &str = "dredgr-token-fake-0001";

pub(super) const LOGIN_API: &str = "checkpoint/API";
pub(super) const LOGIN: &str = "checkpoint/";

/// The text of every logged-in page (Prowlarr's sign of a session).
pub(super) const LOGGED_IN: &str = "/browse.php";

fn creds(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("username", json!(USER)), ("password", json!(PASS))];
    s.extend(extra.iter().cloned());
    s
}

/// A torrent row: its cells' contents as the site writes them.
#[derive(Clone)]
struct R {
    id: u32,
    /// The first cell's link (`None`: no link).
    cat: Option<&'static str>,
    title: &'static str,
    /// The title link's `href` (`None`: `/t/<id>`).
    link: Option<&'static str>,
    /// The title link inside a `div` (Prowlarr's selector), or straight in the cell.
    in_div: bool,
    /// The date span's `title` (`None`: no span).
    date: Option<&'static str>,
    /// The date span's class.
    date_class: &'static str,
    /// Spans after the date in the second cell (`[Freeleech]`).
    tags: Vec<&'static str>,
    /// The fourth cell (the download link).
    download: String,
    /// The path of the file's address (`download/<id>/<name>`).
    file: String,
    size: &'static str,
    grabs: &'static str,
    seeders: &'static str,
    leechers: &'static str,
}

fn r(id: u32, cat: &'static str, title: &'static str, date: &'static str) -> R {
    let file = format!("download/{id}/{}.torrent", title.replace(' ', "."));
    R {
        id,
        cat: Some(cat),
        title,
        link: None,
        in_div: true,
        date: Some(date),
        date_class: "elapsedDate",
        tags: vec![],
        download: format!("<a href=\"/{file}\" title=\"Download\"><i class=\"fa fa-download\"></i></a>"),
        file,
        size: "8.74 GB",
        grabs: "40",
        seeders: "12",
        leechers: "3",
    }
}

/// Rows of every kind: movies, TV, music, books, apps, the tags.
fn rows_full() -> Vec<R> {
    let mut v = vec![
        r(1001, "/browse/43", "Some Film 2020 1080p BluRay DTS x264-GRP", "Sunday, November 22, 2026 at 4:12PM"),
        r(1002, "/browse/28", "Some Film 2020 COMPLETE BLURAY-GRP", "Friday, November 20, 2026 at 12:05AM"),
        r(
            1003,
            "/browse/49",
            "Some Show S01E02 1080p WEB-DL DD5.1 H.264-GRP",
            "Thursday, November 19, 2026 at 12:30PM",
        ),
        r(1004, "/browse/2", "Some Show S01E03 HDTV x264-GRP", "Sunday, November 1, 2026 at 11:59PM"),
        r(1005, "/browse/3", "Some Artist - Some Album 2020 FLAC", "Thursday, January 1, 2026 at 9:00AM"),
        r(1006, "/browse/54", "Some Course 2025 Video Lessons", "Wednesday, December 31, 2025 at 10:10AM"),
        r(1007, "/browse/24", "Some App 1.2.3 x64", "Thursday, February 29, 2024 at 1:01PM"),
        r(1008, "/browse/30", "Some Anime S02E05 1080p WEB H264-GRP", "Saturday, October 31, 2026 at 7:07AM"),
    ];
    v[1].tags = vec!["[Freeleech]"];
    v[2].tags = vec!["[Internal]", "[Freeleech]"];
    v[3].size = "350.5 MB";
    v[4].tags = vec!["[Request]"];
    v[5].size = "1,234.56 MB";
    v[7].seeders = "0";
    v
}

fn few() -> Vec<R> {
    rows_full().into_iter().take(3).collect()
}

fn many(n: u32) -> Vec<R> {
    (0..n)
        .map(|i| {
            r(2000 + i, "/browse/43", "Many Film 2020 1080p BluRay x264-GRP", "Wednesday, November 18, 2026 at 12:00PM")
        })
        .collect()
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;")
}

fn row(r: &R) -> String {
    let cat = r.cat.map_or(String::new(), |c| {
        format!("<a href=\"{c}\"><div class=\"cI\"><img src=\"/images/cats/x.png\" alt=\"\"></div></a>")
    });
    let link = r.link.map_or_else(|| format!("/t/{}", r.id), str::to_string);
    let title = format!("<a href=\"{link}\" class=\"torrent\">{}</a>", r.title);
    let title = if r.in_div { format!("<div class=\"name\">{title}</div>") } else { title };
    let date = r
        .date
        .map_or(String::new(), |d| format!("<span class=\"{}\" title=\"{}\">3 days ago</span>", r.date_class, esc(d)));
    let tags: String = r.tags.iter().map(|t| format!(" <span class=\"tag\">{t}</span>")).collect();
    format!(
        "<tr><td class=\"cat\">{cat}</td><td class=\"lft\">{title}<div class=\"b\">{date}{tags}</div></td><td><a href=\"/t/{id}#bookmark\"><i class=\"fa fa-bookmark\"></i></a></td><td>{dl}</td><td><a href=\"/t/{id}#comments\">0</a></td><td>{size}</td><td>{grabs}</td><td>{seeders}</td><td>{leechers}</td></tr>",
        id = r.id,
        dl = r.download,
        size = r.size,
        grabs = r.grabs,
        seeders = r.seeders,
        leechers = r.leechers
    )
}

const HEAD: &str = "<thead><tr><th>Type</th><th>Name</th><th></th><th>DL</th><th>C</th><th>Size</th><th>Snatched</th><th>S</th><th>L</th></tr></thead>";

fn rows(rs: &[R]) -> String {
    rs.iter().map(row).collect()
}

/// A logged-in page: the menu (its link to `/browse.php`), `content` below it.
fn logged_in(content: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><title>Speed.cd :: Browse</title></head><body><div id=\"menu\"><a href=\"/index.php\">Home</a> <a href=\"{LOGGED_IN}\">Browse</a> <a href=\"/logout.php\">Logout</a></div>{content}</body></html>"
    )
}

fn table(body: &str) -> String {
    format!("<div class=\"boxContent\"><table class=\"torrents\">{HEAD}<tbody>{body}</tbody></table></div>")
}

fn page(rs: &[R]) -> String {
    logged_in(&table(&rows(rs)))
}

const HTML: &str = "text/html; charset=utf-8";

/// The login page (no `/browse.php`), `error` in its `h5` when set.
fn login_page(error: Option<&str>) -> String {
    let e = error.map_or(String::new(), |e| format!("<h5 class=\"error\">{e}</h5>"));
    format!(
        "<!DOCTYPE html><html><head><title>Speed.cd :: Login</title></head><body><div class=\"login\">{e}<form method=\"post\" action=\"/checkpoint/API\"><input type=\"text\" name=\"username\"><input type=\"submit\" value=\"Next\"></form></div></body></html>"
    )
}

/// The password form the first step answers, as JSON (its HTML escaped, `\"` for `"`).
fn token_json(token: &str) -> String {
    json!({"status": "ok", "html": format!("<form method=\"post\" action=\"/checkpoint/\"><input type=\"hidden\" name=\"a\" value=\"{token}\"><input type=\"password\" name=\"pwd\"><input type=\"submit\" value=\"Login\"></form>")}).to_string()
}

fn api_ok() -> Value {
    json!({"method": "POST", "path": LOGIN_API, "status": 200, "content_type": "application/json", "body": token_json(TOKEN)})
}

/// The second step: `200` with a logged-in page and the session cookie, for the token.
fn login_ok() -> Value {
    json!({"method": "POST", "path": LOGIN, "body_has": format!("a={TOKEN}"), "status": 200, "content_type": HTML, "body": logged_in("<p>Welcome back!</p>"), "login": true})
}

/// The login page again with the error: the answer to a wrong password (no cookie).
fn login_wrong() -> Value {
    json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": login_page(Some("Incorrect password"))})
}

/// A search's answer (the site's `fallback`: any path).
fn answer(status: u16, content_type: &str, body: &str) -> Value {
    json!({"status": status, "content_type": content_type, "body": body})
}

/// The site: `api` and `login` its login's steps, `cookie` its session, `search` the answer to
/// every search, a file at `download/<id>/..` for every row of `rs` (`file`: those routes'
/// answer, the session needed), pages without the session the login page.
fn site_full(api: Value, login: Value, cookie: &str, search: Value, rs: &[R], file: Option<Value>) -> Value {
    let mut routes = vec![api, login];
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
        json!({"method": "GET", "path": "login.php", "status": 200, "content_type": HTML, "body": login_page(None)}),
    );
    json!({"kind": "json", "total": 0, "routes": routes, "fallback": search,
        "session": {"cookie": cookie, "logged_out": {"status": 200, "content_type": HTML, "body": login_page(None)}}})
}

fn site_with(search: Value) -> Value {
    site_full(api_ok(), login_ok(), SESSION, search, &[], None)
}

fn site(rs: &[R]) -> Value {
    site_full(api_ok(), login_ok(), SESSION, answer(200, HTML, &page(rs)), rs, None)
}

fn site_login(login: Value) -> Value {
    site_full(api_ok(), login, SESSION, answer(200, HTML, &page(&few())), &[], None)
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
                q("q-parens", "Some Film (2020) [x] a/b @c +d 50%"),
                q("q-special", "Café & co +1 \"quoted\" a’b–c 100% 日本 x*y!"),
                q("spaces", "  lead  and   trail  "),
                q("short", "a"),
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
            ],
        },
        Group {
            name: "modes-c",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("tv-imdb-q", &[("t", "tvsearch"), ("imdbid", "tt0111161"), ("q", "Some Show"), ("season", "1")]),
                search("tv-imdb-ep", &[("t", "tvsearch"), ("imdbid", "tt0111161"), ("season", "2"), ("ep", "3")]),
                search("tv-imdb-ep-only", &[("t", "tvsearch"), ("imdbid", "tt0111161"), ("ep", "3")]),
                search("tv-imdb-season0", &[("t", "tvsearch"), ("imdbid", "tt0111161"), ("season", "0")]),
                search(
                    "tv-imdb-date",
                    &[("t", "tvsearch"), ("imdbid", "tt0111161"), ("season", "2026"), ("ep", "11/28")],
                ),
                search("tv-season0", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "0")]),
                search("tv-ep-text", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2a")]),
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
                search("movie-imdb-bare", &[("t", "movie"), ("imdbid", "111161")]),
                search("movie-imdb-q", &[("t", "movie"), ("imdbid", "tt0111161"), ("q", "Some Film")]),
                search("movie-q-dots", &[("t", "movie"), ("q", "  Some.Film (2020)  ")]),
                search("movie-year", &[("t", "movie"), ("q", "Some Film"), ("year", "2020")]),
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
                search("book-spaces", &[("t", "book"), ("q", " Some Book ")]),
                search("search-imdb", &[("t", "search"), ("imdbid", "tt0111161")]),
                search("movie-imdb-zero", &[("t", "movie"), ("imdbid", "tt0000000")]),
            ],
        },
        Group {
            name: "cats-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows_full()) },
                Step::Add { force: false },
                search("movies", &[("t", "search"), ("cat", "2000")]),
                search("movies-hd", &[("t", "search"), ("cat", "2040")]),
                search("movies-other", &[("t", "search"), ("cat", "2020")]),
                search("tv", &[("t", "search"), ("cat", "5000")]),
                search("tv-hd", &[("t", "tvsearch"), ("q", "Some Show"), ("cat", "5040")]),
                search("tv-sd-hd", &[("t", "search"), ("cat", "5040,5030")]),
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
                search("custom", &[("t", "search"), ("cat", "100043")]),
                search("custom-mix", &[("t", "search"), ("cat", "100003,2040")]),
                search("custom-unknown", &[("t", "search"), ("cat", "100099")]),
            ],
        },
        Group {
            name: "cats-c",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows_full()) },
                Step::Add { force: false },
                search("unmapped", &[("t", "search"), ("cat", "6000")]),
                search("part-mapped", &[("t", "search"), ("cat", "5040,6000")]),
                search("parent-child", &[("t", "search"), ("cat", "2000,2040")]),
                search("order", &[("t", "search"), ("cat", "3000,2040")]),
                search("audio-q", &[("t", "music"), ("q", "Some Album"), ("cat", "3000")]),
                search("movie-cat", &[("t", "movie"), ("imdbid", "tt0111161"), ("cat", "2040")]),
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
                search("page-odd", &[("t", "search"), ("q", "Many Film"), ("offset", "75"), ("limit", "50")]),
                search("offset-only", &[("t", "search"), ("offset", "50")]),
                search("limit-10", &[("t", "search"), ("limit", "10")]),
            ],
        },
        Group {
            name: "settings-free",
            settings: creds(&[("freeleechOnly", json!(true))]),
            steps: vec![
                Step::Site { site: site(&rows_full()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                q("keyword", "Some Film"),
            ],
        },
        Group {
            name: "settings-norar",
            settings: creds(&[("excludeArchives", json!(true))]),
            steps: vec![
                Step::Site { site: site(&rows_full()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "settings-all",
            settings: creds(&[("freeleechOnly", json!(true)), ("excludeArchives", json!(true))]),
            steps: vec![
                Step::Site { site: site(&rows_full()) },
                Step::Add { force: false },
                search(
                    "everything",
                    &[
                        ("t", "movie"),
                        ("imdbid", "tt0111161"),
                        ("cat", "2040,2000"),
                        ("offset", "100"),
                        ("limit", "50"),
                    ],
                ),
                search(
                    "tv-everything",
                    &[
                        ("t", "tvsearch"),
                        ("q", "Some Show"),
                        ("season", "1"),
                        ("cat", "5040"),
                        ("offset", "20"),
                        ("limit", "10"),
                    ],
                ),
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
                Step::Site {
                    site: site_full(api_ok(), login_ok(), SESSION2, answer(200, HTML, &page(&few())), &[], None),
                },
                search("renewed", &[("t", "search"), ("q", "Some Film")]),
                Step::Stored,
                Step::Grab { item: 0 },
                Step::Test,
            ],
        },
        Group {
            name: "login-302",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_login(
                        json!({"method": "POST", "path": LOGIN, "body_has": format!("a={TOKEN}"), "status": 302, "content_type": HTML, "headers": [["Location", "/index.php"]], "body": "", "login": true}),
                    ),
                },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "login-302-out",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_login(
                        json!({"method": "POST", "path": LOGIN, "status": 302, "content_type": HTML, "headers": [["Location", "/login.php"]], "body": ""}),
                    ),
                },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "login-api-cookie",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_full(
                        json!({"method": "POST", "path": LOGIN_API, "status": 200, "content_type": "application/json", "headers": [["Set-Cookie", "pre=dredgr-pre-fake-0001; path=/"]], "body": token_json(TOKEN)}),
                        login_ok(),
                        SESSION,
                        answer(200, HTML, &page(&few())),
                        &few(),
                        None,
                    ),
                },
                Step::Add { force: false },
                Step::Stored,
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
            ],
        },
        Group {
            name: "login-session-at-api",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_full(
                        json!({"method": "POST", "path": LOGIN_API, "status": 200, "content_type": "application/json", "body": token_json(TOKEN), "login": true}),
                        json!({"method": "POST", "path": LOGIN, "body_has": format!("a={TOKEN}"), "status": 200, "content_type": HTML, "body": logged_in("<p>Welcome back!</p>")}),
                        SESSION,
                        answer(200, HTML, &page(&few())),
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
            name: "login-no-cookie",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_login(
                        json!({"method": "POST", "path": LOGIN, "body_has": format!("a={TOKEN}"), "status": 200, "content_type": HTML, "body": logged_in("<p>Welcome back!</p>")}),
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
                Step::Site { site: site_login(login_wrong()) },
                Step::Add { force: false },
                Step::Site { site: site(&few()) },
                Step::Retry,
                Step::Site {
                    site: site_full(api_ok(), login_wrong(), SESSION2, answer(200, HTML, &page(&few())), &[], None),
                },
                search("after", &[("t", "search"), ("q", "Some Film")]),
                Step::Test,
            ],
        },
        Group {
            name: "login-wrong-force",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site_login(login_wrong()) },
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
    let api = |status: u16, content_type: &str, body: String| json!({"method": "POST", "path": LOGIN_API, "status": status, "content_type": content_type, "body": body});
    let apis: [(&'static str, Value); 8] = [
        ("api-500", api(500, HTML, "<html>Error</html>".into())),
        ("api-403", api(403, HTML, "<html>Forbidden</html>".into())),
        ("api-429", api(429, HTML, "<html>Slow down</html>".into())),
        (
            "api-plain-html",
            api(200, HTML, "<form><input type=\"hidden\" name=\"a\" value=\"dredgr-token-fake-0001\"></form>".into()),
        ),
        ("api-token-empty", api(200, "application/json", token_json(""))),
        ("api-error", api(200, "application/json", json!({"status": "error", "msg": "Unknown user"}).to_string())),
        ("api-empty", api(200, "application/json", String::new())),
        ("api-token-slash", api(200, "application/json", token_json("dredgr/token+fake=0001"))),
    ];
    for (name, api) in apis {
        let login = if name == "api-token-slash" {
            json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": logged_in("<p>Welcome back!</p>"), "login": true})
        } else {
            login_ok()
        };
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site_full(api, login, SESSION, answer(200, HTML, &page(&few())), &[], None) },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("rss", &[("t", "search")]),
            ],
        });
    }
    let post = |status: u16, body: String| json!({"method": "POST", "path": LOGIN, "status": status, "content_type": HTML, "body": body});
    let logins: [(&'static str, Value); 9] = [
        ("login-500", post(500, "<html>Error</html>".into())),
        ("login-500-browse", post(500, logged_in("<p>Error</p>"))),
        ("login-403", post(403, "<html>Forbidden</html>".into())),
        ("login-429", post(429, "<html>Slow down</html>".into())),
        ("login-no-error", post(200, login_page(None))),
        ("login-captcha", post(200, login_page(Some("Wrong Captcha!")))),
        (
            "login-h5-deep",
            post(
                200,
                "<html><body><div><p><h5> Too many login attempts </h5></p></div><h5>Second</h5></body></html>".into(),
            ),
        ),
        ("login-h5-blank", post(200, "<html><body><h5>  </h5></body></html>".into())),
        ("login-empty", post(200, String::new())),
    ];
    for (name, login) in logins {
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site_login(login) },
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
            json!({"status": 302, "content_type": HTML, "headers": [["Location", "/login.php"]], "body": ""}),
        ),
    ];
    for (name, route) in files {
        let mut s = site_full(api_ok(), login_ok(), SESSION, answer(200, HTML, &page(&few())), &few(), Some(route));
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
    let redirect = |to: &str| json!({"status": 302, "content_type": HTML, "headers": [["Location", to]], "body": ""});
    let failing: [(&'static str, Value); 19] = [
        ("e400", answer(400, HTML, &page(&few()))),
        ("e403", answer(403, HTML, "<html>Forbidden</html>")),
        ("e404", answer(404, HTML, &page(&few()))),
        ("e429", answer(429, HTML, "<html>Slow down</html>")),
        ("e500", answer(500, HTML, "<html>Server Error</html>")),
        ("e503", answer(503, HTML, "<html>Down</html>")),
        ("redirect-login", redirect("/login.php")),
        ("redirect-other", redirect("/index.php")),
        ("redirect-abs", redirect("{BASE}index.php")),
        ("logged-out", answer(200, HTML, &login_page(None))),
        ("maintenance", answer(200, HTML, "<html>Site maintenance</html>")),
        ("no-box", answer(200, HTML, &logged_in("<p>Nothing found!</p>"))),
        ("header-only", answer(200, HTML, &logged_in(&table("")))),
        ("rows-no-menu", answer(200, HTML, &format!("<html><body>{}</body></html>", table(&rows(&few()))))),
        (
            "browse-in-comment",
            answer(200, HTML, &format!("<html><body><!-- {LOGGED_IN} -->{}</body></html>", table(&rows(&few())))),
        ),
        ("empty-body", answer(200, HTML, "")),
        ("json", answer(200, "application/json", r#"{"status":"failure","error":"bad credentials"}"#)),
        ("no-type", answer(200, "", &page(&few()))),
        ("latin1-type", answer(200, "text/html; charset=iso-8859-1", &page(&rows_full()))),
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
        ("cat-none", |r| r.cat = None),
        ("cat-unknown", |r| r.cat = Some("/browse/99")),
        ("cat-slash", |r| r.cat = Some("/browse/43/")),
        ("cat-query", |r| r.cat = Some("/browse.php?c43=1")),
        ("cat-absolute", |r| r.cat = Some("https://speed.cd/browse/49")),
        ("cat-text", |r| r.cat = Some("/browse/abc")),
        ("title-req", |r| r.title = "[REQ] Some Film 2020 1080p"),
        ("title-request", |r| r.title = "Some Film [request] 2020 [REQUEST]1080p"),
        ("title-req-other", |r| r.title = "Some Film [REQS] [RE Q] 2020"),
        ("title-dots", |r| r.title = " ..Some.Film.2020.1080p.. "),
        ("title-spaces", |r| r.title = "  Some  Film   2020 1080p\t"),
        ("title-entities", |r| r.title = "Rock &amp; Roll <b>Live</b> “Quotes” ’n 2020 1080p"),
        ("title-blank", |r| r.title = "   "),
        ("title-dots-only", |r| r.title = " . . "),
        ("title-other-link", |r| r.link = Some("/details/1001")),
        ("title-absolute-link", |r| r.link = Some("https://speed.cd/t/1001")),
        ("title-double-slash", |r| r.link = Some("/t//1001")),
        ("title-no-div", |r| r.in_div = false),
        ("date-none", |r| r.date = None),
        ("date-no-at", |r| r.date = Some("Sunday, November 22, 2026 4:12PM")),
        ("date-weekday", |r| r.date = Some("Monday, November 22, 2026 at 4:12PM")),
        ("date-lower", |r| r.date = Some("Sunday, November 22, 2026 at 4:12pm")),
        ("date-space-pm", |r| r.date = Some("Sunday, November 22, 2026 at 4:12 PM")),
        ("date-24h", |r| r.date = Some("Sunday, November 22, 2026 at 16:12")),
        ("date-two-digit", |r| r.date = Some("Monday, November 02, 2026 at 04:02AM")),
        ("date-short-month", |r| r.date = Some("Sunday, Nov 22, 2026 at 4:12PM")),
        ("date-text", |r| r.date = Some("3 days ago")),
        ("date-class-suffix", |r| r.date_class = "elapsedDate-short"),
        ("date-class-second", |r| r.date_class = "x elapsedDate"),
        ("date-at-inside", |r| r.date = Some("Saturday, November 21, 2026 at at 4:12PM")),
        ("size-kib", |r| r.size = "512 KiB"),
        ("size-tb", |r| r.size = "1.5 TB"),
        ("size-bytes", |r| r.size = "123456"),
        ("size-blank", |r| r.size = ""),
        ("size-dots", |r| r.size = "1.234.5 MB"),
        ("counts-commas", |r| {
            r.seeders = "1,234";
            r.leechers = " 5 ";
            r.grabs = "12,345";
        }),
        ("counts-blank", |r| {
            r.seeders = "";
            r.leechers = "";
            r.grabs = "";
        }),
        ("counts-linked", |r| {
            r.seeders = "<a href=\"/t/1001#peers\"><b>7</b></a>";
            r.leechers = "<a href=\"/t/1001#peers\">2</a>";
        }),
        ("counts-text", |r| r.grabs = "n/a"),
        ("seeders-big", |r| r.seeders = "3000000000"),
        ("seeders-neg", |r| r.seeders = "-3"),
        ("leechers-dot", |r| r.leechers = "1.5"),
        ("free-lower", |r| r.tags = vec!["[freeleech]"]),
        ("free-inside", |r| r.tags = vec!["100% [Freeleech] today"]),
        ("free-bare", |r| r.tags = vec!["Freeleech"]),
        ("download-none", |r| r.download = String::new()),
        ("download-other", |r| r.download = format!("<a href=\"/dl/{}\">DL</a>", r.id)),
        ("download-absolute", |r| {
            r.download = format!("<a href=\"https://speed.cd/download/{}/x.torrent\">DL</a>", r.id)
        }),
        ("download-second", |r| {
            r.download = format!("<a href=\"/t/{}\">info</a> <a href=\"/{}\">DL</a>", r.id, r.file)
        }),
    ];
    for (name, change) in variants {
        let mut rs = rows_full();
        change(&mut rs[0]);
        g.push(variant_group(name, site(&rs)));
    }
    let full = rows_full();
    let td9 = "<td></td>".repeat(9);
    let shapes: [(&'static str, String); 11] = [
        (
            "header-in-body",
            logged_in(&format!(
                "<div class=\"boxContent\"><table><tbody><tr><td>Type</td><td>Name</td><td></td><td>DL</td><td>C</td><td>Size</td><td>Snatched</td><td>S</td><td>L</td></tr>{}</tbody></table></div>",
                rows(&full)
            )),
        ),
        ("no-tbody", logged_in(&format!("<div class=\"boxContent\"><table>{}</table></div>", rows(&full)))),
        ("row-twice", logged_in(&table(&format!("{}{}", rows(&full), row(&full[0]))))),
        (
            "row-short",
            logged_in(&table(&format!(
                "<tr><td><a href=\"/browse/43\">x</a></td><td><div><a href=\"/t/9\">Short</a></div><span class=\"elapsedDate\" title=\"Sunday, November 22, 2026 at 4:12PM\">x</span></td></tr>{}",
                rows(&full)
            ))),
        ),
        ("row-empty", logged_in(&table(&format!("{}<tr>{td9}</tr>", rows(&full))))),
        ("row-note", logged_in(&table(&format!("{}<tr><td colspan=\"9\">Page 1 of 1</td></tr>", rows(&full))))),
        ("two-boxes", logged_in(&format!("{}{}", table(&rows(&full[..2])), table(&rows(&full[2..]))))),
        (
            "nested-box",
            logged_in(&format!(
                "<div class=\"boxContent\"><div class=\"boxContent\"><table><tbody>{}</tbody></table></div></div>",
                rows(&full)
            )),
        ),
        (
            "table-in-div",
            logged_in(&format!(
                "<div class=\"boxContent\"><div><table><tbody>{}</tbody></table></div></div>{}",
                rows(&full[..1]),
                table(&rows(&full[1..]))
            )),
        ),
        (
            "nested-table",
            logged_in(&table(&format!(
                "<tr><td><table><tr><td>a</td><td>b</td></tr></table></td><td>x</td></tr>{}",
                rows(&full)
            ))),
        ),
        (
            "other-box",
            logged_in(&format!(
                "<div class=\"box\"><table><tbody>{}</tbody></table></div>{}",
                rows(&full[..1]),
                table(&rows(&full[1..]))
            )),
        ),
    ];
    for (name, body) in shapes {
        g.push(variant_group(name, site_full(api_ok(), login_ok(), SESSION, answer(200, HTML, &body), &full, None)));
    }
    g
}

/// A case's name and its change to the first row.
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
        let mut r = answer(status, HTML, body);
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
        group(
            "c-login-wrong",
            site_full(api_ok(), login_wrong(), SESSION2, answer(200, HTML, &page(&few())), &[], None),
        ),
        group("c-logged-out", failing(200, &login_page(None), None)),
    ]
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::{Phase, digest};
    use super::{PASS, TOKEN, USER};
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
            "the model changed: `cargo xt compare native speedcd`"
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

    /// Prowlarr's session (what dredgr's Speed.CD is built on): a search answered without
    /// `/browse.php` logs in in two steps and asks once more.
    #[test]
    fn speedcd_logs_in_as_observed() {
        let doc = golden(Phase::Cases);
        let second = step(&doc, "login", "search", Some("second"));
        assert_eq!(asked(second), ["GET /browse/q/Some+Film 200"]);
        let renewed = asked(step(&doc, "login", "search", Some("renewed")));
        assert_eq!(
            renewed,
            [
                "GET /browse/q/Some+Film 200",
                "POST /checkpoint/API 200",
                "POST /checkpoint/ 200",
                "GET /browse/q/Some+Film 200"
            ]
        );
        let ups = step(&doc, "login", "search", Some("renewed"))["upstream"].as_array().expect("upstream").clone();
        assert_eq!(ups[1]["body"].as_str(), Some(format!("username={USER}").as_str()));
        assert_eq!(ups[2]["body"].as_str(), Some(format!("pwd={PASS}&a={TOKEN}").as_str()));
        assert_eq!(asked(step(&doc, "paging", "search", Some("page-2"))), ["GET /browse/p/2 200"]);
    }

    /// What Prowlarr fails and what it answers empty (the declared differences' evidence).
    #[test]
    fn speedcd_failures_as_observed() {
        let doc = golden(Phase::Cases);
        let status = |g: &str, case: &str| step(&doc, g, "search", Some(case))["status"].as_u64();
        for (g, case, want) in [
            ("title-other-link", "title-other-link", 429),
            ("date-none", "date-none", 429),
            ("header-in-body", "header-in-body", 429),
            ("download-none", "download-none", 200),
            ("logged-out", "keyword", 200),
            ("e403", "keyword", 200),
        ] {
            assert_eq!(status(g, case), Some(want), "{g}");
        }
        for (g, case) in [("logged-out", "keyword"), ("maintenance", "keyword"), ("e403", "keyword")] {
            assert!(step(&doc, g, "search", Some(case))["items"].as_array().is_none_or(Vec::is_empty), "{g}");
        }
    }
}
