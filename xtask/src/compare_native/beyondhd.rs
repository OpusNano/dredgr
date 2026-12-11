//! BeyondHD: the model of its API and the case table in its golden. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/BeyondHD.cs` speaks it: no login; every search is `POST
//! <base>api/torrents/<api key>` with a JSON body holding `action`, the RSS key, the settings'
//! filters (freeleech, limited, refund, rewind, types), the term, one id (IMDb, or TMDb as
//! `movie/<id>`), the site's categories and `page`; the answer `{"status_code": 1, "results":
//! [torrents]}`, a `status_code` of 0 a failure with its `status_message`; "Invalid API Key"
//! anywhere in the answer a refused key. A file is the torrent's `download_url`, the RSS key in it,
//! fetched as linked. Prowlarr drops releases whose title lacks the term's words
//! (`IndexerBase.FilterReleasesByQuery`, read for its rule) and sorts by date, newest first. The
//! answer's shape (field names, the date as `yyyy-MM-dd HH:mm:ss`) from Prowlarr's classes; no
//! account and no public API page: the values' kinds are assumed (booleans as JSON booleans).
//!
//! Keys are fake and of the 32 characters Prowlarr's validator wants.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "beyondhd",
    implementation: "BeyondHD",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::super::{Phase, digest};
    use crate::rig;

    const API_KEY: &str = "dredgr-api-key-fake-0000-0000-01";
    const RSS_KEY: &str = "dredgr-rss-key-fake-0000-0000-01";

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
            "the model changed: `cargo xt compare native beyondhd`"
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

    /// Each request's body without `action` and the RSS key, as compact JSON.
    fn bodies(s: &Value) -> Vec<String> {
        s["upstream"]
            .as_array()
            .expect("upstream")
            .iter()
            .map(|u| {
                assert_eq!(
                    (u["method"].as_str(), u["uri"].as_str()),
                    (Some("POST"), Some(format!("/api/torrents/{API_KEY}").as_str()))
                );
                assert_eq!(u["headers"], json!([["accept", "application/json"], ["content-type", "application/json"]]));
                let mut body: Value = serde_json::from_str(u["body"].as_str().expect("body")).expect("JSON body");
                let o = body.as_object_mut().expect("object");
                assert_eq!((o.remove("action"), o.remove("rsskey")), (Some(json!("search")), Some(json!(RSS_KEY))));
                body.to_string()
            })
            .collect()
    }

    fn titles(s: &Value) -> Vec<String> {
        s["items"]
            .as_array()
            .map(|i| i.iter().map(|x| x["title"].as_str().unwrap_or("").to_string()).collect())
            .unwrap_or_default()
    }

    /// The bodies: the term cleaned and trimmed, a show's with its episode or a daily show's
    /// date; one id (IMDb before TMDb as `movie/<id>`); categories mapped; `page` counted from 1;
    /// music and book asked with their term; an id or category the caps lack asks nothing.
    #[test]
    fn beyondhd_asks_prowlarrs_bodies() {
        let doc = golden(Phase::Cases);
        let want: &[(&str, &str, &[&str])] = &[
            ("modes-a", "spaces", &[r#"{"search":"lead  and   trail"}"#]),
            ("modes-a", "movie-q", &[r#"{"search":"Some Film The Return (2019)"}"#]),
            ("modes-b", "movie-ids", &[r#"{"imdb_id":"tt0111161"}"#]),
            ("modes-b", "movie-tmdb", &[r#"{"search":"Some Film","tmdb_id":"movie/278"}"#]),
            ("modes-b", "music", &[r#"{"search":"Some Album"}"#]),
            ("modes-c", "tv-daily", &[r#"{"search":"Some Show 2024-11-05"}"#]),
            ("modes-d", "tv-daily-bad", &[r#"{"search":"Some Show S2024E1345"}"#]),
            ("modes-d", "tv-imdb-only", &[r#"{"imdb_id":"tt0320037","search":"S01E02"}"#]),
            ("modes-d", "tv-tvdb", &[]),
            ("cats-a", "mixed", &[r#"{"categories":[1,2]}"#]),
            ("cats-a", "movies-hd", &[]),
            ("cats-b", "part-mapped", &[r#"{"categories":[2]}"#]),
            ("paging", "limit-offset", &[r#"{"page":3}"#]),
            ("paging", "offset-only", &["{}"]),
            (
                "filters",
                "keyword",
                &[
                    r#"{"categories":[1],"freeleech":1,"refund":1,"rewind":1,"search":"film","types":["1080p","UHD 100","Other"]}"#,
                ],
            ),
        ];
        for (g, case, expected) in want {
            let s = step(&doc, g, "search", Some(case));
            assert_eq!(bodies(s), expected.iter().map(|c| c.to_string()).collect::<Vec<_>>(), "{g} {case}");
            assert_eq!(s["status"], 200, "{g} {case}");
        }
        let key_uri = |g: &str| step(&doc, g, "add", None)["upstream"][0]["uri"].clone();
        assert_eq!(
            key_uri("creds-spaces"),
            format!("/api/torrents/%20{}", &API_KEY[..30]),
            "a leading space escaped, a trailing one gone"
        );
        assert_eq!(key_uri("add-key-wide"), format!("/api/torrents/{}%C3%A9", &API_KEY[..31]), "UTF-8 escaped");
        for g in ["add-key-short", "add-rss-long", "add-short-force"] {
            assert!(
                step(&doc, g, "add", None)["errors"][0]["errorMessage"]
                    .as_str()
                    .is_some_and(|m| m.contains("must be 32 characters in length")),
                "{g}"
            );
        }
    }

    /// Rows: newest first, ties in the site's order; no title or a category the site's map lacks
    /// dropped; the term's words filter titles unless the search has an id; which values fail
    /// the search (System.Text.Json: no texts for numbers, no numbers for texts, numbers for
    /// booleans).
    #[test]
    fn beyondhd_reads_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let rss = step(&doc, "rows", "search", Some("rss"));
        assert_eq!(
            titles(rss)[..4],
            [
                "Some Show S01E02 1080p WEB-DL",
                "Café & <Spécial> \"Quoted\" 2018",
                "Some Film 2019 1080p BluRay x264-GRP",
                "Other Movie 2020 720p"
            ]
        );
        assert_eq!(titles(rss).len(), 12);
        for (g, case, n) in [
            ("filter-a", "one", 7),
            ("filter-a", "common", 7),
            ("filter-a", "four", 2),
            ("filter-a", "short", 0),
            ("filter-a", "all-common", 0),
            ("filter-b", "accent-case", 1),
            ("filter-b", "sharp-s", 0),
            ("filter-b", "movie-imdb", 12),
            ("filter-c", "tv-season", 0),
            ("filter-c", "tv-imdb", 12),
            ("filter-c", "tv-two", 1),
        ] {
            assert_eq!(titles(step(&doc, g, "search", Some(case))).len(), n, "{g} {case}");
        }
        for case in [
            "name-number",
            "category-number",
            "type-number",
            "size-text",
            "size-null",
            "seeders-float",
            "leechers-big",
            "subtitles-list",
            "created-null",
            "created-missing",
            "imdb-number",
            "freeleech-text",
            "freeleech-null",
            "exclusive-null",
        ] {
            assert_eq!(step(&doc, case, "search", Some(case))["status"], 429, "{case}");
        }
        for (case, items) in [
            ("name-null", 2),
            ("category-other", 2),
            ("freeleech-1", 3),
            ("keys-upper", 3),
            ("download-null", 3),
            ("size-number-text", 3),
            ("seeders-text", 3),
            ("times-text", 3),
        ] {
            assert_eq!(titles(step(&doc, case, "search", Some(case))).len(), items, "{case}");
        }
    }

    /// Failures: 401 asked twice, 5xx three times; "Invalid API Key" in any case, a status of 0
    /// or none and an answer that is not JSON by its type (`Application/JSON` too) fail (a status
    /// written as text is read); every failure the generic ladder (403 too), 429 by its
    /// `Retry-After`.
    #[test]
    fn beyondhd_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, asks) in [
            ("e401", 2),
            ("e500", 3),
            ("e503", 3),
            ("e403", 1),
            ("html", 1),
            ("text-plain", 1),
            ("invalid-key-case", 1),
            ("status-missing", 1),
            ("results-null", 1),
            ("json-upper", 1),
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), s["upstream"].as_array().map(Vec::len)), (Some(429), Some(asks)), "{g}");
        }
        for g in ["status-2", "status-text", "charset", "json-suffix", "keys-case", "results-empty"] {
            assert_eq!(step(&doc, g, "search", Some("keyword"))["status"], 200, "{g}");
        }
        assert!(
            step(&doc, "test-fails", "add", None)["errors"][0]["errorMessage"]
                .as_str()
                .is_some_and(|m| m.contains("API Key invalid or not authorized"))
        );
        let clock = golden(Phase::Clocked);
        for (g, backoff, asks) in [
            ("c-403", 60, 1),
            ("c-429-after", 300, 1),
            ("c-503", 60, 3),
            ("c-401", 60, 2),
            ("c-invalid-key", 60, 1),
            ("c-status-0", 60, 1),
        ] {
            let s = step(&clock, g, "search", Some("limited"));
            assert_eq!(
                (s["indexer_status"]["backoff_s"].as_i64(), s["upstream"].as_array().map(Vec::len)),
                (Some(backoff), Some(asks)),
                "{g}"
            );
        }
    }
}
