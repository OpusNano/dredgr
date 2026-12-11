//! Torrent RSS Feed: the model of a site's torrent RSS feed and the case table in its golden.
//! The protocol as Prowlarr 2.7.0.5723's `Indexers/Definitions/TorrentRss/*.cs`,
//! `Indexers/TorrentRssParser.cs`, `EzrssTorrentRssParser.cs` and `RssParser.cs` read it (read as
//! data, custom-code rule): one `GET` of the feed's full URL (the `baseUrl` setting, trailing
//! slashes trimmed) with the user's cookie if set, for an RSS search only (a search with a term
//! asks nothing); the feed's shape is guessed from one fetch of it (EZRSS's namespace, an
//! enclosure, a `size` or `Size` element, sizes in the description, seeders in the description)
//! and kept for 7 days per settings; every release is in category Other (8000).

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "torrentrss",
    implementation: "TorrentRssIndexer",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &["cookie"],
    preset: Some("Torrent RSS Feed"),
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
            "the model changed: `cargo xt compare native torrentrss`"
        );
        doc
    }

    fn group<'a>(doc: &'a Value, g: &str) -> &'a Value {
        doc["groups"]
            .as_array()
            .expect("groups")
            .iter()
            .find(|x| x["name"] == g)
            .unwrap_or_else(|| panic!("no group {g}"))
    }

    fn step<'a>(doc: &'a Value, g: &str, kind: &str, case: Option<&str>) -> &'a Value {
        group(doc, g)["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .find(|s| s["step"] == kind && case.is_none_or(|c| s["case"] == c))
            .unwrap_or_else(|| panic!("{g} {kind} {case:?}"))
    }

    fn uris(s: &Value) -> Vec<&str> {
        s["upstream"].as_array().expect("upstream").iter().map(|u| u["uri"].as_str().expect("uri")).collect()
    }

    fn items<'a>(doc: &'a Value, g: &str, case: &str) -> &'a [Value] {
        step(doc, g, "search", Some(case))["items"].as_array().unwrap_or_else(|| panic!("{g} {case}: no feed"))
    }

    fn col<'a>(items: &'a [Value], key: &str) -> Vec<&'a str> {
        items.iter().map(|i| i[key].as_str().unwrap_or("-")).collect()
    }

    /// The add fetches the feed twice (the shape's guess, then the test's search), a later RSS
    /// search once (the guess kept), with RSS's `Accept` and the cookie as written; a search with
    /// a term or an id, a category other than Other, or an offset asks nothing and answers
    /// empty; `limit` is not applied; the address is trimmed of trailing slashes, refused with a
    /// leading space; caps are Other only, `q` in every mode.
    #[test]
    fn torrentrss_asks_prowlarrs_requests() {
        let doc = golden(Phase::Cases);
        let add = step(&doc, "modes-a", "add", None);
        assert_eq!((add["status"].as_u64(), uris(add)), (Some(201), vec!["/feed.rss", "/feed.rss"]));
        assert_eq!(
            add["upstream"][0]["headers"],
            serde_json::json!([["accept", "application/rss+xml, text/rss+xml, application/xml, text/xml"]])
        );
        for (g, case, asked, n) in [
            ("modes-a", "rss", 1, 6),
            ("modes-a", "rss-again", 1, 6),
            ("modes-a", "keyword", 0, 0),
            ("modes-a", "tv-rss", 1, 6),
            ("modes-a", "tv-q", 0, 0),
            ("modes-a", "tv-tvdb", 0, 0),
            ("modes-a", "movie-imdb", 0, 0),
            ("modes-a", "book-rss", 1, 6),
            ("modes-b", "cat-other", 1, 6),
            ("modes-b", "cat-tv", 0, 0),
            ("modes-b", "cat-both", 1, 6),
            ("modes-b", "cat-custom", 0, 0),
            ("paging", "limit-10", 1, 130),
            ("paging", "offset-100", 0, 0),
            ("paging", "maxage", 1, 0),
        ] {
            let s = step(&doc, g, "search", Some(case));
            assert_eq!(
                (s["status"].as_u64(), uris(s).len(), s["items"].as_array().map_or(0, Vec::len)),
                (Some(200), asked, n),
                "{g} {case}"
            );
        }
        let cookie = step(&doc, "cookie", "search", Some("rss"));
        assert_eq!(uris(cookie), ["/rss.php?passkey=dredgrpass&cat=1,2"]);
        assert_eq!(cookie["upstream"][0]["headers"][0], serde_json::json!(["cookie", "uid=1; pass=dredgrcookie"]));
        assert_eq!(uris(step(&doc, "slash", "search", Some("rss"))), ["/feed"]);
        let spaces = step(&doc, "spaces", "add", None);
        assert_eq!(
            (spaces["status"].as_u64(), uris(spaces).len(), spaces["errors"][0]["propertyName"].as_str()),
            (Some(400), 0, Some("BaseUrl"))
        );
        let caps = step(&doc, "modes-b", "caps", None)["body"].as_str().expect("caps");
        assert!(caps.contains(r#"<category id="8000" name="Other" />"#) && !caps.contains("<subcat"), "{caps}");
    }

    /// The adds refused (also with `forceSave`: Prowlarr guesses the shape when it saves) and
    /// Prowlarr's message for each.
    #[test]
    fn torrentrss_refuses_prowlarrs_feeds() {
        let doc = golden(Phase::Cases);
        let not_supported = "Indexer feed is not supported: ";
        for (g, why) in [
            ("no-size", "Feed doesn't contain the release content size."),
            ("default-only", "Feed doesn't contain the release content size."),
            ("desc-half", "Feed doesn't contain the release content size."),
            ("small-desc", "Feed doesn't contain the release content size."),
            ("ezrss-small", "Feed doesn't contain the release content size."),
            ("dup-guid", "Feed contains releases with same guid, rejecting malformed rss feed."),
            ("empty-title", "Feed contains releases without title."),
            ("wrong-type", "Failed to find a valid download url in the feed."),
            ("no-link", "Failed to find a valid download url in the feed."),
            ("ftp-link", "Failed to find a valid download url in the feed."),
            ("empty", "Empty feed, cannot check if feed is parsable."),
            ("no-channel", "Empty feed, cannot check if feed is parsable."),
            ("atom", "Empty feed, cannot check if feed is parsable."),
            ("html", "Empty feed, cannot check if feed is parsable."),
            ("ezrss-no-items", "Unable to parse indexer: No results were found"),
            (
                "no-pubdate",
                "Unable to parse indexer: Each item in the RSS feed must have a pubDate element with a valid publish date.",
            ),
            (
                "rss-as-html",
                "Unable to parse indexer: Indexer responded with html content. Site is likely blocked or unavailable.",
            ),
        ] {
            for kind in ["add", "force"] {
                let s = step(&doc, g, kind, None);
                assert_eq!(
                    (s["status"].as_u64(), s["errors"][0]["errorMessage"].as_str()),
                    (Some(400), Some(format!("{not_supported}{why}").as_str())),
                    "{g} {kind}"
                );
            }
        }
        for g in ["http-404", "http-500"] {
            let msg = step(&doc, g, "add", None)["errors"][0]["errorMessage"].as_str().expect("message").to_string();
            assert!(msg.starts_with(&format!("{not_supported}Could not parse feed from http://")), "{g}: {msg}");
        }
        for (g, end) in [
            ("garbage", "Data at the root level is invalid. Line 1, position 1."),
            ("bom", "Data at the root level is invalid. Line 1, position 1."),
            ("cookie-bad", "Index was outside the bounds of the array."),
        ] {
            let msg = step(&doc, g, "force", None)["errors"][0]["errorMessage"].as_str().expect("message").to_string();
            assert!(
                msg.starts_with("Unable to connect to indexer") && msg.ends_with(end),
                "{g}, .NET's own error: {msg}"
            );
        }
        assert_eq!(step(&doc, "empty-then", "retry", None)["status"], 201);
    }

    /// The fields: sizes from the enclosure, a `size`/`Size` element or the description (K, M,
    /// G as powers of 1024, at most three decimals, the first size in the text), the default
    /// size in MB; seeders and peers from the description by Prowlarr's patterns, else 1; EZRSS'
    /// own elements; the info hash from a magnet; an item whose date cannot be read left out;
    /// a title missing `Unknown`; entities decoded, control characters dropped; every release
    /// in Other.
    #[test]
    fn torrentrss_reads_prowlarrs_fields() {
        let doc = golden(Phase::Cases);
        assert_eq!(
            col(items(&doc, "link-desc", "rss"), "size"),
            ["1471026299", "734003200", "2684354560", "1294467072"]
        );
        assert_eq!(
            col(items(&doc, "size-el-cap", "rss"), "size"),
            ["1503238554", "734003200", "3145728000", "1471152131"]
        );
        assert_eq!(
            col(items(&doc, "small-enc-desc", "rss"), "size"),
            ["1610612736", "2684354560", "3758096384", "4831838208"]
        );
        assert_eq!(col(items(&doc, "small-enc-size", "rss"), "size")[0], "1468006400");
        assert_eq!(
            col(items(&doc, "size-formats", "rss"), "size"),
            [
                "1294467072",
                "1610612736",
                "734003200",
                "4509715661",
                "3328599654",
                "0",
                "1048576",
                "536999887",
                "1610612736",
                "0",
                "1181116006",
                "0",
                "2362232013"
            ]
        );
        assert_eq!(col(items(&doc, "desc-most", "rss"), "size"), ["1610612736", "1610612736", "1610612736", "0", "0"]);
        assert_eq!(col(items(&doc, "no-size-zero", "rss"), "size"), ["0", "0", "0"]);
        assert_eq!(col(items(&doc, "no-size-default", "rss"), "size"), ["536870912"; 3]);
        assert_eq!(col(items(&doc, "default-frac", "rss"), "size"), ["524288"; 3]);
        assert_eq!(col(items(&doc, "default-with-sizes", "rss"), "size")[0], "1468006400");
        let seeders = items(&doc, "seeders-desc", "rss");
        assert_eq!(col(seeders, "attr:seeders"), ["12", "12", "0", "1", "1", "5", "0", "1", "1", "44"]);
        assert_eq!(col(seeders, "attr:peers"), ["24", "16", "20", "7", "1", "5", "0", "1", "1", "1"]);
        assert_eq!(col(items(&doc, "seeders-none", "rss"), "attr:seeders"), ["1"; 3]);
        let ez = items(&doc, "ezrss", "rss");
        assert_eq!(
            (col(ez, "attr:seeders"), col(ez, "attr:peers"), col(ez, "size")[0]),
            (vec!["10", "11", "12"], vec!["30", "31", "32"], "1468006400")
        );
        assert_eq!(col(ez, "attr:infohash")[0], "000000000000000000000000000000000000FEED");
        assert_eq!(col(items(&doc, "ezrss-dtd", "rss"), "attr:seeders"), ["10", "11", "12"]);
        assert_eq!(
            col(items(&doc, "magnet-link", "rss"), "attr:infohash")[0],
            "00000000000000000000000000000000020369CD"
        );
        assert_eq!(step(&doc, "magnet-link", "grab", None)["status"], 301);
        assert_eq!(col(items(&doc, "bad-date", "rss"), "title").len(), 2);
        let dates = items(&doc, "dates", "rss");
        assert_eq!(
            col(dates, "pubDate"),
            [
                "Mon, 10 Nov 2025 12:00:00 +0000",
                "Mon, 10 Nov 2025 12:00:00 +0000",
                "Mon, 10 Nov 2025 12:00:00 +0000",
                "Mon, 10 Nov 2025 06:30:00 +0000",
                "Mon, 10 Nov 2025 12:00:00 +0000",
                "Mon, 10 Nov 2025 20:00:00 +0000",
                "Mon, 10 Nov 2025 12:00:00 +0000",
                "Mon, 10 Nov 2025 12:00:00 +0000"
            ]
        );
        assert_eq!(col(items(&doc, "no-title", "rss"), "title"), ["Some.Show.S01E01.720p.HDTV.x264-GRP", "Unknown"]);
        assert_eq!(
            col(items(&doc, "entities", "rss"), "title"),
            [
                "Café & <Spécial> \"Quoted\"\u{a0}S01E01",
                "CData & <Raw> S01E02",
                "CtrlCharS01E03 &amp; Dash – ü",
                "  Spaced   Title  S01E04  ",
                "Undefined & Entity S01E05"
            ]
        );
        assert!(items(&doc, "modes-a", "rss").iter().all(|i| i["category"] == "8000"));
        assert_eq!(
            col(items(&doc, "shape-change", "changed"), "size"),
            ["0"; 3],
            "a feed that changes its shape is read with the one guessed at the add"
        );
        assert_eq!(uris(step(&doc, "shape-change", "test", None)), ["/feed.rss"]);
    }

    /// A failing feed after the add: a 500 asked three times, every failure Prowlarr's 429 to
    /// the app, 60 s of back-off (300 s for a 429 with `Retry-After: 120`), nothing asked while
    /// held, the feed asked again once it ran out.
    #[test]
    fn torrentrss_backs_off_as_prowlarr() {
        let doc = golden(Phase::Clocked);
        for (g, asked, backoff) in [("c-500", 3, 60), ("c-429-after", 1, 300), ("c-html", 1, 60), ("c-garbage", 1, 60)]
        {
            let failing = step(&doc, g, "search", Some("failing"));
            assert_eq!(
                (failing["status"].as_u64(), uris(failing).len(), failing["indexer_status"]["backoff_s"].as_i64()),
                (Some(429), asked, Some(backoff)),
                "{g}"
            );
            for case in ["held", "held-keyword"] {
                let s = step(&doc, g, "search", Some(case));
                assert_eq!((s["status"].as_u64(), uris(s).len()), (Some(429), 0), "{g} {case}");
            }
            let after = step(&doc, g, "search", Some("after"));
            assert_eq!((after["status"].as_u64(), uris(after).len()), (Some(200), 1), "{g}");
        }
    }
}
