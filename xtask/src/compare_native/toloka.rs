//! Toloka.to: the model of its pages and the case table. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/Toloka.cs` speaks it (read as data, custom-code rule): a
//! login by form, `POST <base>login.php` with `username`, `password`, `autologin=on`, `ssl=on`,
//! `redirect=` and `login=Вхід`, redirects followed; a page without `logout=true` means the
//! session is gone, and a search's answer without it logs in and asks once more. A search is
//! `GET <base>tracker.php?o=1&s=2&nm=<term>[&sds=1][&f[]=<id>...]` (the term sanitized, each `-`
//! a space, a TV season ` Сезон <n>`), answered with a UTF-8 page whose `table.forumline > tbody
//! > tr[class*=prow]` rows hold the torrents by column: the forum (2nd, `f=`), the title link
//! (3rd), the file (6th), the size's text (7th), grabs (9th), seeders and leechers in a `b`
//! (10th, 11th), the date's text (13th); a gold, authors', silver or bronze image the download
//! factor. The title goes through Prowlarr's Toloka title parser (TV rules in Ukrainian and
//! English, Cyrillic letters stripped by default, leading tags moved to the end). The file is
//! `<base>download.php?id=<n>` with the session. No account and no page of the site was read:
//! the markup beyond what Prowlarr's parser reads is assumed (a login answered `302` to
//! `index.php` with the session cookie; pages without a session are the guest page).

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "toloka",
    implementation: "Toloka",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

const USER: &str = "dredgr-user";
/// Fake, like the cookies; their dashes keep them from looking like secrets to the pre-push
/// check.
const PASS: &str = "dredgr-pass-fake-0000-0008";

const SESSION: &str = "toloka_sid=dredgr-session-fake-0031";
const SESSION2: &str = "toloka_sid=dredgr-session-fake-0032";

const LOGIN: &str = "login.php";
const INDEX: &str = "index.php";
const TRACKER_PHP: &str = "tracker.php";
const DL: &str = "download.php";

const HTML: &str = "text/html; charset=utf-8";

fn creds(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("username", json!(USER)), ("password", json!(PASS))];
    s.extend(extra.iter().cloned());
    s
}

fn page(method: &str, path: &str, status: u16, body: &str, needs_session: bool) -> Value {
    json!({"method": method, "path": path, "status": status, "content_type": HTML, "body": body, "needs_session": needs_session})
}

/// A row of the tracker's table.
#[derive(Clone)]
struct Row {
    id: u32,
    /// The forum's id (`tracker.php?f=<id>`).
    forum: String,
    /// The title link's inner HTML.
    title: String,
    /// The size cell's text.
    size: String,
    /// The seeders' `b`'s text.
    seeders: String,
    leechers: String,
    grabs: String,
    /// The date cell's text.
    date: String,
    /// An image in the title's cell (`gold`, `authors`, `silver`, `bronze`), none: empty.
    icon: String,
}

fn row(id: u32, forum: &str, title: &str, date: &str) -> Row {
    Row {
        id,
        forum: forum.into(),
        title: title.into(),
        size: format!("{}.{} GB", id % 9, id % 100),
        seeders: (id % 50).to_string(),
        leechers: (id % 7).to_string(),
        grabs: (id * 3).to_string(),
        date: date.into(),
        icon: String::new(),
    }
}

/// A row's HTML as the site writes it (thirteen cells).
fn row_html(r: &Row) -> String {
    let icon = if r.icon.is_empty() { String::new() } else { format!(" <img src=\"images/{}.gif\" alt=\"\">", r.icon) };
    format!(
        "<tr class=\"prow{odd}\">\
<td class=\"row1\" align=\"center\"><img src=\"images/folder.gif\" alt=\"\"></td>\
<td class=\"row1\"><a class=\"gen\" href=\"tracker.php?f={forum}\">Розділ {forum}</a></td>\
<td class=\"row1\"><a class=\"topictitle\" href=\"t{id}\">{title}</a>{icon}</td>\
<td class=\"row1\"><a class=\"gen\" href=\"u77\">Автор</a></td>\
<td class=\"row1\" align=\"center\"><span class=\"gensmall\">0</span></td>\
<td class=\"row1\" align=\"center\"><a class=\"genmed\" href=\"download.php?id={id}\"><img src=\"images/icon_dl.gif\" alt=\"DL\"></a></td>\
<td class=\"row1\" align=\"center\">{size}</td>\
<td class=\"row1\" align=\"center\">4</td>\
<td class=\"row1\" align=\"center\">{grabs}</td>\
<td class=\"row1 seedmed\" align=\"center\"><b>{seeders}</b></td>\
<td class=\"row1 leechmed\" align=\"center\"><b>{leechers}</b></td>\
<td class=\"row1\" align=\"center\">0</td>\
<td class=\"row1 gensmall\" align=\"center\">{date}</td>\
</tr>\n",
        odd = 1 + r.id % 2,
        id = r.id,
        forum = r.forum,
        title = r.title,
        size = r.size,
        seeders = r.seeders,
        leechers = r.leechers,
        grabs = r.grabs,
        date = r.date,
    )
}

/// The logged-in page around `content` (the logout link the login check looks for).
fn logged_in(content: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>Toloka.to</title></head><body>\n<div id=\"header\"><a href=\"profile.php?mode=viewprofile&amp;u=1\">dredgr-user</a> <a href=\"login.php?logout=true\">Вихід [ dredgr-user ]</a></div>\n{content}</body></html>\n"
    )
}

/// The tracker's answer: the table with `rows`, or the site's row for none found.
fn tracker_page(rows: &[Row]) -> String {
    let body: String = if rows.is_empty() {
        "<tr><td class=\"row1\" colspan=\"13\" align=\"center\"><span class=\"gen\">Нічого не знайдено</span></td></tr>\n".into()
    } else {
        rows.iter().map(row_html).collect()
    };
    logged_in(&format!(
        "<table class=\"forumline\" width=\"100%\" cellpadding=\"2\" cellspacing=\"1\"><tbody>\n<tr><th>&nbsp;</th><th>Форум</th><th>Тема</th><th>Автор</th><th>&nbsp;</th><th>DL</th><th>Розмір</th><th>Відп.</th><th>Скач.</th><th>S</th><th>L</th><th>Рейт.</th><th>Додано</th></tr>\n{body}</tbody></table>\n"
    ))
}

/// The guest page: the login form, `error` the site's message.
fn guest_page(error: Option<&str>) -> String {
    let error = error
        .map(|e| format!("<table class=\"forumline\" width=\"100%\"><tr><th>Інформація</th></tr><tr><td class=\"row1\"><table width=\"100%\"><tr><td align=\"center\"><span class=\"gen\">{e}<br /><br />Натисніть <a href=\"login.php\">тут</a>, щоб спробувати ще раз</span></td></tr></table></td></tr></table>"))
        .unwrap_or_default();
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>Toloka.to</title></head><body>\n<div id=\"header\"><a href=\"login.php\">Вхід</a></div>\n{error}<form action=\"login.php\" method=\"post\"><input name=\"username\"><input type=\"password\" name=\"password\"><input type=\"checkbox\" name=\"autologin\"><input type=\"submit\" name=\"login\" value=\"Вхід\"></form>\n</body></html>\n"
    )
}

/// The rows of the `rows` group: every category kind, every rule of the title parser, the
/// download factors, dates out of order and alike.
fn rows() -> Vec<Row> {
    let titles: Vec<(&str, &str, &str)> = vec![
        // TV (Телесеріали 5000, HD 5040, Інше 5050, Спорт 5060, Аніме 5070, Документальні 5080).
        ("124", "Пуститися берега / Breaking Bad (Сезон 1-5) (2008-2013) BDRip 1080p Ukr/Eng | Sub Eng", "2024-05-12"),
        ("124", "Гра престолів / Game of Thrones (Сезон 8, серії 1-6 з 6) (2019) WEB-DLRip 1080p", "2024-05-10"),
        ("173", "Шерлок / Sherlock (Сезон 4, Серія 1 з 3) (2017) WEBDL 720p", "2024-05-12"),
        ("124", "Темрява / Dark (Сезон 3, Епізоди 1-8 з 8) (2020) WEBRip 2160p", "2024-04-30"),
        ("124", "Друзі / Friends (Сезон 1, Серії 1,2,3 з 24) (1994) DVD-Rip", "2024-05-11"),
        ("124", "Ходячі мерці / The Walking Dead (Сезон 11, Серії 1-24 з ХХ) (2021) WEB-DL", "2024-05-11"),
        ("124", "Офіс / The Office (Season 2, Episodes 1-22 of 22) (2006) HDTVRip", "2024-05-09"),
        ("124", "Show / Season: 3 / Episode: 5 [2020, WEB-DL]", "2024-05-08"),
        ("124", "Шоу / Show (Seasons 1-3) (2015) WEBDLRip", "2024-05-08"),
        ("124", "Серіал / Series (Сезони 1-2, Серій 20) (2016) WEB-DL", "2024-05-07"),
        ("127", "Наруто / Naruto (Сезон 1, Епізод 12) [2002] [Ukr]", "2024-05-06"),
        ("125", "Мультсеріал / Cartoon Show (Серії 1-10 з 26) (2010) [HDTV 1080i]", "2024-05-05"),
        ("225", "Документальний / Docu (Season 1, Episode: 3) (2019)", "2024-05-04"),
        ("225", "Природа / Nature Episode 4 of 6 (2019) Episodes: 7", "2024-05-04"),
        ("157", "Футбол / Football 2024 Матч 12 (Сезон: 2) [IPTV]", "2024-05-03"),
        ("137", "Мультфільм / Cartoon (Сезон 2, серія 3 з ?) DVD5", "2024-05-02"),
        ("119", "Серіал — Show – Part / Сезон: 1 / Серії: 1-3 з 10 (2021) WEB-DL", "2024-05-01"),
        ("124", "  Серіал   з <wbr>пробілами  &amp; знаками / Show &amp; Co (Сезон 1) (2021)   ", "2024-04-29"),
        // Movies (Українське кіно 2000, Інше 2020, HD 2040, DVD 2070).
        ("117", "Початок / Inception (2010) BDRip 1080p Ukr/Eng | Sub Eng", "2024-04-28"),
        ("96", "Дюна / Dune (2021) 2160p, 4K, HDR, BDRemux Ukr", "2024-04-27"),
        ("117", "Фільм — Movie – Part (2019) WEB-DL", "2024-04-26"),
        ("117", "Тіні забутих предків (1964) DVDRip", "2024-04-25"),
        ("120", "Ґрунт / Ground (2018) WEB-DLRip є ї і", "2024-04-24"),
        ("94", "Фільм / Movie [2005, DVD9] Ukr", "2024-04-23"),
        ("117", "Фільм ( / Режисер) [2001] ( ) [ ] Ukr", "2024-04-22"),
        ("117", "Фільм / Film (x / ) WEB-DL, + + Bonus", "2024-04-21"),
        ("117", "ʼКіноʼ / `Movie` ; (2020) Ukr;", "2024-04-20"),
        ("124", "[Ukr] Серіал / Show (Сезон 1) (2020)", "2024-04-19"),
        ("117", "(2020) [Ukr] Фільм / Movie (Режисер) [Extended]", "2024-04-18"),
        ("117", "  [A] [B] Movie (x) [A] (y)", "2024-04-17"),
        ("117", "Unclosed (tag [one] title [2003, BDRip", "2024-04-16"),
        ("117", "(Fan) Movie )odd( [2004, WEBRip]", "2024-04-15"),
        ("117", "!. [Тег] (Рік) Фільм / Movie", "2024-04-14"),
        // Others: audio (3000, lossless 3040, audiobook 3030, video 3020), books (7000, mags
        // 7010, comics 7030), PC (4000, games 4050, Mac 4030, iOS 4060, Android 4070).
        ("98", "Верді - Аїда (2020) [FLAC] (Сезон 1)", "2024-04-13"),
        ("8", "Виконавець / Artist - Album (2020) MP3 320 kbps", "2024-04-12"),
        ("185", "Шевченко Т. - Кобзар [Читає: Іван, 2015, 128 kbps, MP3]", "2024-04-11"),
        ("33", "Концерт / Concert (2019) WEB-DLRip", "2024-04-10"),
        ("11", "Енциклопедія / Encyclopedia [2010, PDF, UKR]", "2024-04-09"),
        ("181", "Журнал / Magazine №5 (2023) [PDF]", "2024-04-08"),
        ("184", "Комікс / Comic #1 (2022) [CBR]", "2024-04-07"),
        ("10", "Гра / Game [L] [UKR + ENG] (2023) (1.0.5) [Repack]", "2024-04-06"),
        ("9", "Програма / App 1.0 [Win x64] [Ukr]", "2024-04-05"),
        ("27", "Програма / App 2.0 [macOS]", "2024-04-04"),
        ("122", "Застосунок / App 3.0 [iOS]", "2024-04-03"),
        ("211", "Застосунок / App 4.0 [Android] Сезон 2", "2024-04-02"),
        ("40", "Тест", "2024-04-01"),
    ];
    let mut rows: Vec<Row> =
        titles.iter().enumerate().map(|(n, &(forum, title, date))| row(1001 + n as u32, forum, title, date)).collect();
    for (n, icon) in
        [(0, "gold"), (2, "authors"), (3, "silver"), (4, "bronze"), (5, "gold\"> <img src=\"images/silver")]
    {
        rows[n].icon = icon.into();
    }
    rows
}

/// Two rows: the add and the searches of most groups.
fn few() -> Vec<Row> {
    rows()[..2].to_vec()
}

/// The search's route, answered `status` with `body`, needing the session.
fn tracker_route(status: u16, body: &str) -> Value {
    page("GET", TRACKER_PHP, status, body, true)
}

/// The login: `302` to `index.php` with the session cookie, when the credentials are right.
fn login_ok() -> Value {
    json!({"method": "POST", "path": LOGIN, "body_has": format!("username={USER}&password="), "status": 302, "content_type": HTML, "headers": [["Location", "index.php"]], "body": "", "login": true})
}

/// A login the site refuses: the login page with its message.
fn login_wrong() -> Value {
    page(
        "POST",
        LOGIN,
        200,
        &guest_page(Some("Ви ввели неправильне/неактивне ім'я користувача або неправильний пароль.")),
        false,
    )
}

/// The site with `login` its login, `cookie` its session, `tracker` its search, `extra` routes
/// put first; the index page and the files need the session; pages without it are the guest
/// page.
fn site_full(login: Value, cookie: &str, tracker: Value, extra: Vec<Value>) -> Value {
    let mut routes = extra;
    routes.extend([
        login,
        login_wrong(),
        page("GET", INDEX, 200, &logged_in("<div class=\"forums\">Форуми</div>\n"), true),
        page("GET", LOGIN, 200, &guest_page(None), false),
        tracker,
    ]);
    routes.push(json!({"method": "GET", "path": DL, "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT, "needs_session": true}));
    json!({"kind": "json", "total": 0, "routes": routes,
        "session": {"cookie": cookie, "logged_out": {"status": 200, "content_type": HTML, "body": guest_page(None)}}})
}

fn site_of(rows: &[Row], extra: Vec<Value>) -> Value {
    site_full(login_ok(), SESSION, tracker_route(200, &tracker_page(rows)), extra)
}

fn site(rows: &[Row]) -> Value {
    site_of(rows, Vec::new())
}

fn site_searching(route: Value) -> Value {
    site_full(login_ok(), SESSION, route, Vec::new())
}

fn groups() -> Vec<Group> {
    let kw = |case: &'static str| search(case, &[("t", "search"), ("q", "Breaking Bad")]);
    let rss = |case: &'static str| search(case, &[("t", "search")]);
    let mut g = vec![
        // Split so they run at once: Prowlarr waits 2 s between an indexer's requests.
        Group {
            name: "modes-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Caps,
                rss("rss"),
                search("keyword", &[("t", "search"), ("q", "Breaking Bad")]),
                search("q-special", &[("t", "search"), ("q", "Café & co +1 \"quoted\" a’b–c 100% (x) [y]")]),
                search("spaces", &[("t", "search"), ("q", "  lead  and   trail  ")]),
                search("q-cyrillic", &[("t", "search"), ("q", "Пуститися берега")]),
            ],
        },
        Group {
            name: "modes-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("q-ukrainian", &[("t", "search"), ("q", "Україна їжак ґанок є")]),
                search("q-hyphens", &[("t", "search"), ("q", "Spider-Man: Far-From-Home - 2019")]),
                search("q-underscore", &[("t", "search"), ("q", "snake_case-name.2020")]),
                search("q-punct-ends", &[("t", "search"), ("q", "!Show!")]),
                search("q-dashes", &[("t", "search"), ("q", "Re—Zero – Starting")]),
                search("q-only-hyphens", &[("t", "search"), ("q", " - -- ")]),
            ],
        },
        Group {
            name: "modes-c",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("tv-rss", &[("t", "tvsearch")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "Breaking Bad")]),
                search("tv-season", &[("t", "tvsearch"), ("q", "Breaking Bad"), ("season", "2")]),
                search("tv-season-ep", &[("t", "tvsearch"), ("q", "Breaking Bad"), ("season", "2"), ("ep", "5")]),
                search("tv-ep-only", &[("t", "tvsearch"), ("q", "Breaking Bad"), ("ep", "5")]),
                search("tv-season-only", &[("t", "tvsearch"), ("season", "3")]),
            ],
        },
        Group {
            name: "modes-d",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("tv-daily", &[("t", "tvsearch"), ("q", "Show"), ("season", "2024"), ("ep", "11/05")]),
                search("tv-season0", &[("t", "tvsearch"), ("q", "Show"), ("season", "0"), ("ep", "3")]),
                search("tv-imdb", &[("t", "tvsearch"), ("imdbid", "tt0903747"), ("q", "Breaking Bad")]),
                search("movie-q", &[("t", "movie"), ("q", "Inception (2010)")]),
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt1375666")]),
                search("movie-rss", &[("t", "movie")]),
            ],
        },
        Group {
            name: "modes-e",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("music", &[("t", "music"), ("q", "Verdi Aida")]),
                search("music-artist", &[("t", "music"), ("artist", "Verdi")]),
                search("book", &[("t", "book"), ("q", "Кобзар")]),
                search("book-author", &[("t", "book"), ("author", "Шевченко")]),
                search("offset", &[("t", "search"), ("q", "Breaking Bad"), ("offset", "100")]),
                search("limit", &[("t", "search"), ("q", "Breaking Bad"), ("limit", "1")]),
            ],
        },
        // Prowlarr maps forum 137 twice.
        Group {
            name: "cats-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                search("tv", &[("t", "search"), ("cat", "5000")]),
                search("anime", &[("t", "tvsearch"), ("q", "Naruto"), ("cat", "5070")]),
                search("movies-dvd", &[("t", "movie"), ("q", "Cartoon"), ("cat", "2070")]),
                search("custom", &[("t", "search"), ("q", "Breaking Bad"), ("cat", "100124")]),
                search("custom-137", &[("t", "search"), ("q", "x"), ("cat", "100137")]),
                search("two", &[("t", "search"), ("q", "x"), ("cat", "2070,5000")]),
            ],
        },
        Group {
            name: "cats-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                search("audio", &[("t", "music"), ("q", "Verdi"), ("cat", "3000")]),
                search("none-mapped", &[("t", "search"), ("q", "x"), ("cat", "6000")]),
                search("unknown", &[("t", "search"), ("q", "x"), ("cat", "999999")]),
                search("pc", &[("t", "search"), ("q", "x"), ("cat", "4000")]),
                search("movies", &[("t", "movie"), ("q", "x"), ("cat", "2000")]),
            ],
        },
        Group {
            name: "rows",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                rss("rss"),
                Step::Grab { item: 0 },
                Step::Grab { item: 3 },
                kw("keyword"),
            ],
        },
        Group {
            name: "strip-off",
            settings: creds(&[("stripCyrillicLetters", json!(false))]),
            steps: vec![Step::Site { site: site(&rows()) }, Step::Add { force: false }, rss("rss")],
        },
        Group {
            name: "freeleech",
            settings: creds(&[("freeleechOnly", json!(true))]),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                rss("rss"),
                kw("keyword"),
                search("cats", &[("t", "search"), ("q", "x"), ("cat", "2000")]),
            ],
        },
    ];
    g.extend([
        Group {
            name: "login",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Stored,
                kw("first"),
                Step::Site { site: site_full(login_ok(), SESSION2, tracker_route(200, &tracker_page(&few())), Vec::new()) },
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
                kw("first"),
                Step::Site { site: site_full(login_ok(), SESSION2, tracker_route(200, &tracker_page(&few())), Vec::new()) },
                Step::Grab { item: 0 },
                kw("after"),
                Step::Grab { item: 0 },
            ],
        },
        Group {
            name: "login-200",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site_full(json!({"method": "POST", "path": LOGIN, "body_has": "username=", "status": 200, "content_type": HTML, "body": logged_in(""), "login": true}), SESSION, tracker_route(200, &tracker_page(&few())), Vec::new()) },
                Step::Add { force: false },
                kw("keyword"),
            ],
        },
        Group {
            name: "login-wrong",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site_full(login_wrong(), SESSION, tracker_route(200, &tracker_page(&few())), Vec::new()) },
                Step::Add { force: false },
                Step::Site { site: site(&few()) },
                Step::Retry,
                Step::Site { site: site_full(login_wrong(), SESSION2, tracker_route(200, &tracker_page(&few())), Vec::new()) },
                kw("refused"),
                Step::Test,
            ],
        },
        Group { name: "login-wrong-force", settings: creds(&[]), steps: vec![Step::Site { site: site_full(login_wrong(), SESSION, tracker_route(200, &tracker_page(&few())), Vec::new()) }, Step::Add { force: true }, rss("rss")] },
        Group { name: "add-empty", settings: creds(&[]), steps: vec![Step::Site { site: site(&[]) }, Step::Add { force: false }, Step::ForceIfRefused, rss("rss")] },
        Group { name: "creds-cyrillic", settings: vec![("username", json!("Користувач Ї")), ("password", json!("пароль&=+ %"))], steps: vec![Step::Site { site: site_full(json!({"method": "POST", "path": LOGIN, "status": 302, "content_type": HTML, "headers": [["Location", "index.php"]], "body": "", "login": true}), SESSION, tracker_route(200, &tracker_page(&few())), Vec::new()) }, Step::Add { force: false }, kw("keyword")] },
    ]);
    for (name, settings, force) in [
        ("add-none", Vec::new(), false),
        ("add-user-only", vec![("username", json!(USER))], false),
        ("add-blank", vec![("username", json!("  ")), ("password", json!("  "))], false),
        ("add-none-force", Vec::new(), true),
    ] {
        g.push(Group { name, settings, steps: vec![Step::Site { site: site(&few()) }, Step::Add { force }] });
    }
    let login = |status: u16, body: &str| page("POST", LOGIN, status, body, false);
    let logins: Vec<(&'static str, Value)> = vec![
        ("login-no-message", login(200, &guest_page(None))),
        ("login-message-tags", login(200, &guest_page(Some("<b>Неправильний</b> пароль")))),
        ("login-message-spaces", login(200, &guest_page(Some("\n  Неправильний пароль \n")))),
        ("login-message-empty", login(200, &guest_page(Some("")))),
        ("login-500", login(500, "<html>Error</html>")),
        ("login-403", login(403, "<html>Forbidden</html>")),
        ("login-429", login(429, "<html>Slow down</html>")),
        (
            "login-no-cookie",
            json!({"method": "POST", "path": LOGIN, "status": 302, "content_type": HTML, "headers": [["Location", "index.php"]], "body": ""}),
        ),
        (
            "login-to-login",
            json!({"method": "POST", "path": LOGIN, "status": 302, "content_type": HTML, "headers": [["Location", "login.php?redirect=index.php"]], "body": ""}),
        ),
        (
            "login-marker-elsewhere",
            login(200, &format!("{}<!-- logout=true -->", guest_page(Some("Неправильний пароль")))),
        ),
    ];
    for (name, route) in logins {
        let s = site_full(login_ok(), SESSION, tracker_route(200, &tracker_page(&few())), vec![route]);
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![Step::Site { site: s }, Step::Add { force: false }, Step::ForceIfRefused, rss("rss")],
        });
    }
    let file = |v: Value| {
        let mut v = v;
        v["method"] = json!("GET");
        v["path"] = json!(DL);
        v["needs_session"] = json!(true);
        v
    };
    let grabs: Vec<(&'static str, Value)> = vec![
        ("grab-404", file(json!({"status": 404, "content_type": HTML, "body": "<html>Not found</html>"}))),
        ("grab-500", file(json!({"status": 500, "content_type": HTML, "body": "<html>Error</html>"}))),
        ("grab-html", file(json!({"status": 200, "content_type": HTML, "body": "<html><body>Ні</body></html>"}))),
        ("grab-bad", file(json!({"status": 200, "content_type": "application/x-bittorrent", "body": BAD_TORRENT}))),
        (
            "grab-magnet",
            file(
                json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "magnet:?xt=urn:btih:2D2D2D2D2D2D2D2D2D2D2D2D2D2D2D2D2D2D2D2D&tr=http%3A%2F%2Fbt.toloka.to%2Fann"]], "body": ""}),
            ),
        ),
        (
            "grab-redirect",
            file(
                json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "{BASE}files/moved.torrent"]], "body": ""}),
            ),
        ),
        (
            "grab-to-login",
            file(
                json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "login.php?redirect=download.php"]], "body": ""}),
            ),
        ),
    ];
    for (name, route) in grabs {
        let mut extra = vec![route];
        if name == "grab-redirect" {
            extra.push(json!({"path": "files/moved.torrent", "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
        }
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                rss("rss"),
                Step::Site { site: site_of(&few(), extra) },
                Step::Grab { item: 0 },
                Step::Site { site: site(&few()) },
                kw("after"),
            ],
        });
    }
    let redirect = |to: &str| json!({"method": "GET", "path": TRACKER_PHP, "status": 302, "content_type": HTML, "headers": [["Location", to]], "body": "", "needs_session": true});
    let failing: Vec<(&'static str, Value)> = vec![
        ("e400", tracker_route(400, "<html>Bad request</html>")),
        ("e403", tracker_route(403, "<html>Forbidden</html>")),
        ("e403-logged", tracker_route(403, &tracker_page(&few()))),
        ("e404", tracker_route(404, "<html>Not found</html>")),
        ("e429", tracker_route(429, "<html>Too many requests</html>")),
        ("e500", tracker_route(500, "<html>Server Error</html>")),
        ("e500-logged", tracker_route(500, &tracker_page(&few()))),
        ("e503", tracker_route(503, "<html>Service unavailable</html>")),
        ("guest", tracker_route(200, &guest_page(None))),
        ("to-login", redirect("login.php?redirect=tracker.php")),
        ("to-elsewhere", redirect("{BASE}tracker2.php")),
        ("to-elsewhere-logged", redirect("{BASE}tracker2.php")),
        ("no-results", tracker_route(200, &tracker_page(&[]))),
        ("no-table", tracker_route(200, &logged_in("<div>Порожньо</div>"))),
        ("empty-body", tracker_route(200, "")),
        (
            "json",
            json!({"method": "GET", "path": TRACKER_PHP, "status": 200, "content_type": "application/json", "body": "{\"items\": []}", "needs_session": true}),
        ),
        (
            "no-charset",
            json!({"method": "GET", "path": TRACKER_PHP, "status": 200, "content_type": "text/html", "body": tracker_page(&few()), "needs_session": true}),
        ),
    ];
    for (name, route) in failing {
        let mut s = site_searching(route);
        if name == "to-elsewhere-logged" {
            s["routes"]
                .as_array_mut()
                .expect("routes")
                .insert(0, page("GET", "tracker2.php", 200, &tracker_page(&few()), true));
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
    let one = |f: &dyn Fn(&mut Row)| {
        let mut rows = few();
        f(&mut rows[0]);
        tracker_page(&rows)
    };
    let html = tracker_page(&few());
    let first = row_html(&few()[0]);
    let title_link = "<a class=\"topictitle\" href=\"t1001\">";
    let dl_link = "<a class=\"genmed\" href=\"download.php?id=1001\"><img src=\"images/icon_dl.gif\" alt=\"DL\"></a>";
    let forum_link = "<a class=\"gen\" href=\"tracker.php?f=124\">Розділ 124</a>";
    let shapes: Vec<(&'static str, String)> = vec![
        ("no-dl", html.replace(dl_link, "")),
        ("dl-no-href", html.replace(" href=\"download.php?id=1001\"", "")),
        ("dl-abs-href", html.replace("href=\"download.php?id=1001\"", "href=\"{BASE}download.php?id=1001\"")),
        ("dl-in-span", html.replace(dl_link, &format!("<span>{dl_link}</span>"))),
        (
            "no-title-link",
            html.replace(title_link, "<span>")
                .replace(&format!("{}</a>", few()[0].title), &format!("{}</span>", few()[0].title)),
        ),
        ("title-empty", one(&|r| r.title = "  ".into())),
        ("title-only-trimmed", one(&|r| r.title = " / - | ".into())),
        ("title-no-href", html.replace(" href=\"t1001\"", "")),
        ("title-abs-href", html.replace("href=\"t1001\"", "href=\"{BASE}t1001\"")),
        ("forum-unknown", one(&|r| r.forum = "99999".into())),
        ("forum-text", one(&|r| r.forum = "abc".into())),
        ("forum-no-href", html.replace(" href=\"tracker.php?f=124\"", "")),
        ("forum-no-f", html.replace("href=\"tracker.php?f=124\"", "href=\"tracker.php?x=124\"")),
        ("forum-second-f", html.replace("href=\"tracker.php?f=124\"", "href=\"tracker.php?f=124&amp;f=11\"")),
        ("forum-no-link", html.replace(forum_link, "Розділ")),
        ("size-mb", one(&|r| r.size = "700 MB".into())),
        ("size-kb", one(&|r| r.size = "123.4 KB".into())),
        ("size-bytes", one(&|r| r.size = "12345 B".into())),
        ("size-comma", one(&|r| r.size = "1,5 GB".into())),
        ("size-thousands", one(&|r| r.size = "1,234.5 MB".into())),
        ("size-tb", one(&|r| r.size = "1.2 TB".into())),
        ("size-nbsp", one(&|r| r.size = "1.5&nbsp;GB".into())),
        ("size-ukrainian", one(&|r| r.size = "1.5 ГБ".into())),
        ("size-text", one(&|r| r.size = "n/a".into())),
        ("size-empty", one(&|r| r.size = String::new())),
        (
            "seeders-no-b",
            html.replace(
                &format!("seedmed\" align=\"center\"><b>{}</b>", few()[0].seeders),
                "seedmed\" align=\"center\">12",
            ),
        ),
        ("seeders-empty", one(&|r| r.seeders = " ".into())),
        ("seeders-text", one(&|r| r.seeders = "n/a".into())),
        ("seeders-comma", one(&|r| r.seeders = "1,234".into())),
        ("seeders-spaces", one(&|r| r.seeders = " 25\n".into())),
        ("seeders-negative", one(&|r| r.seeders = "-3".into())),
        ("seeders-float", one(&|r| r.seeders = "2.5".into())),
        ("leechers-text", one(&|r| r.leechers = "немає".into())),
        ("leechers-empty", one(&|r| r.leechers = String::new())),
        (
            "leechers-no-b",
            html.replace(
                &format!("leechmed\" align=\"center\"><b>{}</b>", few()[0].leechers),
                "leechmed\" align=\"center\">3",
            ),
        ),
        ("grabs-big", one(&|r| r.grabs = "99999999999".into())),
        ("grabs-comma", one(&|r| r.grabs = "12,345".into())),
        ("grabs-text", one(&|r| r.grabs = "—".into())),
        ("date-time", one(&|r| r.date = "2024-05-12 14:30".into())),
        ("date-dmy", one(&|r| r.date = "12.05.2024".into())),
        ("date-slash", one(&|r| r.date = "05/12/2024".into())),
        ("date-today", one(&|r| r.date = "Today 12:00".into())),
        ("date-yesterday", one(&|r| r.date = "yesterday".into())),
        ("date-ago", one(&|r| r.date = "3 days ago".into())),
        ("date-unix", one(&|r| r.date = "1715538600".into())),
        ("date-ukrainian", one(&|r| r.date = "вчора".into())),
        ("date-month-name", one(&|r| r.date = "12 травня 2024".into())),
        ("date-text", one(&|r| r.date = "x".into())),
        ("date-empty", one(&|r| r.date = String::new())),
        (
            "twelve-cells",
            html.replace(&format!("<td class=\"row1 gensmall\" align=\"center\">{}</td>", few()[0].date), ""),
        ),
        ("row-other-class", html.replace("<tr class=\"prow2\">", "<tr class=\"row2\">")),
        (
            "row-in-thead",
            html.replacen(&first, "", 1).replace("<tbody>\n", &format!("<thead>{first}</thead><tbody>\n")),
        ),
        ("no-tbody", html.replace("<tbody>\n", "").replace("</tbody>", "")),
        ("other-table", html.replace("<table class=\"forumline\"", "<table class=\"forumline-x\"")),
        (
            "nested-table",
            html.replace(
                "<a class=\"topictitle\"",
                "<table><tr class=\"prow1\"><td>x</td></tr></table><a class=\"topictitle\"",
            ),
        ),
        ("same-row-twice", tracker_page(&[few()[0].clone(), few()[0].clone()])),
    ];
    for (name, body) in shapes {
        let s = site_of(&few(), vec![tracker_route(200, &body)]);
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
    let q = |case: &'static str| search(case, &[("t", "search"), ("q", "Breaking Bad")]);
    let failing = |status: u16, body: &str, retry_after: Option<&str>| {
        let mut r = tracker_route(status, body);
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
    let mut bad_row = few();
    bad_row[0].date = "x".into();
    vec![
        group(
            "c-logged-out",
            site_full(login_wrong(), SESSION2, tracker_route(200, &tracker_page(&few())), Vec::new()),
        ),
        group(
            "c-login-429",
            site_full(
                json!({"method": "POST", "path": LOGIN, "status": 429, "content_type": HTML, "headers": [["Retry-After", "600"]], "body": "<html>Slow down</html>"}),
                SESSION2,
                tracker_route(200, &tracker_page(&few())),
                Vec::new(),
            ),
        ),
        group("c-429", failing(429, "<html>Too many requests</html>", None)),
        group("c-429-after", failing(429, "<html>Too many requests</html>", Some("120"))),
        group("c-503", failing(503, "<html>Service unavailable</html>", None)),
        group("c-bad-row", site_searching(tracker_route(200, &tracker_page(&bad_row)))),
    ]
}
