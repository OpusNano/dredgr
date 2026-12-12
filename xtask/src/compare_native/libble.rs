//! Libble: the model of its site and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/Libble.cs` speaks it: a login by form, `POST <base>login.php`
//! with `username`, `password`, `code` (the 2FA code, sent blank), `keeplogged=1` and
//! `login=Login`, redirects followed; logged in when the page has `logout.php`, otherwise the
//! text of `#loginform > .warning` is the error. Every search is
//! `GET <base>torrents.php?action=advanced&order_by=time&order_way=desc[&artistname=..]
//! [&groupname=..][&recordlabel=..][&year=..][&taglist=..&tags_type=0][&searchstr=..]
//! [&filter_cat[n]=1][&page=n]`, answered with an HTML page; a page without `logout.php` means
//! the session ended (log in, ask once more). Rows: `table#torrent_table > tbody > tr.group`
//! (the album link `strong > a[href*="torrents.php?id="]`, artists `artist.php?id=`, the year
//! `[yyyy]` at the end of `td:nth-child(4) > strong`, `div.tags`, `.thumbnail`'s title, the
//! category icon `td.cats_col div.cat_icon` `cats_<name>`), then each
//! `tr.group_torrent.groupid_<id>` with the details and download links in its first cell and
//! files, date (`span[title]` `MMM dd yyyy, HH:mm`, or the time-ago text), size, snatches,
//! seeders, leechers in the next six. No account and no public page here: the markup beyond what
//! Prowlarr's parser reads is Gazelle's usual (assumed), and so are the login's answers (`302`
//! to `index.php` with the `session` cookie; pages without a session `302` to `login.php`).
//!
//! The credentials and cookies are fake; their dashes keep them from looking like secrets to the
//! pre-push check.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "libble",
    implementation: "Libble",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

#[cfg(test)]
mod tests {
    use super::super::Phase;
    use super::super::dicmusic::tests::{golden, statuses, step};

    /// What the replay does not compare: the statuses the site answered Prowlarr's requests with,
    /// the redirects of a search without a session and of a 429 with one
    /// (`libble-no-login-on-failure`).
    #[test]
    fn libble_statuses_as_observed() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        assert_eq!(statuses(step(&doc, "login", "search", Some("first"))), [302, 200, 302, 200, 200]);
        let clock = golden(&super::TRACKER, Phase::Clocked);
        assert_eq!(statuses(step(&clock, "c-429", "search", Some("limited"))), [429, 302, 200, 429]);
    }
}
