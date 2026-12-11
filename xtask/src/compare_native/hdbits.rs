//! HDBits: the model of its API and the case table in its golden. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/HDBits/*.cs` speaks it: no login; every search is `POST
//! <base>api/torrents` with a JSON body holding the user name and passkey, the term or ids, the
//! filters (category, codec, medium, origin) and `limit`/`page`; the answer `{"status": 0, "data":
//! [torrents]}`, a status other than 0 a failure with its `message`; 403 the site's query limit. A
//! file is `download.php?id=<id>&passkey=<passkey>`, fetched as linked. The answer's shape (field
//! names, the `added` date with `+0000`) from Prowlarr's classes and HDBits' public API page as
//! Prowlarr's classes name it; no account: a refused passkey's answer (status 5, "auth failed") is
//! assumed.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "hdbits",
    implementation: "HDBits",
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
            "the model changed: `cargo xt compare native hdbits`"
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

    /// Each request's body without the credentials, as compact JSON.
    fn bodies(s: &Value) -> Vec<String> {
        s["upstream"]
            .as_array()
            .expect("upstream")
            .iter()
            .map(|u| {
                assert_eq!((u["method"].as_str(), u["uri"].as_str()), (Some("POST"), Some("/api/torrents")));
                assert_eq!(u["headers"], json!([["accept", "application/json"], ["content-type", "application/json"]]));
                let mut body: Value = serde_json::from_str(u["body"].as_str().expect("body")).expect("JSON body");
                let o = body.as_object_mut().expect("object");
                assert_eq!(
                    (o.remove("username"), o.remove("passkey")),
                    (Some(json!("dredgruser")), Some(json!("dredgrpass")))
                );
                body.to_string()
            })
            .collect()
    }

    /// The bodies: the term cleaned and trimmed (a film's non-word runs a space, a show's with
    /// its episode); one id (a film's IMDb, a show's TVDb with season and episode, a daily show's
    /// date as the term); categories mapped; `limit` 100, `page` the offset's; music, book and an
    /// id or category the caps lack ask nothing.
    #[test]
    fn hdbits_asks_prowlarrs_bodies() {
        let doc = golden(Phase::Cases);
        let want: &[(&str, &str, &[&str])] = &[
            ("modes-a", "spaces", &[r#"{"limit":100,"search":"lead  and   trail"}"#]),
            ("modes-a", "movie-q", &[r#"{"limit":100,"search":"Some Film The Return 2019"}"#]),
            ("modes-b", "movie-imdb-q", &[r#"{"imdb":{"id":111161},"limit":100}"#]),
            ("modes-b", "movie-tmdb", &[]),
            ("modes-b", "music", &[]),
            ("modes-c", "tv-daily", &[r#"{"limit":100,"search":"Some Show 2024.11.05"}"#]),
            ("modes-c", "tv-ep-only", &[r#"{"limit":100,"search":"Some Show"}"#]),
            ("modes-d", "tv-tvdb-q", &[r#"{"limit":100,"tvdb":{"id":71998}}"#]),
            ("modes-d", "tv-tvdb-daily", &[r#"{"limit":100,"search":"2024-11-05","tvdb":{"id":71998}}"#]),
            ("modes-e", "tv-imdb", &[]),
            ("modes-e", "tv-tvdb-season0", &[r#"{"limit":100,"tvdb":{"episode":"3","id":71998,"season":0}}"#]),
            ("cats-a", "tv", &[r#"{"category":[2,3,5],"limit":100}"#]),
            ("cats-a", "tv-doc", &[]),
            ("cats-b", "custom", &[r#"{"category":[1],"limit":100}"#]),
            ("paging", "limit-offset", &[r#"{"limit":100,"page":2,"search":"x"}"#]),
            ("paging", "offset-only", &[r#"{"limit":100,"search":"x"}"#]),
            ("paging", "limit-big", &[r#"{"limit":100,"page":0,"search":"x"}"#]),
            (
                "filters",
                "keyword",
                &[r#"{"category":[1],"codec":[1,5],"limit":100,"medium":[3],"origin":[0,1],"search":"x"}"#],
            ),
        ];
        for (g, case, expected) in want {
            let s = step(&doc, g, "search", Some(case));
            assert_eq!(bodies(s), expected.iter().map(|c| c.to_string()).collect::<Vec<_>>(), "{g} {case}");
            assert_eq!(s["status"], 200, "{g} {case}");
        }
        assert_eq!(step(&doc, "modes-b", "search", Some("movie-imdb-0"))["status"], 400);
    }

    /// Rows: the site's order; the file name without `.torrent` as the title, the name for XXX,
    /// full discs or no file name; an unmapped category or no title dropped; `internal`,
    /// `exclusive` before the factor tags; which values fail the search.
    #[test]
    fn hdbits_reads_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let items = step(&doc, "rows", "search", Some("rss"))["items"].as_array().expect("items").clone();
        let ids: Vec<&str> = items.iter().map(|i| i["guid"].as_str().unwrap()).collect();
        assert_eq!(
            ids,
            ["2203", "2101", "2305", "2004", "2450", "2022", "2777", "2500", "2600", "2650", "2750", "2800"]
                .map(|n| format!("HDBits-{n}"))
        );
        let titles: Vec<&str> = items.iter().map(|i| i["title"].as_str().unwrap()).collect();
        assert_eq!(
            titles[..5],
            [
                "Some.Film.2019.1080p.BluRay.x264-GRP",
                "Some.Show.S01E02.1080p.WEB-DL-GRP",
                "Some Film 2019 1080p Blu-ray AVC",
                "Some.Film.2019.2160p.REMUX-GRP",
                "Adult Film 2020 1080p"
            ]
        );
        assert_eq!(titles[9], "demo.reel");
        assert_eq!(items[5]["attr:tag"], "internal,exclusive,halfleech");
        assert_eq!(
            (items[4]["attr:downloadvolumefactor"].as_str(), items[4]["attr:uploadvolumefactor"].as_str()),
            (Some("0"), Some("0"))
        );
        for case in [
            "id-null",
            "id-missing",
            "seeders-null",
            "seeders-bad",
            "leechers-big",
            "times-neg",
            "size-text",
            "size-null",
            "added-null",
            "added-text",
            "added-number",
            "utadded-text",
            "comments-neg",
            "category-null",
            "imdb-id-text",
            "imdb-id-null",
            "imdb-genres-text",
            "imdb-text",
            "tvdb-id-text",
        ] {
            assert_eq!(step(&doc, case, "search", Some(case))["status"], 429, "{case}");
        }
        for (case, items) in [("title-none", 2), ("missing", 2), ("freeleech-bool", 3)] {
            assert_eq!(step(&doc, case, "search", Some(case))["items"].as_array().map(Vec::len), Some(items), "{case}");
        }
        assert_eq!(step(&doc, "filters", "search", Some("rss"))["items"].as_array().map(Vec::len), Some(1));
    }

    /// Failures: 401 asked twice, 5xx three times; a status other than success fails, a name or
    /// a text of 0 is success; only HTML refused by its type; 403 an hour whatever `Retry-After`
    /// says, 429 the generic rule, the rest the ladder's first rung.
    #[test]
    fn hdbits_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, asks) in [("e401", 2), ("e500", 3), ("e503", 3), ("e403", 1), ("html", 1), ("status-5", 1)] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), s["upstream"].as_array().map(Vec::len)), (Some(429), Some(asks)), "{g}");
        }
        for g in ["status-text", "status-name", "data-empty", "charset", "text-plain", "keys-case"] {
            assert_eq!(step(&doc, g, "search", Some("keyword"))["status"], 200, "{g}");
        }
        assert!(
            step(&doc, "test-fails", "add", None)["errors"][0]["errorMessage"]
                .as_str()
                .is_some_and(|m| m.contains("AuthFailed: Invalid authentication credentials"))
        );
        let clock = golden(Phase::Clocked);
        for (g, backoff, asks) in [
            ("c-403", 3600, 1),
            ("c-403-after", 3600, 1),
            ("c-429-after", 300, 1),
            ("c-503", 60, 3),
            ("c-status-5", 60, 1),
            ("c-status-1", 60, 1),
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
