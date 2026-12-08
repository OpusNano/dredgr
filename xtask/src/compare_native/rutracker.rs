//! RuTracker: the model of its pages and the case table. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/RuTracker.cs` speaks it (read as data, custom-code rule): a
//! login by form, `POST <base>forum/login.php` with `login_username`, `login_password`,
//! `login=Login`, `redirect=index.php` (windows-1251), redirects followed; a page without
//! `id="logged-in-username"` means the session is gone, and a search's answer without it logs in
//! and asks once more. A search is `GET <base>forum/tracker.php?nm=<term>[&f=<ids>]` (the term's
//! runs of other characters than Latin and Russian letters and digits each one `%`, a season `
//! ТВ | Сезон: <n>`; at most 200 forum ids a request), answered with a windows-1251 page whose
//! `table#tor-tbl > tbody > tr` rows hold the torrents: `td.f-name-col > div.f-name > a` (the
//! forum, `f=`), `td.t-title-col > div.t-title > a.tLink` (title and topic), `td.tor-size`
//! (`data-ts_text` bytes, `a.tr-dl` the file), the 7th to 10th cells (seeders in a `b`, or `N
//! дн`; leechers; grabs; the date's `data-ts_text`, Unix seconds). The title goes through
//! Prowlarr's title parser (TV and movie rules, the settings' tag moves, `RUS`, Russian letters
//! stripped). The file is `<base>forum/dl.php?t=<id>` with the session; with `useMagnetLinks` the
//! topic's page and its `table.attach a.magnet-link`. No account and no page of the site was read:
//! the markup beyond what Prowlarr's parser reads is assumed (a login answered `302` to
//! `index.php` with the session cookie; pages without a session are the guest page).
//!
//! The credentials and cookies are fake; their dashes keep them from looking like secrets to the
//! pre-push check.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "rutracker",
    implementation: "RuTracker",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

pub(super) const USER: &str = "dredgr-user";
pub(super) const PASS: &str = "dredgr-pass-fake-0000-0007";
pub(super) const SESSION: &str = "bb_session=dredgr-session-fake-0021";
pub(super) const SESSION2: &str = "bb_session=dredgr-session-fake-0022";

pub(super) const LOGIN: &str = "forum/login.php";
pub(super) const INDEX: &str = "forum/index.php";
pub(super) const TRACKER_PHP: &str = "forum/tracker.php";
pub(super) const DL: &str = "forum/dl.php";
pub(super) const TOPIC: &str = "forum/viewtopic.php";

const HTML: &str = "text/html; charset=windows-1251";

pub(super) fn creds(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("username", json!(USER)), ("password", json!(PASS))];
    s.extend(extra.iter().cloned());
    s
}

/// `text` as windows-1251 bytes, one character a byte (the mock's `body_latin1`).
pub(super) fn cp1251(text: &str) -> String {
    let e = dredgr_engine::encoding::lookup("windows-1251").expect("windows-1251");
    text.chars()
        .map(|c| {
            if c.is_ascii() {
                return c;
            }
            (0x80..=0xFFu8)
                .find(|&b| e.decode(&[b]).starts_with(c))
                .map(char::from)
                .unwrap_or_else(|| panic!("{c:?} is not in windows-1251"))
        })
        .collect()
}

pub(super) fn page(method: &str, path: &str, status: u16, body: &str, needs_session: bool) -> Value {
    json!({"method": method, "path": path, "status": status, "content_type": HTML, "body": cp1251(body), "body_latin1": true, "needs_session": needs_session})
}

#[derive(Clone)]
pub(super) struct Row {
    pub id: u32,
    /// The forum's id (`tracker.php?f=<id>`).
    pub forum: String,
    /// The title link's inner HTML.
    pub title: String,
    /// `td.tor-size`'s `data-ts_text`.
    pub size: String,
    /// The seeders' cell's inner HTML.
    pub seeders: String,
    pub leechers: String,
    pub grabs: String,
    /// The date's `data-ts_text` (Unix seconds).
    pub date: String,
}

fn row(id: u32, forum: &str, title: &str, date: u64) -> Row {
    Row {
        id,
        forum: forum.into(),
        title: title.into(),
        size: (u64::from(id) * 1_048_576 + 12_345).to_string(),
        seeders: format!("<b class=\"seedmed\">{}</b>", id % 50),
        leechers: (id % 7).to_string(),
        grabs: (id * 3).to_string(),
        date: date.to_string(),
    }
}

/// A row's HTML as the site writes it (ten cells).
pub(super) fn row_html(r: &Row) -> String {
    format!(
        "<tr id=\"trs-tr-{id}\" class=\"tCenter hl-tr\" data-topic_id=\"{id}\">\
<td class=\"row1 t-ico\"><img src=\"{{BASE}}icon.gif\" alt=\"\"></td>\
<td class=\"row1 t-ico\" title=\"проверено\"><span class=\"tor-icon tor-approved\">&radic;</span></td>\
<td class=\"row1 f-name-col\"><div class=\"f-name\"><a class=\"gen f ts-text\" href=\"tracker.php?f={forum}\">Раздел {forum}</a></div></td>\
<td class=\"row4 med tLeft t-title-col tt\"><div class=\"wbr t-title\"><a data-topic_id=\"{id}\" class=\"med tLink tt-text ts-text hl-tags bold\" href=\"viewtopic.php?t={id}\">{title}</a></div></td>\
<td class=\"row1 u-name-col\"><div class=\"wbr u-name\"><a class=\"med ts-text\" href=\"tracker.php?pid=77\">Раздающий</a></div></td>\
<td class=\"row4 small nowrap tor-size\" data-ts_text=\"{size}\"><a class=\"small tr-dl dl-stub\" href=\"dl.php?t={id}\">1.2&nbsp;GB &#8595;</a></td>\
<td class=\"row4 nowrap\" data-ts_text=\"7\">{seeders}</td>\
<td class=\"row4 leechmed bold\" title=\"Личи\">{leechers}</td>\
<td class=\"row4 small number-format\">{grabs}</td>\
<td class=\"row4 small nowrap\" style=\"padding: 1px 3px 2px;\" data-ts_text=\"{date}\"><p>14-Ноя-23</p></td>\
</tr>\n",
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

/// The logged-in page around `content` (the user name the login check looks for).
fn logged_in(content: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"windows-1251\"><title>Трекер :: RuTracker.org</title></head><body>\n<div id=\"page_header\"><div id=\"logged-in-username-wrap\"><a id=\"logged-in-username\" class=\"truncated-text\" href=\"profile.php?mode=viewprofile&amp;u=1\">dredgr-user</a> <a href=\"login.php?logout=1\">Выход</a></div></div>\n{content}</body></html>\n"
    )
}

/// The tracker's answer: the table with `rows`, or the site's row for none found.
pub(super) fn tracker_page(rows: &[Row]) -> String {
    let body: String = if rows.is_empty() {
        "<tr><td class=\"row1 tCenter pad_8\" colspan=\"10\">Не найдено</td></tr>\n".into()
    } else {
        rows.iter().map(row_html).collect()
    };
    logged_in(&format!(
        "<div id=\"search-results\"><table class=\"forumline tablesorter\" id=\"tor-tbl\"><thead><tr><th>Ф</th><th>Т</th><th>Форум</th><th>Тема</th><th>Автор</th><th>Размер</th><th>S</th><th>L</th><th>С</th><th>Добавлен</th></tr></thead><tbody>\n{body}</tbody><tfoot><tr><td colspan=\"10\">&nbsp;</td></tr></tfoot></table></div>\n"
    ))
}

/// The guest page: the login form, `error` the site's message.
pub(super) fn guest_page(error: Option<&str>) -> String {
    let error = error.map(|e| format!("<h4 class=\"warnColor1 tCenter mrg_16\">{e}</h4>")).unwrap_or_default();
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"windows-1251\"><title>RuTracker.org</title></head><body>\n<div id=\"page_header\"><a href=\"login.php\">Вход</a></div>\n<div id=\"main_content\">{error}<form action=\"login.php\" method=\"post\"><input name=\"login_username\"><input type=\"password\" name=\"login_password\"><input type=\"submit\" name=\"login\" value=\"Вход\"></form></div>\n</body></html>\n"
    )
}

pub(super) fn topic_page(magnet: Option<&str>) -> String {
    let link = magnet
        .map(|m| format!("<a href=\"{m}\" class=\"med magnet-link\" data-topic_id=\"1\">Скачать по magnet-ссылке</a>"))
        .unwrap_or_default();
    logged_in(&format!(
        "<div class=\"post_body\">Описание</div><table class=\"attach bordered med\"><tr><td>{link}<a href=\"dl.php?t=1\" class=\"dl-stub dl-link\">Скачать .torrent</a></td></tr></table>\n"
    ))
}

const MAGNET: &str =
    "magnet:?xt=urn:btih:2D2D2D2D2D2D2D2D2D2D2D2D2D2D2D2D2D2D2D2D&tr=http%3A%2F%2Fbt.t-ru.org%2Fann%3Fmagnet";

/// Unix seconds of the rows' dates (around 2024-05-12).
const T0: u64 = 1_715_538_600;

/// The rows of the `rows` group: every category kind, every rule of the title parser, dates out
/// of order.
pub(super) fn rows() -> Vec<Row> {
    let titles: Vec<(&str, &str)> = vec![
        // TV (Зарубежные сериалы, 5020; Аниме, 5070; Мультсериалы, 5000; СМИ, 5080).
        (
            "189",
            "Во все тяжкие / Breaking Bad / Сезон: 1-5 / Серии: 1-62 из 62 (Винс Гиллиган / Vince Gilligan) [2008, США, драма, BDRip 1080p] MVO (Кураж-Бамбей) + Original + Sub (Rus, Eng)",
        ),
        (
            "189",
            "Игра престолов / Game of Thrones / Сезон: 8 / Серии: 1-6 из 6 (Дэвид Наттер) [2019, США, WEB-DLRip] Dub",
        ),
        ("189", "Шерлок / Sherlock / Сезон: 4 / Серия: 1 из 3 [2017, Великобритания, WEBDL 720p]"),
        ("189", "Тьма / Dark / Сезон: 3 / Эпизоды: 1-8 из 8 [2020, Германия, WEBRip 2160p, 4K] MVO"),
        ("189", "Друзья / Friends / Сезон: 1 / Серии: 1,2,3 из 24 [1994, США, DVD-Rip] 2x VO (Paramount)"),
        ("189", "Ходячие мертвецы / The Walking Dead / Сезон: 11 / Серии: 1-24 из ХХ [2021, США, WEB-DL 1080p]"),
        ("189", "Офис / The Office / ТВ-3 [2007, США, HDTVRip]"),
        ("33", "Наруто / Naruto [ТВ-1] [220 из 220] [2002, Япония, DVDRip]"),
        ("33", "Ван-Пис / One Piece [ТВ] [12+1 из 12+1] [1999, Япония, WEBDLRip]"),
        ("189", "Сериал (Режиссёр-постановщик / Director Name) / Сезон: 2 / Серии: 1-10 из ? [2020, США]"),
        ("19", "Новости дня / Выпуски: 1-50 [2023, SATRip]"),
        ("9", "Кухня / Сезон: 6 / Серии: 1-21 из 21 [2016, Россия, WEB-DL 1080p] Sub Rus, Eng + Original"),
        ("189", "Show / Сезон: 1 [2020, WEB-DL] Original+Sub"),
        ("921", "Мультсериал [ТВ-2] (Студия) [2010, HDTV 1080i] [Сезон: 2 Серии: 5 из 26]"),
        (
            "189",
            "  Сериал   с <wbr>пробелами  &amp; знаками / Show &amp; Co / Сезон: 1 / Серии: 1-3 из 10 [2021, WEB-DL]   ",
        ),
        // Movies (Зарубежное кино, 2010; HD Video, 2040; UHD Video, 2045; 3D, 2060; Наше кино, 2000; DVD, 2070).
        (
            "7",
            "Начало / Inception (Кристофер Нолан / Christopher Nolan) [2010, США, Blu-ray Disc 1080p] Dub + Sub Rus, Eng",
        ),
        ("2198", "Дюна / Dune (Дени Вильнёв) [2021, США, 2160p, 4K, HDR, BDRemux] MVO"),
        ("718", "Фильм — Movie – Part / Фильм [2019, UHD, Blu-ray disc] (Режиссёр)"),
        ("352", "Аватар / Avatar [2009, 3D, BDRip 1080p] R5 Line"),
        ("22", "Брат (Алексей Балабанов) [1997, Россия, драма, DVDRip-AVC]"),
        ("93", "Фильм / Movie [2005, DVD9] AVO (Гаврилов)"),
        ("7", "Фильм ( / Режиссёр) [2001, x / ) WEB-DL] + + + Bonus"),
        ("2198", "Только русское название [2020, Россия, WEB-DL 1080p]"),
        ("7", "Ёлки / Yolki [2010, Россія, і, WEBRip]"),
        // Others: audio (lossless, 3040), audiobook (3030), books (7020), games (4050), other (8010), consoles (1000).
        ("794", "Верди - Аида (Риккардо Мути) - 2020, FLAC (image+.cue), lossless"),
        ("1501", "Толстой Лев - Война и мир [Иванов Иван, 2015, 128 kbps, MP3]"),
        ("2438", "Энциклопедия [2010, PDF, RUS] Blu-ray Disc"),
        ("5", "Игра / Game [L] [RUS + ENG] (2023) (1.0.5) [Repack]"),
        ("240", "Видео - прохождение [2021, WEBRip] Сезон: 1 Серии: 1-3"),
        ("548", "Тест"),
        ("1213", "[Мультфильм] Мульт / Cartoon (Режиссёр) [2012, 3D, BDRip]"),
    ];
    let dates = [
        3, 7, 1, 30, 2, 9, 4, 11, 5, 6, 8, 10, 12, 13, 14, 15, 0, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28,
        29,
    ];
    titles
        .iter()
        .zip(dates)
        .enumerate()
        .map(|(n, (&(forum, title), d))| row(1001 + n as u32, forum, title, T0 - d * 3_600))
        .collect()
}

/// Titles with tags at their start and inside: the settings that move them.
fn tag_rows() -> Vec<Row> {
    let titles: Vec<(&str, &str)> = vec![
        ("189", "(Сериал) [Тег] Показ / Show / Сезон: 1 / Серии: 1-2 из 8 [2020, WEB-DL] (2x MVO)"),
        ("7", "[Фильм] (Старое) Кино / Movie (Режиссёр / Director) [2001, (США), WEB-DL 1080p] [Extended]"),
        ("7", "Кино / Movie [2002, [вложенные] теги, BDRip] (Дубляж (студия)) [Rus]"),
        ("189", "   [A] [B] Show (x) / Сезон: 2 [2021] [A]"),
        ("3040", "(Rock) [Disc 1] Artist - Album (2020) [FLAC] [Disc 1]"),
        ("7", "Unclosed (tag [one] title [2003, BDRip"),
        ("2198", "(Fan) Movie )odd( [2004, WEBRip]"),
    ];
    titles
        .iter()
        .enumerate()
        .map(|(n, &(forum, title))| row(2001 + n as u32, forum, title, T0 - n as u64 * 600))
        .collect()
}

pub(super) fn few() -> Vec<Row> {
    rows()[..2].to_vec()
}

pub(super) fn tracker_route(status: u16, body: &str) -> Value {
    page("GET", TRACKER_PHP, status, body, true)
}

pub(super) fn login_ok() -> Value {
    json!({"method": "POST", "path": LOGIN, "body_has": format!("login_username={USER}&login_password="), "status": 302, "content_type": HTML, "headers": [["Location", "index.php"]], "body": "", "login": true})
}

pub(super) fn login_wrong() -> Value {
    page("POST", LOGIN, 200, &guest_page(Some("неверный пароль")), false)
}

pub(super) fn site_full(login: Value, cookie: &str, tracker: Value, extra: Vec<Value>) -> Value {
    let mut routes = extra;
    routes.extend([
        login,
        login_wrong(),
        page("GET", INDEX, 200, &logged_in("<div class=\"forums\">Форумы</div>\n"), true),
        page("GET", LOGIN, 200, &guest_page(None), false),
        tracker,
    ]);
    routes.push(page("GET", TOPIC, 200, &topic_page(Some(MAGNET)), true));
    routes.push(json!({"method": "GET", "path": DL, "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT, "needs_session": true}));
    let guest = cp1251(&guest_page(None));
    json!({"kind": "json", "total": 0, "routes": routes,
        "session": {"cookie": cookie, "logged_out": {"status": 200, "content_type": HTML, "body": guest, "body_latin1": true}}})
}

pub(super) fn site_of(rows: &[Row], extra: Vec<Value>) -> Value {
    site_full(login_ok(), SESSION, tracker_route(200, &tracker_page(rows)), extra)
}

pub(super) fn site(rows: &[Row]) -> Value {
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
                search("q-cyrillic", &[("t", "search"), ("q", "Во все тяжкие")]),
            ],
        },
        Group {
            name: "modes-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("q-yo", &[("t", "search"), ("q", "Ёлки ёж")]),
                search("q-other-cyrillic", &[("t", "search"), ("q", "Україна їжак ґ")]),
                search("q-underscore", &[("t", "search"), ("q", "snake_case-name.2020")]),
                search("q-punct-ends", &[("t", "search"), ("q", "!Show!")]),
                search("q-digits", &[("t", "search"), ("q", "1917 ١٢")]),
                search("q-dashes", &[("t", "search"), ("q", "Re—Zero – Starting")]),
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
                search("book", &[("t", "book"), ("q", "Война и мир")]),
                search("book-author", &[("t", "book"), ("author", "Толстой")]),
                search("offset", &[("t", "search"), ("q", "Breaking Bad"), ("offset", "100")]),
                search("limit", &[("t", "search"), ("q", "Breaking Bad"), ("limit", "1")]),
            ],
        },
        Group {
            name: "cats-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&rows()) },
                Step::Add { force: false },
                search("tv", &[("t", "search"), ("cat", "5020")]),
                search("anime", &[("t", "tvsearch"), ("q", "Naruto"), ("cat", "5070")]),
                search("movies", &[("t", "movie"), ("q", "Dune"), ("cat", "2000")]),
                search("custom", &[("t", "search"), ("q", "Breaking Bad"), ("cat", "100189")]),
                search("two", &[("t", "search"), ("q", "x"), ("cat", "100189,2045")]),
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
                search("tv-all", &[("t", "tvsearch"), ("q", "x"), ("cat", "5000")]),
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
            name: "tags",
            settings: creds(&[]),
            steps: vec![Step::Site { site: site(&tag_rows()) }, Step::Add { force: false }, rss("rss")],
        },
    ];
    let settings: Vec<(&'static str, Vec<(&'static str, Value)>)> = vec![
        ("russian-letters", vec![("russianLetters", json!(true))]),
        ("add-rus", vec![("addRussianToTitle", json!(true))]),
        ("move-first", vec![("moveFirstTagsToEndOfReleaseTitle", json!(true))]),
        ("move-all", vec![("moveAllTagsToEndOfReleaseTitle", json!(true))]),
        (
            "move-both",
            vec![("moveFirstTagsToEndOfReleaseTitle", json!(true)), ("moveAllTagsToEndOfReleaseTitle", json!(true))],
        ),
        (
            "all-on",
            vec![
                ("russianLetters", json!(true)),
                ("addRussianToTitle", json!(true)),
                ("moveFirstTagsToEndOfReleaseTitle", json!(true)),
            ],
        ),
    ];
    for (name, extra) in settings {
        g.push(Group {
            name,
            settings: creds(&extra),
            steps: vec![Step::Site { site: site(&rows()) }, Step::Add { force: false }, rss("rss")],
        });
        let tags = match name {
            "russian-letters" => "tags-russian-letters",
            "add-rus" => "tags-add-rus",
            "move-first" => "tags-move-first",
            "move-all" => "tags-move-all",
            "move-both" => "tags-move-both",
            _ => "tags-all-on",
        };
        g.push(Group {
            name: tags,
            settings: creds(&extra),
            steps: vec![Step::Site { site: site(&tag_rows()) }, Step::Add { force: false }, rss("rss")],
        });
    }
    g.push(Group {
        name: "magnet",
        settings: creds(&[("useMagnetLinks", json!(true))]),
        steps: vec![
            Step::Site { site: site(&few()) },
            Step::Add { force: false },
            rss("rss"),
            Step::Grab { item: 0 },
            kw("after"),
        ],
    });
    for (name, topic) in [
        ("magnet-none", page("GET", TOPIC, 200, &topic_page(None), true)),
        (
            "magnet-outside",
            page("GET", TOPIC, 200, &logged_in(&format!("<a href=\"{MAGNET}\" class=\"magnet-link\">m</a>")), true),
        ),
        ("magnet-other-href", page("GET", TOPIC, 200, &topic_page(Some("https://example.test/magnet?x")), true)),
        ("magnet-404", page("GET", TOPIC, 404, "<html>Not found</html>", true)),
        ("magnet-500", page("GET", TOPIC, 500, "<html>Error</html>", true)),
    ] {
        g.push(Group {
            name,
            settings: creds(&[("useMagnetLinks", json!(true))]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                rss("rss"),
                Step::Site { site: site_of(&few(), vec![topic]) },
                Step::Grab { item: 0 },
                Step::Site { site: site(&few()) },
                kw("after"),
            ],
        });
    }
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
                Step::Site { site: site_full(json!({"method": "POST", "path": LOGIN, "body_has": "login_username=", "status": 200, "content_type": HTML, "body": cp1251(&logged_in("")), "body_latin1": true, "login": true}), SESSION, tracker_route(200, &tracker_page(&few())), Vec::new()) },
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
        Group { name: "creds-cyrillic", settings: vec![("username", json!("Пользователь Ё")), ("password", json!("пароль&=+ %"))], steps: vec![Step::Site { site: site_full(json!({"method": "POST", "path": LOGIN, "status": 302, "content_type": HTML, "headers": [["Location", "index.php"]], "body": "", "login": true}), SESSION, tracker_route(200, &tracker_page(&few())), Vec::new()) }, Step::Add { force: false }, kw("keyword")] },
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
        ("login-msg-main", login(200, &guest_page(None).replace("<div id=\"main_content\">", "<div id=\"main_content\"><div class=\"msg-main\"> Вы ввели неверный код </div>"))),
        ("login-captcha", login(200, &guest_page(Some("Введите код подтверждения")).replace("<form", "<img src=\"https://static.t-ru.org/captcha/1/x.jpg\"><input name=\"cap_sid\" value=\"abc\"><input name=\"cap_code_abc\"><form"))),
        ("login-no-message", login(200, &guest_page(None))),
        ("login-message-spaces", login(200, &guest_page(Some("\n  <b>неверный</b> пароль \n")))),
        ("login-500", login(500, "<html>Error</html>")),
        ("login-403", login(403, "<html>Forbidden</html>")),
        ("login-429", login(429, "<html>Slow down</html>")),
        ("login-no-cookie", json!({"method": "POST", "path": LOGIN, "status": 302, "content_type": HTML, "headers": [["Location", "index.php"]], "body": ""})),
        ("login-to-login", json!({"method": "POST", "path": LOGIN, "status": 302, "content_type": HTML, "headers": [["Location", "login.php?redirect=index.php"]], "body": ""})),
        ("login-marker-elsewhere", login(200, &format!("{}<!-- id=\"logged-in-username\" -->", guest_page(Some("неверный пароль"))))),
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
        ("grab-html", file(json!({"status": 200, "content_type": HTML, "body": "<html><body>Нет</body></html>"}))),
        ("grab-bad", file(json!({"status": 200, "content_type": "application/x-bittorrent", "body": BAD_TORRENT}))),
        (
            "grab-magnet",
            file(json!({"status": 302, "content_type": "text/plain", "headers": [["Location", MAGNET]], "body": ""})),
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
                json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "login.php?redirect=dl.php"]], "body": ""}),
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
        ("to-elsewhere", redirect("{BASE}forum/tracker2.php")),
        ("to-elsewhere-logged", redirect("{BASE}forum/tracker2.php")),
        ("no-results", tracker_route(200, &tracker_page(&[]))),
        ("no-table", tracker_route(200, &logged_in("<div>Пусто</div>"))),
        ("empty-body", tracker_route(200, "")),
        (
            "json",
            json!({"method": "GET", "path": TRACKER_PHP, "status": 200, "content_type": "application/json", "body": "{\"items\": []}", "needs_session": true}),
        ),
        (
            "no-charset",
            json!({"method": "GET", "path": TRACKER_PHP, "status": 200, "content_type": "text/html", "body": cp1251(&tracker_page(&few())), "body_latin1": true, "needs_session": true}),
        ),
        (
            "utf8-page",
            json!({"method": "GET", "path": TRACKER_PHP, "status": 200, "content_type": "text/html; charset=utf-8", "body": tracker_page(&few()), "needs_session": true}),
        ),
    ];
    for (name, route) in failing {
        let mut s = site_searching(route);
        if name == "to-elsewhere-logged" {
            s["routes"]
                .as_array_mut()
                .expect("routes")
                .insert(0, page("GET", "forum/tracker2.php", 200, &tracker_page(&few()), true));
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
    let shapes: Vec<(&'static str, String)> = vec![
        ("no-dl", html.replace("<a class=\"small tr-dl dl-stub\" href=\"dl.php?t=1001\">1.2&nbsp;GB &#8595;</a>", "1.2&nbsp;GB")),
        ("dl-other-class", html.replace("small tr-dl dl-stub\" href=\"dl.php?t=1001", "small dl-stub\" href=\"dl.php?t=1001")),
        ("no-title-link", html.replace("class=\"med tLink tt-text ts-text hl-tags bold\" href=\"viewtopic.php?t=1001\"", "class=\"med tt-text\" href=\"viewtopic.php?t=1001\"")),
        ("title-empty", one(&|r| r.title = "  ".into())),
        ("title-only-trimmed", one(&|r| r.title = " / - | ".into())),
        ("title-no-href", html.replace(" href=\"viewtopic.php?t=1001\"", "")),
        ("title-abs-href", html.replace("href=\"viewtopic.php?t=1001\"", "href=\"{BASE}forum/viewtopic.php?t=1001\"")),
        ("forum-unknown", one(&|r| r.forum = "99999".into())),
        ("forum-text", one(&|r| r.forum = "abc".into())),
        ("forum-no-href", html.replace(" href=\"tracker.php?f=189\"", "")),
        ("forum-no-f", html.replace("href=\"tracker.php?f=189\"", "href=\"tracker.php?x=189\"")),
        ("forum-second-f", html.replace("href=\"tracker.php?f=189\"", "href=\"tracker.php?f=189&amp;f=33\"")),
        ("forum-no-cell", html.replace("<td class=\"row1 f-name-col\"><div class=\"f-name\"><a class=\"gen f ts-text\" href=\"tracker.php?f=189\">Раздел 189</a></div></td>", "<td class=\"row1\"></td>")),
        ("size-text", one(&|r| r.size = "1.5 GB".into())),
        ("size-empty", one(&|r| r.size = String::new())),
        ("size-no-attr", html.replace(&format!(" data-ts_text=\"{}\"", few()[0].size), "")),
        ("size-negative", one(&|r| r.size = "-5".into())),
        ("seeders-days", one(&|r| r.seeders = "<span class=\"seedmed\" title=\"Не было сидов\">5 дн</span>".into())),
        ("seeders-no-b", one(&|r| r.seeders = "<span class=\"seedmed\">12</span>".into())),
        ("seeders-empty-b", one(&|r| r.seeders = "<b class=\"seedmed\"> </b>".into())),
        ("seeders-text", one(&|r| r.seeders = "<b class=\"seedmed\">n/a</b>".into())),
        ("seeders-comma", one(&|r| r.seeders = "<b class=\"seedmed\">1,234</b>".into())),
        ("seeders-spaces", one(&|r| r.seeders = "<b class=\"seedmed\"> 25\n</b>".into())),
        ("seeders-negative", one(&|r| r.seeders = "<b class=\"seedmed\">-3</b>".into())),
        ("seeders-float", one(&|r| r.seeders = "<b class=\"seedmed\">2.5</b>".into())),
        ("leechers-text", one(&|r| r.leechers = "нет".into())),
        ("leechers-empty", one(&|r| r.leechers = String::new())),
        ("grabs-big", one(&|r| r.grabs = "99999999999".into())),
        ("grabs-comma", one(&|r| r.grabs = "12,345".into())),
        ("grabs-spaced", one(&|r| r.grabs = "12 345".into())),
        ("date-text", one(&|r| r.date = "вчера".into())),
        ("date-empty", one(&|r| r.date = String::new())),
        ("date-ms", one(&|r| r.date = "1715538600000".into())),
        ("date-negative", one(&|r| r.date = "-86400".into())),
        ("date-spaces", one(&|r| r.date = " 1715538600 ".into())),
        ("date-no-attr", html.replace(&format!(" data-ts_text=\"{}\"", few()[0].date), "")),
        ("nine-cells", html.replace(&format!("<td class=\"row4 small nowrap\" style=\"padding: 1px 3px 2px;\" data-ts_text=\"{}\"><p>14-Ноя-23</p></td>", few()[0].date), "")),
        ("extra-cell", html.replace("<td class=\"row1 t-ico\"><img src=\"{BASE}icon.gif\" alt=\"\"></td><td class=\"row1 t-ico\" title=\"проверено\">", "<td class=\"row1 t-ico\"><img src=\"{BASE}icon.gif\" alt=\"\"></td><td>x</td><td class=\"row1 t-ico\" title=\"проверено\">")),
        ("row-in-thead", html.replace("<tbody>\n", "").replace("</thead>", &format!("{first}</thead><tbody>\n"))),
        ("no-tbody", html.replace("<tbody>\n", "").replace("</tbody>", "")),
        ("nested-table", html.replace("<div class=\"wbr t-title\">", "<table><tr><td>x</td></tr></table><div class=\"wbr t-title\">")),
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
