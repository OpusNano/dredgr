//! PreToMe: the model of its pages and the case table. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/PreToMe.cs` speaks it (read as data, custom-code rule): a
//! login by form, `GET <base>login.php` for its cookies, then `POST <base>takelogin.php` with
//! `username`, `password`, `login_pin`, `returnto` and `login`, redirects followed; logged in when
//! the page holds `logout.php`, otherwise the red text of `table.body_table` is the error. Every
//! search is `GET <base>browse.php?st=1&search=<term>` (an IMDb id: `search=<tt..>&sd=1`), then
//! `cat[]=<n>` per site category asked and, when fewer than 7 tags, `tags=<a,b>&tf=any|all`; a
//! redirect or a page without `logout.php` means the session ended (log in, ask once more).
//! Rows: `table > tbody > tr.browse`, cells by position: the category link
//! (`browse.php?cat[]=<n>&tags=<tag>`), the details link (`details.php?id=<n>`, the whole name
//! its `title`), the download link, files, comments, the age (`3 hours<br>ago`), time to live,
//! size, snatches, seeders, leechers. No account and no public page here: the markup beyond
//! what Prowlarr's parser reads is assumed.
//!
//! The credentials and cookies are fake; their dashes keep them from looking like secrets to the
//! pre-push check.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "pretome",
    implementation: "PreToMe",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

pub(super) const USER: &str = "dredgr-user";
pub(super) const PASS: &str = "dredgr-pass-fake-0000-0014";
pub(super) const PIN: &str = "dredgr-pin-fake-0014";
const SESSION: &str = "uid=dredgr-session-fake-0001";
const SESSION2: &str = "uid=dredgr-session-fake-0002";

pub(super) const LOGIN: &str = "takelogin.php";
pub(super) const SEARCH: &str = "browse.php";

fn creds(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("username", json!(USER)), ("password", json!(PASS)), ("pin", json!(PIN))];
    s.extend(extra.iter().cloned());
    s
}

fn custom(tracker: &str) -> &'static str {
    Box::leak(dredgr_engine::categories::custom_id(tracker).to_string().into_boxed_str())
}

#[derive(Clone)]
struct R {
    id: u32,
    /// The first cell's inside (the category link).
    cat: String,
    /// The second cell's inside (the details link).
    name: String,
    /// The third cell's inside (the download link).
    download: String,
    files: &'static str,
    /// The sixth cell's inside (the age).
    date: String,
    size: &'static str,
    grabs: &'static str,
    seeders: &'static str,
    leechers: &'static str,
}

/// The category link of the site's `cat[]=<n>&tags=<tag>` (`&` written `&amp;`).
fn cat_link(tracker: &str) -> String {
    format!(
        "<a href=\"browse.php?{}\"><img src=\"pic/cats/c.png\" alt=\"cat\" border=\"0\"></a>",
        tracker.replace('&', "&amp;")
    )
}

fn download_link(id: u32) -> String {
    format!("<a href=\"download.php?id={id}\"><img src=\"pic/download.gif\" alt=\"DL\"></a>")
}

/// The details link: the whole name its `title`, shortened as the site shows it.
fn details(id: u32, title: &str) -> String {
    let shown: String = title.chars().take(30).collect();
    format!("<a href=\"details.php?id={id}\" title=\"{title}\"><b>{shown}</b></a>")
}

const AGE: &str = "3 hours<br>ago";

fn r(id: u32, cat: &str, title: &str, date: &str) -> R {
    R {
        id,
        cat: cat_link(cat),
        name: details(id, title),
        download: download_link(id),
        files: "3",
        date: date.into(),
        size: "8.74 GB",
        grabs: "40",
        seeders: "12",
        leechers: "3",
    }
}

/// Rows of every kind: films, TV, music, games, books, sport.
fn rows_full() -> Vec<R> {
    let mut v = vec![
        r(1001, "cat[]=19&tags=2160p", "Some Film 2020 2160p UHD BluRay HEVC DTS-HD MA 7.1-GRP", "5 mins<br>ago"),
        r(1002, "cat[]=19&tags=1080p", "Some Film 2020 1080p BluRay DTS x264-GRP", "3 hours<br>ago"),
        r(1003, "cat[]=7&tags=x264", "Some Show S01E02 1080p WEB-DL DD5.1 H.264-GRP", "1 day<br>ago"),
        r(1004, "cat[]=7&tags=1080p", "Some Show S01 1080p WEB-DL DDP5.1 H.264-GRP", "2 weeks<br>ago"),
        r(1005, "cat[]=6&tags=FLAC", "Some Artist - Some Album 2020 FLAC", "3 months<br>ago"),
        r(1006, "cat[]=4&tags=PC", "Some Game v1.0-GRP", "1 year<br>ago"),
        r(1007, "cat[]=27", "Some Author - Some Book 2023 EPUB", "2 years<br>ago"),
        r(1008, "cat[]=52&tags=1080p", "Some League 2026 11 21 Team A vs Team B 1080p WEB h264-GRP", "10 hours<br>ago"),
    ];
    v[3].grabs = "0";
    v[3].files = "10";
    v[5].size = "512.5 MB";
    v
}

fn few() -> Vec<R> {
    rows_full().into_iter().take(3).collect()
}

fn many(n: u32) -> Vec<R> {
    (0..n)
        .map(|i| r(2000 + i, "cat[]=19&tags=1080p", "Many Film 2020 1080p BluRay x264-GRP", "4 hours<br>ago"))
        .collect()
}

fn row(r: &R) -> String {
    let mut s = String::from("<tr class=\"browse\">");
    s += &format!("<td align=\"center\" style=\"padding: 0px\">{}</td>", r.cat);
    s += &format!("<td align=\"left\">{}</td>", r.name);
    s += &format!("<td align=\"center\">{}</td>", r.download);
    s += &format!("<td align=\"right\"><a href=\"filelist.php?id={}\">{}</a></td>", r.id, r.files);
    s += "<td align=\"right\">0</td>";
    s += &format!("<td align=\"center\">{}</td>", r.date);
    s += "<td align=\"center\">27<br>days</td>";
    s += &format!("<td align=\"center\">{}</td>", r.size);
    s += &format!("<td align=\"center\">{}</td>", r.grabs);
    s += &format!("<td align=\"right\">{}</td>", r.seeders);
    s += &format!("<td align=\"right\">{}</td>", r.leechers);
    s += "<td align=\"center\"><i>Anonymous</i></td>";
    s + "</tr>"
}

/// The header row (not `tr.browse`: passed over).
const HEADER: &str = "<tr><td class=\"colhead\">Type</td><td class=\"colhead\">Name</td><td class=\"colhead\">DL</td><td class=\"colhead\">Files</td><td class=\"colhead\">C</td><td class=\"colhead\">Added</td><td class=\"colhead\">TTL</td><td class=\"colhead\">Size</td><td class=\"colhead\">Snatched</td><td class=\"colhead\">S</td><td class=\"colhead\">L</td><td class=\"colhead\">Uploader</td></tr>";

fn rows(rs: &[R]) -> String {
    rs.iter().map(row).collect()
}

/// A logged-in page (the menu's `logout.php`), `content` below it.
fn logged_in(content: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><title>PreToMe :: Browse</title></head><body><div id=\"menu\"><a href=\"index.php\">Home</a> <a href=\"browse.php\">Browse</a> <a href=\"my.php\">Profile</a> <a href=\"logout.php\">Logout</a></div>{content}</body></html>"
    )
}

fn table(body: &str) -> String {
    format!(
        "<table class=\"browse_table\" border=\"1\" cellspacing=\"0\" cellpadding=\"5\" width=\"100%\"><tbody>{HEADER}{body}</tbody></table>"
    )
}

fn page(rs: &[R]) -> String {
    logged_in(&table(&rows(rs)))
}

const HTML: &str = "text/html; charset=iso-8859-1";

fn login_page(error: Option<&str>) -> String {
    let e = error.map_or(String::new(), |e| format!("<table class=\"body_table\" width=\"100%\"><tr><td><font color=\"red\" size=\"2\"> {e} </font></td></tr></table>"));
    format!(
        "<!DOCTYPE html><html><head><title>PreToMe :: Login</title></head><body>{e}<form method=\"post\" action=\"takelogin.php\"><input type=\"text\" name=\"username\"><input type=\"password\" name=\"password\"><input type=\"text\" name=\"login_pin\"><input type=\"hidden\" name=\"returnto\" value=\"/\"><input type=\"submit\" name=\"login\" value=\"Login\"></form></body></html>"
    )
}

fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": SEARCH, "status": status, "content_type": content_type, "body": body, "needs_session": true})
}

fn login_ok() -> Value {
    json!({"method": "POST", "path": LOGIN, "status": 302, "content_type": HTML, "headers": [["Location", "index.php"]], "body": "", "login": true})
}

/// The login page again with the error: the answer to wrong credentials (no cookie).
fn login_wrong(error: Option<&str>) -> Value {
    json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": login_page(error)})
}

const WRONG: &str = "Username or password incorrect";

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
    routes.push(json!({"method": "GET", "path": "login.php", "status": 200, "content_type": HTML, "headers": [["Set-Cookie", "PHPSESSID=dredgr-pre-fake-0001; path=/"]], "body": login_page(None)}));
    routes.push(json!({"method": "GET", "path": "", "status": 200, "content_type": HTML, "body": logged_in("<p>News</p>"), "needs_session": true}));
    routes.push(json!({"method": "GET", "path": "index.php", "status": 200, "content_type": HTML, "body": logged_in("<p>News</p>"), "needs_session": true}));
    routes.push(search);
    json!({"kind": "json", "total": 0, "routes": routes,
        "session": {"cookie": cookie, "logged_out": {"status": 302, "content_type": HTML, "headers": [["Location", "login.php"]], "body": ""}}})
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

fn plain(name: &'static str, rs: &[R], searches: Vec<Step>) -> Group {
    let mut steps = vec![Step::Site { site: site(rs) }, Step::Add { force: false }];
    steps.extend(searches);
    Group { name, settings: creds(&[]), steps }
}

fn groups() -> Vec<Group> {
    let q = |case: &'static str, text: &'static str| search(case, &[("t", "search"), ("q", text)]);
    let c = |case: &'static str, cat: &'static str| search(case, &[("t", "search"), ("cat", cat)]);
    let mut g = vec![
        // Split so they run at once: Prowlarr waits 2 s between an indexer's requests.
        plain(
            "modes-a",
            &few(),
            vec![
                Step::Caps,
                search("rss", &[("t", "search")]),
                q("keyword", "Some Film"),
                q("q-dots", "Some.Film.2020"),
                q("q-punct", "Some Film (2020) [x] a_b c-d e,f g!h #1 $2 'q' \"r\" *s+ t/u ~v :w"),
            ],
        ),
        plain(
            "modes-a2",
            &few(),
            vec![
                q("q-special", "Café & co +1 a’b–c 100% 日本"),
                q("spaces", "  lead  and   trail  "),
                q("short", "a"),
                q("only-punct", " -._ "),
                search("search-imdb", &[("t", "search"), ("imdbid", "tt0111161")]),
            ],
        ),
        plain(
            "modes-b",
            &few(),
            vec![
                search("tv-rss", &[("t", "tvsearch")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "Some Show")]),
                search("tv-season", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1")]),
                search("tv-ep", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
                search("tv-ep-only", &[("t", "tvsearch"), ("q", "Some Show"), ("ep", "2")]),
            ],
        ),
        plain(
            "modes-b2",
            &few(),
            vec![
                search("tv-date", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "2026"), ("ep", "11/28")]),
                search("tv-dots", &[("t", "tvsearch"), ("q", "Some.Show.US"), ("season", "1")]),
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt0111161")]),
                search("tv-tvdb", &[("t", "tvsearch"), ("tvdbid", "81189"), ("season", "1")]),
                search(
                    "tv-imdb-q-ep",
                    &[("t", "tvsearch"), ("imdbid", "tt0111161"), ("q", "Some Show"), ("season", "1"), ("ep", "2")],
                ),
            ],
        ),
        plain(
            "modes-c",
            &few(),
            vec![
                search("movie-rss", &[("t", "movie")]),
                search("movie-q", &[("t", "movie"), ("q", "Some Film")]),
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt0111161")]),
                search("movie-imdb-q", &[("t", "movie"), ("imdbid", "tt0111161"), ("q", "Some Film")]),
                search("movie-imdb-short", &[("t", "movie"), ("imdbid", "111161")]),
                search("movie-year", &[("t", "movie"), ("q", "Some Film"), ("year", "2020")]),
            ],
        ),
        plain(
            "modes-d",
            &few(),
            vec![
                search("music-rss", &[("t", "music")]),
                search("music-q", &[("t", "music"), ("q", "Some Album")]),
                search("music-artist", &[("t", "music"), ("artist", "Some Artist")]),
                search("book-rss", &[("t", "book")]),
                search("book-q", &[("t", "book"), ("q", "Some Book")]),
                search("book-author", &[("t", "book"), ("author", "Some Author")]),
            ],
        ),
        plain(
            "cats-a",
            &rows_full(),
            vec![
                c("movies", "2000"),
                c("movies-hd", "2040"),
                c("movies-uhd", "2045"),
                c("movies-sd", "2030"),
                c("movies-hd-sd", "2040,2030"),
                c("tv", "5000"),
            ],
        ),
        plain(
            "cats-b",
            &rows_full(),
            vec![
                c("tv-hd", "5040"),
                c("tv-uhd", "5045"),
                c("uhd-both", "2045,5045"),
                c("sport", "5060"),
                c("audio", "3000"),
                c("lossless", "3040"),
            ],
        ),
        plain(
            "cats-c",
            &rows_full(),
            vec![
                c("pc", "4000"),
                c("pc-games", "4050"),
                c("console", "1000"),
                c("console-other", "1090"),
                c("books", "7000"),
                c("ebooks", "7020"),
            ],
        ),
        plain(
            "cats-d",
            &rows_full(),
            vec![
                c("other", "8000"),
                c("xxx", "6000"),
                c("xxx-x264", "6040"),
                c("custom-base", custom("cat[]=7")),
                c("custom-tag", custom("cat[]=7&tags=x264")),
                search("tv-hd-q", &[("t", "tvsearch"), ("q", "Some Show"), ("cat", "5040")]),
            ],
        ),
        plain(
            "cats-e",
            &rows_full(),
            vec![
                c(
                    "custom-two",
                    Box::leak(
                        format!("{},{}", custom("cat[]=19&tags=x264"), custom("cat[]=19&tags=720p")).into_boxed_str(),
                    ),
                ),
                c("custom-unknown", "100099"),
                c("unmapped", "6000000"),
                c("part-mapped", "3010,9999"),
                c("custom-and-parent", Box::leak(format!("{},2000", custom("cat[]=7&tags=x264")).into_boxed_str())),
                search("movie-cat-imdb", &[("t", "movie"), ("imdbid", "tt0111161"), ("cat", "2040")]),
            ],
        ),
        plain(
            "paging",
            &many(60),
            vec![
                search("rss", &[("t", "search")]),
                search("page-2", &[("t", "search"), ("offset", "50"), ("limit", "50")]),
                search("limit-10", &[("t", "search"), ("limit", "10")]),
            ],
        ),
        plain(
            "rows",
            &rows_full(),
            vec![
                search("rss", &[("t", "search")]),
                q("keyword", "Some Film"),
                search("movies", &[("t", "movie"), ("cat", "2000")]),
                Step::Grab { item: 1 },
            ],
        ),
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
            settings: vec![
                ("username", json!(" a&b=c d+e ")),
                ("password", json!("p%w&x=y ü é")),
                ("pin", json!(" 12 34&5 ")),
            ],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "creds-beyond-latin1",
            settings: vec![("username", json!(USER)), ("password", json!("Ł日本😀-fake")), ("pin", json!(PIN))],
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
                Step::Site { site: site_login(login_wrong(Some(WRONG)), SESSION) },
                Step::Add { force: false },
                Step::Site { site: site(&few()) },
                Step::Retry,
                Step::Site { site: site_login(login_wrong(Some(WRONG)), SESSION2) },
                search("after", &[("t", "search"), ("q", "Some Film")]),
                Step::Test,
            ],
        },
        Group {
            name: "login-wrong-force",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site_login(login_wrong(Some(WRONG)), SESSION) },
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
        ("add-no-pin", vec![("username", json!(USER)), ("password", json!(PASS))], false),
        ("add-pin-only", vec![("pin", json!(PIN))], false),
        ("add-blank", vec![("username", json!("  ")), ("password", json!("  ")), ("pin", json!("  "))], false),
        ("add-none-force", Vec::new(), true),
    ] {
        g.push(Group { name, settings, steps: vec![Step::Site { site: site(&few()) }, Step::Add { force }] });
    }
    let post = |status: u16, body: String, headers: Value| json!({"method": "POST", "path": LOGIN, "status": status, "content_type": HTML, "headers": headers, "body": body});
    let logins: [(&'static str, Value); 13] = [
        ("login-wrong-pin", login_wrong(Some("Invalid PIN"))),
        ("login-no-message", login_wrong(None)),
        ("login-message-tags", login_wrong(Some("<b>Banned</b> until <i>2027</i>"))),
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
        (
            "login-red-elsewhere",
            post(200, "<html><body><font color=\"red\">Not in the table</font></body></html>".into(), json!([])),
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
                search("after", &[("t", "search")]),
            ],
        });
    }
    let redirect = |to: &str| json!({"method": "GET", "path": SEARCH, "status": 302, "content_type": HTML, "headers": [["Location", to]], "body": "", "needs_session": true});
    let failing: [(&'static str, Value); 23] = [
        ("e400", search_route(400, HTML, &page(&few()))),
        ("e403", search_route(403, HTML, "<html>Forbidden</html>")),
        ("e404", search_route(404, HTML, &page(&few()))),
        ("e429", search_route(429, HTML, "<html>Slow down</html>")),
        ("e500", search_route(500, HTML, "<html>Server Error</html>")),
        ("e500-page", search_route(500, HTML, &page(&few()))),
        ("e503", search_route(503, HTML, "<html>Down</html>")),
        ("redirect-login", redirect("login.php")),
        ("redirect-other", redirect("index.php")),
        ("redirect-self", redirect("browse.php")),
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
            "latin1",
            search_route(200, HTML, &page(&[r(3002, "cat[]=19&tags=1080p", "Na\u{ef}ve Caf\u{e9} 2020 1080p", AGE)])),
        ),
        (
            "utf8-type",
            search_route(
                200,
                "text/html; charset=utf-8",
                &page(&[r(3003, "cat[]=19&tags=1080p", "Caf\u{e9} \u{65e5}\u{672c} 2020 1080p", AGE)]),
            ),
        ),
        (
            "cloudflare",
            json!({"method": "GET", "path": SEARCH, "status": 503, "content_type": HTML, "headers": [["Server", "cloudflare"]], "body": "<html><head><title>Just a moment...</title></head><body>Checking your browser</body></html>"}),
        ),
        ("redirect-elsewhere", redirect("https://elsewhere.test/browse.php")),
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
        ("cat-unknown", |r| r.cat = cat_link("cat[]=99")),
        ("cat-tag-unknown", |r| r.cat = cat_link("cat[]=19&tags=Foo")),
        ("cat-base", |r| r.cat = cat_link("cat[]=19")),
        ("cat-upper", |r| r.cat = cat_link("CAT[]=19&TAGS=X264")),
        ("cat-encoded", |r| r.cat = "<a href=\"browse.php?cat%5B%5D=19&amp;tags=x264\">x</a>".into()),
        ("cat-order", |r| r.cat = cat_link("tags=x264&cat[]=19")),
        ("cat-extra-arg", |r| r.cat = cat_link("cat[]=19&tags=x264&incldead=1")),
        ("cat-no-href", |r| r.cat = "<a name=\"c\">x</a>".into()),
        ("cat-no-arg", |r| r.cat = "<a href=\"browse.php\">x</a>".into()),
        ("cat-two-marks", |r| r.cat = "<a href=\"browse.php?x=1?cat[]=19&amp;tags=x264\">x</a>".into()),
        ("cat-absolute", |r| r.cat = "<a href=\"https://pretome.info/browse.php?cat[]=19&amp;tags=x264\">x</a>".into()),
        ("cat-other-link-first", |r| r.cat = format!("<a href=\"index.php\">x</a>{}", cat_link("cat[]=7&tags=x264"))),
        ("cat-browse-twice", |r| {
            r.cat = format!("{}{}", cat_link("cat[]=7&tags=x264"), cat_link("cat[]=19&tags=x264"))
        }),
        ("cat-padded", |r| r.cat = "<a href=\"browse.php? cat[]=19&amp;tags=x264 \">x</a>".into()),
        ("cat-fragment", |r| r.cat = "<a href=\"browse.php?cat[]=19&amp;tags=x264#top\">x</a>".into()),
        ("title-none", |r| r.name = format!("<a href=\"details.php?id={}\"><b>No Title Attr</b></a>", r.id)),
        ("title-blank", |r| r.name = format!("<a href=\"details.php?id={}\" title=\"   \"><b>Blank</b></a>", r.id)),
        ("title-empty", |r| r.name = format!("<a href=\"details.php?id={}\" title=\"\"><b>Empty</b></a>", r.id)),
        ("title-spaces", |r| r.name = details(r.id, "  Padded  Title  2020 ")),
        ("title-entities", |r| r.name = details(r.id, "Rock &amp; Roll &quot;Live&quot; &#8217;n 2020")),
        ("title-latin1", |r| r.name = details(r.id, "Caf\u{e9} Na\u{ef}ve 2020")),
        ("title-two-links", |r| {
            r.name = format!("{}{}", details(r.id, "First Link 2020"), details(r.id + 50, "Second Link 2020"))
        }),
        ("details-none", |r| r.name = "<b>No Details 2020</b>".into()),
        ("details-rooted", |r| {
            r.name = format!(
                "<a href=\"/details.php?id={}\" title=\"Rooted 2020\">R</a><a href=\"details.php?id={}&amp;hit=1\" title=\"Hit 2020\">H</a>",
                r.id, r.id
            )
        }),
        ("details-absolute", |r| {
            r.name = format!("<a href=\"https://pretome.info/details.php?id={}\" title=\"Absolute 2020\">A</a>", r.id)
        }),
        ("details-hit", |r| {
            r.name = format!("<a href=\"details.php?id={}&amp;hit=1\" title=\"Hit Details 2020\">H</a>", r.id)
        }),
        ("details-in-download-cell", |r| {
            r.name = "<b>Elsewhere</b>".into();
            r.download = format!("{}{}", download_link(r.id), details(r.id, "In Download Cell 2020"));
        }),
        ("download-none", |r| r.download = String::new()),
        ("download-rooted", |r| r.download = format!("<a href=\"/download.php?id={}\">DL</a>", r.id)),
        ("download-absolute", |r| r.download = format!("<a href=\"{{BASE}}download.php?id={}\">DL</a>", r.id)),
        ("download-in-name", |r| {
            r.name = format!("{}<a href=\"download.php?id={}\">Z</a>", details(r.id, "Download In Name 2020"), r.id)
        }),
        ("download-path", |r| r.download = format!("<a href=\"download.php/{}/Some.Film.torrent\">DL</a>", r.id)),
        ("download-magnet-first", |r| {
            r.download = format!(
                "<a href=\"magnet:?xt=urn:btih:0000000000000000000000000000000000000077\">M</a>{}",
                download_link(r.id)
            )
        }),
        ("date-min", |r| r.date = "1 min<br>ago".into()),
        ("date-secs", |r| r.date = "45 secs<br>ago".into()),
        ("date-hour", |r| r.date = "1 hour<br>ago".into()),
        ("date-br-slash", |r| r.date = "2 days<br/>ago".into()),
        ("date-br-space", |r| r.date = "2 days<br />ago".into()),
        ("date-br-upper", |r| r.date = "2 days<BR>ago".into()),
        ("date-br-attr", |r| r.date = "2 days<br class=\"x\">ago".into()),
        ("date-plain", |r| r.date = "6 hours ago".into()),
        ("date-two-units", |r| r.date = "1 day, 4 hours<br>ago".into()),
        ("date-and", |r| r.date = "2 hours and 5 mins<br>ago".into()),
        ("date-fraction", |r| r.date = "1.5 hours<br>ago".into()),
        ("date-weeks", |r| r.date = "3 weeks<br>ago".into()),
        ("date-just-now", |r| r.date = "Just now".into()),
        ("date-yesterday", |r| r.date = "Yesterday".into()),
        ("date-unknown-unit", |r| r.date = "3 fortnights<br>ago".into()),
        ("date-absolute", |r| r.date = "2026-11-21<br>18:45:00".into()),
        ("date-blank", |r| r.date = String::new()),
        ("date-span", |r| r.date = "<span title=\"2026-11-21 18:45\">5 hours</span><br>ago".into()),
        ("date-span-lt", |r| r.date = "<span title=\"a<b>c\">5 hours</span><br>ago".into()),
        ("date-nbsp", |r| r.date = "5&nbsp;hours<br>ago".into()),
        ("date-upper", |r| r.date = "5 HOURS<br>AGO".into()),
        ("size-mib", |r| r.size = "1,234.56 MiB"),
        ("size-tb", |r| r.size = "1.5 TB"),
        ("size-kb", |r| r.size = "980 KB"),
        ("size-bytes", |r| r.size = "512 bytes"),
        ("size-comma-decimal", |r| r.size = "8,74 GB"),
        ("size-br", |r| r.size = "8.74<br>GB"),
        ("size-text", |r| r.size = "unknown"),
        ("size-blank", |r| r.size = ""),
        ("files-text", |r| r.files = "many"),
        ("files-blank", |r| r.files = ""),
        ("files-big", |r| r.files = "3000000000"),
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
    let short = format!(
        "<tr class=\"browse\"><td>{}</td><td>{}</td><td>{}</td></tr>",
        cat_link("cat[]=19&tags=x264"),
        details(9, "Short Row 2020"),
        download_link(9)
    );
    let shapes: [(&'static str, String); 11] = [
        ("row-twice", logged_in(&table(&format!("{}{}", rows(&full), row(&full[0]))))),
        ("row-short", logged_in(&table(&format!("{short}{}", rows(&full))))),
        (
            "row-class-upper",
            logged_in(&table(&format!(
                "{}{}",
                row(&full[0]).replacen("class=\"browse\"", "class=\"Browse\"", 1),
                rows(&full[1..])
            ))),
        ),
        (
            "row-classes",
            logged_in(&table(&format!(
                "{}{}",
                row(&full[0]).replacen("class=\"browse\"", "class=\"odd browse\"", 1),
                rows(&full[1..])
            ))),
        ),
        (
            "row-no-class",
            logged_in(&table(&format!("{}{}", row(&full[0]).replacen(" class=\"browse\"", "", 1), rows(&full[1..])))),
        ),
        ("no-tbody", logged_in(&format!("<table class=\"browse_table\">{HEADER}{}</table>", rows(&full)))),
        (
            "thead",
            logged_in(&format!(
                "<table class=\"browse_table\"><thead>{HEADER}</thead><tbody>{}</tbody></table>",
                rows(&full)
            )),
        ),
        ("two-tables", logged_in(&format!("{}{}", table(&rows(&full[..2])), table(&rows(&full[2..]))))),
        (
            "nested-table",
            logged_in(&table(&format!(
                "<tr><td colspan=\"12\"><table><tbody>{}</tbody></table></td></tr>{}",
                row(&r(9, "cat[]=19&tags=x264", "Nested 2020", AGE)),
                rows(&full[1..])
            ))),
        ),
        ("rows-outside-table", logged_in(&format!("<div>{}</div>{}", rows(&full[..1]), table(&rows(&full[1..]))))),
        (
            "th-cells",
            logged_in(&table(&format!(
                "{}{}",
                row(&full[0]).replace("<td", "<th").replace("</td>", "</th>"),
                rows(&full[1..])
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
        group("c-login-wrong", site_login(login_wrong(Some(WRONG)), SESSION2)),
        group(
            "c-date-bad",
            site(&{
                let mut rs = few();
                rs[0].date = "3 fortnights<br>ago".into();
                rs
            }),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::{Phase, digest};
    use super::{PASS, PIN, USER};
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
            "the model changed: `cargo xt compare native pretome`"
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

    /// Prowlarr's session (what dredgr's PreToMe is built on): a redirected search fetches the
    /// login page, posts the form (ISO-8859-1, `returnto` encoded twice), follows its redirect
    /// and asks once more; `cat[]` as it is, the tags while fewer than 7; no paging or TVDB.
    #[test]
    fn pretome_logs_in_as_observed() {
        let doc = golden(Phase::Cases);
        let s = |rest: &str, status: u16| format!("GET /browse.php?st=1&search={rest} {status}");
        let first = step(&doc, "login", "search", Some("first"));
        assert_eq!(
            asked(first),
            [
                s("&tags=&tf=all", 302),
                "GET /login.php 200".into(),
                "POST /takelogin.php 302".into(),
                "GET /index.php 200".into(),
                s("&tags=&tf=all", 200)
            ]
        );
        assert_eq!(asked(step(&doc, "login", "search", Some("second"))), [s("Some+Film&tags=&tf=all", 200)]);
        assert_eq!(
            first["upstream"][2]["body"].as_str(),
            Some(format!("username={USER}&password={PASS}&login_pin={PIN}&returnto=%252F&login=Login").as_str())
        );
        let escaped = &step(&doc, "creds-escape", "add", None)["upstream"][2]["body"];
        assert_eq!(
            escaped.as_str(),
            Some(
                "username=+a%26b%3Dc+d%2Be+&password=p%25w%26x%3Dy+%FC+%E9&login_pin=+12+34%265+&returnto=%252F&login=Login"
            )
        );
        assert_eq!(
            asked(step(&doc, "cats-b", "search", Some("tv-hd")))[0],
            s("&cat[]=7&tags=x264%2C720p%2CHDTV%2CBluRay%2C1080p%2Cx265&tf=any", 302)
        );
        assert_eq!(asked(step(&doc, "cats-a", "search", Some("movies-hd-sd"))), [s("&cat[]=19", 200)]);
        for (g, case) in [("paging", "page-2"), ("modes-b2", "tv-tvdb")] {
            assert_eq!(asked(step(&doc, g, "search", Some(case))), Vec::<String>::new(), "{case}");
        }
    }

    /// What Prowlarr fails and what it answers otherwise (the declared differences' evidence):
    /// a row without a details link fails the search; one without a download link is kept; a
    /// category it cannot match drops the row.
    #[test]
    fn pretome_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let items = |g: &str, case: &str| step(&doc, g, "search", Some(case))["items"].as_array().map_or(0, Vec::len);
        assert_eq!(step(&doc, "details-none", "search", Some("details-none"))["status"], 429);
        assert_eq!(
            (
                items("rows", "rss"),
                items("download-none", "download-none"),
                items("download-absolute", "download-absolute")
            ),
            (8, 8, 8)
        );
        assert_eq!(
            (
                items("cat-none", "cat-none"),
                items("cat-upper", "cat-upper"),
                items("cat-encoded", "cat-encoded"),
                items("cat-two-marks", "cat-two-marks")
            ),
            (7, 8, 7, 8)
        );
        for (g, case) in [("logged-out", "keyword"), ("redirect-login", "keyword"), ("e403", "keyword")] {
            assert_eq!(items(g, case), 0, "{g}");
        }
    }
}
