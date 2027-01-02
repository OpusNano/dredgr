//! Stand-ins for six public sites, each answering the searches of its pinned definition with pages
//! written by hand in the shape that definition reads.
//!
//! Every title holds the words asked for, and every id and hash comes from them, so a reader can
//! tell an answer to one term from an answer to another. The same request always gets the same
//! page. A path the definition does not ask for is a 404.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::sites::{self, Release};

/// A site, named after its definition's id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Site {
    Thepiratebay,
    Nyaasi,
    Yts,
    Limetorrents,
    WorldTorrent,
    Internetarchive,
}

const JSON: &str = "application/json";
const HTML: &str = "text/html; charset=utf-8";

impl Site {
    /// Releases in every answer. YTS lists 10 films with two torrents each.
    pub fn rows(self) -> usize {
        match self {
            Site::Thepiratebay | Site::Internetarchive => 100,
            Site::Nyaasi => 75,
            Site::Limetorrents => 50,
            Site::Yts | Site::WorldTorrent => 20,
        }
    }

    /// The content type and body of the page at `path` (without its leading slash), both as sent.
    pub fn page(self, path: &str, query: &str) -> Option<(&'static str, String)> {
        // A parameter left out counts as an empty one: Prowlarr leaves out those without a value.
        let param = |name: &str| {
            let pair = query.split('&').find_map(|p| p.split_once('=').filter(|(k, _)| *k == name));
            pair.map_or_else(String::new, |(_, v)| decoded(v, true))
        };
        let (asked, listing) = match self {
            Site::Thepiratebay if path == "q.php" => (param("q"), String::new()),
            Site::Thepiratebay if path.starts_with("precompiled/data_top100_") => (String::new(), String::new()),
            Site::Nyaasi if path.is_empty() => (param("q"), param("p")),
            Site::Yts if path == "api/v2/list_movies.json" => (param("query_term"), String::new()),
            Site::Limetorrents if path == "latest100" => (String::new(), String::new()),
            Site::Limetorrents => {
                let (term, _) = path.strip_prefix("search/all/")?.split_once('/')?;
                (decoded(term, false), String::new())
            }
            Site::WorldTorrent if path == "derniers" => (String::new(), String::new()),
            Site::WorldTorrent => (decoded(path.strip_prefix("recherche/")?, false), String::new()),
            Site::Internetarchive if path == "advancedsearch.php" => {
                let q = param("q");
                let term = q.strip_prefix("title:(").and_then(|q| q.split_once(')')).map_or("", |(term, _)| term);
                (term.to_string(), String::new())
            }
            _ => return None,
        };
        let words = words(&asked);
        let releases: Vec<Release> =
            (0..self.rows()).map(|i| sites::release(&format!("{self:?}/{words}/{listing}"), i)).collect();
        let name = if words.is_empty() { "Latest".to_string() } else { words };
        Some(match self {
            Site::Thepiratebay => (JSON, thepiratebay(&name, &releases)),
            Site::Nyaasi => (HTML, nyaasi(&name, &releases)),
            Site::Yts => (JSON, yts(&name, &releases)),
            Site::Limetorrents => (HTML, limetorrents(&name, &releases)),
            Site::WorldTorrent => (HTML, world_torrent(&name, &releases)),
            Site::Internetarchive => (JSON, internetarchive(&name, &releases)),
        })
    }
}

fn decoded(text: &str, form: bool) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let escaped = (bytes[at] == b'%')
            .then(|| bytes.get(at + 1..at + 3))
            .flatten()
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match escaped {
            Some(b) => {
                out.push(b);
                at += 3;
            }
            None => {
                out.push(if form && bytes[at] == b'+' { b' ' } else { bytes[at] });
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The term's words, one space apart. Only letters and digits stay, so the result needs no
/// escaping in HTML, JSON or a path.
fn words(term: &str) -> String {
    term.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

/// A site-wide id that differs between terms.
fn id(r: &Release) -> u64 {
    u64::from_str_radix(&r.infohash[..8], 16).expect("a hash is hex digits")
}

fn thepiratebay(name: &str, releases: &[Release]) -> String {
    let rows: Vec<serde_json::Value> = releases
        .iter()
        .map(|r| {
            serde_json::json!({
                "id": id(r).to_string(), "name": format!("{name} {} 2024 1080p WEB H264-MOCK", r.id),
                "info_hash": r.infohash.to_uppercase(), "leechers": r.leechers.to_string(),
                "seeders": r.seeders.to_string(), "num_files": "2", "size": r.size.to_string(),
                "username": "mockuser", "added": r.unix.to_string(), "status": "vip", "category": "207", "imdb": "",
            })
        })
        .collect();
    serde_json::Value::from(rows).to_string()
}

fn nyaasi(name: &str, releases: &[Release]) -> String {
    let mut out = String::from(
        "<!DOCTYPE html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><title>Mock :: Browse</title></head><body>\n\
         <div class=\"table-responsive\"><table class=\"table table-bordered table-hover table-striped torrent-list\">\n\
         <thead><tr><th>Category</th><th>Name</th><th>Link</th><th>Size</th><th>Date</th><th>S</th><th>L</th><th>C</th></tr></thead>\n<tbody>\n",
    );
    for r in releases {
        let title = format!("[Mock] {name} - {} [1080p]", r.id);
        let id = id(r);
        let _ = writeln!(
            out,
            "<tr class=\"default\">\n\
             <td><a href=\"/?c=1_2\" title=\"Anime - English-translated\"><img src=\"/static/1_2.png\" alt=\"Anime\"></a></td>\n\
             <td colspan=\"2\"><a href=\"/view/{id}\" title=\"{title}\">{title}</a></td>\n\
             <td class=\"text-center\"><a href=\"/download/{id}.torrent\"><i class=\"fa fa-download\"></i></a>\
             <a href=\"magnet:?xt=urn:btih:{}&amp;dn=mock\"><i class=\"fa fa-magnet\"></i></a></td>\n\
             <td class=\"text-center\">{:.1} GiB</td>\n<td class=\"text-center\" data-timestamp=\"{}\">{}</td>\n\
             <td class=\"text-center\">{}</td>\n<td class=\"text-center\">{}</td>\n<td class=\"text-center\">{}</td>\n</tr>",
            r.infohash,
            gib(r),
            r.unix,
            &sites::fmt_datetime(r.unix)[..16],
            r.seeders,
            r.leechers,
            r.grabs,
        );
    }
    out.push_str("</tbody></table></div>\n</body></html>\n");
    out
}

fn yts(name: &str, releases: &[Release]) -> String {
    let films: Vec<serde_json::Value> = releases
        .chunks(2)
        .map(|pair| {
            let n = pair[0].id.div_ceil(2);
            let torrents: Vec<serde_json::Value> = pair
                .iter()
                .zip(["720p", "1080p"])
                .map(|(r, quality)| {
                    let hash = r.infohash.to_uppercase();
                    serde_json::json!({
                        "url": format!("https://yts.pw/torrent/download/{hash}"), "hash": hash, "quality": quality,
                        "type": "web", "is_repack": "0", "video_codec": "x264", "bit_depth": "8", "audio_channels": "2.0",
                        "seeds": r.seeders, "peers": r.leechers, "size": format!("{:.2} GB", gib(r)), "size_bytes": r.size,
                        "date_uploaded": sites::fmt_datetime(r.unix), "date_uploaded_unix": r.unix,
                    })
                })
                .collect();
            serde_json::json!({
                "id": id(&pair[0]), "url": format!("https://yts.pw/movies/mock-{}", id(&pair[0])), "imdb_code": "tt0000001",
                "title": format!("{name} {n}"), "title_long": format!("{name} {n} (2024)"), "year": 2024,
                "large_cover_image": "https://yts.pw/assets/images/mock.jpg", "torrents": torrents,
            })
        })
        .collect();
    serde_json::json!({
        "status": "ok", "status_message": "Query was successful",
        "data": {"movie_count": films.len(), "limit": 50, "page_number": 1, "movies": films},
    })
    .to_string()
}

fn limetorrents(name: &str, releases: &[Release]) -> String {
    let mut out = String::from(
        "<!DOCTYPE html>\n<html><head><title>Mock Torrents</title></head><body><div id=\"content\">\n\
         <table class=\"table2\" cellpadding=\"6\" cellspacing=\"0\"><tbody>\n\
         <tr><th class=\"thleft\">Torrent Name</th><th>Added</th><th>Size</th><th>Seed</th><th>Leech</th><th>Health</th></tr>\n",
    );
    for r in releases {
        let _ = writeln!(
            out,
            "<tr bgcolor=\"#F4F4F4\"><td class=\"tdleft\"><div class=\"tt-name\">\
             <a href=\"http://itorrents.org/torrent/{}.torrent?title=mock\" rel=\"nofollow\" class=\"csprite_dl14\"></a>\
             <a href=\"/{}-{}-1080p-WEB-torrent-{}.html\">{name} {} 1080p WEB</a></div><div class=\"tt-options\"></div></td>\
             <td class=\"tdnormal\">{} days ago - in Movies</td><td class=\"tdnormal\">{:.2} GB</td>\
             <td class=\"tdseed\">{}</td><td class=\"tdleech\">{}</td><td class=\"tdright\"><div class=\"hb9\"></div></td></tr>",
            r.infohash.to_uppercase(),
            name.replace(' ', "-"),
            r.id,
            id(r),
            r.id,
            r.id + 1,
            gib(r),
            r.seeders,
            r.leechers,
        );
    }
    out.push_str("</tbody></table></div></body></html>\n");
    out
}

fn world_torrent(name: &str, releases: &[Release]) -> String {
    let mut out = String::from(
        "<!DOCTYPE html>\n<html lang=\"fr\"><head><meta charset=\"utf-8\"><title>Mock Torrent</title></head><body>\n\
         <table class=\"table table-hover\"><thead><tr><th></th><th>Nom</th><th>Taille</th><th>S</th><th>L</th><th>C</th><th>Date</th></tr></thead>\n<tbody>\n",
    );
    for r in releases {
        let _ = writeln!(
            out,
            "<tr><td title=\"Films\"><i class=\"fa fa-film\"></i></td><td><a href=\"/detail/{}\">{name} {} FRENCH WEBRIP 1080p</a></td>\
             <td>{:.2} GB</td><td>{}</td><td>{}</td><td>{}</td><td>{} jours</td></tr>",
            id(r),
            r.id,
            gib(r),
            r.seeders,
            r.leechers,
            r.grabs,
            r.id + 1,
        );
    }
    out.push_str("</tbody></table></body></html>\n");
    out
}

fn internetarchive(name: &str, releases: &[Release]) -> String {
    let docs: Vec<serde_json::Value> = releases
        .iter()
        .map(|r| {
            serde_json::json!({
                "identifier": format!("mock-{}", id(r)), "title": format!("{name} {}", r.id), "mediatype": "movies",
                "item_size": r.size, "downloads": r.grabs, "btih": r.infohash,
                "publicdate": format!("{}Z", sites::fmt_datetime(r.unix).replace(' ', "T")),
            })
        })
        .collect();
    serde_json::json!({
        "responseHeader": {"status": 0, "QTime": 1},
        "response": {"numFound": docs.len(), "start": 0, "docs": docs},
    })
    .to_string()
}

fn gib(r: &Release) -> f64 {
    r.size as f64 / f64::from(1 << 30)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEARCHES: [(Site, &str, &str); 6] = [
        (Site::Thepiratebay, "q.php", "q=the.long.road&cat="),
        (Site::Nyaasi, "", "f=0&c=0_0&s=id&o=desc&q=the+long+road"),
        (Site::Yts, "api/v2/list_movies.json", "query_term=the%20long%20road&limit=50"),
        (Site::Limetorrents, "search/all/the%20long%20road/date/1/", ""),
        (Site::WorldTorrent, "recherche/the%20long%20road", ""),
        (Site::Internetarchive, "advancedsearch.php", "q=title%3A%28the+long+road%29&output=json"),
    ];

    /// What tells one release from another: its hash, or its page where the listing has no hash.
    fn releases_on(site: Site, page: &str) -> std::collections::BTreeSet<String> {
        let found: std::collections::BTreeSet<String> = if site == Site::WorldTorrent {
            page.split('"').filter(|w| w.starts_with("/detail/")).map(str::to_string).collect()
        } else {
            page.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| w.len() == 40).map(str::to_string).collect()
        };
        assert_eq!(found.len(), site.rows(), "{site:?}");
        found
    }

    #[test]
    fn every_title_holds_the_words_asked_for() {
        for (site, path, query) in SEARCHES {
            let (_, page) = site.page(path, query).unwrap_or_else(|| panic!("{site:?}: no page"));
            let (titles, each) = match site {
                Site::Limetorrents => (page.matches("/the-long-road-").count(), 1),
                Site::Nyaasi => (page.matches("[Mock] the long road - ").count(), 2),
                Site::Yts => (page.matches("\"title\":\"the long road ").count(), 1),
                _ => (page.matches("the long road ").count(), 1),
            };
            let listed = if site == Site::Yts { site.rows() / 2 } else { site.rows() };
            assert_eq!(titles, listed * each, "{site:?}");
        }
    }

    #[test]
    fn a_page_depends_on_the_term_alone() {
        for (site, path, query) in SEARCHES {
            let page = |path: &str, query: &str| site.page(path, query).expect("a page").1;
            let here = page(path, query);
            assert_eq!(here, page(path, query), "{site:?}");
            let other = page(&path.replace("road", "lake"), &query.replace("road", "lake"));
            assert!(releases_on(site, &here).is_disjoint(&releases_on(site, &other)), "{site:?}");
        }
    }

    #[test]
    fn listings_without_a_term_have_rows_and_nyaa_has_a_second_page() {
        for (site, path, query) in [
            (Site::Thepiratebay, "precompiled/data_top100_recent.json", ""),
            (Site::Nyaasi, "", "q="),
            (Site::Yts, "api/v2/list_movies.json", "query_term=&limit=50"),
            (Site::Limetorrents, "latest100", ""),
            (Site::WorldTorrent, "derniers", ""),
            (Site::Internetarchive, "advancedsearch.php", "q=&output=json"),
        ] {
            assert!(site.page(path, query).expect("a listing").1.contains("Latest"), "{site:?}");
        }
        assert_ne!(Site::Nyaasi.page("", "q="), Site::Nyaasi.page("", "q=&p=2"));
        assert_eq!(Site::Nyaasi.page("", "q=a"), Site::Nyaasi.page("", "q=a&p="), "an empty page number is the first");
        assert_eq!(Site::Nyaasi.page("", "q="), Site::Nyaasi.page("", "c=0_0"), "a term left out is an empty one");
    }

    #[test]
    fn a_path_of_no_definition_is_no_page() {
        for (site, ..) in SEARCHES {
            assert_eq!(site.page("elsewhere", "q=a"), None, "{site:?}");
        }
    }

    #[test]
    fn a_term_cannot_break_a_page() {
        assert_eq!(words(&decoded("%3Cb%3E+a%22b&#39;+%zz%4", true)), "b a b 39 zz 4");
        assert_eq!(decoded("caf%C3%A9+x", false), "café+x");
    }
}
