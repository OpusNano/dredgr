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
    use serde_json::Value;

    use super::super::{Phase, digest};
    use crate::rig;

    fn golden(phase: Phase) -> (String, Value) {
        let path = rig::root().join(format!(
            "verify/golden/prowlarr-{}/native/{}.json",
            rig::pin("PROWLARR_VERSION"),
            phase.stem(&super::TRACKER)
        ));
        let text = std::fs::read_to_string(path).expect("golden");
        let doc: Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(
            doc["digest"],
            digest(&super::TRACKER, phase).as_str(),
            "the model changed: `cargo xt compare native headphones`"
        );
        (text, doc)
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
        s["upstream"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|u| format!("{} {}", u["method"].as_str().unwrap_or(""), u["uri"].as_str().unwrap_or("")))
            .collect()
    }

    /// The key the goldens name is the one dredgr sends, and they hold it only by name.
    #[test]
    fn the_app_key_is_dredgrs_and_named() {
        assert_eq!(super::APP_KEY, dredgr_native::headphones::APP_KEY);
        for phase in [Phase::Cases, Phase::Clocked] {
            let (text, _) = golden(phase);
            assert!(!text.contains(super::APP_KEY) && text.contains("apikey={HEADPHONES_APP_KEY}"), "{phase:?}");
        }
    }

    /// Every search one GET of the app's categories, the key, the term, limit and offset, the
    /// credentials as Basic; TV, film, book, an artist, an unmapped category: nothing asked.
    #[test]
    fn headphones_asks_as_prowlarr() {
        let (_, doc) = golden(Phase::Cases);
        let base = "GET /api?t=search&extended=1";
        for (g, case, rest) in [
            ("modes-a", "rss", "&apikey={HEADPHONES_APP_KEY}&"),
            ("modes-a", "q-plus", "&apikey={HEADPHONES_APP_KEY}&q=AC%2520DC"),
            ("cats", "audio", "&cat=3000&apikey={HEADPHONES_APP_KEY}&q=Album"),
            ("cats", "mixed", "&cat=2000,3010&apikey={HEADPHONES_APP_KEY}&q=Album"),
            ("paging", "offset-zero", "&apikey={HEADPHONES_APP_KEY}&q=Album&offset=0"),
            ("paging", "limit-zero", "&apikey={HEADPHONES_APP_KEY}&q=Album"),
        ] {
            assert_eq!(uris(step(&doc, g, "search", Some(case))), [format!("{base}{rest}")], "{g} {case}");
        }
        for (g, case) in [
            ("modes-other", "tv-q"),
            ("modes-other", "movie-q"),
            ("modes-other", "book-q"),
            ("modes-music", "music-artist"),
            ("cats", "unmapped-audio"),
            ("cats", "custom"),
        ] {
            assert!(uris(step(&doc, g, "search", Some(case))).is_empty(), "{g} {case}: not asked");
        }
        let odd = step(&doc, "creds-odd", "search", Some("keyword"));
        let auth = odd["upstream"][0]["headers"]
            .as_array()
            .expect("headers")
            .iter()
            .find(|h| h[0] == "authorization")
            .map(|h| h[1].clone());
        assert_eq!(auth, Some(Value::from("Basic IGRyZWRnciB1c2VyIDpww6Rzczp34oKscmQg5pel")), "UTF-8, untrimmed");
        assert_eq!(uris(step(&doc, "e401", "search", Some("keyword"))).len(), 2, "a 401 asked twice");
    }

    /// Answers: Usenet releases; grabs sent to the enclosure (301), never fetched; an HTTP error
    /// naming XML read as a feed; error 100 a minute's back-off, the request limit an hour's.
    #[test]
    fn headphones_answers_as_observed() {
        let (_, doc) = golden(Phase::Cases);
        let stored = &step(&doc, "rows", "add", None)["stored"];
        assert_eq!((stored["protocol"].as_str(), stored["supportsRedirect"].as_bool()), (Some("usenet"), Some(false)));
        for g in ["rows", "grab-html", "grab-401", "grab-500"] {
            let grab = step(&doc, g, "grab", None);
            assert_eq!((grab["status"].as_u64(), uris(grab).len()), (Some(301), 0), "{g}");
        }
        assert_eq!(
            step(&doc, "e403-xml-feed", "search", Some("keyword"))["items"].as_array().map(Vec::len),
            Some(1),
            "a 403's feed read"
        );
        let (_, clock) = golden(Phase::Clocked);
        assert_eq!(step(&clock, "c-error-100", "search", Some("limited"))["indexer_status"]["backoff_s"], 60);
        assert_eq!(step(&clock, "c-error-limit", "search", Some("limited"))["indexer_status"]["backoff_s"], 3600);
    }
}
