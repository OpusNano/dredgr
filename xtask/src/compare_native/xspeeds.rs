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
    use super::super::Phase;
    use super::super::dicmusic::tests::{asked, golden, statuses, step};

    const PASS: &str = "dredgr-pass-fake-0000-0007";

    const USER: &str = "dredgr-user";

    /// What the replay does not compare: the first search's requests as Prowlarr's session sends
    /// them (a search without `logout.php` fetches the login page, posts the form with its
    /// cookies, follows the redirect and asks once more), the form and its cookie, and the status
    /// the site gave the searches after it.
    #[test]
    fn xspeeds_facts_the_replay_skips() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        let s =
            |rest: &str| format!("GET /browse.php?category=0&include_dead_torrents=yes&sort=added&order=desc{rest}");
        let first = step(&doc, "login", "search", Some("first"));
        assert_eq!(
            asked(first),
            [
                format!("{} 200", s("")),
                "GET /login.php 200".into(),
                "POST /takelogin.php 302".into(),
                "GET /index.php 200".into(),
                format!("{} 200", s(""))
            ]
        );
        let post = &first["upstream"][2];
        assert_eq!(post["body"].as_str(), Some(format!("username={USER}&password={PASS}").as_str()));
        assert!(
            post["headers"]
                .as_array()
                .expect("headers")
                .iter()
                .any(|h| h[0] == "cookie" && h[1].as_str().is_some_and(|c| c.starts_with("PHPSESSID=dredgr-landing")))
        );
        assert_eq!(statuses(step(&doc, "login", "search", Some("second"))), [200]);
        assert_eq!(statuses(step(&doc, "cats-a", "search", Some("movies-dvd"))), [200]);
    }
}
