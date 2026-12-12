//! M-Team - TP: the model of its API and the case table in its golden. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/MTeamTp.cs` speaks it: no login; the API at another host than the site,
//! `https://api.<the address past its first dot>` ([`super::api_of`]); every search is `POST
//! /api/torrent/search` with the API key in an `x-api-key` header, a fixed browser user agent and a
//! JSON body (`mode` normal or adult, `categories`, `discount`, `imdb`, `keyword`, `pageNumber`,
//! `pageSize`); a basic search asks twice, the normal torrents and the adult ones. The answer
//! `{"code", "message", "data": {"data": [..]}}` read by System.Text.Json, every count and id a
//! string; a message other than `SUCCESS` with no torrents a failure. A grab is a `POST
//! /api/torrent/genDlToken?id=<id>` whose answer's `data` is the file's address, then that file. No
//! account and no public API page here: the answer's shape (strings for numbers, `status` holding
//! the counts and the date, `code` and `message` beside `data`) is assumed from Prowlarr's classes
//! and the API's public clients' descriptions; the recording shows only what Prowlarr does with it.
//!
//! The API key is fake.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "mteamtp",
    implementation: "MTeamTp",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &["user-agent"],
    preset: None,
    api_host: true,
};

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::Phase;
    use super::super::dicmusic::tests::{backoffs, golden, statuses, step};

    const FILE: &str = "api/rss/dlv2";

    const KEY: &str = "dredgr-apikey-fake-0000-0002";

    const TOKEN: &str = "api/torrent/genDlToken";

    const AGENT: &str =
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/87.0.4280.88 Safari/537.35";

    /// What the replay does not compare: the headers of Prowlarr's requests (a search with the
    /// key and the agent; the token asked with the key, the file with the agent only), their
    /// statuses, the pagination stored with the indexer, the back-off of a failure.
    #[test]
    fn mteamtp_golden_facts_the_replay_skips() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        let search = &step(&doc, "modes-a", "search", Some("rss"))["upstream"][0];
        assert_eq!(
            search["headers"],
            json!([
                ["accept", "application/json"],
                ["x-api-key", KEY],
                ["user-agent", AGENT],
                ["content-type", "application/json"]
            ])
        );
        let grab = step(&doc, "rows", "grab", None);
        assert_eq!(statuses(grab), [200, 200]);
        assert_eq!(
            grab["upstream"][0]["headers"],
            json!([["accept", "application/json"], ["x-api-key", KEY], ["user-agent", AGENT]])
        );
        assert_eq!(grab["upstream"][0]["uri"], format!("/{TOKEN}?id=5102"));
        assert_eq!(grab["upstream"][1]["headers"], json!([["user-agent", AGENT]]));
        assert_eq!(grab["upstream"][1]["uri"], format!("/{FILE}?sign=dredgr-sign-fake&t=1&tid=5101&uid=1"));
        assert_eq!(step(&doc, "modes-a", "add", None)["stored"]["supportsPagination"], false);
        let clock = golden(&super::TRACKER, Phase::Clocked);
        backoffs(&clock, &[("c-401", 60), ("c-429", 3600), ("c-429-after", 300), ("c-503", 60), ("c-message", 60)]);
    }
}
