//! M-Team - TP: the model of its API and the case table in its golden. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/MTeamTp.cs` speaks it: no login; the API at another host than the site,
//! `https://api.<the address past its first dot>` ([`super::api_of`]); every search is `POST
//! /api/torrent/search` with the API key in an `x-api-key` header, a fixed browser user agent and a
//! JSON body (`mode` normal or adult, `categories`, `discount`, `imdb`, `keyword`, `pageNumber`,
//! `pageSize`); a basic search asks twice, the normal torrents and the adult ones. The answer
//! `{"code", "message", "data": {"data": [..]}}` read by System.Text.Json, every count and id a
//! string; a message other than `SUCCESS` with no torrents a failure. A grab is a `POST
//! /api/torrent/genDlToken?id=<id>` whose answer's `data` is the file's address, then that file. No
//! account and no public API page here: the answer's shape (strings for numbers, `status` holding
//! the counts and the date, `code` and `message` beside `data`) is assumed from Prowlarr's classes
//! and the API's public clients' descriptions; the recording shows only what Prowlarr does with it.
//!
//! The API key is fake.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "mteamtp",
    implementation: "MTeamTp",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &["user-agent"],
    preset: None,
    api_host: true,
};

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::super::{Phase, digest};
    use crate::rig;

    const FILE: &str = "api/rss/dlv2";

    const KEY: &str = "dredgr-apikey-fake-0000-0002";

    const SEARCH: &str = "api/torrent/search";

    const TOKEN: &str = "api/torrent/genDlToken";

    const AGENT: &str =
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/87.0.4280.88 Safari/537.35";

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
            "the model changed: `cargo xt compare native mteamtp`"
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

    fn upstream(s: &Value) -> &Vec<Value> {
        s["upstream"].as_array().expect("upstream")
    }

    /// Each search request's body, parsed (Prowlarr writes it indented).
    fn bodies(s: &Value) -> Vec<Value> {
        upstream(s)
            .iter()
            .map(|u| {
                assert_eq!(
                    (u["method"].as_str(), u["uri"].as_str()),
                    (Some("POST"), Some(format!("/{SEARCH}").as_str()))
                );
                serde_json::from_str(u["body"].as_str().expect("a body")).expect("JSON body")
            })
            .collect()
    }

    fn titles(s: &Value) -> Vec<String> {
        s["items"]
            .as_array()
            .map(|i| i.iter().map(|x| x["title"].as_str().unwrap_or("").to_string()).collect())
            .unwrap_or_default()
    }

    /// The requests: the API's host, the key in `x-api-key` with the fixed agent; the body's
    /// fields in Prowlarr's order, `categories` always, the term and IMDb id only when given,
    /// `discount` for freeleech only, page 1 of 100 always; adult categories in a request of
    /// their own (`mode: adult`), only when asked for and only by a basic search; searches the
    /// caps lack, of categories the tracker lacks, or past the first page ask nothing.
    #[test]
    fn mteamtp_asks_prowlarrs_requests() {
        let doc = golden(Phase::Cases);
        let n = |cats: &[&str], extra: Value| {
            let mut b = json!({"mode": "normal", "categories": cats});
            for (k, v) in extra.as_object().expect("object") {
                b[k] = v.clone();
            }
            b["pageNumber"] = json!(1);
            b["pageSize"] = json!(100);
            b
        };
        let adult =
            ["410", "424", "437", "431", "429", "430", "426", "432", "436", "440", "425", "433", "411", "412", "413"];
        let mut adult_body = n(&adult, json!({}));
        adult_body["mode"] = json!("adult");
        let want: Vec<(&str, &str, Vec<Value>)> = vec![
            ("modes-a", "rss", vec![n(&[], json!({}))]),
            ("modes-a", "q-special", vec![n(&[], json!({"keyword": "Café  co +1 quoted a'b-c 100%"}))]),
            ("modes-a", "spaces", vec![n(&[], json!({"keyword": "lead  and   trail"}))]),
            ("modes-b", "movie-imdb-q", vec![n(&[], json!({"imdb": "tt0111161", "keyword": "Some Film"}))]),
            ("modes-c", "tv-season-ep", vec![n(&[], json!({"keyword": "Some Show S01E02"}))]),
            ("modes-c", "tv-imdb", vec![n(&[], json!({"imdb": "tt0320037", "keyword": "S01E02"}))]),
            ("modes-d", "tv-daily", vec![n(&[], json!({"keyword": "Some Show 2024.11.05"}))]),
            ("modes-d", "tv-tvdb", vec![]),
            ("modes-d", "movie-tmdb", vec![]),
            ("cats-a", "movies", vec![n(&["401", "419", "420", "421", "439", "451"], json!({}))]),
            ("cats-a", "xxx", vec![adult_body.clone()]),
            ("cats-a", "mixed", vec![n(&["419", "439"], json!({})), adult_body]),
            ("cats-b", "movie-xxx", vec![]),
            ("cats-b", "movie-mixed", vec![n(&["419", "439"], json!({}))]),
            ("cats-b", "custom", vec![n(&["419"], json!({}))]),
            ("cats-b", "unmapped", vec![]),
            ("paging", "limit-offset", vec![]),
            ("paging", "limit-big", vec![n(&[], json!({}))]),
            ("freeleech", "movie", vec![n(&[], json!({"discount": "FREE", "keyword": "Some Film"}))]),
        ];
        for (g, case, expected) in want {
            assert_eq!(bodies(step(&doc, g, "search", Some(case))), expected, "{g} {case}");
        }
        let u = &upstream(step(&doc, "modes-a", "search", Some("rss")))[0];
        assert_eq!(
            u["headers"],
            json!([
                ["accept", "application/json"],
                ["x-api-key", KEY],
                ["user-agent", AGENT],
                ["content-type", "application/json"]
            ])
        );
        assert!(u["body"].as_str().expect("body").starts_with("{\n  \"mode\": \"normal\",\n  \"categories\": [],\n"));
        let grab = upstream(step(&doc, "rows", "grab", None));
        assert_eq!(
            grab[0],
            json!({"method": "POST", "uri": format!("/{TOKEN}?id=5102"), "headers": [["accept", "application/json"], ["x-api-key", KEY], ["user-agent", AGENT]], "body": null, "status": 200, "content_type": "application/json", "response_headers": [], "body_file": grab[0]["body_file"]}),
            "the token asked with the key and no body"
        );
        assert_eq!(
            (grab[1]["method"].as_str(), grab[1]["uri"].as_str(), &grab[1]["headers"]),
            (
                Some("GET"),
                Some(format!("/{FILE}?sign=dredgr-sign-fake&t=1&tid=5101&uid=1").as_str()),
                &json!([["user-agent", AGENT]])
            ),
            "the file asked with the agent only"
        );
        assert_eq!(step(&doc, "modes-a", "add", None)["stored"]["supportsPagination"], false);
    }

    /// Rows: newest first by `status.createdDate` read as UTC+8 in exactly `yyyy-MM-dd
    /// HH:mm:ss` (else the time of the search), ties in the site's order; titles' white space
    /// collapsed and trimmed; requested categories filtered, a torrent of no known category or
    /// no title left out; no term or freeleech filter; every discount's factors.
    #[test]
    fn mteamtp_reads_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let rss = step(&doc, "rows", "search", Some("rss"));
        let t = titles(rss);
        assert_eq!(t.len(), 25);
        assert!(!t.iter().any(|x| x.contains("Unknown Category")));
        assert_eq!(
            &t[..4],
            [
                "Some.Film.2024.480p.DVDRip-GRP",
                "Trim Next",
                "Café & <Spécial> \"Quoted\" 2024 1080p",
                "Spaced Name With Breaks Ideographic No-break Em"
            ]
        );
        let item = |id: u32| {
            rss["items"]
                .as_array()
                .expect("items")
                .iter()
                .find(|i| i["guid"].as_str().is_some_and(|g| g.ends_with(&format!("/detail/{id}"))))
                .unwrap_or_else(|| panic!("{id}"))
        };
        assert_eq!(
            (item(5101)["pubDate"].as_str(), item(5101)["category"].as_str()),
            (Some("Tue, 10 Nov 2026 05:34:56 +0100"), Some("2040,100419"))
        );
        let factors: Vec<(&str, &str)> = (5102..=5111)
            .map(|id| {
                (
                    item(id)["attr:downloadvolumefactor"].as_str().unwrap_or(""),
                    item(id)["attr:uploadvolumefactor"].as_str().unwrap_or(""),
                )
            })
            .collect();
        assert_eq!(
            factors,
            [
                ("0", "1"),
                ("0", "2"),
                ("0.5", "1"),
                ("0.5", "2"),
                ("0.3", "1"),
                ("1", "1"),
                ("0", "1"),
                ("0", "2"),
                ("1", "1"),
                ("1", "1")
            ]
        );
        assert_eq!(
            (item(5101)["attr:minimumratio"].as_str(), item(5101)["attr:minimumseedtime"].as_str()),
            (Some("1"), Some("172800"))
        );
        for (g, case, n) in [
            ("filter", "none", 25),
            ("freeleech", "rss", 25),
            ("cats-a", "movies", 9),
            ("cats-b", "movie-mixed", 5),
            ("cats-a", "mixed", 20),
            ("paging", "limit-small", 3),
            ("name-blank", "name-blank", 2),
            ("cat-padded", "cat-padded", 2),
            ("message-error-rows", "keyword", 1),
            ("total-zero", "keyword", 1),
            ("message-error-empty-rows", "keyword", 0),
            ("null", "keyword", 0),
        ] {
            assert_eq!(titles(step(&doc, g, "search", Some(case))).len(), n, "{g} {case}");
        }
        let last = |g: &str| {
            step(&doc, g, "search", Some(g))["items"].as_array().and_then(|i| i.last()).cloned().unwrap_or_default()
        };
        for g in ["date-null", "date-iso", "date-digits", "date-spaces", "date-offset"] {
            let t = last(g);
            assert!(
                t["guid"].as_str().is_some_and(|x| x.ends_with("/detail/5101"))
                    && t["pubDate"].as_str().is_some_and(|d| d.starts_with("Mon, 07 Dec 2026")),
                "{g}: a torrent without a date it reads sorts last but shows the search's time: {t}"
            );
        }
        let twice = step(&doc, "key-twice", "search", Some("key-twice"))["items"]
            .as_array()
            .expect("items")
            .iter()
            .find(|i| i["guid"].as_str().is_some_and(|x| x.ends_with("/detail/5101")))
            .cloned()
            .unwrap_or_default();
        assert_eq!(twice["title"], "Some.Film.2024.1080p.BluRay.x264-GRP", "a key twice: the last value read");
    }

    /// Failures: a status other than 200, an answer not of `application/json` (as written,
    /// case kept), JSON System.Text.Json refuses (a BOM, a comment, a number for a string), no
    /// torrents with a message other than `SUCCESS` fail the search (asked once, a 5xx three
    /// times); either request of a basic search failing fails it; a grab whose token fails.
    #[test]
    fn mteamtp_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, asks) in [
            ("e401", 1),
            ("e500", 3),
            ("html", 1),
            ("text-plain", 1),
            ("type-upper", 1),
            ("bom", 1),
            ("comment", 1),
            ("message-error", 1),
            ("message-number", 1),
            ("data-error-inner", 1),
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), upstream(s).len()), (Some(429), asks), "{g}");
        }
        for g in [
            "charset",
            "message-success-lower",
            "message-empty",
            "message-none",
            "object",
            "keys-upper-top",
            "code-error-success",
            "trailing-comma",
        ] {
            assert_eq!(step(&doc, g, "search", Some("keyword"))["status"], 200, "{g}");
        }
        for (g, asks) in [("adult-fails", 4), ("normal-fails", 3), ("adult-error", 2)] {
            let s = step(&doc, g, "search", Some("basic"));
            assert_eq!((s["status"].as_u64(), upstream(s).len()), (Some(429), asks), "{g}");
        }
        for case in [
            "id-number",
            "id-big",
            "name-null",
            "cat-number",
            "files-null",
            "size-float",
            "status-null",
            "discount-null",
            "seeders-number",
            "date-number",
        ] {
            assert_eq!(step(&doc, case, "search", Some(case))["status"], 429, "{case}");
        }
        for (g, status) in [
            ("token-html", 500),
            ("token-error", 500),
            ("token-relative", 500),
            ("token-upper", 200),
            ("file-404", 410),
            ("file-redirect", 200),
        ] {
            assert_eq!(step(&doc, g, "grab", None)["status"], status, "{g}");
        }
        let clock = golden(Phase::Clocked);
        for (g, backoff, asks) in
            [("c-401", 60, 1), ("c-429", 3600, 1), ("c-429-after", 300, 1), ("c-503", 60, 3), ("c-message", 60, 1)]
        {
            let s = step(&clock, g, "search", Some("limited"));
            assert_eq!((s["indexer_status"]["backoff_s"].as_i64(), upstream(s).len()), (Some(backoff), asks), "{g}");
        }
    }
}
