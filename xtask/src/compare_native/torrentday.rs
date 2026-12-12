//! TorrentDay: the model of its JSON search and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/TorrentDay.cs` speaks it (read as data, custom-code rule):
//! no login; the user's browser cookie (a setting) on every request; a search is
//! `GET <base>t.json?<cat>;<cat>..[;free];q=[<imdb>+]<term>`, answered with a JSON list of
//! torrents read as Newtonsoft's `dynamic` reads them (`name`, `t`, `c`, `size`, `files`,
//! `completed`, `seeders`, `leechers`, `ctime`, `imdb-id`, `download-multiplier`). A file is
//! `download.php/<t>/<t>.torrent`, fetched with the cookie. No account and no public page of the
//! site: the refusal of a stale cookie (a redirect to `login.php`, which Prowlarr's parser names)
//! and the fields Prowlarr does not read are assumed.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "torrentday",
    implementation: "TorrentDay",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &["cookie"],
    preset: None,
    api_host: false,
};

#[cfg(test)]
mod tests {
    use super::super::Phase;
    use super::super::dicmusic::tests::{backoffs, golden};

    /// The back-off a row Prowlarr cannot read leaves, which the replay does not compare.
    #[test]
    fn torrentday_facts_the_replay_skips() {
        backoffs(&golden(&super::TRACKER, Phase::Clocked), &[("c-row-bad", 60)]);
    }
}
