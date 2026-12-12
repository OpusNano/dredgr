//! DICMusic: the model of its site and the case table in its golden, read by the Gazelle base's own
//! `GazelleParser` (BrokenStones shares both). The protocol as Prowlarr 2.7.0.5723's `DICMusic.cs`
//! and `Indexers/Definitions/Gazelle/*.cs` speak it: a login by form, `POST <base>login.php` with
//! `username`, `password` and `keeplogged=1`, whose cookies are the session, or, for an account
//! with two-factor login, a `cookie` setting sent as given and never logged in again
//! (`GazelleUserPassOrCookieSettings`, GreatPosterWall's); every search is `GET
//! <base>ajax.php?action=browse&order_by=time&order_way=desc[&searchstr=..]
//! [&filter_cat[n]=1][&cataloguenumber=tt..][&artistname=..][&groupname=..][&recordlabel=..]`,
//! redirects not followed (a redirect, `"bad credentials"` or a group named `wrong-creds` means the
//! session ended, unless a cookie is set); the answer `{"status": "success", "response":
//! {"results": [..]}}` in `GazelleApi.cs`'s types read by Newtonsoft: a group with `torrents`, or
//! one row a group. Categories `1` Music (Audio) and `2` Applications (PC), by name in the rows;
//! caps for music searches only. A torrent's title is `Artist - Album (Year) [Format Encoding]
//! [Media]` HTML-decoded whole, its poster the group's `cover`; its link is
//! `torrents.php?action=download&id=<id>` with `&usetoken=1` when tokens are preferred or required
//! and the torrent can use one and is not free (Prowlarr's retry without it, for an HTML refusal
//! with tokens preferred, comes after the file is checked and never runs); with tokens required a
//! torrent that can use none and is not free is left out. No account and no public API page here:
//! Gazelle's usual answers are assumed (GreatPosterWall's model of the login and session; numbers
//! as numbers, the time `yyyy-MM-dd HH:mm:ss`); the recording shows only what Prowlarr does with
//! them.
//!
//! The credentials and cookies are GreatPosterWall's fakes. The model and table were built the
//! same way for BrokenStones (its category names, no cookie setting, its category searches).

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "dicmusic",
    implementation: "DICMusic",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

#[cfg(test)]
pub(super) mod tests {
    //! DICMusic's recording; the checks of what the Gazelle base's own parser does the same on
    //! every site (`common_*`) are BrokenStones' too.

    use serde_json::Value;

    use super::super::greatposterwall::{AJAX, FILES, PASS, USER};
    use super::super::{Phase, Tracker, digest};
    use crate::rig;

    /// A tracker's golden of `phase`, its digest the model's.
    pub(in super::super) fn golden(t: &Tracker, phase: Phase) -> Value {
        let path = rig::root().join(format!(
            "verify/golden/prowlarr-{}/native/{}.json",
            rig::pin("PROWLARR_VERSION"),
            phase.stem(t)
        ));
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).expect("golden")).expect("JSON");
        assert_eq!(doc["digest"], digest(t, phase).as_str(), "the model changed: `cargo xt compare native {}`", t.name);
        doc
    }

    fn group<'a>(doc: &'a Value, g: &str) -> &'a Value {
        doc["groups"]
            .as_array()
            .expect("groups")
            .iter()
            .find(|x| x["name"] == g)
            .unwrap_or_else(|| panic!("no group {g}"))
    }

    pub(in super::super) fn step<'a>(doc: &'a Value, g: &str, kind: &str, case: Option<&str>) -> &'a Value {
        group(doc, g)["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .find(|s| s["step"] == kind && case.is_none_or(|c| s["case"] == c))
            .unwrap_or_else(|| panic!("{g} {kind} {case:?}"))
    }

    pub(in super::super) fn all<'a>(doc: &'a Value, g: &str, kind: &str) -> Vec<&'a Value> {
        group(doc, g)["steps"].as_array().expect("steps").iter().filter(|s| s["step"] == kind).collect()
    }

    /// A request: its method and URI.
    pub(in super::super) type Ask = (String, String);

    pub(in super::super) fn upstream(s: &Value) -> Vec<Ask> {
        s["upstream"]
            .as_array()
            .map(|u| {
                u.iter()
                    .map(|x| {
                        (x["method"].as_str().unwrap_or("").to_string(), x["uri"].as_str().unwrap_or("").to_string())
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Each upstream request as `METHOD uri status`.
    pub(in super::super) fn asked(s: &Value) -> Vec<String> {
        s["upstream"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|u| {
                format!("{} {} {}", u["method"].as_str().unwrap_or(""), u["uri"].as_str().unwrap_or(""), u["status"])
            })
            .collect()
    }

    /// The status each upstream request was answered with, which the replay does not compare.
    pub(in super::super) fn statuses(s: &Value) -> Vec<u64> {
        s["upstream"].as_array().map_or(&[][..], Vec::as_slice).iter().filter_map(|u| u["status"].as_u64()).collect()
    }

    /// What the replay does not compare of an `ajax.php` tracker's golden: a grab that is
    /// asked once and refused (its request, with the token asked for), the `Authorization` of the
    /// request a file's redirect leads to, the seeders and peers of an overflowing count, the
    /// refusals of a force add and of a test with wrong credentials, the back-off of each failure.
    /// `authorization` is the header's value.
    pub(in super::super) fn ajax_facts_the_replay_skips(t: &Tracker, authorization: &str) {
        let doc = golden(t, Phase::Cases);
        for g in ["token-none-left", "token-cannot"] {
            assert_eq!(
                upstream(step(&doc, g, "grab", None)),
                [("GET".to_string(), "/ajax.php?action=download&id=9306&usetoken=1".to_string())],
                "{g}"
            );
        }
        assert_eq!(
            step(&doc, "grab-redirect", "grab", None)["upstream"][1]["headers"],
            serde_json::json!([["authorization", authorization]])
        );
        let one = |g: &str| item(step(&doc, g, "search", Some(g)), 9101).clone();
        assert_eq!(one("seed-neg")["attr:seeders"], "-3");
        assert_eq!(one("leech-sum")["attr:peers"], "-2147483631");
        assert_eq!(step(&doc, "key-wrong-force", "add", None)["status"], 400);
        assert_eq!(step(&doc, "bad-creds", "force", None)["status"], 400);
        backoffs(
            &golden(t, Phase::Clocked),
            &[
                ("c-401", 60),
                ("c-403", 60),
                ("c-429", 3600),
                ("c-429-after", 300),
                ("c-503", 60),
                ("c-key-revoked", 60),
            ],
        );
    }

    /// The back-off in seconds of each clocked group's search, which the replay does not compare.
    pub(in super::super) fn backoffs(clock: &Value, want: &[(&str, i64)]) {
        for (g, backoff) in want {
            let s = step(clock, g, "search", Some("limited"));
            assert_eq!(s["indexer_status"]["backoff_s"].as_i64(), Some(*backoff), "{g}");
        }
    }

    fn cookies(s: &Value) -> Vec<String> {
        s["upstream"]
            .as_array()
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .map(|u| {
                u["headers"]
                    .as_array()
                    .and_then(|h| h.iter().find(|p| p[0] == "cookie"))
                    .and_then(|p| p[1].as_str())
                    .unwrap_or("")
                    .to_string()
            })
            .collect()
    }

    pub(in super::super) fn items(s: &Value) -> &[Value] {
        s["items"].as_array().map_or(&[], Vec::as_slice)
    }

    pub(in super::super) fn item(s: &Value, id: i64) -> &Value {
        items(s)
            .iter()
            .find(|i| i["guid"].as_str().is_some_and(|g| g.ends_with(&format!("&torrentid={id}"))))
            .unwrap_or_else(|| panic!("no torrent {id}"))
    }

    /// The browse request with `q` after the base's parameters, alone.
    pub(in super::super) fn one(q: &str) -> Vec<Ask> {
        vec![("GET".to_string(), format!("/{AJAX}?action=browse&order_by=time&order_way=desc{q}"))]
    }

    /// What the replay does not compare of the requests every site on the base asks alike: the
    /// login form of a first search (it compares the methods and URIs of a search's requests, and
    /// the bodies of an add's only), and the files asked with a token where Prowlarr's request
    /// was refused and dredgr's is not (`usetoken=1` on what can use one and is not free).
    pub(in super::super) fn common_asks(doc: &Value) {
        assert_eq!(
            step(doc, "modes-a", "search", Some("rss"))["upstream"][1]["body"],
            format!("username={USER}&password={PASS}&keeplogged=1")
        );
        let file = |q: &str| vec![("GET".to_string(), format!("/{FILES}?action=download&{q}"))];
        let grabs = |g: &str| {
            all(doc, g, "grab")
                .into_iter()
                .map(|s| (s["status"].as_u64().unwrap_or(0), upstream(s)))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            grabs("token-preferred"),
            [
                (200, file("id=9102")),
                (200, file("id=9101&usetoken=1")),
                (200, file("id=9507")),
                (500, file("id=9101&usetoken=1"))
            ]
        );
        for g in ["token-enough", "token-large", "token-here"] {
            assert_eq!(grabs(g), [(500, file("id=9101&usetoken=1"))], "{g}");
        }
    }

    /// A cookie setting is sent as given, spaces too (the replay compares no request header).
    #[test]
    fn dicmusic_asks_prowlarrs_requests() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        common_asks(&doc);
        for (g, kind, case) in [
            ("cookie", "add", None),
            ("cookie", "search", Some("rss")),
            ("cookie", "grab", None),
            ("cookie-spaces", "search", Some("rss")),
            ("cookie-and-creds", "add", None),
        ] {
            assert_eq!(cookies(step(&doc, g, kind, case)), ["session=dredgr-session-fake-0009; other=x"], "{g} {kind}");
        }
    }

    /// The values the replay does not compare, as Prowlarr's answer declares them different
    /// (`DIFFERENT_FIELDS`): seeders below 0 and peers past 32 bits, and a poster address in
    /// upper case, which is not absolute.
    pub(in super::super) fn common_rows(doc: &Value) {
        let one = |g: &str| item(step(doc, g, "search", Some(g)), 9101).clone();
        assert_eq!(one("seed-neg")["attr:seeders"], "-3");
        assert_eq!(one("leech-sum")["attr:peers"], "-2147483631");
        let site =
            one("cover-upper")["guid"].as_str().and_then(|u| u.split("torrents.php").next()).unwrap_or("").to_string();
        assert_eq!(one("cover-upper")["attr:coverurl"], format!("{site}HTTPS://img.test/cover/901.jpg"));
    }

    /// DICMusic's rows are read by the base's parser ([`common_rows`]).
    #[test]
    fn dicmusic_reads_rows_as_observed() {
        common_rows(&golden(&super::TRACKER, Phase::Cases));
    }

    /// The failures the replay does not compare: Prowlarr's status for a row it fails on where
    /// dredgr's search lists it (`LEFT_OUT_WHERE_PROWLARR_FAILS`), and the back-off a failure
    /// leaves, with the requests of the search in it.
    pub(in super::super) fn common_fails(doc: &Value, clock: &Value) {
        for case in [
            "id-big",
            "time-text",
            "time-number",
            "time-zero",
            "size-float",
            "size-null",
            "seed-null",
            "seed-float",
            "leech-big",
            "flag-text",
            "missing",
        ] {
            assert_eq!(step(doc, case, "search", Some(case))["status"], 429, "{case}");
        }
        common_backoffs(clock);
    }

    /// The back-off in seconds Prowlarr's indexer is left in and the requests it asked, which the
    /// replay does not compare.
    pub(in super::super) fn common_backoffs(clock: &Value) {
        for (g, backoff, asks) in [
            ("c-401", 60, 3),
            ("c-403", 60, 1),
            ("c-429", 3600, 1),
            ("c-429-after", 300, 1),
            ("c-503", 60, 3),
            ("c-login-wrong", 60, 3),
        ] {
            let s = step(clock, g, "search", Some("limited"));
            assert_eq!((s["indexer_status"]["backoff_s"].as_i64(), upstream(s).len()), (Some(backoff), asks), "{g}");
        }
    }

    #[test]
    fn dicmusic_fails_as_observed() {
        common_fails(&golden(&super::TRACKER, Phase::Cases), &golden(&super::TRACKER, Phase::Clocked));
    }
}
