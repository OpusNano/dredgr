//! IPTorrents: the model of its pages and the case table in its golden. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/IPTorrents.cs` speaks it: no login; the user's browser cookie (a setting)
//! and user agent (a setting) on every request; a search is `GET
//! <base>t?<cat>=&..[&free=on][&o=<sort>][&q=+(<imdb>)&qf=all][&q=+(<term>)][&p=<page>]`, answered
//! with an HTML page whose `table#torrents` holds the rows. A page without `lout.php` (the logout
//! link) is a refused cookie. Rows: the title link `a.hv`, the file link
//! `a[href^="/download.php/"]`, `div.sub` (`<tags> | <time ago> by <uploader>`), the category
//! icon's link `?<id>` in the first cell, size, files, snatches, seeders and leechers in cells
//! found by the header's `Sort by ..` texts or by position. No account and no public page of the
//! site: the markup beyond what Prowlarr's parser reads is assumed.
//!
//! The cookie is fake.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "iptorrents",
    implementation: "IPTorrents",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &["cookie", "user-agent"],
    preset: None,
    api_host: false,
};

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::{Phase, digest};
    use crate::rig;

    const COOKIE: &str = "uid=1234567; pass=dredgr-pass-fake-0000-0001";

    const AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) dredgr-test/1.0";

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
            "the model changed: `cargo xt compare native iptorrents`"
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

    fn header<'a>(u: &'a Value, name: &str) -> Option<&'a str> {
        u["headers"].as_array().expect("headers").iter().find(|h| h[0] == name).and_then(|h| h[1].as_str())
    }

    /// The searches: one `q` for an id and a term, `*` after a season alone, categories as keys
    /// without values, the sort order on searches only, the page; the cookie's pairs and the
    /// agent on searches, the cookie alone on files.
    #[test]
    fn iptorrents_asks_prowlarrs_queries() {
        let doc = golden(Phase::Cases);
        let want: &[(&str, &str, &str)] = &[
            ("modes-a", "spaces", "/t?q=%2B(lead++and+++trail)"),
            (
                "modes-a",
                "movie-q-special",
                "/t?q=%2B(Caf%C3%A9+%26+co+%2B1+%22quoted%22+a%E2%80%99b%E2%80%93c+100%25+x_y)",
            ),
            ("modes-b", "movie-imdb-q", "/t?q=%2B(tt0111161)%2C%2B(Some+Film)&qf=all"),
            ("modes-c", "tv-season", "/t?q=%2B(Some+Show+S01*)"),
            ("modes-d", "tv-imdb-only", "/t?q=%2B(tt0320037)%2C%2B(S01E02)&qf=all"),
            ("cats-a", "movies-hd", "/t?89="),
            ("paging", "limit-offset", "/t?p=3"),
            ("sort-3", "keyword", "/t?o=completed&q=%2B(film)"),
            ("sort-3", "rss", "/t"),
            (
                "freeleech",
                "keyword",
                "/t?72=&87=&77=&101=&89=&90=&96=&6=&48=&54=&62=&38=&68=&20=&7=&100=&free=on&q=%2B(film)",
            ),
        ];
        for (g, case, uri) in want {
            let s = step(&doc, g, "search", Some(case));
            assert_eq!(s["upstream"][0]["uri"], *uri, "{g} {case}");
            assert_eq!(header(&s["upstream"][0], "user-agent"), Some(AGENT), "{g} {case}");
        }
        assert_eq!(
            header(&step(&doc, "cookie-repeat", "search", Some("rss"))["upstream"][0], "cookie"),
            Some("pass=dredgr-pass-fake-0000-0001; uid=1")
        );
        assert_eq!(
            header(&step(&doc, "cookie-equals", "search", Some("rss"))["upstream"][0], "cookie"),
            Some("cf=a=b==; pass=dredgr-pass-fake-0000-0001")
        );
        let grab = &step(&doc, "cookie-spaces", "grab", None)["upstream"][0];
        assert_eq!(header(grab, "cookie"), Some(COOKIE));
        assert_ne!(header(grab, "user-agent"), Some(AGENT));
    }

    /// Failures: a page without `lout.php` is a refused cookie whatever its status (a generic
    /// back-off, even for a 429); with it a 429 is an hour, a 403 or 404 a page without rows;
    /// redirects followed; rows without the category icon, the description or the file link,
    /// a time-ago text with an unknown unit, and counts above 2^31 fail the search.
    #[test]
    fn iptorrents_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, status, asks) in [
            ("e429", 429, 1),
            ("e403-lout", 200, 1),
            ("e500", 429, 3),
            ("lout-case", 429, 1),
            ("redirect-page", 200, 2),
            ("redirect-login", 429, 2),
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!(
                (s["status"].as_u64(), s["upstream"].as_array().map(Vec::len)),
                (Some(status), Some(asks)),
                "{g}"
            );
        }
        for g in [
            "cat-text",
            "cat-path",
            "sub-none",
            "ago-date",
            "files-big",
            "seeders-big",
            "download-none",
            "download-relative",
        ] {
            assert_eq!(step(&doc, g, "search", Some(g))["status"], 429, "{g}");
        }
        let clock = golden(Phase::Clocked);
        for (g, backoff) in [
            ("c-logged-out", 60),
            ("c-429", 60),
            ("c-429-lout", 3600),
            ("c-429-after", 300),
            ("c-503-lout", 60),
            ("c-cat-text", 60),
        ] {
            assert_eq!(
                step(&clock, g, "search", Some("limited"))["indexer_status"]["backoff_s"].as_i64(),
                Some(backoff),
                "{g}"
            );
        }
    }
}
