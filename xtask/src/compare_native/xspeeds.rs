//! XSpeeds: the model of its pages and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/XSpeeds.cs` speaks it (read as data, custom-code rule): a
//! login by form, `GET <base>login.php` (the landing page, its cookies kept) then `POST
//! <base>takelogin.php` with `username` and `password`, redirects followed; logged in when the
//! page holds `logout.php`, otherwise the text of `.left_side table:nth-of-type(1)
//! tr:nth-of-type(2)` or `div.notification-body` is the error. Every search is `GET
//! <base>browse.php?category=<one site id or 0>&include_dead_torrents=yes&sort=added&order=desc`,
//! with `&do=search&keywords=<term>&search_type=t_name` for a term; a page without `logout.php`
//! means the session ended (log in, ask once more). Rows: `table#sortabletable > tbody >
//! tr:has(a[href*="details.php?id="])`: the category link in the first cell, the details link in
//! a `div` of the second (the icons' titles: `Free Torrent`, `Silver Torrent`, `x2 Torrent`), its
//! tooltip's second `div` the genre, its last `div` the date (`dd-MM-yyyy HH:mm`), the download
//! link, the size in the fifth cell, snatches, seeders and leechers in the sixth to eighth. No
//! account and no public page here: the markup beyond what Prowlarr's parser reads is assumed.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "xspeeds",
    implementation: "XSpeeds",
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

    /// Fake, as are the cookies; their dashes keep them from looking like secrets to the pre-push
    /// check.
    const PASS: &str = "dredgr-pass-fake-0000-0007";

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
            "the model changed: `cargo xt compare native xspeeds`"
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

    /// Prowlarr's session: a search without `logout.php`
    /// fetches the login page, posts the form with its cookies, follows the redirect and asks once
    /// more; one category or `0`; one request per search, no paging; a landing page answered 404
    /// fails the login.
    #[test]
    fn xspeeds_logs_in_as_observed() {
        let doc = golden(Phase::Cases);
        let s =
            |rest: &str| format!("GET /browse.php?category=0&include_dead_torrents=yes&sort=added&order=desc{rest}");
        assert_eq!(
            asked(step(&doc, "login", "search", Some("first"))),
            [
                format!("{} 200", s("")),
                "GET /login.php 200".into(),
                "POST /takelogin.php 302".into(),
                "GET /index.php 200".into(),
                format!("{} 200", s(""))
            ]
        );
        assert_eq!(
            asked(step(&doc, "login", "search", Some("second"))),
            [format!("{} 200", s("&do=search&keywords=Some+Film&search_type=t_name"))]
        );
        let post = &step(&doc, "login", "search", Some("first"))["upstream"][2];
        assert_eq!(post["body"].as_str(), Some(format!("username={USER}&password={PASS}").as_str()));
        assert!(
            post["headers"]
                .as_array()
                .expect("headers")
                .iter()
                .any(|h| h[0] == "cookie" && h[1].as_str().is_some_and(|c| c.starts_with("PHPSESSID=dredgr-landing")))
        );
        assert_eq!(asked(step(&doc, "paging", "search", Some("page-2"))), Vec::<String>::new());
        assert_eq!(
            asked(step(&doc, "cats-a", "search", Some("movies-dvd"))),
            ["GET /browse.php?category=10&include_dead_torrents=yes&sort=added&order=desc 200"]
        );
        assert_eq!(
            asked(step(&doc, "landing-404", "add", None)).last().map(String::as_str),
            Some("GET /login.php 404")
        );
    }

    /// What Prowlarr fails and what it answers empty or otherwise (the declared differences'
    /// evidence).
    #[test]
    fn xspeeds_failures_as_observed() {
        let doc = golden(Phase::Cases);
        let status = |g: &str, case: &str| step(&doc, g, "search", Some(case))["status"].as_u64();
        for (g, case, want) in [
            ("cat-none", "cat-none", 429),
            ("cat-no-query", "cat-no-query", 429),
            ("date-feb-30", "date-feb-30", 429),
            ("download-relative", "download-relative", 500),
            ("download-none", "download-none", 200),
            ("e403", "keyword", 200),
            ("e500", "keyword", 429),
            ("rows-no-logout", "keyword", 200),
        ] {
            assert_eq!(status(g, case), Some(want), "{g}");
        }
        for (g, case) in
            [("e403", "keyword"), ("logged-out", "keyword"), ("maintenance", "keyword"), ("redirect-login", "keyword")]
        {
            assert!(step(&doc, g, "search", Some(case))["items"].as_array().is_none_or(Vec::is_empty), "{g}");
        }
        let items = |g: &str, case: &str| step(&doc, g, "search", Some(case))["items"].as_array().map(Vec::len);
        assert_eq!(
            (
                items("download-none", "download-none"),
                items("row-twice", "row-twice"),
                items("rows-no-logout", "keyword")
            ),
            (Some(8), Some(8), Some(3))
        );
        assert_eq!(
            step(&doc, "cat-totm", "search", Some("cat-totm"))["items"][0]["category"].as_str(),
            Some("5000,100139,2000,100139")
        );
    }
}
