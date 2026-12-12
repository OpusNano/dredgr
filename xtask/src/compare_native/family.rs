//! The rest of the AvistaZ family: CinemaZ, PrivateHD and ExoticaZ. Prowlarr 2.7.0.5723 builds each
//! on the AvistaZ base (`Indexers/Definitions/Avistaz/*.cs`): the same login, search request,
//! failures and rate limit as AvistaZ's (`avistaz.rs`, its model reused here); what differs is the
//! caps (CinemaZ: no TVDb or TMDb ids; ExoticaZ: keyword search only, eight categories with names),
//! the episode term (AvistaZ alone overrides it to send `E<ep>` without a season) and, for
//! ExoticaZ, the categories of a row (read from its `category` object's keys, not its type). So
//! each table has the modes, categories and rows where they differ, and the base's handshake and
//! failures once more to show they are AvistaZ's. No clocked groups: the back-off code is the
//! base's, recorded for AvistaZ. AnimeZ (own query, parser and an authenticated download) has its
//! own table (`animez.rs`), built from the same base.

use super::Tracker;

pub const CINEMAZ: Tracker = Tracker {
    name: "cinemaz",
    implementation: "CinemaZ",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};
pub const PRIVATEHD: Tracker = Tracker {
    name: "privatehd",
    implementation: "PrivateHD",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};
pub const EXOTICAZ: Tracker = Tracker {
    name: "exoticaz",
    implementation: "ExoticaZ",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::{Phase, Tracker, digest};
    use crate::rig;

    fn golden(t: &Tracker) -> Value {
        let path =
            rig::root().join(format!("verify/golden/prowlarr-{}/native/{}.json", rig::pin("PROWLARR_VERSION"), t.name));
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).expect("golden")).expect("JSON");
        assert_eq!(
            doc["digest"],
            digest(t, Phase::Cases).as_str(),
            "the model changed: `cargo xt compare native {}`",
            t.name
        );
        doc
    }

    fn group<'a>(doc: &'a Value, name: &str) -> &'a Value {
        doc["groups"]
            .as_array()
            .expect("groups")
            .iter()
            .find(|g| g["name"] == name)
            .unwrap_or_else(|| panic!("no group {name}"))
    }

    fn search<'a>(doc: &'a Value, g: &str, case: &str) -> &'a Value {
        group(doc, g)["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .find(|s| s["step"] == "search" && s["case"] == case)
            .unwrap_or_else(|| panic!("{g} {case}"))
    }

    /// Prowlarr's status for a `category` that is null, a list, or has a number for a key, where
    /// dredgr's search lists the row (`LEFT_OUT_WHERE_PROWLARR_FAILS`): the replay compares none.
    #[test]
    fn exoticaz_reads_categories_from_the_keys() {
        let doc = golden(&super::EXOTICAZ);
        for case in ["cat-null", "cat-list", "cat-number-key"] {
            assert_eq!(search(&doc, case, case)["status"], 429, "{case}");
        }
    }

    /// The message Prowlarr gives for a login the site refuses: the replay does not compare it.
    #[test]
    fn the_family_shares_avistazs_handshake_and_failures() {
        for t in [&super::CINEMAZ, &super::PRIVATEHD, &super::EXOTICAZ] {
            let doc = golden(t);
            let refused = group(&doc, "auth401")["steps"]
                .as_array()
                .expect("steps")
                .iter()
                .find(|s| s["step"] == "add")
                .unwrap_or_else(|| panic!("{} auth401 add", t.name));
            assert_eq!(
                (refused["status"].as_u64(), refused["errors"][0]["errorMessage"].as_str()),
                (Some(400), Some("Invalid username or password.")),
                "{}",
                t.name
            );
        }
    }
}
