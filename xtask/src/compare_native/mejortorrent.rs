//! MejorTorrent: the model of its pages and the case table, recorded against Jackett only
//! (Prowlarr never had it). The site's pages are written in the shape Jackett 0.25.103's
//! `MejorTorrent.cs` reads (nothing was read from the site): the newest torrents at `torrents`,
//! rows in the first block of the first column of its `.gap-y-3` (a date, then a link holding the
//! title and its quality in a nested element); a search at `busqueda/page/<n>?q=<term>`, rows in
//! `.w-11/12` (the link, then the site's category), a `span.relative a.relative[rel=next]` link
//! while another page follows; a movie's page with its download link `.ml-2` and its year in
//! `div.py-4:nth-child(2) > p:nth-child(2) > a:nth-child(2)`; a series' page with a `tr.border`
//! per episode (number, episode, date, the download link in the last cell). Links to pages are
//! absolute, as the site writes them. Every term finds every row; the torrents are fake.

use serde_json::{Value, json};

use super::avistaz::search;
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "mejortorrent",
    implementation: "MejorTorrent",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

const HTML: &str = "text/html; charset=UTF-8";
const TORRENT: &str = "application/x-bittorrent";

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Movie,
    Series,
    Music,
    Documentary,
}

#[derive(Clone)]
struct Row {
    kind: Kind,
    /// The page's address under the site: `pelicula/2001/dune-parte-dos`.
    path: String,
    title: &'static str,
    quality: &'static str,
    /// The newest list's date.
    date: &'static str,
    year: &'static str,
    /// A series' episodes: the episode cell and its date.
    episodes: &'static [(&'static str, &'static str)],
    /// The site's category in a search's list.
    category: &'static str,
    /// Whether a series' download links are written from the site's root (`/uploads/...`).
    relative: bool,
}

fn row(kind: Kind, path: &str, title: &'static str, quality: &'static str, date: &'static str) -> Row {
    let category = match kind {
        Kind::Movie => "Película",
        Kind::Series => "Serie",
        Kind::Music => "Música",
        Kind::Documentary => "Otros",
    };
    Row { kind, path: path.to_string(), title, quality, date, year: "", episodes: &[], category, relative: false }
}

fn slug(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The download link of a movie or music row, or of a series' episode `n`.
fn torrent_path(r: &Row, n: usize) -> String {
    match r.kind {
        Kind::Series => format!("uploads/torrents/series/{}-{n}.torrent", slug(&r.path)),
        _ => format!("uploads/torrents/{}.torrent", slug(&r.path)),
    }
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

/// Every row the site shows, newest first.
fn rows() -> Vec<Row> {
    vec![
        Row {
            year: "2024",
            ..row(Kind::Movie, "pelicula/2001/dune-parte-dos", "Dune: Parte Dos", "(BluRay-1080p)", "2026-11-30")
        },
        Row {
            episodes: &[
                ("1x01", "2026-11-20"),
                ("1x02", "2026-11-21"),
                ("1x03 al 1x04", "2026-11-22"),
                ("1x05 - 06.", ""),
            ],
            ..row(
                Kind::Series,
                "serie/3001/the-mandalorian-1-temporada",
                "The Mandalorian - 1ª Temporada",
                "[HDTV 720p]",
                "2026-11-29",
            )
        },
        row(Kind::Music, "musica/4001/rosalia-motomami", "Rosalía - Motomami", "(MP3)", "2026-11-28"),
        Row {
            year: "2023",
            ..row(Kind::Movie, "pelicula/2002/oppenheimer", "Oppenheimer", "(4K UHDremux 2160p)", "2026-11-27")
        },
        Row {
            episodes: &[("2x01", "2026-11-10"), ("2x02 al 2x04", "2026-11-11"), ("Especial navidad", "2026-11-12")],
            relative: true,
            ..row(
                Kind::Series,
                "serie/3002/la-casa-de-papel-2-temporada",
                "La Casa de Papel - 2ª Temporada",
                "[HDTV]",
                "2026-11-26",
            )
        },
        Row {
            year: "2023",
            ..row(
                Kind::Movie,
                "pelicula/2003/la-sociedad-de-la-nieve",
                "La sociedad de la nieve",
                "(HDRip)",
                "2026-11-25",
            )
        },
        Row {
            year: "2021",
            ..row(
                Kind::Movie,
                "pelicula/2004/cafe-con-aroma-de-mujer",
                "Café con aroma de mujer.",
                "(MicroHD-1080p)",
                "2026-11-24",
            )
        },
        row(Kind::Documentary, "documental/5001/planeta-tierra-ii", "Planeta Tierra II", "(HDTV)", "2026-11-23"),
    ]
}

/// A row's link: its title, then its quality in an element of its own.
fn link(r: &Row) -> String {
    format!(
        "<a href=\"{{BASE}}{}\"><p class=\"text-sm\">{} <span class=\"text-xs text-gray-500\">{}</span></p></a>",
        r.path, r.title, r.quality
    )
}

/// The newest torrents' page; `dup` repeats the first row at the end.
fn newest_page(rows: &[Row], dup: bool) -> String {
    let mut list: String = rows
        .iter()
        .map(|r| {
            format!("<div class=\"flex flex-row gap-x-2\"><span class=\"text-xs\">{}</span>{}</div>\n", r.date, link(r))
        })
        .collect();
    if dup && let Some(r) = rows.first() {
        list.push_str(&format!(
            "<div class=\"flex flex-row gap-x-2\"><span class=\"text-xs\">{}</span>{}</div>\n",
            r.date,
            link(r)
        ));
    }
    format!(
        "<!DOCTYPE html>\n<html><head><title>MejorTorrent - Últimos torrents</title></head><body>\n<div class=\"flex flex-col gap-y-3\">\n\
         <div class=\"w-full\"><div class=\"flex flex-col\">\n{list}</div><div class=\"text-xs\">Más</div></div>\n\
         <div class=\"w-full\"><p>Lo más visto</p></div>\n</div></body></html>\n"
    )
}

/// A search's page: `rows`, then the link to the next page when `next`.
fn search_page(rows: &[Row], next: Option<u32>) -> String {
    let list: String = rows
        .iter()
        .map(|r| {
            format!(
                "<div class=\"flex flex-row justify-between\">{}<span class=\"text-xs\">{}</span></div>\n",
                link(r),
                r.category
            )
        })
        .collect();
    let nav = next.map_or(String::new(), |n| format!("<div class=\"flex\"><span class=\"relative z-0\"><a class=\"relative inline-flex\" rel=\"next\" href=\"{{BASE}}busqueda/page/{n}?q=x\">Siguiente</a></span></div>\n"));
    format!(
        "<!DOCTYPE html>\n<html><head><title>MejorTorrent - Búsqueda</title></head><body>\n<div class=\"w-11/12 mx-auto\">\n{list}</div>\n{nav}</body></html>\n"
    )
}

fn details_page(r: &Row) -> String {
    let head =
        format!("<!DOCTYPE html>\n<html><head><title>{}</title></head><body>\n<div class=\"container\">", r.title);
    match r.kind {
        Kind::Series | Kind::Documentary => {
            let rows: String = r
                .episodes
                .iter()
                .enumerate()
                .map(|(n, (ep, date))| {
                    let href = if r.relative { format!("/{}", torrent_path(r, n)) } else { format!("{{BASE}}{}", torrent_path(r, n)) };
                    format!("<tr class=\"border\">\n<td>{}</td>\n<td>{ep}</td>\n<td>{date}</td>\n<td><a href=\"{href}\" class=\"text-blue-500\">Descargar</a></td>\n</tr>\n", n + 1)
                })
                .collect();
            format!(
                "{head}<div class=\"py-4\"><h1>{}</h1></div>\n<table><thead><tr><th>#</th><th>Episodio</th><th>Fecha</th><th>Torrent</th></tr></thead><tbody>\n{rows}</tbody></table></div></body></html>\n",
                r.title
            )
        }
        Kind::Movie | Kind::Music => format!(
            "{head}<div class=\"py-4\"><h1>{title}</h1></div>\n<div class=\"py-4\"><p><b>Género:</b> <a href=\"{{BASE}}peliculas/genero/drama\">Drama</a></p><p><b>Año:</b> <a href=\"{{BASE}}peliculas/anio/{year}\">{year}</a></p></div>\n\
             <div class=\"flex\"><a class=\"ml-2 bg-blue-500\" href=\"{{BASE}}{torrent}\">Descargar</a></div></div></body></html>\n",
            title = r.title,
            year = r.year,
            torrent = torrent_path(r, 0),
        ),
    }
}

fn route(path: &str, status: u16, content_type: &str, body: String) -> Value {
    json!({"method": "GET", "path": path, "status": status, "content_type": content_type, "body": body})
}

const NOT_FOUND: &str =
    "<!DOCTYPE html>\n<html><head><title>404</title></head><body><h1>Página no encontrada</h1></body></html>\n";

/// The rows a search's first page shows; the rest are on its second.
const FIRST_PAGE: usize = 5;

/// The site of `rows`: the newest list, a search of two pages (any term), each row's page and
/// torrents; `overrides` before them, every other path a 404 page.
fn site_of(rows: &[Row], overrides: Vec<Value>) -> Value {
    let mut routes = overrides;
    routes.push(route("torrents", 200, HTML, newest_page(rows, true)));
    let (first, rest) = rows.split_at(rows.len().min(FIRST_PAGE));
    routes.push(route("busqueda/page/1", 200, HTML, search_page(first, (!rest.is_empty()).then_some(2))));
    routes.push(route("busqueda/page/2", 200, HTML, search_page(rest, None)));
    for r in rows {
        routes.push(route(&r.path, 200, HTML, details_page(r)));
        let n = if r.kind == Kind::Series { r.episodes.len() } else { 1 };
        for i in 0..n {
            let p = torrent_path(r, i);
            routes.push(route(&p, 200, TORRENT, torrent_body(slug(&p))));
        }
    }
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
    let (movie, episode, music_linking_its_page, rooted_episode) = (0, 1, 5, 9);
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
                search("q-foreign", &[("t", "search"), ("q", "\u{30c9}\u{30e9}\u{30b4}\u{30f3}")]),
                search("page-two", &[("t", "search"), ("q", "sociedad nieve")]),
                search("movie", &[("t", "movie"), ("q", "Dune")]),
                search("music", &[("t", "music"), ("q", "Motomami")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "The Mandalorian")]),
                search("tv-season", &[("t", "tvsearch"), ("q", "The Mandalorian"), ("season", "1")]),
                search("tv-ep", &[("t", "tvsearch"), ("q", "The Mandalorian"), ("season", "1"), ("ep", "2")]),
                search("tv-ep-range", &[("t", "tvsearch"), ("q", "The Mandalorian"), ("season", "1"), ("ep", "4")]),
                search("tv-ep-pair", &[("t", "tvsearch"), ("q", "The Mandalorian"), ("season", "1"), ("ep", "5")]),
                search("tv-ep-year", &[("t", "tvsearch"), ("q", "The Mandalorian 2019"), ("season", "1"), ("ep", "1")]),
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
                search("tv-sd", &[("t", "search"), ("cat", "5030")]),
                search("tv-hd", &[("t", "search"), ("cat", "5040")]),
                search("audio", &[("t", "search"), ("cat", "3000")]),
                search("books", &[("t", "search"), ("cat", "7000")]),
            ],
        ),
        Group { settings: match_words(false), ..variant("words-off", site(&all), vec![keyword()]) },
        variant(
            "grabs",
            site(&all),
            vec![
                latest(),
                Step::Grab { item: movie },
                Step::Grab { item: episode },
                Step::Grab { item: rooted_episode },
            ],
        ),
        variant("music-grab", site(&all), vec![latest(), Step::Grab { item: music_linking_its_page }]),
        turned(
            "details-500",
            site_of(&all, vec![route(&all[0].path, 500, HTML, "<html><body>Error</body></html>".into())]),
            vec![latest()],
        ),
        turned("details-404", site_of(&all, vec![route(&all[3].path, 404, HTML, NOT_FOUND.into())]), vec![latest()]),
        turned(
            "grab-404",
            site_of(&all, vec![route(&torrent_path(&all[0], 0), 404, HTML, NOT_FOUND.into())]),
            vec![latest(), Step::Grab { item: 0 }],
        ),
        turned(
            "search-500",
            site_of(
                &all,
                vec![route("busqueda/page/1", 500, HTML, "<html><body>Internal Server Error</body></html>".into())],
            ),
            vec![keyword()],
        ),
        turned(
            "newest-500",
            site_of(&all, vec![route("torrents", 500, HTML, "<html><body>Internal Server Error</body></html>".into())]),
            vec![latest()],
        ),
        turned(
            "newest-other",
            site_of(
                &all,
                vec![route(
                    "torrents",
                    200,
                    HTML,
                    "<!DOCTYPE html>\n<html><body><p>Mantenimiento</p></body></html>\n".into(),
                )],
            ),
            vec![latest()],
        ),
        turned(
            "search-none",
            site_of(&all, vec![route("busqueda/page/1", 200, HTML, search_page(&[], None))]),
            vec![keyword()],
        ),
        variant(
            "episode-text",
            site(&[Row {
                episodes: &[("3x01 -", "2026-11-18"), ("3x02 La boda", "2026-11-19")],
                ..row(
                    Kind::Series,
                    "serie/3003/the-mandalorian-3-temporada",
                    "The Mandalorian - 3ª Temporada",
                    "[HDTV 720p]",
                    "2026-11-19",
                )
            }]),
            vec![latest()],
        ),
        variant("add-empty", site(&[]), Vec::new()),
    ]
}

fn clocked() -> Vec<Group> {
    Vec::new()
}
