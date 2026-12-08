//! PiXELHD: the model of its pages and the case table. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/PixelHD.cs` speaks it (read as data, custom-code rule): no
//! login, the user's browser cookie and its user agent (settings) on every search, never a check
//! of being logged in; every search is `GET <base>torrents.php?order_by=time&order_way=desc`, an
//! IMDb id `imdbid=<tt..>` and the term `groupname=<term>` after it; movies and plain searches
//! only; pages read as UTF-8. Groups: every `div.browsePoster`, its name the text of the `strong`
//! holding the `View Torrent` link (` ]` made `]`), its IMDb id from the last part of its
//! `imdb.com/title/tt` link; its rows every `tr.group_torrent` holding a `torrents.php?id=` link
//! (the title, the details), the `torrents.php?action=download` link the file; cells by
//! position: the date (`span[class=time]`'s `title`, `MMM dd yyyy, HH:mm`, else the cell's text
//! as time ago) third, size fourth, snatches sixth, seeders and leechers seventh and eighth.
//! Every torrent is Movies and Movies/HD, free, ratio 1, 72 h. No account and no public page
//! here: the markup beyond what Prowlarr's parser reads is a Gazelle site's, assumed.
//!
//! The cookie and the passkeys are fake; their dashes keep them from looking like secrets to the
//! pre-push check.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "pixelhd",
    implementation: "PixelHD",
    groups,
    clocked,
    request_headers: &["cookie", "user-agent"],
    preset: None,
    api_host: false,
};

pub(super) const PASS: &str = "session=dredgr-sess-fake-0000-0011";
pub(super) const COOKIE: &str = "PHPSESSID=dredgr-php-fake-0000-0011; session=dredgr-sess-fake-0000-0011";
pub(super) const AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:128.0) Gecko/20100101 Firefox/128.0";

pub(super) const SEARCH: &str = "torrents.php";

fn file_query(id: u32) -> String {
    format!("action=download&id={id}&authkey=dredgr-auth-fake-0011&torrent_pass=dredgr-pass-fake-0000-0011")
}

fn creds() -> Vec<(&'static str, Value)> {
    vec![("cookie", json!(COOKIE)), ("userAgent", json!(AGENT))]
}

#[derive(Clone)]
struct R {
    id: u32,
    /// The row's `class`.
    class: &'static str,
    /// The second cell's inside (the download link, then the title link).
    name: String,
    /// The third cell's inside (the time).
    time: String,
    size: &'static str,
    files: &'static str,
    grabs: &'static str,
    seeders: &'static str,
    leechers: &'static str,
}

#[derive(Clone)]
struct G {
    gid: u32,
    /// The heading's inside (the `View Torrent` link, then the year).
    head: String,
    /// The IMDb link (or anything in its place).
    imdb: String,
    rows: Vec<R>,
}

fn download_link(id: u32) -> String {
    format!(
        "<span class=\"torrent_links\">[ <a href=\"torrents.php?{}\" title=\"Download\">DL</a> ]</span> ",
        file_query(id).replace('&', "&amp;")
    )
}

fn title_link(gid: u32, id: u32, text: &str) -> String {
    format!("<a href=\"torrents.php?id={gid}&amp;torrentid={id}\">{text}</a>")
}

fn time(title: &str, text: &str) -> String {
    format!("<span class=\"time\" title=\"{title}\">{text}</span>")
}

fn r(gid: u32, id: u32, text: &str, title: &str) -> R {
    R {
        id,
        class: "group_torrent groupid_x",
        name: format!("{}{}", download_link(id), title_link(gid, id, text)),
        time: time(title, "1 week ago"),
        size: "8.74 GB",
        files: "3",
        grabs: "40",
        seeders: "12",
        leechers: "3",
    }
}

fn head(gid: u32, name: &str, year: &str) -> String {
    format!("<a href=\"torrents.php?id={gid}\" title=\"View Torrent\">{name}</a> [{year} ]")
}

fn imdb_link(href: &str) -> String {
    format!("<a href=\"{href}\" target=\"_blank\" rel=\"noreferrer\">IMDb</a>")
}

fn film(gid: u32, name: &str, year: &str, imdb: &str, rows: Vec<R>) -> G {
    G { gid, head: head(gid, name, year), imdb: imdb_link(&format!("https://www.imdb.com/title/{imdb}/")), rows }
}

/// Groups of every kind: several torrents, one, the dates.
fn full() -> Vec<G> {
    vec![
        film(
            101,
            "Some Film",
            "2020",
            "tt0111161",
            vec![
                r(101, 1001, "1080p / MP4 / BluRay", "Nov 21 2026, 18:45"),
                r(101, 1002, "720p / MP4 / WEB-DL", "Nov 20 2026, 07:05"),
            ],
        ),
        film(102, "Other Film", "2019", "tt0068646", vec![r(102, 1003, "1080p / MP4 / WEB-DL", "Oct 01 2026, 00:00")]),
        film(
            103,
            "Old Film",
            "1999",
            "tt0133093",
            vec![
                r(103, 1004, "2160p / MP4 / BluRay", "Jan 15 2025, 12:30"),
                r(103, 1005, "1080p / MP4 / Remux", "Dec 31 2024, 23:59"),
            ],
        ),
    ]
}

fn few() -> Vec<G> {
    full().into_iter().take(1).collect()
}

fn many(n: u32) -> Vec<G> {
    (0..n)
        .map(|i| {
            film(
                2000 + i,
                "Many Film",
                "2020",
                "tt0111161",
                vec![r(2000 + i, 3000 + i, "1080p / MP4 / BluRay", "Nov 18 2026, 12:00")],
            )
        })
        .collect()
}

fn row(r: &R) -> String {
    let mut s = format!("<tr class=\"{}\">", r.class.replace("groupid_x", &format!("groupid_{}", r.id / 10)));
    s += "<td class=\"center\"><div class=\"tags\"></div></td>";
    s += &format!("<td class=\"td_info\">{}</td>", r.name);
    s += &format!("<td class=\"nobr\">{}</td>", r.time);
    s += &format!("<td class=\"number_column nobr\">{}</td>", r.size);
    s += &format!("<td class=\"number_column\">{}</td>", r.files);
    s += &format!("<td class=\"number_column\">{}</td>", r.grabs);
    s += &format!("<td class=\"number_column\">{}</td>", r.seeders);
    s += &format!("<td class=\"number_column\">{}</td>", r.leechers);
    s + "</tr>"
}

const HEADER: &str = "<tr class=\"colhead\"><td></td><td>Torrent</td><td>Time</td><td>Size</td><td>Files</td><td>Snatches</td><td>Seeders</td><td>Leechers</td></tr>";

/// An edition's heading row (no `torrents.php?id=` link: not a torrent).
const EDITION: &str = "<tr class=\"group_torrent edition\"><td colspan=\"8\" class=\"edition_info\"><a href=\"#\" class=\"tooltip\" title=\"Collapse\">&minus;</a> <strong>Standard Edition</strong></td></tr>";

fn group(g: &G) -> String {
    let rows: String = g.rows.iter().map(row).collect();
    format!(
        "<div class=\"browsePoster\"><div class=\"posterImg\"><a href=\"torrents.php?id={}\"><img src=\"static/posters/{}.jpg\" alt=\"poster\"></a></div><div class=\"posterInfo\"><strong>{}</strong> <span class=\"links\">{}</span><table class=\"torrent_table\">{HEADER}{EDITION}{rows}</table></div></div>",
        g.gid, g.gid, g.head, g.imdb
    )
}

fn logged_in(content: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><title>Browse Torrents :: PiXELHD</title></head><body><div id=\"menu\"><a href=\"index.php\">Home</a> <a href=\"torrents.php\">Torrents</a> <a href=\"logout.php?auth=x\">Logout</a></div><div id=\"content\"><form class=\"search_form\" action=\"torrents.php\" method=\"get\"><input type=\"text\" name=\"groupname\"></form>{content}</div></body></html>"
    )
}

fn groups_html(gs: &[G]) -> String {
    gs.iter().map(group).collect()
}

fn page(gs: &[G]) -> String {
    logged_in(&format!("<div class=\"browseResults\">{}</div>", groups_html(gs)))
}

const HTML: &str = "text/html; charset=utf-8";

/// The page every request without the cookie gets: Gazelle's login form.
const LOGIN_PAGE: &str = "<!DOCTYPE html><html><head><title>Login :: PiXELHD</title></head><body><form class=\"auth_form\" name=\"login\" id=\"loginform\" method=\"post\" action=\"login.php\"><table><tr><td>Username</td><td><input type=\"text\" name=\"username\" id=\"username\"></td></tr><tr><td>Password</td><td><input type=\"password\" name=\"password\" id=\"password\"></td></tr></table><input type=\"submit\" name=\"login\" value=\"Log in\"></form></body></html>";

fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": SEARCH, "status": status, "content_type": content_type, "body": body, "needs_session": true})
}

fn site_all(pass: &str, search: Value, gs: &[G], file: Option<Value>) -> Value {
    let mut routes = Vec::new();
    let mut ids: Vec<u32> = gs.iter().chain(&full()).flat_map(|g| g.rows.iter().map(|r| r.id)).collect();
    ids.sort_unstable();
    ids.dedup();
    for id in ids {
        let mut f = file
            .clone()
            .unwrap_or_else(|| json!({"status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
        f["method"] = json!("GET");
        f["path"] = json!(SEARCH);
        f["query"] = json!(file_query(id));
        f["needs_session"] = json!(true);
        routes.push(f);
    }
    routes.push(json!({"method": "GET", "path": "login.php", "status": 200, "content_type": HTML, "body": LOGIN_PAGE}));
    routes.push(json!({"method": "GET", "path": "index.php", "status": 200, "content_type": HTML, "body": logged_in("<p>News</p>"), "needs_session": true}));
    routes.push(search);
    json!({"kind": "json", "total": 0, "routes": routes,
        "session": {"cookie": pass, "logged_out": {"status": 302, "content_type": HTML, "headers": [["Location", "login.php"]], "body": ""}}})
}

fn site_with(search: Value) -> Value {
    site_all(PASS, search, &[], None)
}

fn site(gs: &[G]) -> Value {
    site_all(PASS, search_route(200, HTML, &page(gs)), gs, None)
}

fn refused() -> Value {
    site_all("session=dredgr-sess-fake-0000-0012", search_route(200, HTML, &page(&few())), &few(), None)
}

fn groups() -> Vec<Group> {
    let q = |case: &'static str, text: &'static str| search(case, &[("t", "search"), ("q", text)]);
    let mut g = vec![
        Group {
            name: "modes-a",
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Caps,
                search("rss", &[("t", "search")]),
                q("keyword", "Some Film"),
                q("q-dots", "Some.Film.2020"),
                q("q-punct", "Some Film (2020) [x] a_b c-d e,f g!h #1 $2 'q' \"r\" *s+ t/u ~v @w"),
                q("q-special", "Café & co +1 a’b–c 100% 日本"),
                q("spaces", "  lead  and   trail  "),
                q("only-punct", " -._ "),
            ],
        },
        Group {
            name: "modes-b",
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("tv-rss", &[("t", "tvsearch")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt0320037")]),
                search("music-q", &[("t", "music"), ("q", "Some Album")]),
                search("book-q", &[("t", "book"), ("q", "Some Book")]),
                search("search-imdb", &[("t", "search"), ("imdbid", "tt0111161")]),
                search("search-cat-tv", &[("t", "search"), ("q", "Some Film"), ("cat", "5000")]),
            ],
        },
        Group {
            name: "modes-c",
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("movie-rss", &[("t", "movie")]),
                search("movie-q", &[("t", "movie"), ("q", "Some Film")]),
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt0111161")]),
                search("movie-imdb-q", &[("t", "movie"), ("imdbid", "tt0111161"), ("q", "Some Film")]),
                search("movie-imdb-bare", &[("t", "movie"), ("imdbid", "111161")]),
                search("movie-imdb-long", &[("t", "movie"), ("imdbid", "tt12345678")]),
                search("movie-q-dots", &[("t", "movie"), ("q", "Some.Film (2020)")]),
                search("movie-year", &[("t", "movie"), ("q", "Some Film"), ("year", "2020")]),
                search("movie-tmdb", &[("t", "movie"), ("tmdbid", "278"), ("q", "Some Film")]),
            ],
        },
        Group {
            name: "cats",
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&full()) },
                Step::Add { force: false },
                search("movies", &[("t", "search"), ("cat", "2000")]),
                search("movies-hd", &[("t", "search"), ("cat", "2040")]),
                search("movies-uhd", &[("t", "search"), ("cat", "2045")]),
                search("movies-sd", &[("t", "movie"), ("cat", "2030")]),
                search("tv", &[("t", "search"), ("cat", "5000")]),
                search("custom", &[("t", "search"), ("cat", "100001")]),
                search("part-mapped", &[("t", "search"), ("cat", "5000,2040")]),
                search("movie-cat", &[("t", "movie"), ("q", "Some Film"), ("cat", "2040")]),
            ],
        },
        Group {
            name: "paging",
            settings: creds(),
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
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&full()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "Some Film")]),
                search("movies", &[("t", "movie"), ("cat", "2040")]),
                Step::Stored,
                Step::Grab { item: 1 },
                Step::Test,
            ],
        },
        Group {
            name: "cookie-spaces",
            settings: vec![
                ("cookie", json!(format!("  PHPSESSID=x ;  {PASS} ; "))),
                ("userAgent", json!(format!(" {AGENT} "))),
            ],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
            ],
        },
        Group {
            name: "cookie-one",
            settings: vec![("cookie", json!(PASS)), ("userAgent", json!(AGENT))],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "cookie-attrs",
            settings: vec![
                (
                    "cookie",
                    json!(format!(
                        "PHPSESSID=x; path=/; {PASS}; domain=.pixelhd.me; expires=Thu, 01 Jan 2030 00:00:00 GMT"
                    )),
                ),
                ("userAgent", json!(AGENT)),
            ],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "cookie-repeat",
            settings: vec![("cookie", json!(format!("session=old; {PASS}"))), ("userAgent", json!(AGENT))],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "agent-wide",
            settings: vec![("cookie", json!(COOKIE)), ("userAgent", json!("Agént/1"))],
            steps: vec![Step::Site { site: site(&few()) }, Step::Add { force: false }],
        },
        Group {
            name: "cookie-refused",
            settings: creds(),
            steps: vec![
                Step::Site { site: refused() },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("rss", &[("t", "search")]),
                Step::Site { site: site(&few()) },
                search("after", &[("t", "search"), ("q", "Some Film")]),
                Step::Test,
            ],
        },
        Group {
            name: "cookie-ended",
            settings: creds(),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("first", &[("t", "search")]),
                Step::Site { site: refused() },
                search("ended", &[("t", "search"), ("q", "Some Film")]),
                Step::Grab { item: 0 },
                Step::Test,
            ],
        },
        Group {
            name: "add-empty",
            settings: creds(),
            steps: vec![Step::Site { site: site(&[]) }, Step::Add { force: false }],
        },
    ];
    let no_agent = vec![("cookie", json!(COOKIE))];
    let blank = vec![("cookie", json!("  ")), ("userAgent", json!("  "))];
    for (name, settings, force) in [
        ("add-none", Vec::new(), false),
        ("add-blank", blank, false),
        ("add-no-agent", no_agent, false),
        ("add-none-force", Vec::new(), true),
    ] {
        g.push(Group { name, settings, steps: vec![Step::Site { site: site(&few()) }, Step::Add { force }] });
    }
    let files: [(&'static str, Value); 8] = [
        ("grab-403", json!({"status": 403, "content_type": "text/html", "body": "<html>Forbidden</html>"})),
        ("grab-404", json!({"status": 404, "content_type": "text/html", "body": "<html>Not found</html>"})),
        ("grab-500", json!({"status": 500, "content_type": "text/html", "body": "<html>Error</html>"})),
        ("grab-html", json!({"status": 200, "content_type": HTML, "body": LOGIN_PAGE})),
        ("grab-bad", json!({"status": 200, "content_type": "application/x-bittorrent", "body": BAD_TORRENT})),
        (
            "grab-magnet",
            json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "magnet:?xt=urn:btih:0000000000000000000000000000000000000079&dn=x"]], "body": ""}),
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
        let mut s = site_all(PASS, search_route(200, HTML, &page(&few())), &few(), Some(route));
        if name == "grab-redirect" {
            s["routes"].as_array_mut().expect("routes").insert(0, json!({"path": "files/moved.torrent", "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
        }
        g.push(Group {
            name,
            settings: creds(),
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
            "text/html; charset=iso-8859-1",
            &page(&[film(
                301,
                "Caf\u{e9} Cr\u{e8}me",
                "2020",
                "tt0111161",
                vec![r(301, 3001, "1080p / MP4", "Nov 18 2026, 12:00")],
            )]),
        );
        route["body_latin1"] = json!(true);
        route
    };
    let failing: [(&'static str, Value); 19] = [
        ("e400", search_route(400, HTML, &page(&few()))),
        ("e403", search_route(403, HTML, "<html>Forbidden</html>")),
        ("e404", search_route(404, HTML, &page(&few()))),
        ("e429", search_route(429, HTML, "<html>Slow down</html>")),
        ("e500", search_route(500, HTML, "<html>Server Error</html>")),
        ("e503", search_route(503, HTML, "<html>Down</html>")),
        ("redirect-login", redirect("login.php")),
        ("redirect-other", redirect("index.php")),
        ("logged-out", search_route(200, HTML, LOGIN_PAGE)),
        ("maintenance", search_route(200, HTML, "<html>Site maintenance</html>")),
        (
            "no-results",
            search_route(
                200,
                HTML,
                &logged_in("<div class=\"box pad\"><h2>Your search did not match anything.</h2></div>"),
            ),
        ),
        ("empty-body", search_route(200, HTML, "")),
        ("json", search_route(200, "application/json", r#"{"status":"failure","error":"bad cookie"}"#)),
        ("no-type", search_route(200, "", &page(&few()))),
        ("latin1", latin1),
        (
            "utf8",
            search_route(
                200,
                HTML,
                &page(&[film(
                    302,
                    "Caf\u{e9} \u{65e5}\u{672c}",
                    "2020",
                    "tt0111161",
                    vec![r(302, 3002, "1080p / MP4", "Nov 18 2026, 12:00")],
                )]),
            ),
        ),
        (
            "utf8-type-latin1",
            search_route(
                200,
                "text/html; charset=iso-8859-1",
                &page(&[film(
                    303,
                    "Na\u{ef}ve",
                    "2020",
                    "tt0111161",
                    vec![r(303, 3003, "1080p / MP4", "Nov 18 2026, 12:00")],
                )]),
            ),
        ),
        (
            "login-form-and-results",
            search_route(
                200,
                HTML,
                &format!(
                    "<html><body>{}{}</body></html>",
                    LOGIN_PAGE.replace("<!DOCTYPE html>", ""),
                    groups_html(&few())
                ),
            ),
        ),
        ("full-page", search_route(200, HTML, &page(&full()))),
    ];
    for (name, route) in failing {
        g.push(Group {
            name,
            settings: creds(),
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
        ("title-entities", |r| {
            r.name = download_link(r.id) + &title_link(101, r.id, "Rock &amp; Roll &quot;Live&quot; “Quotes” ’n 1080p")
        }),
        ("title-spaces", |r| r.name = download_link(r.id) + &title_link(101, r.id, "  1080p   /  MP4  ")),
        ("title-nested", |r| r.name = download_link(r.id) + &title_link(101, r.id, "<b>1080p</b> / <i>MP4</i>")),
        ("title-blank", |r| r.name = download_link(r.id) + &title_link(101, r.id, "")),
        ("title-two-links", |r| {
            r.name = download_link(r.id) + &title_link(101, r.id, "1080p / MP4") + " " + &title_link(101, r.id, "again")
        }),
        ("title-link-first", |r| r.name = title_link(101, r.id, "1080p / MP4") + " " + &download_link(r.id)),
        ("details-rooted", |r| {
            r.name = format!("{}<a href=\"/torrents.php?id=101&amp;torrentid={}\">1080p</a>", download_link(r.id), r.id)
        }),
        ("details-absolute", |r| {
            r.name = format!(
                "{}<a href=\"https://pixelhd.me/torrents.php?id=101&amp;torrentid={}\">1080p</a>",
                download_link(r.id),
                r.id
            )
        }),
        ("details-elsewhere", |r| {
            r.name =
                format!("{}<a href=\"/torrents.php?id=101&amp;torrentid={}\">1080p</a>", download_link(r.id), r.id);
            r.files = "<a href=\"torrents.php?id=101&amp;torrentid=1001#files\">3</a>";
        }),
        ("download-none", |r| r.name = title_link(101, r.id, "1080p / MP4")),
        ("download-rooted", |r| {
            r.name = format!(
                "<a href=\"/torrents.php?{}\">DL</a> {}",
                file_query(r.id).replace('&', "&amp;"),
                title_link(101, r.id, "1080p / MP4")
            )
        }),
        ("download-absolute", |r| {
            r.name = format!(
                "<a href=\"{{BASE}}torrents.php?{}\">DL</a> {}",
                file_query(r.id).replace('&', "&amp;"),
                title_link(101, r.id, "1080p / MP4")
            )
        }),
        ("download-elsewhere", |r| {
            r.name = title_link(101, r.id, "1080p / MP4");
            r.files = "<a href=\"torrents.php?action=download&amp;id=1001&amp;authkey=dredgr-auth-fake-0011&amp;torrent_pass=dredgr-pass-fake-0000-0011\">3</a>";
        }),
        ("class-only", |r| r.class = "group_torrent"),
        ("class-other", |r| r.class = "torrent_row"),
        ("time-tooltip", |r| {
            r.time = "<span class=\"time tooltip\" title=\"Nov 21 2026, 18:45\">1 week ago</span>".into()
        }),
        ("time-no-title", |r| r.time = "<span class=\"time\">3 hours ago</span>".into()),
        ("time-text", |r| r.time = "2 days, 4 hours ago".into()),
        ("time-just-now", |r| r.time = "<span class=\"time\" title=\"bad\">Just now</span>".into()),
        ("time-unit-unknown", |r| r.time = "<span class=\"time\" title=\"bad\">2 fortnights ago</span>".into()),
        ("time-blank", |r| r.time = String::new()),
        ("time-day-one", |r| r.time = time("Nov 1 2026, 08:05", "4 weeks ago")),
        ("time-lower", |r| r.time = time("nov 21 2026, 18:45", "1 week ago")),
        ("time-seconds", |r| r.time = time("Nov 21 2026, 18:45:30", "1 week ago")),
        ("time-spaces", |r| r.time = time("  Nov 21 2026, 18:45  ", "1 week ago")),
        ("time-full-month", |r| r.time = time("November 21 2026, 18:45", "1 week ago")),
        ("time-feb-30", |r| r.time = time("Feb 30 2026, 10:00", "9 months ago")),
        ("time-iso", |r| r.time = time("2026-11-21 18:45:00", "1 week ago")),
        ("size-mib", |r| r.size = "1,234.56 MiB"),
        ("size-tb", |r| r.size = "1.5 TB"),
        ("size-bytes", |r| r.size = "123456 B"),
        ("size-text", |r| r.size = "unknown"),
        ("size-blank", |r| r.size = ""),
        ("size-break", |r| r.size = "8.74<br>GB"),
        ("seeders-text", |r| r.seeders = "-"),
        ("leechers-text", |r| r.leechers = "n/a"),
        ("grabs-text", |r| r.grabs = "---"),
        ("counts-commas", |r| {
            r.seeders = "1,234";
            r.leechers = " 5 ";
            r.grabs = "12,345";
        }),
        ("counts-linked", |r| {
            r.seeders = "<a href=\"torrents.php?action=peers&amp;id=1\"><span class=\"seeders\">7</span></a>";
            r.leechers = "<a href=\"torrents.php?action=peers&amp;id=1\">2</a>";
        }),
        ("seeders-big", |r| r.seeders = "3000000000"),
        ("grabs-big", |r| r.grabs = "3000000000"),
    ];
    for (name, change) in variants {
        let mut gs = full();
        change(&mut gs[0].rows[0]);
        g.push(variant_group(name, site(&gs)));
    }
    let heads: Vec<GroupVariant> = vec![
        ("head-none", |g| g.head = "Some Film [2020]".into()),
        ("head-no-year", |g| g.head = "<a href=\"torrents.php?id=101\" title=\"View Torrent\">Some Film</a>".into()),
        ("head-entities", |g| g.head = head(101, "Rock &amp; Roll: &quot;Live&quot;", "2020")),
        ("head-spaces", |g| g.head = format!("  {}  ", head(101, " Some  Film ", " 2020"))),
        ("head-nested", |g| {
            g.head = format!(
                "<span class=\"director\">Some Director - </span>{} <span class=\"tags\">[Drama]</span>",
                head(101, "Some Film", "2020")
            )
        }),
        ("head-title-other", |g| {
            g.head = "<a href=\"torrents.php?id=101\" title=\"View\">Some Film</a> [2020 ]".into()
        }),
        ("imdb-none", |g| g.imdb = String::new()),
        ("imdb-query", |g| g.imdb = imdb_link("https://www.imdb.com/title/tt0111161/?ref_=fn_al_tt_1")),
        ("imdb-no-slash", |g| g.imdb = imdb_link("https://www.imdb.com/title/tt0111161")),
        ("imdb-short", |g| g.imdb = imdb_link("https://www.imdb.com/title/tt111161/")),
        ("imdb-long", |g| g.imdb = imdb_link("https://www.imdb.com/title/tt12345678/")),
        ("imdb-sub-page", |g| g.imdb = imdb_link("https://www.imdb.com/title/tt0111161/reviews")),
        ("imdb-mobile", |g| g.imdb = imdb_link("https://m.imdb.com/title/tt0111161/")),
        ("imdb-text", |g| g.imdb = imdb_link("https://www.imdb.com/title/ttabc/")),
        ("imdb-zero", |g| g.imdb = imdb_link("https://www.imdb.com/title/tt0000000/")),
        ("imdb-two", |g| {
            g.imdb = format!(
                "{} {}",
                imdb_link("https://www.imdb.com/title/tt0068646/"),
                imdb_link("https://www.imdb.com/title/tt0111161/")
            )
        }),
    ];
    for (name, change) in heads {
        let mut gs = full();
        change(&mut gs[0]);
        g.push(variant_group(name, site(&gs)));
    }
    let all = full();
    let stray = format!("<table>{}</table>", row(&r(105, 1050, "Stray 1080p", "Nov 01 2026, 00:00")));
    let shapes: [(&'static str, String); 8] = [
        ("row-twice", page(&{
            let mut gs = full();
            let again = gs[0].rows[0].clone();
            gs[1].rows.push(again);
            gs
        })),
        ("row-short", page(&{
            let mut gs = full();
            gs[0].rows.insert(0, R { name: title_link(101, 1009, "Short"), ..r(101, 1009, "", "") });
            gs
        }).replacen("<td class=\"number_column nobr\">8.74 GB</td><td class=\"number_column\">3</td><td class=\"number_column\">40</td><td class=\"number_column\">12</td><td class=\"number_column\">3</td>", "", 1)),
        ("group-empty", page(&{
            let mut gs = full();
            gs[1].rows.clear();
            gs
        })),
        ("rows-outside", logged_in(&format!("{stray}<div class=\"browseResults\">{}</div>", groups_html(&all)))),
        ("poster-nested", logged_in(&format!("<div class=\"browsePoster\"><strong>{}</strong>{}</div>", head(100, "Outer", "2000"), groups_html(&all[..1])))),
        ("no-header-row", page(&all).replace(HEADER, "")),
        ("thead", page(&all).replace(HEADER, &format!("<thead>{HEADER}</thead><tbody>")).replace("</table></div></div>", "</tbody></table></div></div>")),
        ("list-view", logged_in(&format!("<table id=\"torrent_table\">{HEADER}{}</table>", all.iter().flat_map(|g| g.rows.iter().map(row)).collect::<String>()))),
    ];
    for (name, body) in shapes {
        g.push(variant_group(name, site_all(PASS, search_route(200, HTML, &body), &all, None)));
    }
    g
}

type Variant = (&'static str, fn(&mut R));

type GroupVariant = (&'static str, fn(&mut G));

fn variant_group(case: &'static str, site_then: Value) -> Group {
    Group {
        name: case,
        settings: creds(),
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
        settings: creds(),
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
        group("c-refused", refused()),
        group("c-time-bad", {
            let mut gs = few();
            gs[0].rows[0].time = "<span class=\"time\" title=\"bad\">2 fortnights ago</span>".into();
            site(&gs)
        }),
    ]
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::{Phase, digest};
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
            "the model changed: `cargo xt compare native pixelhd`"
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

    /// Prowlarr's requests (what dredgr's PiXELHD is built on).
    #[test]
    fn pixelhd_asks_as_observed() {
        let doc = golden(Phase::Cases);
        let one = |g: &str, case: &str| asked(step(&doc, g, "search", Some(case)));
        assert_eq!(one("modes-a", "rss"), ["GET /torrents.php?order_by=time&order_way=desc 200"]);
        assert_eq!(one("modes-b", "tv-q"), Vec::<String>::new());
        assert_eq!(one("paging", "page-2"), Vec::<String>::new());
        let rss = &step(&doc, "rows", "search", Some("rss"))["upstream"][0];
        assert!(
            rss["headers"]
                .as_array()
                .expect("headers")
                .iter()
                .any(|h| h[0] == "user-agent" && h[1].as_str() == Some(super::AGENT))
        );
    }
}
