//! Nebulance: the model of its API and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/Nebulance.cs` speaks it (read as data, custom-code rule):
//! no login; every search is `GET <base>api.php?action=search&age=%3E0[&tvmaze=..|&imdb=..]
//! [&release=..][&name=..][&season=..][&episode=..]&api_key=..&per_page=..[&page=..]`, the API
//! key in the query; the answer `{"total_results": n, "items": [..]}` read by System.Text.Json
//! (keys without case, trailing commas allowed), `{"error": {"message": ..}}` a failure. A
//! torrent's category is not the site's: Prowlarr guesses it from the release name
//! (`TvCategoryFromQualityParser`). Files at the torrent's `download` link, fetched as linked
//! (no cookie). No account and no public API page: the fields' kinds (numbers for counts, a list
//! of file names, a list of tags) and the refusal of a wrong key (`{"error": {"message": ..}}`
//! with 200) are assumed from Prowlarr's classes.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "nebulance",
    implementation: "Nebulance",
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

    /// Fake; its dashes keep it from looking like a secret to the pre-push check.
    const KEY: &str = "dredgr-apikey-fake-0000-0001";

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
            "the model changed: `cargo xt compare native nebulance`"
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

    /// Each request's query after `api.php?action=search&age=%3E0`, before `&api_key=<key>`.
    fn queries(s: &Value) -> Vec<String> {
        s["upstream"]
            .as_array()
            .expect("upstream")
            .iter()
            .map(|u| {
                assert_eq!(u["method"], "GET");
                let rest = u["uri"]
                    .as_str()
                    .and_then(|x| x.strip_prefix("/api.php?action=search&age=%3E0"))
                    .expect("the API's path");
                let (query, tail) = rest.split_once(&format!("&api_key={KEY}")).expect("the key");
                format!("{query}|{tail}")
            })
            .collect()
    }

    fn titles(s: &Value) -> Vec<String> {
        s["items"]
            .as_array()
            .map(|i| i.iter().map(|x| x["title"].as_str().unwrap_or("").to_string()).collect())
            .unwrap_or_default()
    }

    /// The queries: no categories; the TVmaze id before the IMDb id; a daily show's date as
    /// `release`, its term as `name`; a season without a term or id, a term of two characters,
    /// movies and ids the caps lack ask nothing; `per_page` the limit (100 without), `page` the
    /// offset over it.
    #[test]
    fn nebulance_asks_prowlarrs_queries() {
        let doc = golden(Phase::Cases);
        let want: &[(&str, &str, &[&str])] = &[
            ("modes-a", "rss", &["|&per_page=100"]),
            ("modes-a", "keyword", &["&release=Some+Show|&per_page=100"]),
            ("modes-a", "short", &[]),
            ("modes-a", "short-wide", &[]),
            ("modes-b", "movie-q", &[]),
            ("modes-b", "music", &[]),
            ("modes-c", "tv-season-ep", &["&release=Some+Show&season=1&episode=2|&per_page=100"]),
            ("modes-c", "tv-ep-text", &["&release=Some+Show&season=1|&per_page=100"]),
            ("modes-c", "tv-season-only", &[]),
            ("modes-d", "tv-daily", &["&release=2024.11.05&name=Some+Show|&per_page=100"]),
            ("modes-d", "tv-daily-imdb", &["&imdb=tt0320037&release=2024.11.05|&per_page=100"]),
            ("modes-d", "tv-daily-short", &[]),
            ("modes-e", "tv-tvmaze-imdb", &["&tvmaze=83&release=Some+Show|&per_page=100"]),
            ("modes-e", "tv-tvmaze-0", &["&imdb=tt0320037|&per_page=100"]),
            ("modes-e", "tv-tvdb", &[]),
            ("cats-a", "tv-hd", &["|&per_page=100"]),
            ("cats-b", "custom", &[]),
            ("paging", "limit-offset", &["&release=Some+Show|&per_page=20&page=2"]),
            ("paging", "offset-only", &["&release=Some+Show|&per_page=100"]),
            ("paging", "limit-0", &["&release=Some+Show|&per_page=0"]),
            ("paging", "offset-small", &["&release=Some+Show|&per_page=100&page=0"]),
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
        assert!(spaced.contains(&format!("&api_key=+{KEY}+&")), "the key as given: {spaced}");
        let grab = &step(&doc, "rows", "grab", None)["upstream"][0];
        assert_eq!(
            (grab["uri"].as_str(), grab["headers"].as_array().map(Vec::len)),
            (
                Some(
                    format!("/torrents.php?action=download&id=5101&authkey=dredgr-auth-fake&torrent_pass={KEY}")
                        .as_str()
                ),
                Some(0)
            ),
            "files fetched as linked, with no header of the tracker's"
        );
    }

    /// Rows: the site's order, no term filter; the category from the release name; requested
    /// categories filtered; a total of 0 is no releases; which values fail the search.
    #[test]
    fn nebulance_reads_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let rss = step(&doc, "rows", "search", Some("rss"));
        assert_eq!(titles(rss).len(), 18);
        let cats: Vec<&str> =
            rss["items"].as_array().expect("items").iter().map(|i| i["category"].as_str().unwrap_or("")).collect();
        assert_eq!(
            cats,
            [
                "5040", "5045", "5030", "5000", "5040", "5030", "5030", "5030", "5000", "5030", "5000", "5040", "5030",
                "5040", "5000", "5040", "5030", "5040"
            ]
        );
        assert_eq!(
            (rss["items"][0]["pubDate"].as_str(), rss["items"][1]["attr:minimumseedtime"].as_str()),
            (Some("Tue, 10 Nov 2026 13:34:56 +0100"), Some("432000"))
        );
        assert_eq!(titles(step(&doc, "filter", "search", Some("none"))).len(), 18);
        for (g, case, n) in [
            ("cats-a", "tv-hd", 6),
            ("cats-a", "tv-sd-uhd", 8),
            ("total-zero", "keyword", 0),
            ("total-more", "keyword", 1),
            ("trailing-comma", "keyword", 1),
            ("object", "keyword", 0),
        ] {
            assert_eq!(titles(step(&doc, g, "search", Some(case))).len(), n, "{g} {case}");
        }
        for case in
            ["rls-null", "cat-null", "files-null", "utc-null", "imdb-wide", "seed-float", "leech-big", "tags-text"]
        {
            assert_eq!(step(&doc, case, "search", Some(case))["status"], 429, "{case}");
        }
        assert_eq!(step(&doc, "download-relative", "search", Some("download-relative"))["status"], 500);
    }

    /// Failures: asked once (5xx three times); every failure the generic ladder, 429 an hour
    /// without `Retry-After`; the site's error object fails, a text in its place too.
    #[test]
    fn nebulance_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, asks) in [
            ("e401", 1),
            ("e500", 3),
            ("e503", 3),
            ("e404", 1),
            ("error-200", 1),
            ("error-200-text", 1),
            ("error-200-empty", 1),
            ("comment", 1),
            ("bom", 1),
            ("list", 1),
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), s["upstream"].as_array().map(Vec::len)), (Some(429), Some(asks)), "{g}");
        }
        for g in ["text-plain", "no-type", "error-200-null", "result-text"] {
            assert_eq!(step(&doc, g, "search", Some("keyword"))["status"], 200, "{g}");
        }
        let clock = golden(Phase::Clocked);
        for (g, backoff, asks) in [
            ("c-401", 60, 1),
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
