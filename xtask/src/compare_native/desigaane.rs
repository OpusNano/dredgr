//! DesiGaane: the model of its site and the case table in its golden, a tracker on the Gazelle base read by the
//! base's own `GazelleParser` (its model and table built as DICMusic's, as
//! BrokenStones'). The protocol as Prowlarr 2.7.0.5723's `DesiGaane.cs` and
//! `Indexers/Definitions/Gazelle/*.cs` speak it: DICMusic's in all but these. Its address
//! `https://desigaane.rocks/`, no legacy ones. Its settings are `GazelleSettings`
//! (BrokenStones'): a username and a password, both required, and the freeleech token choice; no
//! `cookie` setting. Its caps are `new IndexerCapabilities()`: only `q` of a basic search, no
//! music search. One category, `1` Music (Audio 3000), asked as `filter_cat[1]=1`, read by name
//! in the rows (the fixture's rows carry it, in another case too, an unknown name, none, one
//! containing "Select Category"). No account and no public API page here: Gazelle's usual answers
//! are assumed, as for DICMusic.
//!
//! The credentials are GreatPosterWall's fakes.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "desigaane",
    implementation: "DesiGaane",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

#[cfg(test)]
mod tests {
    use super::super::Phase;
    use super::super::dicmusic::tests::{common_asks, common_fails, common_rows};
    use super::super::lookup::golden;

    #[test]
    fn desigaane_asks_prowlarrs_requests() {
        common_asks(&golden(&super::TRACKER, Phase::Cases));
    }

    #[test]
    fn desigaane_reads_rows_as_observed() {
        common_rows(&golden(&super::TRACKER, Phase::Cases));
    }

    #[test]
    fn desigaane_fails_as_observed() {
        common_fails(&golden(&super::TRACKER, Phase::Cases), &golden(&super::TRACKER, Phase::Clocked));
    }
}
