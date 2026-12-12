//! AlphaRatio: the model of its site and the case table in its golden, a tracker on the Gazelle base read by the
//! base's own `GazelleParser` (its model and table built as DICMusic's). The protocol
//! as Prowlarr 2.7.0.5723's `AlphaRatio.cs` and `Indexers/Definitions/Gazelle/*.cs` speak it:
//! BrokenStones' in all but these. Its address `https://alpharatio.cc/`, no legacy ones. Its
//! settings are `GazelleSettings` (a username and a password, both required, the freeleech token
//! choice) and two checkboxes, `freeleechOnly` (`freetorrent=1`) and `excludeScene` (`scene=0`). It
//! pages (`page`, from the offset and the limit; pages of 50), its caps list TV searches with `q`,
//! `season` and `ep` and movie searches with `q`, and, where an IMDb id is asked, its generator
//! puts it in `taglist`, not `cataloguenumber` (the caps list none, so the recording shows whether
//! it is ever asked). Its 30 categories, several on one standard category, read by name in the rows
//! (`TvSD` the first). No account and no public API page here: Gazelle's usual answers are assumed,
//! as for DICMusic.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "alpharatio",
    implementation: "AlphaRatio",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

#[cfg(test)]
mod tests {
    use super::super::Phase;
    use super::super::dicmusic::tests::{common_fails, common_rows, golden, item, items, step};

    /// Rows as every site on the base reads them ([`common_rows`]); AlphaRatio's categories by
    /// name in any case, none or containing "Select Category" its first (TvSD), each its
    /// standard category and custom id; every row of a page, whatever the limit.
    #[test]
    fn alpharatio_reads_rows_as_observed() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        common_rows(&doc);
        let rss = step(&doc, "rows", "search", Some("rss"));
        let cats: Vec<(i64, &str)> = [9101, 9204, 9301, 9302, 9501, 9502, 9505, 9507]
            .iter()
            .map(|&id| (id, item(rss, id)["category"].as_str().unwrap_or("")))
            .collect();
        assert_eq!(
            cats,
            [
                (9101, "5030,100001"),
                (9204, "2040,100009"),
                (9301, "4050,100018"),
                (9302, "7000,100027"),
                (9501, "3050,100029"),
                (9502, "3030,100028"),
                (9505, "8000,100030"),
                (9507, "6000,100026")
            ]
        );
        assert_eq!(item(step(&doc, "s-cat-case", "search", Some("s-cat-case")), 9501)["category"], "2040,100009");
        for (g, case, n) in [
            ("cats-a", "tv-sd", 13),
            ("cats-a", "movies", 1),
            ("cats-b", "tv", 13),
            ("cats-c", "both", 3),
            ("ar-paging", "page-2", 80),
            ("paging", "limit-small", 80),
        ] {
            assert_eq!(items(step(&doc, g, "search", Some(case))).len(), n, "{g} {case}");
        }
    }

    /// Failures as every site on the base ([`common_fails`]); the adds without a username and a
    /// password are refused unasked, `forceSave` too (`GazelleSettings`).
    #[test]
    fn alpharatio_fails_as_observed() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        let clock = golden(&super::TRACKER, Phase::Clocked);
        common_fails(
            &doc,
            &clock,
            &["add-none", "add-user-only", "add-blank", "add-none-force"],
            &["login-500", "login-403", "login-429", "login-json", "login-banned"],
        );
    }
}
