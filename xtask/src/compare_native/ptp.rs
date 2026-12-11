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
    use serde_json::Value;

    use super::super::{Phase, digest};
    use crate::rig;

    fn golden(phase: Phase) -> Value {
        let path = rig::root().join(format!(
            "verify/golden/prowlarr-{}/native/{}.json",
            rig::pin("PROWLARR_VERSION"),
            phase.stem(&super::TRACKER)
        ));
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).expect("golden")).expect("JSON");
        assert_eq!(
            doc["digest"],
            digest(&super::TRACKER, phase).as_str(),
            "the model changed: `cargo xt compare native ptp`"
        );
        doc
    }

    fn step<'a>(doc: &'a Value, g: &str, kind: &str, case: Option<&str>) -> &'a Value {
        let group = doc["groups"]
            .as_array()
            .expect("groups")
            .iter()
            .find(|x| x["name"] == g)
            .unwrap_or_else(|| panic!("no group {g}"));
        group["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .find(|s| s["step"] == kind && case.is_none_or(|c| s["case"] == c))
            .unwrap_or_else(|| panic!("{g} {kind} {case:?}"))
    }

    fn asked(s: &Value) -> Vec<String> {
        let fixed = "/torrents.php?action=advanced&json=noredirect&grouping=0&order_by=time&order_way=desc&";
        s["upstream"]
            .as_array()
            .expect("upstream")
            .iter()
            .filter_map(|u| u["uri"].as_str()?.strip_prefix(fixed).map(str::to_string))
            .collect()
    }

    /// The query: the term trimmed, the IMDb id before it (`tt` and seven digits), a TV search
    /// with its episode though TV search is not offered; music, book, TMDb ids, a year, a genre
    /// and categories the tracker lacks (2040 too) ask nothing; categories only without a term;
    /// the page `offset / limit + 1` when both are above 0; `freetorrent=1`, `scene=2`.
    #[test]
    fn ptp_asks_prowlarrs_query() {
        let doc = golden(Phase::Cases);
        let want: &[(&str, &str, Option<&str>)] = &[
            ("modes-a", "spaces", Some("searchstr=lead++and+++trail")),
            ("modes-a", "q-special", Some("searchstr=Caf%C3%A9++co+%2B1+quoted+a%27b-c")),
            ("modes-a", "movie-imdb-bare", Some("searchstr=tt0468492")),
            ("modes-a", "movie-imdb-q", Some("searchstr=tt0468492")),
            ("modes-a", "movie-tmdb", None),
            ("modes-a", "movie-year", None),
            ("modes-a", "movie-genre", None),
            ("modes-b", "tv-q-season-ep", Some("searchstr=Some+Show+S01E02")),
            ("modes-b", "tv-imdb", None),
            ("modes-b", "music", None),
            ("modes-b", "book", None),
            ("modes-cats", "rss-movies-hd", None),
            ("modes-cats", "rss-custom-two", Some("searchstr=&filter_cat[1]=1&filter_cat[3]=1")),
            ("modes-cats", "keyword-custom", Some("searchstr=x")),
            ("paging", "limit-offset", Some("searchstr=x&page=3")),
            ("paging", "offset-only", Some("searchstr=x")),
            ("paging", "limit-big", Some("searchstr=x&page=2")),
            ("paging", "limit-0", Some("searchstr=x")),
            ("both", "rss-cat", Some("searchstr=&freetorrent=1&scene=2&filter_cat[1]=1")),
        ];
        for (g, case, query) in want {
            let s = step(&doc, g, "search", Some(case));
            assert_eq!(asked(s), query.iter().map(|q| q.to_string()).collect::<Vec<_>>(), "{g} {case}");
            assert_eq!(s["status"], 200, "{g} {case}");
        }
    }

    /// Rows: the site's order; a film's category none of the tracker's drops its torrents; the
    /// tags `golden`, `approved`, then the factors', then `scene`; a wrong JSON kind anywhere or a
    /// value that cannot be read fails the search (429: backed off), a null or blank title or
    /// category drops the torrent.
    #[test]
    fn ptp_reads_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let items = step(&doc, "rows", "search", Some("rss"))["items"].as_array().expect("items").clone();
        let ids: Vec<&str> = items.iter().map(|i| i["guid"].as_str().unwrap()).collect();
        assert_eq!(
            ids,
            ["101", "102", "103", "104", "105", "106", "107", "109", "110", "111", "112"]
                .map(|n| format!("PassThePopcorn-{n}"))
        );
        let tags: Vec<&str> = items.iter().map(|i| i["attr:tag"].as_str().unwrap_or("")).collect();
        assert_eq!(
            tags[6..9],
            ["golden,freeleech,scene", "golden,approved,freeleech,neutralleech", "approved,halfleech,scene"]
        );
        for case in [
            "year-null",
            "year-number",
            "imdb-tt",
            "group-null",
            "size-text",
            "seeders-null",
            "upload-zone",
            "scene-null",
            "torrents-null",
            "tags-text",
        ] {
            assert_eq!(step(&doc, case, "search", Some(case))["status"], 429, "{case}");
        }
        for (case, n) in [("category-null", 2), ("release-null", 3), ("release-blank", 3)] {
            assert_eq!(step(&doc, case, "search", Some(case))["items"].as_array().map(Vec::len), Some(n), "{case}");
        }
    }

    /// Failures: 401 asked twice; the content type must be exactly JSON (`charset`: declared,
    /// dredgr reads it); 403 and 429 back off an hour whatever `Retry-After` says, the "not a
    /// TV indexer" 429 and a refused key the ladder's first rung; a grab carries the key, is
    /// asked once, backs off unless the file is gone (404: 410) or a magnet.
    #[test]
    fn ptp_fails_as_observed() {
        let doc = golden(Phase::Cases);
        assert_eq!(asked(step(&doc, "e401", "search", Some("keyword"))).len(), 2);
        assert_eq!(step(&doc, "charset", "search", Some("keyword"))["status"], 429);
        for (g, status, backs_off) in [
            ("grab-401", 500, true),
            ("grab-403", 500, true),
            ("grab-404", 410, false),
            ("grab-html", 500, true),
            ("grab-bad", 500, true),
            ("grab-magnet", 301, false),
            ("grab-redirect", 200, false),
        ] {
            let grab = step(&doc, g, "grab", None);
            assert_eq!(grab["status"], status, "{g}");
            assert!(
                grab["upstream"].as_array().expect("upstream").iter().all(|u| u["headers"]
                    .as_array()
                    .expect("headers")
                    .iter()
                    .any(|kv| kv[0] == "apikey" && kv[1] == "dredgrkey")),
                "{g}"
            );
            assert_eq!(step(&doc, g, "search", Some("after"))["status"] == 429, backs_off, "{g}");
        }
        let clock = golden(Phase::Clocked);
        for (g, backoff, asks) in [
            ("c-403", 3600, 1),
            ("c-429-after", 3600, 1),
            ("c-429-bare", 3600, 1),
            ("c-429-tv", 60, 1),
            ("c-401", 60, 2),
        ] {
            let s = step(&clock, g, "search", Some("limited"));
            assert_eq!(
                (s["indexer_status"]["backoff_s"].as_i64(), s["upstream"].as_array().map(Vec::len)),
                (Some(backoff), Some(asks)),
                "{g}"
            );
        }
    }
}
