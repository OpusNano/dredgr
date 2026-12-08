//! BrokenStones: the model of its site and the case table, a tracker on the Gazelle base read by
//! the base's own `GazelleParser` (DICMusic's model and table, shared through [`Site`]). The
//! protocol as Prowlarr 2.7.0.5723's `BrokenStones.cs` and `Indexers/Definitions/Gazelle/*.cs`
//! speak it: DICMusic's in all but these. Its address `https://brokenstones.is/`, no legacy ones.
//! Its settings are `GazelleSettings` (SecretCinema's): a username and a password, both required,
//! and the freeleech token choice; no `cookie` setting, so DICMusic's cookie groups and blank
//! cookie add are not here. Its caps are `new IndexerCapabilities()`: only `q` of a basic search,
//! no music search (so music searches, like movie, TV and book ones, are modes its caps do not
//! list). Its eight categories, several on one standard category: `1` MacOS Apps and `2` MacOS
//! Games (PC/Mac 4030), `3` iOS Apps and `4` iOS Games (PC/Mobile-iOS 4060), `5` Graphics, `7`
//! Tutorials and `8` Other (Other 8000), `6` Audio (Audio 3000); asked as `filter_cat[n]=1`, read
//! by name in the rows (the fixture's rows carry these names, one in another case, an unknown one,
//! none, one containing "Select Category"). No account and no public API page here: Gazelle's usual
//! answers are assumed, as for DICMusic.
//!
//! The credentials are GreatPosterWall's fakes.

use super::avistaz::search;
use super::dicmusic::{Site, clock, groups_full, site, table};
use super::greatposterwall::creds;
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "brokenstones",
    implementation: "BrokenStones",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

const SITE: Site = Site {
    first: "MacOS Apps",
    other_case: "macos apps",
    named: ["MacOS Games", "iOS Apps", "iOS Games"],
    singles: ["Graphics", "Audio", "Tutorials", "Other"],
    single_case: ("s-cat-case", "ios games"),
    cookie: false,
    cats,
};

fn groups() -> Vec<Group> {
    table(&SITE)
}

fn clocked() -> Vec<Group> {
    clock(&SITE)
}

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
        g("cats-a", [("pc-mac", "4030"), ("ios", "4060"), ("other", "8000"), ("audio", "3000"), ("pc", "4000")]),
        g(
            "cats-b",
            [
                ("audio-sub", "3010"),
                ("pc-sub", "4050"),
                ("movies", "2000"),
                ("part-mapped", "3000,5040"),
                ("mix", "4060,8000"),
            ],
        ),
        g(
            "cats-c",
            [
                ("custom", "100001"),
                ("custom-5", "100005"),
                ("custom-mix", "100003,4030"),
                ("custom-unknown", "100009"),
                ("both", "3000,4000"),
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

    /// The requests as every site on the base ([`common_asks`]); a category asks
    /// `filter_cat[n]=1` for each of its sites mapped to it, in the sites' order (a parent its
    /// subcategories' too, a custom id its own site), nothing when none is.
    #[test]
    fn brokenstones_asks_prowlarrs_requests() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        common_asks(&doc);
        let cat = |ns: &[u8]| one(&ns.iter().map(|n| format!("&filter_cat[{n}]=1")).collect::<String>());
        let want: Vec<(&str, &str, Vec<Ask>)> = vec![
            ("cats-a", "pc-mac", cat(&[1, 2])),
            ("cats-a", "ios", cat(&[3, 4])),
            ("cats-a", "other", cat(&[5, 7, 8])),
            ("cats-a", "audio", cat(&[6])),
            ("cats-a", "pc", cat(&[1, 2, 3, 4])),
            ("cats-b", "audio-sub", vec![]),
            ("cats-b", "pc-sub", vec![]),
            ("cats-b", "movies", vec![]),
            ("cats-b", "part-mapped", cat(&[6])),
            ("cats-b", "mix", cat(&[3, 4, 5, 7, 8])),
            ("cats-c", "custom", cat(&[1])),
            ("cats-c", "custom-5", cat(&[5])),
            ("cats-c", "custom-mix", cat(&[1, 2, 3])),
            ("cats-c", "custom-unknown", vec![]),
            ("cats-c", "both", cat(&[1, 2, 3, 4, 6])),
        ];
        for (g, case, expected) in want {
            assert_eq!(asked(&doc, g, case), expected, "{g} {case}");
        }
    }

    /// Rows as every site on the base reads them ([`common_rows`]); BrokenStones' categories by
    /// name in any case, none or containing "Select Category" its first (MacOS Apps), each its
    /// standard category and custom id; the requested categories kept.
    #[test]
    fn brokenstones_reads_rows_as_observed() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        common_rows(&doc);
        let rss = step(&doc, "rows", "search", Some("rss"));
        let cats: Vec<(i64, &str)> =
            [9101, 9202, 9203, 9204, 9206, 9207, 9301, 9302, 9501, 9502, 9503, 9505, 9506, 9507]
                .iter()
                .map(|&id| (id, item(rss, id)["category"].as_str().unwrap_or("")))
                .collect();
        assert_eq!(
            cats,
            [
                (9101, "4030,100001"),
                (9202, "4030,100001"),
                (9203, "4030,100001"),
                (9204, "4030,100002"),
                (9206, "4030,100001"),
                (9207, "4030,100001"),
                (9301, "4060,100003"),
                (9302, "4060,100004"),
                (9501, "8000,100005"),
                (9502, "3000,100006"),
                (9503, "4030,100001"),
                (9505, "8000,100007"),
                (9506, "4030,100001"),
                (9507, "8000,100008"),
            ]
        );
        assert_eq!(item(step(&doc, "s-cat-case", "search", Some("s-cat-case")), 9501)["category"], "4060,100004");
        for (g, case, n) in [
            ("cats-a", "pc-mac", 14),
            ("cats-a", "ios", 2),
            ("cats-a", "other", 3),
            ("cats-a", "audio", 1),
            ("cats-a", "pc", 16),
            ("cats-b", "mix", 5),
            ("cats-c", "both", 17),
            ("cat-audio", "cat-audio", 6),
        ] {
            assert_eq!(items(step(&doc, g, "search", Some(case))).len(), n, "{g} {case}");
        }
    }

    /// Failures as every site on the base ([`common_fails`]); the adds without a username and a
    /// password are refused unasked, `forceSave` too (SecretCinema's settings).
    #[test]
    fn brokenstones_fails_as_observed() {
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
