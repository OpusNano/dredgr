//! AnimeZ: Prowlarr 2.7.0.5723's `AnimeZ.cs` on the AvistaZ base
//! (`Indexers/Definitions/Avistaz/*.cs`). The same login and
//! failures as the base (AvistaZ's model reused); what AnimeZ does differently, and so what this
//! table asks:
//!
//! - its own query: `limit`, a `format[]` per tracker category asked for, `page`, `freeleech=1`;
//!   no `in`, `type`, `tags`, `discount[]` or resolution filter;
//! - its caps: TV (`q`, `season`, `ep`), movie (`q`), book (`q`, asking nothing: the base's book
//!   search is empty), ten named categories keyed by text (`TV`, `MANGA`, ...);
//! - its rows: categories from `format`, the title from `release_title` before `file_name`;
//! - its grab: the file asked with `Authorization: Bearer <token>` and JSON accepted, logging in
//!   again once when the site answers 401 (the only member whose files need the token).
//!
//! A failed grab is followed by a search in its group: whether the grab backed the indexer off.
//! No clocked groups: the back-off code is the base's.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "animez",
    implementation: "AnimeZ",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::{Phase, digest};
    use crate::rig;

    fn golden() -> Value {
        let path =
            rig::root().join(format!("verify/golden/prowlarr-{}/native/animez.json", rig::pin("PROWLARR_VERSION")));
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).expect("golden")).expect("JSON");
        assert_eq!(
            doc["digest"],
            digest(&super::TRACKER, Phase::Cases).as_str(),
            "the model changed: `cargo xt compare native animez`"
        );
        doc
    }

    fn group<'a>(doc: &'a Value, name: &str) -> &'a Value {
        doc["groups"]
            .as_array()
            .expect("groups")
            .iter()
            .find(|g| g["name"] == name)
            .unwrap_or_else(|| panic!("no group {name}"))
    }

    fn step<'a>(doc: &'a Value, g: &str, kind: &str, case: Option<&str>) -> &'a Value {
        group(doc, g)["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .find(|s| s["step"] == kind && case.is_none_or(|c| s["case"] == c))
            .unwrap_or_else(|| panic!("{g} {kind} {case:?}"))
    }

    /// The search requests the site got for a step (the query after `torrents?`).
    fn asked(s: &Value) -> Vec<String> {
        s["upstream"]
            .as_array()
            .expect("upstream")
            .iter()
            .filter_map(|u| {
                u["uri"].as_str()?.strip_prefix(&format!("/{}?", super::super::avistaz::TORRENTS)).map(str::to_string)
            })
            .collect()
    }

    /// The requests of a step as `METHOD path status`.
    fn requests(s: &Value) -> Vec<String> {
        s["upstream"]
            .as_array()
            .expect("upstream")
            .iter()
            .map(|u| {
                format!(
                    "{} {} {}",
                    u["method"].as_str().unwrap_or(""),
                    u["uri"].as_str().unwrap_or("").split('?').next().unwrap_or(""),
                    u["status"]
                )
            })
            .collect()
    }

    /// AnimeZ's query: `limit`, a `format[]` per tracker category (a parent's children, in the
    /// caps' order, each once), `freeleech=1`, the base's term; no `in`, `type`, `tags` or
    /// resolution filter. What its caps lack (ids, genres, a category it has not, an offset)
    /// and every book search ask nothing; a music search is a keyword search.
    #[test]
    fn animez_asks_its_own_query() {
        let doc = golden();
        let anime = "format[]=TV&format[]=TV_SHORT&format[]=SPECIAL&format[]=OVA&format[]=ONA&format[]=MUSIC";
        let want: &[(&str, &str, Option<String>)] = &[
            ("modes-tv", "tv-q-season-ep", Some("limit=50&search=Attack+on+Titan+S01E02".into())),
            ("modes-tv", "tv-q-ep-only", Some("limit=50&search=One+Piece".into())),
            ("modes-tv", "tv-season0-only", Some("limit=50&search=Show".into())),
            ("modes-tv", "tv-daily", Some("limit=50&search=Show+2024.01.15".into())),
            ("modes-tv", "tv-imdb", None),
            ("modes-tv", "tv-tvdb", None),
            ("modes-tv", "tv-genre", None),
            ("modes-movie", "movie-q", Some("limit=50&search=Your+Name".into())),
            ("modes-movie", "movie-imdb", None),
            ("modes-movie", "movie-tmdb", None),
            ("modes-movie", "movie-genre", None),
            ("modes-movie", "music", Some("limit=50&search=Some+Album".into())),
            ("modes-movie", "book", None),
            ("modes-cats", "cat-anime", Some(format!("limit=50&{anime}&search=x"))),
            ("modes-cats", "cat-tv", Some(format!("limit=50&{anime}&search=x"))),
            ("modes-cats", "cat-movies-hd", None),
            ("modes-cats", "cat-books", Some("limit=50&format[]=MANGA&format[]=NOVEL&format[]=ONE_SHOT&search=x".into())),
            ("modes-cats", "cat-mixed", Some("limit=50&format[]=TV&format[]=TV_SHORT&format[]=MOVIE&format[]=SPECIAL&format[]=OVA&format[]=ONA&format[]=MUSIC&format[]=MANGA&search=x".into())),
            ("modes-cats", "cat-custom", Some("limit=50&format[]=MANGA&search=x".into())),
            ("modes-cats", "cat-other", None),
            ("modes-cats", "limit-offset", None),
            ("modes-cats", "limit-big", Some("limit=50&search=x".into())),
            ("freeleech", "keyword", Some("limit=50&freeleech=1&search=x".into())),
        ];
        for (g, case, query) in want {
            let s = step(&doc, g, "search", Some(case));
            assert_eq!(asked(s), query.iter().cloned().collect::<Vec<_>>(), "{g} {case}");
            assert_eq!(s["status"], 200, "{g} {case}");
        }
    }

    /// AnimeZ's rows: the categories of `format` (any case; null or unmapped drops the row), the
    /// title `release_title` unless null or blank, then `file_name` (both null drops the row);
    /// `type` not read. A `format` or `release_title` that is not text, or a `category` list,
    /// fails the search.
    #[test]
    fn animez_reads_format_and_release_title() {
        let doc = golden();
        let items = |g: &str, case: &str| -> Vec<(String, String)> {
            step(&doc, g, "search", Some(case))["items"]
                .as_array()
                .expect("items")
                .iter()
                .map(|i| (i["title"].as_str().unwrap().to_string(), i["category"].as_str().unwrap().to_string()))
                .collect()
        };
        let rows = items("rows-all", "rss");
        assert_eq!(rows.len(), 11, "{rows:?}");
        let custom = |id: &str| dredgr_engine::categories::custom_id(id);
        for (title, cats) in [
            ("Running Man E323 720p WEB-DL (release title)", format!("5070,{}", custom("TV"))),
            ("Old Show S01E01 480p", format!("5070,{}", custom("SPECIAL"))),
            ("Some Album 2020 FLAC", format!("5070,{}", custom("OVA"))),
            ("Lower Case Type 1080i", format!("5070,{}", custom("ONA"))),
            ("Upper Case Show S02 2160p (release title)", format!("5070,{}", custom("MUSIC"))),
            ("Café & <Spécial> \"Quoted\" 720p (release title)", format!("7030,{}", custom("MANGA"))),
        ] {
            assert!(rows.contains(&(title.to_string(), cats.clone())), "{title} {cats}: {rows:?}");
        }
        assert_eq!(items("format-lower", "format-lower").len(), 2);
        for case in ["format-null", "format-unknown", "title-both-null"] {
            assert_eq!(items(case, case).len(), 1, "{case}");
        }
        assert_eq!(items("type-null", "type-null").len(), 2);
        for case in ["format-number", "release-number", "category-list"] {
            assert_eq!(step(&doc, case, "search", Some(case))["status"], 429, "{case}");
        }
    }

    /// AnimeZ's file is asked with the token and JSON accepted, along a redirect too; a 401
    /// logs in again and asks once more (a second 401 fails it, 500); 412 is no cause to log in.
    /// A failed grab backs the indexer off (the next search answered 429 unasked), except a
    /// file gone (404: 410) and a login refused on the way (the next search is sent).
    #[test]
    fn animez_grabs_with_the_token() {
        let doc = golden();
        for (g, status, sent, backs_off) in [
            ("rows-all", 200, vec!["GET /rss/download/102/fakerow102.torrent 200"], false),
            (
                "grab-expired",
                200,
                vec![
                    "GET /rss/download/102/fakerow102.torrent 401",
                    "POST /api/v1/jackett/auth 200",
                    "GET /rss/download/102/fakerow102.torrent 200",
                ],
                false,
            ),
            (
                "grab-401",
                500,
                vec![
                    "GET /rss/download/102/fakerow102.torrent 401",
                    "POST /api/v1/jackett/auth 200",
                    "GET /rss/download/102/fakerow102.torrent 401",
                ],
                true,
            ),
            (
                "grab-login-fails",
                500,
                vec!["GET /rss/download/102/fakerow102.torrent 401", "POST /api/v1/jackett/auth 401"],
                false,
            ),
            ("grab-412", 500, vec!["GET /rss/download/102/fakerow102.torrent 412"], true),
            ("grab-404", 410, vec!["GET /rss/download/102/fakerow102.torrent 404"], false),
            ("grab-429", 429, vec!["GET /rss/download/102/fakerow102.torrent 429"], true),
            ("grab-500", 500, vec!["GET /rss/download/102/fakerow102.torrent 500"], true),
            ("grab-html", 500, vec!["GET /rss/download/102/fakerow102.torrent 200"], true),
            ("grab-magnet", 301, vec!["GET /rss/download/102/fakerow102.torrent 302"], false),
            (
                "grab-redirect",
                200,
                vec!["GET /rss/download/102/fakerow102.torrent 302", "GET /files/moved.torrent 200"],
                false,
            ),
        ] {
            let grab = step(&doc, g, "grab", None);
            assert_eq!(
                (grab["status"].as_u64(), requests(grab)),
                (Some(status), sent.iter().map(|s| s.to_string()).collect::<Vec<_>>()),
                "{g}"
            );
            for u in grab["upstream"].as_array().expect("upstream").iter().filter(|u| u["method"] == "GET") {
                let headers = u["headers"].as_array().expect("headers");
                assert!(headers.iter().any(|kv| kv[0] == "accept" && kv[1] == "application/json"), "{g}");
                assert!(
                    headers
                        .iter()
                        .any(|kv| kv[0] == "authorization"
                            && kv[1].as_str().is_some_and(|v| v.starts_with("Bearer tok"))),
                    "{g}"
                );
            }
            if g != "rows-all" {
                let after = step(&doc, g, "search", Some("after"));
                assert_eq!(
                    (after["status"] == 429, after["upstream"].as_array().map(Vec::len) == Some(0)),
                    (backs_off, backs_off),
                    "{g}"
                );
            }
        }
    }
}
