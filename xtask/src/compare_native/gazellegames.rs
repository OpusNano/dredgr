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

    fn search<'a>(doc: &'a Value, g: &str, case: &str) -> &'a Value {
        steps(doc, g, "search").into_iter().find(|s| s["case"] == case).unwrap_or_else(|| panic!("{g} {case}"))
    }

    fn uris(s: &Value) -> Vec<String> {
        s["upstream"]
            .as_array()
            .map(|u| u.iter().map(|x| x["uri"].as_str().unwrap_or("").to_string()).collect())
            .unwrap_or_default()
    }

    const SEARCH: &str =
        "/api.php?request=search&search_type=torrents&empty_groups=filled&order_by=time&order_way=desc";

    /// The requests: the add's test asks `quick_user`, then the RSS search; every search one
    /// request with the key as `X-API-Key`, the term's dots spaces, the platforms of the
    /// categories (the numbered ones not asked), sizes in MiB; an offset or a parameter the caps
    /// lack asks nothing; files with the passkey and no key.
    #[test]
    fn gazellegames_asks_prowlarrs_requests() {
        let doc = golden(Phase::Cases);
        let add = steps(&doc, "rows", "add")[0];
        assert_eq!(uris(add), ["/api.php?request=quick_user", SEARCH]);
        assert_eq!(
            add["upstream"][0]["headers"],
            serde_json::json!([["accept", "application/json"], ["x-api-key", KEY]])
        );
        let want: [(&str, &str, Vec<String>); 9] = [
            ("modes-a", "q-dots", vec![format!("{SEARCH}&searchstr=Some+Game+2010")]),
            ("modes-b", "tv-q", vec![format!("{SEARCH}&searchstr=Some+Show")]),
            ("modes-b", "imdb", vec![]),
            ("cats-a", "ps4", vec![format!("{SEARCH}&artistcheck[]=PlayStation+4")]),
            ("cats-a", "books", vec![SEARCH.to_string()]),
            ("paging", "offset-only", vec![]),
            ("sizes", "range", vec![format!("{SEARCH}&searchstr=Some+Game&sizesmall=5&sizeslarge=953")]),
            ("group-names", "keyword", vec![format!("{SEARCH}&groupname=Some+Game")]),
            (
                "freeleech",
                "keyword",
                vec![format!("{SEARCH}&searchstr=Some+Game&artistcheck[]=DOS&artistcheck[]=Windows&freetorrent=1")],
            ),
        ];
        for (g, case, expected) in want {
            assert_eq!(uris(search(&doc, g, case)), expected, "{g} {case}");
        }
        let grab = steps(&doc, "rows", "grab")[0];
        assert_eq!(
            uris(grab),
            [format!("/torrents.php?action=download&id=1002&authkey=prowlarr&torrent_pass={PASSKEY}")]
        );
        assert_eq!(grab["upstream"][0]["headers"], serde_json::json!([]));
    }

    /// Rows: newest first, the title `ReleaseTitle (Year) [Remaster Year] [Format Encoding /
    /// platforms / Language / Region / Miscellaneous / Trumpable] [DOX]`; a group without
    /// platforms takes its first torrent's category for all; links skipped.
    #[test]
    fn gazellegames_reads_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let rss = search(&doc, "rows", "rss");
        let items = rss["items"].as_array().expect("items");
        let ids: Vec<&str> =
            items.iter().map(|i| i["guid"].as_str().and_then(|g| g.rsplit('=').next()).unwrap_or("")).collect();
        assert_eq!(
            ids,
            ["1002", "1001", "1004", "1005", "1006", "1007", "1008", "1009", "1010", "1011", "1012", "1013"]
        );
        assert_eq!(
            items[0]["title"],
            "Some Game Update v1.2 (2010) [GOTY & Edition 2012] [Archive / Windows / English / Trumpable] [Update]"
        );
        assert_eq!(
            (items[7]["category"].as_str(), items[2]["attr:uploadvolumefactor"].as_str()),
            (Some("4010,100002"), Some("0"))
        );
        assert_eq!(items[9]["title"], " [Amiga 500 / English]");
    }

    /// The add refused when `quick_user` gives no passkey, `forceSave` or not; the test of a
    /// saved indexer does not change the passkey its links carry.
    #[test]
    fn gazellegames_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for g in ["user-401", "user-500", "user-failure", "user-status-upper", "user-blank-passkey", "user-notjson"] {
            assert_eq!(steps(&doc, g, "add")[0]["status"], 400, "{g}");
            assert_eq!(steps(&doc, g, "force")[0]["status"], 400, "{g}");
        }
        let grab = steps(&doc, "passkey-reset", "grab")[0];
        assert_eq!(
            (grab["status"].as_u64(), uris(grab)),
            (Some(500), vec![format!("/torrents.php?action=download&id=1002&authkey=prowlarr&torrent_pass={PASSKEY}")])
        );
    }
}
