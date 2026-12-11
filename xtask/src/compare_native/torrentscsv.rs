//! TorrentsCSV: the model of its API and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/TorrentsCSV.cs` speaks it (read as data, custom-code rule):
//! a public search engine over a torrent database, no login, no RSS. A search is `GET
//! <base>service/search?size=100&q=<term>` (a term of 3 characters at least; none: not asked),
//! answered with `{"torrents": [..]}`, each torrent's `infohash`, `name`, `size_bytes`,
//! `created_unix`, `seeders`, `leechers` and `completed`. The site was not visited (no traffic
//! to a live tracker): the answer's fields beyond what Prowlarr's reader takes (`rowid`,
//! `scraped_date`, `next`) are assumed.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "torrentscsv",
    implementation: "TorrentsCSV",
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
            "the model changed: `cargo xt compare native torrentscsv`"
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

    fn uris(s: &Value) -> Vec<String> {
        s["upstream"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|u| format!("{} {}", u["method"].as_str().unwrap_or(""), u["uri"].as_str().unwrap_or("")))
            .collect()
    }

    /// Every search one GET of the term cleaned (TV's episode added), 3 characters at least;
    /// none without a term, the test searching `test`; redirects followed.
    #[test]
    fn torrentscsv_asks_as_prowlarr() {
        let doc = golden(Phase::Cases);
        for (g, kind, case, uri) in [
            ("modes-a", "add", None, "GET /service/search?size=100&q=test"),
            ("modes-a", "search", Some("spaces"), "GET /service/search?size=100&q=lead++and+++trail"),
            ("modes-a", "search", Some("q-cjk-three"), "GET /service/search?size=100&q=%E6%97%A5%E6%9C%AC%E8%AA%9E"),
            ("modes-tv", "search", Some("tv-season-ep"), "GET /service/search?size=100&q=Some+Show+S02E05"),
            ("modes-tv", "search", Some("tv-short-q"), "GET /service/search?size=100&q=Ab+S01"),
            ("rows", "test", None, "GET /service/search?size=100&q=test"),
        ] {
            assert_eq!(uris(step(&doc, g, kind, case)), [uri], "{g} {case:?}");
        }
        for (g, case) in [
            ("modes-a", "rss"),
            ("modes-a", "q-two"),
            ("modes-a", "q-two-padded"),
            ("modes-a", "q-cjk-two"),
            ("modes-a", "q-emoji"),
            ("modes-a", "q-accent"),
            ("modes-tv", "tv-ep-no-q"),
            ("modes-c", "movie-year"),
            ("modes-c", "music"),
            ("cats", "movies"),
            ("paging", "offset"),
        ] {
            assert!(uris(step(&doc, g, "search", Some(case))).is_empty(), "{g} {case}: not asked");
        }
        assert_eq!(
            uris(step(&doc, "redirect-away", "search", Some("keyword"))),
            ["GET /service/search?size=100&q=Frieren", "GET /moved"]
        );
    }

    /// Answers: read whatever the content type, 5xx asked three times; no torrents list (`{}`,
    /// null) fails; a null torrent skipped, one Prowlarr cannot read fails the search; nameless
    /// torrents and a GUID twice dropped; newest first; no link Prowlarr's server serves.
    #[test]
    fn torrentscsv_answers_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, status, asked) in [
            ("e500", 429, 3),
            ("e204", 429, 1),
            ("text-plain", 200, 1),
            ("no-type", 200, 1),
            ("empty-object", 429, 1),
            ("torrents-null", 429, 1),
            ("torrent-null", 200, 1),
            ("torrent-number", 429, 1),
            ("trailing-comma", 200, 1),
            ("comment", 429, 1),
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), uris(s).len()), (Some(status), asked), "{g}");
        }
        for g in ["size-null", "created-null", "created-far", "created-before-one", "name-number"] {
            assert_eq!(step(&doc, g, "search", Some(g))["status"], 429, "{g}");
        }
        let items =
            |g: &str, c: &str| step(&doc, g, "search", Some(c))["items"].as_array().cloned().unwrap_or_default();
        assert_eq!((items("created-last", "created-last").len(), items("name-missing", "name-missing").len()), (3, 2));
        assert_eq!(items("shapes", "shapes").len(), 22, "27 torrents: no name thrice, a GUID twice twice");
        let rows = items("rows", "keyword");
        let dates: Vec<&str> = rows.iter().map(|i| i["pubDate"].as_str().unwrap_or("")).collect();
        assert_eq!(dates[0], "Sun, 17 Mar 2030 17:46:40 +0000", "newest first");
        assert!(
            rows[0]["comments"].as_str().is_some_and(|c| c.ends_with(":18100/search?q=Future Dated Thing")),
            "the name as written"
        );
        assert!(rows.iter().all(|i| i.get("attr:magneturl").is_none()), "no magnet");
        assert_eq!(step(&doc, "rows", "grab", None)["link"], "", "an empty link");
        let clock = golden(Phase::Clocked);
        assert_eq!(step(&clock, "c-503", "search", Some("limited"))["upstream"].as_array().map(Vec::len), Some(3));
    }
}
