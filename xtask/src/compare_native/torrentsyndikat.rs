//! TorrentSyndikat: the model of its API and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/TorrentSyndikat.cs` speaks it (read as data, custom-code
//! rule): no login; every search is one `GET <base>api_9djWe8Tb2NE3p6opyqnh/v1/browse.php?
//! apikey=..&limit=50&ponly=..[&release_type=..][&imdbId=..|&searchstring=..][&cats=..]`, the API
//! key in the query; the answer `{"rows": [..]}` read by Newtonsoft's `JObject`; a torrent's
//! details at `details.php?id=<id>`, its file at `download.php?id=<id>&apikey=<key>`. No account
//! and no public API page: the fields' kinds (numbers for ids and counts, `added` in Unix
//! seconds, lists of genres and tags) are assumed from Prowlarr's reads, and the refusal of a
//! wrong key (`{"error": ..}` without rows) is assumed.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "torrentsyndikat",
    implementation: "TorrentSyndikat",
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

    /// The `api_..` part is the site's, public in Prowlarr's source.
    const API: &str = "api_9djWe8Tb2NE3p6opyqnh/v1/browse.php";

    /// Fake; its dashes keep it from looking like a secret to the pre-push check.
    const KEY: &str = "dredgr-apikey-fake-0000-0003";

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
            "the model changed: `cargo xt compare native torrentsyndikat`"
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

    /// Each request's query after the key, `limit=50` and `ponly`.
    fn queries(s: &Value) -> Vec<String> {
        let head = format!("/{API}?apikey={KEY}&limit=50&ponly=");
        s["upstream"]
            .as_array()
            .expect("upstream")
            .iter()
            .map(|u| u["uri"].as_str().and_then(|x| x.strip_prefix(&head)).expect("the API's path").to_string())
            .collect()
    }

    /// The queries: the term with a standalone season given a `*`; a movie's IMDb id (seven
    /// digits) in place of its term; a show's IMDb id, TVDb id and pages past the first ask
    /// nothing; release types joined by commas; categories in the table's order.
    #[test]
    fn torrentsyndikat_asks_prowlarrs_queries() {
        let doc = golden(Phase::Cases);
        let want: &[(&str, &str, &[&str])] = &[
            ("modes-a", "rss", &["false"]),
            ("modes-a", "spaces", &["false&searchstring=lead++and+++trail"]),
            ("season-a", "q-season-two", &["false&searchstring=Show+S01*+S02+S03*"]),
            ("season-b", "q-season-nbsp", &["false&searchstring=Show%C2%A0S01*"]),
            ("season-b", "tv-season-ep", &["false&searchstring=Some+Show+S01E02"]),
            ("modes-b", "movie-imdb-q", &["false&imdbId=0111161"]),
            ("modes-b", "movie-year", &[]),
            ("modes-c", "tv-daily", &["false&searchstring=Some+Show+2024.11.05"]),
            ("modes-c", "tv-imdb", &[]),
            ("modes-c", "tv-tvdb", &[]),
            ("cats-a", "movies", &["false&cats=42%2C9%2C20%2C10%2C37"]),
            ("cats-b", "unmapped", &[]),
            ("paging", "offset-small", &[]),
            ("ponly", "rss", &["true"]),
            ("types-order", "rss", &["false&release_type=O-Scene%2CP2P"]),
            ("types-unknown", "rss", &["false&release_type=7"]),
        ];
        for (g, case, expected) in want {
            assert_eq!(
                queries(step(&doc, g, "search", Some(case))),
                expected.iter().map(|c| c.to_string()).collect::<Vec<_>>(),
                "{g} {case}"
            );
        }
        let spaced =
            step(&doc, "key-spaces", "search", Some("rss"))["upstream"][0]["uri"].as_str().expect("uri").to_string();
        assert!(spaced.contains(&format!("apikey=+{KEY}+&")), "the key as given in the search: {spaced}");
        let grab = &step(&doc, "key-spaces", "grab", None)["upstream"][0];
        assert_eq!(
            grab["uri"].as_str(),
            Some(format!("/download.php?id=5101&apikey=%20{KEY}").as_str()),
            "the key escaped in the file's link"
        );
    }

    /// Rows: the site's order; an unknown category dropped; the description's parts; which
    /// values fail the search.
    #[test]
    fn torrentsyndikat_reads_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let rss = step(&doc, "rows", "search", Some("rss"));
        let items = rss["items"].as_array().expect("items");
        assert_eq!(items.len(), 11);
        assert_eq!(
            (items[0]["pubDate"].as_str(), items[0]["attr:minimumseedtime"].as_str(), items[0]["attr:imdb"].as_str()),
            (Some("Tue, 10 Nov 2026 13:34:56 +0100"), Some("345600"), Some("0111161"))
        );
        assert!(items[2]["attr:coverurl"].as_str().is_some_and(|c| c.ends_with("/mages/no-slash.jpg")));
        assert_eq!(items[5]["description"], "");
        for case in ["cat-null", "added-ms", "seed-big", "imdb-text", "imdb-blank", "genres-text", "pid-text"] {
            assert_eq!(step(&doc, case, "search", Some(case))["status"], 429, "{case}");
        }
        for (case, n) in [("name-blank", 2), ("cat-missing", 2), ("keys-upper", 2), ("id-null", 3), ("size-neg", 3)] {
            assert_eq!(step(&doc, case, "search", Some(case))["items"].as_array().map(Vec::len), Some(n), "{case}");
        }
    }

    /// Failures: a 401 asked twice, its second answer read; redirects followed; every failure
    /// the generic ladder, 429 an hour without `Retry-After`.
    #[test]
    fn torrentsyndikat_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, status, asks) in [
            ("e401", 429, 2),
            ("e401-rows", 200, 2),
            ("e403", 429, 1),
            ("e500", 429, 3),
            ("redirect-page", 200, 2),
            ("redirect-login", 429, 2),
            ("error-200-rows", 200, 1),
            ("comment", 200, 1),
            ("trailing-comma", 200, 1),
            ("bom", 429, 1),
            ("html-json", 200, 1),
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!(
                (s["status"].as_u64(), s["upstream"].as_array().map(Vec::len)),
                (Some(status), Some(asks)),
                "{g}"
            );
        }
        let clock = golden(Phase::Clocked);
        for (g, backoff, asks) in [
            ("c-401", 60, 2),
            ("c-403", 60, 1),
            ("c-429", 3600, 1),
            ("c-429-after", 300, 1),
            ("c-503", 60, 3),
            ("c-error-200", 60, 1),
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
