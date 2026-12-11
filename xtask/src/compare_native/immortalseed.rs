//! ImmortalSeed: the model of its pages and the case table in its golden. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/ImmortalSeed.cs` speaks it: a login by form, `POST <base>takelogin.php`
//! with `username` and `password`, redirects followed; logged in when the page holds `logout.php`,
//! otherwise "ImmortalSeed Auth Failed". Every search is `GET
//! <base>browse.php?category=0&include_dead_torrents=yes&sort=added &order=desc`, a term adding
//! `do=search&keywords=<term>&search_type=t_name` (the term's runs of space to `.` and `_` one
//! space), the site categories asked `selectedcats2=<id>,<id>`; a page without `logout.php` means
//! the session ended (log in, ask once more). Rows: `table#sortabletable > tbody > tr` with a
//! details link, cells by position: the category link (`browse.php?category=<id>`), the name cell
//! (the details link in a `div`, the tooltip's first `div` the whole name and its second the
//! genres, the free leech images, the date in the last `div`, `yyyy-MM-dd hh:mm tt`), the download
//! link, comments, size, snatches, seeders and leechers; free leech, silver and x2 from images'
//! `title`. No account and no public page here: the markup beyond what Prowlarr's parser reads is
//! assumed.
//!
//! The credentials and cookies are fake.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "immortalseed",
    implementation: "ImmortalSeed",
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

    const PASS: &str = "dredgr-pass-fake-0000-0013";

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
            "the model changed: `cargo xt compare native immortalseed`"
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

    /// Prowlarr's session (what dredgr's ImmortalSeed is built on): a search without
    /// `logout.php` posts the form, follows its redirect and asks once more; the site categories
    /// in one `selectedcats2`, commas encoded; no paging, no IMDb or TVDB search.
    #[test]
    fn immortalseed_logs_in_as_observed() {
        let doc = golden(Phase::Cases);
        let s = |rest: &str| {
            format!("GET /browse.php?category=0&include_dead_torrents=yes&sort=added&order=desc{rest} 200")
        };
        assert_eq!(
            asked(step(&doc, "login", "search", Some("first"))),
            [s(""), "POST /takelogin.php 302".into(), "GET /index.php 200".into(), s("")]
        );
        assert_eq!(
            asked(step(&doc, "login", "search", Some("second"))),
            [s("&do=search&keywords=Some+Film&search_type=t_name")]
        );
        let post = &step(&doc, "login", "search", Some("first"))["upstream"][1];
        assert_eq!(post["body"].as_str(), Some(format!("username={USER}&password={PASS}").as_str()));
        assert_eq!(
            asked(step(&doc, "modes-b2", "search", Some("tv-date")))[0],
            s("&do=search&keywords=Some+Show+2026+11+28&search_type=t_name"),
            "a group's first search logs in again: Prowlarr keeps no session from the add"
        );
        assert_eq!(asked(step(&doc, "cats-a", "search", Some("movies-uhd"))), [s("&selectedcats2=59")]);
        for (g, case) in [("paging", "page-2"), ("modes-c", "movie-imdb"), ("modes-b2", "tv-tvdb")] {
            assert_eq!(asked(step(&doc, g, "search", Some(case))), Vec::<String>::new(), "{case}");
        }
    }

    /// What Prowlarr fails and what it answers otherwise (the declared differences' evidence):
    /// a relative download link fails the search; free leech only leaves the other rows out.
    #[test]
    fn immortalseed_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let items = |g: &str, case: &str| step(&doc, g, "search", Some(case))["items"].as_array().map_or(0, Vec::len);
        assert_eq!(step(&doc, "download-relative", "search", Some("download-relative"))["status"], 500);
        assert_eq!((items("rows", "rss"), items("freeleech", "rss")), (8, 2));
        assert_eq!((items("cat-unknown", "cat-unknown"), items("cat-upper", "cat-upper")), (7, 8));
        for (g, case) in [("logged-out", "keyword"), ("maintenance", "keyword"), ("redirect-login", "keyword")] {
            assert_eq!(items(g, case), 0, "{g}");
        }
    }
}
