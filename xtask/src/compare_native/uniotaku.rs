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
    use super::super::Phase;
    use super::super::dicmusic::tests::{asked, golden, items, statuses, step};

    const PASS: &str = "dredgr-pass-fake-0000-0015";

    const USER: &str = "dredgr-user";

    /// What the replay does not compare: Prowlarr's session (a search without the cookies follows
    /// its redirect to the login page, posts the form, not followed, and asks once more; a session
    /// the site ended is never renewed) and the row without a details link, which Prowlarr
    /// answers as a release titled by its group and linked to the site's address.
    #[test]
    fn uniotaku_facts_the_replay_skips() {
        let doc = golden(&super::TRACKER, Phase::Cases);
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
        assert_eq!(statuses(step(&doc, "login", "search", Some("second"))), [200]);
        let renewed = step(&doc, "login", "search", Some("renewed"));
        assert_eq!(asked(renewed), [s("%25Some%25Anime%25", 302), "GET /account-login.php?returnto=%2F 200".into()]);
        assert_eq!(statuses(step(&doc, "modes-b", "search", Some("tv-ep")))[0], 200);
        let none = &items(step(&doc, "details-none", "search", Some("details-none")))[0];
        assert_eq!(
            (none["title"].as_str(), none["guid"].as_str().map(|g| g.ends_with(":18100/"))),
            (Some(" [SubGrp]"), Some(true))
        );
    }
}
