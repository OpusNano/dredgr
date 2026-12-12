//! TorrentsCSV: the model of its API and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/TorrentsCSV.cs` speaks it (read as data, custom-code rule):
//! a public search engine over a torrent database, no login, no RSS. A search is `GET
//! <base>service/search?size=100&q=<term>` (a term of 3 characters at least; none: not asked),
//! answered with `{"torrents": [..]}`, each torrent's `infohash`, `name`, `size_bytes`,
//! `created_unix`, `seeders`, `leechers` and `completed`. The site was not visited (no traffic
//! to a live tracker): the answer's fields beyond what Prowlarr's reader takes (`rowid`,
//! `scraped_date`, `next`) are assumed.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "torrentscsv",
    implementation: "TorrentsCSV",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

#[cfg(test)]
mod tests {
    use super::super::Phase;
    use super::super::dicmusic::tests::{golden, step, upstream};

    /// What the replay does not compare: a term of an accented word asks nothing, and an answer
    /// with a torrent that is a number is asked once.
    #[test]
    fn torrentscsv_facts_the_replay_skips() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        assert!(upstream(step(&doc, "modes-a", "search", Some("q-accent"))).is_empty());
        assert_eq!(upstream(step(&doc, "torrent-number", "search", Some("keyword"))).len(), 1);
    }
}
