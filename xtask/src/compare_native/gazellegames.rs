//! GazelleGames: the model of its JSON API and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/GazelleGames.cs` speaks it (not the Gazelle base): no login;
//! every request carries the API key as `X-API-Key`; the test first asks
//! `api.php?request=quick_user` for the user's passkey, which the file links carry
//! (`torrents.php?action=download&id=<id>&authkey=prowlarr&torrent_pass=<passkey>`); a search is
//! `GET <base>api.php?request=search&search_type=torrents&empty_groups=filled&order_by=time
//! &order_way=desc[&searchstr=..|&groupname=..][&artistcheck[]=<platform>..][&freetorrent=1]
//! [&sizesmall=..][&sizeslarge=..]`, answered `{"status": "success", "response": {<group id>:
//! {"Artists": [..], "Torrents": {<torrent id>: {..}}, "Year": ..}}}` (`[]` for none). No account
//! and no page of the site: its answer to a wrong key (401 with a failure object), the fields
//! Prowlarr does not read and the time without a zone are assumed.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "gazellegames",
    implementation: "GazelleGames",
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

    const KEY: &str = "dredgr-ggn-key-fake-0001";

    /// The passkey the site gives the user, and the one after a reset.
    const PASSKEY: &str = "dredgr-ggn-pass-fake-0001";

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
            "the model changed: `cargo xt compare native gazellegames`"
        );
        doc
    }

    fn steps<'a>(doc: &'a Value, g: &str, kind: &str) -> Vec<&'a Value> {
        let group = doc["groups"]
            .as_array()
            .expect("groups")
            .iter()
            .find(|x| x["name"] == g)
            .unwrap_or_else(|| panic!("no group {g}"));
        group["steps"].as_array().expect("steps").iter().filter(|s| s["step"] == kind).collect()
    }

    fn uris(s: &Value) -> Vec<String> {
        s["upstream"]
            .as_array()
            .map(|u| u.iter().map(|x| x["uri"].as_str().unwrap_or("").to_string()).collect())
            .unwrap_or_default()
    }

    /// The request headers (the replay compares none): the key as `X-API-Key` on the add's test,
    /// none on the file.
    #[test]
    fn gazellegames_asks_prowlarrs_requests() {
        let doc = golden(Phase::Cases);
        assert_eq!(
            steps(&doc, "rows", "add")[0]["upstream"][0]["headers"],
            serde_json::json!([["accept", "application/json"], ["x-api-key", KEY]])
        );
        assert_eq!(steps(&doc, "rows", "grab")[0]["upstream"][0]["headers"], serde_json::json!([]));
    }

    /// The link of a file after the passkey was reset: Prowlarr's request is refused (500) and
    /// dredgr's is not (`DIFFERENT_GRABS`), so the replay does not compare it.
    #[test]
    fn gazellegames_fails_as_observed() {
        let doc = golden(Phase::Cases);
        let grab = steps(&doc, "passkey-reset", "grab")[0];
        assert_eq!(
            (grab["status"].as_u64(), uris(grab)),
            (Some(500), vec![format!("/torrents.php?action=download&id=1002&authkey=prowlarr&torrent_pass={PASSKEY}")])
        );
    }
}
