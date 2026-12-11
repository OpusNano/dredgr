//! HD-Torrents: the model of its pages and the case table in its golden. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/HDTorrents.cs` speaks it: a login by form, `POST <base>login.php` with
//! `uid` and `pwd`; logged in when the answer holds `If your browser doesn't have javascript
//! enabled` (any case), otherwise the text of `div > font[color="#FF0000"]` is the error. Every
//! search is `GET <base>torrents.php?[category[]=<id>&..]search=<imdb> <term>&active=0&options=0`,
//! answered with an HTML page; a page holding `Error:You're not authorized` means the session ended
//! (log in, ask once more). Rows: `table.mainblockcontenttt tr:has(td.mainblockcontent)` but the
//! first (the header), cells by position: the category link in the first, the details link (its
//! `onmouseover` the poster) and the genre `span` in the third, the download link in the fifth, the
//! date as the first element's attribute names in the seventh (`dd MMM yyyy HH:mm:ss`, the site's
//! markup broken), the size in the eighth, seeders, leechers and snatches counted from the end
//! (past an `Edit` cell, or four cells from `Edit` on). The user's rank in `table.navus` (VIP,
//! Uploader and the staff ranks: everything free). No account and no public page here: the markup
//! beyond what Prowlarr's parser reads is assumed (the Cardigann definition `hdtorrents.yml`'s
//! selectors where it has them).

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "hdtorrents",
    implementation: "HDTorrents",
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

    const PASS: &str = "dredgr-pass-fake-0000-0006";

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
            "the model changed: `cargo xt compare native hdtorrents`"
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

    /// Prowlarr's session (what dredgr's HD-Torrents is built on): a search turned away "not
    /// authorized" logs in with `uid` and `pwd` and asks once more; the login's redirect is not
    /// followed; one request per search, no paging.
    #[test]
    fn hdtorrents_logs_in_as_observed() {
        let doc = golden(Phase::Cases);
        let s = |q: &str| format!("GET /torrents.php?search={q}&active=0&options=0");
        assert_eq!(
            asked(step(&doc, "login", "search", Some("first"))),
            [format!("{} 200", s("")), "POST /login.php 200".into(), format!("{} 200", s(""))]
        );
        assert_eq!(asked(step(&doc, "login", "search", Some("second"))), [format!("{} 200", s("Some+Film"))]);
        let login =
            step(&doc, "login", "search", Some("first"))["upstream"][1]["body"].as_str().expect("the form").to_string();
        assert_eq!(login, format!("uid={USER}&pwd={PASS}"));
        assert_eq!(
            asked(step(&doc, "login-302", "add", None)),
            [format!("{} 200", s("")), "POST /login.php 302".into()]
        );
        assert_eq!(asked(step(&doc, "paging", "search", Some("page-2"))), Vec::<String>::new());
        assert_eq!(
            asked(step(&doc, "modes-a", "search", Some("q-dots"))),
            [format!("{} 200", s("Some%20Film%202020"))]
        );
    }

    /// What Prowlarr fails and what it answers empty (the declared differences' evidence).
    #[test]
    fn hdtorrents_failures_as_observed() {
        let doc = golden(Phase::Cases);
        let status = |g: &str, case: &str| step(&doc, g, "search", Some(case))["status"].as_u64();
        for (g, case, want) in [
            ("hover-none", "hover-none", 429),
            ("navus-one-cell", "navus-one-cell", 429),
            ("download-none", "download-none", 429),
            ("date-one-digit", "date-one-digit", 429),
            ("download-text", "download-text", 200),
            ("not-authorized", "keyword", 200),
            ("e403", "keyword", 200),
            ("e404", "keyword", 200),
            ("e500", "keyword", 429),
        ] {
            assert_eq!(status(g, case), Some(want), "{g}");
        }
        for (g, case) in [("not-authorized", "keyword"), ("maintenance", "keyword"), ("redirect-login", "keyword")] {
            assert!(step(&doc, g, "search", Some(case))["items"].as_array().is_none_or(Vec::is_empty), "{g}");
        }
        assert_eq!(
            step(&doc, "download-text", "search", Some("download-text"))["items"].as_array().map(Vec::len),
            Some(8)
        );
    }
}
