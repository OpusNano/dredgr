//! Shazbat: the model of its pages and the case table. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/Shazbat.cs` speaks it (read as data, custom-code rule): a
//! login by form, `POST <base>login` with `referer`, `query`, `tv_timezone=0`, `username` and
//! `password`; an answer redirected to the login, holding `sign in now`, or `fullRedirect` and
//! `login` means the session is gone. The latest releases are `GET <base>torrents`, a search
//! `GET <base>search?search=<term>&portlet=true` (the term's `S01`, `E02`, a trailing year or
//! date cut, lower case), which lists shows (`div.show[data-id]`): the first two (the setting
//! `showPagesFetchLimit`, 1 to 5) are fetched, `GET <base>show?id=<id>&show_mode=torrents&
//! portlet=true&tab=true`. Every page's rows are `tr.eprow`: the title the third cell's first
//! text, `(<bytes>) :<seeders> / :<leechers>` the fourth's end, the fifth's `load_torrent?` and
//! `torrent_info?` links, `.datetime[data-timestamp]` (Unix seconds), `label.label-tag` genres;
//! `Freeleech until:` with a `span.datetime` makes every row free. No account and no page of
//! the site was read: the markup beyond what Prowlarr's parser reads is assumed (a login
//! answered `200` with the logged-in page and the session cookie; a page without a session the
//! login page, `Sign in now`; a search's answer sets the session cookie again).

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "shazbat",
    implementation: "Shazbat",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

pub(super) const USER: &str = "dredgr-user";
/// Fake, like the cookies; their dashes keep them from looking like secrets to the pre-push
/// check.
pub(super) const PASS: &str = "dredgr-pass-fake-0000-0007";
/// The session cookie the login hands out, another for a session renewed.
pub(super) const SESSION: &str = "shazbat_session=dredgr-session-fake-0021";
pub(super) const SESSION2: &str = "shazbat_session=dredgr-session-fake-0022";

pub(super) const LOGIN: &str = "login";
pub(super) const TORRENTS: &str = "torrents";
pub(super) const SEARCH: &str = "search";
pub(super) const SHOW: &str = "show";
pub(super) const LOAD: &str = "load_torrent";

const HTML: &str = "text/html; charset=utf-8";

/// The settings of every group, and `extra`: the show limit its default, 2, unless `extra`
/// sets it (so Prowlarr stores its name: unset, its row lacks it; `limit-unset` adds unset).
pub(super) fn creds(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("username", json!(USER)), ("password", json!(PASS))];
    if !extra.iter().any(|(k, _)| *k == "showPagesFetchLimit") {
        s.push(("showPagesFetchLimit", json!(2)));
    }
    s.extend(extra.iter().cloned());
    s
}

/// One row (`tr.eprow`): one torrent.
#[derive(Clone)]
pub(super) struct Ep {
    pub id: u32,
    /// The third cell's text before its tags.
    pub title: String,
    pub genres: Vec<String>,
    /// The fourth cell's text.
    pub info: String,
    /// `data-timestamp` (none: no `.datetime` element).
    pub timestamp: Option<String>,
}

/// A row of `peers` (seeders, leechers).
pub(super) fn ep(
    id: u32,
    title: &str,
    genres: &[&str],
    size: &str,
    bytes: u64,
    peers: (u32, u32),
    timestamp: Option<u64>,
) -> Ep {
    let (seeders, leechers) = peers;
    Ep {
        id,
        title: title.into(),
        genres: genres.iter().map(|g| g.to_string()).collect(),
        info: format!("{size} ({bytes}) :{seeders} / :{leechers}"),
        timestamp: timestamp.map(|t| t.to_string()),
    }
}

pub(super) fn row_html(e: &Ep) -> String {
    let date = match &e.timestamp {
        Some(t) => format!("<span class=\"datetime\" data-timestamp=\"{t}\">3 hours ago</span>"),
        None => String::new(),
    };
    let tags: String = e.genres.iter().map(|g| format!(" <label class=\"label label-tag\">{g}</label>")).collect();
    format!(
        "<tr class=\"eprow\" id=\"ep{id}\"><td><img src=\"/img/tv.png\"></td><td>{date}</td><td>{title}{tags}</td><td>{info}</td><td><a href=\"load_torrent?id={id}\" title=\"Download\"><i class=\"icon-download\"></i></a> <a href=\"torrent_info?id={id}\" title=\"Info\"><i class=\"icon-info\"></i></a></td></tr>\n",
        id = e.id,
        title = e.title,
        info = e.info
    )
}

/// A table of rows (`#torrent-table` on the latest releases, a plain table on a show's tab).
fn table(id: bool, eps: &[Ep]) -> String {
    let rows: String = eps.iter().map(row_html).collect();
    let id = if id { " id=\"torrent-table\"" } else { "" };
    format!(
        "<table class=\"table\"{id}><thead><tr><th></th><th>Added</th><th>Name</th><th>Info</th><th></th></tr></thead><tbody>\n{rows}</tbody></table>\n"
    )
}

fn logged_in(content: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>Shazbat</title></head><body>\n<div class=\"navbar\">dredgr-user <a href=\"logout\">Log out</a></div>\n<div id=\"content\">\n{content}</div>\n</body></html>\n"
    )
}

/// The freeleech banner (every row free while it shows).
pub(super) const FREELEECH: &str = "<div class=\"alert\"><span class=\"fl\">Freeleech until: <span class=\"datetime\" data-timestamp=\"1893456000\">2030-01-01</span></span></div>\n";

pub(super) fn torrents_page(eps: &[Ep]) -> String {
    logged_in(&table(true, eps))
}

#[derive(Clone)]
pub(super) struct Show {
    pub id: String,
    pub name: String,
    pub eps: Vec<Ep>,
}

pub(super) fn show(id: &str, name: &str, eps: Vec<Ep>) -> Show {
    Show { id: id.into(), name: name.into(), eps }
}

/// A search's answer (a portlet): the shows found.
pub(super) fn search_page(shows: &[Show]) -> String {
    let items: String = shows
        .iter()
        .map(|s| {
            format!(
                "<div class=\"show\" data-id=\"{}\"><a href=\"show?id={}\"><img src=\"/img/show.png\"> {}</a></div>\n",
                s.id, s.id, s.name
            )
        })
        .collect();
    format!("<div class=\"portlet\"><div class=\"shows\">\n{items}</div></div>\n")
}

/// A show's torrents tab (a portlet).
pub(super) fn show_page(eps: &[Ep]) -> String {
    format!("<div class=\"portlet\">\n{}</div>\n", table(false, eps))
}

/// The login page: the form, `error` the failure's box.
pub(super) fn login_page(error: Option<&str>) -> String {
    let error = error
        .map(|e| format!("<div id=\"fail\" class=\"modal\"><div class=\"modal-body\"> {e} </div></div>"))
        .unwrap_or_default();
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>Shazbat</title></head><body>\n{error}<h2>Sign in now</h2><form method=\"post\" action=\"login\"><input name=\"username\"><input type=\"password\" name=\"password\"><button type=\"submit\">Sign in</button></form>\n</body></html>\n"
    )
}

/// The rows of the `rows` group: every category's resolution, tags, the date's shapes.
pub(super) fn rows() -> Vec<Ep> {
    vec![
        ep(
            1001,
            "Some Show S01E02 1080p WEB-DL",
            &["Drama", "Comedy"],
            "1.20 GB",
            1_288_490_188,
            (25, 3),
            Some(1_715_536_200),
        ),
        ep(1002, "Some Show S01E01 720p HDTV", &["Drama"], "700.00 MB", 734_003_200, (10, 1), Some(1_715_449_800)),
        ep(1003, "Another Show S02E10 2160p WEB-DL", &[], "8.50 GB", 9_126_805_504, (4, 0), Some(1_715_363_400)),
        ep(1004, "Another Show S02E09 HDTV x264", &["Reality"], "350.00 MB", 367_001_600, (0, 0), None),
        ep(1005, "Third Show 2024.05.12 1080i HDTV", &["News"], "2.00 GB", 2_147_483_648, (7, 2), None),
        ep(
            1006,
            "Fourth Show S03E01 2160p 1080p Mixed",
            &["Sci-Fi"],
            "4.00 GB",
            4_294_967_296,
            (1, 1),
            Some(1_700_000_000),
        ),
        ep(1007, "Fifth Show S01E05 1080P lower", &[], "1.00 GB", 1_073_741_824, (2, 2), Some(1_600_000_000)),
    ]
}

pub(super) fn few() -> Vec<Ep> {
    rows()[..2].to_vec()
}

pub(super) fn shows() -> Vec<Show> {
    vec![
        show(
            "11",
            "Some Show",
            vec![ep(
                1101,
                "Some Show S01E03 1080p WEB-DL",
                &["Drama"],
                "1.30 GB",
                1_395_864_371,
                (30, 4),
                Some(1_715_622_600),
            )],
        ),
        show(
            "12",
            "Some Other Show",
            vec![
                ep(
                    1201,
                    "Some Other Show S05E01 720p HDTV",
                    &["Comedy"],
                    "600.00 MB",
                    629_145_600,
                    (5, 0),
                    Some(1_715_100_000),
                ),
                ep(
                    1202,
                    "Some Other Show S05E02 2160p WEB",
                    &[],
                    "5.00 GB",
                    5_368_709_120,
                    (6, 1),
                    Some(1_715_200_000),
                ),
            ],
        ),
        show(
            "13",
            "Some Third Show",
            vec![ep(1301, "Some Third Show S01E01 HDTV", &[], "300.00 MB", 314_572_800, (1, 0), Some(1_715_000_000))],
        ),
    ]
}

/// The latest releases' route, needing the session.
pub(super) fn torrents_route(status: u16, body: &str) -> Value {
    json!({"method": "GET", "path": TORRENTS, "status": status, "content_type": HTML, "body": body, "needs_session": true})
}

/// The search's route, answered `status` with `body`, the session's cookie set again, needing
/// the session.
pub(super) fn search_route(status: u16, content_type: &str, body: &str, cookie: &str) -> Value {
    json!({"method": "GET", "path": SEARCH, "status": status, "content_type": content_type, "headers": [["Set-Cookie", format!("{cookie}; path=/; HttpOnly")]], "body": body, "needs_session": true})
}

pub(super) fn show_route(id: &str, status: u16, body: &str) -> Value {
    json!({"method": "GET", "path": SHOW, "query": format!("id={id}&show_mode=torrents&portlet=true&tab=true"), "status": status, "content_type": HTML, "body": body, "needs_session": true})
}

/// The login: `200`, the logged-in page and the session cookie, when the credentials are
/// right.
pub(super) fn login_ok() -> Value {
    json!({"method": "POST", "path": LOGIN, "body_has": format!("username={USER}&password="), "status": 200, "content_type": HTML, "body": logged_in("<p>Welcome back</p>"), "login": true})
}

/// A login the site refuses: the login page with the failure's box.
pub(super) fn login_wrong() -> Value {
    json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": login_page(Some("Invalid username or password."))})
}

fn tabs(shows: &[Show]) -> Vec<Value> {
    shows.iter().map(|s| show_route(&s.id, 200, &show_page(&s.eps))).collect()
}

/// The site with `login` its login, `cookie` its session, `torrents` and `search` its lists,
/// `extra` routes put first, every show's tab, the login page and the files (needing the
/// session); pages without the session are the login page.
pub(super) fn site_full(login: Value, cookie: &str, torrents: Value, search: Value, extra: Vec<Value>) -> Value {
    let mut routes = extra;
    routes.extend([login, login_wrong(), torrents, search]);
    routes.extend(tabs(&shows()));
    routes.push(json!({"method": "GET", "path": LOGIN, "status": 200, "content_type": HTML, "body": login_page(None)}));
    routes.push(json!({"method": "GET", "path": "", "status": 200, "content_type": HTML, "body": logged_in("<p>Home</p>"), "needs_session": true}));
    routes.push(json!({"method": "GET", "path": LOAD, "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT, "needs_session": true}));
    json!({"kind": "json", "total": 0, "routes": routes,
        "session": {"cookie": cookie, "logged_out": {"status": 200, "content_type": HTML, "body": login_page(None)}}})
}

pub(super) fn site_of(eps: &[Ep], shows: &[Show], extra: Vec<Value>) -> Value {
    let mut extra = extra;
    extra.extend(tabs(shows));
    site_full(
        login_ok(),
        SESSION,
        torrents_route(200, &torrents_page(eps)),
        search_route(200, HTML, &search_page(shows), SESSION),
        extra,
    )
}

pub(super) fn site(eps: &[Ep]) -> Value {
    site_of(eps, &shows(), Vec::new())
}

fn site_searching(search: Value) -> Value {
    site_full(login_ok(), SESSION, torrents_route(200, &torrents_page(&few())), search, Vec::new())
}

fn ended_as(logged_out: Value) -> Value {
    let mut s = site_full(
        login_ok(),
        SESSION2,
        torrents_route(200, &torrents_page(&few())),
        search_route(200, HTML, &search_page(&shows()), SESSION2),
        Vec::new(),
    );
    s["session"]["logged_out"] = logged_out;
    s
}

fn groups() -> Vec<Group> {
    let kw = |case: &'static str| search(case, &[("t", "search"), ("q", "Some Show")]);
    let rss = |case: &'static str| search(case, &[("t", "search")]);
    let mut g = vec![
        // Split so they run at once: Prowlarr waits 5.1 s between an indexer's requests.
        Group {
            name: "modes-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Caps,
                rss("rss"),
                kw("keyword"),
                search("q-special", &[("t", "search"), ("q", "Café & co +1 \"quoted\" a’b–c 100% (x) [y]")]),
                search("spaces", &[("t", "search"), ("q", "  lead  and   trail  ")]),
            ],
        },
        Group {
            name: "modes-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("q-season", &[("t", "search"), ("q", "Some Show S01")]),
                search("q-sxxexx", &[("t", "search"), ("q", "Some Show S01E02")]),
                search("q-episode-word", &[("t", "search"), ("q", "Some Show e12 more")]),
                search("q-year", &[("t", "search"), ("q", "Some Show 2024")]),
                search("q-year-only", &[("t", "search"), ("q", "2024")]),
            ],
        },
        Group {
            name: "modes-c",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("q-date", &[("t", "search"), ("q", "Show.Name.2024.05.12")]),
                search("q-two-years", &[("t", "search"), ("q", "Show 1999 Name 2024 end")]),
                search("q-pipe", &[("t", "search"), ("q", "Show x|12 end")]),
                search("q-brackets", &[("t", "search"), ("q", "Some (Show) [x].y..z")]),
                search("q-upper", &[("t", "search"), ("q", "SOME Show ÄÖ İ")]),
            ],
        },
        Group {
            name: "modes-d",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("q-dashes", &[("t", "search"), ("q", "Re—Zero – Starting")]),
                search("q-only-season", &[("t", "search"), ("q", "S01")]),
                search("q-wide-digits", &[("t", "search"), ("q", "Show S١٢ ٢٠٢٤")]),
                search("q-glued-year", &[("t", "search"), ("q", "Show2024")]),
                search("q-tabs", &[("t", "search"), ("q", "Some\tShow\u{a0}x")]),
            ],
        },
        Group {
            name: "modes-e",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("tv-rss", &[("t", "tvsearch")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "Some Show")]),
                search("tv-season", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1")]),
                search("tv-season-ep", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
                search("tv-season-only", &[("t", "tvsearch"), ("season", "3")]),
            ],
        },
        Group {
            name: "modes-f",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("tv-daily", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "2024"), ("ep", "05/12")]),
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt0320037"), ("q", "Some Show")]),
                search("tv-tvdb-only", &[("t", "tvsearch"), ("tvdbid", "12345")]),
                search("movie-q", &[("t", "movie"), ("q", "Some Movie")]),
                search("movie-rss", &[("t", "movie")]),
            ],
        },
        Group {
            name: "modes-g",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("music", &[("t", "music"), ("q", "Some Album")]),
                search("book", &[("t", "book"), ("q", "Some Book")]),
                search("music-rss", &[("t", "music")]),
            ],
        },
        Group {
            name: "rows",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site_of(&rows(), &[], Vec::new()) },
                Step::Add { force: false },
                rss("rss"),
                Step::Grab { item: 0 },
                Step::Grab { item: 3 },
                search("zzz", &[("t", "search"), ("q", "zzz")]),
            ],
        },
        Group {
            name: "filter",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                search("one", &[("t", "search"), ("q", "other")]),
                search("tv", &[("t", "tvsearch"), ("q", "zzz"), ("season", "1"), ("ep", "2")]),
            ],
        },
        Group {
            name: "cats",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                search("hd", &[("t", "search"), ("cat", "5040")]),
                search("uhd-sd", &[("t", "search"), ("cat", "5045,5030")]),
                search("tv", &[("t", "tvsearch"), ("cat", "5000")]),
                search("movies", &[("t", "search"), ("cat", "2000")]),
                search("custom", &[("t", "search"), ("cat", "100003")]),
            ],
        },
        Group {
            name: "paging",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                search("limit-offset", &[("t", "search"), ("limit", "3"), ("offset", "2")]),
                search("offset-only", &[("t", "search"), ("offset", "50")]),
            ],
        },
        Group {
            name: "shows",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                kw("default"),
                Step::Site {
                    site: site_of(
                        &few(),
                        &shows(),
                        vec![search_route(
                            200,
                            HTML,
                            &format!("{}{}", search_page(&shows()[..1]), show_page(&few())),
                            SESSION,
                        )],
                    ),
                },
                kw("rows-too"),
                Step::Site {
                    site: site_of(
                        &few(),
                        &shows(),
                        vec![search_route(200, HTML, &search_page(&[shows()[1].clone(), shows()[1].clone()]), SESSION)],
                    ),
                },
                kw("twice"),
                Step::Site { site: site_of(&few(), &[], vec![search_route(200, HTML, &search_page(&[]), SESSION)]) },
                kw("none"),
            ],
        },
    ];
    for (name, limit) in
        [("limit-1", json!(1)), ("limit-5", json!(5)), ("limit-3", json!(3)), ("limit-unset", Value::Null)]
    {
        let many: Vec<Show> = (0..6)
            .map(|i| {
                show(
                    &format!("2{i}"),
                    &format!("Show {i}"),
                    vec![ep(
                        2000 + i,
                        &format!("Show {i} S01E01 720p"),
                        &[],
                        "1.00 GB",
                        1_073_741_824,
                        (i, 0),
                        Some(1_715_000_000 + u64::from(i)),
                    )],
                )
            })
            .collect();
        g.push(Group {
            name,
            settings: creds(&[("showPagesFetchLimit", limit)]),
            steps: vec![
                Step::Site { site: site_of(&few(), &many, Vec::new()) },
                Step::Add { force: false },
                kw("keyword"),
                Step::Stored,
            ],
        });
    }
    for (name, limit, force) in [
        ("limit-0", json!(0), false),
        ("limit-6", json!(6), false),
        ("limit-neg", json!(-1), false),
        ("limit-6-force", json!(6), true),
        ("limit-text", json!("3"), false),
    ] {
        g.push(Group {
            name,
            settings: creds(&[("showPagesFetchLimit", limit)]),
            steps: vec![Step::Site { site: site(&few()) }, Step::Add { force }, Step::ForceIfRefused, kw("keyword")],
        });
    }
    let fl_shows = || {
        let mut s = shows();
        s.truncate(2);
        s
    };
    let fl_tab = show_route("12", 200, &format!("{FREELEECH}{}", show_page(&fl_shows()[1].eps)));
    g.push(Group {
        name: "freeleech",
        settings: creds(&[]),
        steps: vec![
            Step::Site {
                site: site_full(
                    login_ok(),
                    SESSION,
                    torrents_route(200, &logged_in(&format!("{FREELEECH}{}", table(true, &few())))),
                    search_route(200, HTML, &format!("{FREELEECH}{}", search_page(&fl_shows())), SESSION),
                    Vec::new(),
                ),
            },
            Step::Add { force: false },
            rss("rss"),
            kw("search-page"),
            Step::Site { site: site_of(&few(), &fl_shows(), vec![fl_tab]) },
            kw("one-tab"),
            Step::Site {
                site: site_full(
                    login_ok(),
                    SESSION,
                    torrents_route(
                        200,
                        &logged_in(&format!("<span>Freeleech until: soon</span>{}", table(true, &few()))),
                    ),
                    search_route(200, HTML, &search_page(&fl_shows()), SESSION),
                    Vec::new(),
                ),
            },
            rss("no-datetime"),
        ],
    });
    g.extend([
        Group {
            name: "login",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Stored,
                rss("first"),
                kw("second"),
                Step::Site { site: ended_as(json!({"status": 200, "content_type": HTML, "body": login_page(None)})) },
                kw("renewed"),
                Step::Stored,
                Step::Grab { item: 0 },
                Step::Test,
            ],
        },
        // No grab in the back-off here: Prowlarr's 5.1 s spacing puts it past the time the
        // step records; the clocked groups grab in one.
        Group {
            name: "login-grab",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                rss("rss"),
                Step::Site { site: ended_as(json!({"status": 200, "content_type": HTML, "body": login_page(None)})) },
                Step::Grab { item: 0 },
                kw("after"),
            ],
        },
        Group {
            name: "ended-302",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                rss("rss"),
                Step::Site { site: ended_as(json!({"status": 302, "content_type": HTML, "headers": [["Location", "{BASE}login?next=%2Ftorrents"]], "body": ""})) },
                rss("renewed"),
                Step::Site { site: ended_as(json!({"status": 302, "content_type": HTML, "headers": [["Location", "{BASE}welcome"]], "body": ""})) },
                kw("elsewhere"),
            ],
        },
        Group {
            name: "ended-script",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                rss("rss"),
                Step::Site { site: ended_as(json!({"status": 200, "content_type": HTML, "body": "<html><body><script>fullRedirect('/Login');</script></body></html>"})) },
                rss("renewed"),
                Step::Site { site: ended_as(json!({"status": 200, "content_type": HTML, "body": "<html><body><script>fullRedirect('/');</script></body></html>"})) },
                kw("no-login-word"),
                Step::Site { site: ended_as(json!({"status": 200, "content_type": HTML, "body": "<html><body>SIGN IN NOW please</body></html>"})) },
                kw("upper"),
            ],
        },
        Group {
            name: "login-302",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site_full(json!({"method": "POST", "path": LOGIN, "body_has": "username=", "status": 302, "content_type": HTML, "headers": [["Location", "{BASE}"]], "body": "", "login": true}), SESSION, torrents_route(200, &torrents_page(&few())), search_route(200, HTML, &search_page(&shows()), SESSION), Vec::new()) },
                Step::Add { force: false },
                kw("keyword"),
            ],
        },
        Group {
            name: "creds-escape",
            settings: vec![("username", json!(" dredgr user&=+é ")), ("password", json!("p@ss w&rd=+%;é*(!)~"))],
            steps: vec![
                Step::Site { site: site_full(json!({"method": "POST", "path": LOGIN, "body_has": "username=", "status": 200, "content_type": HTML, "body": logged_in(""), "login": true}), SESSION, torrents_route(200, &torrents_page(&few())), search_route(200, HTML, &search_page(&shows()), SESSION), Vec::new()) },
                Step::Add { force: false },
                rss("rss"),
            ],
        },
        Group {
            name: "login-wrong",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site_full(login_wrong(), SESSION, torrents_route(200, &torrents_page(&few())), search_route(200, HTML, &search_page(&shows()), SESSION), Vec::new()) },
                Step::Add { force: false },
                Step::Site { site: site(&few()) },
                Step::Retry,
                Step::Site { site: site_full(login_wrong(), SESSION2, torrents_route(200, &torrents_page(&few())), search_route(200, HTML, &search_page(&shows()), SESSION2), Vec::new()) },
                kw("after"),
                Step::Test,
            ],
        },
        Group { name: "login-wrong-force", settings: creds(&[]), steps: vec![Step::Site { site: site_full(login_wrong(), SESSION, torrents_route(200, &torrents_page(&few())), search_route(200, HTML, &search_page(&shows()), SESSION), Vec::new()) }, Step::Add { force: true }, rss("rss")] },
        Group { name: "add-empty", settings: creds(&[]), steps: vec![Step::Site { site: site_of(&[], &[], Vec::new()) }, Step::Add { force: false }, Step::ForceIfRefused, rss("rss")] },
    ]);
    for (name, settings, force) in [
        ("add-none", Vec::new(), false),
        ("add-user-only", vec![("username", json!(USER))], false),
        ("add-blank", vec![("username", json!("  ")), ("password", json!("  "))], false),
        ("add-none-force", Vec::new(), true),
    ] {
        g.push(Group { name, settings, steps: vec![Step::Site { site: site(&few()) }, Step::Add { force }] });
    }
    let logins: Vec<(&'static str, Value)> = vec![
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
            "login-no-error",
            json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": login_page(None)}),
        ),
        (
            "login-error-elsewhere",
            json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": "<html><body>Sign in now<div class=\"modal-body\">Not in fail</div></body></html>"}),
        ),
        (
            "login-no-cookie",
            json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": logged_in("")}),
        ),
        (
            "login-302-login",
            json!({"method": "POST", "path": LOGIN, "status": 302, "content_type": HTML, "headers": [["Location", "{BASE}login?failed=1"]], "body": ""}),
        ),
        (
            "login-script",
            json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": HTML, "body": "<html><body><script>fullRedirect('/login');</script></body></html>"}),
        ),
    ];
    for (name, login) in logins {
        let s = site_full(
            login_ok(),
            SESSION,
            torrents_route(200, &torrents_page(&few())),
            search_route(200, HTML, &search_page(&shows()), SESSION),
            vec![login],
        );
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![Step::Site { site: s }, Step::Add { force: false }, Step::ForceIfRefused, rss("rss")],
        });
    }
    let file = |v: Value| {
        let mut v = v;
        v["method"] = json!("GET");
        v["path"] = json!(LOAD);
        v["needs_session"] = json!(true);
        v
    };
    let grabs: Vec<(&'static str, Value)> = vec![
        ("grab-404", file(json!({"status": 404, "content_type": HTML, "body": "<html>Not found</html>"}))),
        ("grab-500", file(json!({"status": 500, "content_type": HTML, "body": "<html>Error</html>"}))),
        (
            "grab-html",
            file(json!({"status": 200, "content_type": HTML, "body": "<html><body>No such torrent</body></html>"})),
        ),
        ("grab-bad", file(json!({"status": 200, "content_type": "application/x-bittorrent", "body": BAD_TORRENT}))),
        (
            "grab-magnet",
            file(
                json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "magnet:?xt=urn:btih:0000000000000000000000000000000000000099&dn=x"]], "body": ""}),
            ),
        ),
        (
            "grab-redirect",
            file(
                json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "{BASE}files/moved.torrent"]], "body": ""}),
            ),
        ),
        (
            "grab-login",
            file(
                json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "{BASE}login"]], "body": ""}),
            ),
        ),
    ];
    for (name, route) in grabs {
        let mut extra = vec![route];
        if name == "grab-redirect" {
            extra.push(json!({"path": "files/moved.torrent", "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
        }
        let s = site_full(
            login_ok(),
            SESSION,
            torrents_route(200, &torrents_page(&few())),
            search_route(200, HTML, &search_page(&shows()), SESSION),
            extra,
        );
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                rss("rss"),
                Step::Site { site: s },
                Step::Grab { item: 0 },
                Step::Site { site: site(&few()) },
                kw("after"),
            ],
        });
    }
    let failing: Vec<(&'static str, Value)> = vec![
        ("e400", search_route(400, HTML, "<html>Bad request</html>", SESSION)),
        ("e403", search_route(403, HTML, "<html>Forbidden</html>", SESSION)),
        ("e404", search_route(404, HTML, "<html>Not found</html>", SESSION)),
        ("e404-shows", search_route(404, HTML, &search_page(&shows()), SESSION)),
        ("e429", search_route(429, HTML, "<html>Too many requests</html>", SESSION)),
        ("e500", search_route(500, HTML, "<html>Server Error</html>", SESSION)),
        ("e503", search_route(503, HTML, "<html>Service unavailable</html>", SESSION)),
        (
            "redirect-page",
            json!({"method": "GET", "path": SEARCH, "status": 302, "content_type": HTML, "headers": [["Location", "{BASE}search2"]], "body": "", "needs_session": true}),
        ),
        ("empty-body", search_route(200, HTML, "", SESSION)),
        ("json", search_route(200, "application/json", "{\"items\": []}", SESSION)),
        (
            "no-set-cookie",
            json!({"method": "GET", "path": SEARCH, "status": 200, "content_type": HTML, "body": search_page(&shows()), "needs_session": true}),
        ),
        ("other-cookie", search_route(200, HTML, &search_page(&shows()), "tz=0")),
    ];
    for (name, route) in failing {
        let mut s = site_searching(route);
        if name == "redirect-page" {
            s["routes"].as_array_mut().expect("routes").push(json!({"path": "search2", "status": 200, "content_type": HTML, "body": search_page(&shows()), "headers": [["Set-Cookie", format!("{SESSION}; path=/")]], "needs_session": true}));
        }
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: s },
                kw("keyword"),
                Step::Site { site: site(&few()) },
                kw("after"),
            ],
        });
    }
    for (name, route) in [
        ("torrents-500", torrents_route(500, "<html>Error</html>")),
        ("torrents-404", torrents_route(404, "<html>Not found</html>")),
        ("torrents-shows", torrents_route(200, &logged_in(&search_page(&shows())))),
    ] {
        let s =
            site_full(login_ok(), SESSION, route, search_route(200, HTML, &search_page(&shows()), SESSION), Vec::new());
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: s },
                rss("rss"),
                Step::Site { site: site(&few()) },
                rss("after"),
            ],
        });
    }
    let tabs_failing: Vec<(&'static str, Value)> = vec![
        ("tab-404", show_route("11", 404, "<html>Not found</html>")),
        ("tab-403", show_route("11", 403, "<html>Forbidden</html>")),
        ("tab-429", show_route("11", 429, "<html>Too many requests</html>")),
        ("tab-500", show_route("11", 500, "<html>Error</html>")),
        (
            "tab-login-302",
            json!({"method": "GET", "path": SHOW, "status": 302, "content_type": HTML, "headers": [["Location", "{BASE}login"]], "body": "", "needs_session": true}),
        ),
        (
            "tab-redirect",
            json!({"method": "GET", "path": SHOW, "query": "id=11&show_mode=torrents&portlet=true&tab=true", "status": 302, "content_type": HTML, "headers": [["Location", "{BASE}show2?id=11"]], "body": "", "needs_session": true}),
        ),
        ("tab-sign-in", show_route("11", 200, &login_page(None))),
        ("tab-script", show_route("11", 200, "<html><body><script>fullRedirect('/login');</script></body></html>")),
        ("tab-empty", show_route("11", 200, "")),
    ];
    for (name, route) in tabs_failing {
        let mut extra = vec![route];
        if name == "tab-redirect" {
            extra.push(json!({"path": "show2", "status": 200, "content_type": HTML, "body": show_page(&shows()[0].eps), "needs_session": true}));
        }
        let s = site_of(&few(), &shows(), extra);
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: s },
                kw("keyword"),
                Step::Site { site: site(&few()) },
                kw("after"),
            ],
        });
    }
    let one = |f: &dyn Fn(&mut Ep)| {
        let mut e = few();
        f(&mut e[0]);
        e
    };
    let first = row_html(&few()[0]);
    let second = row_html(&few()[1]);
    let raw = |r: String| logged_in(&format!("<table id=\"torrent-table\"><tbody>\n{r}{second}</tbody></table>\n"));
    let shapes: Vec<(&'static str, String)> = vec![
        (
            "title-in-element",
            raw(first.replace(
                "<td>Some Show S01E02 1080p WEB-DL",
                "<td><a href=\"show?id=11\">Some Show S01E02 1080p WEB-DL</a>",
            )),
        ),
        (
            "title-after-element",
            raw(first.replace("<td>Some Show S01E02 1080p WEB-DL", "<td><b>NEW</b> Some Show S01E02 1080p WEB-DL")),
        ),
        ("title-spaces", torrents_page(&one(&|e| e.title = "  Some Show S01E02 1080p WEB-DL\n ".into()))),
        ("title-entities", torrents_page(&one(&|e| e.title = "Law &amp; Order S01E02 720p".into()))),
        ("title-blank", torrents_page(&one(&|e| e.title = "   ".into()))),
        ("title-hd-uhd", torrents_page(&one(&|e| e.title = "Show 2160p 720p".into()))),
        ("tds-four", raw(first.replace("<td><img src=\"/img/tv.png\"></td>", ""))),
        (
            "td-extra",
            raw(first.replace("<td><img src=\"/img/tv.png\"></td>", "<td></td><td><img src=\"/img/tv.png\"></td>")),
        ),
        (
            "no-download",
            raw(first.replace(
                "<a href=\"load_torrent?id=1001\" title=\"Download\"><i class=\"icon-download\"></i></a>",
                "",
            )),
        ),
        (
            "no-info",
            raw(first.replace("<a href=\"torrent_info?id=1001\" title=\"Info\"><i class=\"icon-info\"></i></a>", "")),
        ),
        (
            "info-span",
            raw(first
                .replace("<a href=\"torrent_info?id=1001\"", "<span href=\"torrent_info?id=1001\"")
                .replace("<i class=\"icon-info\"></i></a>", "<i class=\"icon-info\"></i></span>")),
        ),
        ("links-absolute", raw(first.replace("href=\"load_torrent?id=1001\"", "href=\"{BASE}load_torrent?id=1001\""))),
        (
            "links-odd",
            raw(first
                .replace("load_torrent?id=1001", "load_torrent?id=10 01&amp;x=é")
                .replace("torrent_info?id=1001", "torrent_info?id=1001#c")),
        ),
        ("info-no-bytes", torrents_page(&one(&|e| e.info = "1.20 GB :25 / :3".into()))),
        ("info-trailing", torrents_page(&one(&|e| e.info = "1.20 GB (1288490188) :25 / :3 (x)".into()))),
        ("info-spaces", torrents_page(&one(&|e| e.info = "1.20 GB (1288490188):25  /  :3".into()))),
        ("info-newline", torrents_page(&one(&|e| e.info = "1.20 GB\n(1288490188)\n  :25 / :3\n".into()))),
        ("info-big", torrents_page(&one(&|e| e.info = "huge (99999999999999999999) :99999999999 / :3".into()))),
        ("info-empty", torrents_page(&one(&|e| e.info = String::new()))),
        (
            "info-markup",
            raw(first.replace(
                "1.20 GB (1288490188) :25 / :3",
                "1.20 GB (1288490188) <i class=\"icon-up\"></i>:25 / <i class=\"icon-down\"></i>:3",
            )),
        ),
        (
            "no-timestamp-chain",
            torrents_page(&{
                let mut e = rows();
                e[0].timestamp = None;
                e.truncate(5);
                e
            }),
        ),
        ("timestamp-text", torrents_page(&one(&|e| e.timestamp = Some("soon".into())))),
        ("timestamp-float", torrents_page(&one(&|e| e.timestamp = Some("1715536200.5".into())))),
        ("timestamp-spaces", torrents_page(&one(&|e| e.timestamp = Some(" 1715536200 ".into())))),
        ("timestamp-negative", torrents_page(&one(&|e| e.timestamp = Some("-86400".into())))),
        ("timestamp-millis", torrents_page(&one(&|e| e.timestamp = Some("1715536200000".into())))),
        (
            "timestamp-elsewhere",
            raw(first.replace(
                "<td><img src=\"/img/tv.png\"></td>",
                "<td><img src=\"/img/tv.png\"><b class=\"datetime\" data-timestamp=\"1600000000\"></b></td>",
            )),
        ),
        ("genres-blank", torrents_page(&one(&|e| e.genres = vec!["  ".into(), " Drama ".into()]))),
        ("genre-label-other", raw(first.replace("class=\"label label-tag\">Drama", "class=\"label\">Drama"))),
        ("table-plain", logged_in(&table(false, &few()))),
        ("row-outside-table", logged_in(&format!("<div>{first}</div>"))),
        ("row-twice", raw(first.clone() + &first)),
    ];
    for (name, body) in shapes {
        let s = site_full(
            login_ok(),
            SESSION,
            torrents_route(200, &body),
            search_route(200, HTML, &search_page(&shows()), SESSION),
            Vec::new(),
        );
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: s },
                rss(name),
            ],
        });
    }
    g
}

/// The second phase, on the stepped clock: the back-off after each of the site's failures, the
/// answers during it, the search once it ran out.
fn clocked() -> Vec<Group> {
    let q = |case: &'static str| search(case, &[("t", "search"), ("q", "Some Show")]);
    let failing = |status: u16, body: &str, retry_after: Option<&str>| {
        let mut r = search_route(status, HTML, body, SESSION);
        if let Some(after) = retry_after {
            r["headers"] = json!([["Retry-After", after]]);
        }
        site_searching(r)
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
    let tab_429 = site_of(
        &few(),
        &shows(),
        vec![
            json!({"method": "GET", "path": SHOW, "query": "id=11&show_mode=torrents&portlet=true&tab=true", "status": 429, "content_type": HTML, "headers": [["Retry-After", "300"]], "body": "<html>Slow down</html>", "needs_session": true}),
        ],
    );
    let tab_login = site_of(&few(), &shows(), vec![show_route("11", 200, &login_page(None))]);
    vec![
        group(
            "c-logged-out",
            site_full(
                login_wrong(),
                SESSION2,
                torrents_route(200, &torrents_page(&few())),
                search_route(200, HTML, &search_page(&shows()), SESSION2),
                Vec::new(),
            ),
        ),
        group(
            "c-login-429",
            site_full(
                json!({"method": "POST", "path": LOGIN, "status": 429, "content_type": HTML, "headers": [["Retry-After", "600"]], "body": "<html>Slow down</html>"}),
                SESSION2,
                torrents_route(200, &torrents_page(&few())),
                search_route(200, HTML, &search_page(&shows()), SESSION2),
                Vec::new(),
            ),
        ),
        group("c-429", failing(429, "<html>Too many requests</html>", None)),
        group("c-429-after", failing(429, "<html>Too many requests</html>", Some("120"))),
        group("c-503", failing(503, "<html>Service unavailable</html>", None)),
        group("c-tab-429", tab_429),
        group("c-tab-login", tab_login),
    ]
}

/// What the recording shows of Prowlarr's Shazbat (goldens `native/shazbat.json` and
/// `native/shazbat-clock.json`): the rules dredgr's follows unless a difference is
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
            "the model changed: `cargo xt compare native shazbat`"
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

    fn header(u: &Value, name: &str) -> Option<String> {
        u["headers"]
            .as_array()
            .and_then(|h| h.iter().find(|kv| kv[0] == name))
            .and_then(|kv| kv[1].as_str())
            .map(str::to_string)
    }

    /// The login: a search answered with the login page logs in (the form, its fields in
    /// order) and is asked again; the first two shows' tabs fetched with the session, `Referer`
    /// the show's page; the term `%20`-escaped, lower case, its season and year cut.
    #[test]
    fn shazbat_logs_in_and_asks_as_prowlarr() {
        let doc = golden(Phase::Cases);
        let renewed = step(&doc, "login", "search", Some("renewed"));
        let search = "GET /search?search=some%20show&portlet=true";
        assert_eq!(
            requests(renewed),
            [
                search,
                "POST /login",
                search,
                "GET /show?id=11&show_mode=torrents&portlet=true&tab=true",
                "GET /show?id=12&show_mode=torrents&portlet=true&tab=true"
            ]
        );
        let form = &renewed["upstream"][1];
        assert_eq!(
            form["body"],
            format!("referer=&query=&tv_timezone=0&username={}&password={}", super::USER, super::PASS)
        );
        let tab = &renewed["upstream"][3];
        assert_eq!(
            (header(tab, "cookie").as_deref(), header(tab, "x-requested-with").as_deref()),
            (Some(super::SESSION2), Some("XMLHttpRequest"))
        );
        assert!(header(tab, "referer").is_some_and(|r| r.ends_with("/show?id=11")));
        let first = |g: &str, case: &str| requests(step(&doc, g, "search", Some(case))).into_iter().next();
        for (g, case, sent) in [
            ("modes-b", "q-season", "some%20show"),
            ("modes-b", "q-sxxexx", "some%20show%20s01e02"),
            ("modes-b", "q-year-only", "2024"),
            ("modes-c", "q-date", "show%20name"),
            ("modes-c", "q-upper", "some%20show%20%C3%A4%C3%B6%20%C4%B0"),
            ("modes-e", "tv-season-ep", "some%20show"),
        ] {
            assert_eq!(first(g, case), Some(format!("GET /search?search={sent}&portlet=true")), "{g} {case}");
        }
        assert_eq!(first("modes-d", "q-only-season").as_deref(), Some("GET /torrents"));
        assert_eq!(requests(step(&doc, "modes-f", "search", Some("movie-q"))), Vec::<String>::new());
        assert_eq!(
            requests(step(&doc, "limit-1", "search", Some("keyword"))).len(),
            4,
            "the search, the login, the search, one tab"
        );
    }

    /// Answers: a search's 429 and 5xx fail, other statuses are read; a show's tab answered
    /// from 400 or asking to sign in fails the search; a redirect is not followed; a row without
    /// its title fails it.
    #[test]
    fn shazbat_fails_as_observed() {
        let doc = golden(Phase::Cases);
        let n = |s: &Value| s["items"].as_array().map_or(0, Vec::len);
        for (g, status) in [
            ("e403", 200),
            ("e404", 200),
            ("e429", 429),
            ("e500", 429),
            ("tab-404", 429),
            ("tab-500", 429),
            ("tab-sign-in", 429),
            ("tab-login-302", 429),
            ("tab-script", 200),
            ("redirect-page", 200),
        ] {
            assert_eq!(step(&doc, g, "search", Some("keyword"))["status"], status, "{g}");
        }
        for g in ["title-in-element", "title-blank", "td-extra", "timestamp-millis"] {
            assert_eq!(step(&doc, g, "search", Some(g))["status"], 429, "{g}");
        }
        assert_eq!(n(step(&doc, "tab-redirect", "search", Some("keyword"))), 2, "the moved tab read empty");
        assert_eq!(n(step(&doc, "rows", "search", Some("rss"))), 7);
        for (g, grab, after) in [
            ("grab-404", 410, 200),
            ("grab-500", 500, 429),
            ("grab-html", 500, 429),
            ("grab-login", 500, 429),
            ("login-grab", 500, 429),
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
    }
}
