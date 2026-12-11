//! NZBIndex: the model of its API and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/NzbIndex.cs` speaks it (read as data, custom-code rule): a
//! public Usenet search engine, no login, an optional API key. A search is `GET
//! <base>api/search?max=<limit>[&key=<key>][&q=<term>][&p=<page>]` (Accept JSON), answered with
//! `{"data": {"content": [..]}}`, each collection's `id`, `name` (a post's subject, the title the
//! first quoted part less a file extension), `posted` (Unix seconds), `size` and `fileCount`; an
//! error as `{"error": true, "errorMessage": ..}`. A release's file is `<base>api/download/<id>.nzb`,
//! fetched and checked as an NZB by Prowlarr. The site was not visited (no traffic to a live
//! indexer): the answer's fields beyond what Prowlarr's reader takes (`poster`, `groups`,
//! `complete`, `totalElements`) and the NZB's markup are assumed.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "nzbindex",
    implementation: "NzbIndex",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &["accept"],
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
            "the model changed: `cargo xt compare native nzbindex`"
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

    /// Every search one GET of `max`, the key, the cleaned term and the page; a category, a
    /// year, an id: nothing asked; a limit of 0 fails unasked.
    #[test]
    fn nzbindex_asks_as_prowlarr() {
        let doc = golden(Phase::Cases);
        for (g, kind, case, uri) in [
            ("modes-a", "add", None, "GET /api/search?max=100"),
            ("modes-a", "search", Some("q-dash"), "GET /api/search?max=100&q=Re-Zero+%27s+%27q%27"),
            ("modes-a", "search", Some("q-accent"), "GET /api/search?max=100&q=ea"),
            ("modes-tv", "search", Some("tv-daily"), "GET /api/search?max=100&q=Some+Show+2024.11.05"),
            ("keyed", "search", Some("keyword"), "GET /api/search?max=100&key=nzbindexkey0123&q=Frieren"),
            ("key-spaces", "search", Some("keyword"), "GET /api/search?max=100&key=nzbindexkey0123&q=Frieren"),
            ("paging", "search", Some("limit-offset"), "GET /api/search?max=50&q=thing&p=2"),
            ("paging", "search", Some("limit-big"), "GET /api/search?max=1000&q=thing"),
            ("paging", "search", Some("rss-offset"), "GET /api/search?max=100&p=2"),
        ] {
            assert_eq!(uris(step(&doc, g, kind, case)), [uri], "{g} {case:?}");
        }
        for (g, case) in [
            ("cats", "other"),
            ("cats", "tv-tv"),
            ("modes-c", "movie-year"),
            ("modes-tv", "tv-imdb"),
            ("paging-zero", "limit-zero"),
        ] {
            assert!(uris(step(&doc, g, "search", Some(case))).is_empty(), "{g} {case}: not asked");
        }
        assert_eq!(step(&doc, "paging-zero", "search", Some("limit-zero"))["status"], 429, "a limit of 0 fails");
        assert_eq!(uris(step(&doc, "e401", "search", Some("keyword"))).len(), 2, "a 401 asked twice");
    }

    /// Answers: the site's order, a limit never cut; Usenet releases; grabs sent to the site's
    /// file (301), never fetched; an API error refuses the add with its message.
    #[test]
    fn nzbindex_answers_as_observed() {
        let doc = golden(Phase::Cases);
        let stored = &step(&doc, "rows", "add", None)["stored"];
        assert_eq!(
            (
                stored["protocol"].as_str(),
                stored["supportsRedirect"].as_bool(),
                stored["capabilities"]["categories"].as_array().map(Vec::len)
            ),
            (Some("usenet"), Some(false), Some(0))
        );
        let rows = step(&doc, "rows", "search", Some("keyword"))["items"].as_array().cloned().unwrap_or_default();
        let ids: Vec<&str> =
            rows.iter().map(|i| i["guid"].as_str().unwrap_or("").rsplit('/').next().unwrap_or("")).collect();
        assert_eq!(
            ids,
            ["1001", "1002", "1003", "1005", "1006", "1007"],
            "the site's order, the unquoted one left out"
        );
        assert!(rows.iter().all(|i| i["enclosure"].as_str().is_some_and(|e| e.ends_with("type=application/x-nzb"))
            && i["category"] == "8000"));
        assert_eq!(
            step(&doc, "paging", "search", Some("limit"))["items"].as_array().map(Vec::len),
            Some(6),
            "a limit of 2 not cut"
        );
        for g in ["rows", "grab-html", "grab-404", "grab-500"] {
            let grab = step(&doc, g, "grab", None);
            assert_eq!((grab["status"].as_u64(), uris(grab).len()), (Some(301), 0), "{g}");
            assert!(grab["headers"].as_array().expect("headers").iter().any(|h| h[0] == "location" && h[1].as_str().is_some_and(|l| l.ends_with("/api/download/1001.nzb"))), "{g}");
        }
        let refused = step(&doc, "add-api-error", "add", None);
        assert!(refused["errors"].to_string().contains("NZBIndex API error: Invalid API key"), "{refused}");
        let clock = golden(Phase::Clocked);
        assert_eq!(step(&clock, "c-503", "search", Some("limited"))["upstream"].as_array().map(Vec::len), Some(3));
        assert_eq!(step(&clock, "c-429", "search", Some("limited"))["indexer_status"]["backoff_s"], 3600);
    }
}
