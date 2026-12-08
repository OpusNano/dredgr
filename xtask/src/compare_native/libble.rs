//! Libble: the model of its site and the case table. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/Libble.cs` speaks it: a login by form, `POST <base>login.php`
//! with `username`, `password`, `code` (the 2FA code, sent blank), `keeplogged=1` and
//! `login=Login`, redirects followed; logged in when the page has `logout.php`, otherwise the
//! text of `#loginform > .warning` is the error. Every search is
//! `GET <base>torrents.php?action=advanced&order_by=time&order_way=desc[&artistname=..]
//! [&groupname=..][&recordlabel=..][&year=..][&taglist=..&tags_type=0][&searchstr=..]
//! [&filter_cat[n]=1][&page=n]`, answered with an HTML page; a page without `logout.php` means
//! the session ended (log in, ask once more). Rows: `table#torrent_table > tbody > tr.group`
//! (the album link `strong > a[href*="torrents.php?id="]`, artists `artist.php?id=`, the year
//! `[yyyy]` at the end of `td:nth-child(4) > strong`, `div.tags`, `.thumbnail`'s title, the
//! category icon `td.cats_col div.cat_icon` `cats_<name>`), then each
//! `tr.group_torrent.groupid_<id>` with the details and download links in its first cell and
//! files, date (`span[title]` `MMM dd yyyy, HH:mm`, or the time-ago text), size, snatches,
//! seeders, leechers in the next six. No account and no public page here: the markup beyond what
//! Prowlarr's parser reads is Gazelle's usual (assumed), and so are the login's answers (`302`
//! to `index.php` with the `session` cookie; pages without a session `302` to `login.php`).
//!
//! The credentials and cookies are fake; their dashes keep them from looking like secrets to the
//! pre-push check.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "libble",
    implementation: "Libble",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

pub(super) const USER: &str = "dredgr-user";
pub(super) const PASS: &str = "dredgr-pass-fake-0000-0005";
const SESSION: &str = "session=dredgr-session-fake-0001";
const SESSION2: &str = "session=dredgr-session-fake-0002";

pub(super) const LOGIN: &str = "login.php";
pub(super) const FILES: &str = "torrents.php";

fn creds(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("username", json!(USER)), ("password", json!(PASS))];
    s.extend(extra.iter().cloned());
    s
}

/// A torrent row: its cells' contents as the site writes them.
#[derive(Clone)]
struct T {
    id: u32,
    /// The details link's first text (`MP3 / 320 / WEB / `).
    tags: &'static str,
    /// The details link's `<strong>` (`Freeleech!`).
    flag: Option<&'static str>,
    files: &'static str,
    /// The date's `span[title]`, and the span's text.
    title: Option<&'static str>,
    ago: &'static str,
    size: &'static str,
    grabs: &'static str,
    seeders: &'static str,
    leechers: &'static str,
    /// The download link (`None`: the row has none).
    download: bool,
}

fn t(id: u32, tags: &'static str, title: &'static str) -> T {
    T {
        id,
        tags,
        flag: None,
        files: "12",
        title: Some(title),
        ago: "1 week ago",
        size: "123.45 MB",
        grabs: "7",
        seeders: "10",
        leechers: "2",
        download: true,
    }
}

/// A group row and its torrents.
#[derive(Clone)]
struct G {
    id: u32,
    artists: Vec<(u32, &'static str)>,
    album: &'static str,
    /// What follows the album link in the `<strong>` (` [2020]`); `None`: no `<strong>` in the
    /// fourth cell at all (the album link elsewhere).
    after: Option<&'static str>,
    /// The category icon's class (`cat_icon cats_music`); `None`: no icon.
    cat: Option<&'static str>,
    tags: &'static str,
    poster: Option<&'static str>,
    torrents: Vec<T>,
}

fn g(id: u32, artist: &'static str, album: &'static str, year: &'static str, torrents: Vec<T>) -> G {
    G {
        id,
        artists: vec![(id + 500, artist)],
        album,
        after: Some(year),
        cat: Some("cat_icon cats_music"),
        tags: "rock, indie.pop, ",
        poster: Some("https://ptpimg.me/cover-{ID}.jpg"),
        torrents,
    }
}

/// The groups most cases are served: three albums, five torrents.
fn groups_full() -> Vec<G> {
    let mut free = t(101, "FLAC / Lossless / CD / ", "Nov 20 2026, 14:05");
    free.flag = Some("Freeleech!");
    let mut neutral = t(201, "MP3 / 320 / WEB / ", "Nov 18 2026, 09:30");
    neutral.flag = Some("Neutral Leech!");
    neutral.size = "1.5 GB";
    neutral.files = "1,024";
    let mut mix =
        g(30, "", "Summer Mix Vol. 2", " [2024]", vec![t(301, "MP3 / V0 (VBR) / WEB / ", "Nov 01 2026, 00:00")]);
    mix.artists = vec![];
    mix.cat = Some("cat_icon cats_libblemixtapes");
    mix.poster = None;
    vec![
        g(10, "Some Artist", "Some Album", " [2020]", vec![t(100, "MP3 / 320 / CD / ", "Nov 21 2026, 18:45"), free]),
        G {
            artists: vec![(601, "First Artist"), (602, "Second & Co")],
            cat: Some("cat_icon cats_musicvideos"),
            tags: "electronic",
            ..g(
                20,
                "",
                "Live At Home",
                " [2019]",
                vec![neutral, t(200, "MKV / 1080p / Blu-ray / ", "Nov 19 2026, 23:59")],
            )
        },
        mix,
    ]
}

/// The first group, its first torrent only: what most groups are served.
fn few() -> Vec<G> {
    let mut g = groups_full()[..1].to_vec();
    g[0].torrents.truncate(1);
    g
}

/// `n` groups of one torrent each, a minute apart: more than one page of 50.
fn many(n: u32) -> Vec<G> {
    (0..n)
        .map(|i| {
            let date: &'static str = Box::leak(
                format!("Nov {:02} 2026, {:02}:{:02}", 20 - i / 60, 23 - (i % 60) / 3, 59 - i % 60).into_boxed_str(),
            );
            let album: &'static str = Box::leak(format!("Album {i}").into_boxed_str());
            g(1000 + i, "Many Artist", album, " [2021]", vec![t(10_000 + i, "MP3 / 320 / WEB / ", date)])
        })
        .collect()
}

fn group_row(g: &G) -> String {
    let artists = g
        .artists
        .iter()
        .map(|(id, name)| format!("<a href=\"artist.php?id={id}\" dir=\"ltr\">{}</a> - ", esc(name)))
        .collect::<String>();
    let strong = match g.after {
        Some(after) => format!(
            "<strong>{artists}<a href=\"torrents.php?id={}\" title=\"View torrent group\" dir=\"ltr\">{}</a>{after}</strong>",
            g.id,
            esc(g.album)
        ),
        None => {
            format!("<span class=\"title\">{artists}<a href=\"torrents.php?id={}\">{}</a></span>", g.id, esc(g.album))
        }
    };
    let cat = g.cat.map_or(String::new(), |c| format!("<div title=\"Music\" class=\"tooltip {c}\"></div>"));
    let poster = g.poster.map_or(String::new(), |p| {
        format!("<div class=\"thumbnail\" title=\"{}\"></div>", p.replace("{ID}", &g.id.to_string()))
    });
    let tags = g
        .tags
        .split(',')
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(|x| format!("<a href=\"torrents.php?taglist={x}\">{x}</a>"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "<tr class=\"group\"><td class=\"center\"><div id=\"showimg_{id}\" class=\"show_torrents\"><a href=\"#\" class=\"tooltip show_torrents_link\"></a></div></td>\
         <td class=\"center cats_col\">{cat}</td><td class=\"td_cover\">{poster}</td>\
         <td colspan=\"2\" class=\"td_info big_info\">{strong}<div class=\"tags\">{tags}</div></td>\
         <td></td><td></td><td></td><td></td></tr>",
        id = g.id
    )
}

fn torrent_row(gid: u32, t: &T) -> String {
    let dl = if t.download {
        format!(
            "<span>[ <a href=\"torrents.php?action=download&amp;id={}\" class=\"tooltip\" title=\"Download\">DL</a> ]</span> ",
            t.id
        )
    } else {
        String::new()
    };
    let flag = t.flag.map_or(String::new(), |f| format!("<strong class=\"torrent_label tl_free\">{f}</strong>"));
    let date = match t.title {
        Some(title) => format!("<span class=\"time tooltip\" title=\"{title}\">{}</span>", t.ago),
        None => t.ago.to_string(),
    };
    format!(
        "<tr class=\"group_torrent groupid_{gid} edition_1 hidden\"><td colspan=\"3\">{dl}&raquo; <a href=\"torrents.php?id={gid}&amp;torrentid={id}\">{tags}{flag}</a></td>\
         <td class=\"number_column\">{files}</td><td class=\"nobr\">{date}</td><td class=\"number_column nobr\">{size}</td>\
         <td class=\"number_column\">{grabs}</td><td class=\"number_column\">{seeders}</td><td class=\"number_column\">{leechers}</td></tr>",
        id = t.id,
        tags = t.tags,
        files = t.files,
        size = t.size,
        grabs = t.grabs,
        seeders = t.seeders,
        leechers = t.leechers,
    )
}

/// An edition row: no torrent link, not a torrent.
fn edition_row(gid: u32) -> String {
    format!(
        "<tr class=\"group_torrent groupid_{gid} edition\"><td colspan=\"9\" class=\"edition_info\"><strong><a href=\"#\" class=\"tooltip\">&minus;</a> 2020 - Original Release</strong></td></tr>"
    )
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;")
}

/// The rows of `groups`, each group followed by an edition row and its torrents.
fn rows(groups: &[G]) -> String {
    groups
        .iter()
        .map(|g| {
            format!(
                "{}{}{}",
                group_row(g),
                edition_row(g.id),
                g.torrents.iter().map(|t| torrent_row(g.id, t)).collect::<String>()
            )
        })
        .collect()
}

/// A logged-in page with `content` (the logout link in its menu).
fn logged_in(content: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><title>Torrents :: Libble</title></head><body><div id=\"header\"><ul id=\"userinfo_username\"><li><a href=\"user.php?id=7\">{USER}</a></li><li><a href=\"logout.php?auth=0000\">Logout</a></li></ul></div><div id=\"content\">{content}</div></body></html>"
    )
}

/// The search page with these rows.
fn page_of(rows: &str) -> String {
    logged_in(&format!(
        "<div class=\"linkbox\"><strong>1</strong></div><table class=\"torrent_table cats grouping\" id=\"torrent_table\"><tbody><tr class=\"colhead\"><td class=\"small\"></td><td class=\"small cats_col\"></td><td></td><td width=\"100%\" colspan=\"2\">Name / Year</td><td>Files</td><td>Time</td><td>Size</td><td class=\"sign snatches\">S</td><td class=\"sign seeders\">S</td><td class=\"sign leechers\">L</td></tr>{rows}</tbody></table>"
    ))
}

fn page(groups: &[G]) -> String {
    page_of(&rows(groups))
}

const HTML: &str = "text/html; charset=utf-8";

/// The login page: the form, `warning` in it when set.
fn login_page(warning: Option<&str>) -> String {
    let w = warning.map_or(String::new(), |w| format!("<span class=\"warning\">{w}<br /><br /></span>"));
    format!(
        "<!DOCTYPE html><html><head><title>Login :: Libble</title></head><body><form class=\"auth_form\" name=\"login\" id=\"loginform\" method=\"post\" action=\"login.php\">{w}<table><tr><td>Username</td><td><input type=\"text\" name=\"username\" id=\"username\" /></td></tr><tr><td>Password</td><td><input type=\"password\" name=\"password\" id=\"password\" /></td></tr><tr><td>2FA</td><td><input type=\"text\" name=\"code\" /></td></tr></table><input type=\"checkbox\" name=\"keeplogged\" value=\"1\" /><input type=\"submit\" name=\"login\" value=\"Login\" /></form></body></html>"
    )
}

/// The route of every search answered `status` with `body`, needing the session.
fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": FILES, "status": status, "content_type": content_type, "body": body, "needs_session": true})
}

/// The login route: `302` to `index.php` with the session cookie, as Gazelle answers it.
fn login_ok() -> Value {
    json!({"method": "POST", "path": LOGIN, "status": 302, "content_type": HTML, "headers": [["Location", "index.php"]], "body": "", "login": true})
}

/// The login page again with the warning: the answer to wrong credentials (no cookie).
fn login_wrong() -> Value {
    json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": login_page(Some("Your username or password was incorrect."))})
}

/// The site: `login` its login route, `cookie` its session, `search` the answer to every
/// search, a file at `torrents.php?action=download&id=<id>` for every torrent of `groups`
/// (`file`: those routes' answer, the session needed), pages without the session `302` to
/// `login.php`.
fn site_full(login: Value, cookie: &str, search: Value, groups: &[G], file: Option<Value>) -> Value {
    let mut routes = vec![login];
    for g in groups.iter().chain(&groups_full()) {
        for t in &g.torrents {
            let mut r = file
                .clone()
                .unwrap_or_else(|| json!({"status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
            r["method"] = json!("GET");
            r["path"] = json!(FILES);
            r["query"] = json!(format!("action=download&id={}", t.id));
            r["needs_session"] = json!(true);
            routes.push(r);
        }
    }
    routes.push(json!({"method": "GET", "path": "index.php", "status": 200, "content_type": HTML, "body": logged_in("<p>Welcome</p>"), "needs_session": true}));
    routes.push(json!({"method": "GET", "path": LOGIN, "status": 200, "content_type": HTML, "body": login_page(None)}));
    routes.push(search);
    json!({"kind": "json", "total": 0, "routes": routes,
        "session": {"cookie": cookie, "logged_out": {"status": 302, "content_type": HTML, "headers": [["Location", "login.php"]], "body": ""}}})
}

/// The site answering every search with `search`.
fn site_with(search: Value) -> Value {
    site_full(login_ok(), SESSION, search, &[], None)
}

/// The site serving `groups` to every search.
fn site(groups: &[G]) -> Value {
    site_full(login_ok(), SESSION, search_route(200, HTML, &page(groups)), groups, None)
}

fn groups() -> Vec<Group> {
    let q = |case: &'static str, text: &'static str| search(case, &[("t", "search"), ("q", text)]);
    let mut g = vec![
        // Split so they run at once: Prowlarr waits 2 s between requests.
        Group {
            name: "modes-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Caps,
                search("rss", &[("t", "search")]),
                q("keyword", "Some Album"),
                q("q-dots", "Some.Album.2020"),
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
                search("music-rss", &[("t", "music")]),
                search("music-q", &[("t", "music"), ("q", "Some Album")]),
                search("music-artist", &[("t", "music"), ("artist", "Some Artist")]),
                search("music-va", &[("t", "music"), ("artist", "VA"), ("album", "Some Album")]),
                search("music-va-lower", &[("t", "music"), ("artist", "va")]),
                search("music-album", &[("t", "music"), ("album", "Some Album")]),
                search("music-album-year", &[("t", "music"), ("album", "Some Album 1999")]),
            ],
        },
        Group {
            name: "modes-c",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("music-album-bare-year", &[("t", "music"), ("album", "1999")]),
                search("music-album-year-glued", &[("t", "music"), ("album", "Album1999")]),
                search("music-album-spaces", &[("t", "music"), ("album", "  Some Album  ")]),
                search("music-label", &[("t", "music"), ("label", "Some Label")]),
                search("music-year", &[("t", "music"), ("year", "2020")]),
                search("music-genre", &[("t", "music"), ("genre", "rock")]),
                search(
                    "music-all",
                    &[
                        ("t", "music"),
                        ("q", "Some Album"),
                        ("artist", "Some Artist"),
                        ("album", "Some Album 2020"),
                        ("label", "Some Label"),
                        ("year", "2020"),
                        ("genre", "rock"),
                    ],
                ),
            ],
        },
        Group {
            name: "modes-d",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("music-special", &[("t", "music"), ("artist", "Café & Co"), ("album", "a’b–c 100%")]),
                search("music-artist-q", &[("t", "music"), ("q", "Other Words"), ("artist", "Some Artist")]),
                search("movie-q", &[("t", "movie"), ("q", "Some Film")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
                search("book", &[("t", "book"), ("q", "Some Book")]),
                search("music-year-text", &[("t", "music"), ("year", "abcd")]),
            ],
        },
        Group {
            name: "cats-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&groups_full()) },
                Step::Add { force: false },
                search("audio", &[("t", "search"), ("cat", "3000")]),
                search("video", &[("t", "search"), ("cat", "3020")]),
                search("mp3", &[("t", "search"), ("cat", "3010")]),
                search("music-video", &[("t", "music"), ("q", "Some Album"), ("cat", "3020")]),
                search("movies", &[("t", "search"), ("cat", "2000")]),
            ],
        },
        Group {
            name: "cats-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&groups_full()) },
                Step::Add { force: false },
                search("custom", &[("t", "search"), ("cat", "100002")]),
                search("custom-mix", &[("t", "search"), ("cat", "100007,3020")]),
                search("custom-unknown", &[("t", "search"), ("cat", "100003")]),
                search("part-mapped", &[("t", "search"), ("cat", "3020,2000")]),
                search("both", &[("t", "search"), ("cat", "3000,3020")]),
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
                search("limit-100", &[("t", "search"), ("offset", "100"), ("limit", "100")]),
                search("offset-odd", &[("t", "search"), ("q", "Album"), ("offset", "30"), ("limit", "20")]),
                search("limit-10", &[("t", "search"), ("limit", "10")]),
            ],
        },
        Group {
            name: "rows",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&groups_full()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "Some Album")]),
                search("video", &[("t", "search"), ("cat", "3020")]),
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
                search("second", &[("t", "search"), ("q", "Some Album")]),
                Step::Site { site: site_full(login_ok(), SESSION2, search_route(200, HTML, &page(&few())), &[], None) },
                search("renewed", &[("t", "search"), ("q", "Some Album")]),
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
                    site: site_full(
                        json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": logged_in("<p>Welcome</p>"), "login": true}),
                        SESSION,
                        search_route(200, HTML, &page(&few())),
                        &[],
                        None,
                    ),
                },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Site {
                    site: site_full(
                        json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": logged_in("<p>Welcome</p>"), "login": true}),
                        SESSION2,
                        search_route(200, HTML, &page(&few())),
                        &[],
                        None,
                    ),
                },
                Step::Grab { item: 0 },
                search("after", &[("t", "search"), ("q", "Some Album")]),
            ],
        },
        Group {
            name: "login-2fa",
            settings: creds(&[("twoFactorAuthCode", json!("123456"))]),
            steps: vec![
                Step::Site {
                    site: site_full(
                        json!({"method": "POST", "path": LOGIN, "body_has": "code=123456", "status": 302, "content_type": HTML, "headers": [["Location", "index.php"]], "body": "", "login": true}),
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
            name: "creds-escape",
            settings: vec![
                ("username", json!(" a&b=c d+e ")),
                ("password", json!("p%w&x=y ü")),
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
                Step::Site {
                    site: site_full(login_wrong(), SESSION, search_route(200, HTML, &page(&few())), &[], None),
                },
                Step::Add { force: false },
                Step::Site { site: site(&few()) },
                Step::Retry,
                Step::Site {
                    site: site_full(login_wrong(), SESSION2, search_route(200, HTML, &page(&few())), &[], None),
                },
                search("after", &[("t", "search"), ("q", "Some Album")]),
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
        ("add-code-only", vec![("twoFactorAuthCode", json!("123456"))], false),
        ("add-none-force", Vec::new(), true),
    ] {
        g.push(Group { name, settings, steps: vec![Step::Site { site: site(&few()) }, Step::Add { force }] });
    }
    let post = |status: u16, body: String, headers: Value| json!({"method": "POST", "path": LOGIN, "status": status, "content_type": HTML, "headers": headers, "body": body});
    let logins: [(&'static str, Value); 9] = [
        ("login-500", post(500, "<html>Error</html>".into(), json!([]))),
        ("login-403", post(403, "<html>Forbidden</html>".into(), json!([]))),
        ("login-429", post(429, "<html>Slow down</html>".into(), json!([]))),
        ("login-no-warning", post(200, login_page(None), json!([]))),
        ("login-banned", post(200, "<html><body><div id=\"loginform\"><p class=\"warning\">You are banned from logging in for a few hours.</p></div></body></html>".into(), json!([]))),
        ("login-warning-deep", post(200, "<html><body><form id=\"loginform\"><div><span class=\"warning\">Deep warning</span></div></form></body></html>".into(), json!([]))),
        ("login-warning-blank", post(200, "<html><body><form id=\"loginform\"><span class=\"warning\">  </span></form></body></html>".into(), json!([]))),
        ("login-redirect-login", post(302, String::new(), json!([["Location", "login.php"]]))),
        ("login-cookie-no-logout", json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": "<html><body>Welcome</body></html>", "login": true})),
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
        ("grab-html", json!({"status": 200, "content_type": HTML, "body": "<html>login</html>"})),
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
                search("after", &[("t", "search"), ("q", "Some Album")]),
            ],
        });
    }
    let redirect = |to: &str| json!({"method": "GET", "path": FILES, "status": 302, "content_type": HTML, "headers": [["Location", to]], "body": "", "needs_session": true});
    let table = |rows: &str| format!("<table id=\"torrent_table\"><tbody>{rows}</tbody></table>");
    let failing: [(&'static str, Value); 18] = [
        ("e400", search_route(400, HTML, &page(&few()))),
        ("e403", search_route(403, HTML, "<html>Forbidden</html>")),
        ("e404", search_route(404, HTML, &page(&few()))),
        ("e429", search_route(429, HTML, "<html>Slow down</html>")),
        ("e500", search_route(500, HTML, "<html>Server Error</html>")),
        ("e500-logged-in", search_route(500, HTML, &logged_in("Server Error"))),
        ("e503", search_route(503, HTML, "<html>Down</html>")),
        ("redirect-login", redirect("login.php")),
        ("redirect-other", redirect("index.php")),
        ("maintenance", search_route(200, HTML, "<html>maintenance</html>")),
        ("no-table", search_route(200, HTML, &logged_in("<p>Your search did not match anything.</p>"))),
        ("empty-tbody", search_route(200, HTML, &logged_in(&table("")))),
        ("rows-no-logout", search_route(200, HTML, &format!("<html><body>{}</body></html>", table(&rows(&few()))))),
        (
            "logout-text",
            search_route(200, HTML, &format!("<html><body>logout.php {}</body></html>", table(&rows(&few())))),
        ),
        ("empty-body", search_route(200, HTML, "")),
        ("json", search_route(200, "application/json", r#"{"status":"failure","error":"bad credentials"}"#)),
        ("no-type", search_route(200, "", &page(&few()))),
        ("latin1-type", search_route(200, "text/html; charset=iso-8859-1", &page(&groups_full()))),
    ];
    for (name, route) in failing {
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site_with(route) },
                search("keyword", &[("t", "search"), ("q", "Some Album")]),
                Step::Site { site: site(&few()) },
                search("after", &[("t", "search"), ("q", "Some Album")]),
            ],
        });
    }
    // Each in a group of its own: a failure backs the indexer off.
    let torrent: Vec<Variant<T>> = vec![
        ("flag-free-bare", |t| t.flag = Some("freeleech")),
        ("flag-free-upper", |t| t.flag = Some(" FREELEECH!! ")),
        ("flag-neutral", |t| t.flag = Some("Neutral!")),
        ("flag-other", |t| t.flag = Some("Personal Freeleech!")),
        ("tags-slashes", |t| t.tags = " / FLAC / 24bit Lossless / Vinyl / / "),
        ("tags-empty", |t| t.tags = ""),
        ("tags-entities", |t| t.tags = "MP3 &amp; &lt;b&gt; &#39;x&#39; &nbsp;/ "),
        ("files-text", |t| t.files = "many"),
        ("files-empty", |t| t.files = ""),
        ("files-neg", |t| t.files = "-3"),
        ("grabs-comma", |t| t.grabs = "1,234"),
        ("seed-neg", |t| t.seeders = "-1"),
        ("seed-text", |t| t.seeders = "n/a"),
        ("seed-float", |t| t.seeders = "3.7"),
        ("leech-big", |t| t.leechers = "3000000000"),
        ("leech-sum", |t| {
            t.seeders = "2147483640";
            t.leechers = "25";
        }),
        ("size-gb", |t| t.size = "1.50 GB"),
        ("size-comma", |t| t.size = "1,234.56 KB"),
        ("size-bytes", |t| t.size = "999 B"),
        ("size-tb", |t| t.size = "2.1 TB"),
        ("size-text", |t| t.size = "unknown"),
        ("size-empty", |t| t.size = ""),
        ("size-nospace", |t| t.size = "700MB"),
        ("date-one-digit", |t| t.title = Some("Nov 5 2026, 14:05")),
        ("date-seconds", |t| t.title = Some("Nov 05 2026, 14:05:33")),
        ("date-iso", |t| t.title = Some("2026-11-05 14:05:00")),
        ("date-lower", |t| t.title = Some("nov 05 2026, 14:05")),
        ("date-blank", |t| t.title = Some("")),
        ("date-ago", |t| {
            t.title = None;
            t.ago = "2 hours ago";
        }),
        ("date-ago-mixed", |t| {
            t.title = None;
            t.ago = "1 day, 3 hours ago";
        }),
        ("date-just-now", |t| {
            t.title = None;
            t.ago = "Just now";
        }),
        ("date-text", |t| {
            t.title = None;
            t.ago = "yesterday";
        }),
        ("date-bad-title-ago", |t| {
            t.title = Some("whenever");
            t.ago = "3 days ago";
        }),
        ("date-none", |t| {
            t.title = None;
            t.ago = "";
        }),
        ("download-none", |t| t.download = false),
    ];
    for (name, change) in torrent {
        let mut gs = groups_full();
        change(&mut gs[0].torrents[0]);
        g.push(variant_group(name, site(&gs)));
    }
    let group: Vec<Variant<G>> = vec![
        ("year-none", |g| g.after = Some("")),
        ("year-type", |g| g.after = Some(" [2020] [Album]")),
        ("year-short", |g| g.after = Some(" [20]")),
        ("year-spaced", |g| g.after = Some(" [2020]   ")),
        ("year-paren", |g| g.after = Some(" (2020)")),
        ("strong-none", |g| g.after = None),
        ("artists-none", |g| g.artists = vec![]),
        ("artists-three", |g| g.artists = vec![(1, "A1"), (2, " A2 "), (3, "A&amp;3")]),
        ("album-entities", |g| g.album = "Rock &amp; Roll <i>Live</i> “Quotes” ’n"),
        ("album-blank", |g| g.album = "   "),
        ("cat-video", |g| g.cat = Some("cat_icon cats_musicvideos")),
        ("cat-mixtapes", |g| g.cat = Some("cats_libblemixtapes cat_icon")),
        ("cat-unknown", |g| g.cat = Some("cat_icon cats_ebooks")),
        ("cat-upper", |g| g.cat = Some("cat_icon cats_Music")),
        ("cat-dashed", |g| g.cat = Some("cat_icon cats_music-videos")),
        ("cat-none-class", |g| g.cat = Some("cat_icon")),
        ("cat-missing", |g| g.cat = None),
        ("tags-none", |g| g.tags = ""),
        ("tags-odd", |g| g.tags = " Rock ,, hip.hop ,  "),
        ("poster-none", |g| g.poster = None),
        ("poster-relative", |g| g.poster = Some("static/covers/{ID}.jpg")),
        ("poster-blank", |g| g.poster = Some("  ")),
    ];
    for (name, change) in group {
        let mut gs = groups_full();
        change(&mut gs[0]);
        g.push(variant_group(name, site(&gs)));
    }
    let full = groups_full();
    let shapes: [(&'static str, String); 6] = [
        (
            "torrents-first",
            format!(
                "{}{}{}",
                full[1].torrents.iter().map(|t| torrent_row(full[1].id, t)).collect::<String>(),
                rows(&full[..1]),
                group_row(&full[1])
            ),
        ),
        (
            "orphan",
            format!("{}{}", rows(&full[..1]), torrent_row(99, &t(990, "MP3 / 320 / WEB / ", "Nov 21 2026, 18:45"))),
        ),
        ("group-twice", format!("{}{}", rows(&full), group_row(&full[0]))),
        (
            "group-no-album",
            format!(
                "{}{}",
                rows(&full[1..2]),
                group_row(&G { artists: vec![], ..full[0].clone() })
                    .replace("torrents.php?id=10\"", "collages.php?id=10\"")
                    + &full[0].torrents.iter().map(|t| torrent_row(10, t)).collect::<String>()
            ),
        ),
        ("torrents-only", full[0].torrents.iter().map(|t| torrent_row(10, t)).collect()),
        (
            "two-tables",
            format!("{}</tbody></table><table id=\"torrent_table\"><tbody>{}", rows(&full[..1]), rows(&full[2..])),
        ),
    ];
    for (name, body) in shapes {
        g.push(variant_group(
            name,
            site_full(login_ok(), SESSION, search_route(200, HTML, &page_of(&body)), &full, None),
        ));
    }
    g
}

/// A case's name and its change to the first torrent or group.
type Variant<X> = (&'static str, fn(&mut X));

/// A group whose second search gets `site` (the add on a working site first).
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
    let q = |case: &'static str| search(case, &[("t", "search"), ("q", "Some Album")]);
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
        group(
            "c-date-ago",
            site(&{
                let mut gs = groups_full();
                gs[0].torrents[0].title = None;
                gs[0].torrents[0].ago = "2 hours, 5 minutes ago";
                gs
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
            "the model changed: `cargo xt compare native libble`"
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

    /// Prowlarr's session (what dredgr's Libble is built on): a search without one is redirected,
    /// the redirect followed to the login page, the form posted (`code` sent blank), its redirect
    /// followed, the search asked again; a 429 with a session logs in again
    /// (`libble-no-login-on-failure`).
    #[test]
    fn libble_logs_in_as_observed() {
        let doc = golden(Phase::Cases);
        let s = |q: &str| format!("GET /torrents.php?action=advanced&order_by=time&order_way=desc{q}");
        assert_eq!(
            asked(step(&doc, "login", "search", Some("first"))),
            [
                format!("{} 302", s("")),
                "GET /login.php 200".into(),
                "POST /login.php 302".into(),
                "GET /index.php 200".into(),
                format!("{} 200", s(""))
            ]
        );
        let login =
            step(&doc, "login", "search", Some("first"))["upstream"][2]["body"].as_str().expect("the form").to_string();
        assert_eq!(login, format!("username={USER}&password={PASS}&code=&keeplogged=1&login=Login"));
        assert_eq!(asked(step(&doc, "paging", "search", Some("limit-100"))), [format!("{} 200", s("&page=2"))]);
        let clock = golden(Phase::Clocked);
        let limited = asked(step(&clock, "c-429", "search", Some("limited")));
        assert_eq!(
            limited.iter().map(|a| a.rsplit(' ').next().unwrap_or("")).collect::<Vec<_>>(),
            ["429", "302", "200", "429"]
        );
    }

    /// What Prowlarr fails and what it answers empty (the declared differences' evidence).
    #[test]
    fn libble_failures_as_observed() {
        let doc = golden(Phase::Cases);
        let status = |g: &str, case: &str| step(&doc, g, "search", Some(case))["status"].as_u64();
        for (g, case, want) in [
            ("cat-missing", "cat-missing", 429),
            ("download-none", "download-none", 429),
            ("leech-big", "leech-big", 429),
            ("maintenance", "keyword", 200),
            ("e403", "keyword", 200),
            ("e404", "keyword", 200),
            ("e500", "keyword", 429),
        ] {
            assert_eq!(status(g, case), Some(want), "{g}");
        }
        assert!(step(&doc, "maintenance", "search", Some("keyword"))["items"].as_array().is_none_or(Vec::is_empty));
    }
}
