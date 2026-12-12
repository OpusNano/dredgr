//! HD-Torrents: the model of its pages and the case table in its golden. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/HDTorrents.cs` speaks it: a login by form, `POST <base>login.php` with
//! `uid` and `pwd`; logged in when the answer holds `If your browser doesn't have javascript
//! enabled` (any case), otherwise the text of `div > font[color="#FF0000"]` is the error. Every
//! search is `GET <base>torrents.php?[category[]=<id>&..]search=<imdb> <term>&active=0&options=0`,
//! answered with an HTML page; a page holding `Error:You're not authorized` means the session ended
//! (log in, ask once more). Rows: `table.mainblockcontenttt tr:has(td.mainblockcontent)` but the
//! first (the header), cells by position: the category link in the first, the details link (its
//! `onmouseover` the poster) and the genre `span` in the third, the download link in the fifth, the
//! date as the first element's attribute names in the seventh (`dd MMM yyyy HH:mm:ss`, the site's
//! markup broken), the size in the eighth, seeders, leechers and snatches counted from the end
//! (past an `Edit` cell, or four cells from `Edit` on). The user's rank in `table.navus` (VIP,
//! Uploader and the staff ranks: everything free). No account and no public page here: the markup
//! beyond what Prowlarr's parser reads is assumed (the Cardigann definition `hdtorrents.yml`'s
//! selectors where it has them).

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "hdtorrents",
    implementation: "HDTorrents",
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
    /// the login's redirect not followed.
    #[test]
    fn hdtorrents_statuses_as_observed() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        assert_eq!(statuses(step(&doc, "login", "search", Some("first"))), [200, 200, 200]);
        assert_eq!(statuses(step(&doc, "login-302", "add", None)), [200, 302]);
    }
}
