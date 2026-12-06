//! TorrentNetwork: the model of its JSON API and the case table, recorded against Jackett only
//! (Prowlarr has no indexer for it). The protocol as Jackett 0.25.103's `TorrentNetwork.cs`
//! speaks it (read as data, custom-code rule): a login `POST api/auth` with
//! `{"username": .., "password": ..}` answering `{"token": ..}`; `POST api/curuser` with the
//! token as the whole `Authorization` header, answering the user with its `passkey`; searches
//! `GET api/browse?orderC=4&orderD=desc&start=0&length=100[&genre=..][&search=..]&cats=<ids>`
//! with the token, answering `{"data": [[..], ..]}`, a torrent a list of values by position;
//! files at `sdownload/<id>/<passkey>`, the token not needed.
//!
//! No account and no public API page. From Jackett's issues (#5414, #5972): a token the site
//! no longer takes is answered `{"error": "no access"}` (its status assumed 200, as a browser
//! showed it), and a new login fixes it; a file without the passkey is the site's HTML 404
//! (#2224). Assumed: the answer's other keys (DataTables'), a refused login's answer, the
//! types of a torrent's values (numbers as numbers), what positions 12 to 14 hold.
//!
//! The token and passkey are fake; their dashes keep them from looking like secrets to the
//! pre-push check.

use serde_json::{Value, json};

use super::avistaz::{TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker { name: "torrentnetwork", implementation: "TorrentNetwork", groups, clocked, request_headers: &[], preset: None, api_host: false };

const AUTH: &str = "api/auth";
const CURUSER: &str = "api/curuser";
const BROWSE: &str = "api/browse";

/// The site's answer to a request with no token or one it no longer takes (Jackett #5414).
const NO_ACCESS: &str = r#"{"error":"no access"}"#;

const PASSKEY: &str = "dredgr-tn-passkey-fake-0001";

/// The fake token of login `n`.
fn token(n: u32) -> String {
    format!("dredgr-tn-token-fake-{n:04}")
}

/// The settings every group adds with (fake: the mock only checks the token it handed out).
fn creds(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("username", json!("dredgruser")), ("password", json!("dredgr\"pass\\word"))];
    s.extend(extra.iter().cloned());
    s
}

/// A torrent as the API sends it: category, name, id, added (Unix seconds), pre-delay, size,
/// seeders, leechers, IMDb rating times ten, genres between commas, freeleech kind (2 only up,
/// 1 half down), grabs, then three values Jackett leaves (an uploader, assumed).
fn torrent(id: u64, cat: u32, name: &str, added: u64) -> Value {
    json!([cat, name, id, added, 0, 1_500_000_000u64 + id, 25, 3, 72, ",Action,Drama,", 0, 140, 17, "uploader", 0])
}

/// The torrents of the `rows` and `cats` groups, newest first: each freeleech kind, genres
/// none or one, counts as text, an odd name, a category per family.
fn torrents_full() -> Vec<Value> {
    let mut t = vec![
        torrent(9001, 17, "Some.Movie.2024.German.DL.1080p.BluRay.x264-GRP", 1_764_000_000),
        torrent(9002, 28, "Some.Show.S01E02.German.720p.WEB.h264-GRP", 1_763_990_000),
        torrent(9003, 20, "Other.Movie.2023.German.2160p.UHD.BluRay.x265-GRP", 1_763_980_000),
        torrent(9004, 2, "Anime.Show.S02.German.DL.1080p.WEB.x264-GRP", 1_763_970_000),
        torrent(9005, 25, "Some Artist - Some Album (2024) [MP3]", 1_763_960_000),
        torrent(9006, 8, "Some Author - Some Book (2024) [EPUB]", 1_763_950_000),
        torrent(9007, 10, "Some.Game-GRP", 1_763_940_000),
        torrent(9008, 33, "Some & <Name> \"Quoted\" Café 日本", 1_763_930_000),
    ];
    t[0][10] = json!(2);
    t[1][10] = json!(1);
    t[2][10] = json!(3);
    t[3][9] = json!("");
    t[4][9] = json!(",Pop,");
    t[5][6] = json!("7");
    t[5][7] = json!("2");
    t[5][11] = json!("9");
    t[6][6] = json!(0);
    t[6][7] = json!(0);
    t[6][11] = json!(0);
    t[7][5] = json!(5_000_000_000u64);
    t
}

/// The first torrent: what most groups are served.
fn few() -> Vec<Value> {
    torrents_full()[..1].to_vec()
}

/// `n` torrents a minute apart: more than one page of 100.
fn many(n: u64) -> Vec<Value> {
    (0..n).map(|i| torrent(20_000 + i, 17, &format!("Many.Movie.{i}.2024.German.1080p.BluRay.x264-GRP"), 1_764_000_000 - i * 60)).collect()
}

/// The site's answer to a search: `torrents` (DataTables' keys, assumed).
fn answer(torrents: &[Value]) -> String {
    json!({"draw": 0, "recordsTotal": torrents.len(), "recordsFiltered": torrents.len(), "data": torrents}).to_string()
}

/// The route of every search answered `status` with `body`, the token needed.
fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": BROWSE, "status": status, "content_type": content_type, "body": body, "needs_session": true})
}

fn auth_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "POST", "path": AUTH, "status": status, "content_type": content_type, "body": body})
}

fn curuser_route(passkey: &str) -> Value {
    let user = json!({"id": 4711, "username": "dredgruser", "class": 1, "uploaded": 1_000_000_000u64, "downloaded": 500_000_000u64, "passkey": passkey});
    json!({"method": "POST", "path": CURUSER, "status": 200, "content_type": "application/json", "body": user.to_string(), "needs_session": true})
}

/// The site whose login hands out token `n`, answering searches with `search` (a route), a
/// request without that token `no access`; a file for every torrent of the case tables at its
/// passkey's link.
fn site_full(n: u32, auth: Value, search: Value) -> Value {
    let mut routes = vec![auth, curuser_route(PASSKEY), search];
    for id in (9001..=9008).chain(9101..=9103).chain(20_000..20_003) {
        routes.push(json!({"method": "GET", "path": format!("sdownload/{id}/{PASSKEY}"), "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
    }
    json!({"kind": "json", "total": 0, "routes": routes,
        "session": {"cookie": "tn_unused=1", "header": ["authorization", token(n)],
            "logged_out": {"status": 200, "content_type": "application/json", "body": NO_ACCESS}}})
}

fn ok_auth(n: u32) -> Value {
    auth_route(200, "application/json", &json!({"token": token(n)}).to_string())
}

/// The site serving `torrents` to every search.
fn site(torrents: &[Value]) -> Value {
    site_full(1, ok_auth(1), search_route(200, "application/json", &answer(torrents)))
}

/// The site answering every search with `search`.
fn site_with(search: Value) -> Value {
    site_full(1, ok_auth(1), search)
}

/// A group of its own: the site serving `torrents`, an add, then `steps`.
fn variant(name: &'static str, extra: &[(&'static str, Value)], site: Value, steps: Vec<Step>) -> Group {
    let mut all = vec![Step::Site { site }, Step::Add { force: false }];
    all.extend(steps);
    Group { name, settings: creds(extra), steps: all }
}

/// A group added while the site answers well, which then answers as `site` does.
fn turned(name: &'static str, site: Value, steps: Vec<Step>) -> Group {
    let mut all = vec![Step::Site { site: self::site(&few()) }, Step::Add { force: false }, Step::Site { site }];
    all.extend(steps);
    Group { name, settings: creds(&[]), steps: all }
}

fn groups() -> Vec<Group> {
    let one = |case: &'static str| search(case, &[("t", "search"), ("q", "Some Movie")]);
    vec![
        // The search modes and terms.
        variant(
            "modes-a",
            &[],
            site(&few()),
            vec![
                Step::Caps,
                Step::Test,
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "Some Movie")]),
                search("q-dots", &[("t", "search"), ("q", "Some.Movie.2024")]),
                search("q-special", &[("t", "search"), ("q", "Café & co +1 \"quoted\" a’b–c 100% 日本")]),
                search("spaces", &[("t", "search"), ("q", "  lead  and   trail  ")]),
            ],
        ),
        variant(
            "modes-b",
            &[],
            site(&few()),
            vec![
                search("tv-q", &[("t", "tvsearch"), ("q", "Some Show")]),
                search("tv-season", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1")]),
                search("tv-ep", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
                search("tv-daily", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "2024"), ("ep", "05/12")]),
                search("tv-rss", &[("t", "tvsearch")]),
                search("movie-q", &[("t", "movie"), ("q", "Some Movie")]),
                search("music-q", &[("t", "music"), ("q", "Some Album")]),
                search("book-q", &[("t", "book"), ("q", "Some Book")]),
            ],
        ),
        variant(
            "genres",
            &[],
            site(&few()),
            vec![
                search("movie-genre", &[("t", "movie"), ("genre", "Action")]),
                search("movie-genre-q", &[("t", "movie"), ("q", "Some Movie"), ("genre", "Science Fiction")]),
                search("tv-genre", &[("t", "tvsearch"), ("q", "Some Show"), ("genre", "Drama")]),
                search("search-genre", &[("t", "search"), ("q", "Some Movie"), ("genre", "Drama")]),
                search("music-genre", &[("t", "music"), ("genre", "Pop")]),
            ],
        ),
        // Categories: the families, a parent, custom ones, ones the site lacks.
        variant(
            "cats",
            &[],
            site(&torrents_full()),
            vec![
                search("movies", &[("t", "search"), ("cat", "2000")]),
                search("movies-hd", &[("t", "search"), ("cat", "2040")]),
                search("tv", &[("t", "search"), ("cat", "5000")]),
                search("anime", &[("t", "search"), ("cat", "5070")]),
                search("audio-books", &[("t", "search"), ("cat", "3000,7000")]),
                search("custom", &[("t", "search"), ("cat", "100017,100033")]),
                search("unmapped", &[("t", "search"), ("cat", "2010")]),
                search("part-mapped", &[("t", "search"), ("cat", "2040,2010")]),
                search("xxx", &[("t", "search"), ("cat", "6000")]),
            ],
        ),
        // Paging: the site asked for its first 100 only.
        variant(
            "paging",
            &[],
            site(&many(120)),
            vec![search("rss", &[("t", "search")]), search("limit", &[("t", "search"), ("limit", "20")]), search("offset", &[("t", "search"), ("q", "Many Movie"), ("offset", "100")])],
        ),
        // Every row shape; grabs.
        variant("rows", &[], site(&torrents_full()), vec![search("rss", &[("t", "search")]), Step::Grab { item: 0 }, Step::Grab { item: 5 }, one("keyword")]),
        // Freeleech only.
        variant("freeleech", &[("freeleech", json!(true))], site(&torrents_full()), vec![search("rss", &[("t", "search")])]),
        // The token the site no longer takes: its login hands out another.
        turned("expired", site_full(2, ok_auth(2), search_route(200, "application/json", &answer(&few()))), vec![one("keyword"), Step::Grab { item: 0 }]),
        // A torrent that cannot be read beside one that can.
        turned("row-bad", site(&row_bad()), vec![one("keyword")]),
        // The site's failures, after the add.
        turned("error", site_with(search_route(200, "application/json", r#"{"error":"Something went wrong"}"#)), vec![one("keyword")]),
        turned("html", site_with(search_route(200, "text/html; charset=UTF-8", "<html><body>Server in maintenance</body></html>")), vec![one("keyword")]),
        turned("no-data", site_with(search_route(200, "application/json", r#"{"draw":0}"#)), vec![one("keyword")]),
        turned("e500", site_with(search_route(500, "text/html", "<html><body>Oops</body></html>")), vec![one("keyword")]),
        turned("e503-json", site_with(search_route(503, "application/json", r#"{"error":"maintenance"}"#)), vec![one("keyword")]),
        // Adds: a login the site refuses, a user without a passkey, a site with nothing yet.
        variant("add-refused", &[], site_full(1, auth_route(200, "application/json", r#"{"error":"Wrong username or password"}"#), search_route(200, "application/json", &answer(&few()))), Vec::new()),
        variant("add-login-html", &[], site_full(1, auth_route(200, "text/html", "<html><body>Login</body></html>"), search_route(200, "application/json", &answer(&few()))), Vec::new()),
        variant("add-no-passkey", &[], no_passkey(), Vec::new()),
        variant("add-empty", &[], site(&[]), Vec::new()),
    ]
}

/// A torrent whose id is no number beside one that can be read.
fn row_bad() -> Vec<Value> {
    let mut bad = torrent(9102, 17, "Bad.Movie.2024.German.1080p.BluRay.x264-GRP", 1_763_000_000);
    bad[2] = json!("not a number");
    vec![torrent(9101, 17, "Good.Movie.2024.German.1080p.BluRay.x264-GRP", 1_763_000_100), bad]
}

/// The site whose user has an empty passkey.
fn no_passkey() -> Value {
    let mut s = site(&few());
    s["routes"][1] = curuser_route("");
    s
}

fn clocked() -> Vec<Group> {
    Vec::new()
}
