//! Nebulance: the model of its API and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/Nebulance.cs` speaks it (read as data, custom-code rule):
//! no login; every search is `GET <base>api.php?action=search&age=%3E0[&tvmaze=..|&imdb=..]
//! [&release=..][&name=..][&season=..][&episode=..]&api_key=..&per_page=..[&page=..]`, the API
//! key in the query; the answer `{"total_results": n, "items": [..]}` read by System.Text.Json
//! (keys without case, trailing commas allowed), `{"error": {"message": ..}}` a failure. A
//! torrent's category is not the site's: Prowlarr guesses it from the release name
//! (`TvCategoryFromQualityParser`). Files at the torrent's `download` link, fetched as linked
//! (no cookie). No account and no public API page: the fields' kinds (numbers for counts, a list
//! of file names, a list of tags) and the refusal of a wrong key (`{"error": {"message": ..}}`
//! with 200) are assumed from Prowlarr's classes.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "nebulance",
    implementation: "Nebulance",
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

    /// What the replay does not compare: that the file is fetched with no header of the
    /// tracker's, and the back-off of each failure.
    #[test]
    fn nebulance_golden_facts_the_replay_skips() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        let grab = &step(&doc, "rows", "grab", None)["upstream"][0];
        assert_eq!(grab["headers"].as_array().map(Vec::len), Some(0));
        let clock = golden(&super::TRACKER, Phase::Clocked);
        backoffs(
            &clock,
            &[("c-401", 60), ("c-403", 60), ("c-429", 3600), ("c-429-after", 300), ("c-503", 60), ("c-error-200", 60)],
        );
    }
}
