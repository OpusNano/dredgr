//! AlphaRatio: the model of its site and the case table, a tracker on the Gazelle base read by the
//! base's own `GazelleParser` (DICMusic's model and table, shared through [`Site`]). The protocol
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

use serde_json::json;

use super::avistaz::search;
use super::dicmusic::{Site, clock, few, groups_full, many, site, table};
use super::greatposterwall::creds;
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "alpharatio",
    implementation: "AlphaRatio",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

const SITE: Site = Site {
    first: "TvSD",
    other_case: "tvsd",
    named: ["MovieHD", "GamesPC", "eBook"],
    singles: ["Music", "AudioBook", "Misc", "0dayXXX"],
    single_case: ("s-cat-case", "moviehd"),
    cookie: false,
    cats,
};

fn groups() -> Vec<Group> {
    table(&SITE)
}

fn clocked() -> Vec<Group> {
    clock(&SITE)
}

/// The category searches (each standard category its sites share, parents, a subcategory of
/// none, custom ones `100000 + n`, mixes), then AlphaRatio's own groups: its two search
/// settings, its pages, its TV and movie searches.
fn cats(s: &Site) -> Vec<Group> {
    let g = |name: &'static str, cases: [(&'static str, &'static str); 5]| Group {
        name,
        settings: creds(&[]),
        steps: [Step::Site { site: site(&groups_full(s)) }, Step::Add { force: false }]
            .into_iter()
            .chain(cases.map(|(case, cat)| search(case, &[("t", "search"), ("cat", cat)])))
            .collect(),
    };
    let q = |case: &'static str| search(case, &[("t", "search"), ("q", "Some Album")]);
    let tv = |case: &'static str| search(case, &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1"), ("ep", "2")]);
    let with = |name: &'static str, extra: &[(&'static str, serde_json::Value)]| Group {
        name,
        settings: creds(extra),
        steps: vec![
            Step::Site { site: site(&groups_full(s)) },
            Step::Add { force: false },
            search("rss", &[("t", "search")]),
            q("keyword"),
            tv("tv"),
            search("movie", &[("t", "movie"), ("q", "Some Film")]),
            search("cat", &[("t", "search"), ("q", "Some Album"), ("cat", "5030")]),
            search("paged", &[("t", "search"), ("q", "Some Album"), ("limit", "50"), ("offset", "50")]),
        ],
    };
    vec![
        g("cats-a", [("tv-sd", "5030"), ("tv-hd", "5040"), ("movies", "2000"), ("xxx", "6000"), ("pc", "4000")]),
        g(
            "cats-b",
            [
                ("anime", "5070"),
                ("tv", "5000"),
                ("console", "1000"),
                ("sub-none", "2060"),
                ("part-mapped", "5030,5080"),
            ],
        ),
        g(
            "cats-c",
            [
                ("custom", "100001"),
                ("custom-30", "100030"),
                ("custom-mix", "100014,2040"),
                ("custom-unknown", "100031"),
                ("both", "3000,7000"),
            ],
        ),
        with("ar-free", &[("freeleechOnly", json!(true))]),
        with("ar-scene", &[("excludeScene", json!(true))]),
        with(
            "ar-both",
            &[("freeleechOnly", json!(true)), ("excludeScene", json!(true)), ("useFreeleechToken", json!(1))],
        ),
        Group {
            name: "ar-paging",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&many(s, 40)) },
                Step::Add { force: false },
                search("page-2", &[("t", "search"), ("q", "Many Album"), ("limit", "50"), ("offset", "50")]),
                search("page-odd", &[("t", "search"), ("q", "Many Album"), ("limit", "30"), ("offset", "45")]),
                search("offset-small", &[("t", "search"), ("q", "Many Album"), ("limit", "100"), ("offset", "10")]),
                search("limit-big", &[("t", "search"), ("q", "Many Album"), ("limit", "500"), ("offset", "100")]),
                search("limit-zero", &[("t", "search"), ("q", "Many Album"), ("limit", "0"), ("offset", "100")]),
                search("rss-paged", &[("t", "search"), ("limit", "50"), ("offset", "150")]),
                search("tv-paged", &[("t", "tvsearch"), ("q", "Many Show"), ("limit", "50"), ("offset", "100")]),
                search("cat-paged", &[("t", "search"), ("cat", "5030"), ("offset", "200")]),
            ],
        },
        Group {
            name: "ar-modes",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few(s)) },
                Step::Add { force: false },
                search("tv-season", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "1")]),
                search("tv-ep-only", &[("t", "tvsearch"), ("q", "Some Show"), ("ep", "2")]),
                search("tv-dots", &[("t", "tvsearch"), ("q", "Some.Show: Part 2!"), ("season", "10"), ("ep", "12")]),
                search("tv-daily", &[("t", "tvsearch"), ("q", "Some Show"), ("season", "2024"), ("ep", "11/10")]),
                search("tv-imdb-q", &[("t", "tvsearch"), ("q", "Some Show"), ("imdbid", "tt0111161"), ("season", "1")]),
                search("movie-imdb-q", &[("t", "movie"), ("q", "Some Film"), ("imdbid", "tt0111161")]),
                search("movie-dots", &[("t", "movie"), ("q", "Some.Film: Part 2!"), ("year", "2024")]),
                search("tv-cat", &[("t", "tvsearch"), ("q", "Some Show"), ("cat", "5040")]),
            ],
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::super::Phase;
    use super::super::dicmusic::tests::{Ask, common_fails, common_rows, golden, item, items, one, step, upstream};

    /// The last request of a search (after the login a first search costs), if any.
    fn asked(doc: &serde_json::Value, g: &str, case: &str) -> Vec<Ask> {
        upstream(step(doc, g, "search", Some(case))).last().into_iter().cloned().collect()
    }

    /// A category asks `filter_cat[n]=1` for each of its sites mapped to it, in the sites' order
    /// (a parent its subcategories' too, a custom id its own site), nothing when none is; then
    /// `freetorrent=1` and `scene=0` (its two settings) and `page`, the offset over the limit
    /// plus one when both are above 0 (none without a limit). TV searches ask the episode as
    /// every site on the base; an IMDb id or a movie's year (not in the caps) asks nothing.
    #[test]
    fn alpharatio_asks_prowlarrs_requests() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        let cat = |ns: &[u8], rest: &str| {
            one(&format!("{}{rest}", ns.iter().map(|n| format!("&filter_cat[{n}]=1")).collect::<String>()))
        };
        let mut want: Vec<(&str, &str, Vec<Ask>)> = vec![
            ("cats-a", "tv-sd", cat(&[1, 4, 5], "")),
            ("cats-a", "movies", cat(&[8, 9, 10, 11, 12, 13, 15], "")),
            ("cats-a", "xxx", cat(&[14, 26], "")),
            ("cats-a", "pc", cat(&[18, 22, 23, 24, 25], "")),
            ("cats-b", "tv", cat(&[1, 2, 3, 4, 5, 6, 7, 16, 17], "")),
            ("cats-b", "console", cat(&[19, 20, 21], "")),
            ("cats-b", "sub-none", vec![]),
            ("cats-b", "part-mapped", cat(&[1, 4, 5], "")),
            ("cats-c", "custom-30", cat(&[30], "")),
            ("cats-c", "custom-mix", cat(&[9, 12, 14], "")),
            ("cats-c", "custom-unknown", vec![]),
            ("cats-c", "both", cat(&[27, 28, 29], "")),
            ("ar-paging", "page-2", one("&searchstr=Many+Album&page=2")),
            ("ar-paging", "page-odd", one("&searchstr=Many+Album&page=2")),
            ("ar-paging", "offset-small", one("&searchstr=Many+Album&page=1")),
            ("ar-paging", "limit-big", one("&searchstr=Many+Album&page=1")),
            ("ar-paging", "limit-zero", one("&searchstr=Many+Album")),
            ("ar-paging", "rss-paged", one("&page=4")),
            ("ar-paging", "tv-paged", one("&searchstr=Many+Show&page=3")),
            ("ar-paging", "cat-paged", cat(&[1, 4, 5], "")),
            ("paging", "offset-only", one("&searchstr=Many+Album")),
            ("ar-modes", "tv-season", one("&searchstr=Some+Show+S01")),
            ("ar-modes", "tv-ep-only", one("&searchstr=Some+Show")),
            ("ar-modes", "tv-dots", one("&searchstr=Some+Show+Part+2+S10E12")),
            ("ar-modes", "tv-daily", one("&searchstr=Some+Show+2024+11+10")),
            ("ar-modes", "tv-imdb-q", vec![]),
            ("ar-modes", "movie-imdb-q", vec![]),
            ("ar-modes", "movie-dots", vec![]),
            ("modes-c", "tv-q", one("&searchstr=Some+Show+S01E02")),
            ("modes-c", "movie-q", one("&searchstr=Some+Film")),
        ];
        for (g, flags) in
            [("ar-free", "&freetorrent=1"), ("ar-scene", "&scene=0"), ("ar-both", "&freetorrent=1&scene=0")]
        {
            want.extend([
                (g, "rss", one(flags)),
                (g, "tv", one(&format!("&searchstr=Some+Show+S01E02{flags}"))),
                (
                    g,
                    "cat",
                    cat(&[], &format!("&searchstr=Some+Album&filter_cat[1]=1&filter_cat[4]=1&filter_cat[5]=1{flags}")),
                ),
                (g, "paged", one(&format!("&searchstr=Some+Album{flags}&page=2"))),
            ]);
        }
        for (g, case, expected) in want {
            assert_eq!(asked(&doc, g, case), expected, "{g} {case}");
        }
    }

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
