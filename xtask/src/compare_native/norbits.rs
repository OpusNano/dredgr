//! NorBits: the model of its pages and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/NorBits.cs` speaks it (read as data, custom-code rule): a
//! login in three requests, `GET <base>` (its cookies kept), `GET <base>login.php` (the site's
//! checks want the visit) and `POST <base>takelogin.php` with `username`, `password`, `code` (the
//! 2FA code), `logout=no` and `returnto=/`, redirects followed; logged in when the form's answer
//! sets a `uid` cookie. Every search is `GET <base>browse.php?search=<term>&incldead=1&fullsearch=
//! <0|1>&scenerelease=0` (an IMDb id `imdbsearch=<tt..>` instead), `&FL=1` for free leech only,
//! `&main_cat[]=<id>` for each site category asked, the brackets as they are; a page without
//! `logout.php` means the session ended (log in, ask once more). Rows: `#torrentTable > tbody >
//! tr` but the first, cells by position: the category link (`browse.php?main_cat[]=<id>`), the
//! name cell (the details link's `title`, the download link, `span.genres`, an IMDb link, a
//! free-leech image's `title`), files, comments, the date (`yyyy-MM-ddHH:mm:ss` as its text runs
//! together), time to live, size, snatches (the cell's first node), seeders and leechers. No
//! account and no public page here: the markup beyond what Prowlarr's parser reads is assumed.
//!
//! The credentials, cookies and passkeys are fake; their dashes keep them from looking like
//! secrets to the pre-push check.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "norbits",
    implementation: "NorBits",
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
            "the model changed: `cargo xt compare native norbits`"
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

    /// Prowlarr's session (what dredgr's NorBits is built on): a search without `logout.php`
    /// fetches the home page and the login page, posts the form, follows its redirect and asks
    /// once more; the session is every cookie so far; a login whose answers set no `uid` fails.
    #[test]
    fn norbits_logs_in_as_observed() {
        let doc = golden(Phase::Cases);
        let s = "GET /browse.php?search=&incldead=1&fullsearch=0&scenerelease=0 200";
        assert_eq!(
            asked(step(&doc, "login", "search", Some("first"))),
            [s, "GET / 200", "GET /login.php 200", "POST /takelogin.php 302", "GET /index.php 200", s]
        );
        assert_eq!(asked(step(&doc, "login", "search", Some("second"))).len(), 1);
        let post = &step(&doc, "login", "search", Some("first"))["upstream"][3];
        assert_eq!(
            post["body"].as_str(),
            Some(format!("username={USER}&password={PASS}&code=&logout=no&returnto=%2F").as_str())
        );
        let kept =
            &doc["groups"].as_array().expect("groups").iter().find(|g| g["name"] == "login").expect("login")["steps"]
                .as_array()
                .expect("steps")
                .iter()
                .filter(|s| s["step"] == "stored")
                .nth(1)
                .expect("stored")["kept"]["status_cookies"];
        assert_eq!(
            kept.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()),
            Some(vec!["PHPSESSID".into(), "pass".into(), "uid".into()])
        );
        assert_eq!(step(&doc, "login-no-uid", "add", None)["status"], 400);
        assert_eq!(asked(step(&doc, "modes-b", "search", Some("tv-imdb-q-ep"))), Vec::<String>::new());
    }
}
