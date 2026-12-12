//! Headphones VIP: the model of its API and the case table in its golden. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/Headphones/` speaks it: a private Usenet indexer for music with a Newznab
//! API behind HTTP Basic credentials (the user's username and password) and a fixed application
//! key, Headphones' own (not the user's). A search is `GET
//! <base>api?t=search&extended=1[&cat=..]&apikey=<app key>[&q=..][&limit=..][&offset=..]` answered
//! with a Newznab RSS feed; a release's file is the item's enclosure, fetched with the credentials.
//! The site was not visited: its feed is assumed to be a Newznab server's (newznab-tmux's shape:
//! `newznab:attr` size, category, usenetdate, grabs, files; the guid a permalink to its details
//! page).

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "headphones",
    implementation: "Headphones",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &["accept", "authorization"],
    preset: None,
    api_host: false,
};

/// Headphones' public application key, as Prowlarr sends it (`dredgr_native::headphones::APP_KEY`,
/// the test below holds them equal): named in the goldens (`APP_KEYS`).
pub(super) const APP_KEY: &str = "964d601959918a578a670984bdee9357";

#[cfg(test)]
mod tests {
    use super::super::Phase;
    use super::super::dicmusic::tests::{backoffs, golden, step};

    /// The key the goldens name is the one dredgr sends, and they hold it only by name.
    #[test]
    fn the_app_key_is_dredgrs_and_named() {
        assert_eq!(super::APP_KEY, dredgr_native::headphones::APP_KEY);
        for phase in [Phase::Cases, Phase::Clocked] {
            let text = golden(&super::TRACKER, phase).to_string();
            assert!(!text.contains(super::APP_KEY) && text.contains("apikey={HEADPHONES_APP_KEY}"), "{phase:?}");
        }
    }

    /// What the replay does not compare: the protocol and redirect support stored with the
    /// indexer, and the back-off of error 100 and of the request limit.
    #[test]
    fn headphones_golden_facts_the_replay_skips() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        let stored = &step(&doc, "rows", "add", None)["stored"];
        assert_eq!((stored["protocol"].as_str(), stored["supportsRedirect"].as_bool()), (Some("usenet"), Some(false)));
        let clock = golden(&super::TRACKER, Phase::Clocked);
        backoffs(&clock, &[("c-error-100", 60), ("c-error-limit", 3600)]);
    }
}
