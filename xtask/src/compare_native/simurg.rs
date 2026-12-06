//! Simurg: the model of its site and the case table, recorded against Jackett only (Prowlarr
//! has no indexer for it). The protocol as Jackett 0.25.103's `Simurg.cs` and its
//! `GazelleTracker.cs` speak it (read as data, custom-code rule): no login; every request
//! carries the API key as `Authorization: token <key>`; a search is `GET <base>ajax.php?
//! action=browse&order_by=time&order_way=desc[&searchstr=..][&filter_cat[n]=1]` answering
//! `{"status": "success", "response": {"results": [..]}}`, a group with its `torrents` or one
//! row a group; categories `3` E-Books, `4` Audiobooks, `7` Comics, `8` Magazines named in the
//! rows (the torrent's, else the group's), else told by the format; a file is
//! `ajax.php?action=download[&usetoken=1]&id=<id>` with the same header. No account and no
//! public API page here: Gazelle's usual answers are assumed (a request without a valid key
//! answered `401` with `{"status": "failure", "error": "bad credentials"}`; numbers as numbers,
//! the time `yyyy-MM-dd HH:mm:ss`); the recording shows only what Jackett does with them.
//!
//! The key is fake, 116 characters as Jackett wants; its dashes keep it from looking like a
//! secret to the pre-push check.

use serde_json::{Value, json};

use super::avistaz::{TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker { name: "simurg", implementation: "Simurg", groups, clocked, request_headers: &[], preset: None, api_host: false };

/// The one path of the API: searches and files.
const AJAX: &str = "ajax.php";

/// What the site says on a file asked with a token it cannot spend (one of Jackett's four).
const NO_TOKENS: &str = "<html><body><p>You do not have any freeleech tokens left. Please use the regular DL link.</p></body></html>";

/// The site's answer to a request without a valid key (assumed, see above).
const BAD_CREDS: &str = r#"{"status":"failure","error":"bad credentials"}"#;

/// A fake key `n` of `len` characters.
fn key_of(n: u32, len: usize) -> String {
    let mut k = format!("dredgr-simurg-key-fake-{n:04}");
    while k.len() < len {
        k.push_str("-fake");
    }
    k.truncate(len);
    k
}

/// The key every group adds with.
fn key() -> String {
    key_of(1, 116)
}

/// The settings of the key and `extra`.
fn settings(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("apikey", json!(key()))];
    s.extend(extra.iter().cloned());
    s
}

/// A torrent of a group as the API sends it.
fn torrent(id: u32, format: &str, category: Option<&str>, time: &str) -> Value {
    json!({
        "torrentId": id, "editionId": 1, "remastered": false, "remasterYear": 0, "remasterTitle": "", "media": "", "encoding": "", "format": format,
        "hasLog": false, "logScore": 0, "hasCue": false, "scene": false, "fileCount": 3, "time": time, "size": 12_345_000u64 + u64::from(id), "snatches": 40,
        "seeders": 12, "leechers": 2, "category": category, "isFreeleech": false, "isNeutralLeech": false, "isFreeload": false, "isPersonalFreeleech": false,
        "canUseToken": true,
    })
}

/// A group as the API sends it.
fn group(id: u32, artist: &str, name: &str, year: u32, category: Option<&str>, torrents: Vec<Value>) -> Value {
    json!({
        "groupId": id, "groupName": name, "artist": artist, "cover": format!("https://img.test/cover/{id}.jpg"), "tags": ["fiction", "classic"],
        "bookmarked": false, "groupYear": year, "releaseType": "Novel", "groupTime": "1731240000", "maxSize": 99_000_000u64, "category": category,
        "totalSnatched": 300, "totalSeeders": 50, "totalLeechers": 8, "torrents": torrents,
    })
}

/// A group that is its own torrent (no `torrents`), as the API sends one.
fn flat(group_id: u32, id: u32, name: &str, format: &str, category: &str, time: u64) -> Value {
    json!({
        "groupId": group_id, "groupName": name, "torrentId": id, "tags": ["news"], "category": category, "format": format, "fileCount": 1,
        "groupTime": time.to_string(), "size": 2_345_000u64 + u64::from(id), "snatches": 10, "seeders": 5, "leechers": 1, "groupYear": 2025,
        "isFreeleech": false, "isNeutralLeech": false, "isFreeload": false, "isPersonalFreeleech": false, "canUseToken": true,
    })
}

/// The groups of the `rows` group, in the site's order (not by date): a category on the
/// torrent, on the group alone, told by each known format; the free flags; a remaster, a log, a
/// cue, a language; names with entities; a torrent without a time; groups without `torrents`.
fn groups_full() -> Vec<Value> {
    let mut a = vec![
        torrent(7011, "EPUB", Some("E-Books"), "2026-11-10 12:34:56"),
        torrent(7012, "PDF", None, "2026-11-12 08:00:00"),
        torrent(7013, "M4B", Some("Audiobooks"), "2026-11-01 00:00:00"),
        torrent(7014, "MP3", Some("audiobooks"), ""),
    ];
    let mut b = vec![
        torrent(7021, "CBZ", None, "2026-11-05 10:00:00"),
        torrent(7022, "MOBI", None, "2026-11-06 11:00:00"),
        torrent(7023, "AZW3", None, "2026-11-07 12:00:00"),
        torrent(7024, "CBR", None, "2026-11-08 13:00:00"),
        torrent(7025, "MP3", None, "2026-11-09 14:00:00"),
    ];
    // Free flags: free, neutral, personal, freeload; tokens not usable.
    a[0]["isFreeleech"] = json!(true);
    a[1]["isNeutralLeech"] = json!(true);
    a[2]["isPersonalFreeleech"] = json!(true);
    b[0]["isFreeload"] = json!(true);
    b[1]["canUseToken"] = json!(false);
    // A remaster, a log and a cue, a language, the medium, counts as text and of 0.
    a[2]["remastered"] = json!(true);
    a[2]["remasterYear"] = json!(2020);
    a[2]["remasterTitle"] = json!("Anniversary &amp; Edition");
    a[3]["hasLog"] = json!(true);
    a[3]["logScore"] = json!(100);
    a[3]["hasCue"] = json!(true);
    a[3]["encoding"] = json!("64 kbps");
    b[2]["lang"] = json!("English");
    b[2]["media"] = json!("WEB");
    b[3]["seeders"] = json!("7");
    b[4]["seeders"] = json!(0);
    b[4]["leechers"] = json!(0);
    b[4]["snatches"] = json!(0);
    let mut groups = vec![
        group(701, "Frank Herbert", "Dune", 1965, Some("E-Books"), a),
        group(702, "Simon &amp; Schuster", "Caf&eacute; &lt;Stories&gt; &quot;Quoted&quot;", 0, None, b),
    ];
    groups[1]["releaseType"] = json!("Unknown");
    groups.push(flat(751, 7501, "Some Magazine 2026-11", "PDF", "Magazines", 1_762_900_000));
    let mut neutral = flat(752, 7502, "Some Comic #1", "CBZ", "Comics", 1_762_800_000);
    neutral["isNeutralLeech"] = json!(true);
    groups.push(neutral);
    groups.push(flat(753, 7503, "Some Book", "PDF", "e-books", 1_762_700_000));
    groups
}

/// The ids of every torrent of `gs`, grouped and flat.
fn ids(gs: &[Value]) -> Vec<u64> {
    gs.iter()
        .flat_map(|g| match g["torrents"].as_array() {
            Some(t) => t.iter().filter_map(|t| t["torrentId"].as_u64()).collect::<Vec<_>>(),
            None => g["torrentId"].as_u64().into_iter().collect(),
        })
        .collect()
}

/// The site's answer to a search: `groups`.
fn answer(groups: &[Value]) -> String {
    json!({"status": "success", "response": {"currentPage": 1, "pages": 1, "results": groups}}).to_string()
}

/// The route of every search answered `status` with `body`, needing the key.
fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": AJAX, "status": status, "content_type": content_type, "body": body, "needs_session": true})
}

/// A file's route: `id`'s file, with a token or not, answered `route` (status, type, body), the
/// key needed.
fn file_route(id: u64, token: bool, route: &Value) -> Value {
    let mut r = route.clone();
    r["method"] = json!("GET");
    r["path"] = json!(AJAX);
    r["query"] = json!(format!("action=download{}&id={id}", if token { "&usetoken=1" } else { "" }));
    r["needs_session"] = json!(true);
    r
}

/// The torrent file's answer.
fn file_ok() -> Value {
    json!({"status": 200, "content_type": "application/x-bittorrent", "body": TORRENT})
}

/// The site taking the key, with `search` the answer to every search and a file for each
/// torrent of `gs` (with a token or not), the routes of `files` before them; requests without
/// the key answered 401.
fn site_full(gs: &[Value], search: Value, files: Vec<Value>) -> Value {
    let mut routes = files;
    for id in ids(gs) {
        routes.push(file_route(id, false, &file_ok()));
        routes.push(file_route(id, true, &file_ok()));
    }
    routes.push(search);
    json!({"kind": "json", "total": 0, "routes": routes,
        "session": {"cookie": "simurg_unused=1", "header": ["authorization", format!("token {}", key())],
            "logged_out": {"status": 401, "content_type": "application/json", "body": BAD_CREDS}}})
}

/// The site serving `groups` to every search.
fn site(groups: &[Value]) -> Value {
    site_full(groups, search_route(200, "application/json", &answer(groups)), Vec::new())
}

/// The site answering every search with `search` (files for the first group).
fn site_with(search: Value) -> Value {
    site_full(&few(), search, Vec::new())
}

/// The first group: what most groups are served.
fn few() -> Vec<Value> {
    groups_full()[..1].to_vec()
}

/// `n` groups of two torrents each, a minute apart: more than one page of 50.
fn many(n: u32) -> Vec<Value> {
    (0..n)
        .map(|i| {
            let t = |k: u32| torrent(10_000 + i * 2 + k, "EPUB", Some("E-Books"), &format!("2026-11-{:02} {:02}:{:02}:00", 1 + i / 60, (i % 60) / 3, (i * 2 + k) % 60));
            group(1000 + i, "Many Author", &format!("Many Book {i}"), 2024, Some("E-Books"), vec![t(0), t(1)])
        })
        .collect()
}

/// A group of its own: the site serving `gs`, an add, then `steps`.
fn variant(name: &'static str, extra: &[(&'static str, Value)], site: Value, steps: Vec<Step>) -> Group {
    let mut all = vec![Step::Site { site }, Step::Add { force: false }];
    all.extend(steps);
    Group { name, settings: settings(extra), steps: all }
}

/// A group added while the site answers well, which then answers every search as `site` does.
fn turned(name: &'static str, site: Value, steps: Vec<Step>) -> Group {
    let mut all = vec![Step::Site { site: self::site(&few()) }, Step::Add { force: false }, Step::Site { site }];
    all.extend(steps);
    Group { name, settings: settings(&[]), steps: all }
}

fn groups() -> Vec<Group> {
    let one = |case: &'static str| search(case, &[("t", "search"), ("q", "Dune")]);
    let tokens = [("useFreeleechToken", json!(true))];
    vec![
        // The search modes.
        variant(
            "modes-a",
            &[],
            site(&few()),
            vec![
                Step::Caps,
                Step::Test,
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "Dune")]),
                search("q-dots", &[("t", "search"), ("q", "Dune.Messiah.1969")]),
                search("q-special", &[("t", "search"), ("q", "Café & co +1 \"quoted\" a’b–c 100% 日本")]),
                search("spaces", &[("t", "search"), ("q", "  lead  and   trail  ")]),
            ],
        ),
        variant(
            "modes-b",
            &[],
            site(&few()),
            vec![
                search("book-q", &[("t", "book"), ("q", "Dune")]),
                search("book-author", &[("t", "book"), ("author", "Frank Herbert")]),
                search("music-q", &[("t", "music"), ("q", "Dune")]),
                search("movie-q", &[("t", "movie"), ("q", "Dune")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "Dune")]),
            ],
        ),
        // Categories: each of the site's four, the parents, custom ones, others.
        variant(
            "cats",
            &[],
            site(&groups_full()),
            vec![
                search("ebooks", &[("t", "search"), ("cat", "7020")]),
                search("audiobooks", &[("t", "search"), ("cat", "3030")]),
                search("books", &[("t", "search"), ("cat", "7000")]),
                search("audio", &[("t", "search"), ("cat", "3000")]),
                search("comics-mags", &[("t", "search"), ("cat", "7030,7010")]),
                search("custom", &[("t", "search"), ("cat", "100003,100008")]),
                search("unmapped", &[("t", "search"), ("cat", "2000")]),
                search("part-mapped", &[("t", "search"), ("cat", "7020,5000")]),
            ],
        ),
        // Paging: no page asked of the site; an RSS fetch cut to 50.
        variant(
            "paging",
            &[],
            site(&many(40)),
            vec![search("rss", &[("t", "search")]), search("keyword", &[("t", "search"), ("q", "Many Book")]), search("offset", &[("t", "search"), ("q", "Many Book"), ("offset", "50")])],
        ),
        // Every row shape; grabs (tokens off).
        variant("rows", &[], site(&groups_full()), vec![search("rss", &[("t", "search")]), Step::Grab { item: 0 }, Step::Grab { item: 4 }, one("keyword")]),
        // Tokens on: a torrent that can use one (the newest), one that cannot, one that is free.
        variant("tokens", &tokens, site(&tokens_groups()), vec![search("rss", &[("t", "search")]), Step::Grab { item: 0 }, Step::Grab { item: 1 }, Step::Grab { item: 2 }]),
        // Tokens on, none left: the file asked again without one.
        variant("tokens-none", &tokens, tokens_refused(), vec![search("rss", &[("t", "search")]), Step::Grab { item: 0 }]),
        // A torrent whose category neither its name nor its format tells.
        variant("unknown-kind", &[], site(&unknown_kind()), vec![one("keyword")]),
        // A torrent that cannot be read beside one that can (the site turned after the add,
        // which Jackett tests with a search).
        turned("row-bad", site(&row_bad()), vec![one("keyword")]),
        // The site's failures, after the add.
        turned("e401", site_with(search_route(401, "application/json", BAD_CREDS)), vec![one("keyword")]),
        turned("failure", site_with(search_route(200, "application/json", BAD_CREDS)), vec![one("keyword")]),
        turned("html", site_with(search_route(200, "text/html; charset=UTF-8", "<html><body>Maintenance</body></html>")), vec![one("keyword")]),
        turned("no-results", site_with(search_route(200, "application/json", r#"{"status":"success","response":{}}"#)), vec![one("keyword")]),
        turned("e500", site_with(search_route(500, "text/html", "<html><body>Oops</body></html>")), vec![one("keyword")]),
        turned("redirect", site_with(json!({"method": "GET", "path": AJAX, "status": 302, "content_type": "text/html", "body": "", "headers": [["Location", "login.php"]], "needs_session": true})), vec![one("keyword")]),
        // Adds: a key the site turns away, a key of another length, a site with nothing yet.
        Group { name: "add-bad-key", settings: vec![("apikey", json!(key_of(2, 116)))], steps: vec![Step::Site { site: site(&few()) }, Step::Add { force: false }] },
        Group { name: "add-short-key", settings: vec![("apikey", json!(key_of(1, 40)))], steps: vec![Step::Site { site: short_key_site() }, Step::Add { force: false }] },
        variant("add-empty", &[], site(&[]), Vec::new()),
    ]
}

/// The `tokens` group's torrents, newest first: one that can use a token, one that cannot, one
/// free.
fn tokens_groups() -> Vec<Value> {
    let mut ts = vec![torrent(7101, "EPUB", Some("E-Books"), "2026-11-20 10:00:00"), torrent(7102, "EPUB", Some("E-Books"), "2026-11-19 10:00:00"), torrent(7103, "EPUB", Some("E-Books"), "2026-11-18 10:00:00")];
    ts[1]["canUseToken"] = json!(false);
    ts[2]["isFreeleech"] = json!(true);
    vec![group(710, "Some Author", "Token Book", 2024, Some("E-Books"), ts)]
}

/// The `tokens` group's site refusing to spend a token on its newest torrent.
fn tokens_refused() -> Value {
    let gs = tokens_groups();
    let refused = file_route(7101, true, &json!({"status": 200, "content_type": "text/html; charset=UTF-8", "body": NO_TOKENS}));
    site_full(&gs, search_route(200, "application/json", &answer(&gs)), vec![refused])
}

/// A torrent of a format the site's categories do not tell and no category it knows.
fn unknown_kind() -> Vec<Value> {
    vec![group(720, "Some Author", "Some Notes", 2024, None, vec![torrent(7201, "TXT", Some("Podcasts"), "2026-11-15 10:00:00")])]
}

/// A torrent without its id beside one that can be read.
fn row_bad() -> Vec<Value> {
    let mut bad = torrent(7302, "EPUB", Some("E-Books"), "2026-11-15 11:00:00");
    bad["torrentId"] = json!("not a number");
    vec![group(730, "Some Author", "Some Book", 2024, Some("E-Books"), vec![torrent(7301, "EPUB", Some("E-Books"), "2026-11-15 10:00:00"), bad])]
}

/// The site taking the 40-character key.
fn short_key_site() -> Value {
    let mut s = site(&few());
    s["session"]["header"] = json!(["authorization", format!("token {}", key_of(1, 40))]);
    s
}

fn clocked() -> Vec<Group> {
    Vec::new()
}
