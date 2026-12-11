//! Orpheus: the model of its site and the case table in its golden, the third of the Gazelle base's
//! trackers, Redacted's protocol with three differences. As Prowlarr 2.7.0.5723's `Orpheus.cs`
//! and `Indexers/Definitions/Gazelle/GazelleApi.cs` speak it (read as data, custom-code rule): no
//! login; every request carries the API key as `Authorization: token <key>`; a search is `GET
//! <base>ajax.php?[artistname=..&][groupname=..&][year=..&]action=browse&order_by=time&order_way=desc
//! [&searchstr=..][&filter_cat[n]=1]` (no freeload filter) answering `{"status": "success",
//! "response": {"results": [..]}}`, a music group with its `torrents`, any other category one row
//! a group (`torrentId`, `size`, `category` on the group; its `groupTime` seconds, else a fuzzy
//! time); a file is `ajax.php?action=download&id=<id>[&usetoken=1]` with the same header.
//! `isFreeload` means nothing here. Movie and TV searches ask nothing. No account and no public
//! API page here: Gazelle's usual answers are assumed (a request without a valid key answered
//! `401` with `{"status": "failure", "error": "bad credentials"}`; numbers as numbers, the time
//! `yyyy-MM-dd HH:mm:ss`); the recording shows only what Prowlarr does with them.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "orpheus",
    implementation: "Orpheus",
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

    const AJAX: &str = "ajax.php";

    /// Fake; the dashes keep them from looking like secrets to the pre-push check.
    const KEY: &str = "dredgr-ops-key-fake-0001";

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
            "the model changed: `cargo xt compare native orpheus`"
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

    fn all<'a>(doc: &'a Value, g: &str, kind: &str) -> Vec<&'a Value> {
        let group = doc["groups"]
            .as_array()
            .expect("groups")
            .iter()
            .find(|x| x["name"] == g)
            .unwrap_or_else(|| panic!("no group {g}"));
        group["steps"].as_array().expect("steps").iter().filter(|s| s["step"] == kind).collect()
    }

    /// A request: its method and URI.
    type Ask = (String, String);

    fn upstream(s: &Value) -> Vec<Ask> {
        s["upstream"]
            .as_array()
            .map(|u| {
                u.iter()
                    .map(|x| {
                        (x["method"].as_str().unwrap_or("").to_string(), x["uri"].as_str().unwrap_or("").to_string())
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn items(s: &Value) -> &[Value] {
        s["items"].as_array().map_or(&[], Vec::as_slice)
    }

    fn order(s: &Value) -> Vec<i64> {
        items(s)
            .iter()
            .map(|i| {
                i["guid"].as_str().and_then(|g| g.rsplit('=').next()).and_then(|x| x.parse().ok()).unwrap_or(i64::MIN)
            })
            .collect()
    }

    fn item(s: &Value, id: i64) -> &Value {
        items(s)
            .iter()
            .find(|i| i["guid"].as_str().is_some_and(|g| g.ends_with(&format!("&torrentid={id}"))))
            .unwrap_or_else(|| panic!("no torrent {id}"))
    }

    /// The requests: `ajax.php?` with a music search's `artistname` (not `VA`, case kept),
    /// `groupname` and `year` first, then `action=browse&order_by=time&order_way=desc`,
    /// `searchstr` (the term sanitized, dots kept), each requested category's `filter_cat[n]=1`
    /// (a parent asks its children); movie and TV searches, a book's author and
    /// categories the site lacks ask nothing; no page. Every request, files too, carries the
    /// key trimmed as `Authorization: token <key>`; tokens only on a torrent that can use one and
    /// is not free.
    #[test]
    fn orpheus_asks_prowlarrs_requests() {
        let doc = golden(Phase::Cases);
        let base = "action=browse&order_by=time&order_way=desc";
        let one = |q: &str| vec![("GET".to_string(), format!("/{AJAX}?{q}"))];
        let want: Vec<(&str, &str, Vec<Ask>)> = vec![
            ("modes-a", "rss", one(base)),
            ("modes-a", "q-dots", one(&format!("{base}&searchstr=Some.Album.2024"))),
            (
                "modes-a",
                "q-special",
                one(&format!("{base}&searchstr=Caf%C3%A9++co+%2B1+quoted+a%27b-c+100%25+%E6%97%A5%E6%9C%AC")),
            ),
            ("modes-a", "spaces", one(&format!("{base}&searchstr=lead++and+++trail"))),
            ("modes-b", "music-all", one(&format!("artistname=Some+Artist&groupname=Some+Album&year=2024&{base}"))),
            ("modes-b", "music-va", one(&format!("groupname=Some+Album&{base}"))),
            ("modes-b", "music-va-lower", one(&format!("artistname=va&{base}"))),
            ("modes-b", "music-artist-q", one(&format!("artistname=Some+%26+Artist&{base}&searchstr=Live"))),
            ("modes-c", "book-q", one(&format!("{base}&searchstr=Some+Book"))),
            ("modes-c", "book-author", vec![]),
            ("modes-c", "movie-q", vec![]),
            ("modes-c", "tv-q", vec![]),
            ("modes-c", "music-dots", one(&format!("artistname=A.B.&{base}&searchstr=Some.Album+2024"))),
            ("cats-a", "audio", one(&format!("{base}&filter_cat[1]=1&filter_cat[4]=1"))),
            ("cats-a", "books", one(&format!("{base}&filter_cat[3]=1&filter_cat[7]=1"))),
            ("cats-b", "other", one(&format!("{base}&filter_cat[5]=1&filter_cat[6]=1"))),
            ("cats-b", "custom", one(&format!("{base}&filter_cat[1]=1&filter_cat[6]=1"))),
            ("cats-b", "unmapped", vec![]),
            ("cats-b", "music-cat", vec![]),
            ("paging", "limit-offset", vec![]),
        ];
        for (g, case, expected) in want {
            assert_eq!(upstream(step(&doc, g, "search", Some(case))), expected, "{g} {case}");
        }
        for g in ["modes-a", "key-spaces"] {
            assert_eq!(
                step(&doc, g, "search", Some("rss"))["upstream"][0]["headers"],
                serde_json::json!([["accept", "application/json"], ["authorization", format!("token {KEY}")]]),
                "{g}"
            );
        }
        let file = |q: &str| vec![("GET".to_string(), format!("/{AJAX}?action=download&{q}"))];
        let grabs = |g: &str| {
            all(&doc, g, "grab")
                .into_iter()
                .map(|s| (s["status"].as_u64().unwrap_or(0), upstream(s)))
                .collect::<Vec<_>>()
        };
        assert_eq!(grabs("rows"), [(200, file("id=9102")), (200, file("id=9304"))]);
        assert_eq!(grabs("token-preferred"), [(200, file("id=9102")), (200, file("id=9306&usetoken=1"))]);
        assert_eq!(grabs("token-required"), [(200, file("id=9306&usetoken=1")), (500, file("id=9306&usetoken=1"))]);
        for g in ["token-none-left", "token-cannot", "token-other-page"] {
            assert_eq!(
                grabs(g),
                [(500, file("id=9306&usetoken=1"))],
                "{g}: a refused token is never asked again without it"
            );
        }
        let redirect = step(&doc, "grab-redirect", "grab", None);
        assert_eq!(redirect["upstream"][1]["headers"], serde_json::json!([["authorization", format!("token {KEY}")]]));
    }

    /// Rows: newest first by `time` read as UTC (a zone it names read in it; none: shown as
    /// the search's time), a group of another category by `groupTime`'s seconds; ties in the
    /// site's order; an RSS search cut to 50, other searches every row (no limit, no term
    /// filter); the title `Artist - Album (Year) [Release type] [Remaster Year] [Format Encoding
    /// / Media / Log (n%) / Cue]` HTML-decoded once; categories by the torrent's `category`
    /// name (none or "Select Category": Music), an unknown one left out; requested categories
    /// filtered locally; free, neutral and personal give 0, neutral uploads 0 (freeload: nothing).
    #[test]
    fn orpheus_reads_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let rss = step(&doc, "rows", "search", Some("rss"));
        assert_eq!(
            order(rss),
            [
                9102, 9306, 9305, 9304, 9303, 9101, 9104, 9203, 9202, 9201, 9302, 9301, 9103, 9508, 9507, 9501, 9502,
                9503, 9504, 9505, 9506
            ]
        );
        let titles: Vec<&str> = [9101, 9103, 9201, 9202, 9203, 9306, 9502]
            .iter()
            .map(|&id| item(rss, id)["title"].as_str().unwrap_or(""))
            .collect();
        assert_eq!(
            titles,
            [
                "Some Artist - Some Album (2024) [Album] [FLAC Lossless / CD / Log (100%) / Cue]",
                "Some Artist - Some Album (2024) [Album] [MP3 320 / CD / Log (-30%)]",
                "Other Artist - Other EP (2023) [Deluxe Edition 2015] [FLAC Lossless / CD]",
                "Other Artist - Other EP (2023) [Spaced & Remaster  0] [AAC 256 / WEB]",
                "Other Artist - Other EP (2023) [DSD DSD64 / SACD]",
                "Simon & Garfunkel - Café <Live> \"Quoted\" (2022) [Live album] [MP3 192 / Cassette]",
                "Some Book & More",
            ]
        );
        let cats: Vec<&str> = [9101, 9305, 9306, 9501, 9502, 9503, 9504, 9505, 9506, 9508]
            .iter()
            .map(|&id| item(rss, id)["category"].as_str().unwrap_or(""))
            .collect();
        assert_eq!(
            cats,
            [
                "3000,100001",
                "7020,100003",
                "3000,100001",
                "4000,100002",
                "7020,100003",
                "3030,100004",
                "8000,100005",
                "8000,100006",
                "7030,100007",
                "4000,100002"
            ]
        );
        let factors: Vec<(&str, &str)> = [9101, 9102, 9103, 9104, 9303, 9304, 9202, 9507, 9508]
            .iter()
            .map(|&id| {
                (
                    item(rss, id)["attr:downloadvolumefactor"].as_str().unwrap_or(""),
                    item(rss, id)["attr:uploadvolumefactor"].as_str().unwrap_or(""),
                )
            })
            .collect();
        assert_eq!(
            factors,
            [
                ("1", "1"),
                ("0", "1"),
                ("0", "0"),
                ("0", "1"),
                ("1", "1"),
                ("0", "0"),
                ("0", "1"),
                ("0", "1"),
                ("0", "0")
            ],
            "9303 is freeload: nothing to Orpheus"
        );
        assert_eq!(
            (item(rss, 9101)["pubDate"].as_str(), item(rss, 9501)["pubDate"].as_str()),
            (Some("Tue, 10 Nov 2026 12:34:56 +0000"), Some("Tue, 11 Nov 2025 22:26:40 +0000"))
        );
        assert_eq!(
            (
                item(rss, 9101)["attr:artist"].as_str(),
                item(rss, 9101)["attr:album"].as_str(),
                item(rss, 9101)["attr:year"].as_str(),
                item(rss, 9101)["attr:tag"].as_str()
            ),
            (Some("Some Artist"), Some("Some Album"), Some("2024"), Some("scene"))
        );
        assert_eq!(
            item(rss, 9101)["comments"].as_str().and_then(|c| c.split_once("/torrents.php")).map(|x| x.1),
            Some("?id=901&torrentid=9101")
        );
        for (g, case, n) in [
            ("paging", "rss", 50),
            ("paging", "music-rss", 50),
            ("paging", "limit-big", 50),
            ("paging", "keyword", 80),
            ("paging", "limit-small", 80),
            ("filter", "none", 21),
            ("filter", "music-artist", 21),
            ("token-required", "rss", 18),
            ("cats-a", "audio", 13),
            ("cats-a", "audiobook", 1),
            ("cats-a", "pc", 3),
            ("cats-a", "books", 3),
            ("cats-b", "other", 2),
        ] {
            assert_eq!(items(step(&doc, g, "search", Some(case))).len(), n, "{g} {case}");
        }
        let one = |g: &str, id: i64| item(step(&doc, g, "search", Some(g)), id).clone();
        assert_eq!(one("time-offset", 9101)["pubDate"], "Tue, 10 Nov 2026 11:34:56 +0000");
        assert_eq!(one("time-date", 9101)["pubDate"], "Tue, 10 Nov 2026 00:00:00 +0000");
        assert_ne!(one("time-null", 9101)["pubDate"], one("time-iso", 9101)["pubDate"]);
        assert_eq!(
            (one("seed-neg", 9101)["attr:seeders"].as_str(), one("seed-neg", 9101)["attr:peers"].as_str()),
            (Some("-3"), Some("1"))
        );
        assert_eq!(one("leech-sum", 9101)["attr:peers"], "-2147483631");
        assert_eq!(one("size-spaced", 9101)["size"], "1234");
        assert_eq!(one("name-entities", 9101)["attr:album"], "A's &amp; B\u{a0}C A &unknown;");
        assert!(one("year-zero", 9101)["attr:year"].is_null());
        assert!(one("artist-null", 9101)["title"].as_str().is_some_and(|t| t.starts_with(" - Some Album (2024)")));
        assert_eq!(one("files-null", 9101)["attr:files"], "0");
        assert_eq!(one("id-null", 0)["title"], one("id-text", 9101)["title"]);
        for (g, n) in [
            ("cat-unknown", 3),
            ("nm-name-null", 4),
            ("nm-cat-number", 4),
            ("nm-cat-spaced", 4),
            ("nm-cat-select", 5),
            ("nm-id-null", 5),
            ("torrents-empty", 0),
        ] {
            assert_eq!(items(step(&doc, g, "search", Some(g))).len(), n, "{g}: rows left out");
        }
    }

    /// A non-music row's `groupTime`: seconds as .NET's `long.TryParse` reads them (spaces
    /// around, a sign; past year 9999 fails the search); anything else a date read as Prowlarr's
    /// wall clock (Europe/Berlin in the rig) with any zone it names ignored, `Today` and
    /// `Yesterday` both today, a `T` time with `Z` losing its seconds; what is no date
    /// (`yesterday`, `2 hours ago`, `now`, empty, a fraction) fails the search.
    #[test]
    fn orpheus_reads_group_times_as_observed() {
        let doc = golden(Phase::Cases);
        let at = |g: &str| {
            let s = step(&doc, g, "search", Some(g));
            (
                s["status"].as_u64(),
                items(s)
                    .iter()
                    .find(|i| i["guid"].as_str().is_some_and(|x| x.ends_with("&torrentid=9501")))
                    .and_then(|i| i["pubDate"].as_str()),
            )
        };
        for (g, want) in [
            ("nm-time-number", "Tue, 11 Nov 2025 22:26:40 +0000"),
            ("nm-time-spaced", "Tue, 11 Nov 2025 22:26:40 +0000"),
            ("nm-time-plus", "Tue, 11 Nov 2025 22:26:40 +0000"),
            ("nm-time-neg", "Wed, 31 Dec 1969 00:00:00 +0000"),
            ("nm-time-max", "Fri, 31 Dec 9999 23:59:59 +0000"),
            ("nm-time-date", "Tue, 10 Nov 2026 12:34:56 +0100"),
            ("nm-time-t", "Tue, 10 Nov 2026 12:34:56 +0100"),
            ("nm-time-zone", "Tue, 10 Nov 2026 12:34:56 +0100"),
            ("nm-time-offset", "Tue, 10 Nov 2026 12:34:56 +0100"),
            ("nm-time-iso", "Tue, 10 Nov 2026 12:34:00 +0100"),
            ("nm-time-us", "Tue, 10 Nov 2026 12:34:00 +0100"),
            ("nm-time-day", "Tue, 10 Nov 2026 00:00:00 +0100"),
            ("nm-time-today", "Mon, 07 Dec 2026 12:00:00 +0100"),
            ("nm-time-yesterday", "Mon, 07 Dec 2026 12:00:00 +0100"),
        ] {
            assert_eq!(at(g), (Some(200), Some(want)), "{g}");
        }
        for g in [
            "nm-time-text",
            "nm-time-ago",
            "nm-time-hour",
            "nm-time-now",
            "nm-time-empty",
            "nm-time-fraction",
            "nm-time-over",
            "nm-time-ms",
            "nm-time-null",
        ] {
            assert_eq!(at(g), (Some(429), None), "{g}");
        }
    }

    /// Failures: a status other than 200 (401 asked twice, 5xx three times), a search redirected
    /// (not followed, unlike Redacted's; a file's redirect is), a page not of `application/json`
    /// (the type's case kept, a charset allowed), JSON
    /// Newtonsoft refuses (the wrong kind for a typed field, no `results`) fail the search
    /// and back the indexer off; a status other than `success`, no `response` or no rows are no
    /// releases. A grab failing (but 404, answered 410) backs off; a magnet is answered 301.
    #[test]
    fn orpheus_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for g in [
            "e400",
            "e401",
            "e403",
            "e404",
            "e429",
            "e500",
            "e503",
            "redirect-login",
            "redirect-other",
            "html",
            "notjson",
            "response-list",
            "results-null",
            "results-missing",
            "list",
            "empty-body",
            "text-plain",
            "type-upper",
            "no-type",
        ] {
            assert_eq!(
                (
                    step(&doc, g, "search", Some("keyword"))["status"].as_u64(),
                    step(&doc, g, "search", Some("after"))["status"].as_u64()
                ),
                (Some(429), Some(429)),
                "{g}"
            );
        }
        assert_eq!(
            (
                step(&doc, "bom", "search", Some("keyword"))["status"].as_u64(),
                step(&doc, "bom", "search", Some("after"))["status"].as_u64()
            ),
            (Some(200), Some(200)),
            "bom: skipped on 3.1"
        );
        for (g, asks) in
            [("e401", 2), ("e500", 3), ("e503", 3), ("e429", 1), ("redirect-other", 1), ("redirect-login", 1)]
        {
            assert_eq!(upstream(step(&doc, g, "search", Some("keyword"))).len(), asks, "{g}");
        }
        for g in
            ["failure", "failure-rows", "status-upper", "status-missing", "response-null", "results-empty", "object"]
        {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), items(s).len()), (Some(200), 0), "{g}");
        }
        for g in ["trailing-comma", "comment", "charset", "pages-text", "dup-keys"] {
            assert_eq!(
                items(step(&doc, g, "search", Some("keyword"))).len(),
                4,
                "{g}: read (duplicate keys: the last)"
            );
        }
        for case in [
            "id-big",
            "time-text",
            "time-number",
            "time-zero",
            "size-float",
            "size-null",
            "seed-null",
            "seed-float",
            "leech-big",
            "leech-null",
            "flag-text",
            "artists-text",
            "missing",
            "gid-null",
            "year-null",
            "year-float",
            "max-text",
            "torrents-null",
            "nm-gid-null",
            "nm-size-null",
            "nm-seed-null",
            "nm-leech-null",
            "nm-time-null",
            "nm-time-ms",
        ] {
            assert_eq!(step(&doc, case, "search", Some(case))["status"], 429, "{case}");
        }
        for (g, status, after) in [
            ("grab-401", 500, 429),
            ("grab-403", 500, 429),
            ("grab-404", 410, 200),
            ("grab-500", 500, 429),
            ("grab-html", 500, 429),
            ("grab-json", 500, 429),
            ("grab-bad", 500, 429),
            ("grab-magnet", 301, 200),
            ("grab-redirect", 200, 200),
        ] {
            assert_eq!(
                (
                    step(&doc, g, "grab", None)["status"].as_u64(),
                    step(&doc, g, "search", Some("after"))["status"].as_u64()
                ),
                (Some(status), Some(after)),
                "{g}"
            );
        }
        for g in ["add-none", "add-blank", "add-none-force"] {
            assert_eq!(
                (step(&doc, g, "add", None)["status"].as_u64(), upstream(step(&doc, g, "add", None)).len()),
                (Some(400), 0),
                "{g}: no key asks nothing"
            );
        }
        assert_eq!(
            (
                step(&doc, "key-wrong", "add", None)["status"].as_u64(),
                upstream(step(&doc, "key-wrong", "add", None)).len()
            ),
            (Some(400), 2)
        );
        for (g, kind) in [("key-wrong-force", "add"), ("bad-creds", "force")] {
            assert_eq!(step(&doc, g, kind, None)["status"], 400, "{g}");
        }
        assert_eq!(step(&doc, "key", "search", Some("revoked"))["status"], 429);
        let clock = golden(Phase::Clocked);
        for (g, backoff, asks) in [
            ("c-401", 60, 2),
            ("c-403", 60, 1),
            ("c-429", 3600, 1),
            ("c-429-after", 300, 1),
            ("c-503", 60, 3),
            ("c-key-revoked", 60, 2),
        ] {
            let s = step(&clock, g, "search", Some("limited"));
            assert_eq!((s["indexer_status"]["backoff_s"].as_i64(), upstream(s).len()), (Some(backoff), asks), "{g}");
        }
    }
}
