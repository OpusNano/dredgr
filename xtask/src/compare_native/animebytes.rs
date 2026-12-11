//! AnimeBytes: the model of its scrape API and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/AnimeBytes.cs` speaks it: no login; every search is `GET
//! <base>scrape.php?username=..&torrent_pass=..&sort=grouptime&
//! way=desc&type=anime|music&searchstr=..&limit=50|20[&year=..][&artistnames=..][&groupname=..]
//! [&<category>=1..][&freeleech=1][&hentai=0]`, answered with a JSON object (`Matches`, `Groups`,
//! `Error`) read by System.Text.Json; a release title is built from a group's names and a torrent's
//! properties, one release per title and, for a single file, one by its file name. Prowlarr keeps
//! each answer for 3 minutes (the same address is not asked again meanwhile), so every case below
//! that must reach the site asks an address of its own. A file is the torrent's `Link`, fetched as
//! linked. No account and no public API page: the refusal of a wrong passkey (`{"error": ..}`), the
//! fields Prowlarr does not read and the values' kinds (`Year` a text, as Prowlarr's reader allows)
//! are assumed.
//!
//! The passkey is fake.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "animebytes",
    implementation: "AnimeBytes",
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

    /// 32 characters, as Prowlarr's validator wants (32, 48 or 56).
    const PASSKEY: &str = "dredgr-passkey-fake-0000-0000-01";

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
            "the model changed: `cargo xt compare native animebytes`"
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

    /// Each request's query after the credentials and the fixed sort.
    fn queries(s: &Value) -> Vec<String> {
        let head = format!("/scrape.php?username=dredgruser&torrent_pass={PASSKEY}&sort=grouptime&way=desc&");
        s["upstream"]
            .as_array()
            .expect("upstream")
            .iter()
            .map(|u| {
                u["uri"].as_str().and_then(|x| x.strip_prefix(head.as_str())).expect("the scrape path").to_string()
            })
            .collect()
    }

    fn titles(s: &Value) -> Vec<String> {
        s["items"]
            .as_array()
            .map(|i| i.iter().map(|x| x["title"].as_str().unwrap_or("").to_string()).collect())
            .unwrap_or_default()
    }

    /// The queries: the term without a show's episode, a number or `The Movie` at its end; the
    /// limit by whether there is a term; categories as raw keys, a season search without the
    /// specials; a basic search's id dropped; an answer kept 3 minutes (the same address not
    /// asked again).
    #[test]
    fn animebytes_asks_prowlarrs_queries() {
        let doc = golden(Phase::Cases);
        let want: &[(&str, &str, &[&str])] = &[
            ("modes-a", "rss", &[]),
            ("modes-a", "keyword", &["type=anime&searchstr=Some+Film&limit=50"]),
            ("modes-a", "movie-imdb", &[]),
            (
                "modes-b",
                "music-artist",
                &["type=music&searchstr=&limit=20&artistnames=Some+Artist&groupname=Some+Album&year=2019"],
            ),
            ("modes-b", "book", &["type=anime&searchstr=Some+Book+Part&limit=50"]),
            ("modes-c", "tv-season-ep", &["type=anime&searchstr=Episode+Show&limit=50"]),
            ("modes-d", "tv-season-only", &["type=anime&searchstr=&limit=20&anime[tv_series]=1&anime[ona]=1"]),
            ("modes-d", "search-imdb", &["type=anime&searchstr=Search+Imdb&limit=50"]),
            ("terms-a", "sxx", &["type=anime&searchstr=Term+Show+S01&limit=50"]),
            ("terms-a", "dash", &["type=anime&searchstr=Term+Show+-&limit=50"]),
            ("terms-b", "only-number", &["type=anime&searchstr=86&limit=50"]),
            ("by-year", "tv", &["type=anime&searchstr=Year+Show&limit=50&year=2020"]),
            ("by-year", "music", &["type=music&searchstr=Year+Album&limit=50"]),
            ("kept", "again", &[]),
            ("kept", "other", &["type=anime&searchstr=Kept+Other&limit=50"]),
        ];
        for (g, case, expected) in want {
            let s = step(&doc, g, "search", Some(case));
            assert_eq!(queries(s), expected.iter().map(|c| c.to_string()).collect::<Vec<_>>(), "{g} {case}");
        }
    }

    /// Rows: titles from the group's names and the torrent's properties, newest first; the
    /// RSS trim (20, or more of the last day); which values fail the search.
    #[test]
    fn animebytes_reads_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let tv = step(&doc, "rows", "search", Some("tv"));
        let t = titles(tv);
        assert_eq!(
            t[..2],
            [
                "[SubsPlease] Some Show - 05 (720p) 2019.mkv",
                "[SubsPlease] Some Show 2019 - 05 [Web][MKV][h264][720p][AAC 2.0][Softsubs (SubsPlease)]"
            ]
        );
        assert!(
            t.contains(&"Some Game  [Mac][Archive]".to_string()),
            "a game's torrent without a platform keeps the last one's categories"
        );
        assert!(
            !t.iter().any(|x| x.contains("Special.mkv") || x.contains("Drama")),
            "specials and torrents without categories are dropped"
        );
        assert_eq!(
            tv["items"][0]["guid"].as_str().map(|g| g.rsplit("nh=").next()),
            Some(Some("270CE7409E4B01CBFA046523984A310A"))
        );
        for (g, case, n) in [
            ("rows", "rss", 20),
            ("rss-trim-old", "keyword", 35),
            ("rss-trim-old", "tv-season", 20),
            ("rss-trim-old", "music-year", 35),
            ("rss-trim-new", "rss", 25),
        ] {
            assert_eq!(titles(step(&doc, g, "search", Some(case))).len(), n, "{g} {case}");
        }
        for case in [
            "year-empty",
            "year-float",
            "synonyms-list",
            "torrents-null",
            "link-null",
            "link-relative",
            "property-null",
            "files-null",
            "files-name-null",
            "upload-iso",
            "edition-season-big",
        ] {
            assert_eq!(step(&doc, case, "search", Some(case))["status"], 429, "{case}");
        }
    }

    /// Failures: every one the generic ladder (one ask; 5xx three), 429 an hour, a refused
    /// passkey's `{"error": ..}` too; `Matches` 0 is no releases.
    #[test]
    fn animebytes_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, asks) in [
            ("e401", 1),
            ("e500", 3),
            ("e503", 3),
            ("error-200", 1),
            ("error-200-case", 1),
            ("json-upper", 1),
            ("bom", 1),
            ("groups-null", 1),
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), s["upstream"].as_array().map(Vec::len)), (Some(429), Some(asks)), "{g}");
        }
        for g in ["charset", "json-suffix", "matches-0", "error-200-blank", "keys-lower"] {
            assert_eq!(step(&doc, g, "search", Some("keyword"))["status"], 200, "{g}");
        }
        let clock = golden(Phase::Clocked);
        for (g, backoff, asks) in [
            ("c-refused", 60, 1),
            ("c-401", 60, 1),
            ("c-403", 60, 1),
            ("c-429", 3600, 1),
            ("c-429-after", 300, 1),
            ("c-503", 60, 3),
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
