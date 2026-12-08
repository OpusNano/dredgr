//! DonTorrent: the model of its pages and the case table, recorded against Jackett only
//! (Prowlarr never had it). The site's pages are written in the shape Jackett 0.25.103's
//! `DonTorrent.cs` reads (nothing was read from the site): the newest torrents at `ultimos`,
//! `a.text-primary` links in `#ultimos_torrents` between a date and the quality in brackets; a
//! search by `POST buscar` (`valor`, `Buscar`, `p`), the `li`s of the `#buscador` card's list (a
//! `span` holding the link and the quality's `span`) under a `p.lead` stating the total in its
//! second `b`; a movie's page with its year in `div.d-inline-block.ml-2 > p.m-1 > a` and, in the
//! `div.descargar` card, its format and size blocks and the `a.protected-download` button; a
//! series' or documentary's page with a table of episodes (number, button, date). Links are
//! from the site's root, as the site writes them. The buttons carry `data-tabla` and
//! `data-content-id`: `api_validate_pow.php` answers `generate` with the challenge
//! `dredgr<id>`, `validate` with the torrent's address when the nonce is the right one (worked
//! out beforehand, [`NONCES`]), and refuses anything else. Every term finds every row; the
//! torrents are fake.

use serde_json::{Value, json};

use super::avistaz::search;
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "dontorrent",
    implementation: "DonTorrent",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

const HTML: &str = "text/html; charset=UTF-8";
const JSON: &str = "application/json";
const TORRENT: &str = "application/x-bittorrent";

/// The first nonce whose SHA-256 of `dredgr<id><nonce>` in hex starts with `000`, per content
/// id (worked out apart from dredgr, with Python's `hashlib`).
const NONCES: &[(u32, u32)] = &[
    (6981, 10225),
    (6982, 7725),
    (6983, 251),
    (6984, 10308),
    (30011, 559),
    (30012, 3588),
    (30013, 1725),
    (30014, 37),
    (30021, 1410),
    (30022, 3100),
    (50011, 2556),
];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Movie,
    Series,
    Documentary,
}

#[derive(Clone)]
struct Row {
    kind: Kind,
    /// The page's address from the site's root: `/pelicula/6981/dune-parte-dos`.
    path: &'static str,
    title: &'static str,
    quality: &'static str,
    /// A movie's year, size (none: no size block) and content id.
    year: &'static str,
    size: Option<&'static str>,
    id: u32,
    /// A series' episodes: the cell, its date, its content id.
    episodes: &'static [(&'static str, &'static str, u32)],
}

fn movie(
    path: &'static str,
    title: &'static str,
    quality: &'static str,
    year: &'static str,
    size: Option<&'static str>,
    id: u32,
) -> Row {
    Row { kind: Kind::Movie, path, title, quality, year, size, id, episodes: &[] }
}

fn series(
    kind: Kind,
    path: &'static str,
    title: &'static str,
    quality: &'static str,
    episodes: &'static [(&'static str, &'static str, u32)],
) -> Row {
    Row { kind, path, title, quality, year: "", size: None, id: 0, episodes }
}

/// Every row the site shows, newest first.
fn rows() -> Vec<Row> {
    vec![
        movie("/pelicula/6981/dune-parte-dos", "Dune: Parte Dos", "(BluRay-1080p)", "2024", Some("2.45 GB"), 6981),
        series(
            Kind::Series,
            "/serie/3001/the-mandalorian-1-temporada",
            "The Mandalorian - 1ª Temporada",
            "(HDTV-720p)",
            &[
                ("1x01", "2026-11-20", 30011),
                ("1x02 - El niño", "2026-11-21", 30012),
                ("1x03 al 1x04", "2026-11-22", 30013),
                ("1x05 - 06", "", 30014),
            ],
        ),
        movie("/pelicula/6982/oppenheimer", "Oppenheimer", "(4K)", "2023", None, 6982),
        series(
            Kind::Documentary,
            "/documental/5001/planeta-tierra-ii",
            "Planeta Tierra II - 1ª Temporada",
            "(HDTV)",
            &[("1x01", "2026-11-23", 50011)],
        ),
        series(
            Kind::Series,
            "/serie/3002/la-casa-de-papel-2-temporada",
            "La Casa de Papel - 2ª Temporada",
            "(HDTV)",
            &[("2x01", "2026-11-10", 30021), ("2x02 al 2x04", "2026-11-11", 30022)],
        ),
        movie(
            "/pelicula/6983/cafe-con-aroma-de-mujer",
            "Café con aroma de mujer.",
            "(MicroHD-1080p)",
            "2021",
            Some("4.5 GB"),
            6983,
        ),
        movie(
            "/pelicula/6984/la-sociedad-de-la-nieve",
            "La sociedad de la nieve",
            "(HDRip)",
            "2023",
            Some("1.8 GB"),
            6984,
        ),
    ]
}

fn tabla(kind: Kind) -> &'static str {
    match kind {
        Kind::Movie => "peliculas",
        Kind::Series => "series",
        Kind::Documentary => "documentales",
    }
}

/// The torrent of content `id`, from the site's root.
fn torrent_path(kind: Kind, id: u32) -> String {
    format!("torrents/{}/{id}.torrent", tabla(kind))
}

/// Every content id of `rows`, with its kind.
fn contents(rows: &[Row]) -> Vec<(Kind, u32)> {
    rows.iter()
        .flat_map(|r| {
            if r.kind == Kind::Movie {
                vec![(r.kind, r.id)]
            } else {
                r.episodes.iter().map(|e| (r.kind, e.2)).collect()
            }
        })
        .collect()
}

fn torrent_body(name: &str) -> String {
    let announce = "http://tracker.test/announce";
    format!(
        "d8:announce{}:{announce}4:infod6:lengthi1024e4:name{}:{name}12:piece lengthi16384e6:pieces20:{}ee",
        announce.len(),
        name.len(),
        "a".repeat(20)
    )
}

fn button(kind: Kind, id: u32) -> String {
    format!(
        "<a class=\"btn btn-success protected-download\" href=\"#\" data-content-id=\"{id}\" data-tabla=\"{}\">Descargar</a>",
        tabla(kind)
    )
}

/// The newest torrents' page; `dup` repeats the first row at the end.
fn newest_page(rows: &[Row], dup: bool) -> String {
    let line = |r: &Row| {
        format!(
            "<div><span class=\"text-muted\">2026-12-01</span> <a class=\"text-primary\" href=\"{}\">{}</a> <span class=\"text-muted\">{}</span></div>\n",
            r.path, r.title, r.quality
        )
    };
    let mut list: String = rows.iter().map(line).collect();
    if dup && let Some(r) = rows.first() {
        list.push_str(&line(r));
    }
    format!(
        "<!DOCTYPE html>\n<html><head><title>DonTorrent - Últimos torrents</title></head><body>\n\
         <div class=\"seccion\" id=\"ultimos_torrents\"><div class=\"card\"><div class=\"card-body\">\n{list}</div></div></div>\n</body></html>\n"
    )
}

/// A search's page: `rows` under the total the search states.
fn search_page(rows: &[Row], total: usize) -> String {
    let list: String = rows.iter().map(|r| format!("<li class=\"list-group-item\"><span><a class=\"text-decoration-none\" href=\"{}\">{}</a> <span class=\"text-muted\">{}</span></span></li>\n", r.path, r.title, r.quality)).collect();
    format!(
        "<!DOCTYPE html>\n<html><head><title>DonTorrent - Buscar</title></head><body>\n\
         <div class=\"seccion\" id=\"buscador\"><div class=\"card\"><div class=\"card-body\">\n\
         <p class=\"lead\">Resultados para <b>busqueda</b>: <b>{total}</b> encontrados</p>\n<ul class=\"list-group\">\n{list}</ul>\n</div></div></div>\n</body></html>\n"
    )
}

fn details_page(r: &Row) -> String {
    let head = format!("<!DOCTYPE html>\n<html><head><title>{}</title></head><body>\n<h1>{}</h1>\n", r.title, r.title);
    match r.kind {
        Kind::Movie => {
            let size = r.size.map_or(String::new(), |s| {
                format!("<div class=\"d-inline-block\"><p><b>Formato:</b> {}</p></div>\n<div class=\"d-inline-block\"><p>{s}</p></div>\n", r.quality.trim_matches(['(', ')']))
            });
            format!(
                "{head}<div class=\"d-inline-block ml-2\"><p class=\"m-1\"><b>Año:</b> <a href=\"/peliculas/buscar/anyo/{year}\">{year}</a></p>\
                 <p class=\"m-1\"><b>Género:</b> <a href=\"/peliculas/buscar/genero/drama\">Drama</a></p></div>\n\
                 <div class=\"descargar\"><div class=\"card\"><div class=\"card-body\">\n<div class=\"text-center\">\n{size}{button}\n</div>\n</div></div></div>\n</body></html>\n",
                year = r.year,
                button = button(r.kind, r.id),
            )
        }
        Kind::Series | Kind::Documentary => {
            let trs: String = r
                .episodes
                .iter()
                .map(|(ep, date, id)| {
                    format!("<tr>\n<td>{ep}</td>\n<td>{}</td>\n<td>{date}</td>\n</tr>\n", button(r.kind, *id))
                })
                .collect();
            format!(
                "{head}<div class=\"descargar\"><div class=\"card\"><div class=\"card-body\">\n<div class=\"d-inline-block\">\n\
                 <table class=\"table\"><thead><tr><th>Episodio</th><th>Torrent</th><th>Fecha</th></tr></thead>\n<tbody>\n{trs}</tbody></table>\n</div>\n</div></div></div>\n</body></html>\n"
            )
        }
    }
}

fn route(method: &str, path: &str, body_has: Option<&str>, status: u16, content_type: &str, body: String) -> Value {
    let mut r = json!({"method": method, "path": path, "status": status, "content_type": content_type, "body": body});
    if let Some(b) = body_has {
        r["body_has"] = json!(b);
    }
    r
}

fn get(path: &str, status: u16, body: String) -> Value {
    route("GET", path, None, status, HTML, body)
}

const NOT_FOUND: &str =
    "<!DOCTYPE html>\n<html><head><title>404</title></head><body><h1>Página no encontrada</h1></body></html>\n";

/// The download API's refusal: a challenge or nonce it does not know.
const REFUSED: &str = r#"{"success":false,"message":"Invalid request"}"#;

/// The rows a search's first page shows; the rest are on its second.
const FIRST_PAGE: usize = 5;

const API: &str = "api_validate_pow.php";

/// The site of `rows`: the newest list, a search of two pages (any term), each row's page, the
/// download API and the torrents; `overrides` before them, every other path a 404 page.
fn site_of(rows: &[Row], overrides: Vec<Value>) -> Value {
    let mut routes = overrides;
    routes.push(get("ultimos", 200, newest_page(rows, true)));
    let (first, rest) = rows.split_at(rows.len().min(FIRST_PAGE));
    routes.push(route("POST", "buscar", Some("&p=2"), 200, HTML, search_page(rest, rows.len())));
    routes.push(route("POST", "buscar", Some("&p=1"), 200, HTML, search_page(first, rows.len())));
    for r in rows {
        routes.push(get(r.path.trim_start_matches('/'), 200, details_page(r)));
    }
    for (kind, id) in contents(rows) {
        let nonce =
            NONCES.iter().find(|n| n.0 == id).unwrap_or_else(|| panic!("no nonce worked out for content {id}")).1;
        let url = format!("\\/{}", torrent_path(kind, id).replace('/', "\\/"));
        routes.push(route(
            "POST",
            API,
            Some(&format!("\"nonce\":\"{nonce}\"")),
            200,
            JSON,
            format!(r#"{{"success":true,"download_url":"{url}"}}"#),
        ));
        routes.push(route(
            "POST",
            API,
            Some(&format!("\"content_id\":\"{id}\"")),
            200,
            JSON,
            format!(r#"{{"success":true,"challenge":"dredgr{id}"}}"#),
        ));
        let p = torrent_path(kind, id);
        routes.push(route("GET", &p, None, 200, TORRENT, torrent_body(&format!("{id}"))));
    }
    routes.push(route("POST", API, None, 200, JSON, REFUSED.into()));
    json!({"kind": "json", "total": 0, "routes": routes, "fallback": {"status": 404, "content_type": HTML, "body": NOT_FOUND}})
}

fn site(rows: &[Row]) -> Value {
    site_of(rows, Vec::new())
}

fn match_words(on: bool) -> Vec<(&'static str, Value)> {
    vec![("matchWords", json!(on))]
}

fn variant(name: &'static str, site: Value, steps: Vec<Step>) -> Group {
    let mut all = vec![Step::Site { site }, Step::Add { force: false }];
    all.extend(steps);
    Group { name, settings: match_words(true), steps: all }
}

/// A group added while the site answers well, which then answers as `site` does.
fn turned(name: &'static str, site: Value, steps: Vec<Step>) -> Group {
    let mut all = vec![Step::Site { site: self::site(&rows()) }, Step::Add { force: false }, Step::Site { site }];
    all.extend(steps);
    Group { name, settings: match_words(true), steps: all }
}

fn groups() -> Vec<Group> {
    let latest = || search("rss", &[("t", "search")]);
    let keyword = || search("keyword", &[("t", "search"), ("q", "Dune")]);
    let all = rows();
    let error = || "<html><body>Internal Server Error</body></html>".to_string();
    let (movie_item, episode_item, documentary_episode) = (0, 1, 6);
    vec![
        variant(
            "modes",
            site(&all),
            vec![
                Step::Caps,
                Step::Test,
                keyword(),
                search("q-special", &[("t", "search"), ("q", "Dune: Parte Dos")]),
                search("q-spanish", &[("t", "search"), ("q", "Oppenheimer castellano 2023")]),
                search("q-accents", &[("t", "search"), ("q", "Cafe con aroma")]),
                search("q-short", &[("t", "search"), ("q", "x")]),
                search("page-two", &[("t", "search"), ("q", "sociedad nieve")]),
                search("movie", &[("t", "movie"), ("q", "Dune")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "The Mandalorian")]),
                search("tv-season", &[("t", "tvsearch"), ("q", "The Mandalorian"), ("season", "1")]),
                search("tv-ep", &[("t", "tvsearch"), ("q", "The Mandalorian"), ("season", "1"), ("ep", "2")]),
                search("tv-ep-range", &[("t", "tvsearch"), ("q", "The Mandalorian"), ("season", "1"), ("ep", "4")]),
                search("tv-ep-pair", &[("t", "tvsearch"), ("q", "The Mandalorian"), ("season", "1"), ("ep", "6")]),
                search("tv-ep-only", &[("t", "tvsearch"), ("season", "2"), ("ep", "1")]),
                search("limit", &[("t", "search"), ("q", "The Mandalorian"), ("limit", "2")]),
            ],
        ),
        variant("newest", site(&all), vec![latest(), search("tv-rss", &[("t", "tvsearch")])]),
        variant(
            "cats",
            site(&all),
            vec![
                search("movies", &[("t", "search"), ("cat", "2000")]),
                search("tv", &[("t", "search"), ("cat", "5000")]),
                search("docs", &[("t", "search"), ("cat", "5080")]),
                search("audio", &[("t", "search"), ("cat", "3000")]),
            ],
        ),
        // Titles Jackett writes otherwise: a tag after the quality, a documentary whose title
        // states no season.
        variant(
            "titles",
            site(&[
                movie(
                    "/pelicula/6982/oppenheimer-v-extendida",
                    "Oppenheimer [V. Extendida]",
                    "(4K)",
                    "2023",
                    Some("21.3 GB"),
                    6982,
                ),
                series(
                    Kind::Documentary,
                    "/documental/5002/cosmos",
                    "Cosmos",
                    "(HDTV)",
                    &[("1x01", "2026-11-24", 50011)],
                ),
            ]),
            vec![latest()],
        ),
        Group { settings: match_words(false), ..variant("words-off", site(&all), vec![keyword()]) },
        variant(
            "grabs",
            site(&all),
            vec![
                latest(),
                Step::Grab { item: movie_item },
                Step::Grab { item: episode_item },
                Step::Grab { item: documentary_episode },
            ],
        ),
        turned(
            "grab-refused",
            site_of(&all, vec![route("POST", API, Some("validate"), 200, JSON, REFUSED.into())]),
            vec![latest(), Step::Grab { item: 0 }],
        ),
        turned(
            "grab-404",
            site_of(&all, vec![get(&torrent_path(Kind::Movie, 6981), 404, NOT_FOUND.into())]),
            vec![latest(), Step::Grab { item: 0 }],
        ),
        turned(
            "details-500",
            site_of(&all, vec![get(all[0].path.trim_start_matches('/'), 500, error())]),
            vec![latest()],
        ),
        turned(
            "details-404",
            site_of(&all, vec![get(all[2].path.trim_start_matches('/'), 404, NOT_FOUND.into())]),
            vec![latest()],
        ),
        turned("search-500", site_of(&all, vec![route("POST", "buscar", None, 500, HTML, error())]), vec![keyword()]),
        turned(
            "search-503",
            site_of(
                &all,
                vec![route(
                    "POST",
                    "buscar",
                    None,
                    503,
                    HTML,
                    "<html><body><h1>Lo sentimos, estamos saturados</h1></body></html>".into(),
                )],
            ),
            vec![keyword()],
        ),
        turned("newest-500", site_of(&all, vec![get("ultimos", 500, error())]), vec![latest()]),
        turned(
            "newest-other",
            site_of(
                &all,
                vec![get("ultimos", 200, "<!DOCTYPE html>\n<html><body><p>Mantenimiento</p></body></html>\n".into())],
            ),
            vec![latest()],
        ),
        turned(
            "search-none",
            site_of(&all, vec![route("POST", "buscar", None, 200, HTML, search_page(&[], 0))]),
            vec![keyword()],
        ),
        variant("add-empty", site(&[]), Vec::new()),
    ]
}

fn clocked() -> Vec<Group> {
    Vec::new()
}
