//! TorrentBytes: the model of its pages and the case table in its golden. The protocol as
//! Prowlarr 2.7.0.5723's `Indexers/Definitions/TorrentBytes.cs` speaks it (read as data,
//! custom-code rule): a login by form, `POST <base>takelogin.php` with `username`, `password`,
//! `returnto=/` and `login=Log in!` (ISO-8859-1), redirects followed; logged in when the page holds
//! `my.php`, otherwise the text of `td.embedded` is the error. Every search is `GET
//! <base>browse.php?incldead=1&search=<term>&sc=1` (an IMDb id `search=<tt..>&sc=2`) and
//! `&c<site id>=1` for each site category asked; a page without `my.php` means the session ended
//! (log in, ask once more). Pages read as ISO-8859-1. Rows: `table > tbody:has(tr > td.colhead) >
//! tr:not(:has(td.colhead))`, cells by position: the category link (`browse.php?cat=<id>`), the
//! download link then the details link (its `title`, or its first child's text), files, comments,
//! the date (`yyyy-MM-ddHH:mm:ss` as its text runs together), time to live, size, snatches,
//! seeders and leechers; a green `[FL]` free leech. No account and no public page here: the
//! markup beyond what Prowlarr's parser reads is assumed.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "torrentbytes",
    implementation: "TorrentBytes",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

#[cfg(test)]
mod tests {
    use super::super::Phase;
    use super::super::dicmusic::tests::{asked, golden, items, step};

    const PASS: &str = "dredgr-pass-fake-0000-0011";

    const USER: &str = "dredgr-user";

    /// What the replay does not compare: the first search's requests as Prowlarr's session sends
    /// them (a search without `my.php` posts the form, follows the redirect and asks once more),
    /// the form, and that a blank row in the middle of the table leaves two releases.
    #[test]
    fn torrentbytes_facts_the_replay_skips() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        let s = |rest: &str| format!("GET /browse.php?incldead=1&search={rest}");
        let first = step(&doc, "login", "search", Some("first"));
        assert_eq!(
            asked(first),
            [
                format!("{} 200", s("&sc=1")),
                "POST /takelogin.php 302".into(),
                "GET / 200".into(),
                format!("{} 200", s("&sc=1"))
            ]
        );
        assert_eq!(
            first["upstream"][1]["body"].as_str(),
            Some(format!("username={USER}&password={PASS}&returnto=%2F&login=Log+in!").as_str())
        );
        let blank = step(&doc, "row-blank-middle", "search", Some("row-blank-middle"));
        assert_eq!(items(blank).len(), 2);
    }
}
