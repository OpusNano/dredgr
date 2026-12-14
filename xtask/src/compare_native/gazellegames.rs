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

    use super::super::Phase;
    use super::super::lookup::{all, golden};

    const KEY: &str = "dredgr-ggn-key-fake-0001";

    const PASSKEY: &str = "dredgr-ggn-pass-fake-0001";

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
        let doc = golden(&super::TRACKER, Phase::Cases);
        assert_eq!(
            all(&doc, "rows", "add")[0]["upstream"][0]["headers"],
            serde_json::json!([["accept", "application/json"], ["x-api-key", KEY]])
        );
        assert_eq!(all(&doc, "rows", "grab")[0]["upstream"][0]["headers"], serde_json::json!([]));
    }

    /// The link of a file after the passkey was reset: Prowlarr's request is refused (500) and
    /// dredgr's is not (`DIFFERENT_GRABS`), so the replay does not compare it.
    #[test]
    fn gazellegames_fails_as_observed() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        let grab = all(&doc, "passkey-reset", "grab")[0];
        assert_eq!(
            (grab["status"].as_u64(), uris(grab)),
            (Some(500), vec![format!("/torrents.php?action=download&id=1002&authkey=prowlarr&torrent_pass={PASSKEY}")])
        );
    }
}
