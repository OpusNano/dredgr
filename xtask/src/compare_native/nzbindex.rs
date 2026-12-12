//! NZBIndex: the model of its API and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/NzbIndex.cs` speaks it (read as data, custom-code rule): a
//! public Usenet search engine, no login, an optional API key. A search is `GET
//! <base>api/search?max=<limit>[&key=<key>][&q=<term>][&p=<page>]` (Accept JSON), answered with
//! `{"data": {"content": [..]}}`, each collection's `id`, `name` (a post's subject, the title the
//! first quoted part less a file extension), `posted` (Unix seconds), `size` and `fileCount`; an
//! error as `{"error": true, "errorMessage": ..}`. A release's file is `<base>api/download/<id>.nzb`,
//! fetched and checked as an NZB by Prowlarr. The site was not visited (no traffic to a live
//! indexer): the answer's fields beyond what Prowlarr's reader takes (`poster`, `groups`,
//! `complete`, `totalElements`) and the NZB's markup are assumed.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "nzbindex",
    implementation: "NzbIndex",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &["accept"],
    preset: None,
    api_host: false,
};

#[cfg(test)]
mod tests {
    use super::super::Phase;
    use super::super::dicmusic::tests::{backoffs, golden, step, upstream};

    /// What the replay does not compare: the one request an accented term makes, that a limit of
    /// 0 asks nothing and a 401 twice, the protocol and redirect support stored with the
    /// indexer, the `location` of a grab's 301, the add's refusal text, the back-off of a 429.
    #[test]
    fn nzbindex_golden_facts_the_replay_skips() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        let get = |uri: &str| vec![("GET".to_string(), uri.to_string())];
        assert_eq!(upstream(step(&doc, "modes-a", "search", Some("q-accent"))), get("/api/search?max=100&q=ea"));
        assert!(upstream(step(&doc, "paging-zero", "search", Some("limit-zero"))).is_empty());
        assert_eq!(upstream(step(&doc, "e401", "search", Some("keyword"))).len(), 2);
        let stored = &step(&doc, "rows", "add", None)["stored"];
        assert_eq!(
            (
                stored["protocol"].as_str(),
                stored["supportsRedirect"].as_bool(),
                stored["capabilities"]["categories"].as_array().map(Vec::len)
            ),
            (Some("usenet"), Some(false), Some(0))
        );
        for g in ["rows", "grab-html", "grab-404", "grab-500"] {
            let headers = step(&doc, g, "grab", None)["headers"].as_array().expect("headers").clone();
            assert!(
                headers.iter().any(|h| h[0] == "location"
                    && h[1].as_str().is_some_and(|l| l.ends_with("/api/download/1001.nzb"))),
                "{g}"
            );
        }
        let refused = step(&doc, "add-api-error", "add", None);
        assert!(refused["errors"].to_string().contains("NZBIndex API error: Invalid API key"), "{refused}");
        backoffs(&golden(&super::TRACKER, Phase::Clocked), &[("c-429", 3600)]);
    }
}
