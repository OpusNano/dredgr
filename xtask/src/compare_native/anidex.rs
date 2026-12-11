//! Anidex: the model of its pages and the case table in its golden. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/Anidex.cs` speaks it: a public site, no login. A search is
//! `GET <base>?page=search&s=upload_timestamp&o=desc&group_id=0&q=<term>[&a=1][&id=<cats>]
//! [&lang_id=<langs>]`, answered with an HTML page whose `div#content table > tbody > tr` rows
//! hold the torrents: the first cell's `a` (its `href`'s `id` the category) and `img[title]`
//! (the language, added to the title), the third cell's `a` (the details page) and
//! `span[title]` (the full name), a `/dl/` link and a magnet, then size, the date (`td[title]`,
//! `yyyy-MM-dd HH:mm:ss UTC`), seeders, leechers and completed in cells 7 to 11. A grab fetches
//! the `/dl/` link. The site was not visited: the markup beyond what Prowlarr's parser reads is
//! assumed (a header row in `thead`, cells 2, 4, 5 and 6 as below).

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "anidex",
    implementation: "Anidex",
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
            "the model changed: `cargo xt compare native anidex`"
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

    /// The searches: the term trimmed, TV's episode added, categories only when not all, the
    /// settings' arguments in Prowlarr's order; no movie search; the `/dl/` link asked with one
    /// slash.
    #[test]
    fn anidex_asks_as_prowlarr() {
        let doc = golden(Phase::Cases);
        let s = "GET /?page=search&s=upload_timestamp&o=desc&group_id=0&q=";
        for (g, case, rest) in [
            ("modes-a", "spaces", "lead++and+++trail"),
            ("modes-b", "tv-season-ep", "Some+Show+S01E02"),
            ("modes-b", "tv-ep-only", "Some+Show"),
            ("cats-a", "books", "&id=6,7,8"),
            ("cats-b", "custom", "&id=3"),
            ("lang-many", "cats", "x+y&a=1&id=1,2,3,4,5,6&lang_id=30,2,1"),
        ] {
            assert_eq!(requests(step(&doc, g, "search", Some(case))), [format!("{s}{rest}")], "{g} {case}");
        }
        for (g, case) in [("modes-c", "movie-q"), ("modes-b", "tv-imdb"), ("cats-a", "movies"), ("paging", "offset")] {
            assert!(requests(step(&doc, g, "search", Some(case))).is_empty(), "{g} {case}: not asked");
        }
        assert_eq!(requests(step(&doc, "rows", "grab", None)), ["GET /dl/5101"]);
        let first = &step(&doc, "rows", "search", Some("rss"))["items"][0];
        assert_eq!(first["title"], "[SubGroup] Attack on Titan - 01 [1080p].mkv [English]");
        assert!(
            first["guid"].as_str().is_some_and(|g| g.ends_with("//torrent/5101")),
            "the base and the link as written"
        );
    }

    /// Answers: anything but 200 fails, 5xx asked three times; a row Prowlarr cannot read fails
    /// the search, one without a name or a mapped category is left out; a grab of the site's
    /// page for a magnet-only row fails and backs off.
    #[test]
    fn anidex_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, status, asked) in
            [("e204", 429, 1), ("e403-rows", 429, 1), ("e500", 429, 3), ("redirect-away", 200, 2), ("no-table", 200, 1)]
        {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), requests(s).len()), (Some(status), asked), "{g}");
        }
        for g in ["cat-none", "cat-no-query", "added-lower-utc", "seeders-big", "cells-ten", "header-in-tbody"] {
            assert_eq!(step(&doc, g, "search", Some(g))["status"], 429, "{g}");
        }
        for (g, n) in [
            ("cat-unknown", 2),
            ("title-empty-no-lang", 2),
            ("title-none", 3),
            ("links-none", 3),
            ("table-in-table", 3),
        ] {
            assert_eq!(items(step(&doc, g, "search", Some(g))), n, "{g}");
        }
        for (g, grab, after) in [("grab-404", 410, 200), ("grab-500", 500, 429), ("grab-magnet-only", 500, 429)] {
            assert_eq!(
                (
                    step(&doc, g, "grab", None)["status"].as_u64(),
                    step(&doc, g, "search", Some("after"))["status"].as_u64()
                ),
                (Some(grab), Some(after)),
                "{g}"
            );
        }
        assert_eq!(requests(step(&doc, "grab-magnet-only", "grab", None)), ["GET /"]);
        let clock = golden(Phase::Clocked);
        for (g, backoff) in [("c-403", 60), ("c-429", 3600), ("c-429-after", 300), ("c-503", 60), ("c-bad-row", 60)] {
            assert_eq!(step(&clock, g, "grab", None)["indexer_status"]["backoff_s"].as_i64(), Some(backoff), "{g}");
        }
    }
}
