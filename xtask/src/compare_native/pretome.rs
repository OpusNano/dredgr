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
    use super::super::Phase;
    use super::super::dicmusic::tests::{asked, golden, step};

    const PASS: &str = "dredgr-pass-fake-0000-0014";

    const PIN: &str = "dredgr-pin-fake-0014";

    const USER: &str = "dredgr-user";

    /// What the replay does not compare of Prowlarr's session: the first and the login
    /// request and the statuses of every request, the form's body (ISO-8859-1, `returnto`
    /// encoded twice), and the tags of a category search.
    #[test]
    fn pretome_golden_facts_the_replay_skips() {
        let doc = golden(&super::TRACKER, Phase::Cases);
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
    }
}
