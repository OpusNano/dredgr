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

    use super::super::Phase;
    use super::super::dicmusic::tests::{golden, items, step, upstream};

    fn col<'a>(items: &'a [Value], key: &str) -> Vec<&'a str> {
        items.iter().map(|i| i[key].as_str().unwrap_or("-")).collect()
    }

    /// What the replay does not compare of the add: that it fetches the feed twice (the shape's
    /// guess, then the test's search), with RSS's `Accept`.
    #[test]
    fn torrentrss_add_fetches_the_feed_twice() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        let add = step(&doc, "modes-a", "add", None);
        assert_eq!(upstream(add).len(), 2);
        assert_eq!(
            add["upstream"][0]["headers"],
            serde_json::json!([["accept", "application/rss+xml, text/rss+xml, application/xml, text/xml"]])
        );
    }

    /// The adds refused (also with `forceSave`: Prowlarr guesses the shape when it saves) and
    /// Prowlarr's message for each, which the replay does not compare.
    #[test]
    fn torrentrss_refuses_prowlarrs_feeds() {
        let doc = golden(&super::TRACKER, Phase::Cases);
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
            let message =
                |kind: &str| step(&doc, g, kind, None)["errors"][0]["errorMessage"].as_str().map(str::to_string);
            assert_eq!(message("force").as_deref(), Some(format!("{not_supported}{why}").as_str()), "{g}");
        }
        assert_eq!(
            step(&doc, "html", "add", None)["errors"][0]["errorMessage"].as_str(),
            Some("Indexer feed is not supported: Empty feed, cannot check if feed is parsable.")
        );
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
    }

    /// The fields the replay does not compare: sizes in the formats a description or element
    /// writes (K, M, G as powers of 1024, at most three decimals), seeders and peers from the
    /// description, dates with their zones, and the size of a feed that changes its shape (read
    /// with the one guessed at the add).
    #[test]
    fn torrentrss_reads_prowlarrs_fields() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        let rss = |g: &str, case: &str| items(step(&doc, g, "search", Some(case)));
        assert_eq!(
            col(rss("size-formats", "rss"), "size"),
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
        let seeders = rss("seeders-desc", "rss");
        assert_eq!(col(seeders, "attr:seeders"), ["12", "12", "0", "1", "1", "5", "0", "1", "1", "44"]);
        assert_eq!(col(seeders, "attr:peers"), ["24", "16", "20", "7", "1", "5", "0", "1", "1", "1"]);
        assert_eq!(
            col(rss("dates", "rss"), "pubDate"),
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
        assert_eq!(col(rss("shape-change", "changed"), "size"), ["0"; 3]);
    }
}
