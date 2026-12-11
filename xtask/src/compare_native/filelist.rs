//! FileList: the model of its API and the case table in its golden. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/FileList/*.cs` speaks it: no login; every search is
//! `GET <base>api.php?action=search-torrents|latest-torrents[&season=..]
//! [&episode=..][&type=imdb|name&query=..][&category=..][&freeleech=1]` with the user name and the
//! passkey as HTTP Basic credentials; the answer a JSON list of torrents, `{"error": ".."}` a
//! failure. A file is `download.php?id=<id>&passkey=<passkey>`, fetched as linked. Prowlarr
//! drops releases whose title lacks the term's words (`IndexerBase.FilterReleasesByQuery`, as
//! for BeyondHD). The torrent's fields from Prowlarr's `FileListTorrent`; the date as
//! `yyyy-MM-dd HH:mm:ss` in the site's zone (Prowlarr adds `+0300`; dredgr reads it in
//! Bucharest's, EXPLAINED `filelist-summer-time`). No account and no public API page: the
//! values' kinds (numbers for the flags, as the site's PHP is likely to give) and the refusal of
//! wrong credentials (401 with `{"error": ..}`) are assumed.
//!
//! The passkey is fake; its dashes keep it from looking like a secret to the pre-push check.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "filelist",
    implementation: "FileList",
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

    const PASSKEY: &str = "dredgr-passkey-fake-0000-0001";

    const USER: &str = "dredgruser";

    /// The `Authorization` header the site takes for `user` and `passkey` (UTF-8 bytes).
    fn basic(user: &str, passkey: &str) -> String {
        format!("Basic {}", crate::login::base64(format!("{user}:{passkey}").as_bytes()))
    }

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
            "the model changed: `cargo xt compare native filelist`"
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

    /// Each request's query after `api.php?`, its credentials checked.
    fn queries(s: &Value, auth: &str) -> Vec<String> {
        s["upstream"]
            .as_array()
            .expect("upstream")
            .iter()
            .map(|u| {
                assert_eq!(u["method"], "GET");
                let headers = u["headers"].as_array().expect("headers");
                assert!(headers.iter().any(|h| h[0] == "authorization" && h[1] == auth), "{headers:?}");
                assert!(headers.iter().any(|h| h[0] == "accept" && h[1] == "application/json"), "{headers:?}");
                u["uri"].as_str().and_then(|x| x.strip_prefix("/api.php?")).expect("the API's path").to_string()
            })
            .collect()
    }

    fn titles(s: &Value) -> Vec<String> {
        s["items"]
            .as_array()
            .map(|i| i.iter().map(|x| x["title"].as_str().unwrap_or("").to_string()).collect())
            .unwrap_or_default()
    }

    /// The queries: `latest-torrents` without a term or id (a season alone too); a show's season
    /// and episode before `type` and `query`; a daily show's date in the term, its IMDb search
    /// not asked; categories in the caps' order; `freeleech=1`; an offset asks nothing.
    #[test]
    fn filelist_asks_prowlarrs_queries() {
        let doc = golden(Phase::Cases);
        let auth = basic(USER, PASSKEY);
        let want: &[(&str, &str, &[&str])] = &[
            ("modes-a", "rss", &["action=latest-torrents"]),
            ("modes-a", "movie-q", &["action=search-torrents&type=name&query=Some+Film+The+Return+(2019)"]),
            ("modes-b", "movie-imdb-q", &["action=search-torrents&type=imdb&query=tt0111161"]),
            ("modes-b", "movie-tmdb", &[]),
            ("modes-c", "tv-season-ep", &["action=search-torrents&season=1&episode=2&type=name&query=Some+Show"]),
            ("modes-c", "tv-daily", &["action=search-torrents&type=name&query=Some+Show+2024.11.05"]),
            ("modes-d", "tv-imdb-only", &["action=search-torrents&season=1&episode=2&type=imdb&query=tt0320037"]),
            ("modes-d", "tv-imdb-daily", &[]),
            (
                "modes-d",
                "tv-daily-bad",
                &["action=search-torrents&season=2024&episode=13%2F45&type=name&query=Some+Show"],
            ),
            ("modes-d", "tv-season0", &["action=search-torrents&season=0&type=name&query=Some+Show"]),
            ("modes-d", "tv-season-only", &["action=latest-torrents"]),
            ("cats-a", "mixed", &["action=latest-torrents&category=3%2C4%2C19%2C28%2C21"]),
            ("cats-b", "unmapped", &[]),
            ("paging", "limit-offset", &[]),
            (
                "freeleech",
                "keyword",
                &[
                    "action=search-torrents&type=name&query=film&category=25%2C6%2C26%2C20%2C2%2C3%2C4%2C19%2C1%2C28&freeleech=1",
                ],
            ),
        ];
        for (g, case, expected) in want {
            let s = step(&doc, g, "search", Some(case));
            assert_eq!(queries(s, &auth), expected.iter().map(|c| c.to_string()).collect::<Vec<_>>(), "{g} {case}");
        }
        queries(step(&doc, "creds-spaces", "search", Some("rss")), &auth);
        queries(step(&doc, "creds-wide", "search", Some("rss")), &basic("dredgrusér", "dredgr-passkey-fake-é&=+ 1"));
        let grab = &step(&doc, "creds-spaces", "grab", None)["upstream"][0];
        assert_eq!(
            (grab["uri"].as_str(), grab["headers"].as_array().map(Vec::len)),
            (Some(format!("/download.php?id=3203&passkey={PASSKEY}").as_str()), Some(0)),
            "files fetched without the credentials"
        );
    }

    /// Rows: the site's order; no title or a category the site's map lacks dropped (its case
    /// ignored, its spaces not); `RO Dubbed`'s custom category twice; which values fail the search
    /// (System.Text.Json; booleans only 0 or 1; no description; a date with a zone).
    #[test]
    fn filelist_reads_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let rss = step(&doc, "rows", "search", Some("rss"));
        assert_eq!(titles(rss)[..2], ["Some Film 2019 1080p BluRay x264-GRP", "Some Show S01E02 1080p WEB-DL"]);
        assert_eq!(titles(rss).len(), 14);
        assert_eq!(rss["items"][4]["category"], "2010,100028,5020,100028");
        assert_eq!(rss["items"][0]["pubDate"], "Tue, 10 Nov 2026 10:34:56 +0000");
        for case in [
            "id-neg",
            "freeleech-2",
            "freeleech-null",
            "upload-z",
            "upload-offset",
            "small-null",
            "small-missing",
            "upload-missing",
            "files-neg",
            "times-neg",
            "leechers-big",
        ] {
            assert_eq!(step(&doc, case, "search", Some(case))["status"], 429, "{case}");
        }
        for (case, items) in [
            ("name-null", 2),
            ("category-spaces", 2),
            ("id-big", 3),
            ("upload-date", 3),
            ("imdb-space", 3),
            ("keys-upper", 3),
        ] {
            assert_eq!(titles(step(&doc, case, "search", Some(case))).len(), items, "{case}");
        }
    }

    /// Failures: 401 asked twice, 5xx three times; `{"error"` at the very start, a type that is not
    /// `application/json` (its case kept) and an answer that is no list fail; every failure the
    /// generic ladder, 429 an hour without `Retry-After`.
    #[test]
    fn filelist_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, asks) in [
            ("e401", 2),
            ("e500", 3),
            ("e503", 3),
            ("e400", 1),
            ("e429", 1),
            ("error-200", 1),
            ("error-200-space", 1),
            ("json-upper", 1),
            ("bom", 1),
            ("object", 1),
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), s["upstream"].as_array().map(Vec::len)), (Some(429), Some(asks)), "{g}");
        }
        for g in ["charset", "json-suffix", "results-empty"] {
            assert_eq!(step(&doc, g, "search", Some("keyword"))["status"], 200, "{g}");
        }
        let clock = golden(Phase::Clocked);
        for (g, backoff, asks) in [
            ("c-401", 60, 2),
            ("c-403", 60, 1),
            ("c-429", 3600, 1),
            ("c-429-after", 300, 1),
            ("c-503", 60, 3),
            ("c-error-200", 60, 1),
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
