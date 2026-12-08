//! NorBits: the model of its pages and the case table. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/NorBits.cs` speaks it (read as data, custom-code rule): a
//! login in three requests, `GET <base>` (its cookies kept), `GET <base>login.php` (the site's
//! checks want the visit) and `POST <base>takelogin.php` with `username`, `password`, `code` (the
//! 2FA code), `logout=no` and `returnto=/`, redirects followed; logged in when the form's answer
//! sets a `uid` cookie. Every search is `GET <base>browse.php?search=<term>&incldead=1&fullsearch=
//! <0|1>&scenerelease=0` (an IMDb id `imdbsearch=<tt..>` instead), `&FL=1` for free leech only,
//! `&main_cat[]=<id>` for each site category asked, the brackets as they are; a page without
//! `logout.php` means the session ended (log in, ask once more). Rows: `#torrentTable > tbody >
//! tr` but the first, cells by position: the category link (`browse.php?main_cat[]=<id>`), the
//! name cell (the details link's `title`, the download link, `span.genres`, an IMDb link, a
//! free-leech image's `title`), files, comments, the date (`yyyy-MM-ddHH:mm:ss` as its text runs
//! together), time to live, size, snatches (the cell's first node), seeders and leechers. No
//! account and no public page here: the markup beyond what Prowlarr's parser reads is assumed.
//!
//! The credentials, cookies and passkeys are fake; their dashes keep them from looking like
//! secrets to the pre-push check.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "norbits",
    implementation: "NorBits",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

pub(super) const USER: &str = "dredgr-user";
pub(super) const PASS: &str = "dredgr-pass-fake-0000-0012";
const SESSION: &str = "uid=dredgr-uid-fake-0001";
const SESSION2: &str = "uid=dredgr-uid-fake-0002";
const LANDING_COOKIE: &str = "PHPSESSID=dredgr-php-fake-0001; path=/";
const PASS_COOKIE: &str = "pass=dredgr-pass-cookie-fake-01; path=/";
const PASSKEY: &str = "dredgr-passkey-fake-0001";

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
    /// The second cell's inside (the details and download links, genres, IMDb, free leech).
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
    format!(
        "<a href=\"browse.php?main_cat[]={cat}\"><img src=\"/pic/kategorier/{cat}.png\" alt=\"cat\" border=\"0\"></a>"
    )
}

fn download_link(id: u32) -> String {
    format!(
        "<a href=\"download.php?id={id}&amp;passkey={PASSKEY}\"><img src=\"/pic/download.png\" alt=\"Last ned\" border=\"0\"></a>"
    )
}

fn details_link(id: u32, shown: &str, title: &str) -> String {
    format!("<a href=\"details.php?id={id}\" title=\"{title}\"><b>{shown}</b></a>")
}

const GENRES: &str = "<span class=\"genres\">(Drama | Action)</span>";

fn imdb_link(id: &str) -> String {
    format!(
        "<a href=\"https://www.imdb.com/title/{id}/\" target=\"_blank\"><img src=\"/pic/imdb.png\" alt=\"IMDb\"></a>"
    )
}

fn fl(title: &str) -> String {
    format!("<img src=\"/pic/freeleech.png\" title=\"{title}\" alt=\"FL\">")
}

/// The name cell: details link, download link, `extra` (genres, IMDb, free leech) after a break.
fn name(id: u32, title: &str, extra: &str) -> String {
    format!("{} {}<br>{extra}", details_link(id, title, title), download_link(id))
}

fn r(id: u32, cat: &str, title: &str, date: &'static str) -> R {
    R {
        id,
        cat: cat_link(cat),
        name: name(id, title, ""),
        files: "<a href=\"filelist.php?id=1\">3</a>",
        date,
        size: "8.74<br>GB",
        grabs: "40<br>ganger",
        seeders: "<b><a href=\"peerlist.php?id=1#seeders\">12</a></b>",
        leechers: "<a href=\"peerlist.php?id=1#leechers\">3</a>",
    }
}

/// Rows of every kind: films, TV, music, games, books, free leech of three kinds, genres, IMDb.
fn rows_full() -> Vec<R> {
    let mut v = vec![
        r(1001, "1", "Some Film 2020 2160p UHD BluRay HEVC DTS-HD MA 7.1-GRP", "2026-11-21<br>18:45:00"),
        r(1002, "1", "Some Film 2020 1080p BluRay DTS x264-GRP", "2026-11-20<br>07:05:09"),
        r(1003, "2", "Some Show S01E02 1080p WEB-DL DD5.1 H.264-GRP", "2026-11-19<br>23:59:59"),
        r(1004, "2", "Some Show S01 NORDiC 2160p WEB-DL DDP5.1 HEVC-GRP", "2026-10-01<br>00:00:00"),
        r(1005, "5", "Some Artist - Some Album 2020 FLAC", "2025-01-15<br>12:30:00"),
        r(1006, "4", "Some Game v1.0-GRP", "2024-12-31<br>09:00:00"),
        r(1007, "7", "Some Author - Some Audiobook NORWEGIAN MP3", "2023-02-02<br>02:02:02"),
        r(1008, "40", "Some Podcast E100 2022", "2022-03-10<br>10:10:10"),
    ];
    v[0].name = name(
        1001,
        "Some Film 2020 2160p UHD BluRay HEVC DTS-HD MA 7.1-GRP",
        &format!("{GENRES} {} {}", imdb_link("tt0111161"), fl("100% freeleech")),
    );
    v[1].name = name(
        1002,
        "Some Film 2020 1080p BluRay DTS x264-GRP",
        &format!("{} {}", imdb_link("tt0111161"), fl("Halfleech")),
    );
    v[2].name = name(
        1003,
        "Some Show S01E02 1080p WEB-DL DD5.1 H.264-GRP",
        &format!("<span class=\"genres\">(Komedie)</span> {}", fl("90% Freeleech")),
    );
    v[3].grabs = "0<br>ganger";
    v[5].size = "512.5<br>MB";
    v[6].files = "<a href=\"filelist.php?id=1\">1,024</a>";
    v
}

fn few() -> Vec<R> {
    rows_full().into_iter().take(3).collect()
}

fn many(n: u32) -> Vec<R> {
    (0..n).map(|i| r(2000 + i, "1", "Many Film 2020 1080p BluRay x264-GRP", "2026-11-18<br>12:00:00")).collect()
}

fn row(r: &R) -> String {
    let mut s = String::from("<tr>");
    s += &format!("<td class=\"rowfollow\" align=\"center\" style=\"padding: 0px\">{}</td>", r.cat);
    s += &format!("<td class=\"rowfollow\" align=\"left\">{}</td>", r.name);
    s += &format!("<td class=\"rowfollow\" align=\"right\">{}</td>", r.files);
    s +=
        &format!("<td class=\"rowfollow\" align=\"right\"><a href=\"details.php?id={}&amp;tocomm=1\">0</a></td>", r.id);
    s += &format!("<td class=\"rowfollow\" align=\"center\"><nobr>{}</nobr></td>", r.date);
    s += "<td class=\"rowfollow\" align=\"center\">5<br>dager</td>";
    s += &format!("<td class=\"rowfollow\" align=\"center\">{}</td>", r.size);
    s += &format!("<td class=\"rowfollow\" align=\"center\">{}</td>", r.grabs);
    s += &format!("<td class=\"rowfollow\" align=\"right\">{}</td>", r.seeders);
    s += &format!("<td class=\"rowfollow\" align=\"right\">{}</td>", r.leechers);
    s += "<td class=\"rowfollow\" align=\"center\"><a href=\"userdetails.php?id=5\"><b>uploader</b></a></td>";
    s + "</tr>"
}

/// The header row (the first of the table's rows, passed over).
const HEADER: &str = "<tr><td class=\"colhead\" align=\"center\">Type</td><td class=\"colhead\" align=\"left\">Navn</td><td class=\"colhead\">Filer</td><td class=\"colhead\">K</td><td class=\"colhead\">Lagt til</td><td class=\"colhead\">TTL</td><td class=\"colhead\">Størrelse</td><td class=\"colhead\">Snatched</td><td class=\"colhead\">S</td><td class=\"colhead\">L</td><td class=\"colhead\">Opplaster</td></tr>";

fn rows(rs: &[R]) -> String {
    rs.iter().map(row).collect()
}

/// A logged-in page (the menu's `logout.php`), `content` below it.
fn logged_in(content: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><title>NorBits :: Browse</title></head><body><div id=\"menu\"><a href=\"index.php\">Hjem</a> <a href=\"browse.php\">Torrents</a> <a href=\"userdetails.php?id=5\">Profil</a> <a href=\"logout.php\">Logg ut</a></div><form method=\"get\" action=\"browse.php\"><input type=\"text\" name=\"search\"></form>{content}</body></html>"
    )
}

fn table(body: &str) -> String {
    format!(
        "<table id=\"torrentTable\" border=\"1\" cellspacing=\"0\" cellpadding=\"5\"><tbody>{HEADER}{body}</tbody></table>"
    )
}

fn page(rs: &[R]) -> String {
    logged_in(&table(&rows(rs)))
}

const HTML: &str = "text/html; charset=utf-8";

fn login_page(error: Option<&str>) -> String {
    let e = error.map_or(String::new(), |e| {
        format!(
            "<table class=\"main\"><tr><td class=\"embedded\"><h2>Innlogging feilet!</h2>\n<p>{e}</p></td></tr></table>"
        )
    });
    format!(
        "<!DOCTYPE html><html><head><title>NorBits :: Logg inn</title></head><body>{e}<form method=\"post\" action=\"takelogin.php\"><input type=\"text\" name=\"username\"><input type=\"password\" name=\"password\"><input type=\"text\" name=\"code\"><input type=\"hidden\" name=\"logout\" value=\"no\"><input type=\"hidden\" name=\"returnto\" value=\"/\"><input type=\"submit\" value=\"Logg inn\"></form></body></html>"
    )
}

fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": SEARCH, "status": status, "content_type": content_type, "body": body, "needs_session": true})
}

fn login_ok() -> Value {
    json!({"method": "POST", "path": LOGIN, "status": 302, "content_type": HTML, "headers": [["Location", "index.php"], ["Set-Cookie", PASS_COOKIE]], "body": "", "login": true})
}

/// The login page again with the error: the answer to wrong credentials (no cookie).
fn login_wrong() -> Value {
    json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": login_page(Some("Feil brukernavn eller passord"))})
}

fn landing() -> Value {
    json!({"method": "GET", "path": "", "status": 200, "content_type": HTML, "headers": [["Set-Cookie", LANDING_COOKIE]], "body": "<!DOCTYPE html><html><body><a href=\"login.php\">Logg inn</a></body></html>"})
}

fn site_full(landing: Value, login: Value, cookie: &str, search: Value, rs: &[R], file: Option<Value>) -> Value {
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
        f["query"] = json!(format!("id={id}&passkey={PASSKEY}"));
        f["needs_session"] = json!(true);
        routes.push(f);
    }
    routes.push(
        json!({"method": "GET", "path": "login.php", "status": 200, "content_type": HTML, "body": login_page(None)}),
    );
    routes.push(landing);
    routes.push(json!({"method": "GET", "path": "index.php", "status": 200, "content_type": HTML, "body": logged_in("<p>Nyheter</p>"), "needs_session": true}));
    routes.push(search);
    json!({"kind": "json", "total": 0, "routes": routes,
        "session": {"cookie": cookie, "logged_out": {"status": 200, "content_type": HTML, "body": login_page(None)}}})
}

fn site_login(login: Value, cookie: &str) -> Value {
    site_full(landing(), login, cookie, search_route(200, HTML, &page(&few())), &[], None)
}

fn site_with(search: Value) -> Value {
    site_full(landing(), login_ok(), SESSION, search, &[], None)
}

fn site(rs: &[R]) -> Value {
    site_full(landing(), login_ok(), SESSION, search_route(200, HTML, &page(rs)), rs, None)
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
                q("q-special", "Café & co +1 a’b–c 100% 日本 æøå ÆØÅ"),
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
                search("movie-imdb-long", &[("t", "movie"), ("imdbid", "tt123456789")]),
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
                search("movies-hd", &[("t", "search"), ("cat", "2040")]),
                search("tv", &[("t", "search"), ("cat", "5000")]),
                search("tv-hd", &[("t", "tvsearch"), ("q", "Some Show"), ("cat", "5040")]),
                search("tv-and-movies", &[("t", "search"), ("cat", "5000,2000")]),
                search("audio", &[("t", "search"), ("cat", "3000")]),
                search("audiobook", &[("t", "search"), ("cat", "3030")]),
            ],
        },
        Group {
            name: "cats-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows_full()) },
                Step::Add { force: false },
                search("pc", &[("t", "search"), ("cat", "4000")]),
                search("console", &[("t", "search"), ("cat", "1000")]),
                search("books", &[("t", "search"), ("cat", "7000")]),
                search("custom", &[("t", "search"), ("cat", "102084")]),
                search("custom-two", &[("t", "search"), ("cat", "102084,156273")]),
                search("custom-unknown", &[("t", "search"), ("cat", "100099")]),
                search("unmapped", &[("t", "search"), ("cat", "6000")]),
                search("part-mapped", &[("t", "search"), ("cat", "3050,6000")]),
                search("movie-cat", &[("t", "movie"), ("q", "Some Film"), ("cat", "2030")]),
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
                Step::Grab { item: 1 },
            ],
        },
        Group {
            name: "full-search",
            settings: creds(&[("useFullSearch", json!(true))]),
            steps: vec![
                Step::Site { site: site(&rows_full()) },
                Step::Add { force: false },
                q("keyword", "Some Film"),
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "freeleech",
            settings: creds(&[("freeLeechOnly", json!(true))]),
            steps: vec![
                Step::Site { site: site(&rows_full()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("movies", &[("t", "search"), ("cat", "2000")]),
            ],
        },
        Group {
            name: "two-factor",
            settings: creds(&[("twoFactorAuthCode", json!("123456"))]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Stored,
                search("rss", &[("t", "search")]),
                Step::Site { site: site_login(login_ok(), SESSION2) },
                search("renewed", &[("t", "search"), ("q", "Some Film")]),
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
                Step::Site { site: site_login(login_ok(), SESSION2) },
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
                        json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": logged_in("<p>Velkommen</p>"), "login": true}),
                        SESSION,
                    ),
                },
                Step::Add { force: false },
                Step::Stored,
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "login-cookie-after",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: {
                        let mut s = site_login(
                            json!({"method": "POST", "path": LOGIN, "status": 302, "content_type": HTML, "headers": [["Location", "welcome.php"]], "body": ""}),
                            SESSION,
                        );
                        s["routes"].as_array_mut().expect("routes").insert(0, json!({"method": "GET", "path": "welcome.php", "status": 200, "content_type": HTML, "body": logged_in("<p>Velkommen</p>"), "login": true}));
                        s
                    },
                },
                Step::Add { force: false },
                Step::ForceIfRefused,
                Step::Stored,
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "login-no-uid",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_full(
                        landing(),
                        json!({"method": "POST", "path": LOGIN, "status": 302, "content_type": HTML, "headers": [["Location", "index.php"]], "body": "", "login": true}),
                        "sid=dredgr-sid-fake-0001",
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
            name: "login-uid-elsewhere",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: {
                        let mut s = site_login(login_wrong(), SESSION);
                        let routes = s["routes"].as_array_mut().expect("routes");
                        routes.insert(0, json!({"method": "GET", "path": "login.php", "status": 200, "content_type": HTML, "body": login_page(None), "login": true}));
                        s
                    },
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
                ("password", json!("p%w&x=y ü é ø 日本😀")),
                ("twoFactorAuthCode", json!(" 12 34 ")),
            ],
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
    let logins: [(&'static str, Value); 7] = [
        ("login-500", post(500, "<html>Error</html>".into(), json!([]))),
        ("login-403", post(403, "<html>Forbidden</html>".into(), json!([]))),
        ("login-429", post(429, "<html>Slow down</html>".into(), json!([]))),
        (
            "login-500-cookie",
            json!({"method": "POST", "path": LOGIN, "status": 500, "content_type": HTML, "body": "<html>Error</html>", "login": true}),
        ),
        ("login-empty", post(200, String::new(), json!([]))),
        ("login-redirect-login", post(302, String::new(), json!([["Location", "login.php"]]))),
        ("login-logout-link", post(200, logged_in("<p>Velkommen</p>"), json!([]))),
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
    let get = |path: &str, status: u16, headers: Value| json!({"method": "GET", "path": path, "status": status, "content_type": HTML, "headers": headers, "body": "<html>Not now</html>"});
    let before: [(&'static str, Value); 6] = [
        ("landing-500", get("", 500, json!([]))),
        ("landing-404", get("", 404, json!([]))),
        ("landing-redirect", get("", 302, json!([["Location", "login.php"], ["Set-Cookie", LANDING_COOKIE]]))),
        ("login-page-500", get("login.php", 500, json!([]))),
        ("login-page-404", get("login.php", 404, json!([]))),
        ("login-page-cookie", get("login.php", 200, json!([["Set-Cookie", "csrf=dredgr-csrf-fake-0001; path=/"]]))),
    ];
    for (name, route) in before {
        let mut s = site(&few());
        s["routes"].as_array_mut().expect("routes").insert(0, route);
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: s },
                Step::Add { force: false },
                Step::ForceIfRefused,
                Step::Stored,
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
        let mut s =
            site_full(landing(), login_ok(), SESSION, search_route(200, HTML, &page(&few())), &few(), Some(route));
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
    let failing: [(&'static str, Value); 21] = [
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
        ("no-table", search_route(200, HTML, &logged_in("<p>Ingen torrents funnet!</p>"))),
        ("header-only", search_route(200, HTML, &logged_in(&table("")))),
        ("rows-no-logout", search_route(200, HTML, &format!("<html><body>{}</body></html>", table(&rows(&few()))))),
        ("empty-body", search_route(200, HTML, "")),
        ("json", search_route(200, "application/json", r#"{"status":"failure","error":"bad credentials"}"#)),
        ("no-type", search_route(200, "", &page(&few()))),
        ("logout-in-comment", search_route(200, HTML, "<html><body><!-- logout.php --><p>Down</p></body></html>")),
        (
            "utf8",
            search_route(
                200,
                HTML,
                &page(&[r(3002, "1", "Blåbærsyltetøy Café \u{65e5}\u{672c} 2020 1080p", "2026-11-18<br>12:00:00")]),
            ),
        ),
        (
            "latin1-type",
            search_route(
                200,
                "text/html; charset=iso-8859-1",
                &page(&[r(3003, "1", "Ærlig Øl Å 2020 1080p", "2026-11-18<br>12:00:00")]),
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
        ("cat-text-only", |r| r.cat = "Filmer".into()),
        ("cat-unknown", |r| r.cat = cat_link("99")),
        ("cat-text", |r| r.cat = cat_link("abc")),
        ("cat-sub-after", |r| r.cat = "<a href=\"browse.php?main_cat[]=2&amp;sub2_cat[]=19\">x</a>".into()),
        ("cat-sub-before", |r| r.cat = "<a href=\"browse.php?sub2_cat[]=19&amp;main_cat[]=2\">x</a>".into()),
        ("cat-two-mains", |r| r.cat = "<a href=\"browse.php?main_cat[]=2&amp;main_cat[]=1\">x</a>".into()),
        ("cat-encoded", |r| r.cat = "<a href=\"browse.php?main_cat%5B%5D=2\">x</a>".into()),
        ("cat-upper", |r| r.cat = "<a href=\"browse.php?MAIN_CAT[]=2\">x</a>".into()),
        ("cat-rooted", |r| r.cat = "<a href=\"/browse.php?main_cat[]=2\">x</a>".into()),
        ("cat-absolute", |r| r.cat = "<a href=\"https://norbits.net/browse.php?main_cat[]=2\">x</a>".into()),
        ("cat-fragment", |r| r.cat = "<a href=\"browse.php?main_cat[]=2#top\">x</a>".into()),
        ("cat-second-link", |r| r.cat = format!("<a href=\"index.php\">x</a>{}", cat_link("2"))),
        ("title-none", |r| {
            r.name =
                format!("<a href=\"details.php?id={}\"><b>No Title Attr 2020</b></a> {}", r.id, download_link(r.id))
        }),
        ("title-blank", |r| titled(r, "   ")),
        ("title-spaces", |r| titled(r, "  Padded  Title  ")),
        ("title-nbsp", |r| titled(r, "\u{a0}Nbsp Title 2020\u{a0}")),
        ("title-entities", |r| titled(r, "Rock &amp; Roll &quot;Live&quot; ’n 2020")),
        ("title-norwegian", |r| titled(r, "Blåbær Ærlig Øya 2020 NORDiC 1080p")),
        ("details-none", |r| r.name = download_link(r.id)),
        ("details-nested", |r| {
            r.name =
                format!("<span>{}</span> {}", details_link(r.id, "Nested", "Nested Details 2020"), download_link(r.id))
        }),
        ("details-rooted", |r| {
            r.name = format!("<a href=\"/details.php?id={}\" title=\"Rooted 2020\">R</a> {}", r.id, download_link(r.id))
        }),
        ("details-absolute", |r| {
            r.name = format!(
                "<a href=\"https://norbits.net/details.php?id={}\" title=\"Absolute 2020\">A</a> {}",
                r.id,
                download_link(r.id)
            )
        }),
        ("details-hit", |r| {
            r.name = format!(
                "<a href=\"details.php?id={}&amp;hit=1\" title=\"Hit 2020\">H</a> {}",
                r.id,
                download_link(r.id)
            )
        }),
        ("download-none", |r| r.name = details_link(r.id, "No Download", "No Download 2020")),
        ("download-rooted", |r| {
            r.name = format!(
                "{} <a href=\"/download.php?id={}&amp;passkey={PASSKEY}\">DL</a>",
                details_link(r.id, "Rooted", "Rooted Download 2020"),
                r.id
            )
        }),
        ("download-absolute", |r| {
            r.name = format!(
                "{} <a href=\"https://norbits.net/download.php?id={}&amp;passkey={PASSKEY}\">DL</a>",
                details_link(r.id, "Absolute", "Absolute Download 2020"),
                r.id
            )
        }),
        ("download-first", |r| {
            r.name = format!("{} {}", download_link(r.id), details_link(r.id, "Swapped", "Swapped 2020"))
        }),
        ("fl-100", |r| r.name = name(r.id, "Free 2020", &fl("100% freeleech"))),
        ("fl-half", |r| r.name = name(r.id, "Half 2020", &fl("Halfleech"))),
        ("fl-90", |r| r.name = name(r.id, "Ninety 2020", &fl("90% Freeleech"))),
        ("fl-case", |r| r.name = name(r.id, "Case 2020", &fl("100% Freeleech"))),
        ("fl-two", |r| r.name = name(r.id, "Two 2020", &format!("{}{}", fl("Halfleech"), fl("100% freeleech")))),
        ("fl-other-cell", |r| r.files = "<img title=\"100% freeleech\"><a href=\"filelist.php?id=1\">3</a>"),
        ("fl-alt-only", |r| r.name = name(r.id, "Alt 2020", "<img src=\"/pic/freeleech.png\" alt=\"100% freeleech\">")),
        ("genres-one", |r| r.name = name(r.id, "One Genre 2020", "<span class=\"genres\">(Drama)</span>")),
        ("genres-bare", |r| {
            r.name = name(r.id, "Bare Genres 2020", "<span class=\"genres\">Drama | Action | Sci-Fi</span>")
        }),
        ("genres-nbsp", |r| {
            r.name = name(r.id, "Nbsp Genres 2020", "<span class=\"genres\">(Drama&nbsp;|&nbsp;Action)</span>")
        }),
        ("genres-commas", |r| {
            r.name = name(r.id, "Comma Genres 2020", "<span class=\"genres\">(Drama, Action ,, Thriller)</span>")
        }),
        ("genres-blank", |r| r.name = name(r.id, "Blank Genres 2020", "<span class=\"genres\">   </span>")),
        ("genres-empty-parens", |r| r.name = name(r.id, "Empty Parens 2020", "<span class=\"genres\">()</span>")),
        ("genres-two", |r| {
            r.name = name(
                r.id,
                "Two Spans 2020",
                "<span class=\"genres\">(Drama)</span><span class=\"genres\">(Action)</span>",
            )
        }),
        ("genres-other-cell", |r| r.files = "<span class=\"genres\">(Drama)</span><a href=\"filelist.php?id=1\">3</a>"),
        ("imdb-plain", |r| r.name = name(r.id, "Imdb 2020", &imdb_link("tt0111161"))),
        ("imdb-no-slash", |r| {
            r.name = name(r.id, "Imdb 2020", "<a href=\"https://www.imdb.com/title/tt0111161\">i</a>")
        }),
        ("imdb-query", |r| {
            r.name = name(r.id, "Imdb 2020", "<a href=\"https://www.imdb.com/title/tt0111161/?ref_=nv_sr_1\">i</a>")
        }),
        ("imdb-sub-page", |r| {
            r.name = name(r.id, "Imdb 2020", "<a href=\"https://www.imdb.com/title/tt0111161/reviews\">i</a>")
        }),
        ("imdb-long", |r| r.name = name(r.id, "Imdb 2020", &imdb_link("tt12345678"))),
        ("imdb-too-long", |r| r.name = name(r.id, "Imdb 2020", &imdb_link("tt123456789"))),
        ("imdb-short", |r| r.name = name(r.id, "Imdb 2020", &imdb_link("tt123"))),
        ("imdb-http-mobile", |r| {
            r.name = name(r.id, "Imdb 2020", "<a href=\"http://m.imdb.com/title/tt0111161/\">i</a>")
        }),
        ("imdb-two", |r| {
            r.name = name(r.id, "Imdb 2020", &format!("{}{}", imdb_link("tt0111161"), imdb_link("tt0068646")))
        }),
        ("date-padded", |r| r.date = "\n 2026-11-21<br>18:45:00 \n"),
        ("date-space", |r| r.date = "2026-11-21 18:45:00"),
        ("date-none", |r| r.date = ""),
        ("date-no-seconds", |r| r.date = "2026-11-21<br>18:45"),
        ("date-feb-30", |r| r.date = "2026-02-30<br>10:00:00"),
        ("date-hour-24", |r| r.date = "2026-11-21<br>24:00:00"),
        ("date-dmy", |r| r.date = "21-11-2026<br>18:45:00"),
        ("date-words", |r| r.date = "I dag<br>18:45:00"),
        ("size-mib", |r| r.size = "1,234.56<br>MiB"),
        ("size-tb", |r| r.size = "1.5<br>TB"),
        ("size-kb", |r| r.size = "980<br>kB"),
        ("size-comma-decimal", |r| r.size = "8,74<br>GB"),
        ("size-space", |r| r.size = "8.74 GB"),
        ("size-text", |r| r.size = "ukjent"),
        ("size-blank", |r| r.size = ""),
        ("seeders-text", |r| r.seeders = "-"),
        ("leechers-text", |r| r.leechers = "n/a"),
        ("seeders-big", |r| r.seeders = "3000000000"),
        ("seeders-neg", |r| r.seeders = "-3"),
        ("counts-commas", |r| {
            r.seeders = "1,234";
            r.leechers = " 5 ";
        }),
        ("grabs-bold", |r| r.grabs = "<b>40</b><br>ganger"),
        ("grabs-padded", |r| r.grabs = " 40 <br>ganger"),
        ("grabs-commas", |r| r.grabs = "12,345<br>ganger"),
        ("grabs-text", |r| r.grabs = "aldri"),
        ("grabs-blank", |r| r.grabs = ""),
        ("grabs-big", |r| r.grabs = "3000000000"),
        ("files-text", |r| r.files = "<a href=\"filelist.php?id=1\">n/a</a>"),
        ("files-no-link", |r| r.files = "3"),
        ("files-big", |r| r.files = "<a href=\"filelist.php?id=1\">3000000000</a>"),
        ("files-blank", |r| r.files = "<a href=\"filelist.php?id=1\"></a>"),
    ];
    for (name, change) in variants {
        let mut rs = rows_full();
        change(&mut rs[0]);
        g.push(variant_group(name, site(&rs)));
    }
    let full = rows_full();
    let shapes: [(&'static str, String); 9] = [
        ("row-twice", logged_in(&table(&format!("{}{}", rows(&full), row(&full[0]))))),
        (
            "row-short",
            logged_in(&table(&format!(
                "<tr><td>{}</td><td>{}</td><td><a>1</a></td><td>0</td><td>2026-11-18<br>12:00:00</td></tr>{}",
                cat_link("1"),
                name(9, "Short Row", ""),
                rows(&full)
            ))),
        ),
        ("no-header", logged_in(&format!("<table id=\"torrentTable\"><tbody>{}</tbody></table>", rows(&full)))),
        ("no-tbody", logged_in(&format!("<table id=\"torrentTable\">{HEADER}{}</table>", rows(&full)))),
        (
            "thead",
            logged_in(&format!(
                "<table id=\"torrentTable\"><thead>{HEADER}</thead><tbody>{}</tbody></table>",
                rows(&full)
            )),
        ),
        (
            "two-tbodies",
            logged_in(&format!(
                "<table id=\"torrentTable\"><tbody>{HEADER}{}</tbody><tbody>{}</tbody></table>",
                rows(&full[..2]),
                rows(&full[2..])
            )),
        ),
        (
            "nested-table",
            logged_in(&table(&format!(
                "<tr><td colspan=\"11\"><table><tbody><tr><td>x</td><td>{}</td></tr></tbody></table></td></tr>{}",
                name(9, "Nested", ""),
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
        ("table-id-upper", logged_in(&table(&rows(&full)).replace("torrentTable", "TorrentTable"))),
    ];
    for (name, body) in shapes {
        g.push(variant_group(
            name,
            site_full(landing(), login_ok(), SESSION, search_route(200, HTML, &body), &full, None),
        ));
    }
    g
}

fn titled(r: &mut R, title: &str) {
    r.name = format!("{} {}", details_link(r.id, "Shown", title), download_link(r.id));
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
        group("c-login-wrong", site_login(login_wrong(), SESSION2)),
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
            "the model changed: `cargo xt compare native norbits`"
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

    /// Prowlarr's session (what dredgr's NorBits is built on): a search without `logout.php`
    /// fetches the home page and the login page, posts the form, follows its redirect and asks
    /// once more; the session is every cookie so far; a login whose answers set no `uid` fails.
    #[test]
    fn norbits_logs_in_as_observed() {
        let doc = golden(Phase::Cases);
        let s = "GET /browse.php?search=&incldead=1&fullsearch=0&scenerelease=0 200";
        assert_eq!(
            asked(step(&doc, "login", "search", Some("first"))),
            [s, "GET / 200", "GET /login.php 200", "POST /takelogin.php 302", "GET /index.php 200", s]
        );
        assert_eq!(asked(step(&doc, "login", "search", Some("second"))).len(), 1);
        let post = &step(&doc, "login", "search", Some("first"))["upstream"][3];
        assert_eq!(
            post["body"].as_str(),
            Some(format!("username={USER}&password={PASS}&code=&logout=no&returnto=%2F").as_str())
        );
        let kept =
            &doc["groups"].as_array().expect("groups").iter().find(|g| g["name"] == "login").expect("login")["steps"]
                .as_array()
                .expect("steps")
                .iter()
                .filter(|s| s["step"] == "stored")
                .nth(1)
                .expect("stored")["kept"]["status_cookies"];
        assert_eq!(
            kept.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()),
            Some(vec!["PHPSESSID".into(), "pass".into(), "uid".into()])
        );
        assert_eq!(step(&doc, "login-no-uid", "add", None)["status"], 400);
        assert_eq!(asked(step(&doc, "modes-b", "search", Some("tv-imdb-q-ep"))), Vec::<String>::new());
    }
}
