//! Knaben: the model of its API and the case table in its golden. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/Knaben.cs` speaks it: a public meta-search engine, no login. Every search
//! is `POST https://api.knaben.org/v1` whatever address the indexer is added at (the harness's
//! [`super::FIXED_API`]: the groups run one after another at that name), a JSON body
//! (`order_by`, `order_direction`, `from`, `size`, `hide_unsafe`, then `search_type`,
//! `search_field`, `query` for a term and `categories`), answered with `{"hits": [..]}`. The site
//! was not visited: the answer's fields beyond what Prowlarr's reader takes (`id`, `tracker`,
//! `category`, `total`) and the dates' form are assumed.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "knaben",
    implementation: "Knaben",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: true,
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
            "the model changed: `cargo xt compare native knaben`"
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

    fn requests(s: &Value) -> Vec<(String, String, Value)> {
        s["upstream"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|u| {
                (
                    u["method"].as_str().unwrap_or("").to_string(),
                    u["uri"].as_str().unwrap_or("").to_string(),
                    u["body"].as_str().and_then(|b| serde_json::from_str(b).ok()).unwrap_or(Value::Null),
                )
            })
            .collect()
    }

    /// Every search a POST to the fixed API: the term cleaned and trimmed with TV's episode,
    /// the site's categories for a parent's children and custom ones; a 302 followed with a
    /// GET, a 307 with the POST; no music, books, years, ids or pages past the first.
    #[test]
    fn knaben_asks_as_prowlarr() {
        let doc = golden(Phase::Cases);
        for (g, case, query) in [
            ("modes-a", "spaces", "lead  and   trail"),
            ("modes-tv", "tv-season-ep", "Some Show S02E05"),
            ("modes-tv", "tv-daily", "Some Show 2024.11.05"),
            ("modes-tv", "tv-season-only", "S03"),
        ] {
            let r = requests(step(&doc, g, "search", Some(case)));
            assert_eq!(
                (r.len(), r[0].0.as_str(), r[0].1.as_str(), r[0].2["query"].as_str()),
                (1, "POST", "/v1", Some(query)),
                "{g} {case}"
            );
        }
        let cats = |case: &str| requests(step(&doc, "cats", "search", Some(case)))[0].2["categories"].clone();
        assert_eq!(cats("console-ps3"), serde_json::json!([7_002_000, 7_003_000, 7_004_000]));
        assert_eq!(cats("custom"), serde_json::json!([2_002_000]));
        for (g, case) in [
            ("cats", "unknown"),
            ("modes-c", "movie-year"),
            ("modes-c", "music-artist"),
            ("modes-tv", "tv-imdb"),
            ("paging", "offset"),
        ] {
            assert!(requests(step(&doc, g, "search", Some(case))).is_empty(), "{g} {case}: not asked");
        }
        let follow = |g: &str| {
            requests(step(&doc, g, "search", Some("keyword")))
                .into_iter()
                .map(|(m, u, _)| format!("{m} {u}"))
                .collect::<Vec<_>>()
        };
        assert_eq!(follow("redirect-away"), ["POST /v1", "GET /moved"]);
        assert_eq!(follow("redirect-307"), ["POST /v1", "POST /moved"]);
    }

    /// Answers: anything but 200 with `application/json` (case kept) fails, 5xx asked three
    /// times; null, `{}` and null hits are none; trailing commas read, comments not; a hit
    /// Prowlarr cannot read fails the search; hits without seeders, title or a known category,
    /// and a GUID twice, dropped.
    #[test]
    fn knaben_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, status, asked) in [
            ("e500", 429, 3),
            ("e204", 429, 1),
            ("json-upper", 429, 1),
            ("json-charset", 200, 1),
            ("null-body", 200, 1),
            ("hits-null", 200, 1),
            ("trailing-comma", 200, 1),
            ("comment", 429, 1),
            ("hit-null", 429, 1),
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), requests(s).len()), (Some(status), asked), "{g}");
        }
        for g in ["seeders-null", "cats-null", "date-null", "date-z", "date-short-offset"] {
            assert_eq!(step(&doc, g, "search", Some(g))["status"], 429, "{g}");
        }
        for g in ["link-relative", "magnet-relative"] {
            assert_eq!(step(&doc, g, "search", Some(g))["status"], 500, "{g}: Prowlarr's API fails");
        }
        let n = |g: &str| step(&doc, g, "search", Some(g))["items"].as_array().map_or(0, Vec::len);
        assert_eq!((n("seeders-missing"), n("title-null"), n("date-day"), n("key-twice")), (2, 2, 3, 3));
        assert_eq!(
            step(&doc, "shapes", "search", None)["items"].as_array().map(Vec::len),
            Some(18),
            "23 hits: no seeders, no title, no category (twice), a GUID twice dropped"
        );
        let clock = golden(Phase::Clocked);
        assert_eq!(step(&clock, "c-503", "search", Some("limited"))["upstream"].as_array().map(Vec::len), Some(3));
    }
}
