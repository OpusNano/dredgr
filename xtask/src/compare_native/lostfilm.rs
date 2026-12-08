//! LostFilm: the model of its pages and the case table, recorded against Jackett only
//! (Prowlarr never had it). The site's pages are written in the shape Jackett 0.25.103's
//! `LostFilm.cs` reads (nothing was read from the site): `ajaxik.php` taking the login
//! (`type=login`, answering `{"success":true}` with the session's cookie, or an `error` code),
//! the logout and the series search (`type=search`, `val` the words, answering
//! `{"data":{"series":[..]}}` or `{"data":false}`); the newest episodes at `new` (`div.row`s,
//! each linking an episode's page); a series' page per season and for every season, a
//! `div.serie-block` per season with its whole-season button and the episodes' table; an
//! episode's page with its button and its dates; `v_search.php?c=..&s=..&e=..` answering a
//! `meta` refresh to `V/?..`, the files page, one `div.inner-box--item` per quality linking
//! `td.php?s=..`. Pages that need the session answer the guests' page (`href="/login"`)
//! without it. Every other search finds no series; the torrents are fake.

use serde_json::{Value, json};

use super::avistaz::{TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "lostfilm",
    implementation: "LostFilm",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

const HTML: &str = "text/html; charset=UTF-8";
const JSON: &str = "application/json";

/// The guests' page: what a page needing the session is without it.
const GUEST: &str = r#"<html><body><div class="header"><a href="/login">Вход</a></div></body></html>"#;

/// An episode or season: its series' id and path, season, episode (999: the whole season),
/// English and Russian names, title, date, whether it is out.
#[derive(Clone, Copy)]
struct Ep {
    c: u32,
    path: &'static str,
    series: &'static str,
    season: u32,
    episode: u32,
    title: &'static str,
    date: &'static str,
    out: bool,
}

const PB: &str = "Prison_Break";
const BB: &str = "Breaking_Bad";

const fn ep(
    c: u32,
    path: &'static str,
    series: &'static str,
    season: u32,
    episode: u32,
    title: &'static str,
    date: &'static str,
) -> Ep {
    Ep { c, path, series, season, episode, title, date, out: true }
}

const EPISODES: &[Ep] = &[
    Ep { out: false, ..ep(119, PB, "Prison Break", 5, 10, "Behind the Eyes", "30.05.2017") },
    ep(119, PB, "Prison Break", 5, 9, "Ogygia", "23.05.2017"),
    ep(119, PB, "Prison Break", 5, 8, "Progeny", "16.05.2017"),
    ep(119, PB, "Prison Break", 4, 2, "Breaking and Entering", "08.09.2008"),
    ep(119, PB, "Prison Break", 4, 1, "Scylla", "01.09.2008"),
    ep(7, BB, "Breaking Bad", 5, 16, "Felina", "29.09.2013"),
];

/// The whole seasons: (series id, path, series, season, out).
const SEASONS: &[(u32, &str, &str, u32, bool)] =
    &[(119, PB, "Prison Break", 5, false), (119, PB, "Prison Break", 4, true), (7, BB, "Breaking Bad", 5, true)];

/// The code `PlayEpisode` takes: the series' id, then the season and episode in three digits.
fn code(c: u32, season: u32, episode: u32) -> String {
    format!("{c}{season:03}{episode:03}")
}

fn episode_path(e: &Ep) -> String {
    format!("series/{}/season_{}/episode_{}", e.path, e.season, e.episode)
}

fn block(c: u32, season: u32, out: bool) -> String {
    let rows: String = EPISODES
        .iter()
        .filter(|e| e.c == c && e.season == season)
        .map(|e| {
            let class = if e.out { "" } else { " class=\"not-available\"" };
            format!(
                r#"<tr{class}><td class="alpha"></td><td class="beta">{}.{}</td><td class="gamma"><div>{}<br><span class="gray-color2 small-text">Русское название</span></div></td><td class="delta" onclick="goTo('/{}/',false)"><span class="small-text">Eng: {}</span></td><td class="zeta"><div class="external-btn{}" onclick="PlayEpisode('{}')"></div></td></tr>"#,
                e.season,
                e.episode,
                e.title,
                episode_path(e),
                e.date,
                if e.out { "" } else { " inactive" },
                code(c, e.season, e.episode),
            )
        })
        .collect();
    format!(
        r#"<div class="serie-block"><h2>{season} сезон</h2><div class="movie-details-block"><div class="external-btn{}" onclick="PlayEpisode('{}')"></div><div class="haveseen-btn" data-code="{c}-{season}"></div></div><table class="movie-parts-list"><tbody>{rows}</tbody></table></div>"#,
        if out { "" } else { " inactive" },
        code(c, season, 999),
    )
}

fn page(body: &str) -> String {
    format!(
        r#"<!DOCTYPE html><html><head><title>LostFilm.TV</title></head><body><div class="header"><a href="/my">Профиль</a></div>{body}</body></html>"#
    )
}

fn route(method: &str, path: &str, query: Option<&str>, content_type: &str, body: &str, needs_session: bool) -> Value {
    let mut r = json!({"method": method, "path": path, "status": 200, "content_type": content_type, "body": body, "needs_session": needs_session});
    if let Some(q) = query {
        r["query"] = json!(q);
    }
    r
}

fn ajax(body_has: &str, answer: &str) -> Value {
    json!({"method": "POST", "path": "ajaxik.php", "body_has": body_has, "status": 200, "content_type": JSON, "body": answer})
}

/// A files page's items: (quality text, size text, file key).
fn files(series: &str, title: &str, items: &[(&str, &str, String)]) -> String {
    let items: String = items
        .iter()
        .map(|(q, size, key)| format!(r#"<div class="inner-box--item"><div class="inner-box--label">{q}</div><div class="inner-box--link main"><a href="{{BASE}}td.php?s={key}">{q}</a></div><div class="inner-box--desc">Видео: {q}. Размер: {size}. Перевод: Многоголосый закадровый</div></div>"#))
        .collect();
    page(&format!(
        r#"<div class="inner-box--subtitle">{series}, 5 сезон 9 серия</div><div class="inner-box--text">Название ({title})</div>{items}"#
    ))
}

#[derive(Clone, Copy, PartialEq)]
enum Files {
    Ok,
    /// Prison Break 5x9's is blocked in Russia, 5x8's an error page.
    Odd,
}

/// The site: `login` the login's answer, `new` the newest page's rows (episode paths from the
/// site's root), `cookie` the session cookie it hands out.
fn site_full(login: &str, new: &[String], cookie: &str, files_kind: Files) -> Value {
    let mut routes = vec![
        json!({"method": "POST", "path": "ajaxik.php", "body_has": "type=login", "status": 200, "content_type": JSON, "body": login, "login": true}),
        ajax("type=logout", r#"{"result":"ok"}"#),
        ajax("val=Prison+Break+Ogygia", r#"{"data":false,"result":"ok"}"#),
        ajax("val=Prison+Break", &json!({"data": {"series": [{"id": "119", "title": "Побег", "title_orig": "Prison Break", "link": "/series/Prison_Break"}]}, "result": "ok"}).to_string()),
        ajax("val=Break", &json!({"data": {"series": [{"id": "119", "title": "Побег", "title_orig": "Prison Break", "link": "/series/Prison_Break"}, {"id": "7", "title": "Во все тяжкие", "title_orig": "Breaking Bad", "link": "/series/Breaking_Bad"}]}, "result": "ok"}).to_string()),
        ajax("type=search", r#"{"data":false,"result":"ok"}"#),
    ];
    let rows: String = new
        .iter()
        .map(|p| {
            format!(
                r#"<div class="row"><a class="new-movie" href="{p}" title="x"><div class="title">x</div></a></div>"#
            )
        })
        .collect();
    routes.push(route("GET", "new", None, HTML, &page(&rows), true));
    for &(c, path, _, season, out) in SEASONS {
        routes.push(route(
            "GET",
            &format!("series/{path}/season_{season}"),
            None,
            HTML,
            &page(&block(c, season, out)),
            true,
        ));
    }
    for path in [PB, BB] {
        let blocks: String =
            SEASONS.iter().filter(|s| s.1 == path).map(|&(c, _, _, season, out)| block(c, season, out)).collect();
        routes.push(route("GET", &format!("series/{path}/seasons"), None, HTML, &page(&blocks), true));
    }
    for e in EPISODES {
        let button = format!(
            r#"<div class="external-btn{}" onclick="PlayEpisode('{}')"></div>"#,
            if e.out { "" } else { " inactive" },
            code(e.c, e.season, e.episode)
        );
        let (d, m, y) = (&e.date[..2], &e.date[3..5], &e.date[6..]);
        let month = [
            "января",
            "февраля",
            "марта",
            "апреля",
            "мая",
            "июня",
            "июля",
            "августа",
            "сентября",
            "октября",
            "ноября",
            "декабря",
        ][m.parse::<usize>().expect("a month") - 1];
        let body = page(&format!(
            r#"<div class="title-block"><div class="details-pane"><div class="left-box">Дата выхода ru: {d} {month} {y} г.<br>Дата выхода eng: {d} {month} {y} г.</div></div></div>{button}"#
        ));
        let path = episode_path(e);
        routes.push(route("GET", &path, None, HTML, &body, true));
        routes.push(route("GET", &format!("{path}/"), None, HTML, &body, true));
    }
    let mut all: Vec<(u32, &str, u32, u32)> =
        EPISODES.iter().filter(|e| e.out).map(|e| (e.c, e.series, e.season, e.episode)).collect();
    all.extend(SEASONS.iter().filter(|s| s.4).map(|s| (s.0, s.2, s.3, 999)));
    for (c, series, season, episode) in all {
        let e = if episode == 999 { String::new() } else { episode.to_string() };
        let query = format!("c={c}&s={season}&e={}", if e.is_empty() { "999".to_string() } else { e.clone() });
        routes.push(route(
            "GET",
            "v_search.php",
            Some(&query),
            HTML,
            &format!(
                r#"<html><head><meta http-equiv="refresh" content="0; url=/V/?{}"></head><body></body></html>"#,
                query.replace('&', "&amp;")
            ),
            true,
        ));
        let key = format!("{c}-{season}-{episode}");
        let title =
            EPISODES.iter().find(|x| x.c == c && x.season == season && x.episode == episode).map_or("", |x| x.title);
        let body = match (files_kind, c, season, episode) {
            (Files::Odd, 119, 5, 9) => page("<p>Контент недоступен на территории Российской Федерации</p>"),
            (Files::Odd, 119, 5, 8) => page("<p>Ошибка: раздача не найдена</p>"),
            _ => files(
                series,
                title,
                &[
                    ("SD", "541.25 МБ", format!("{key}-sd")),
                    ("1080p WEB-DLRip", "2.10 ГБ", format!("{key}-1080")),
                    ("720 HDTVRip", "1,05 ГБ", format!("{key}-720")),
                ],
            ),
        };
        routes.push(route("GET", "V/", Some(&query), HTML, &body, false));
        for q in ["sd", "1080", "720"] {
            routes.push(json!({"method": "GET", "path": "td.php", "query": format!("s={key}-{q}"), "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
        }
    }
    json!({"kind": "json", "total": 0, "routes": routes,
        "session": {"cookie": cookie, "logged_out": {"status": 200, "content_type": HTML, "body": GUEST}}})
}

const OK_LOGIN: &str = r#"{"name":"dredgr","success":true,"result":"ok"}"#;

fn newest() -> Vec<String> {
    vec![
        "/series/Prison_Break/season_5/episode_9/".into(),
        "/series/Prison_Break/season_5/episode_8/".into(),
        "/series/Prison_Break/season_4/episode_2/".into(),
    ]
}

fn site() -> Value {
    site_full(OK_LOGIN, &newest(), "lf_session=dredgr-lf-session-0001", Files::Ok)
}

fn creds() -> Vec<(&'static str, Value)> {
    vec![("username", json!("dredgr@example.org")), ("password", json!("dredgr\"pass\\word"))]
}

/// A group of its own: the site as `site` plays it, an add, then `steps`.
fn variant(name: &'static str, site: Value, steps: Vec<Step>) -> Group {
    let mut all = vec![Step::Site { site }, Step::Add { force: false }];
    all.extend(steps);
    Group { name, settings: creds(), steps: all }
}

/// A group added while the site answers well, which then answers as `site` does.
fn turned(name: &'static str, site: Value, steps: Vec<Step>) -> Group {
    let mut all = vec![Step::Site { site: self::site() }, Step::Add { force: false }, Step::Site { site }];
    all.extend(steps);
    Group { name, settings: creds(), steps: all }
}

fn groups() -> Vec<Group> {
    let tv = |case: &'static str, extra: &[(&'static str, &'static str)]| {
        let mut p = vec![("t", "tvsearch"), ("q", "Prison Break")];
        p.extend_from_slice(extra);
        search(case, &p)
    };
    vec![
        variant(
            "modes-a",
            site(),
            vec![
                Step::Caps,
                Step::Test,
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "Prison Break")]),
                tv("tv-season", &[("season", "4")]),
                tv("tv-ep", &[("season", "5"), ("ep", "9")]),
            ],
        ),
        variant(
            "modes-b",
            site(),
            vec![
                tv("tv-season-ongoing", &[("season", "5")]),
                tv("tv-ep-only", &[("ep", "8")]),
                search("episode-title", &[("t", "tvsearch"), ("q", "Prison Break Ogygia")]),
                search("two-series", &[("t", "search"), ("q", "Break")]),
                search("none", &[("t", "search"), ("q", "Nothing Here")]),
                search("tv-rss", &[("t", "tvsearch")]),
                search("movie-q", &[("t", "movie"), ("q", "Prison Break")]),
                search("cat-movies", &[("t", "search"), ("q", "Prison Break"), ("cat", "2000")]),
            ],
        ),
        variant(
            "rows",
            site(),
            vec![search("rss", &[("t", "search")]), Step::Grab { item: 0 }, Step::Grab { item: 4 }],
        ),
        turned(
            "files-odd",
            site_full(OK_LOGIN, &newest(), "lf_session=dredgr-lf-session-0001", Files::Odd),
            vec![search("rss", &[("t", "search")])],
        ),
        turned(
            "expired",
            site_full(OK_LOGIN, &newest(), "lf_session=dredgr-lf-session-0002", Files::Ok),
            vec![tv("tv-ep", &[("season", "5"), ("ep", "9")])],
        ),
        turned(
            "search-html",
            site_with_search("<html><body>Server in maintenance</body></html>"),
            vec![search("keyword", &[("t", "search"), ("q", "Prison Break")])],
        ),
        turned("new-500", new_500(), vec![search("rss", &[("t", "search")])]),
        variant(
            "add-refused",
            site_full(r#"{"error":3,"result":"ok"}"#, &newest(), "lf_session=dredgr-lf-session-0001", Files::Ok),
            Vec::new(),
        ),
        variant(
            "add-captcha",
            site_full(r#"{"error":1,"result":"ok"}"#, &newest(), "lf_session=dredgr-lf-session-0001", Files::Ok),
            Vec::new(),
        ),
        variant("add-empty", site_full(OK_LOGIN, &[], "lf_session=dredgr-lf-session-0001", Files::Ok), Vec::new()),
        answered("captcha-answered", CAPTCHA_ANSWER, vec![search("rss", &[("t", "search")])]),
        answered("captcha-wrong", "dredgr-wrong", Vec::new()),
    ]
}

const CAPTCHA_ANSWER: &str = "dredgr7";

const CAPTCHA_COOKIE: &str = "PHPSESSID=dredgr-captcha-0001";

/// The site after failed logins: a login without the captcha's answer is refused with `error`
/// 1; the login page shows the captcha (`img#captcha_pictcha`), its image served apart.
fn captcha_site() -> Value {
    let mut s = site();
    let routes = s["routes"].as_array_mut().expect("routes");
    routes.insert(0, json!({"method": "POST", "path": "ajaxik.php", "body_has": format!("captcha={CAPTCHA_ANSWER}"), "status": 200, "content_type": JSON, "body": OK_LOGIN, "login": true}));
    let login = routes.iter_mut().find(|r| r["body_has"] == "type=login").expect("the login route");
    login["body"] = json!(r#"{"error":1,"result":"ok"}"#);
    login["login"] = json!(false);
    let form = r#"<form id="lf-login"><input name="mail"><input name="pass"><img id="captcha_pictcha" src="/simple_captcha.php?sid=42" alt=""><input name="captcha"></form>"#;
    let cookie = json!([["Set-Cookie", format!("{CAPTCHA_COOKIE}; path=/")]]);
    routes.push(json!({"method": "GET", "path": "login", "status": 200, "content_type": HTML, "headers": cookie, "body": GUEST.replace("</body>", &format!("{form}</body>"))}));
    routes.push(json!({"method": "GET", "path": "simple_captcha.php", "query": "sid=42", "status": 200, "content_type": "image/png", "body": "\u{89}PNG dredgr captcha", "body_latin1": true}));
    s
}

/// A group whose add answers the captcha with `answer`, then `steps`.
fn answered(name: &'static str, answer: &'static str, steps: Vec<Step>) -> Group {
    let mut g = variant(name, captcha_site(), steps);
    g.settings.extend([("captchaText", json!(answer)), ("captchaCookie", json!(CAPTCHA_COOKIE))]);
    g
}

fn site_with_search(body: &str) -> Value {
    let mut s = site();
    let routes = s["routes"].as_array_mut().expect("routes");
    routes.retain(|r| {
        !(r["path"] == "ajaxik.php"
            && r["body_has"].as_str().is_some_and(|b| b.starts_with("val=") || b == "type=search"))
    });
    routes.insert(2, json!({"method": "POST", "path": "ajaxik.php", "body_has": "type=search", "status": 200, "content_type": HTML, "body": body}));
    s
}

fn new_500() -> Value {
    let mut s = site();
    let routes = s["routes"].as_array_mut().expect("routes");
    routes.retain(|r| r["path"] != "new");
    routes.push(json!({"method": "GET", "path": "new", "status": 500, "content_type": HTML, "body": "<html><body>Internal Server Error</body></html>"}));
    s
}

fn clocked() -> Vec<Group> {
    Vec::new()
}
