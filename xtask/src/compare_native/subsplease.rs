//! SubsPlease: the model of its API and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/SubsPlease.cs` speaks it (read as data, custom-code rule):
//! a public site, no login. A search is `GET <base>api/?tz=UTC&f=search&s=<term>` (the latest
//! releases: `f=latest`), answered with a JSON object keyed by release (`[]` or nothing when
//! there are none) whose values hold `show`, `episode`, `release_date`, `image_url`, `page` and
//! `downloads`, one `{res, magnet}` per resolution; each download is a release, its magnet the
//! only link. The site was not visited (no traffic to a live tracker): the values beyond what
//! Prowlarr's reader takes (`time`, `xdcc`) and the date's form are assumed.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "subsplease",
    implementation: "SubsPlease",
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
            "the model changed: `cargo xt compare native subsplease`"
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

    fn requests(s: &Value) -> Vec<String> {
        s["upstream"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|u| format!("{} {}", u["method"].as_str().unwrap_or(""), u["uri"].as_str().unwrap_or("")))
            .collect()
    }

    fn items(s: &Value) -> usize {
        s["items"].as_array().map_or(0, Vec::len)
    }

    /// The searches: `f=latest` without a term, else the cleaned term with `[SubsPlease]` and the
    /// first resolution taken out, TV's season from 2 and episode added; no music, books or ids.
    #[test]
    fn subsplease_asks_as_prowlarr() {
        let doc = golden(Phase::Cases);
        let s = "GET /api/?tz=UTC&f=search&s=";
        for (g, case, rest) in [
            ("modes-a", "q-group-plain", "Frieren+x"),
            ("modes-b", "q-res-twice", "Show++x++1080p"),
            ("modes-b", "q-res-wide", "Show+1"),
            ("modes-b", "q-res-only", ""),
            ("modes-tv", "tv-season", "Some+Show"),
            ("modes-tv", "tv-season-ep", "Some+Show+S2+05"),
            ("modes-tv2", "tv-daily", "Some+Show+S2024"),
            ("modes-tv2", "tv-res", "Some+Show++S2+01"),
        ] {
            assert_eq!(requests(step(&doc, g, "search", Some(case))), [format!("{s}{rest}")], "{g} {case}");
        }
        for (g, case) in [("modes-tv2", "tv-season-only"), ("modes-tv2", "tv-ep-no-q"), ("modes-c", "movie-rss")] {
            assert_eq!(requests(step(&doc, g, "search", Some(case))), ["GET /api/?tz=UTC&f=latest"], "{g} {case}");
        }
        for (g, case) in [
            ("modes-c", "music"),
            ("modes-c", "movie-year"),
            ("modes-tv2", "tv-imdb"),
            ("cats", "custom-1"),
            ("paging", "offset"),
        ] {
            assert!(requests(step(&doc, g, "search", Some(case))).is_empty(), "{g} {case}: not asked");
        }
        let first = &step(&doc, "rows", "search", Some("rss"))["items"][0];
        assert_eq!(first["title"], "[SubsPlease] Sousou no Frieren - 28 (480p)");
        assert!(first["guid"].as_str().is_some_and(|g| g.starts_with("magnet:?")), "the magnet is the GUID");
        assert_eq!(
            (items(step(&doc, "cats", "search", Some("movies"))), items(step(&doc, "cats", "search", Some("anime")))),
            (4, 11)
        );
    }

    /// Answers: anything but 200 fails, 5xx asked three times; nothing or `[]` exactly is no
    /// release, other non-objects fail; a value Prowlarr cannot read fails the search; a grab
    /// during a back-off is refused, magnet or not.
    #[test]
    fn subsplease_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, status, asked) in [
            ("e204", 429, 1),
            ("e403-json", 429, 1),
            ("e500", 429, 3),
            ("redirect-away", 200, 2),
            ("empty-array", 200, 1),
            ("array-newline", 429, 1),
            ("null-body", 429, 1),
            ("comment", 200, 1),
            ("bom", 200, 1),
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), requests(s).len()), (Some(status), asked), "{g}");
        }
        for g in ["episode-null", "downloads-null", "date-text", "date-rfc-wrong-day", "xdcc-object", "show-object"] {
            assert_eq!(step(&doc, g, "search", Some(g))["status"], 429, "{g}");
        }
        for g in ["date-null", "episode-empty", "magnet-null", "key-case", "show-bool"] {
            assert_eq!(step(&doc, g, "search", Some(g))["status"], 200, "{g}");
        }
        let clock = golden(Phase::Clocked);
        for g in ["c-403", "c-429", "c-503"] {
            assert_eq!(step(&clock, g, "grab", None)["status"], 429, "{g}: the magnet refused in the back-off");
        }
    }
}
