//! Anidub: the model of its pages and the case table. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/Anidub.cs` speaks it: a login by form, `GET <base>` for the site's
//! cookies, then `POST <base>index.php` with `login_name`, `login_password` and `login=submit`; a
//! page without `index.php?action=logout` means the session is gone. The latest releases are `GET
//! <base>` (`#dle-content > .story > .story_h > .lcol > h2 > a`), a search `POST
//! <base>index.php?do=search` with DLE's search form (`.searchitem > h3 > a`); every link's page is
//! then fetched (no cookies, `Referer` the base) and holds one release per tab: `#news-title`,
//! `.story_inf > li:nth-child(2)`'s last text (`d-MM-yyyy, HH:mm` Moscow time, `Сегодня`, `Вчера`),
//! `#tabs .torrent_c > div` (the block's id the quality, the tab's `torrent_<id>_info`),
//! `.list.down > .red` (size), `.li_distribute_m`, `.li_swing_m`, `.li_download_m`; the category
//! from the page's path. The file is `<base>engine/download.php?id=<id>` with the session. No
//! account and no page of the site was read: the markup beyond what Prowlarr's parser reads is
//! assumed (a login answered `200` with the logged-in page and the session cookie; pages without a
//! session are the guest page, which sets the site's first cookie).
//!
//! The credentials and cookies are fake.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "anidub",
    implementation: "Anidub",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

pub(super) const USER: &str = "dredgr-user";
pub(super) const PASS: &str = "dredgr-pass-fake-0000-0006";
/// The cookie the guest page sets, the session cookie the login hands out, another for a
/// session renewed.
pub(super) const PRE: &str = "PHPSESSID=dredgr-pre-fake-0002";
pub(super) const SESSION: &str = "dle_password=dredgr-session-fake-0011";
pub(super) const SESSION2: &str = "dle_password=dredgr-session-fake-0012";

pub(super) const INDEX: &str = "index.php";
pub(super) const DOWNLOAD: &str = "engine/download.php";

const HTML: &str = "text/html; charset=utf-8";

pub(super) fn creds(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("username", json!(USER)), ("password", json!(PASS))];
    s.extend(extra.iter().cloned());
    s
}

/// A tab of a release's page: one torrent.
#[derive(Clone)]
pub(super) struct Tab {
    /// The element's id (`torrent_<id>_info`).
    pub id: String,
    pub size: String,
    pub seeders: String,
    pub leechers: String,
    pub grabs: String,
}

/// A quality's block of tabs (`.torrent_c`, its id the quality; none: no id).
#[derive(Clone)]
pub(super) struct Block {
    pub quality: Option<String>,
    pub tabs: Vec<Tab>,
}

/// A release's page and its link on the lists.
#[derive(Clone)]
pub(super) struct Story {
    /// The page's path under the site (`anime_tv/full/101-x.html`).
    pub path: String,
    pub title: String,
    pub date: String,
    pub blocks: Vec<Block>,
}

pub(super) fn tab(id: u32, size: &str, seeders: u32, leechers: u32, grabs: u32) -> Tab {
    Tab {
        id: format!("torrent_{id}_info"),
        size: size.into(),
        seeders: seeders.to_string(),
        leechers: leechers.to_string(),
        grabs: grabs.to_string(),
    }
}

fn block(quality: Option<&str>, tabs: Vec<Tab>) -> Block {
    Block { quality: quality.map(str::to_string), tabs }
}

fn story(path: &str, title: &str, date: &str, blocks: Vec<Block>) -> Story {
    Story { path: path.into(), title: title.into(), date: date.into(), blocks }
}

/// The page of a release: its title, its date, its tabs.
pub(super) fn story_html(s: &Story) -> String {
    let mut out = format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{t} » AniDUB</title></head><body>\n<div id=\"dle-content\"><div class=\"story\"><div class=\"story_h\"><h1 id=\"news-title\">{t}</h1></div>\n<ul class=\"story_inf\"><li><a href=\"{{BASE}}user/AniDUB/\">AniDUB</a></li><li><a href=\"{{BASE}}anime_tv/\">Аниме TV</a> {d}</li><li>Просмотров: 1234</li></ul>\n<div id=\"tabs\"><ul class=\"tabs_nav\"><li><a href=\"#tab1\">Серии</a></li></ul>\n",
        t = s.title,
        d = s.date
    );
    for b in &s.blocks {
        match &b.quality {
            Some(q) => out.push_str(&format!("<div class=\"torrent_c\" id=\"{q}\">")),
            None => out.push_str("<div class=\"torrent_c\">"),
        }
        for t in &b.tabs {
            out.push_str(&format!(
                "<div id=\"{}\"><div class=\"torrent_h\">Серии 1-12</div><ul class=\"list down\"><li class=\"red\">{}</li><li class=\"li_distribute_m\">{}</li><li class=\"li_swing_m\">{}</li><li class=\"li_download_m\">{}</li></ul></div>",
                t.id, t.size, t.seeders, t.leechers, t.grabs
            ));
        }
        out.push_str("</div>\n");
    }
    out.push_str("</div></div></div>\n</body></html>\n");
    out
}

/// The logged-in page around `content` (the logout link the login check looks for).
fn logged_in(content: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>AniDUB</title></head><body>\n<div class=\"loginbox\">dredgr-user <a href=\"{{BASE}}index.php?action=logout\">Выход</a></div>\n<div id=\"dle-content\">\n{content}</div>\n</body></html>\n"
    )
}

/// The latest releases (the site's front page) as a logged-in user sees it.
pub(super) fn main_page(stories: &[Story]) -> String {
    let items: String = stories.iter().map(|s| format!("<div class=\"story\"><div class=\"story_h\"><div class=\"lcol\"><h2><a href=\"{{BASE}}{}\">{}</a></h2></div></div><div class=\"story_c\">…</div></div>\n", s.path, s.title)).collect();
    logged_in(&items)
}

pub(super) fn search_page(stories: &[Story]) -> String {
    let items: String = stories.iter().map(|s| format!("<div class=\"searchitem\"><h3><a href=\"{{BASE}}{}\">{}</a></h3><div class=\"searchtext\">…</div></div>\n", s.path, s.title)).collect();
    logged_in(&format!("<div class=\"search_result\">Найдено {} ответов</div>\n{items}", stories.len()))
}

/// The guest page: the login form, `error` DLE's error box.
pub(super) fn guest_page(error: Option<&str>) -> String {
    let error =
        error.map(|e| format!("<div class=\"berror\"><div class=\"berror_c\"> {e} </div></div>")).unwrap_or_default();
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>AniDUB</title></head><body>\n<div id=\"content\">{error}<form method=\"post\" action=\"\"><input name=\"login_name\"><input type=\"password\" name=\"login_password\"><button type=\"submit\" name=\"login\" value=\"submit\">Войти</button></form></div>\n</body></html>\n"
    )
}

/// The stories of the `rows` group: every category's path, every quality, the date shapes.
pub(super) fn rows() -> Vec<Story> {
    vec![
        story(
            "anime_tv/full/101-ataka-titanov.html",
            "Атака титанов / Shingeki no Kyojin [25 из 25]",
            "12-05-2024, 18:30",
            vec![
                block(Some("tv720"), vec![tab(1011, "8.75 GB", 25, 3, 1200)]),
                block(Some("tv1080"), vec![tab(1012, "14.2 GB", 40, 5, 2400)]),
            ],
        ),
        story(
            "anime_movie/105-kimi-no-na-wa.html",
            "Твоё имя / Kimi no Na wa [Movie]",
            "31-12-2023, 23:30",
            vec![block(Some("bd1080"), vec![tab(1051, "4.37 GB", 120, 7, 9001)])],
        ),
        story(
            "anime_tv/anime_ongoing/102-frieren.html",
            "Провожающая в последний путь Фрирен / Sousou no Frieren [01 из 28]",
            "Сегодня, 10:15",
            vec![block(Some("bd720"), vec![tab(1021, "350.5 MB", 10, 1, 50), tab(1022, "351 MB", 9, 0, 40)])],
        ),
        story(
            "anime_tv/shonen/103-one-piece.html",
            "Ван-Пис / One Piece [1100]",
            "Вчера, 23:59",
            vec![block(Some("hwp"), vec![tab(1031, "120.3 GB", 3, 12, 77)])],
        ),
        story(
            "anime_tv/104-some-show.html",
            "Шоу / Some Show [12 из 12]",
            "1-05-2024, 00:05",
            vec![block(None, vec![tab(1041, "700 MB", 0, 0, 0)])],
        ),
        story(
            "anime_ova/anime_ona/106-ona.html",
            "ОНА / Some ONA [01 из 06]",
            "02-02-2022, 02:02",
            vec![block(Some("web1080"), vec![tab(1061, "1.5 GB", 4, 1, 9)])],
        ),
        story(
            "anime_ova/107-ova.html",
            "ОВА / Some OVA",
            "03-03-2021, 13:03",
            vec![block(Some("TV720"), vec![tab(1071, "512 KB", 1, 1, 1)])],
        ),
        story(
            "dorama/japan_dorama/108-jp.html",
            "Японская дорама / Japanese Drama [10 из 10]",
            "04-04-2020, 04:04",
            vec![block(Some("tv720"), vec![tab(1081, "3 GB", 2, 2, 2)])],
        ),
        story(
            "dorama/korea_dorama/109-kr.html",
            "Корейская дорама / Korean Drama [16 из 16]",
            "05-05-2020, 05:05",
            vec![block(Some("tv720"), vec![tab(1091, "6 GB", 2, 2, 2)])],
        ),
        story(
            "dorama/china_dorama/110-cn.html",
            "Китайская дорама / Chinese Drama",
            "06-06-2020, 06:06",
            vec![block(Some("tv720"), vec![tab(1101, "7 GB", 2, 2, 2)])],
        ),
        story(
            "dorama/111-drama.html",
            "Дорама / Drama",
            "07-07-2020, 07:07",
            vec![block(Some("tv720"), vec![tab(1111, "1 GB", 2, 2, 2)])],
        ),
        story(
            "anons_ongoing/112-anons.html",
            "Анонс / Some Announce [01]",
            "08-08-2020, 08:08",
            vec![block(Some("tv1080"), vec![tab(1121, "1.1 GB", 2, 2, 2)])],
        ),
        story(
            "xxx/113-adult.html",
            "18+ / Adult Show",
            "09-09-2020, 09:09",
            vec![block(Some("tv1080"), vec![tab(1131, "1.2 GB", 2, 2, 2)])],
        ),
        story(
            "manga/114-manga.html",
            "Манга / Some Manga [Том 1]",
            "10-10-2020, 10:10",
            vec![block(None, vec![tab(1141, "80 MB", 2, 2, 2)])],
        ),
        story(
            "ost/115-ost.html",
            "OST / Some Soundtrack",
            "11-11-2020, 11:11",
            vec![block(None, vec![tab(1151, "300 MB", 2, 2, 2)])],
        ),
        story(
            "podcast/117-podcast.html",
            "Подкаст / Some Podcast [05]",
            "12-12-2020, 12:12",
            vec![block(None, vec![tab(1171, "60 MB", 2, 2, 2)])],
        ),
        story(
            "other/118-other.html",
            "Другое / Other Thing",
            "13-12-2020, 13:13",
            vec![block(Some("tv720"), vec![tab(1181, "2 GB", 2, 2, 2)])],
        ),
    ]
}

/// Two stories: the add and the searches of most groups.
pub(super) fn few() -> Vec<Story> {
    rows()[..2].to_vec()
}

/// The front page's route (the latest releases), needing the session.
pub(super) fn root_route(status: u16, body: &str) -> Value {
    json!({"method": "GET", "path": "", "status": status, "content_type": HTML, "body": body, "needs_session": true})
}

/// The search's route, answered `status` with `body`, needing the session.
pub(super) fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "POST", "path": INDEX, "query": "do=search", "status": status, "content_type": content_type, "body": body, "needs_session": true})
}

/// The login: `200`, the logged-in page and the session cookie, when the credentials are
/// right.
pub(super) fn login_ok() -> Value {
    json!({"method": "POST", "path": INDEX, "query": "", "body_has": format!("login_name={USER}&login_password="), "status": 200, "content_type": HTML, "body": logged_in("<div class=\"story\">Добро пожаловать</div>"), "login": true})
}

/// A login the site refuses: the guest page with DLE's error box.
pub(super) fn login_wrong() -> Value {
    json!({"method": "POST", "path": INDEX, "query": "", "status": 200, "content_type": HTML, "body": guest_page(Some("Ошибка авторизации. Неверный логин или пароль."))})
}

/// The routes of `stories`' pages (no session needed).
fn details(stories: &[Story]) -> Vec<Value> {
    stories
        .iter()
        .map(|s| json!({"method": "GET", "path": s.path, "status": 200, "content_type": HTML, "body": story_html(s)}))
        .collect()
}

/// The site with `login` its login, `cookie` its session, `root` and `search` its lists, `extra`
/// routes put first, every story's page and the files (needing the session); pages without the
/// session are the guest page.
pub(super) fn site_full(login: Value, cookie: &str, root: Value, search: Value, extra: Vec<Value>) -> Value {
    let mut routes = extra;
    routes.extend([login, login_wrong(), root, search]);
    routes.extend(details(&rows()));
    routes.push(json!({"method": "GET", "path": DOWNLOAD, "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT, "needs_session": true}));
    json!({"kind": "json", "total": 0, "routes": routes,
        "session": {"cookie": cookie, "logged_out": {"status": 200, "content_type": HTML, "headers": [["Set-Cookie", format!("{PRE}; path=/")]], "body": guest_page(None)}}})
}

/// The site whose lists are `stories`, their pages served too.
pub(super) fn site_of(stories: &[Story], extra: Vec<Value>) -> Value {
    let mut extra = extra;
    extra.extend(details(stories));
    site_full(
        login_ok(),
        SESSION,
        root_route(200, &main_page(stories)),
        search_route(200, HTML, &search_page(stories)),
        extra,
    )
}

pub(super) fn site(stories: &[Story]) -> Value {
    site_of(stories, Vec::new())
}

/// The site whose search answers `search` (the front page `few()`).
fn site_searching(search: Value) -> Value {
    site_full(login_ok(), SESSION, root_route(200, &main_page(&few())), search, Vec::new())
}

fn groups() -> Vec<Group> {
    let kw = |case: &'static str| search(case, &[("t", "search"), ("q", "Attack on Titan")]);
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
                search("keyword", &[("t", "search"), ("q", "Attack on Titan")]),
                search("q-special", &[("t", "search"), ("q", "Café & co +1 \"quoted\" a’b–c 100% (x) [y]")]),
                search("spaces", &[("t", "search"), ("q", "  lead  and   trail  ")]),
                search("q-cyrillic", &[("t", "search"), ("q", "Атака титанов")]),
            ],
        },
        Group {
            name: "modes-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("q-episode", &[("t", "search"), ("q", "Some Show 12")]),
                search("q-number-title", &[("t", "search"), ("q", "Mob Psycho 100")]),
                search("q-number-only", &[("t", "search"), ("q", "86")]),
                search("q-glued", &[("t", "search"), ("q", "Gintama2")]),
                search("q-sxxexx", &[("t", "search"), ("q", "Some Show S01E02")]),
                search("q-lower-se", &[("t", "search"), ("q", "Some Show s1e2")]),
            ],
        },
        Group {
            name: "modes-c",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("q-long-number", &[("t", "search"), ("q", "Show 123456789")]),
                search("q-word-e", &[("t", "search"), ("q", "Some12")]),
                search("q-two-numbers", &[("t", "search"), ("q", "Show 2 12")]),
                search("q-wide-digits", &[("t", "search"), ("q", "Some Show ١٢")]),
                search("q-trailing-space", &[("t", "search"), ("q", "Some Show 12 ")]),
                search("q-dashes", &[("t", "search"), ("q", "Re—Zero – Starting")]),
            ],
        },
        Group {
            name: "modes-d",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("tv-rss", &[("t", "tvsearch")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "Some Show")]),
                search("tv-season", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1")]),
                search("tv-season-ep", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]),
                search("tv-ep-only", &[("t", "tvsearch"), ("q", "Some Show"), ("ep", "12")]),
                search("tv-season-only", &[("t", "tvsearch"), ("season", "3")]),
            ],
        },
        Group {
            name: "modes-e",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("tv-daily", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "2024"), ("ep", "11/05")]),
                search("tv-ep-text", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "2"), ("ep", "5a")]),
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt0320037"), ("q", "Some Show")]),
                search("movie-rss", &[("t", "movie")]),
                search("movie-q", &[("t", "movie"), ("q", "Your Name: The Movie (2016)")]),
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt5311514")]),
            ],
        },
        Group {
            name: "modes-f",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("music", &[("t", "music"), ("q", "Some Soundtrack")]),
                search("music-rss", &[("t", "music")]),
                search("book", &[("t", "book"), ("q", "Some Manga: Part 2")]),
                search("book-rss", &[("t", "book")]),
                search("tv-season0", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "0"), ("ep", "3")]),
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
                search("one", &[("t", "search"), ("q", "titan")]),
                search("tv", &[("t", "tvsearch"), ("q", "zzz"), ("season", "1"), ("ep", "2")]),
                search("movie", &[("t", "movie"), ("q", "zzz")]),
            ],
        },
        // No categories are sent.
        Group {
            name: "cats-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                search("anime", &[("t", "search"), ("cat", "5070")]),
                search("tv", &[("t", "search"), ("cat", "5000")]),
                search("movies", &[("t", "search"), ("cat", "2000")]),
            ],
        },
        Group {
            name: "cats-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                search("custom", &[("t", "search"), ("cat", "100002")]),
                search("unmapped", &[("t", "search"), ("cat", "6010")]),
                search("audio-books", &[("t", "search"), ("cat", "3000,7030")]),
            ],
        },
        // The site has no paging.
        Group {
            name: "paging",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                search("limit-offset", &[("t", "search"), ("limit", "3"), ("offset", "2")]),
                search("offset-only", &[("t", "search"), ("offset", "50")]),
                search("limit-0", &[("t", "search"), ("limit", "0")]),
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
                kw("second"),
                Step::Site {
                    site: site_full(
                        login_ok(),
                        SESSION2,
                        root_route(200, &main_page(&few())),
                        search_route(200, HTML, &search_page(&few())),
                        Vec::new(),
                    ),
                },
                kw("renewed"),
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
                    site: site_full(
                        login_ok(),
                        SESSION2,
                        root_route(200, &main_page(&few())),
                        search_route(200, HTML, &search_page(&few())),
                        Vec::new(),
                    ),
                },
                Step::Grab { item: 0 },
                kw("after"),
                Step::Grab { item: 0 },
            ],
        },
        Group {
            name: "login-302",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_full(
                        json!({"method": "POST", "path": INDEX, "query": "", "body_has": "login_name=", "status": 302, "content_type": HTML, "headers": [["Location", "{BASE}"]], "body": "", "login": true}),
                        SESSION,
                        root_route(200, &main_page(&few())),
                        search_route(200, HTML, &search_page(&few())),
                        details(&few()),
                    ),
                },
                Step::Add { force: false },
                kw("keyword"),
            ],
        },
        Group {
            name: "creds-escape",
            settings: vec![("username", json!(" dredgr user&=+é ")), ("password", json!("p@ss w&rd=+%;é*(!)~"))],
            steps: vec![
                Step::Site {
                    site: site_full(
                        json!({"method": "POST", "path": INDEX, "query": "", "body_has": "login_name=", "status": 200, "content_type": HTML, "body": logged_in(""), "login": true}),
                        SESSION,
                        root_route(200, &main_page(&few())),
                        search_route(200, HTML, &search_page(&few())),
                        Vec::new(),
                    ),
                },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "login-wrong",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_full(
                        login_wrong(),
                        SESSION,
                        root_route(200, &main_page(&few())),
                        search_route(200, HTML, &search_page(&few())),
                        Vec::new(),
                    ),
                },
                Step::Add { force: false },
                Step::Site { site: site(&few()) },
                Step::Retry,
                Step::Site {
                    site: site_full(
                        login_wrong(),
                        SESSION2,
                        root_route(200, &main_page(&few())),
                        search_route(200, HTML, &search_page(&few())),
                        Vec::new(),
                    ),
                },
                kw("after"),
                Step::Test,
            ],
        },
        Group {
            name: "login-wrong-force",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site_full(
                        login_wrong(),
                        SESSION,
                        root_route(200, &main_page(&few())),
                        search_route(200, HTML, &search_page(&few())),
                        Vec::new(),
                    ),
                },
                Step::Add { force: true },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "add-empty",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&[]) },
                Step::Add { force: false },
                Step::ForceIfRefused,
                search("rss", &[("t", "search")]),
            ],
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
    let logins: Vec<(&'static str, Vec<Value>)> = vec![
        (
            "login-500",
            vec![
                json!({"method": "POST", "path": INDEX, "query": "", "status": 500, "content_type": HTML, "body": "<html>Error</html>"}),
            ],
        ),
        (
            "login-403",
            vec![
                json!({"method": "POST", "path": INDEX, "query": "", "status": 403, "content_type": HTML, "body": "<html>Forbidden</html>"}),
            ],
        ),
        (
            "login-429",
            vec![
                json!({"method": "POST", "path": INDEX, "query": "", "status": 429, "content_type": HTML, "body": "<html>Slow down</html>"}),
            ],
        ),
        (
            "login-no-error",
            vec![
                json!({"method": "POST", "path": INDEX, "query": "", "status": 200, "content_type": HTML, "body": guest_page(None)}),
            ],
        ),
        (
            "login-error-elsewhere",
            vec![
                json!({"method": "POST", "path": INDEX, "query": "", "status": 200, "content_type": HTML, "body": "<html><body><div class=\"berror\"><div class=\"berror_c\">Not in content</div></div></body></html>"}),
            ],
        ),
        (
            "login-no-cookie",
            vec![
                json!({"method": "POST", "path": INDEX, "query": "", "status": 200, "content_type": HTML, "body": logged_in("")}),
            ],
        ),
        (
            "login-302-guest",
            vec![
                json!({"method": "POST", "path": INDEX, "query": "", "status": 302, "content_type": HTML, "headers": [["Location", "{BASE}"]], "body": ""}),
            ],
        ),
        (
            "guest-500",
            vec![
                json!({"method": "GET", "path": "", "status": 500, "content_type": HTML, "body": "<html>Error</html>"}),
            ],
        ),
        (
            "guest-404",
            vec![
                json!({"method": "GET", "path": "", "status": 404, "content_type": HTML, "body": "<html>Not found</html>"}),
            ],
        ),
    ];
    for (name, extra) in logins {
        let s = site_full(
            login_ok(),
            SESSION,
            root_route(200, &main_page(&few())),
            search_route(200, HTML, &search_page(&few())),
            extra,
        );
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
    let file = |v: Value| {
        let mut v = v;
        v["method"] = json!("GET");
        v["path"] = json!(DOWNLOAD);
        v["needs_session"] = json!(true);
        v
    };
    let grabs: Vec<(&'static str, Value)> = vec![
        ("grab-404", file(json!({"status": 404, "content_type": HTML, "body": "<html>Not found</html>"}))),
        ("grab-500", file(json!({"status": 500, "content_type": HTML, "body": "<html>Error</html>"}))),
        (
            "grab-html",
            file(json!({"status": 200, "content_type": HTML, "body": "<html><body>Нет такого торрента</body></html>"})),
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
    ];
    for (name, route) in grabs {
        let mut extra = vec![route];
        if name == "grab-redirect" {
            extra.push(json!({"path": "files/moved.torrent", "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
        }
        let s = site_full(
            login_ok(),
            SESSION,
            root_route(200, &main_page(&few())),
            search_route(200, HTML, &search_page(&few())),
            extra,
        );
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
                kw("after"),
            ],
        });
    }
    let failing: Vec<(&'static str, Value)> = vec![
        ("e400", search_route(400, HTML, "<html>Bad request</html>")),
        ("e403", search_route(403, HTML, "<html>Forbidden</html>")),
        ("e403-logged", search_route(403, HTML, &search_page(&few()))),
        ("e404", search_route(404, HTML, "<html>Not found</html>")),
        ("e429", search_route(429, HTML, "<html>Too many requests</html>")),
        ("e500", search_route(500, HTML, "<html>Server Error</html>")),
        ("e500-logged", search_route(500, HTML, &logged_in("Server Error"))),
        ("e503", search_route(503, HTML, "<html>Service unavailable</html>")),
        ("guest", search_route(200, HTML, &guest_page(None))),
        (
            "redirect-page",
            json!({"method": "POST", "path": INDEX, "query": "do=search", "status": 302, "content_type": HTML, "headers": [["Location", "{BASE}search2.php"]], "body": "", "needs_session": true}),
        ),
        ("no-results", search_route(200, HTML, &search_page(&[]))),
        ("empty-body", search_route(200, HTML, "")),
        ("json", search_route(200, "application/json", "{\"items\": []}")),
    ];
    for (name, route) in failing {
        let mut s = site_searching(route);
        if name == "redirect-page" {
            s["routes"].as_array_mut().expect("routes").push(json!({"path": "search2.php", "status": 200, "content_type": HTML, "body": search_page(&few()), "needs_session": true}));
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
    for (name, route) in
        [("root-500", root_route(500, "<html>Error</html>")), ("root-guest", root_route(200, &guest_page(None)))]
    {
        let s = site_full(login_ok(), SESSION, route, search_route(200, HTML, &search_page(&few())), Vec::new());
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: s },
                search("rss", &[("t", "search")]),
                Step::Site { site: site(&few()) },
                kw("after"),
            ],
        });
    }
    let stories = few();
    let first = &stories[0];
    let page_route = |status: u16, body: &str| json!({"method": "GET", "path": first.path, "status": status, "content_type": HTML, "body": body});
    let pages: Vec<(&'static str, Vec<Value>)> = vec![
        ("page-404", vec![page_route(404, "<html>Not found</html>")]),
        ("page-403", vec![page_route(403, "<html>Forbidden</html>")]),
        ("page-429", vec![page_route(429, "<html>Too many requests</html>")]),
        ("page-500", vec![page_route(500, "<html>Error</html>")]),
        (
            "page-redirect",
            vec![
                json!({"method": "GET", "path": first.path, "status": 301, "content_type": HTML, "headers": [["Location", "{BASE}anime_movie/101-moved.html?from=old"]], "body": ""}),
                json!({"method": "GET", "path": "anime_movie/101-moved.html", "status": 200, "content_type": HTML, "body": story_html(first)}),
            ],
        ),
        ("page-guest", vec![page_route(200, &guest_page(None))]),
        ("page-empty", vec![page_route(200, "")]),
    ];
    for (name, extra) in pages {
        let s = site_of(&few(), extra);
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
    let one = |f: &dyn Fn(&mut Story)| {
        let mut s = few()[0].clone();
        f(&mut s);
        story_html(&s)
    };
    let html = story_html(first);
    let shapes: Vec<(&'static str, String)> = vec![
        ("no-title", html.replace(" id=\"news-title\"", "")),
        ("title-spaces", one(&|s| s.title = format!("  {}\n ", s.title))),
        ("title-markup", html.replace("<h1 id=\"news-title\">Атака", "<h1 id=\"news-title\"><b>Атака</b> &amp;")),
        ("no-tabs", one(&|s| s.blocks.clear())),
        (
            "tab-nested",
            html.replace("<div id=\"torrent_1011_info\">", "<div class=\"wrap\"><div id=\"torrent_1011_info\">")
                .replace(
                    "</ul></div></div>\n<div class=\"torrent_c\" id=\"tv1080\">",
                    "</ul></div></div></div>\n<div class=\"torrent_c\" id=\"tv1080\">",
                ),
        ),
        ("tabs-outside", html.replace("<div id=\"tabs\">", "<div id=\"tabz\">")),
        ("quality-blank", one(&|s| s.blocks[0].quality = Some("  ".into()))),
        ("quality-spaces", one(&|s| s.blocks[0].quality = Some(" tv1080 ".into()))),
        ("quality-other", one(&|s| s.blocks[0].quality = Some("WebRip-x".into()))),
        ("tab-no-id", html.replace("<div id=\"torrent_1011_info\">", "<div>")),
        ("tab-odd-id", html.replace("torrent_1011_info", "torrent_10 1&amp;1_info")),
        ("tab-plain-id", html.replace("torrent_1011_info", "t1011")),
        (
            "two-tabs-one-block",
            one(&|s| {
                let extra = s.blocks[1].tabs[0].clone();
                s.blocks[0].tabs.push(extra);
                s.blocks.truncate(1);
            }),
        ),
        ("no-size", html.replace("<li class=\"red\">8.75 GB</li>", "")),
        ("size-cyrillic", one(&|s| s.blocks[0].tabs[0].size = "8,75 ГБ".into())),
        ("size-mib", one(&|s| s.blocks[0].tabs[0].size = "Размер: 1 234.5 MiB".into())),
        ("size-empty", one(&|s| s.blocks[0].tabs[0].size = String::new())),
        ("size-dash", one(&|s| s.blocks[0].tabs[0].size = "-".into())),
        ("no-seeders", html.replace("<li class=\"li_distribute_m\">25</li>", "")),
        ("no-leechers", html.replace("<li class=\"li_swing_m\">3</li>", "")),
        ("no-grabs", html.replace("<li class=\"li_download_m\">1200</li>", "")),
        ("seeders-text", one(&|s| s.blocks[0].tabs[0].seeders = "n/a".into())),
        ("seeders-spaces", one(&|s| s.blocks[0].tabs[0].seeders = " 25\n".into())),
        ("seeders-comma", one(&|s| s.blocks[0].tabs[0].seeders = "1,234".into())),
        ("seeders-sign", one(&|s| s.blocks[0].tabs[0].seeders = "+7".into())),
        ("leechers-neg", one(&|s| s.blocks[0].tabs[0].leechers = "-3".into())),
        ("grabs-big", one(&|s| s.blocks[0].tabs[0].grabs = "99999999999".into())),
        ("list-not-down", html.replace("class=\"list down\"", "class=\"list\"")),
        (
            "no-date-li",
            html.replace("<li>Просмотров: 1234</li>", "")
                .replace("<li><a href=\"{BASE}anime_tv/\">Аниме TV</a> 12-05-2024, 18:30</li>", ""),
        ),
        (
            "date-element-last",
            html.replace("Аниме TV</a> 12-05-2024, 18:30</li>", "Аниме TV</a> 12-05-2024, 18:30<b>!</b></li>"),
        ),
        (
            "date-only-element",
            html.replace(
                "<li><a href=\"{BASE}anime_tv/\">Аниме TV</a> 12-05-2024, 18:30</li>",
                "<li><a href=\"{BASE}anime_tv/\">Аниме TV</a></li>",
            ),
        ),
        ("date-one-digit-day", one(&|s| s.date = "5-05-2024, 18:30".into())),
        ("date-one-digit-month", one(&|s| s.date = "15-5-2024, 18:30".into())),
        ("date-one-digit-hour", one(&|s| s.date = "15-05-2024, 8:30".into())),
        ("date-seconds", one(&|s| s.date = "15-05-2024, 18:30:15".into())),
        ("date-no-comma", one(&|s| s.date = "15-05-2024 18:30".into())),
        ("date-two-spaces", one(&|s| s.date = "15-05-2024,  18:30".into())),
        ("date-bad-day", one(&|s| s.date = "31-02-2024, 18:30".into())),
        ("date-text", one(&|s| s.date = "давно".into())),
        ("date-today-lower", one(&|s| s.date = "сегодня, 10:15".into())),
        ("date-yesterday-midnight", one(&|s| s.date = "Вчера, 00:00".into())),
        ("date-today-late", one(&|s| s.date = "Сегодня, 23:59".into())),
        ("date-leap", one(&|s| s.date = "29-02-2024, 01:30".into())),
    ];
    for (name, body) in shapes {
        let s = site_of(
            &few(),
            vec![json!({"method": "GET", "path": first.path, "status": 200, "content_type": HTML, "body": body})],
        );
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: s },
                search(name, &[("t", "search")]),
            ],
        });
    }
    let second = &stories[1];
    let link = |href: &str| format!("<div class=\"searchitem\"><h3><a href=\"{href}\">x</a></h3></div>\n");
    let lists: Vec<(&'static str, String, Vec<Value>)> = vec![
        (
            "both-kinds",
            logged_in(&format!(
                "<div class=\"story\"><div class=\"story_h\"><div class=\"lcol\"><h2><a href=\"{{BASE}}{}\">a</a></h2></div></div></div>\n{}",
                second.path,
                link(&format!("{{BASE}}{}", first.path))
            )),
            Vec::new(),
        ),
        (
            "href-relative",
            logged_in(&format!("{}{}", link(&first.path), link(&format!("{{BASE}}{}", second.path)))),
            Vec::new(),
        ),
        (
            "href-rooted",
            logged_in(&format!("{}{}", link(&format!("/{}", first.path)), link(&format!("{{BASE}}{}", second.path)))),
            Vec::new(),
        ),
        ("href-empty", logged_in(&format!("{}{}", link(""), link(&format!("{{BASE}}{}", second.path)))), Vec::new()),
        (
            "link-twice",
            logged_in(&format!(
                "{}{}",
                link(&format!("{{BASE}}{}", first.path)),
                link(&format!("{{BASE}}{}", first.path))
            )),
            Vec::new(),
        ),
        (
            "path-case",
            logged_in(&link("{BASE}Anime_TV/full/101-ataka-titanov.html")),
            vec![
                json!({"method": "GET", "path": "Anime_TV/full/101-ataka-titanov.html", "status": 200, "content_type": HTML, "body": html.clone()}),
            ],
        ),
        ("path-query", logged_in(&link(&format!("{{BASE}}{}?page=2", first.path))), Vec::new()),
        (
            "path-prefix",
            logged_in(&link("{BASE}anime_tvx/101.html")),
            vec![
                json!({"method": "GET", "path": "anime_tvx/101.html", "status": 200, "content_type": HTML, "body": html.clone()}),
            ],
        ),
        (
            "path-encoded",
            logged_in(&link("{BASE}anime_tv/full/101-%D0%B0.html")),
            vec![
                json!({"method": "GET", "path": "anime_tv/full/101-%D0%B0.html", "status": 200, "content_type": HTML, "body": html.clone()}),
            ],
        ),
        (
            "links-elsewhere",
            logged_in(&format!(
                "<div class=\"other\"><h3><a href=\"{{BASE}}{}\">x</a></h3></div><div class=\"searchitem\"><h4><a href=\"{{BASE}}{}\">x</a></h4></div>{}",
                first.path,
                first.path,
                link(&format!("{{BASE}}{}", second.path))
            )),
            Vec::new(),
        ),
    ];
    for (name, body, extra) in lists {
        let mut extra = extra;
        extra.push(search_route(200, HTML, &body));
        let s = site_of(&few(), extra);
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: s },
                kw(name),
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
    let page_429 = site_of(
        &few(),
        vec![
            json!({"method": "GET", "path": few()[0].path, "status": 429, "content_type": HTML, "headers": [["Retry-After", "300"]], "body": "<html>Slow down</html>"}),
        ],
    );
    let bad_page = site_of(
        &few(),
        vec![
            json!({"method": "GET", "path": few()[0].path, "status": 200, "content_type": HTML, "body": story_html(&few()[0]).replace(" id=\"news-title\"", "")}),
        ],
    );
    vec![
        group(
            "c-logged-out",
            site_full(
                login_wrong(),
                SESSION2,
                root_route(200, &main_page(&few())),
                search_route(200, HTML, &search_page(&few())),
                Vec::new(),
            ),
        ),
        group(
            "c-login-429",
            site_full(
                json!({"method": "POST", "path": INDEX, "query": "", "status": 429, "content_type": HTML, "headers": [["Retry-After", "600"]], "body": "<html>Slow down</html>"}),
                SESSION2,
                root_route(200, &main_page(&few())),
                search_route(200, HTML, &search_page(&few())),
                Vec::new(),
            ),
        ),
        group("c-429", failing(429, "<html>Too many requests</html>", None)),
        group("c-429-after", failing(429, "<html>Too many requests</html>", Some("120"))),
        group("c-503", failing(503, "<html>Service unavailable</html>", None)),
        group("c-page-429", page_429),
        group("c-bad-page", bad_page),
    ]
}

/// What the recording shows of Prowlarr's Anidub (goldens `native/anidub.json` and
/// `native/anidub-clock.json`): the rules dredgr's follows unless a difference is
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
            "the model changed: `cargo xt compare native anidub`"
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

    /// The login: a list without the logout link logs in (the front page for its cookie, the
    /// form with it) and is asked again; every link's page fetched without cookies; the term's
    /// tail cut.
    #[test]
    fn anidub_logs_in_and_asks_as_prowlarr() {
        let doc = golden(Phase::Cases);
        let pages = ["GET /anime_tv/full/101-ataka-titanov.html", "GET /anime_movie/105-kimi-no-na-wa.html"];
        let renewed = step(&doc, "login", "search", Some("renewed"));
        let mut want = vec!["POST /index.php?do=search", "GET /", "POST /index.php", "POST /index.php?do=search"];
        want.extend(pages);
        assert_eq!(requests(renewed), want);
        let form = &renewed["upstream"][2];
        assert_eq!(form["body"], format!("login_name={}&login_password={}&login=submit", super::USER, super::PASS));
        let header = |u: &Value, name: &str| {
            u["headers"]
                .as_array()
                .and_then(|h| h.iter().find(|kv| kv[0] == name))
                .and_then(|kv| kv[1].as_str())
                .map(str::to_string)
        };
        assert_eq!(header(form, "cookie").as_deref(), Some(super::PRE));
        assert_eq!(header(&renewed["upstream"][3], "cookie"), Some(format!("{}; {}", super::PRE, super::SESSION2)));
        let page = &renewed["upstream"][4];
        assert_eq!(
            (header(page, "cookie"), header(page, "referer").is_some_and(|r| r.ends_with(":18100/"))),
            (None, true)
        );
        let story = |g: &str, case: &str| {
            let s = step(&doc, g, "search", Some(case));
            s["upstream"].as_array().expect("upstream").iter().rev().find_map(|u| {
                u["body"]
                    .as_str()
                    .and_then(|b| b.split("story=").nth(1))
                    .map(|b| b.split('&').next().unwrap_or("").to_string())
            })
        };
        for (g, case, sent) in [
            ("modes-b", "q-number-title", "Mob+Psycho"),
            ("modes-b", "q-number-only", ""),
            ("modes-c", "q-word-e", "Som"),
            ("modes-c", "q-dashes", "Re-Zero+-+Starting"),
            ("modes-d", "tv-season-only", ""),
            ("modes-e", "tv-daily", "Some+Show+2024.11."),
        ] {
            assert_eq!(story(g, case).as_deref(), Some(sent), "{g} {case}");
        }
    }

    /// Answers: a list's 429 and 5xx fail, other statuses are read; a release page that cannot
    /// be read (any status from 400, a field missing, a link not absolute) fails the search; a
    /// page's redirect is not followed; a page whose path names no category gives nothing.
    #[test]
    fn anidub_fails_as_observed() {
        let doc = golden(Phase::Cases);
        let n = |s: &Value| s["items"].as_array().map_or(0, Vec::len);
        for (g, status) in [
            ("e403", 200),
            ("e404", 200),
            ("e429", 429),
            ("e500", 429),
            ("guest", 200),
            ("page-404", 429),
            ("page-403", 429),
            ("page-500", 429),
        ] {
            assert_eq!(step(&doc, g, "search", Some("keyword"))["status"], status, "{g}");
        }
        for g in ["no-title", "no-size", "no-seeders", "no-date-li", "href-relative", "href-empty"] {
            assert_eq!(step(&doc, g, "search", Some(g))["status"], 429, "{g}");
        }
        assert_eq!(n(step(&doc, "page-redirect", "search", Some("keyword"))), 1);
        assert_eq!(n(step(&doc, "path-case", "search", Some("path-case"))), 0);
        assert_eq!(n(step(&doc, "rows", "search", Some("rss"))), 18, "every tab but the page outside the categories");
        for (g, grab, after) in [
            ("grab-404", 410, 200),
            ("grab-500", 500, 429),
            ("grab-html", 500, 429),
            ("grab-magnet", 301, 200),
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
