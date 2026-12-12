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
    use super::super::Phase;
    use super::super::dicmusic::tests::{asked, golden, statuses, step};

    const PASS: &str = "dredgr-pass-fake-0000-0012";

    const USER: &str = "dredgr-user";

    /// What the replay does not compare: the first search's requests as Prowlarr's session sends
    /// them (a search redirected, not followed, fetches the login page, posts the form with its
    /// cookie and no Referer, follows the redirect and asks once more), the status the site gave
    /// a category search, and three of Prowlarr's counts.
    #[test]
    fn revolutiontt_facts_the_replay_skips() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        let s = |rest: &str| format!("GET /browse.php?incldead=1&titleonly=1&search={rest}");
        let first = step(&doc, "login", "search", Some("first"));
        assert_eq!(
            asked(first),
            [
                format!("{} 302", s("")),
                "GET /login.php 200".into(),
                "POST /takelogin.php 302".into(),
                "GET /index.php 200".into(),
                format!("{} 200", s(""))
            ]
        );
        assert_eq!(asked(step(&doc, "login", "search", Some("second"))), [format!("{} 200", s("Some+Film"))]);
        let post = &first["upstream"][2];
        assert_eq!(post["body"].as_str(), Some(format!("username={USER}&password={PASS}").as_str()));
        let headers = post["headers"].as_array().expect("headers");
        assert!(
            headers
                .iter()
                .any(|h| h[0] == "cookie" && h[1].as_str().is_some_and(|c| c.starts_with("PHPSESSID=dredgr-landing")))
        );
        assert!(!headers.iter().any(|h| h[0] == "referer"));
        assert_eq!(statuses(step(&doc, "cats-a", "search", Some("tv-and-movies"))), [200]);
        let first_item =
            |g: &str, field: &str| step(&doc, g, "search", Some(g))["items"][0][field].as_str().map(str::to_string);
        assert_eq!(first_item("files-commas", "attr:files").as_deref(), Some("1"));
        assert_eq!(first_item("grabs-commas", "attr:grabs").as_deref(), Some("12"));
        assert!(first_item("details-rooted", "guid").is_some_and(|g| g.contains("//details.php")));
    }
}
