//! Redacted: the model of its site and the case table in its golden, the second of the Gazelle
//! base's trackers. The protocol as Prowlarr 2.7.0.5723's `Redacted.cs` and
//! `Indexers/Definitions/Gazelle/GazelleApi.cs` speak it (read as data, custom-code rule): no
//! login; every request carries the API key as the `Authorization` header; a search is `GET
//! <base>ajax.php?action=browse&order_by=time&order_way=desc[&artistname=..][&groupname=..]
//! [&year=..][&searchstr=..][&filter_cat[n]=1][&freetorrent=4]` answering `{"status":
//! "success", "response": {"results": [..]}}`, a music group with its `torrents`, any other
//! category one row a group (`torrentId`, `size`, `category` on the group); a file is
//! `ajax.php?action=download&id=<id>[&usetoken=1]` with the same header. Movie and TV searches
//! ask nothing. No account and no public API page here: Gazelle's usual answers are assumed (a
//! request without a valid key answered `401` with `{"status": "failure", "error": "bad
//! credentials"}`; numbers as numbers, the time `yyyy-MM-dd HH:mm:ss`); the recording shows only
//! what Prowlarr does with them.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "redacted",
    implementation: "Redacted",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

#[cfg(test)]
mod tests {
    use super::super::dicmusic::tests::ajax_facts_the_replay_skips;

    /// Fake; the dashes keep it from looking like a secret to the pre-push check.
    const KEY: &str = "dredgr-red-key-fake-0001";

    #[test]
    fn redacted_golden_facts_the_replay_skips() {
        ajax_facts_the_replay_skips(&super::TRACKER, KEY);
    }
}
