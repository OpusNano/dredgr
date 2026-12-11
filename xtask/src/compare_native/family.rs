//! The rest of the AvistaZ family: CinemaZ, PrivateHD and ExoticaZ. Prowlarr 2.7.0.5723 builds each
//! on the AvistaZ base (`Indexers/Definitions/Avistaz/*.cs`): the same login, search request,
//! failures and rate limit as AvistaZ's (`avistaz.rs`, its model reused here); what differs is the
//! caps (CinemaZ: no TVDb or TMDb ids; ExoticaZ: keyword search only, eight categories with names),
//! the episode term (AvistaZ alone overrides it to send `E<ep>` without a season) and, for
//! ExoticaZ, the categories of a row (read from its `category` object's keys, not its type). So
//! each table has the modes, categories and rows where they differ, and the base's handshake and
//! failures once more to show they are AvistaZ's. No clocked groups: the back-off code is the
//! base's, recorded for AvistaZ. AnimeZ (own query, parser and an authenticated download) has its
//! own table (`animez.rs`), built from the same base.

use super::Tracker;

pub const CINEMAZ: Tracker = Tracker {
    name: "cinemaz",
    implementation: "CinemaZ",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};
pub const PRIVATEHD: Tracker = Tracker {
    name: "privatehd",
    implementation: "PrivateHD",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};
pub const EXOTICAZ: Tracker = Tracker {
    name: "exoticaz",
    implementation: "ExoticaZ",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::{Phase, Tracker, digest};
    use crate::rig;

    fn golden(t: &Tracker) -> Value {
        let path =
            rig::root().join(format!("verify/golden/prowlarr-{}/native/{}.json", rig::pin("PROWLARR_VERSION"), t.name));
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).expect("golden")).expect("JSON");
        assert_eq!(
            doc["digest"],
            digest(t, Phase::Cases).as_str(),
            "the model changed: `cargo xt compare native {}`",
            t.name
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

    fn search<'a>(doc: &'a Value, g: &str, case: &str) -> &'a Value {
        group(doc, g)["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .find(|s| s["step"] == "search" && s["case"] == case)
            .unwrap_or_else(|| panic!("{g} {case}"))
    }

    /// The search requests the site got for a step (the query after `torrents?in=1&`).
    fn asked(s: &Value) -> Vec<String> {
        s["upstream"]
            .as_array()
            .expect("upstream")
            .iter()
            .filter_map(|u| u["uri"].as_str()?.strip_prefix("/api/v1/jackett/torrents?in=1&").map(str::to_string))
            .collect()
    }

    /// CinemaZ and PrivateHD ask AvistaZ's queries, but an episode without a season (or of
    /// season 0) is left out of the term (no `E323`), and CinemaZ, without TVDb and TMDb ids in
    /// its caps, asks nothing for them.
    #[test]
    fn cinemaz_and_privatehd_ask_the_bases_queries() {
        for (t, ids) in [(&super::CINEMAZ, false), (&super::PRIVATEHD, true)] {
            let doc = golden(t);
            let want: &[(&str, &str, Option<&str>)] = &[
                ("modes-tv", "tv-q-season-ep", Some("type=0&limit=50&search=Running+Man+S01E02")),
                ("modes-tv", "tv-q-ep-only", Some("type=0&limit=50&search=Running+Man")),
                ("modes-tv", "tv-season0", Some("type=0&limit=50&search=Show")),
                ("modes-tv", "tv-season0-only", Some("type=0&limit=50&search=Show")),
                ("modes-tv", "tv-q-season", Some("type=0&limit=50&search=Old+Show+S02")),
                ("modes-tv", "tv-imdb", Some("type=0&limit=50&imdb=tt1234567&search=S01E02")),
                ("modes-tv", "tv-imdb-ep-only", Some("type=0&limit=50&imdb=tt1234567&search=")),
                ("modes-tv", "tv-tvdb", ids.then_some("type=0&limit=50&tvdb=81189&search=S01")),
                ("modes-tv", "tv-daily", Some("type=0&limit=50&search=Show+2024.01.15")),
                ("modes-movie", "movie-tmdb", ids.then_some("type=0&limit=50&tmdb=278")),
                ("modes-movie", "movie-genre", Some("type=0&limit=50&tags=Horror&search=The+Host")),
                ("modes-movie", "book", None),
                ("modes-cats", "cat-tv-sd", Some("type=2&limit=50&video_quality[]=1&search=x")),
                ("modes-cats", "cat-other", None),
                ("modes-cats", "limit-offset", None),
                ("modes-cats", "limit-20", Some("type=0&limit=20&search=x")),
            ];
            for (g, case, query) in want {
                let s = search(&doc, g, case);
                assert_eq!(
                    asked(s),
                    query.map(str::to_string).into_iter().collect::<Vec<_>>(),
                    "{} {g} {case}",
                    t.name
                );
                assert_eq!(s["status"], 200, "{} {g} {case}", t.name);
            }
        }
    }

    /// ExoticaZ: keyword search only in its caps, but TV, movie and music searches are still
    /// asked as keyword searches with the base's term (an id it does not take asks nothing; a
    /// book search nothing). Its categories map to `type` as the base's do: one tracker id is
    /// its `type`, more are `0`; a standard category asked with its children's
    /// `video_quality[]` filter all the same.
    #[test]
    fn exoticaz_asks_keyword_searches_by_its_categories() {
        let doc = golden(&super::EXOTICAZ);
        let want: &[(&str, &str, Option<&str>)] = &[
            ("modes", "tv", Some("type=0&limit=50&search=Show+S01E02")),
            ("modes", "tv-ep-only", Some("type=0&limit=50&search=Show")),
            ("modes", "movie", Some("type=0&limit=50&search=Film")),
            ("modes", "movie-imdb", None),
            ("modes", "music", Some("type=0&limit=50&search=Album")),
            ("modes", "book", None),
            ("modes-cats", "cat-x264", Some("type=0&limit=50&search=x")),
            ("modes-cats", "cat-dvd", Some("type=5&limit=50&search=x")),
            ("modes-cats", "cat-custom", Some("type=5&limit=50&search=x")),
            ("modes-cats", "cat-custom-pack", Some("type=3&limit=50&search=x")),
            (
                "modes-cats",
                "cat-movies-hd",
                Some("type=5&limit=50&video_quality[]=2&video_quality[]=7&video_quality[]=3&search=x"),
            ),
            ("modes-cats", "cat-movies", None),
        ];
        for (g, case, query) in want {
            assert_eq!(
                asked(search(&doc, g, case)),
                query.map(str::to_string).into_iter().collect::<Vec<_>>(),
                "{g} {case}"
            );
        }
    }

    /// ExoticaZ reads a row's categories from the keys of its `category` object, in the
    /// answer's order, each key's standard and custom category (one twice when two keys give
    /// it); a row none of whose keys it maps is dropped; a row of a type AvistaZ refuses is
    /// read. A `category` null, a list, or with a number fails the search.
    #[test]
    fn exoticaz_reads_categories_from_the_keys() {
        let doc = golden(&super::EXOTICAZ);
        let items = search(&doc, "rows", "rss")["items"].as_array().expect("items").clone();
        let cats: Vec<(&str, &str)> =
            items.iter().map(|i| (i["title"].as_str().unwrap(), i["category"].as_str().unwrap())).collect();
        assert_eq!(cats.len(), 9, "{cats:?}");
        for (title, want) in [
            ("Running Man E323 720p WEB-DL", "6050,100002,6050,100003"),
            ("Upper Case Show S02 2160p", "6040,100006,6050,100004"),
            ("Nothing Known", "6040,100001"),
            ("No Quality At All", "6040,100001"),
        ] {
            assert!(cats.contains(&(title, want)), "{title}: {cats:?}");
        }
        for gone in ["Café & <Spécial> \"Quoted\" 720p", "Huge Pack S01-S10 1080p", "Parasite 2019 2160p UHD"] {
            assert!(!cats.iter().any(|(t, _)| *t == gone), "{gone}");
        }
        for case in ["cat-null", "cat-list", "cat-number-key"] {
            assert_eq!(search(&doc, case, case)["status"], 429, "{case}");
        }
        assert_eq!(search(&doc, "rows-cats", "cat-imageset")["items"].as_array().map(Vec::len), Some(2));
        assert_eq!(search(&doc, "rows-cats", "cat-custom")["items"].as_array().map(Vec::len), Some(2));
    }

    /// The base's handshake and failures, as AvistaZ's: an add logs in twice
    /// (four requests), a token run out is logged in again, a refused login refuses the add
    /// with the site's message, an add without credentials is refused naming them before the
    /// site is asked; a 500 is asked three times, a 429 and an HTML answer once, each answered
    /// 429 with `Retry-After`.
    #[test]
    fn the_family_shares_avistazs_handshake_and_failures() {
        for t in [&super::CINEMAZ, &super::PRIVATEHD, &super::EXOTICAZ] {
            let doc = golden(t);
            let first = |g: &str, kind: &str| {
                group(&doc, g)["steps"]
                    .as_array()
                    .expect("steps")
                    .iter()
                    .find(|s| s["step"] == kind)
                    .cloned()
                    .unwrap_or_else(|| panic!("{} {g} {kind}", t.name))
            };
            assert_eq!(first("rows", "add")["upstream"].as_array().map(Vec::len), Some(4), "{}", t.name);
            assert_eq!(search(&doc, "expired", "after")["upstream"].as_array().map(Vec::len), Some(3), "{}", t.name);
            let refused = first("auth401", "add");
            assert_eq!(
                (refused["status"].as_u64(), refused["errors"][0]["errorMessage"].as_str()),
                (Some(400), Some("Invalid username or password.")),
                "{}",
                t.name
            );
            let none = first("add-none", "add");
            let fields: Vec<&str> =
                none["errors"].as_array().expect("errors").iter().filter_map(|e| e["propertyName"].as_str()).collect();
            assert_eq!(
                (none["status"].as_u64(), fields, none["upstream"].as_array().map(Vec::len)),
                (Some(400), vec!["Username", "Password", "Pid"], Some(0)),
                "{}",
                t.name
            );
            for (g, n) in [("e500", 3), ("e429", 1), ("html", 1)] {
                let s = search(&doc, g, "keyword");
                assert_eq!(
                    (s["status"].as_u64(), s["upstream"].as_array().map(Vec::len)),
                    (Some(429), Some(n)),
                    "{} {g}",
                    t.name
                );
            }
            assert_eq!(
                asked(search(&doc, "freeleech", "keyword")),
                ["type=0&limit=50&discount[]=1&search=x"],
                "{}",
                t.name
            );
        }
    }
}
