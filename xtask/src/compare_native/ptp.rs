//! PassThePopcorn: the model of its site and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/PassThePopcorn/*.cs` speaks it (read as data, custom-code
//! rule): no login; every request carries the headers `ApiUser` and `ApiKey`; a search is `GET
//! torrents.php?action=advanced&json=noredirect&grouping=0&order_by=time&order_way=desc&
//! searchstr=..[&freetorrent=1][&scene=2][&filter_cat[n]=1][&page=n]` answering `{"TotalResults":
//! "..", "Page": "..", "Movies": [groups]}`, each group (a film) with its `Torrents`; numbers are
//! texts; a file is `torrents.php?action=download&id=<id>` with the same headers. 403 is the
//! site's query limit, 429 its request limit (or, with "We are not a TV indexer", a refused
//! search). No public API documentation could be read without an account; the bad key's answer
//! (here 401) is assumed.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "ptp",
    implementation: "PassThePopcorn",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

#[cfg(test)]
mod tests {
    use super::super::Phase;
    use super::super::dicmusic::tests::{backoffs, golden, step};

    /// What the replay does not compare: the key header on the first request of a grab that is
    /// redirected, and the back-off of each failure.
    #[test]
    fn ptp_golden_facts_the_replay_skips() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        let first = &step(&doc, "grab-redirect", "grab", None)["upstream"][0];
        assert!(first["headers"].as_array().expect("headers").iter().any(|h| h[0] == "apikey" && h[1] == "dredgrkey"));
        let clock = golden(&super::TRACKER, Phase::Clocked);
        backoffs(
            &clock,
            &[("c-403", 3600), ("c-429-after", 3600), ("c-429-bare", 3600), ("c-429-tv", 60), ("c-401", 60)],
        );
    }
}
