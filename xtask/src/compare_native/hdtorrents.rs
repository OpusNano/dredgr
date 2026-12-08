//! HD-Torrents: the model of its pages and the case table. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/HDTorrents.cs` speaks it: a login by form, `POST <base>login.php` with
//! `uid` and `pwd`; logged in when the answer holds `If your browser doesn't have javascript
//! enabled` (any case), otherwise the text of `div > font[color="#FF0000"]` is the error. Every
//! search is `GET <base>torrents.php?[category[]=<id>&..]search=<imdb> <term>&active=0&options=0`,
//! answered with an HTML page; a page holding `Error:You're not authorized` means the session ended
//! (log in, ask once more). Rows: `table.mainblockcontenttt tr:has(td.mainblockcontent)` but the
//! first (the header), cells by position: the category link in the first, the details link (its
//! `onmouseover` the poster) and the genre `span` in the third, the download link in the fifth, the
//! date as the first element's attribute names in the seventh (`dd MMM yyyy HH:mm:ss`, the site's
//! markup broken), the size in the eighth, seeders, leechers and snatches counted from the end
//! (past an `Edit` cell, or four cells from `Edit` on). The user's rank in `table.navus` (VIP,
//! Uploader and the staff ranks: everything free). No account and no public page here: the markup
//! beyond what Prowlarr's parser reads is assumed (the Cardigann definition `hdtorrents.yml`'s
//! selectors where it has them).

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "hdtorrents",
    implementation: "HDTorrents",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

pub(super) const USER: &str = "dredgr-user";
pub(super) const PASS: &str = "dredgr-pass-fake-0000-0006";
const SESSION: &str = "PHPSESSID=dredgr-session-fake-0001";
const SESSION2: &str = "PHPSESSID=dredgr-session-fake-0002";

pub(super) const LOGIN: &str = "login.php";
pub(super) const SEARCH: &str = "torrents.php";

/// The text of the page the login answers when it took the credentials.
pub(super) const WELCOME: &str = "If your browser doesn't have javascript enabled";
/// The text of a page asked without the session.
pub(super) const NOT_AUTHORIZED: &str = "Error:You're not authorized";

fn creds(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("username", json!(USER)), ("password", json!(PASS))];
    s.extend(extra.iter().cloned());
    s
}

/// A torrent row: its cells' contents as the site writes them.
#[derive(Clone)]
struct R {
    id: u32,
    /// The first cell (the category link's `href`, `None`: no link).
    cat: Option<&'static str>,
    title: &'static str,
    /// The details link's `onmouseover` (`None`: none).
    hover: Option<&'static str>,
    /// The third cell's `span` (`None`: none).
    genre: Option<&'static str>,
    /// Icons in the third cell (`images/free.png`).
    icons: Vec<&'static str>,
    /// The IMDb link (`None`: none).
    imdb: Option<&'static str>,
    /// The fifth cell (the download link).
    download: String,
    /// The query of the file's address (`download.php?<file>`).
    file: String,
    /// The seventh cell.
    date: &'static str,
    size: &'static str,
    /// The uploader's cell (`None`: the column missing).
    uploader: Option<&'static str>,
    seeders: &'static str,
    leechers: &'static str,
    grabs: &'static str,
    /// The cells after snatches (`Edit`, or `Edit` and three more for moderators).
    after: Vec<&'static str>,
}

fn r(id: u32, cat: &'static str, title: &'static str, date: &'static str) -> R {
    let file = format!("id={id:040}&f={}.torrent", title.replace(' ', "."));
    R {
        id,
        cat: Some(cat),
        title,
        hover: Some("return overlib('<img src=\\'./torrents/images/{ID}.jpg\\' width=200>', CAPTION, 'Poster');"),
        genre: Some("Action, Drama"),
        icons: vec![],
        imdb: Some("http://www.imdb.com/title/tt0111161/"),
        download: format!(
            "<a href=\"download.php?{}\"><img src=\"images/download.gif\" alt=\"Download\"></a>",
            file.replace('&', "&amp;")
        ),
        file,
        date,
        size: "8.74 GB",
        uploader: Some("<a href=\"userdetails.php?id=5\">uploader</a>"),
        seeders: "12",
        leechers: "3",
        grabs: "40",
        after: vec![],
    }
}

fn rows_full() -> Vec<R> {
    let mut v = vec![
        r(
            1001,
            "torrents.php?category=70",
            "Some Film 2020 UHD BluRay 2160p HEVC DTS-HD MA 7.1-GRP",
            "<span 21 Nov 2026 18:45:12></span>",
        ),
        r(
            1002,
            "torrents.php?category=5",
            "Some Film 2020 1080p BluRay DTS x264-GRP",
            "<span 20 Nov 2026 07:05:00></span>",
        ),
        r(
            1003,
            "torrents.php?category=30",
            "Some Show S01E02 1080p WEB-DL DD5.1 H.264-GRP",
            "<span 19 Nov 2026 23:59:59></span>",
        ),
        r(
            1004,
            "torrents.php?category=65",
            "Some Show S01 2160p WEB-DL DDP5.1 HEVC-GRP",
            "<span 01 Oct 2026 00:00:01></span>",
        ),
        r(1005, "torrents.php?category=44", "Some Artist - Some Album 2020 FLAC", "<span 15 Jan 2025 12:30:00></span>"),
        r(1006, "torrents.php?category=57", "Some Artist Live 2019 1080i BluRay", "<span 31 Dec 2024 09:00:00></span>"),
        r(1007, "torrents.php?category=48", "Some Studio Title 1080p", "<span 02 Feb 2023 02:02:02></span>"),
        r(
            1008,
            "torrents.php?category=63",
            "Some Film 2020 Commentary Audio Track",
            "<span 10 Mar 2022 10:10:10></span>",
        ),
    ];
    v[1].icons = vec!["images/free.png"];
    v[1].genre = None;
    v[2].icons = vec!["images/50.png", "images/internal.png"];
    v[2].imdb = None;
    v[3].icons = vec!["images/25.png"];
    v[3].uploader = None;
    v[4].icons = vec!["images/75.png"];
    v[4].hover = Some("return overlib('no poster');");
    v[5].icons = vec!["images/no_ratio.png"];
    v[5].after = vec!["<a href=\"edit.php?id=1006\">Edit</a>"];
    v[6].after = vec![
        "<a href=\"edit.php?id=1007\">Edit</a>",
        "<a href=\"delete.php?id=1007\">Delete</a>",
        "<a href=\"recommend.php?id=1007\">Recommend</a>",
        "<a href=\"like.php?id=1007\">Like</a>",
    ];
    v[7].size = "512.5 MB";
    v
}

fn few() -> Vec<R> {
    rows_full().into_iter().take(3).collect()
}

fn many(n: u32) -> Vec<R> {
    (0..n)
        .map(|i| {
            r(
                2000 + i,
                "torrents.php?category=5",
                "Many Film 2020 1080p BluRay x264-GRP",
                "<span 18 Nov 2026 12:00:00></span>",
            )
        })
        .collect()
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;")
}

fn row(r: &R) -> String {
    let td = |align: &str, inner: &str| format!("<td class=\"mainblockcontent\" align=\"{align}\">{inner}</td>");
    let cat = r.cat.map_or(String::new(), |c| {
        format!("<a href=\"{c}\"><img src=\"images/categories/cat.png\" alt=\"cat\" border=\"0\"></a>")
    });
    let hover =
        r.hover.map_or(String::new(), |h| format!(" onmouseover=\"{}\"", esc(&h.replace("{ID}", &r.id.to_string()))));
    let icons: String = r.icons.iter().map(|i| format!(" <img src=\"{i}\" alt=\"\">")).collect();
    let genre = r.genre.map_or(String::new(), |g| format!("<br><span style=\"font-size:9px\">{g}</span>"));
    let imdb = r
        .imdb
        .map_or(String::new(), |i| format!(" <a href=\"{i}\" target=\"_blank\"><img src=\"images/imdb.png\"></a>"));
    let mut s = String::from("<tr>");
    s += &td("center", &cat);
    s += &td("center", "<img src=\"images/hd.png\" alt=\"HD\">");
    s += &td(
        "left",
        &format!("<a href=\"details.php?id={:040}&amp;hit=1\"{hover}>{}</a>{icons}{imdb}{genre}", r.id, r.title),
    );
    s += &td("center", &format!("<a href=\"details.php?id={:040}#comments\">0</a>", r.id));
    s += &td("center", &r.download);
    s += &td("center", "<a href=\"filelist.php?id=1\">3</a>");
    s += &td("center", r.date);
    s += &td("center", r.size);
    if let Some(u) = r.uploader {
        s += &td("center", u);
    }
    s += &td("center", r.seeders);
    s += &td("center", r.leechers);
    s += &td("center", r.grabs);
    for a in &r.after {
        s += &td("center", a);
    }
    s + "</tr>"
}

/// The header row (its cells `td.mainblockcontent` too: Prowlarr skips the first row).
const HEADER: &str = "<tr><td class=\"mainblockcontent\" align=\"center\">Type</td><td class=\"mainblockcontent\">HD</td><td class=\"mainblockcontent\"><a href=\"torrents.php?order=name\">Filename</a></td><td class=\"mainblockcontent\">C</td><td class=\"mainblockcontent\">DL</td><td class=\"mainblockcontent\">Files</td><td class=\"mainblockcontent\">Added</td><td class=\"mainblockcontent\">Size</td><td class=\"mainblockcontent\">Uploader</td><td class=\"mainblockcontent\">S</td><td class=\"mainblockcontent\">L</td><td class=\"mainblockcontent\">C</td></tr>";

fn rows(rs: &[R]) -> String {
    rs.iter().map(row).collect()
}

/// A logged-in page: the user bar (rank `rank`), `content` below it.
fn logged_in_as(rank: &str, content: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><title>HD-Torrents.org - Torrents</title></head><body><table class=\"navus\" width=\"100%\"><tr><td>Welcome back, <a href=\"usercp.php\">{USER}</a></td><td>Rank: {rank}</td><td><a href=\"logout.php?check_hash=0000\">Logout</a></td></tr></table>{content}</body></html>"
    )
}

fn logged_in(content: &str) -> String {
    logged_in_as("User", content)
}

/// The results table around `body` (the header first).
fn table(body: &str) -> String {
    format!("<table class=\"mainblockcontenttt\" width=\"100%\">{HEADER}{body}</table>")
}

fn page(rs: &[R]) -> String {
    logged_in(&table(&rows(rs)))
}

const HTML: &str = "text/html; charset=utf-8";

/// The login page, `error` in it when set.
fn login_page(error: Option<&str>) -> String {
    let e = error.map_or(String::new(), |e| format!("<div align=\"center\"><font color=\"#FF0000\">{e}</font></div>"));
    format!(
        "<!DOCTYPE html><html><head><title>HD-Torrents.org - Login</title></head><body>{e}<form method=\"post\" action=\"login.php\"><table><tr><td>Username:</td><td><input type=\"text\" name=\"uid\"></td></tr><tr><td>Password:</td><td><input type=\"password\" name=\"pwd\"></td></tr></table><input type=\"submit\" value=\"Login!\"></form></body></html>"
    )
}

fn welcome() -> String {
    format!(
        "<!DOCTYPE html><html><head><meta http-equiv=\"refresh\" content=\"0;url=index.php\"></head><body><p>Login successful. {WELCOME}, <a href=\"index.php\">click here</a>.</p></body></html>"
    )
}

fn not_authorized() -> String {
    format!(
        "<!DOCTYPE html><html><head><title>HD-Torrents.org</title></head><body><div align=\"center\"><b>{NOT_AUTHORIZED} to view this page. Please <a href=\"login.php\">login</a>.</b></div></body></html>"
    )
}

/// The route of every search answered `status` with `body`, needing the session.
fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": SEARCH, "status": status, "content_type": content_type, "body": body, "needs_session": true})
}

/// The login route: `200` with the welcome page and the session cookie.
fn login_ok() -> Value {
    json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": welcome(), "login": true})
}

/// The login page again with the error: the answer to wrong credentials (no cookie).
fn login_wrong() -> Value {
    json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": login_page(Some("Username or password incorrect!"))})
}

/// The site: `login` its login route, `cookie` its session, `search` the answer to every
/// search, a file at `download.php?id=<id>&f=..` for every row of `rs` (`file`: those routes'
/// answer, the session needed), pages without the session the not-authorized page.
fn site_full(login: Value, cookie: &str, search: Value, rs: &[R], file: Option<Value>) -> Value {
    let mut routes = vec![login];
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
    routes.push(json!({"method": "GET", "path": LOGIN, "status": 200, "content_type": HTML, "body": login_page(None)}));
    routes.push(search);
    json!({"kind": "json", "total": 0, "routes": routes,
        "session": {"cookie": cookie, "logged_out": {"status": 200, "content_type": HTML, "body": not_authorized()}}})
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
        // Prowlarr leaves 2 s between an indexer's requests: the modes are split to run at once.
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
                q("q-parens", "Some Film (2020) [x]"),
                q("q-special", "Café & co +1 \"quoted\" a’b–c 100% 日本"),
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
                search("tv-imdb-q", &[("t", "tvsearch"), ("imdbid", "tt0111161"), ("q", "Some Show"), ("season", "1")]),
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
                search("movie-imdb-bare", &[("t", "movie"), ("imdbid", "0111161")]),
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
                search("search-imdb", &[("t", "search"), ("imdbid", "tt0111161")]),
                search("movie-imdb-bad", &[("t", "movie"), ("imdbid", "abc")]),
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
                search("movies-uhd", &[("t", "search"), ("cat", "2045")]),
                search("movies-bluray", &[("t", "search"), ("cat", "2050")]),
                search("tv", &[("t", "search"), ("cat", "5000")]),
                search("tv-hd", &[("t", "tvsearch"), ("q", "Some Show"), ("cat", "5040")]),
            ],
        },
        Group {
            name: "cats-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows_full()) },
                Step::Add { force: false },
                search("audio", &[("t", "search"), ("cat", "3000")]),
                search("audio-video", &[("t", "search"), ("cat", "3020")]),
                search("xxx", &[("t", "search"), ("cat", "6000")]),
                search("custom", &[("t", "search"), ("cat", "100070")]),
                search("custom-mix", &[("t", "search"), ("cat", "100044,2045")]),
                search("custom-unknown", &[("t", "search"), ("cat", "100099")]),
            ],
        },
        Group {
            name: "cats-c",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows_full()) },
                Step::Add { force: false },
                search("unmapped", &[("t", "search"), ("cat", "7000")]),
                search("part-mapped", &[("t", "search"), ("cat", "5040,7000")]),
                search("parent-child", &[("t", "search"), ("cat", "2000,2040")]),
                search("audio-q", &[("t", "music"), ("q", "Some Album"), ("cat", "3000")]),
                search("movie-cat", &[("t", "movie"), ("imdbid", "tt0111161"), ("cat", "2040")]),
            ],
        },
        // The site has no pages.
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
            name: "login-302",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_full(
                        json!({"method": "POST", "path": LOGIN, "status": 302, "content_type": HTML, "headers": [["Location", "welcome.php"]], "body": "", "login": true}),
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
            name: "login-upper",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_full(
                        json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": format!("<html><body>{}</body></html>", WELCOME.to_uppercase()), "login": true}),
                        SESSION,
                        search_route(200, HTML, &page(&few())),
                        &[],
                        None,
                    ),
                },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "login-no-cookie",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_full(
                        json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": welcome()}),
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
    let logins: [(&'static str, Value); 9] = [
        ("login-500", post(500, "<html>Error</html>".into(), json!([]))),
        ("login-500-welcome", post(500, welcome(), json!([]))),
        ("login-403", post(403, "<html>Forbidden</html>".into(), json!([]))),
        ("login-429", post(429, "<html>Slow down</html>".into(), json!([]))),
        ("login-no-error", post(200, login_page(None), json!([]))),
        ("login-error-deep", post(200, "<html><body><div><p><font color=\"#FF0000\">Deep error</font></p></div><div><font color=\"#FF0000\"> Too many login attempts </font></div></body></html>".into(), json!([]))),
        ("login-error-blank", post(200, "<html><body><div><font color=\"#FF0000\">  </font></div></body></html>".into(), json!([]))),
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
    let files: [(&'static str, Value); 8] = [
        ("grab-403", json!({"status": 403, "content_type": "text/html", "body": "<html>Forbidden</html>"})),
        ("grab-404", json!({"status": 404, "content_type": "text/html", "body": "<html>Not found</html>"})),
        ("grab-500", json!({"status": 500, "content_type": "text/html", "body": "<html>Error</html>"})),
        ("grab-html", json!({"status": 200, "content_type": HTML, "body": not_authorized()})),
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
        ("e500-not-authorized", search_route(500, HTML, &not_authorized())),
        ("e503", search_route(503, HTML, "<html>Down</html>")),
        ("redirect-login", redirect("login.php")),
        ("redirect-other", redirect("index.php")),
        ("not-authorized", search_route(200, HTML, &not_authorized())),
        ("maintenance", search_route(200, HTML, "<html>Site maintenance</html>")),
        ("no-table", search_route(200, HTML, &logged_in("<p>No torrents found!</p>"))),
        ("header-only", search_route(200, HTML, &logged_in(&table("")))),
        ("rows-no-navus", search_route(200, HTML, &format!("<html><body>{}</body></html>", table(&rows(&few()))))),
        ("empty-body", search_route(200, HTML, "")),
        ("json", search_route(200, "application/json", r#"{"status":"failure","error":"bad credentials"}"#)),
        ("no-type", search_route(200, "", &page(&few()))),
        ("latin1-type", search_route(200, "text/html; charset=iso-8859-1", &page(&rows_full()))),
        ("not-authorized-rows", search_route(200, HTML, &format!("{}<!-- {NOT_AUTHORIZED} -->", page(&few())))),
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
    // Each shape in a group of its own: a failure backs the indexer off.
    let variants: Vec<Variant> = vec![
        ("cat-none", |r| r.cat = None),
        ("cat-unknown", |r| r.cat = Some("torrents.php?category=99")),
        ("cat-no-query", |r| r.cat = Some("torrents.php")),
        ("cat-text", |r| r.cat = Some("torrents.php?category=abc")),
        ("cat-second-arg", |r| r.cat = Some("torrents.php?active=1&amp;category=59")),
        ("cat-absolute", |r| r.cat = Some("https://hdts.ru/torrents.php?category=59")),
        ("title-entities", |r| r.title = "Rock &amp; Roll <b>Live</b> “Quotes” ’n 2020 1080p"),
        ("title-spaces", |r| r.title = "  Some  Film   2020 1080p  "),
        ("title-blank", |r| r.title = "   "),
        ("hover-none", |r| r.hover = None),
        ("hover-other", |r| r.hover = Some("return overlib('no poster');")),
        ("hover-backslash", |r| {
            r.hover = Some("return overlib('<img src=\\'./torrents\\\\images\\\\{ID}.jpg\\' width=200>');")
        }),
        ("hover-plain-quotes", |r| r.hover = Some("return overlib('<img src=./torrents/images/{ID}.jpg>');")),
        ("hover-any-dot", |r| r.hover = Some("return overlib('<img src=\\'x/images/{ID}.jpg\\'>');")),
        ("hover-upper", |r| r.hover = Some("return overlib('<IMG SRC=\\'./Images/{ID}.JPG\\'>');")),
        ("genre-none", |r| r.genre = None),
        ("genre-blank", |r| r.genre = Some("   ")),
        ("genre-entities", |r| r.genre = Some(" Action &amp; Adventure ")),
        ("imdb-none", |r| r.imdb = None),
        ("imdb-no-slash", |r| r.imdb = Some("https://www.imdb.com/title/tt0068646")),
        ("imdb-bare-number", |r| r.imdb = Some("http://www.imdb.com/title/0068646/")),
        ("imdb-no-www", |r| r.imdb = Some("http://imdb.com/title/tt0068646/")),
        ("imdb-query", |r| r.imdb = Some("http://www.imdb.com/title/tt0068646/?ref_=x")),
        ("imdb-text", |r| r.imdb = Some("http://www.imdb.com/title/none/")),
        ("download-none", |r| r.download = String::new()),
        ("download-text", |r| r.download = "<span>n/a</span>".into()),
        ("download-absolute", |r| r.download = "<a href=\"https://hdts.ru/download.php?id=x\">DL</a>".into()),
        ("download-nolink", |r| r.download = "<img src=\"images/download.gif\">".into()),
        ("size-mib", |r| r.size = "1,234.56 MiB"),
        ("size-tb", |r| r.size = "1.5 TB"),
        ("size-bytes", |r| r.size = "123456 B"),
        ("size-text", |r| r.size = "unknown"),
        ("size-blank", |r| r.size = ""),
        ("date-lower", |r| r.date = "<span 05 nov 2026 14:05:33></span>"),
        ("date-one-digit", |r| r.date = "<span 5 Nov 2026 14:05:33></span>"),
        ("date-no-seconds", |r| r.date = "<span 05 Nov 2026 14:05></span>"),
        ("date-long-month", |r| r.date = "<span 05 November 2026 14:05:33></span>"),
        ("date-sept", |r| r.date = "<span 05 Sept 2026 14:05:33></span>"),
        ("date-text", |r| r.date = "21:30:00  21/11/2026"),
        ("date-attr-first", |r| r.date = "<span class=\"d\" 05 Nov 2026 14:05:33></span>"),
        ("date-extra", |r| r.date = "<span 05 Nov 2026 14:05:33 GMT></span>"),
        ("date-quoted", |r| r.date = "<span title=\"05 Nov 2026 14:05:33\">05 Nov 2026</span>"),
        ("date-twice-token", |r| r.date = "<span 11 Nov 2011 11:11:11 11></span>"),
        ("date-feb-30", |r| r.date = "<span 30 Feb 2026 10:00:00></span>"),
        ("date-none", |r| r.date = "21 Nov 2026"),
        ("uploader-none", |r| r.uploader = None),
        ("edit-one", |r| r.after = vec!["<a href=\"edit.php?id=1\">Edit</a>"]),
        ("edit-four", |r| r.after = vec!["<a href=\"edit.php?id=1\">Edit</a>", "Delete", "Recommend", "Like"]),
        ("edit-two", |r| r.after = vec!["<a href=\"edit.php?id=1\">Edit</a>", "Delete"]),
        ("edit-spaced", |r| r.after = vec![" Edit "]),
        ("seeders-text", |r| r.seeders = "-"),
        ("leechers-text", |r| r.leechers = "n/a"),
        ("grabs-text", |r| r.grabs = "---"),
        ("counts-commas", |r| {
            r.seeders = "1,234";
            r.leechers = " 5 ";
            r.grabs = "12,345";
        }),
        ("counts-linked", |r| {
            r.seeders = "<a href=\"peers.php?id=1\"><font color=\"#00ff00\">7</font></a>";
            r.leechers = "<a href=\"peers.php?id=1\">2</a>";
        }),
        ("seeders-big", |r| r.seeders = "3000000000"),
        ("seeders-neg", |r| r.seeders = "-3"),
        ("icon-free", |r| r.icons = vec!["images/free.png"]),
        ("icon-sign-free", |r| r.icons = vec!["images/sign_free.png"]),
        ("icon-no-ratio", |r| r.icons = vec!["images/no_ratio.png", "images/free.png"]),
        ("icon-free-50", |r| r.icons = vec!["images/50.png", "images/free.png"]),
        ("icon-50", |r| r.icons = vec!["images/50.png"]),
        ("icon-25", |r| r.icons = vec!["images/25.png"]),
        ("icon-75", |r| r.icons = vec!["images/75.png"]),
        ("icon-125", |r| r.icons = vec!["images/x125.png"]),
        ("icon-upper", |r| r.icons = vec!["images/FREE.PNG"]),
        ("icon-query", |r| r.icons = vec!["images/free.png?v=2"]),
        ("icon-internal", |r| r.icons = vec!["images/internal.png"]),
    ];
    for (name, change) in variants {
        let mut rs = rows_full();
        change(&mut rs[0]);
        g.push(variant_group(name, site(&rs)));
    }
    let full = rows_full();
    let td = "<td class=\"mainblockcontent\">";
    let shapes: [(&'static str, String); 14] = [
        ("rank-vip", logged_in_as("VIP", &table(&rows(&full)))),
        ("rank-lower", logged_in_as("hd internal", &table(&rows(&full)))),
        ("rank-power", logged_in_as("Power User", &table(&rows(&full)))),
        ("rank-spaced", logged_in_as("  Uploader  ", &table(&rows(&full)))),
        ("rank-no-label", logged_in(&table(&rows(&full))).replace("Rank: User", "Owner")),
        (
            "navus-one-cell",
            format!(
                "<html><body><table class=\"navus\"><tr><td>Rank: VIP <a href=\"logout.php\">Logout</a></td></tr></table>{}</body></html>",
                table(&rows(&full))
            ),
        ),
        ("navus-none", format!("<html><body>{}</body></html>", table(&rows(&full)))),
        (
            "header-plain",
            logged_in(&format!(
                "<table class=\"mainblockcontenttt\"><tr><th>Type</th><th>Name</th></tr>{}</table>",
                rows(&full)
            )),
        ),
        ("row-twice", logged_in(&table(&format!("{}{}", rows(&full), row(&full[0]))))),
        (
            "row-short",
            logged_in(&table(&format!(
                "<tr>{td}<a href=\"torrents.php?category=5\">x</a></td>{td}x</td>{td}<a href=\"details.php?id=9\">Short</a></td></tr>{}",
                rows(&full)
            ))),
        ),
        (
            "row-note",
            logged_in(&table(&format!(
                "{}<tr><td class=\"mainblockcontent\" colspan=\"12\">Page 1 of 1</td></tr>",
                rows(&full)
            ))),
        ),
        ("two-tables", logged_in(&format!("{}{}", table(&rows(&full[..2])), table(&rows(&full[2..]))))),
        (
            "nested-table",
            logged_in(&table(&format!(
                "<tr><td><table class=\"x\"><tr>{td}nested</td></tr></table></td></tr>{}",
                rows(&full)
            ))),
        ),
        (
            "other-rows",
            logged_in(&format!(
                "<table class=\"other\">{HEADER}{}</table>{}",
                rows(&full[..1]),
                table(&rows(&full[1..]))
            )),
        ),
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
        group("c-login-wrong", site_full(login_wrong(), SESSION2, search_route(200, HTML, &page(&few())), &[], None)),
        group("c-not-authorized", failing(200, &not_authorized(), None)),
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
            "the model changed: `cargo xt compare native hdtorrents`"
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

    /// Prowlarr's session (what dredgr's HD-Torrents is built on): a search turned away "not
    /// authorized" logs in with `uid` and `pwd` and asks once more; the login's redirect is not
    /// followed; one request per search, no paging.
    #[test]
    fn hdtorrents_logs_in_as_observed() {
        let doc = golden(Phase::Cases);
        let s = |q: &str| format!("GET /torrents.php?search={q}&active=0&options=0");
        assert_eq!(
            asked(step(&doc, "login", "search", Some("first"))),
            [format!("{} 200", s("")), "POST /login.php 200".into(), format!("{} 200", s(""))]
        );
        assert_eq!(asked(step(&doc, "login", "search", Some("second"))), [format!("{} 200", s("Some+Film"))]);
        let login =
            step(&doc, "login", "search", Some("first"))["upstream"][1]["body"].as_str().expect("the form").to_string();
        assert_eq!(login, format!("uid={USER}&pwd={PASS}"));
        assert_eq!(
            asked(step(&doc, "login-302", "add", None)),
            [format!("{} 200", s("")), "POST /login.php 302".into()]
        );
        assert_eq!(asked(step(&doc, "paging", "search", Some("page-2"))), Vec::<String>::new());
        assert_eq!(
            asked(step(&doc, "modes-a", "search", Some("q-dots"))),
            [format!("{} 200", s("Some%20Film%202020"))]
        );
    }

    /// What Prowlarr fails and what it answers empty (the declared differences' evidence).
    #[test]
    fn hdtorrents_failures_as_observed() {
        let doc = golden(Phase::Cases);
        let status = |g: &str, case: &str| step(&doc, g, "search", Some(case))["status"].as_u64();
        for (g, case, want) in [
            ("hover-none", "hover-none", 429),
            ("navus-one-cell", "navus-one-cell", 429),
            ("download-none", "download-none", 429),
            ("date-one-digit", "date-one-digit", 429),
            ("download-text", "download-text", 200),
            ("not-authorized", "keyword", 200),
            ("e403", "keyword", 200),
            ("e404", "keyword", 200),
            ("e500", "keyword", 429),
        ] {
            assert_eq!(status(g, case), Some(want), "{g}");
        }
        for (g, case) in [("not-authorized", "keyword"), ("maintenance", "keyword"), ("redirect-login", "keyword")] {
            assert!(step(&doc, g, "search", Some(case))["items"].as_array().is_none_or(Vec::is_empty), "{g}");
        }
        assert_eq!(
            step(&doc, "download-text", "search", Some("download-text"))["items"].as_array().map(Vec::len),
            Some(8)
        );
    }
}
