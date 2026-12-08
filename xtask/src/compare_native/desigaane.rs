//! DesiGaane: the model of its site and the case table, a tracker on the Gazelle base read by the
//! base's own `GazelleParser` (DICMusic's model and table, shared through [`Site`], as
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

use super::avistaz::search;
use super::dicmusic::{Site, clock, groups_full, site, table};
use super::greatposterwall::creds;
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "desigaane",
    implementation: "DesiGaane",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

/// DesiGaane's one category name in the rows (in two other cases too); no cookie setting.
const SITE: Site = Site {
    first: "Music",
    other_case: "music",
    named: ["Music", "MUSIC", "Music"],
    singles: ["Music"; 4],
    single_case: ("s-cat-case", "mUsIc"),
    cookie: false,
    cats,
};

fn groups() -> Vec<Group> {
    table(&SITE)
}

fn clocked() -> Vec<Group> {
    clock(&SITE)
}

/// The category searches: its one standard category, a subcategory of it, a parent with none of
/// its own, others, the custom ids (its own and one it lacks), mixes.
fn cats(s: &Site) -> Vec<Group> {
    let g = |name: &'static str, cases: [(&'static str, &'static str); 5]| Group {
        name,
        settings: creds(&[]),
        steps: [Step::Site { site: site(&groups_full(s)) }, Step::Add { force: false }]
            .into_iter()
            .chain(cases.map(|(case, cat)| search(case, &[("t", "search"), ("cat", cat)])))
            .collect(),
    };
    vec![
        g(
            "cats-a",
            [
                ("audio", "3000"),
                ("audio-sub", "3010"),
                ("pc", "4000"),
                ("movies", "2000"),
                ("part-mapped", "3000,5040"),
            ],
        ),
        g(
            "cats-b",
            [
                ("custom", "100001"),
                ("custom-unknown", "100002"),
                ("custom-mix", "100001,3000"),
                ("both", "3000,4000"),
                ("sub-mix", "3010,3040"),
            ],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::super::Phase;
    use super::super::dicmusic::tests::{
        Ask, common_asks, common_fails, common_rows, golden, item, items, one, step, upstream,
    };

    /// The last request of a search (after the login a first search costs), if any.
    fn asked(doc: &serde_json::Value, g: &str, case: &str) -> Vec<Ask> {
        upstream(step(doc, g, "search", Some(case))).last().into_iter().cloned().collect()
    }

    /// The requests as every site on the base ([`common_asks`]); Audio or the custom id asks
    /// `filter_cat[1]=1`, a subcategory or another category nothing.
    #[test]
    fn desigaane_asks_prowlarrs_requests() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        common_asks(&doc);
        let music = one("&filter_cat[1]=1");
        let want: Vec<(&str, &str, Vec<Ask>)> = vec![
            ("cats-a", "audio", music.clone()),
            ("cats-a", "audio-sub", vec![]),
            ("cats-a", "pc", vec![]),
            ("cats-a", "movies", vec![]),
            ("cats-a", "part-mapped", music.clone()),
            ("cats-b", "custom", music.clone()),
            ("cats-b", "custom-unknown", vec![]),
            ("cats-b", "custom-mix", music.clone()),
            ("cats-b", "both", music),
            ("cats-b", "sub-mix", vec![]),
        ];
        for (g, case, expected) in want {
            assert_eq!(asked(&doc, g, case), expected, "{g} {case}");
        }
    }

    /// Rows as every site on the base reads them ([`common_rows`]); Music by name in any case,
    /// none or containing "Select Category" its first (Music too): every row Audio and custom id
    /// `100001`; the requested categories kept.
    #[test]
    fn desigaane_reads_rows_as_observed() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        common_rows(&doc);
        let rss = step(&doc, "rows", "search", Some("rss"));
        for id in [9101, 9202, 9203, 9204, 9206, 9207, 9301, 9302, 9501, 9502, 9503, 9505, 9506, 9507] {
            assert_eq!(item(rss, id)["category"], "3000,100001", "{id}");
        }
        assert_eq!(item(step(&doc, "s-cat-case", "search", Some("s-cat-case")), 9501)["category"], "3000,100001");
        let all = items(rss).len();
        for (g, case) in [("cats-a", "audio"), ("cats-b", "custom"), ("cats-b", "both")] {
            assert_eq!(items(step(&doc, g, "search", Some(case))).len(), all, "{g} {case}");
        }
    }

    /// Failures as every site on the base ([`common_fails`]); the adds without a username and a
    /// password are refused unasked, `forceSave` too (BrokenStones' settings).
    #[test]
    fn desigaane_fails_as_observed() {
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
