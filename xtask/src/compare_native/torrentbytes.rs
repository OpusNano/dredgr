//! TorrentBytes: the model of its pages and the case table in its golden. The protocol as
//! Prowlarr 2.7.0.5723's `Indexers/Definitions/TorrentBytes.cs` speaks it (read as data,
//! custom-code rule): a login by form, `POST <base>takelogin.php` with `username`, `password`,
//! `returnto=/` and `login=Log in!` (ISO-8859-1), redirects followed; logged in when the page holds
//! `my.php`, otherwise the text of `td.embedded` is the error. Every search is `GET
//! <base>browse.php?incldead=1&search=<term>&sc=1` (an IMDb id `search=<tt..>&sc=2`) and
//! `&c<site id>=1` for each site category asked; a page without `my.php` means the session ended
//! (log in, ask once more). Pages read as ISO-8859-1. Rows: `table > tbody:has(tr > td.colhead) >
//! tr:not(:has(td.colhead))`, cells by position: the category link (`browse.php?cat=<id>`), the
//! download link then the details link (its `title`, or its first child's text), files, comments,
//! the date (`yyyy-MM-ddHH:mm:ss` as its text runs together), time to live, size, snatches,
//! seeders and leechers; a green `[FL]` free leech. No account and no public page here: the
//! markup beyond what Prowlarr's parser reads is assumed.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "torrentbytes",
    implementation: "TorrentBytes",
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

    /// Fake, as are the session cookies; their dashes keep them from looking like secrets to the
    /// pre-push check.
    const PASS: &str = "dredgr-pass-fake-0000-0011";

    const USER: &str = "dredgr-user";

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
            "the model changed: `cargo xt compare native torrentbytes`"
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

    /// Prowlarr's session: a search without `my.php`
    /// posts the form, follows the redirect and asks once more; every site category as
    /// `c<id>=1`; one request per search, no paging.
    #[test]
    fn torrentbytes_logs_in_as_observed() {
        let doc = golden(Phase::Cases);
        let s = |rest: &str| format!("GET /browse.php?incldead=1&search={rest}");
        assert_eq!(
            asked(step(&doc, "login", "search", Some("first"))),
            [
                format!("{} 200", s("&sc=1")),
                "POST /takelogin.php 302".into(),
                "GET / 200".into(),
                format!("{} 200", s("&sc=1"))
            ]
        );
        assert_eq!(asked(step(&doc, "login", "search", Some("second"))), [format!("{} 200", s("Some+Film&sc=1"))]);
        let post = &step(&doc, "login", "search", Some("first"))["upstream"][1];
        assert_eq!(
            post["body"].as_str(),
            Some(format!("username={USER}&password={PASS}&returnto=%2F&login=Log+in!").as_str())
        );
        assert_eq!(asked(step(&doc, "paging", "search", Some("page-2"))), Vec::<String>::new());
        assert_eq!(asked(step(&doc, "cats-a", "search", Some("movies-uhd"))), [format!("{} 200", s("&sc=1&c49=1"))]);
    }

    /// What Prowlarr fails and what it answers empty or otherwise (the declared differences'
    /// evidence).
    #[test]
    fn torrentbytes_failures_as_observed() {
        let doc = golden(Phase::Cases);
        let items = |g: &str, case: &str| step(&doc, g, "search", Some(case))["items"].as_array().map_or(0, Vec::len);
        assert_eq!(
            (items("row-blank-middle", "row-blank-middle"), items("row-blank-first", "row-blank-first")),
            (2, 0)
        );
        for (g, case) in [("logged-out", "keyword"), ("maintenance", "keyword"), ("redirect-login", "keyword")] {
            assert_eq!(items(g, case), 0, "{g}");
        }
    }
}
