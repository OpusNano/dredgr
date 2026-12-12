//! HDBits: the model of its API and the case table in its golden. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/HDBits/*.cs` speaks it: no login; every search is `POST
//! <base>api/torrents` with a JSON body holding the user name and passkey, the term or ids, the
//! filters (category, codec, medium, origin) and `limit`/`page`; the answer `{"status": 0, "data":
//! [torrents]}`, a status other than 0 a failure with its `message`; 403 the site's query limit. A
//! file is `download.php?id=<id>&passkey=<passkey>`, fetched as linked. The answer's shape (field
//! names, the `added` date with `+0000`) from Prowlarr's classes and HDBits' public API page as
//! Prowlarr's classes name it; no account: a refused passkey's answer (status 5, "auth failed") is
//! assumed.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "hdbits",
    implementation: "HDBits",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::Phase;
    use super::super::dicmusic::tests::{backoffs, golden, step};

    /// What the replay does not compare: the headers of Prowlarr's request, the text of the
    /// refused test of an add, the back-off of a failure.
    #[test]
    fn hdbits_golden_facts_the_replay_skips() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        let s = step(&doc, "modes-a", "search", Some("spaces"));
        assert_eq!(
            s["upstream"][0]["headers"],
            json!([["accept", "application/json"], ["content-type", "application/json"]])
        );
        assert!(
            step(&doc, "test-fails", "add", None)["errors"][0]["errorMessage"]
                .as_str()
                .is_some_and(|m| m.contains("AuthFailed: Invalid authentication credentials"))
        );
        let clock = golden(&super::TRACKER, Phase::Clocked);
        backoffs(
            &clock,
            &[
                ("c-403", 3600),
                ("c-403-after", 3600),
                ("c-429-after", 300),
                ("c-503", 60),
                ("c-status-5", 60),
                ("c-status-1", 60),
            ],
        );
    }
}
