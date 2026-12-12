//! FileList: the model of its API and the case table in its golden. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/FileList/*.cs` speaks it: no login; every search is
//! `GET <base>api.php?action=search-torrents|latest-torrents[&season=..]
//! [&episode=..][&type=imdb|name&query=..][&category=..][&freeleech=1]` with the user name and the
//! passkey as HTTP Basic credentials; the answer a JSON list of torrents, `{"error": ".."}` a
//! failure. A file is `download.php?id=<id>&passkey=<passkey>`, fetched as linked. Prowlarr
//! drops releases whose title lacks the term's words (`IndexerBase.FilterReleasesByQuery`, as
//! for BeyondHD). The torrent's fields from Prowlarr's `FileListTorrent`; the date as
//! `yyyy-MM-dd HH:mm:ss` in the site's zone (Prowlarr adds `+0300`; dredgr reads it in
//! Bucharest's, EXPLAINED `filelist-summer-time`). No account and no public API page: the
//! values' kinds (numbers for the flags, as the site's PHP is likely to give) and the refusal of
//! wrong credentials (401 with `{"error": ..}`) are assumed.
//!
//! The passkey is fake; its dashes keep it from looking like a secret to the pre-push check.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "filelist",
    implementation: "FileList",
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

    const PASSKEY: &str = "dredgr-passkey-fake-0000-0001";

    const USER: &str = "dredgruser";

    /// The `Authorization` header the site takes for `user` and `passkey` (UTF-8 bytes).
    fn basic(user: &str, passkey: &str) -> String {
        format!("Basic {}", crate::login::base64(format!("{user}:{passkey}").as_bytes()))
    }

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
            "the model changed: `cargo xt compare native filelist`"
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

    /// Each request of `s` carries the credentials `auth` and asks for JSON.
    fn check_headers(s: &Value, auth: &str) {
        for u in s["upstream"].as_array().expect("upstream") {
            let headers = u["headers"].as_array().expect("headers");
            assert!(headers.iter().any(|h| h[0] == "authorization" && h[1] == auth), "{headers:?}");
            assert!(headers.iter().any(|h| h[0] == "accept" && h[1] == "application/json"), "{headers:?}");
        }
    }

    /// The request headers (the replay compares none): the credentials as Basic (UTF-8 bytes,
    /// spaces kept), and the files fetched without them.
    #[test]
    fn filelist_asks_prowlarrs_queries() {
        let doc = golden(Phase::Cases);
        let auth = basic(USER, PASSKEY);
        for (g, case) in [
            ("modes-a", "rss"),
            ("modes-a", "movie-q"),
            ("modes-b", "movie-imdb-q"),
            ("modes-c", "tv-season-ep"),
            ("modes-d", "tv-imdb-only"),
            ("cats-a", "mixed"),
            ("freeleech", "keyword"),
            ("creds-spaces", "rss"),
        ] {
            check_headers(step(&doc, g, "search", Some(case)), &auth);
        }
        check_headers(
            step(&doc, "creds-wide", "search", Some("rss")),
            &basic("dredgrusér", "dredgr-passkey-fake-é&=+ 1"),
        );
        let grab = &step(&doc, "creds-spaces", "grab", None)["upstream"][0];
        assert_eq!(
            (grab["uri"].as_str(), grab["headers"].as_array().map(Vec::len)),
            (Some(format!("/download.php?id=3203&passkey={PASSKEY}").as_str()), Some(0)),
            "files fetched without the credentials"
        );
    }

    /// Prowlarr's status for a value it fails the search on where dredgr's lists the row: the
    /// replay compares none (`LEFT_OUT_WHERE_PROWLARR_FAILS`).
    #[test]
    fn filelist_reads_rows_as_observed() {
        let doc = golden(Phase::Cases);
        for case in [
            "id-neg",
            "freeleech-2",
            "freeleech-null",
            "upload-z",
            "upload-offset",
            "small-null",
            "small-missing",
            "upload-missing",
            "files-neg",
            "times-neg",
            "leechers-big",
        ] {
            assert_eq!(step(&doc, case, "search", Some(case))["status"], 429, "{case}");
        }
    }

    /// The back-off a failure leaves and the requests of the search in it: the replay compares
    /// neither.
    #[test]
    fn filelist_fails_as_observed() {
        let clock = golden(Phase::Clocked);
        for (g, backoff, asks) in [
            ("c-401", 60, 2),
            ("c-403", 60, 1),
            ("c-429", 3600, 1),
            ("c-429-after", 300, 1),
            ("c-503", 60, 3),
            ("c-error-200", 60, 1),
        ] {
            let s = step(&clock, g, "search", Some("limited"));
            assert_eq!(
                (s["indexer_status"]["backoff_s"].as_i64(), s["upstream"].as_array().map(Vec::len)),
                (Some(backoff), Some(asks)),
                "{g}"
            );
        }
    }
}
