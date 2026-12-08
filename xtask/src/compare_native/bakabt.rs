//! BakaBT: the model of its pages and the case table. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/BakaBT.cs` speaks it: a login by form, `GET
//! <base>login.php` for its `loginKey`, then `POST <base>login.php` with `loginKey`, `username`,
//! `password` and `returnto=/index.php` and the login page's cookies, redirects followed;
//! a page holding `loginForm` means the session is gone. A search is `GET
//! <base>browse.php?only=0[&hentai=1]&incomplete=1&lossless=1&hd=1&multiaudio=1&bonus=1&reorder=1
//! &q=<term>` (a trailing episode number cut from the term), answered with an HTML page whose
//! `.torrents tr.torrent` and `tr.torrent_alt` rows hold the torrents: `td.category span[title]`
//! (an alternative version's row inherits the category above it), `a.title` / `a.alt_title`
//! (`Romaji | English (info) [info]`, one release per name), `span.tags`, `span.freeleech`,
//! `.size`, `.added` (`dd MMM 'yy`, `Today`, `Yesterday`), `.peers` (`<grabs> / <a>seeders</a> /
//! <a>leechers</a>`). A release's link is the first `.peers a`'s page; a grab fetches it with the
//! session and then the page's `.download_link`. No account and no public page of the site: the
//! markup beyond what Prowlarr's parser reads is assumed (a login answered `302` to `index.php`
//! with the session cookie; pages without one `302` to `login.php`, whose form is `loginForm`).

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "bakabt",
    implementation: "BakaBT",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

pub(super) const USER: &str = "dredgr-user";
pub(super) const PASS: &str = "dredgr-pass-fake-0000-0005";
/// The login page's key and the cookie it sets.
pub(super) const KEY: &str = "dredgr-key-fake-0001";
pub(super) const PRE: &str = "bbt_pre=dredgr-pre-fake-0001";
/// The session cookie the login hands out, and another for a session renewed.
pub(super) const SESSION: &str = "bbt_session=dredgr-session-fake-0001";
pub(super) const SESSION2: &str = "bbt_session=dredgr-session-fake-0002";

pub(super) const LOGIN: &str = "login.php";
pub(super) const BROWSE: &str = "browse.php";

const HTML: &str = "text/html; charset=utf-8";

pub(super) fn creds(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("username", json!(USER)), ("password", json!(PASS))];
    s.extend(extra.iter().cloned());
    s
}

/// A row of the browse page.
#[derive(Clone)]
pub(super) struct Row {
    pub id: u32,
    /// The title link's inner HTML.
    pub title: String,
    /// An alternative version's row (`tr.torrent_alt`, `a.alt_title`).
    pub alt: bool,
    /// The category icon's `title`; `None`: an empty category cell; `Some("-")`: no category
    /// cell at all.
    pub cat: Option<String>,
    /// `span.tags`' inner HTML; `None`: no such element.
    pub tags: Option<String>,
    pub free: bool,
    /// `.added`'s inner HTML; `None`: no such element.
    pub added: Option<String>,
    /// `.size`'s inner HTML; `None`: no such element.
    pub size: Option<String>,
    /// `.peers`' text before its first link (`140 / `); the whole cell when `peers_raw`.
    pub grabs: String,
    pub seeders: String,
    pub leechers: String,
    /// The whole `.peers` cell's inner HTML instead of the usual one.
    pub peers_raw: Option<String>,
    /// The title link's `href`; `None`: `torrent/<id>/<slug>`.
    pub href: Option<String>,
    /// The peers links' `href`; `None`: `torrent/<id>/<slug>`.
    pub peers: Option<String>,
}

pub(super) fn row(id: u32, title: &str, cat: Option<&str>, added: &str) -> Row {
    Row {
        id,
        title: title.to_string(),
        alt: false,
        cat: cat.map(str::to_string),
        tags: Some("BD, 1080p, Dual Audio".into()),
        free: false,
        added: Some(added.to_string()),
        size: Some("8.00 GB".into()),
        grabs: "140".into(),
        seeders: "25".into(),
        leechers: "4".into(),
        peers_raw: None,
        href: None,
        peers: None,
    }
}

fn alt(id: u32, title: &str, added: &str) -> Row {
    let mut r = row(id, title, None, added);
    r.alt = true;
    r
}

pub(super) fn details(id: u32) -> String {
    format!("torrent/{id}/release-{id}")
}

/// A torrent's file path, as its details page links it.
pub(super) fn file(id: u32) -> String {
    format!("download/{id}/dredgr-fake/release-{id}.torrent")
}

fn row_html(r: &Row) -> String {
    let class = if r.alt { "torrent_alt" } else { "torrent" };
    let title_class = if r.alt { "alt_title" } else { "title" };
    let href = r.href.clone().unwrap_or_else(|| details(r.id));
    let peers = r.peers.clone().unwrap_or_else(|| details(r.id));
    let cat = match r.cat.as_deref() {
        Some("-") => String::new(),
        Some(c) => format!("<td class=\"category\"><span class=\"icon cat\" title=\"{c}\"></span></td>"),
        None => "<td class=\"category\"></td>".into(),
    };
    let free = if r.free { " <span class=\"freeleech\">Freeleech</span>" } else { "" };
    let tags = r.tags.as_ref().map(|t| format!(" <span class=\"tags\">{t}</span>")).unwrap_or_default();
    let added = r.added.as_ref().map(|a| format!("<td class=\"added\">{a}</td>")).unwrap_or_else(|| "<td></td>".into());
    let size = r.size.as_ref().map(|s| format!("<td class=\"size\">{s}</td>")).unwrap_or_else(|| "<td></td>".into());
    let peers_cell = r.peers_raw.clone().unwrap_or_else(|| {
        format!("{} / <a href=\"{peers}\">{}</a> / <a href=\"{peers}\">{}</a>", r.grabs, r.seeders, r.leechers)
    });
    format!(
        "<tr class=\"{class}\">{cat}<td class=\"name\"><a class=\"{title_class}\" href=\"{href}\">{}</a>{free}{tags}</td>{added}{size}<td class=\"peers\">{peers_cell}</td></tr>\n",
        r.title
    )
}

/// The browse page with `rows`, logged in.
pub(super) fn page(rows: &[Row]) -> String {
    let mut out = String::from(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>BakaBT</title></head><body>\n<div id=\"userbar\"><a href=\"user/1234/dredgr-user\">dredgr-user</a> <a href=\"logout.php\">Logout</a></div>\n<table class=\"torrents\">\n<tr><th>Category</th><th>Name</th><th>Added</th><th>Size</th><th>Peers</th></tr>\n",
    );
    for r in rows {
        out.push_str(&row_html(r));
    }
    out.push_str("</table>\n</body></html>\n");
    out
}

/// The login page: its form (`loginForm`) and key; `error` an error box above it.
pub(super) fn login_page(error: Option<&str>) -> String {
    let error = error.map(|e| format!("<div id=\"loginError\">{e}</div>")).unwrap_or_default();
    format!(
        "<!DOCTYPE html><html><head><title>BakaBT :: Login</title></head><body>{error}<form id=\"loginForm\" action=\"login.php\" method=\"post\"><input type=\"hidden\" name=\"loginKey\" value=\"{KEY}\"><input name=\"username\"><input name=\"password\" type=\"password\"><input type=\"hidden\" name=\"returnto\" value=\"/index.php\"></form></body></html>"
    )
}

/// The rows of the `rows` group, in the site's order: every branch of Prowlarr's parser
/// (alternative versions inheriting the category, names split at ` | `, titles with and without
/// `Season`, every category, an unknown one, the date shapes, freeleech, `k` grabs).
pub(super) fn rows() -> Vec<Row> {
    let mut r = vec![
        row(5101, "Shingeki no Kyojin | Attack on Titan [BD 1080p] (2013)", Some("Anime Series"), "22 Jul '15"),
        alt(5102, "Shingeki no Kyojin | Attack on Titan (2013) [DVD 480p]", "21 Jul '15"),
        row(5103, "Kimi no Na wa. | Your Name. (2016) [BD 1080p]", Some("Anime Movie"), "3 Nov '16"),
        row(5104, "Some Soundtrack Collection [FLAC]", Some("Soundtrack"), "Today"),
        row(5105, "Some Manga Vol 1-10", Some("Manga"), "Yesterday"),
        row(5106, "Caf&eacute; &amp; Sp&eacute;cial | Cafe Season 2 (2020) [WEB 720p]", Some("OVA"), "01 Jan '20"),
        row(5107, "Live Show (2019) [1080p]", Some("Live Action"), "15 Mar '49"),
        row(5108, "Some Artbook (2018)", Some("Artbook"), "15 Mar '50"),
        row(5109, "Some Music Clip [1080p]", Some("Music Video"), "31 Dec '99"),
        row(5110, "Raito Noberu | Light Novel [EPUB]", Some("Light Novel"), "9 Feb '21"),
        row(5111, "Unknown Kind Show [720p]", Some("Something Else"), "10 Oct '10"),
        alt(5112, "Unknown Kind Show [480p]", "10 Oct '10"),
        row(5113, "Ichi | Ni | San (2001) [DVD]", Some("anime series"), "05 May '05"),
        row(5114, "(Paren First) Title [x]", Some("Anime Series"), "06 Jun '06"),
        row(5115, "  Spaced   Title   [720p]  ", Some("OVA"), "07 Jul '07"),
        row(5116, "No Info Title", Some("Anime Movie"), "08 Aug '08"),
        row(5117, "Season Show Season 3 [BD]", Some("Anime Series"), "Today"),
        row(5118, "Hentai Show [720p]", Some("Hentai"), "11 Nov '11"),
    ];
    r[2].free = true;
    r[4].free = true;
    r[3].size = Some("700.5 MB".into());
    r[4].size = Some("1,024.40 KB".into());
    r[5].size = Some("1.5 TB".into());
    r[6].size = Some("999 B".into());
    r[6].grabs = "2k".into();
    r[7].grabs = "0".into();
    r[7].seeders = "0".into();
    r[7].leechers = "0".into();
    r[8].tags = None;
    r[9].tags = Some("<b>EPUB</b> &amp; more".into());
    r
}

fn few() -> Vec<Row> {
    rows()[..3].to_vec()
}

/// The route of every search answered `status` with `body`, needing the session.
pub(super) fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": BROWSE, "status": status, "content_type": content_type, "body": body, "needs_session": true})
}

/// The login: `302` to `index.php` with the session cookie when the key was sent.
pub(super) fn login_ok() -> Value {
    json!({"method": "POST", "path": LOGIN, "body_has": format!("loginKey={KEY}"), "status": 302, "content_type": HTML, "headers": [["Location", "index.php"]], "body": "", "login": true})
}

/// A login the site refuses: the login page again with its error.
pub(super) fn login_wrong() -> Value {
    json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": login_page(Some("Invalid username or password"))})
}

fn login_page_route() -> Value {
    json!({"method": "GET", "path": LOGIN, "status": 200, "content_type": HTML, "headers": [["Set-Cookie", format!("{PRE}; path=/")]], "body": login_page(None)})
}

fn details_page(file: &str) -> String {
    format!(
        "<!DOCTYPE html><html><body><div id=\"torrent\"><h1>Release</h1><a class=\"download_link\" href=\"{file}\">Download torrent</a></div></body></html>"
    )
}

/// The site with `login` its login, `cookie` its session, `search` the answer to every search,
/// each row's details page and file needing the session (`grab`: routes put first), pages
/// without the session `302` to `login.php`.
pub(super) fn site_full(login: Value, cookie: &str, search: Value, grab: Vec<Value>) -> Value {
    let index = json!({"method": "GET", "path": "index.php", "status": 200, "content_type": HTML, "body": "<html><body><a href=\"logout.php\">Logout</a> Welcome</body></html>", "needs_session": true});
    let mut routes = grab;
    routes.extend([login, login_wrong(), login_page_route(), index, search]);
    for r in rows() {
        routes.push(json!({"method": "GET", "path": details(r.id), "status": 200, "content_type": HTML, "body": details_page(&file(r.id)), "needs_session": true}));
        routes.push(json!({"method": "GET", "path": file(r.id), "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT, "needs_session": true}));
    }
    json!({"kind": "json", "total": 0, "routes": routes,
        "session": {"cookie": cookie, "logged_out": {"status": 302, "content_type": HTML, "headers": [["Location", "login.php?returnto=%2Fbrowse.php"]], "body": ""}}})
}

pub(super) fn site_with(search: Value) -> Value {
    site_full(login_ok(), SESSION, search, Vec::new())
}

pub(super) fn site(rows: &[Row]) -> Value {
    site_with(search_route(200, HTML, &page(rows)))
}

fn groups() -> Vec<Group> {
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
                search("keyword", &[("t", "search"), ("q", "Attack on Titan")]),
                search("q-special", &[("t", "search"), ("q", "Café & co +1 \"quoted\" a’b–c 100% (x) [y]")]),
                search("spaces", &[("t", "search"), ("q", "  lead  and   trail  ")]),
                search("q-episode", &[("t", "search"), ("q", "Some Show 12")]),
                search("q-episode-e", &[("t", "search"), ("q", "Some Show E12")]),
            ],
        },
        Group {
            name: "modes-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("q-episode-lower", &[("t", "search"), ("q", "Some Show e05")]),
                search("q-two-numbers", &[("t", "search"), ("q", "Show 2 12")]),
                search("q-number-only", &[("t", "search"), ("q", "12")]),
                search("q-episode-text", &[("t", "search"), ("q", "Some Show E12a")]),
                search("q-episode-space", &[("t", "search"), ("q", "Some Show 12 ")]),
                search("q-episode-wide", &[("t", "search"), ("q", "Some Show ١٢")]),
                search("q-ep-two-spaces", &[("t", "search"), ("q", "Some  Show  12")]),
                search("q-season-word", &[("t", "search"), ("q", "Some Show S01")]),
            ],
        },
        Group {
            name: "modes-c",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("tv-rss", &[("t", "tvsearch")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "Some Show")]),
                search("tv-season", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1")]),
                search("tv-season-ep", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
                search("tv-ep-only", &[("t", "tvsearch"), ("q", "Some Show"), ("ep", "12")]),
                search("tv-q-episode", &[("t", "tvsearch"), ("q", "Some Show 12")]),
                search("tv-daily", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "2024"), ("ep", "11/05")]),
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt0320037"), ("q", "Some Show")]),
            ],
        },
        Group {
            name: "modes-d",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("movie-rss", &[("t", "movie")]),
                search("movie-q", &[("t", "movie"), ("q", "Your Name: The Movie (2016)")]),
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt5311514")]),
                search("music", &[("t", "music"), ("q", "Some Soundtrack")]),
                search("music-rss", &[("t", "music")]),
                search("book", &[("t", "book"), ("q", "Some Manga: Part 2")]),
                search("book-rss", &[("t", "book")]),
                search("tv-season-only", &[("t", "tvsearch"), ("season", "3")]),
            ],
        },
        Group {
            name: "filter",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                search("none", &[("t", "search"), ("q", "zzz")]),
                search("one", &[("t", "search"), ("q", "titan")]),
                search("tv", &[("t", "tvsearch"), ("q", "zzz"), ("season", "1"), ("ep", "2")]),
                search("movie", &[("t", "movie"), ("q", "zzz")]),
            ],
        },
        Group {
            name: "cats-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                search("anime", &[("t", "search"), ("cat", "5070")]),
                search("tv", &[("t", "search"), ("cat", "5000")]),
                search("movies", &[("t", "search"), ("cat", "2000")]),
                search("audio", &[("t", "music"), ("cat", "3000")]),
                search("books", &[("t", "book"), ("cat", "7000")]),
            ],
        },
        Group {
            name: "cats-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                search("custom", &[("t", "search"), ("cat", "100001")]),
                search("custom-ova", &[("t", "search"), ("cat", "100002")]),
                search("unmapped", &[("t", "search"), ("cat", "6010")]),
                search("part-mapped", &[("t", "search"), ("cat", "6010,7030")]),
                search("q-cat", &[("t", "search"), ("q", "show"), ("cat", "5070")]),
            ],
        },
        // The site has no pages.
        Group {
            name: "paging",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                search("limit-offset", &[("t", "search"), ("limit", "20"), ("offset", "40")]),
                search("offset-only", &[("t", "search"), ("offset", "50")]),
                search("offset-small", &[("t", "search"), ("limit", "100"), ("offset", "1")]),
                search("limit-small", &[("t", "search"), ("q", "show"), ("limit", "2")]),
                search("limit-0", &[("t", "search"), ("limit", "0")]),
            ],
        },
        Group {
            name: "rows",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                Step::Grab { item: 2 },
                search("tv", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
            ],
        },
        Group {
            name: "romaji",
            settings: creds(&[("addRomajiTitle", json!(true))]),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 1 },
            ],
        },
        Group {
            name: "season",
            settings: creds(&[("appendSeason", json!(true))]),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("tv", &[("t", "tvsearch"), ("q", "Attack on Titan")]),
            ],
        },
        Group {
            name: "romaji-season",
            settings: creds(&[("addRomajiTitle", json!(true)), ("appendSeason", json!(true))]),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "freeleech",
            settings: creds(&[("freeleechOnly", json!(true))]),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "your name")]),
            ],
        },
        Group {
            name: "freeleech-none",
            settings: creds(&[("freeleechOnly", json!(true))]),
            steps: vec![
                Step::Site { site: site(&rows()[..2]) },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "adult",
            settings: creds(&[("adultContent", json!(true))]),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "Hentai Show 3")]),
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
                search("second", &[("t", "search"), ("q", "Attack on Titan")]),
                Step::Site {
                    site: site_full(login_ok(), SESSION2, search_route(200, HTML, &page(&few())), Vec::new()),
                },
                search("renewed", &[("t", "search"), ("q", "Attack on Titan")]),
                Step::Stored,
                Step::Grab { item: 0 },
                Step::Test,
            ],
        },
        Group {
            name: "login-grab",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Site {
                    site: site_full(login_ok(), SESSION2, search_route(200, HTML, &page(&few())), Vec::new()),
                },
                Step::Grab { item: 0 },
                search("after", &[("t", "search"), ("q", "Attack on Titan")]),
                Step::Grab { item: 0 },
            ],
        },
        Group {
            name: "login-200",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_full(
                        json!({"method": "POST", "path": LOGIN, "body_has": format!("loginKey={KEY}"), "status": 200, "content_type": HTML, "body": "<html><body><a href=\"logout.php\">Logout</a></body></html>", "login": true}),
                        SESSION,
                        search_route(200, HTML, &page(&few())),
                        Vec::new(),
                    ),
                },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "login-no-key",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_full(
                        json!({"method": "POST", "path": LOGIN, "body_has": "returnto=", "status": 302, "content_type": HTML, "headers": [["Location", "index.php"]], "body": "", "login": true}),
                        SESSION,
                        search_route(200, HTML, &page(&few())),
                        vec![
                            json!({"method": "GET", "path": LOGIN, "status": 200, "content_type": HTML, "body": "<html><body><form id=\"loginForm\" action=\"login.php\" method=\"post\"><input name=\"username\"></form></body></html>"}),
                        ],
                    ),
                },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "login-page-fails",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_full(
                        login_ok(),
                        SESSION,
                        search_route(200, HTML, &page(&few())),
                        vec![
                            json!({"method": "GET", "path": LOGIN, "status": 500, "content_type": HTML, "body": "<html>Error</html>"}),
                        ],
                    ),
                },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "creds-escape",
            settings: vec![("username", json!(" dredgr user&=+é ")), ("password", json!("p@ss w&rd=+%;é"))],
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
                    site: site_full(login_wrong(), SESSION, search_route(200, HTML, &page(&few())), Vec::new()),
                },
                Step::Add { force: false },
                Step::Site { site: site(&few()) },
                Step::Retry,
                Step::Site {
                    site: site_full(login_wrong(), SESSION2, search_route(200, HTML, &page(&few())), Vec::new()),
                },
                search("after", &[("t", "search"), ("q", "Attack on Titan")]),
                Step::Test,
            ],
        },
        Group {
            name: "login-wrong-force",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_full(login_wrong(), SESSION, search_route(200, HTML, &page(&few())), Vec::new()),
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
    let logins: [(&'static str, Value); 6] = [
        (
            "login-500",
            json!({"method": "POST", "path": LOGIN, "status": 500, "content_type": HTML, "body": "<html>Error</html>"}),
        ),
        (
            "login-403",
            json!({"method": "POST", "path": LOGIN, "status": 403, "content_type": HTML, "body": "<html>Forbidden</html>"}),
        ),
        (
            "login-429",
            json!({"method": "POST", "path": LOGIN, "status": 429, "content_type": HTML, "body": "<html>Slow down</html>"}),
        ),
        (
            "login-error-class",
            json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": "<html><body><p class=\"error\">  You are banned  </p><form id=\"loginForm\"></form></body></html>"}),
        ),
        (
            "login-form-no-error",
            json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": "<html><body><form id=\"loginForm\"></form></body></html>"}),
        ),
        (
            "login-no-cookie",
            json!({"method": "POST", "path": LOGIN, "status": 302, "content_type": HTML, "headers": [["Location", "index.php"]], "body": ""}),
        ),
    ];
    for (name, login) in logins {
        let s = site_full(login, SESSION, search_route(200, HTML, &page(&few())), Vec::new());
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: s },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("rss", &[("t", "search")]),
            ],
        });
    }
    let first = 5101;
    let detail = |status: u16, body: &str| json!({"method": "GET", "path": details(first), "status": status, "content_type": HTML, "body": body, "needs_session": true});
    let filed = |v: Value| {
        let mut v = v;
        v["method"] = json!("GET");
        v["path"] = json!(file(first));
        v["needs_session"] = json!(true);
        v
    };
    let grabs: Vec<(&'static str, Vec<Value>)> = vec![
        ("grab-no-link", vec![detail(200, "<html><body><h1>Release</h1></body></html>")]),
        ("grab-link-empty", vec![detail(200, &details_page(""))]),
        ("grab-link-slash", vec![detail(200, &details_page(&format!("/{}", file(first))))]),
        (
            "grab-link-entities",
            vec![
                detail(200, &details_page("download/5101/a&amp;b/release-5101.torrent")),
                json!({"method": "GET", "path": "download/5101/a&b/release-5101.torrent", "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT, "needs_session": true}),
            ],
        ),
        ("grab-details-404", vec![detail(404, &details_page(&file(first)))]),
        ("grab-details-500", vec![detail(500, "<html>Error</html>")]),
        ("grab-details-login", vec![detail(200, &login_page(None))]),
        ("grab-file-404", vec![filed(json!({"status": 404, "content_type": HTML, "body": "<html>Not found</html>"}))]),
        ("grab-file-500", vec![filed(json!({"status": 500, "content_type": HTML, "body": "<html>Error</html>"}))]),
        ("grab-file-html", vec![filed(json!({"status": 200, "content_type": HTML, "body": login_page(None)}))]),
        (
            "grab-file-bad",
            vec![filed(json!({"status": 200, "content_type": "application/x-bittorrent", "body": BAD_TORRENT}))],
        ),
        (
            "grab-file-magnet",
            vec![filed(
                json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "magnet:?xt=urn:btih:0000000000000000000000000000000000000088&dn=x"]], "body": ""}),
            )],
        ),
        (
            "grab-file-redirect",
            vec![
                filed(
                    json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "{BASE}files/moved.torrent"]], "body": ""}),
                ),
                json!({"path": "files/moved.torrent", "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}),
            ],
        ),
        (
            "grab-details-redirect",
            vec![
                json!({"method": "GET", "path": details(first), "status": 302, "content_type": HTML, "headers": [["Location", "{BASE}torrent/5101/moved"]], "body": "", "needs_session": true}),
                json!({"method": "GET", "path": "torrent/5101/moved", "status": 200, "content_type": HTML, "body": details_page(&file(first)), "needs_session": true}),
            ],
        ),
    ];
    for (name, routes) in grabs {
        let s = site_full(login_ok(), SESSION, search_route(200, HTML, &page(&few())), routes);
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
                search("after", &[("t", "search"), ("q", "Attack on Titan")]),
            ],
        });
    }
    let redirect = |to: &str| json!({"method": "GET", "path": BROWSE, "status": 302, "content_type": HTML, "headers": [["Location", to]], "body": "", "needs_session": true});
    let failing: Vec<(&'static str, Value)> = vec![
        ("e400", search_route(400, HTML, "<html>Bad request</html>")),
        ("e401", search_route(401, HTML, "<html>Unauthorized</html>")),
        ("e403", search_route(403, HTML, "<html>Forbidden</html>")),
        ("e403-rows", search_route(403, HTML, &page(&few()))),
        ("e404", search_route(404, HTML, "<html>Not found</html>")),
        ("e429", search_route(429, HTML, "<html>Too many requests</html>")),
        ("e500", search_route(500, HTML, "<html>Server Error</html>")),
        ("e503", search_route(503, HTML, "<html>Service unavailable</html>")),
        ("login-page", search_route(200, HTML, &login_page(None))),
        ("login-word", search_route(200, HTML, &format!("{}<!-- loginForm -->", page(&few())))),
        ("redirect-login", redirect("login.php?returnto=%2Fbrowse.php")),
        ("redirect-page", redirect("{BASE}browse2.php")),
        (
            "no-table",
            search_route(200, HTML, "<html><body><a href=\"logout.php\">Logout</a><p>Maintenance</p></body></html>"),
        ),
        ("no-rows", search_route(200, HTML, &page(&[]))),
        ("empty-body", search_route(200, HTML, "")),
        ("json", search_route(200, "application/json", "{\"torrents\": []}")),
        (
            "latin1",
            json!({"method": "GET", "path": BROWSE, "status": 200, "content_type": "text/html; charset=iso-8859-1", "body": page(&[row(5101, "Caf\u{e9} Show [720p]", Some("OVA"), "01 Jan '20")]), "body_latin1": true, "needs_session": true}),
        ),
        (
            "no-charset",
            search_route(200, "text/html", &page(&[row(5101, "Café Show [720p]", Some("OVA"), "01 Jan '20")])),
        ),
    ];
    for (name, route) in failing {
        let mut s = site_with(route);
        if name == "redirect-page" {
            s["routes"].as_array_mut().expect("routes").push(json!({"method": "GET", "path": "browse2.php", "status": 200, "content_type": HTML, "body": page(&few()), "needs_session": true}));
        }
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: s },
                search("keyword", &[("t", "search"), ("q", "Attack on Titan")]),
                Step::Site { site: site(&few()) },
                search("after", &[("t", "search"), ("q", "Attack on Titan")]),
            ],
        });
    }
    // Each shape in a group of its own: a failure backs the indexer off.
    type Change = fn(&mut Row);
    let variants: Vec<(&'static str, Change)> = vec![
        ("cat-none", |r| r.cat = None),
        ("cat-cell-none", |r| r.cat = Some("-".into())),
        ("cat-empty", |r| r.cat = Some(String::new())),
        ("cat-spaces", |r| r.cat = Some(" Anime Movie ".into())),
        ("cat-upper", |r| r.cat = Some("ANIME MOVIE".into())),
        ("title-empty", |r| r.title = String::new()),
        ("title-bars", |r| r.title = " | [x]".into()),
        ("title-bar-tight", |r| r.title = "Romaji|English [x]".into()),
        ("title-bar-double", |r| r.title = "Romaji | | English [x]".into()),
        ("title-bracket-in-name", |r| r.title = "Name (TV) | Other [x]".into()),
        ("title-html", |r| r.title = "<b>Bold</b> &lt;Name&gt; | Other [x]".into()),
        ("title-wide", |r| r.title = "進撃の巨人 | Attack on Titan [BD]".into()),
        ("title-newline", |r| r.title = "Some\nShow | Other\tName [x]".into()),
        ("title-season-lower", |r| r.title = "Show season 2 [x]".into()),
        ("title-del", |r| r.title = "Show\u{7f} Name [x]".into()),
        ("tags-none", |r| r.tags = None),
        ("tags-empty", |r| r.tags = Some(String::new())),
        ("added-none", |r| r.added = None),
        ("added-empty", |r| r.added = Some(String::new())),
        ("added-spaces", |r| r.added = Some(" 22 Jul '15 ".into())),
        ("added-two-spaces", |r| r.added = Some("22  Jul '15".into())),
        ("added-no-quote", |r| r.added = Some("22 Jul 15".into())),
        ("added-year4", |r| r.added = Some("22 Jul 2015".into())),
        ("added-lower", |r| r.added = Some("22 jul '15".into())),
        ("added-long-month", |r| r.added = Some("22 July '15".into())),
        ("added-iso", |r| r.added = Some("2015-07-22".into())),
        ("added-today-upper", |r| r.added = Some("TODAY".into())),
        ("added-today-space", |r| r.added = Some(" Today".into())),
        ("added-ago", |r| r.added = Some("2 hours ago".into())),
        ("added-bad-day", |r| r.added = Some("31 Feb '15".into())),
        ("added-html", |r| r.added = Some("<span title=\"x\">22 Jul</span> '15".into())),
        ("size-none", |r| r.size = None),
        ("size-empty", |r| r.size = Some(String::new())),
        ("size-text", |r| r.size = Some("big".into())),
        ("size-comma", |r| r.size = Some("1,5 GB".into())),
        ("size-gib", |r| r.size = Some("2 GiB".into())),
        ("grabs-comma", |r| r.grabs = "1,234".into()),
        ("grabs-k-decimal", |r| r.grabs = "1.2k".into()),
        ("grabs-empty", |r| r.grabs = String::new()),
        ("grabs-text", |r| r.grabs = "many".into()),
        ("grabs-neg", |r| r.grabs = "-3".into()),
        ("grabs-big", |r| r.grabs = "3000000000".into()),
        ("grabs-spaces", |r| r.grabs = "  140  //".into()),
        ("grabs-upper-k", |r| r.grabs = "2K".into()),
        ("seeders-comma", |r| r.seeders = "1,000".into()),
        ("seeders-empty", |r| r.seeders = String::new()),
        ("seeders-neg", |r| r.seeders = "-1".into()),
        ("seeders-spaces", |r| r.seeders = " 25 ".into()),
        ("leechers-text", |r| r.leechers = "x".into()),
        ("peers-element-first", |r| {
            r.peers_raw = Some("<span>140</span> / <a href=\"torrent/5101/release-5101\">25</a> / <a href=\"torrent/5101/release-5101\">4</a>".into())
        }),
        ("peers-one-link", |r| r.peers_raw = Some("140 / <a href=\"torrent/5101/release-5101\">25</a> / 4".into())),
        ("peers-no-link", |r| r.peers_raw = Some("140 / 25 / 4".into())),
        ("href-slash", |r| r.href = Some("/torrent/5101/release-5101".into())),
        ("href-absolute", |r| r.href = Some("https://other.example/torrent/5101".into())),
        ("href-none", |r| r.href = Some(String::new())),
        ("peers-href-slash", |r| r.peers = Some("/torrent/5101/release-5101".into())),
        ("peers-href-fragment", |r| r.peers = Some("torrent/5101/release-5101#peers".into())),
        ("free-and-alt", |r| {
            r.free = true;
            r.alt = true
        }),
    ];
    for (case, change) in variants {
        let mut rows = few();
        change(&mut rows[0]);
        g.push(Group {
            name: case,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site(&rows) },
                search(case, &[("t", "search")]),
            ],
        });
    }
    let mut first_alt = few();
    first_alt[0].alt = true;
    first_alt[0].cat = None;
    let shapes: Vec<(&'static str, String)> = vec![
        ("alt-first", page(&first_alt)),
        (
            "alt-own-cat",
            page(&[
                few()[0].clone(),
                {
                    let mut r = few()[1].clone();
                    r.cat = Some("OVA".into());
                    r
                },
                few()[2].clone(),
            ]),
        ),
        ("row-unclassed", page(&few()).replace("<tr class=\"torrent\">", "<tr>")),
        ("outside-table", page(&few()).replace("<table class=\"torrents\">", "<table class=\"other\">")),
        ("two-tables", format!("{}{}", page(&few()[..1]), page(&few()[1..]))),
    ];
    for (name, body) in shapes {
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site_with(search_route(200, HTML, &body)) },
                search(name, &[("t", "search")]),
            ],
        });
    }
    g
}

/// The second phase, on the stepped clock: the back-off after each of the site's failures, the
/// answers during it, the search once it ran out.
fn clocked() -> Vec<Group> {
    let q = |case: &'static str| search(case, &[("t", "search"), ("q", "Attack on Titan")]);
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
    let mut bad_row = few();
    bad_row[0].grabs = "1,234".into();
    vec![
        group("c-logged-out", site_full(login_wrong(), SESSION2, search_route(200, HTML, &page(&few())), Vec::new())),
        group(
            "c-login-429",
            site_full(
                json!({"method": "POST", "path": LOGIN, "status": 429, "content_type": HTML, "headers": [["Retry-After", "600"]], "body": "<html>Slow down</html>"}),
                SESSION2,
                search_route(200, HTML, &page(&few())),
                Vec::new(),
            ),
        ),
        group("c-429", failing(429, "<html>Too many requests</html>", None)),
        group("c-429-after", failing(429, "<html>Too many requests</html>", Some("120"))),
        group("c-503", failing(503, "<html>Service unavailable</html>", None)),
        group("c-bad-row", site(&bad_row)),
    ]
}

/// What the recording shows of Prowlarr's BakaBT (goldens `native/bakabt.json` and
/// `native/bakabt-clock.json`): the rules dredgr's follows unless a difference is
/// declared.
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
            "the model changed: `cargo xt compare native bakabt`"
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

    fn requests(s: &Value) -> Vec<String> {
        s["upstream"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|u| format!("{} {}", u["method"].as_str().unwrap_or(""), u["uri"].as_str().unwrap_or("")))
            .collect()
    }

    /// The login: a search without a session redirected to the login page, the page fetched for
    /// its key, the form posted with the page's cookie, its redirect followed; the add's session
    /// not kept for the first search; the search's term with its episode number cut.
    #[test]
    fn bakabt_logs_in_and_asks_as_prowlarr() {
        let doc = golden(Phase::Cases);
        let browse = "/browse.php?only=0&incomplete=1&lossless=1&hd=1&multiaudio=1&bonus=1&reorder=1&q=";
        let first = step(&doc, "login", "search", Some("first"));
        assert_eq!(
            requests(first),
            [
                format!("GET {browse}"),
                "GET /login.php?returnto=%2Fbrowse.php".into(),
                "GET /login.php".into(),
                "POST /login.php".into(),
                "GET /index.php".into(),
                format!("GET {browse}")
            ]
        );
        let form = &first["upstream"][3];
        assert_eq!(
            form["body"],
            "loginKey=dredgr-key-fake-0001&username=dredgr-user&password=dredgr-pass-fake-0000-0005&returnto=%2Findex.php"
        );
        let cookie = |u: &Value| {
            u["headers"]
                .as_array()
                .and_then(|h| h.iter().find(|kv| kv[0] == "cookie"))
                .and_then(|kv| kv[1].as_str())
                .map(str::to_string)
        };
        assert_eq!(cookie(form).as_deref(), Some(super::PRE));
        assert_eq!(cookie(&first["upstream"][5]), Some(format!("{}; {}", super::PRE, super::SESSION)));
        for (g, case, q) in [
            ("modes-a", "q-episode", "Some+Show"),
            ("modes-b", "q-ep-two-spaces", "Some++Show+"),
            ("modes-b", "q-episode-wide", "Some+Show"),
            ("modes-a", "spaces", "lead++and+++trail"),
        ] {
            assert_eq!(
                requests(step(&doc, g, "search", Some(case))).last().cloned(),
                Some(format!("GET {browse}{q}")),
                "{g} {case}"
            );
        }
        assert!(
            requests(step(&doc, "adult", "search", Some("rss")))
                .last()
                .is_some_and(|r| r.contains("only=0&hentai=1&incomplete=1"))
        );
    }

    /// Answers and grabs: 429 and 5xx fail, other statuses are read; a row Prowlarr cannot read
    /// fails the search; the release's page then its file; its failures do not back off, the
    /// file's do.
    #[test]
    fn bakabt_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, status) in [("e403", 200), ("e404", 200), ("e429", 429), ("e500", 429), ("login-page", 200)] {
            assert_eq!(step(&doc, g, "search", Some("keyword"))["status"], status, "{g}");
        }
        for g in ["added-spaces", "grabs-comma", "grabs-upper-k", "peers-one-link", "size-none"] {
            assert_eq!(step(&doc, g, "search", Some(g))["status"], 429, "{g}");
        }
        for (g, grab, after) in [
            ("grab-no-link", 500, 200),
            ("grab-details-404", 500, 200),
            ("grab-details-redirect", 500, 200),
            ("grab-file-500", 500, 429),
            ("grab-file-magnet", 500, 429),
            ("grab-link-slash", 200, 200),
        ] {
            assert_eq!(
                (
                    step(&doc, g, "grab", None)["status"].as_u64(),
                    step(&doc, g, "search", Some("after"))["status"].as_u64()
                ),
                (Some(grab), Some(after)),
                "{g}"
            );
        }
        let romaji = step(&doc, "romaji", "search", Some("rss"))["items"].as_array().expect("items").len();
        let plain = step(&doc, "rows", "search", Some("rss"))["items"].as_array().expect("items").len();
        assert_eq!(romaji, plain, "one release a row: the names share the row's link");
        let clock = golden(Phase::Clocked);
        for (g, backoff) in [
            ("c-logged-out", 60),
            ("c-login-429", 900),
            ("c-429", 3600),
            ("c-429-after", 300),
            ("c-503", 60),
            ("c-bad-row", 60),
        ] {
            assert_eq!(
                step(&clock, g, "search", Some("limited"))["indexer_status"]["backoff_s"].as_i64(),
                Some(backoff),
                "{g}"
            );
        }
    }
}
