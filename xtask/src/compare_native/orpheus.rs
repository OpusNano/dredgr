//! Orpheus: the model of its site and the case table in its golden, the third of the Gazelle base's
//! trackers, Redacted's protocol with three differences. As Prowlarr 2.7.0.5723's `Orpheus.cs`
//! and `Indexers/Definitions/Gazelle/GazelleApi.cs` speak it (read as data, custom-code rule): no
//! login; every request carries the API key as `Authorization: token <key>`; a search is `GET
//! <base>ajax.php?[artistname=..&][groupname=..&][year=..&]action=browse&order_by=time&order_way=desc
//! [&searchstr=..][&filter_cat[n]=1]` (no freeload filter) answering `{"status": "success",
//! "response": {"results": [..]}}`, a music group with its `torrents`, any other category one row
//! a group (`torrentId`, `size`, `category` on the group; its `groupTime` seconds, else a fuzzy
//! time); a file is `ajax.php?action=download&id=<id>[&usetoken=1]` with the same header.
//! `isFreeload` means nothing here. Movie and TV searches ask nothing. No account and no public
//! API page here: Gazelle's usual answers are assumed (a request without a valid key answered
//! `401` with `{"status": "failure", "error": "bad credentials"}`; numbers as numbers, the time
//! `yyyy-MM-dd HH:mm:ss`); the recording shows only what Prowlarr does with them.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "orpheus",
    implementation: "Orpheus",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

#[cfg(test)]
mod tests {
    use super::super::Phase;
    use super::super::dicmusic::tests::{ajax_facts_the_replay_skips, item};
    use super::super::lookup::{golden, step};
    use dredgr_engine::date::{FixedZone, Timestamp, format_local};

    /// Fake; the dashes keep it from looking like a secret to the pre-push check.
    const KEY: &str = "dredgr-ops-key-fake-0001";

    #[test]
    fn orpheus_golden_facts_the_replay_skips() {
        ajax_facts_the_replay_skips(&super::TRACKER, &format!("token {KEY}"));
    }

    /// The date of a non-music row whose `groupTime` carries a zone, an ISO date or `Yesterday`
    /// (which Prowlarr reads as the day it is asked, in the rig's zone).
    #[test]
    fn orpheus_group_times_the_replay_skips() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        for (g, want) in
            [("nm-time-zone", "Tue, 10 Nov 2026 12:34:56 +0100"), ("nm-time-iso", "Tue, 10 Nov 2026 12:34:00 +0100")]
        {
            assert_eq!(item(step(&doc, g, "search", Some(g)), 9501)["pubDate"], want, "{g}");
        }
        let yesterday = step(&doc, "nm-time-yesterday", "search", Some("nm-time-yesterday"));
        let asked = format_local(Timestamp(yesterday["at"].as_i64().expect("when it was asked")), &FixedZone(3600));
        assert_eq!(item(yesterday, 9501)["pubDate"], format!("{} 12:00:00 +0100", &asked[..16]));
    }
}
