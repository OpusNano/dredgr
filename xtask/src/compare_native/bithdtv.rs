//! BitHDTV: the model of its pages and the case table in its golden. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/BitHDTV.cs` speaks it: no login, the user's browser cookie (a setting) on
//! every request, never a check of being logged in; every search is `GET
//! <base>torrents.php?cat=<one site id or 0>&search=<term>&options=0`, an IMDb id
//! `search=<tt..>&options=4` instead; pages read as ISO-8859-1. Rows: the element rows of
//! `table[align=center] + br + table > tbody` after the first, once every `#needseed` is removed;
//! cells by position: the category link (`cat`) in the second, the title link (its `title`, an
//! absolute details address) in the third, files, comments, the date (`yyyy-MM-ddHH:mm:ss` as its
//! text runs together), size, snatches, seeders and leechers; a `download.php` link anywhere in the
//! row; the row's `bgcolor` the volume factors. No account and no public page here: the markup
//! beyond what Prowlarr's parser reads is assumed.
//!
//! The cookie is fake.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "bithdtv",
    implementation: "BitHDTV",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &["cookie"],
    preset: None,
    api_host: false,
};

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::{Phase, digest};
    use crate::rig;

    const PASS: &str = "pass=dredgr-pass-fake-0000-0009";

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
            "the model changed: `cargo xt compare native bithdtv`"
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

    fn asked(s: &Value) -> Vec<String> {
        s["upstream"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|u| {
                format!("{} {} {}", u["method"].as_str().unwrap_or(""), u["uri"].as_str().unwrap_or(""), u["status"])
            })
            .collect()
    }

    /// Prowlarr's requests (what dredgr's BitHDTV is built on): the term's dots and spaces kept,
    /// an IMDb id instead of the term with `options=4`, one category or `0` (2050 asks its
    /// parent's `7` too), no paging; the cookie without a `Set-Cookie`'s attributes.
    #[test]
    fn bithdtv_asks_as_observed() {
        let doc = golden(Phase::Cases);
        let one = |g: &str, case: &str| asked(step(&doc, g, "search", Some(case)));
        assert_eq!(one("modes-a", "q-dots"), ["GET /torrents.php?cat=0&search=Some.Film.2020&options=0 200"]);
        assert_eq!(one("modes-c", "tv-imdb-q"), ["GET /torrents.php?cat=0&search=tt0320037&options=4 200"]);
        assert_eq!(one("cats-a", "movies-bluray"), ["GET /torrents.php?cat=0&search=&options=0 200"]);
        assert_eq!(one("cats-b", "lossless"), ["GET /torrents.php?cat=6&search=&options=0 200"]);
        assert_eq!(one("paging", "page-2"), Vec::<String>::new());
        let rss = &step(&doc, "cookie-attrs", "search", Some("rss"))["upstream"][0];
        assert!(
            rss["headers"]
                .as_array()
                .expect("headers")
                .iter()
                .any(|h| h[0] == "cookie" && h[1].as_str() == Some(format!("uid=4321; {PASS}").as_str()))
        );
    }

    /// What Prowlarr fails and what it answers empty (the declared differences' evidence).
    #[test]
    fn bithdtv_failures_as_observed() {
        let doc = golden(Phase::Cases);
        let status = |g: &str, case: &str| step(&doc, g, "search", Some(case))["status"].as_u64();
        for (g, want) in [
            ("details-relative", 429),
            ("download-none", 429),
            ("date-space", 429),
            ("row-spacer", 429),
            ("details-rooted", 200),
            ("align-upper", 200),
        ] {
            assert_eq!(status(g, g), Some(want), "{g}");
        }
        for (g, case) in [("logged-out", "keyword"), ("redirect-login", "keyword"), ("cookie-ended", "ended")] {
            assert_eq!(status(g, case), Some(200), "{g}");
            assert!(step(&doc, g, "search", Some(case))["items"].as_array().is_none_or(Vec::is_empty), "{g}");
        }
        assert_eq!(
            step(&doc, "details-rooted", "search", Some("details-rooted"))["items"][0]["guid"].as_str(),
            Some("file:///details.php%3Fid=1001&hit=1")
        );
        assert_eq!(step(&doc, "cookie-refused", "add", None)["status"].as_u64(), Some(400));
    }
}
