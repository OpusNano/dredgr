//! TorrentPotato: the model of its API and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/TorrentPotato/*.cs` speaks it (read as data, custom-code
//! rule): CouchPotato's torrent provider API, no site of its own (the indexer's address is the
//! API URL, `{BASE}api/potato` here), no login. A search is `GET <API URL>?passkey=..&user=..
//! [&imdbid=tt..]&search=<term>`, answered with `{"results": [..], "total_results": n}` or
//! `{"error": ".."}`, each result's `release_name`, `torrent_id`, `details_url`,
//! `download_url`, `imdb_id`, `freeleech`, `type`, `size` (MB), `leechers`, `seeders` and
//! `publish_date`. No live provider was asked (no traffic to a live tracker): the dates'
//! form (`yyyy-MM-dd HH:mm:ss`, CouchPotato's), the extra fields and the error's text are
//! assumed; the recording shows what Prowlarr does with them.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "torrentpotato",
    implementation: "TorrentPotato",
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
            "the model changed: `cargo xt compare native torrentpotato`"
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

    fn uris(s: &Value) -> Vec<String> {
        s["upstream"].as_array().into_iter().flatten().map(|u| u["uri"].as_str().unwrap_or("").to_string()).collect()
    }

    /// Every basic or movie search one GET of the API URL (its own query kept, a trailing slash
    /// too) with the key, the user, a movie's IMDb id and the term trimmed only, all as
    /// `Uri.EscapeDataString` writes them (a space `%20` when there is no term); TV, music, book
    /// searches, a parameter or category the caps lack ask nothing; redirects not followed.
    #[test]
    fn torrentpotato_asks_as_prowlarr() {
        let doc = golden(Phase::Cases);
        let at = |rest: &str| format!("/api/potato?passkey=pk-fake-0001&user=dredgr-user{rest}");
        for (g, kind, case, uri) in [
            ("modes-a", "add", None, at("&search=%20")),
            ("modes-a", "search", Some("spaces"), at("&search=lead%20%20and%20%20%20trail")),
            ("modes-a", "search", Some("q-tab"), at("&search=Some%09Movie-Name%3A%20S.H.I.E.L.D%27s")),
            ("modes-movie", "search", Some("movie-imdb-q"), at("&imdbid=tt15239678&search=Dune")),
            ("modes-movie", "search", Some("movie-imdb-short"), at("&imdbid=tt0001234&search=%20")),
            ("url-root", "search", Some("keyword"), "/?passkey=pk-fake-0001&user=dredgr-user&search=Dune".into()),
            (
                "url-slash",
                "search",
                Some("keyword"),
                "/api/potato/?passkey=pk-fake-0001&user=dredgr-user&search=Dune".into(),
            ),
            (
                "url-query",
                "search",
                Some("keyword"),
                "/api/potato?format=json&passkey=pk-fake-0001&user=dredgr-user&search=Dune".into(),
            ),
            (
                "url-chars",
                "search",
                Some("keyword"),
                "/api/potato?passkey=pk%3Dfake%3F%26%231&user=me%20%26%20you%2B1%2F%C3%A9&search=Dune".into(),
            ),
            ("redirect-away", "search", Some("keyword"), at("&search=Dune")),
        ] {
            assert_eq!(uris(step(&doc, g, kind, case)), [uri], "{g} {case:?}");
        }
        for (g, case) in [
            ("modes-movie", "movie-year"),
            ("modes-movie", "movie-tmdb"),
            ("modes-other", "tv-q"),
            ("modes-other", "music"),
            ("modes-other", "book"),
            ("cats", "movies-hd"),
            ("cats", "custom"),
        ] {
            assert!(uris(step(&doc, g, "search", Some(case))).is_empty(), "{g} {case}: not asked");
        }
    }

    /// Answers: anything but 200 fails (a redirect too), whatever the content type; no body,
    /// null, `{}` or no `results` no releases; an `error` (empty too, not null) fails; Newtonsoft's
    /// conversions fail the search on a value it cannot take, where dredgr leaves the row out.
    #[test]
    fn torrentpotato_answers_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, status, items) in [
            ("e204", 429, 0),
            ("redirect-away", 429, 0),
            ("text-plain", 200, 1),
            ("empty-body", 200, 0),
            ("null-body", 200, 0),
            ("results-null", 200, 0),
            ("results-object", 429, 0),
            ("error", 429, 0),
            ("error-empty", 429, 0),
            ("error-null", 200, 1),
            ("total-text", 429, 0),
            ("result-null", 429, 0),
            ("trailing-comma", 200, 1),
            ("bom", 200, 1),
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), s["items"].as_array().map_or(0, Vec::len)), (Some(status), items), "{g}");
        }
        for (g, status) in [
            ("seeders-text", 200),
            ("seeders-float", 429),
            ("size-float", 200),
            ("date-empty", 200),
            ("date-number", 429),
            ("date-text", 429),
            ("link-null", 429),
            ("link-relative", 500),
            ("freeleech-text", 429),
            ("key-case", 200),
        ] {
            assert_eq!(step(&doc, g, "search", Some(g))["status"], status, "{g}");
        }
        let rows = step(&doc, "rows", "search", Some("keyword"))["items"].as_array().cloned().unwrap_or_default();
        let dates: Vec<&str> = rows.iter().map(|i| i["pubDate"].as_str().unwrap_or("")).collect();
        assert_eq!(
            dates[..2],
            ["Wed, 01 Jan 2031 00:00:00 +0000", "Sun, 12 May 2024 09:30:00 +0000"],
            "newest first, UTC"
        );
        let first = &rows[1];
        assert!(
            first["guid"].as_str().is_some_and(|g| g.starts_with("potato-http") && g.ends_with("/dl/2.torrent")),
            "a file's GUID its link: {}",
            first["guid"]
        );
        assert_eq!(
            (first["size"].as_str(), first["attr:peers"].as_str()),
            (Some("21474000000"), Some("150")),
            "MB as 10^6 bytes; peers the sum"
        );
        assert!(
            rows.iter().any(|i| i["guid"].as_str().is_some_and(|g| g.len() == 47 && g.starts_with("potato-0"))),
            "a magnet's GUID its hash"
        );
        let huge = &step(&doc, "size-huge", "search", Some("size-huge"))["items"][2];
        assert_eq!(huge["size"], "2840986850385985536", "MB times 10^6 wrapped at 64 bits");
    }
}
