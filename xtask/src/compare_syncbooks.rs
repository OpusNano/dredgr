//! `cargo xt compare syncbooks`: what the pinned Prowlarr's application sync writes into the
//! pinned Mylar, recorded as `cargo xt compare sync` records it for the *arr apps
//! (`compare_sync::record`, from the scenario stored in the golden).
//!
//! Mylar's API (`GET /api?cmd=…&apikey=…`) lists, adds, changes and deletes Newznab and Torznab
//! providers; after each step the golden keeps its `listProviders` answer. The sites' caps cover
//! books, audiobooks, magazines and comics, Usenet with the same, and TV only; the steps are
//! `syncmore`'s, a provider the user made in Mylar, and last a rename to a name with ", " in it
//! (Mylar stores providers joined with ", ").

use crate::rig;

pub fn run() -> bool {
    crate::compare_sync::record("syncbooks", "sync/syncbooks.json", rig::Range::SyncBooks)
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    #[test]
    fn the_golden_is_scrubbed_and_complete() {
        let golden = crate::compare_sync::replay::golden("syncbooks.json", "syncbooks");
        let text = golden.to_string();
        let hex_run = text.as_bytes().split(|b| !b.is_ascii_hexdigit()).map(<[u8]>::len).max().unwrap_or(0);
        assert!(hex_run < 32, "a {hex_run}-digit hex run in the golden: an API key left in?");
        assert!(text.contains("prov_apikey={PROWLARR_KEY}") && text.contains("apikey={MYLAR_KEY}"));
        let steps = golden["steps"].as_array().expect("steps");
        assert!(steps.len() >= 15, "{} steps", steps.len());
        assert!(steps[0]["mylar"]["success"] == true, "Mylar's providers in the first step: {}", steps[0]["mylar"]);
        let to_mylar: Vec<&Value> =
            steps.iter().flat_map(|s| s["sent_to_apps"].as_array().into_iter().flatten()).collect();
        for cmd in ["addProvider", "changeProvider", "delProvider"] {
            assert!(
                to_mylar.iter().any(|r| r["path"].as_str().is_some_and(|p| p.contains(&format!("cmd={cmd}")))),
                "no {cmd}"
            );
        }
        let mappings = golden["mappings"].as_array().expect("mappings");
        assert!(mappings.iter().any(|m| m["appId"] == 1), "no mapping of Mylar's: {mappings:?}");
    }
}
