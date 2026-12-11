//! Simurg: the model of its site and the case table in its golden, recorded against Jackett only (Prowlarr
//! has no indexer for it). The protocol as Jackett 0.25.103's `Simurg.cs` and its
//! `GazelleTracker.cs` speak it (read as data, custom-code rule): no login; every request
//! carries the API key as `Authorization: token <key>`; a search is `GET <base>ajax.php?
//! action=browse&order_by=time&order_way=desc[&searchstr=..][&filter_cat[n]=1]` answering
//! `{"status": "success", "response": {"results": [..]}}`, a group with its `torrents` or one
//! row a group; categories `3` E-Books, `4` Audiobooks, `7` Comics, `8` Magazines named in the
//! rows (the torrent's, else the group's), else told by the format; a file is
//! `ajax.php?action=download[&usetoken=1]&id=<id>` with the same header. No account and no
//! public API page here: Gazelle's usual answers are assumed (a request without a valid key
//! answered `401` with `{"status": "failure", "error": "bad credentials"}`; numbers as numbers,
//! the time `yyyy-MM-dd HH:mm:ss`); the recording shows only what Jackett does with them.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "simurg",
    implementation: "Simurg",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};
