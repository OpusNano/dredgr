//! PreToMe: the model of its pages and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/PreToMe.cs` speaks it (read as data, custom-code rule): a
//! login by form, `GET <base>login.php` for its cookies, then `POST <base>takelogin.php` with
//! `username`, `password`, `login_pin`, `returnto` and `login`, redirects followed; logged in when
//! the page holds `logout.php`, otherwise the red text of `table.body_table` is the error. Every
//! search is `GET <base>browse.php?st=1&search=<term>` (an IMDb id: `search=<tt..>&sd=1`), then
//! `cat[]=<n>` per site category asked and, when fewer than 7 tags, `tags=<a,b>&tf=any|all`; a
//! redirect or a page without `logout.php` means the session ended (log in, ask once more).
//! Rows: `table > tbody > tr.browse`, cells by position: the category link
//! (`browse.php?cat[]=<n>&tags=<tag>`), the details link (`details.php?id=<n>`, the whole name
//! its `title`), the download link, files, comments, the age (`3 hours<br>ago`), time to live,
//! size, snatches, seeders, leechers. No account and no public page here: the markup beyond
//! what Prowlarr's parser reads is assumed.
//!
//! The credentials and cookies are fake; their dashes keep them from looking like secrets to the
//! pre-push check.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "pretome",
    implementation: "PreToMe",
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

    const PASS: &str = "dredgr-pass-fake-0000-0014";

    const PIN: &str = "dredgr-pin-fake-0014";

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
            "the model changed: `cargo xt compare native pretome`"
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

    /// Prowlarr's session (what dredgr's PreToMe is built on): a redirected search fetches the
    /// login page, posts the form (ISO-8859-1, `returnto` encoded twice), follows its redirect
    /// and asks once more; `cat[]` as it is, the tags while fewer than 7; no paging or TVDB.
    #[test]
    fn pretome_logs_in_as_observed() {
        let doc = golden(Phase::Cases);
        let s = |rest: &str, status: u16| format!("GET /browse.php?st=1&search={rest} {status}");
        let first = step(&doc, "login", "search", Some("first"));
        assert_eq!(
            asked(first),
            [
                s("&tags=&tf=all", 302),
                "GET /login.php 200".into(),
                "POST /takelogin.php 302".into(),
                "GET /index.php 200".into(),
                s("&tags=&tf=all", 200)
            ]
        );
        assert_eq!(asked(step(&doc, "login", "search", Some("second"))), [s("Some+Film&tags=&tf=all", 200)]);
        assert_eq!(
            first["upstream"][2]["body"].as_str(),
            Some(format!("username={USER}&password={PASS}&login_pin={PIN}&returnto=%252F&login=Login").as_str())
        );
        let escaped = &step(&doc, "creds-escape", "add", None)["upstream"][2]["body"];
        assert_eq!(
            escaped.as_str(),
            Some(
                "username=+a%26b%3Dc+d%2Be+&password=p%25w%26x%3Dy+%FC+%E9&login_pin=+12+34%265+&returnto=%252F&login=Login"
            )
        );
        assert_eq!(
            asked(step(&doc, "cats-b", "search", Some("tv-hd")))[0],
            s("&cat[]=7&tags=x264%2C720p%2CHDTV%2CBluRay%2C1080p%2Cx265&tf=any", 302)
        );
        assert_eq!(asked(step(&doc, "cats-a", "search", Some("movies-hd-sd"))), [s("&cat[]=19", 200)]);
        for (g, case) in [("paging", "page-2"), ("modes-b2", "tv-tvdb")] {
            assert_eq!(asked(step(&doc, g, "search", Some(case))), Vec::<String>::new(), "{case}");
        }
    }

    /// What Prowlarr fails and what it answers otherwise (the declared differences' evidence):
    /// a row without a details link fails the search; one without a download link is kept; a
    /// category it cannot match drops the row.
    #[test]
    fn pretome_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let items = |g: &str, case: &str| step(&doc, g, "search", Some(case))["items"].as_array().map_or(0, Vec::len);
        assert_eq!(step(&doc, "details-none", "search", Some("details-none"))["status"], 429);
        assert_eq!(
            (
                items("rows", "rss"),
                items("download-none", "download-none"),
                items("download-absolute", "download-absolute")
            ),
            (8, 8, 8)
        );
        assert_eq!(
            (
                items("cat-none", "cat-none"),
                items("cat-upper", "cat-upper"),
                items("cat-encoded", "cat-encoded"),
                items("cat-two-marks", "cat-two-marks")
            ),
            (7, 8, 7, 8)
        );
        for (g, case) in [("logged-out", "keyword"), ("redirect-login", "keyword"), ("e403", "keyword")] {
            assert_eq!(items(g, case), 0, "{g}");
        }
    }
}
