//! UniOtaku: the model of its pages and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/Uniotaku.cs` speaks it (read as data, custom-code rule): a
//! login by form, `POST <base>account-login.php` with `username`, `password` and `manter=1`, the
//! session the `uid` and `pass` cookies it sets; every search is `GET <base>torrents_.php?
//! categoria=<n|0>&grupo=0&status=<0|1>&ordenar=0&start=0&length=100&search[value]=<%term%>&
//! search[regex]=false`, answered with the site's DataTables JSON (`{"data": [[cell, ..], ..]}`,
//! each row 8 cells: the details link's HTML, the category's image, a cell not read, seeders,
//! leechers, snatches, the size, the group's link). A torrent's file is behind its details page
//! (`torrents-details.php?id=<n>`, the link `download.php?id=<n>&name=..`). No account and no
//! public page here: the cells' markup beyond what Prowlarr's parser reads, the login's redirect
//! and the logged-out answer (a redirect to the login page) are assumed.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "uniotaku",
    implementation: "Uniotaku",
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
    const PASS: &str = "dredgr-pass-fake-0000-0015";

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
            "the model changed: `cargo xt compare native uniotaku`"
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

    /// Prowlarr's session: a search without the cookies
    /// follows its redirect to the login page, posts the form (not followed) and asks once
    /// more; the session then kept, the add's not; a session the site ended is never renewed
    /// (EXPLAINED `uniotaku-session-ended`); a show's episode not sent.
    #[test]
    fn uniotaku_logs_in_as_observed() {
        let doc = golden(Phase::Cases);
        let s = |term: &str, status: u16| {
            format!(
                "GET /torrents_.php?categoria=0&grupo=0&status=0&ordenar=0&start=0&length=100&search[value]={term}&search[regex]=false {status}"
            )
        };
        let first = step(&doc, "login", "search", Some("first"));
        assert_eq!(
            asked(first),
            [
                s("", 302),
                "GET /account-login.php?returnto=%2F 200".into(),
                "POST /account-login.php 302".into(),
                s("", 200)
            ]
        );
        assert_eq!(
            first["upstream"][2]["body"].as_str(),
            Some(format!("username={USER}&password={PASS}&manter=1").as_str())
        );
        assert_eq!(asked(step(&doc, "login", "search", Some("second"))), [s("%25Some%25Anime%25", 200)]);
        let renewed = step(&doc, "login", "search", Some("renewed"));
        assert_eq!(
            (renewed["status"].as_u64(), asked(renewed)),
            (Some(429), vec![s("%25Some%25Anime%25", 302), "GET /account-login.php?returnto=%2F 200".into()])
        );
        assert_eq!(asked(step(&doc, "modes-b", "search", Some("tv-ep")))[0], s("%25Some%25Anime%25", 200));
        assert_eq!(step(&doc, "login-500-cookies", "add", None)["status"], 400);
    }

    /// What Prowlarr answers for rows dredgr leaves out (the declared differences' evidence): a
    /// row without a details link is a release titled by its group, linked to the site's
    /// address; a missing cell or an unreadable count fails the search; the details page's
    /// failure does not back the indexer off, the file's does.
    #[test]
    fn uniotaku_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let search = |g: &str| step(&doc, g, "search", Some(g));
        let none = &search("details-none")["items"][0];
        assert_eq!(
            (none["title"].as_str(), none["guid"].as_str().map(|g| g.ends_with(":18100/"))),
            (Some(" [SubGrp]"), Some(true))
        );
        for g in ["cells-seven", "seeders-text", "row-null"] {
            assert_eq!(search(g)["status"], 429, "{g}");
        }
        assert_eq!(step(&doc, "grab-details-404", "search", Some("after"))["status"], 200);
        assert_eq!(step(&doc, "grab-403", "search", Some("after"))["status"], 429);
    }
}
