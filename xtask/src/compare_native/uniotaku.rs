//! UniOtaku: the model of its pages and the case table. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/Uniotaku.cs` speaks it (read as data, custom-code rule): a
//! login by form, `POST <base>account-login.php` with `username`, `password` and `manter=1`, the
//! session the `uid` and `pass` cookies it sets; every search is `GET <base>torrents_.php?
//! categoria=<n|0>&grupo=0&status=<0|1>&ordenar=0&start=0&length=100&search[value]=<%term%>&
//! search[regex]=false`, answered with the site's DataTables JSON (`{"data": [[cell, ..], ..]}`,
//! each row 8 cells: the details link's HTML, the category's image, a cell not read, seeders,
//! leechers, snatches, the size, the group's link). A torrent's file is behind its details page
//! (`torrents-details.php?id=<n>`, the link `download.php?id=<n>&name=..`). No account and no
//! public page here: the cells' markup beyond what Prowlarr's parser reads, the login's redirect
//! and the logged-out answer (a redirect to the login page) are assumed.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "uniotaku",
    implementation: "Uniotaku",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

pub(super) const USER: &str = "dredgr-user";
/// Fake, as are the session cookies; their dashes keep them from looking like secrets to the
/// pre-push check.
pub(super) const PASS: &str = "dredgr-pass-fake-0000-0015";
/// The session cookie the mock checks (`pass`); `uid` is set beside it.
const SESSION: &str = "pass=dredgr-session-fake-0001";
const SESSION2: &str = "pass=dredgr-session-fake-0002";
const UID: &str = "uid=4242; path=/";

pub(super) const LOGIN: &str = "account-login.php";
pub(super) const SEARCH: &str = "torrents_.php";

fn creds(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("username", json!(USER)), ("password", json!(PASS))];
    s.extend(extra.iter().cloned());
    s
}

/// A torrent row: its cells as the site sends them.
#[derive(Clone)]
struct R {
    id: u32,
    cells: Vec<Value>,
}

fn details(id: u32, title: &str, icons: &str) -> String {
    format!("<a href=\"torrents-details.php?id={id}\" title=\"{title}\"><b>{title}</b></a>{icons}")
}

fn cat(alt: &str) -> String {
    format!("<a href=\"torrents.php?cat=28\"><img src=\"images/categories/c.png\" alt=\"{alt}\" border=\"0\"></a>")
}

fn group(name: &str) -> String {
    if name.is_empty() { String::new() } else { format!("<a href=\"teams-view.php?id=7\">{name}</a>") }
}

const FREE: &str = " <img src=\"images/free.gif\" title=\"Free\">";
const SILVER: &str = " <img src=\"images/silverdownload.gif\" title=\"50%\">";

fn r(id: u32, alt: &str, title: &str, icons: &str, grp: &str) -> R {
    R {
        id,
        cells: vec![
            json!(details(id, title, icons)),
            json!(cat(alt)),
            json!("28/11/2026"),
            json!("12"),
            json!("3"),
            json!("40"),
            json!("1.25 GB"),
            json!(group(grp)),
        ],
    }
}

/// Rows of every category.
fn rows_full() -> Vec<R> {
    let mut v = vec![
        r(1001, "Anime", "Some Anime - 01 [1080p]", FREE, "SubGrp"),
        r(1002, "Filme", "Some Anime Film (2020) [BD 1080p]", "", ""),
        r(1003, "OVA", "Some Anime OVA [720p]", "", "SubGrp"),
        r(1004, "Mangá", "Some Manga Vol. 01-10", "", ""),
        r(1005, "Dorama", "Some Drama S01E02 [720p]", SILVER, "Fansub BR"),
        r(1006, "OST", "Some Anime OST [FLAC]", "", ""),
        r(1007, "Anime Completo", "Some Anime Season 1 [1080p]", "", "SubGrp"),
        r(1008, "Mangá Completo", "Some Manga Complete", "", ""),
        r(1009, "Dorama Completo", "Some Drama Complete", "", ""),
        r(1010, "Hentai", "Some Hentai - 01", "", ""),
        r(1011, "H Doujinshi", "Some Doujinshi", "", ""),
        r(1012, "Tokusatsu", "Some Tokusatsu - 05", FREE, ""),
        r(1013, "Live Action", "Some Live Action (2021)", "", ""),
    ];
    v[1].cells[6] = json!("4.37 GB");
    v[3].cells[5] = json!("0");
    v[5].cells[6] = json!("512.5 MB");
    v
}

fn few() -> Vec<R> {
    rows_full().into_iter().take(3).collect()
}

fn many(n: u32) -> Vec<R> {
    (0..n).map(|i| r(2000 + i, "Anime", &format!("Many Anime - {i:03} [1080p]"), "", "SubGrp")).collect()
}

fn answer(rs: &[R]) -> String {
    let data: Vec<Value> = rs.iter().map(|r| Value::Array(r.cells.clone())).collect();
    json!({"draw": 0, "recordsTotal": rs.len(), "recordsFiltered": rs.len(), "data": data}).to_string()
}

const JSON: &str = "application/json; charset=utf-8";
const HTML: &str = "text/html; charset=utf-8";

fn logged_in(content: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><title>UniOtaku</title></head><body><div class=\"menu\"><a href=\"index.php\">Home</a> <a href=\"account-logout.php\">Sair</a></div>{content}</body></html>"
    )
}

/// The login page, `error` in red above the form when set.
fn login_page(error: Option<&str>) -> String {
    let e = error.map_or(String::new(), |e| format!("<span class=\"text-red\"> {e} </span>"));
    format!(
        "<!DOCTYPE html><html><head><title>UniOtaku :: Login</title></head><body><div class=\"login-content\">{e}<form method=\"post\" action=\"account-login.php\"><input type=\"text\" name=\"username\"><input type=\"password\" name=\"password\"><input type=\"checkbox\" name=\"manter\" value=\"1\"><input type=\"submit\" value=\"Entrar\"></form></div></body></html>"
    )
}

/// A torrent's details page, its download link `link` (none when empty).
fn details_page(link: &str) -> String {
    logged_in(&format!("<h1>Torrent</h1><table><tr><td>{link}</td></tr></table>"))
}

fn download_link(id: u32) -> String {
    format!(
        "<a href=\"download.php?id={id}&amp;name=torrent{id}.torrent\"><img src=\"images/download.png\" alt=\"Download\"></a>"
    )
}

fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": SEARCH, "status": status, "content_type": content_type, "body": body, "needs_session": true})
}

/// The login route: a redirect to the home page with the session's cookies.
fn login_ok() -> Value {
    json!({"method": "POST", "path": LOGIN, "status": 302, "content_type": HTML, "headers": [["Set-Cookie", UID], ["Location", "index.php"]], "body": "", "login": true})
}

/// The login page again with the error: the answer to wrong credentials (no cookie).
fn login_wrong(error: Option<&str>) -> Value {
    json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": login_page(error)})
}

const WRONG: &str = "Usuário ou senha incorretos";

fn site_full(login: Value, cookie: &str, search: Value, rs: &[R], details: DetailsCell, file: Option<Value>) -> Value {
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
        f["query"] = json!(format!("id={id}&name=torrent{id}.torrent"));
        f["needs_session"] = json!(true);
        routes.push(f);
        let link = details.map_or_else(|| download_link(id), |d| d(id));
        routes.push(json!({"method": "GET", "path": "torrents-details.php", "query": format!("id={id}"), "status": 200, "content_type": HTML, "body": details_page(&link), "needs_session": true}));
    }
    routes.push(json!({"method": "GET", "path": LOGIN, "status": 200, "content_type": HTML, "body": login_page(None)}));
    routes.push(json!({"method": "GET", "path": "", "status": 200, "content_type": HTML, "body": logged_in("<p>Novidades</p>"), "needs_session": true}));
    routes.push(json!({"method": "GET", "path": "index.php", "status": 200, "content_type": HTML, "body": logged_in("<p>Novidades</p>"), "needs_session": true}));
    routes.push(search);
    json!({"kind": "json", "total": 0, "routes": routes,
        "session": {"cookie": cookie, "logged_out": {"status": 302, "content_type": HTML, "headers": [["Location", "account-login.php?returnto=%2F"]], "body": ""}}})
}

fn site_login(login: Value, cookie: &str) -> Value {
    site_full(login, cookie, search_route(200, JSON, &answer(&few())), &[], None, None)
}

fn site_with(search: Value) -> Value {
    site_full(login_ok(), SESSION, search, &[], None, None)
}

fn site(rs: &[R]) -> Value {
    site_full(login_ok(), SESSION, search_route(200, JSON, &answer(rs)), rs, None, None)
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
                q("keyword", "Some Anime"),
                q("q-dots", "Some.Anime.2020"),
                q("q-punct", "Some Anime (2020) [x] a_b c-d e,f g!h #1 $2 'q' \"r\" *s+ t/u ~v :w"),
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
                q("percent", "50% off"),
            ],
        ),
        plain(
            "modes-b",
            &few(),
            vec![
                search("tv-rss", &[("t", "tvsearch")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "Some Anime")]),
                search("tv-season", &[("t", "tvsearch"), ("q", "Some Anime"), ("season", "1")]),
                search("tv-ep", &[("t", "tvsearch"), ("q", "Some Anime"), ("season", "1"), ("ep", "2")]),
                search("tv-ep-only", &[("t", "tvsearch"), ("q", "Some Anime"), ("ep", "2")]),
            ],
        ),
        plain(
            "modes-b2",
            &few(),
            vec![
                search("tv-date", &[("t", "tvsearch"), ("q", "Some Anime"), ("season", "2026"), ("ep", "11/28")]),
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt0111161")]),
                search("tv-tvdb", &[("t", "tvsearch"), ("tvdbid", "81189"), ("season", "1")]),
                search("tv-season-only", &[("t", "tvsearch"), ("season", "1")]),
            ],
        ),
        plain(
            "modes-c",
            &few(),
            vec![
                search("movie-rss", &[("t", "movie")]),
                search("movie-q", &[("t", "movie"), ("q", "Some Anime Film")]),
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt0111161")]),
                search("movie-imdb-q", &[("t", "movie"), ("imdbid", "tt0111161"), ("q", "Some Anime Film")]),
                search("movie-year", &[("t", "movie"), ("q", "Some Anime Film"), ("year", "2020")]),
            ],
        ),
        plain(
            "modes-d",
            &few(),
            vec![
                search("music-rss", &[("t", "music")]),
                search("music-q", &[("t", "music"), ("q", "Some OST")]),
                search("music-artist", &[("t", "music"), ("artist", "Some Artist")]),
                search("book-rss", &[("t", "book")]),
                search("book-q", &[("t", "book"), ("q", "Some Manga")]),
                search("book-author", &[("t", "book"), ("author", "Some Author")]),
            ],
        ),
        plain(
            "cats-a",
            &rows_full(),
            vec![
                c("anime", "5070"),
                c("movies", "2000"),
                c("movies-other", "2999"),
                c("tv", "5000"),
                c("tv-other", "5050"),
                c("audio", "3000"),
            ],
        ),
        plain(
            "cats-b",
            &rows_full(),
            vec![
                c("books", "7000"),
                c("comics", "7030"),
                c("xxx", "6000"),
                c("xxx-other", "6070"),
                c("custom-anime", "100028"),
                c("custom-two", "100028,100048"),
            ],
        ),
        plain(
            "cats-c",
            &rows_full(),
            vec![
                c("custom-and-parent", "100047,2000"),
                c("custom-unknown", "100099"),
                c("unmapped", "8000"),
                c("part-mapped", "2999,9999"),
                c("anime-movies", "5070,2000"),
                search("tv-anime-q", &[("t", "tvsearch"), ("q", "Some Anime"), ("cat", "5070")]),
            ],
        ),
        plain(
            "cats-d",
            &rows_full(),
            vec![
                c("custom-ost", "100051"),
                c("custom-hentai", "100055"),
                c("movies-hd", "2040"),
                search("movie-cat", &[("t", "movie"), ("q", "Some Anime Film"), ("cat", "2000")]),
            ],
        ),
        plain(
            "paging",
            &many(120),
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
                q("keyword", "Some Anime"),
                search("movies", &[("t", "movie"), ("cat", "2000")]),
                Step::Grab { item: 1 },
            ],
        ),
        Group {
            name: "freeleech",
            settings: creds(&[("freeleechOnly", json!(true))]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                q("keyword", "Some Anime"),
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
                search("second", &[("t", "search"), ("q", "Some Anime")]),
                Step::Site {
                    site: site_full(login_ok(), SESSION2, search_route(200, JSON, &answer(&few())), &[], None, None),
                },
                search("renewed", &[("t", "search"), ("q", "Some Anime")]),
                Step::Stored,
                Step::Grab { item: 0 },
                Step::Test,
            ],
        },
        Group {
            name: "search-sets-cookies",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_with(
                        json!({"method": "GET", "path": SEARCH, "status": 200, "content_type": JSON, "headers": [["Set-Cookie", UID], ["Set-Cookie", format!("{SESSION}; path=/")]], "body": answer(&few()), "needs_session": true}),
                    ),
                },
                Step::Add { force: false },
                search("first", &[("t", "search")]),
                search("second", &[("t", "search"), ("q", "Some Anime")]),
            ],
        },
        Group {
            name: "search-sets-uid",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_with(
                        json!({"method": "GET", "path": SEARCH, "status": 200, "content_type": JSON, "headers": [["Set-Cookie", UID]], "body": answer(&few()), "needs_session": true}),
                    ),
                },
                Step::Add { force: false },
                search("first", &[("t", "search")]),
                search("second", &[("t", "search"), ("q", "Some Anime")]),
            ],
        },
        Group {
            name: "login-200",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_login(
                        json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "headers": [["Set-Cookie", UID]], "body": logged_in("<p>Bem-vindo</p>"), "login": true}),
                        SESSION,
                    ),
                },
                Step::Add { force: false },
                Step::Stored,
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "login-no-uid",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_login(
                        json!({"method": "POST", "path": LOGIN, "status": 302, "content_type": HTML, "headers": [["Location", "index.php"]], "body": "", "login": true}),
                        SESSION,
                    ),
                },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "login-uid-only",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_login(
                        json!({"method": "POST", "path": LOGIN, "status": 302, "content_type": HTML, "headers": [["Set-Cookie", UID], ["Location", "index.php"]], "body": ""}),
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
            settings: vec![("username", json!(" a&b=c d+e ")), ("password", json!("p%w&x=y ü é 日本"))],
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
                search("after", &[("t", "search"), ("q", "Some Anime")]),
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
        ("add-no-password", vec![("username", json!(USER))], false),
        ("add-blank", vec![("username", json!("  ")), ("password", json!("  "))], false),
        ("add-none-force", Vec::new(), true),
    ] {
        g.push(Group { name, settings, steps: vec![Step::Site { site: site(&few()) }, Step::Add { force }] });
    }
    let post = |status: u16, body: String, headers: Value| json!({"method": "POST", "path": LOGIN, "status": status, "content_type": HTML, "headers": headers, "body": body});
    let logins: [(&'static str, Value); 10] = [
        ("login-no-message", login_wrong(None)),
        ("login-message-tags", login_wrong(Some("<b>Conta</b> desativada até <i>2027</i>"))),
        (
            "login-red-elsewhere",
            post(200, "<html><body><span class=\"text-red\">Fora do bloco</span></body></html>".into(), json!([])),
        ),
        ("login-500", post(500, "<html>Error</html>".into(), json!([]))),
        ("login-403", post(403, "<html>Forbidden</html>".into(), json!([]))),
        ("login-429", post(429, "<html>Slow down</html>".into(), json!([]))),
        ("login-empty", post(200, String::new(), json!([]))),
        ("login-redirect-loop", post(302, String::new(), json!([["Location", "account-login.php"]]))),
        (
            "login-500-cookies",
            json!({"method": "POST", "path": LOGIN, "status": 500, "content_type": HTML, "headers": [["Set-Cookie", UID]], "body": "<html>Error</html>", "login": true}),
        ),
        (
            "login-deleted-cookies",
            post(
                302,
                String::new(),
                json!([
                    ["Set-Cookie", "uid=deleted; path=/"],
                    ["Set-Cookie", "pass=deleted; path=/"],
                    ["Location", "index.php"]
                ]),
            ),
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
    let files: [(&'static str, DetailsCell, Value); 13] = [
        ("grab-403", None, json!({"status": 403, "content_type": "text/html", "body": "<html>Forbidden</html>"})),
        ("grab-404", None, json!({"status": 404, "content_type": "text/html", "body": "<html>Not found</html>"})),
        ("grab-500", None, json!({"status": 500, "content_type": "text/html", "body": "<html>Error</html>"})),
        ("grab-html", None, json!({"status": 200, "content_type": HTML, "body": login_page(None)})),
        ("grab-bad", None, json!({"status": 200, "content_type": "application/x-bittorrent", "body": BAD_TORRENT})),
        (
            "grab-magnet",
            None,
            json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "magnet:?xt=urn:btih:0000000000000000000000000000000000000077&dn=x"]], "body": ""}),
        ),
        (
            "grab-redirect",
            None,
            json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "{BASE}files/moved.torrent"]], "body": ""}),
        ),
        (
            "grab-no-link",
            Some(|_| "<p>Sem link</p>".to_string()),
            json!({"status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}),
        ),
        (
            "grab-link-rooted",
            Some(|id| format!("<a href=\"/download.php?id={id}&amp;name=torrent{id}.torrent\">DL</a>")),
            json!({"status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}),
        ),
        (
            "grab-link-absolute",
            Some(|id| format!("<a href=\"{{BASE}}download.php?id={id}&amp;name=torrent{id}.torrent\">DL</a>")),
            json!({"status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}),
        ),
        (
            "grab-link-padded",
            Some(|id| format!("<a href=\" download.php?id={id}&amp;name=torrent{id}.torrent \">DL</a>")),
            json!({"status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}),
        ),
        (
            "grab-link-second",
            Some(|id| {
                format!("<a href=\"download.php?id={id}&amp;name=first{id}.torrent\">A</a>{}", download_link(id))
            }),
            json!({"status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}),
        ),
        (
            "grab-magnet-link",
            Some(|id| {
                format!(
                    "<a href=\"magnet:?xt=urn:btih:00000000000000000000000000000000000{id}\">M</a>{}",
                    download_link(id)
                )
            }),
            json!({"status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}),
        ),
    ];
    for (name, details, route) in files {
        let mut s =
            site_full(login_ok(), SESSION, search_route(200, JSON, &answer(&few())), &few(), details, Some(route));
        if name == "grab-redirect" {
            s["routes"].as_array_mut().expect("routes").insert(0, json!({"path": "files/moved.torrent", "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
        }
        if name == "grab-link-second" {
            s["routes"].as_array_mut().expect("routes").insert(0, json!({"method": "GET", "path": "download.php", "query": "id=1001&name=first1001.torrent", "status": 200, "content_type": "application/x-bittorrent", "body": BAD_TORRENT, "needs_session": true}));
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
    for (name, page) in [
        ("grab-details-404", json!({"status": 404, "content_type": HTML, "body": "<html>Not found</html>"})),
        ("grab-details-500", json!({"status": 500, "content_type": HTML, "body": "<html>Error</html>"})),
        (
            "grab-details-redirect",
            json!({"status": 302, "content_type": HTML, "headers": [["Location", "account-login.php?returnto=%2F"]], "body": ""}),
        ),
    ] {
        let mut s = site(&few());
        let routes = s["routes"].as_array_mut().expect("routes");
        let mut p = page;
        p["method"] = json!("GET");
        p["path"] = json!("torrents-details.php");
        routes.insert(0, p);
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
    let rows_json = answer(&few());
    let failing: Vec<(&'static str, Value)> = vec![
        ("e400", search_route(400, JSON, &rows_json)),
        ("e403", search_route(403, HTML, "<html>Forbidden</html>")),
        ("e404", search_route(404, JSON, &rows_json)),
        ("e429", search_route(429, HTML, "<html>Slow down</html>")),
        ("e500", search_route(500, HTML, "<html>Server Error</html>")),
        ("e500-rows", search_route(500, JSON, &rows_json)),
        ("e503", search_route(503, HTML, "<html>Down</html>")),
        ("redirect-login", redirect("account-login.php?returnto=%2F")),
        ("redirect-other", redirect("index.php")),
        (
            "refresh-login",
            json!({"method": "GET", "path": SEARCH, "status": 200, "content_type": HTML, "headers": [["Refresh", "0; url=account-login.php"]], "body": "", "needs_session": true}),
        ),
        ("logged-out", search_route(200, HTML, &login_page(None))),
        ("maintenance", search_route(200, HTML, "<html>Site em manutenção</html>")),
        ("empty-body", search_route(200, JSON, "")),
        ("data-empty", search_route(200, JSON, r#"{"draw":0,"recordsTotal":0,"recordsFiltered":0,"data":[]}"#)),
        ("data-null", search_route(200, JSON, r#"{"draw":0,"data":null}"#)),
        ("data-missing", search_route(200, JSON, r#"{"draw":0,"recordsTotal":0}"#)),
        ("data-object", search_route(200, JSON, r#"{"data":{"a":1}}"#)),
        ("data-text", search_route(200, JSON, r#"{"data":"none"}"#)),
        ("error-json", search_route(200, JSON, r#"{"error":"Você precisa estar logado"}"#)),
        ("list", search_route(200, JSON, "[]")),
        ("null", search_route(200, JSON, "null")),
        ("bom", search_route(200, JSON, &format!("\u{feff}{rows_json}"))),
        ("comment", search_route(200, JSON, &format!("/* rows */ {rows_json}"))),
        ("trailing-comma", search_route(200, JSON, &format!("{},}}", &rows_json[..rows_json.len() - 1]))),
        ("data-twice", search_route(200, JSON, &format!("{{\"data\":[],{}", &rows_json[1..]))),
        ("no-type", search_route(200, "", &rows_json)),
        ("html-type", search_route(200, HTML, &rows_json)),
        (
            "cloudflare",
            json!({"method": "GET", "path": SEARCH, "status": 503, "content_type": HTML, "headers": [["Server", "cloudflare"]], "body": "<html><head><title>Just a moment...</title></head><body>Checking your browser</body></html>"}),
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
                search("keyword", &[("t", "search"), ("q", "Some Anime")]),
                Step::Site { site: site(&few()) },
                search("after", &[("t", "search"), ("q", "Some Anime")]),
            ],
        });
    }
    // A group each: Prowlarr backs an indexer off after a failure.
    let variants: Vec<Variant> = vec![
        ("details-none", |r| r.cells[0] = json!("<b>No Link</b>")),
        ("details-rooted", |r| {
            r.cells[0] = json!(format!("<a href=\"/torrents-details.php?id={}\">Rooted Link</a>", r.id))
        }),
        ("details-absolute", |r| {
            r.cells[0] = json!(format!(
                "<a href=\"https://tracker.uniotaku.com/torrents-details.php?id={}\">Absolute Link</a>",
                r.id
            ))
        }),
        ("details-entities", |r| {
            r.cells[0] = json!(format!("<a href=\"torrents-details.php?id={}&amp;hit=1\">Hit Link</a>", r.id))
        }),
        ("details-second-link", |r| {
            r.cells[0] = json!(format!(
                "<a href=\"torrents.php?cat=28\">Cat</a> <a href=\"torrents-details.php?id={}\">Second Link</a>",
                r.id
            ))
        }),
        ("details-two-links", |r| {
            r.cells[0] = json!(format!(
                "<a href=\"torrents-details.php?id={}\">First</a><a href=\"torrents-details.php?id=9{}\">Second</a>",
                r.id, r.id
            ))
        }),
        ("details-no-id", |r| r.cells[0] = json!("<a href=\"torrents-details.php?id=\">No Id</a>")),
        ("details-upper", |r| {
            r.cells[0] = json!(format!("<a href=\"TORRENTS-DETAILS.PHP?id={}\">Upper Link</a>", r.id))
        }),
        ("title-blank", |r| r.cells[0] = json!(format!("<a href=\"torrents-details.php?id={}\">   </a>", r.id))),
        ("title-nested", |r| {
            r.cells[0] =
                json!(format!("<a href=\"torrents-details.php?id={}\"><b>Some</b> <i>Nested</i>  Title </a>", r.id))
        }),
        ("title-entities", |r| {
            r.cells[0] = json!(details(r.id, "Rock &amp; Roll &quot;Live&quot; &#8217;n &lt;x&gt;", ""))
        }),
        ("title-spaces", |r| r.cells[0] = json!(details(r.id, "  Padded  Title  ", ""))),
        ("title-newline", |r| {
            r.cells[0] = json!(format!("<a href=\"torrents-details.php?id={}\">Line\n\tBreak</a>", r.id))
        }),
        ("title-brackets", |r| {
            r.cells[0] = json!(details(r.id, "[Grp] Título com acentuação - 01 (1080p) [ABCD1234]", ""))
        }),
        ("group-none", |r| r.cells[7] = json!("")),
        ("group-blank", |r| r.cells[7] = json!("<a href=\"teams-view.php?id=7\">  </a>")),
        ("group-padded", |r| r.cells[7] = json!("<a href=\"teams-view.php?id=7\">  Padded Grp </a>")),
        ("group-text-only", |r| r.cells[7] = json!("SubGrp")),
        ("group-two", |r| {
            r.cells[7] = json!("<a href=\"teams-view.php?id=7\">One</a> <a href=\"teams-view.php?id=8\">Two</a>")
        }),
        ("group-entities", |r| r.cells[7] = json!("<a href=\"teams-view.php?id=7\">A &amp; B</a>")),
        ("group-null", |r| r.cells[7] = Value::Null),
        ("group-number", |r| r.cells[7] = json!(7)),
        ("group-missing", |r| r.cells.truncate(7)),
        ("no-title-group", |r| r.cells[0] = json!("<b>No Link</b>")),
        ("cat-none", |r| r.cells[1] = json!("")),
        ("cat-no-alt", |r| r.cells[1] = json!("<img src=\"images/categories/c.png\">")),
        ("cat-blank-alt", |r| r.cells[1] = json!(cat("  "))),
        ("cat-upper", |r| r.cells[1] = json!(cat("ANIME COMPLETO"))),
        ("cat-lower", |r| r.cells[1] = json!(cat("mangá"))),
        ("cat-unaccented", |r| r.cells[1] = json!(cat("Manga"))),
        ("cat-padded", |r| r.cells[1] = json!(cat("  OST  "))),
        ("cat-unknown", |r| r.cells[1] = json!(cat("Música"))),
        ("cat-two-imgs", |r| r.cells[1] = json!(format!("{}{}", cat("OST"), cat("Hentai")))),
        ("cat-entity", |r| r.cells[1] = json!(cat("Mang&aacute;"))),
        ("cat-null", |r| r.cells[1] = Value::Null),
        ("cat-text", |r| r.cells[1] = json!("Anime")),
        ("free-and-silver", |r| r.cells[0] = json!(details(r.id, "Both Icons", &format!("{SILVER}{FREE}")))),
        ("silver", |r| r.cells[0] = json!(details(r.id, "Silver Only", SILVER))),
        ("free-elsewhere", |r| r.cells[7] = json!(format!("{}{FREE}", group("SubGrp")))),
        ("free-path", |r| r.cells[0] = json!(details(r.id, "Free Path", " <img src=\"/static/images/free.gif?v=2\">"))),
        ("free-upper", |r| r.cells[0] = json!(details(r.id, "Free Upper", " <img src=\"images/FREE.GIF\">"))),
        ("seeders-number", |r| r.cells[3] = json!(12)),
        ("seeders-text", |r| r.cells[3] = json!("-")),
        ("seeders-blank", |r| r.cells[3] = json!("")),
        ("seeders-null", |r| r.cells[3] = Value::Null),
        ("seeders-float", |r| r.cells[3] = json!("12.0")),
        ("seeders-float-number", |r| r.cells[3] = json!(12.5)),
        ("seeders-big", |r| r.cells[3] = json!("3000000000")),
        ("seeders-neg", |r| r.cells[3] = json!("-3")),
        ("seeders-padded", |r| r.cells[3] = json!(" 12 ")),
        ("seeders-commas", |r| r.cells[3] = json!("1,234")),
        ("seeders-html", |r| r.cells[3] = json!("<font color=\"green\">12</font>")),
        ("seeders-bool", |r| r.cells[3] = json!(true)),
        ("leechers-null", |r| r.cells[4] = Value::Null),
        ("leechers-text", |r| r.cells[4] = json!("n/a")),
        ("counts-sum-big", |r| {
            r.cells[3] = json!("2000000000");
            r.cells[4] = json!("2000000000");
        }),
        ("grabs-null", |r| r.cells[5] = Value::Null),
        ("grabs-text", |r| r.cells[5] = json!("nunca")),
        ("grabs-number", |r| r.cells[5] = json!(40)),
        ("size-mib", |r| r.cells[6] = json!("1,234.56 MiB")),
        ("size-comma-decimal", |r| r.cells[6] = json!("1,5 GB")),
        ("size-tb", |r| r.cells[6] = json!("1.5 TB")),
        ("size-kb", |r| r.cells[6] = json!("980 KB")),
        ("size-bytes", |r| r.cells[6] = json!("512 bytes")),
        ("size-no-unit", |r| r.cells[6] = json!("123456")),
        ("size-text", |r| r.cells[6] = json!("desconhecido")),
        ("size-blank", |r| r.cells[6] = json!("")),
        ("size-null", |r| r.cells[6] = Value::Null),
        ("size-number", |r| r.cells[6] = json!(1_234_567)),
        ("size-html", |r| r.cells[6] = json!("<span>1.25 GB</span>")),
        ("cells-seven", |r| r.cells.truncate(7)),
        ("cells-six", |r| r.cells.truncate(6)),
        ("cells-three", |r| r.cells.truncate(3)),
        ("cells-two", |r| r.cells.truncate(2)),
        ("cells-extra", |r| r.cells.push(json!("<a href=\"x\">extra</a>"))),
        ("details-null", |r| r.cells[0] = Value::Null),
        ("details-number", |r| r.cells[0] = json!(1001)),
    ];
    for (name, change) in variants {
        let mut rs = rows_full();
        change(&mut rs[0]);
        g.push(variant_group(name, site(&rs)));
    }
    let full = rows_full();
    let data = |rows: Vec<Value>| json!({"draw": 0, "data": rows}).to_string();
    let cells = |rs: &[R]| rs.iter().map(|r| Value::Array(r.cells.clone())).collect::<Vec<_>>();
    // Prowlarr links rows without a details link to the site's address and keeps one of them.
    let no_link = |id: u32| {
        let mut row = r(id, "Anime", "x", "", "Grp");
        row.cells[0] = json!(format!("<a href=\"x.php?id={id}\">No Link {id}</a>"));
        Value::Array(row.cells)
    };
    let shapes: Vec<(&'static str, String)> = vec![
        ("row-twice", data([cells(&full), cells(&full[..1])].concat())),
        (
            "row-same-link",
            data(
                [
                    cells(&full[..2]),
                    vec![Value::Array(r(1001, "OST", "Same Link Other Name", "", "").cells)],
                    cells(&full[2..]),
                ]
                .concat(),
            ),
        ),
        ("row-null", data([vec![Value::Null], cells(&full)].concat())),
        ("row-object", data([vec![json!({"0": details(9, "Object Row", "")})], cells(&full)].concat())),
        ("row-text", data([vec![json!("row")], cells(&full)].concat())),
        ("row-empty", data([vec![json!([])], cells(&full)].concat())),
        ("two-no-link", data([vec![no_link(8), no_link(9)], cells(&full)].concat())),
    ];
    for (name, body) in shapes {
        g.push(variant_group(name, site_full(login_ok(), SESSION, search_route(200, JSON, &body), &full, None, None)));
    }
    g
}

/// A details page's download cell, by the torrent's id (none: the plain link).
type DetailsCell = Option<fn(u32) -> String>;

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
    let q = |case: &'static str| search(case, &[("t", "search"), ("q", "Some Anime")]);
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
        // The login refused at the first search after the add (Prowlarr keeps not the add's
        // session and logs in again only then: EXPLAINED `uniotaku-session-ended`).
        Group {
            name: "c-login-wrong",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site_login(login_wrong(Some(WRONG)), SESSION2) },
                q("limited"),
                q("held"),
                Step::Caps,
                Step::Site { site: site(&few()) },
                Step::Past,
                q("after"),
            ],
        },
        group("c-not-json", site_with(search_route(200, HTML, "<html>Site em manutenção</html>"))),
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
            "the model changed: `cargo xt compare native uniotaku`"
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

    /// Prowlarr's session: a search without the cookies
    /// follows its redirect to the login page, posts the form (not followed) and asks once
    /// more; the session then kept, the add's not; a session the site ended is never renewed
    /// (EXPLAINED `uniotaku-session-ended`); a show's episode not sent.
    #[test]
    fn uniotaku_logs_in_as_observed() {
        let doc = golden(Phase::Cases);
        let s = |term: &str, status: u16| {
            format!(
                "GET /torrents_.php?categoria=0&grupo=0&status=0&ordenar=0&start=0&length=100&search[value]={term}&search[regex]=false {status}"
            )
        };
        let first = step(&doc, "login", "search", Some("first"));
        assert_eq!(
            asked(first),
            [
                s("", 302),
                "GET /account-login.php?returnto=%2F 200".into(),
                "POST /account-login.php 302".into(),
                s("", 200)
            ]
        );
        assert_eq!(
            first["upstream"][2]["body"].as_str(),
            Some(format!("username={USER}&password={PASS}&manter=1").as_str())
        );
        assert_eq!(asked(step(&doc, "login", "search", Some("second"))), [s("%25Some%25Anime%25", 200)]);
        let renewed = step(&doc, "login", "search", Some("renewed"));
        assert_eq!(
            (renewed["status"].as_u64(), asked(renewed)),
            (Some(429), vec![s("%25Some%25Anime%25", 302), "GET /account-login.php?returnto=%2F 200".into()])
        );
        assert_eq!(asked(step(&doc, "modes-b", "search", Some("tv-ep")))[0], s("%25Some%25Anime%25", 200));
        assert_eq!(step(&doc, "login-500-cookies", "add", None)["status"], 400);
    }

    /// What Prowlarr answers for rows dredgr leaves out (the declared differences' evidence): a
    /// row without a details link is a release titled by its group, linked to the site's
    /// address; a missing cell or an unreadable count fails the search; the details page's
    /// failure does not back the indexer off, the file's does.
    #[test]
    fn uniotaku_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let search = |g: &str| step(&doc, g, "search", Some(g));
        let none = &search("details-none")["items"][0];
        assert_eq!(
            (none["title"].as_str(), none["guid"].as_str().map(|g| g.ends_with(":18100/"))),
            (Some(" [SubGrp]"), Some(true))
        );
        for g in ["cells-seven", "seeders-text", "row-null"] {
            assert_eq!(search(g)["status"], 429, "{g}");
        }
        assert_eq!(step(&doc, "grab-details-404", "search", Some("after"))["status"], 200);
        assert_eq!(step(&doc, "grab-403", "search", Some("after"))["status"], 429);
    }
}
