//! BroadcasTheNet: the model of its API and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/BroadcastheNet/*.cs` speaks it, the answer's shape from the
//! recorded answer in Sonarr 3's test files
//! (`NzbDrone.Core.Test/Files/Indexers/BroadcastheNet/RecentFeed.json`): no login; every search
//! is a JSON-RPC 2.0 call `POST <base URL>` of `getTorrents` with the API key, a filter object,
//! the number of results and the offset as its `params`; the answer `{"id": "..", "result":
//! {"torrents": {"<id>": {..}}, "results": ".."}}`, numbers as texts. 401 is a refused key, 503
//! and a body saying "Call Limit Exceeded" the site's 150 calls an hour. A file is the torrent's
//! `DownloadURL` (the passkey in it), fetched as linked. No public API documentation could be
//! read without an account; a refused key's answer (here 401, or a JSON-RPC error) is assumed.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "btn",
    implementation: "BroadcastheNet",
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
            "the model changed: `cargo xt compare native btn`"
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

    /// Each call's filter and count and offset, as one line (`{"search":"x"} 100 0`).
    fn calls(s: &Value) -> Vec<String> {
        s["upstream"]
            .as_array()
            .expect("upstream")
            .iter()
            .map(|u| {
                assert_eq!((u["method"].as_str(), u["uri"].as_str()), (Some("POST"), Some("/")));
                assert_eq!(u["headers"], serde_json::json!([["content-type", "application/json"]]));
                let body: Value = serde_json::from_str(u["body"].as_str().expect("body")).expect("JSON body");
                assert_eq!(
                    (body["jsonrpc"].as_str(), body["method"].as_str(), body["id"].as_str().map(str::len)),
                    (Some("2.0"), Some("getTorrents"), Some(8))
                );
                format!("{} {} {}", body["params"][1], body["params"][2], body["params"][3])
            })
            .collect()
    }

    /// The calls: the term trimmed and its spaces `%`, nothing else changed; one id, TVDb's
    /// first, IMDb's as `tt` and seven digits; a season's packs then episodes; a daily show's
    /// date; an absolute number with an id, movie, music, book and a category the tracker lacks
    /// ask nothing; the count the limit (any, 100 for none or 0), the offset as given.
    #[test]
    fn btn_asks_prowlarrs_calls() {
        let doc = golden(Phase::Cases);
        let want: &[(&str, &str, &[&str])] = &[
            ("modes-a", "rss", &["{} 100 0"]),
            ("modes-a", "q-special", &[r#"{"search":"Café%&%co%+1%\"quoted\"%a’b–c%100%"} 100 0"#]),
            ("modes-a", "spaces", &[r#"{"search":"lead%%and%%%trail"} 100 0"#]),
            (
                "modes-b",
                "tv-season",
                &[
                    r#"{"category":"Season","name":"Season 1%","search":"Some%Show"} 100 0"#,
                    r#"{"category":"Episode","name":"S01E%","search":"Some%Show"} 100 0"#,
                ],
            ),
            ("modes-b", "tv-season-ep", &[r#"{"category":"Episode","name":"S01E%02%","search":"Some%Show"} 100 0"#]),
            ("modes-b", "tv-ep-100", &[r#"{"category":"Episode","name":"S03E100%","search":"Some%Show"} 100 0"#]),
            ("modes-b", "tv-season0-ep", &[r#"{"search":"Some%Show"} 100 0"#]),
            ("modes-c", "tv-daily", &[r#"{"category":"Episode","name":"2024.11.05%","search":"Some%Show"} 100 0"#]),
            ("modes-c", "tv-daily-bad", &[r#"{"search":"Some%Show"} 100 0"#]),
            ("modes-c", "tv-imdb-bare", &[r#"{"imdb":"tt0320037"} 100 0"#]),
            ("modes-c", "tv-rid", &[r#"{"search":"Some%Show","tvrage":"4055"} 100 0"#]),
            ("modes-d", "tv-ids", &[r#"{"tvdb":"71998"} 100 0"#]),
            ("modes-d", "tv-abs-id", &[]),
            ("modes-d", "movie", &[]),
            ("modes-d", "book", &[]),
            ("modes-cats", "rss-movies", &[]),
            ("paging", "limit-0", &[r#"{"search":"x"} 100 50"#]),
            ("paging", "limit-big", &[r#"{"search":"x"} 5000 0"#]),
        ];
        for (g, case, expected) in want {
            let s = step(&doc, g, "search", Some(case));
            assert_eq!(calls(s), expected.iter().map(|c| c.to_string()).collect::<Vec<_>>(), "{g} {case}");
            assert_eq!(s["status"], 200, "{g} {case}");
        }
        let spaced =
            step(&doc, "key-spaces", "search", Some("rss"))["upstream"][0]["body"].as_str().expect("body").to_string();
        assert!(spaced.contains("\"  dredgrkey  \""), "the key is sent as given: {spaced}");
    }

    /// Rows: the site's order; `internal` before the derived `freeleech`, `scene` after it; the
    /// resolution's category with its custom one, 5000 when unmapped; disc containers' codecs
    /// renamed; a torrent taken twice by a season's two calls kept once; a blank title dropped;
    /// which values fail the search.
    #[test]
    fn btn_reads_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let items = step(&doc, "rows", "search", Some("rss"))["items"].as_array().expect("items").clone();
        let ids: Vec<&str> = items.iter().map(|i| i["guid"].as_str().unwrap()).collect();
        assert_eq!(
            ids,
            ["1203", "1101", "1305", "1004", "1450", "1022", "1777", "1500", "1600", "1650", "1700"]
                .map(|n| format!("BTN-{n}"))
        );
        let tags: Vec<&str> = items.iter().map(|i| i["attr:tag"].as_str().unwrap_or("")).collect();
        assert_eq!(
            tags[..5],
            ["freeleech,scene", "internal,freeleech", "freeleech,scene", "internal,freeleech", "freeleech"]
        );
        assert_eq!(
            (items[4]["title"].as_str(), items[7]["title"].as_str(), items[8]["title"].as_str()),
            (
                Some("Some.Show.S02.2160p.UHD.BluRay.HEVC-GRP"),
                Some("Some.Show.S01.1080p.BluRay.AVC.AVC.REMUX"),
                Some("Backslash.Show.S01E01.720px264")
            )
        );
        assert_eq!((items[6]["category"].as_str(), items[0]["category"].as_str()), (Some("5000"), Some("5040,147970")));
        assert_eq!(step(&doc, "modes-b", "search", Some("tv-season"))["items"].as_array().map(Vec::len), Some(3));
        assert_eq!(
            step(&doc, "release-blank", "search", Some("release-blank"))["items"].as_array().map(Vec::len),
            Some(2)
        );
        for case in [
            "id-text",
            "size-text",
            "size-float",
            "snatched-text",
            "time-text",
            "tvdb-text",
            "origin-null",
            "container-null",
            "category-null",
            "release-null",
            "download-null",
            "missing",
            "key-text",
        ] {
            assert_eq!(step(&doc, case, "search", Some(case))["status"], 429, "{case}");
        }
        assert_eq!(step(&doc, "download-relative", "search", Some("download-relative"))["status"], 500);
    }

    /// Failures: 401 asked twice, 5xx three times; only HTML refused by its type; the call
    /// limit (in any answer, any case) an hour, a 429 by its `Retry-After` (else an hour), the
    /// rest the ladder's first rung; a grab asked once without headers, backing off unless the
    /// file is gone or a magnet.
    #[test]
    fn btn_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, asks) in [("e401", 2), ("e500", 3), ("e503", 3), ("e404", 1), ("html", 1)] {
            assert_eq!(
                (
                    step(&doc, g, "search", Some("keyword"))["status"].as_u64(),
                    step(&doc, g, "search", Some("keyword"))["upstream"].as_array().map(Vec::len)
                ),
                (Some(429), Some(asks)),
                "{g}"
            );
        }
        for g in ["charset", "text-plain", "results-number"] {
            assert_eq!(step(&doc, g, "search", Some("keyword"))["status"], 200, "{g}");
        }
        for (g, status, backs_off) in [
            ("grab-403", 500, true),
            ("grab-404", 410, false),
            ("grab-html", 500, true),
            ("grab-magnet", 301, false),
            ("grab-redirect", 200, false),
        ] {
            let grab = step(&doc, g, "grab", None);
            assert_eq!(grab["status"], status, "{g}");
            assert!(
                grab["upstream"]
                    .as_array()
                    .expect("upstream")
                    .iter()
                    .all(|u| u["headers"].as_array().is_some_and(Vec::is_empty)),
                "{g}"
            );
            assert_eq!(step(&doc, g, "search", Some("after"))["status"] == 429, backs_off, "{g}");
        }
        let clock = golden(Phase::Clocked);
        for (g, backoff, asks) in [
            ("c-503", 60, 3),
            ("c-503-after", 60, 3),
            ("c-call-limit", 3600, 1),
            ("c-429-after", 300, 1),
            ("c-401", 60, 2),
            ("c-500", 60, 3),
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
