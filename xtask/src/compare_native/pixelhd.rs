//! PiXELHD: the model of its pages and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/PixelHD.cs` speaks it (read as data, custom-code rule): no
//! login, the user's browser cookie and its user agent (settings) on every search, never a check
//! of being logged in; every search is `GET <base>torrents.php?order_by=time&order_way=desc`, an
//! IMDb id `imdbid=<tt..>` and the term `groupname=<term>` after it; movies and plain searches
//! only; pages read as UTF-8. Groups: every `div.browsePoster`, its name the text of the `strong`
//! holding the `View Torrent` link (` ]` made `]`), its IMDb id from the last part of its
//! `imdb.com/title/tt` link; its rows every `tr.group_torrent` holding a `torrents.php?id=` link
//! (the title, the details), the `torrents.php?action=download` link the file; cells by
//! position: the date (`span[class=time]`'s `title`, `MMM dd yyyy, HH:mm`, else the cell's text
//! as time ago) third, size fourth, snatches sixth, seeders and leechers seventh and eighth.
//! Every torrent is Movies and Movies/HD, free, ratio 1, 72 h. No account and no public page
//! here: the markup beyond what Prowlarr's parser reads is a Gazelle site's, assumed.
//!
//! The cookie and the passkeys are fake; their dashes keep them from looking like secrets to the
//! pre-push check.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "pixelhd",
    implementation: "PixelHD",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &["cookie", "user-agent"],
    preset: None,
    api_host: false,
};

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::{Phase, digest};
    use crate::rig;

    const AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:128.0) Gecko/20100101 Firefox/128.0";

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
            "the model changed: `cargo xt compare native pixelhd`"
        );
        doc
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

    fn asked(s: &Value) -> Vec<String> {
        s["upstream"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|u| {
                format!("{} {} {}", u["method"].as_str().unwrap_or(""), u["uri"].as_str().unwrap_or(""), u["status"])
            })
            .collect()
    }

    /// Prowlarr's requests (what dredgr's PiXELHD is built on).
    #[test]
    fn pixelhd_asks_as_observed() {
        let doc = golden(Phase::Cases);
        let one = |g: &str, case: &str| asked(step(&doc, g, "search", Some(case)));
        assert_eq!(one("modes-a", "rss"), ["GET /torrents.php?order_by=time&order_way=desc 200"]);
        assert_eq!(one("modes-b", "tv-q"), Vec::<String>::new());
        assert_eq!(one("paging", "page-2"), Vec::<String>::new());
        let rss = &step(&doc, "rows", "search", Some("rss"))["upstream"][0];
        assert!(
            rss["headers"]
                .as_array()
                .expect("headers")
                .iter()
                .any(|h| h[0] == "user-agent" && h[1].as_str() == Some(AGENT))
        );
    }
}
