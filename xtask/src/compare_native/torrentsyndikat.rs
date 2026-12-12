//! TorrentSyndikat: the model of its API and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/TorrentSyndikat.cs` speaks it (read as data, custom-code
//! rule): no login; every search is one `GET <base>api_9djWe8Tb2NE3p6opyqnh/v1/browse.php?
//! apikey=..&limit=50&ponly=..[&release_type=..][&imdbId=..|&searchstring=..][&cats=..]`, the API
//! key in the query; the answer `{"rows": [..]}` read by Newtonsoft's `JObject`; a torrent's
//! details at `details.php?id=<id>`, its file at `download.php?id=<id>&apikey=<key>`. No account
//! and no public API page: the fields' kinds (numbers for ids and counts, `added` in Unix
//! seconds, lists of genres and tags) are assumed from Prowlarr's reads, and the refusal of a
//! wrong key (`{"error": ..}` without rows) is assumed.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "torrentsyndikat",
    implementation: "TorrentSyndikat",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

#[cfg(test)]
mod tests {
    use super::super::Phase;
    use super::super::dicmusic::tests::{golden, step};

    /// What the replay does not compare: an unknown release type is asked as written.
    #[test]
    fn torrentsyndikat_facts_the_replay_skips() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        let uri = step(&doc, "types-unknown", "search", Some("rss"))["upstream"][0]["uri"].as_str().expect("uri");
        assert!(uri.ends_with("&release_type=7"), "{uri}");
    }
}
