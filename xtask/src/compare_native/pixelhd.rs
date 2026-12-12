//! PiXELHD: the model of its pages and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/PixelHD.cs` speaks it (read as data, custom-code rule): no
//! login, the user's browser cookie and its user agent (settings) on every search, never a check
//! of being logged in; every search is `GET <base>torrents.php?order_by=time&order_way=desc`, an
//! IMDb id `imdbid=<tt..>` and the term `groupname=<term>` after it; movies and plain searches
//! only; pages read as UTF-8. Groups: every `div.browsePoster`, its name the text of the `strong`
//! holding the `View Torrent` link (` ]` made `]`), its IMDb id from the last part of its
//! `imdb.com/title/tt` link; its rows every `tr.group_torrent` holding a `torrents.php?id=` link
//! (the title, the details), the `torrents.php?action=download` link the file; cells by
//! position: the date (`span[class=time]`'s `title`, `MMM dd yyyy, HH:mm`, else the cell's text
//! as time ago) third, size fourth, snatches sixth, seeders and leechers seventh and eighth.
//! Every torrent is Movies and Movies/HD, free, ratio 1, 72 h. No account and no public page
//! here: the markup beyond what Prowlarr's parser reads is a Gazelle site's, assumed.
//!
//! The cookie and the passkeys are fake; their dashes keep them from looking like secrets to the
//! pre-push check.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "pixelhd",
    implementation: "PixelHD",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &["cookie", "user-agent"],
    preset: None,
    api_host: false,
};

#[cfg(test)]
mod tests {
    use super::super::Phase;
    use super::super::dicmusic::tests::{asked, golden, step};

    /// The status the site answered Prowlarr's request with, which the replay does not compare.
    #[test]
    fn pixelhd_golden_facts_the_replay_skips() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        assert_eq!(
            asked(step(&doc, "modes-a", "search", Some("rss"))),
            ["GET /torrents.php?order_by=time&order_way=desc 200"]
        );
    }
}
