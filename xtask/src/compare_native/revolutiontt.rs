//! RevolutionTT: the model of its pages and the case table in its golden. The protocol as
//! Prowlarr 2.7.0.5723's `Indexers/Definitions/RevolutionTT.cs` speaks it (read as data,
//! custom-code rule): a login by form, `GET <base>login.php` (its cookies kept) then `POST
//! <base>takelogin.php` with `username` and `password`, redirects followed; logged in when the
//! page holds `/logout.php`, otherwise "RevolutionTT authentication failed" (no reason read).
//! Every search is `GET <base>browse.php?incldead=1&titleonly=1&search=<term>` (an IMDb id
//! `titleonly=0&search=<tt..>`) and `&c<site id>=1` for each site category asked, its redirects
//! not followed: a redirect or a page without `/logout.php` means the session ended (log in, ask
//! once more). Rows: `#torrents-table > tbody > tr` after the first: the category link in
//! `.br_type`, the details link in `.br_right` (its `b` the title, a `[REQ] ` cut), the download
//! link in the fourth cell (none: a banner, passed over), the date in the sixth's `nobr`
//! (`yyyy-MM-ddHH:mm:ss` as its text runs together), the size before the seventh's first tag and
//! the files its link, snatches, seeders and leechers in the eighth to tenth, an IMDb link
//! anywhere. No account and no public page here: the markup beyond what Prowlarr's parser reads
//! is assumed.
//!
//! The credentials and cookies are fake; their dashes keep them from looking like secrets to the
//! pre-push check.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "revolutiontt",
    implementation: "RevolutionTT",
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

    const PASS: &str = "dredgr-pass-fake-0000-0012";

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
            "the model changed: `cargo xt compare native revolutiontt`"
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

    /// Prowlarr's session (what dredgr's RevolutionTT is built on): a search redirected (not
    /// followed) fetches the login page, posts the form with its cookie and no Referer, follows
    /// the redirect and asks once more; logged in on `/logout.php` only; a parent's children in
    /// the mapping's order; one request per search, no paging; TV with an IMDb id not asked.
    #[test]
    fn revolutiontt_logs_in_as_observed() {
        let doc = golden(Phase::Cases);
        let s = |rest: &str| format!("GET /browse.php?incldead=1&titleonly=1&search={rest}");
        assert_eq!(
            asked(step(&doc, "login", "search", Some("first"))),
            [
                format!("{} 302", s("")),
                "GET /login.php 200".into(),
                "POST /takelogin.php 302".into(),
                "GET /index.php 200".into(),
                format!("{} 200", s(""))
            ]
        );
        assert_eq!(asked(step(&doc, "login", "search", Some("second"))), [format!("{} 200", s("Some+Film"))]);
        let post = &step(&doc, "login", "search", Some("first"))["upstream"][2];
        assert_eq!(post["body"].as_str(), Some(format!("username={USER}&password={PASS}").as_str()));
        let headers = post["headers"].as_array().expect("headers");
        assert!(
            headers
                .iter()
                .any(|h| h[0] == "cookie" && h[1].as_str().is_some_and(|c| c.starts_with("PHPSESSID=dredgr-landing")))
        );
        assert!(!headers.iter().any(|h| h[0] == "referer"));
        assert_eq!(step(&doc, "login-logout-relative", "add", None)["status"], 400);
        assert_eq!(
            asked(step(&doc, "cats-a", "search", Some("tv-and-movies"))),
            [format!("{} 200", s("&c23=1&c10=1&c20=1&c12=1&c44=1&c11=1&c19=1&c43=1&c42=1&c45=1&c41=1&c7=1"))]
        );
        assert_eq!(
            asked(step(&doc, "modes-c", "search", Some("movie-imdb-q"))),
            ["GET /browse.php?incldead=1&titleonly=0&search=tt0111161 200"]
        );
        assert_eq!(asked(step(&doc, "modes-b", "search", Some("tv-imdb"))), Vec::<String>::new());
        assert_eq!(asked(step(&doc, "paging", "search", Some("page-2"))), Vec::<String>::new());
        assert_eq!(
            asked(step(&doc, "landing-404", "add", None)).last().map(String::as_str),
            Some("GET /login.php 404")
        );
    }

    /// What Prowlarr fails and what it answers empty or otherwise (the declared differences'
    /// evidence).
    #[test]
    fn revolutiontt_failures_as_observed() {
        let doc = golden(Phase::Cases);
        let status = |g: &str| step(&doc, g, "search", Some(g))["status"].as_u64();
        for (g, want) in [
            ("cat-none", 429),
            ("title-no-b", 429),
            ("banner-plain", 429),
            ("two-tables", 429),
            ("date-space", 429),
            ("banner", 200),
            ("download-none", 200),
        ] {
            assert_eq!(status(g), Some(want), "{g}");
        }
        for g in ["e403", "logged-out", "maintenance", "redirect-login"] {
            assert!(step(&doc, g, "search", Some("keyword"))["items"].as_array().is_none_or(Vec::is_empty), "{g}");
        }
        let items = |g: &str, case: &str| step(&doc, g, "search", Some(case))["items"].as_array().map(Vec::len);
        assert_eq!(
            (
                items("no-header", "no-header"),
                items("thead", "thead"),
                items("cat-rooted", "cat-rooted"),
                items("redirect-none", "keyword")
            ),
            (Some(7), Some(7), Some(7), Some(3))
        );
        let first =
            |g: &str, field: &str| step(&doc, g, "search", Some(g))["items"][0][field].as_str().map(str::to_string);
        assert_eq!(
            (
                first("files-commas", "attr:files"),
                first("grabs-commas", "attr:grabs"),
                first("details-rooted", "guid").map(|g| g.contains("//details.php"))
            ),
            (Some("1".into()), Some("12".into()), Some(true))
        );
    }
}
