//! GreatPosterWall: the model of its site and the case table in its golden, on the Gazelle base. The protocol
//! as Prowlarr 2.7.0.5723's `Indexers/Definitions/Gazelle/*.cs` and `GreatPosterWall.cs` speak
//! it: a login by form, `POST <base>login.php` with `username`, `password` and `keeplogged=1`,
//! whose cookies are the session (or, for an account with two-factor login, a `cookie` setting
//! sent as given); every search is
//! `GET <base>ajax.php?action=browse&order_by=time&order_way=desc[&searchstr=..]
//! [&filter_cat[1]=1][&freetorrent=1]`, redirects not followed (a redirect means the session
//! ended); the answer `{"status": "success", "response": {"results": [{group.., "torrents":
//! [..]}]}}` read by Newtonsoft. A torrent's link is `torrents.php?action=download&id=<id>`
//! (`&usetoken=1` when a freeleech token is to be spent), fetched with the session's cookies;
//! with tokens "preferred" an HTML answer saying no token can be used is asked again without
//! `usetoken`. No account and no public API page here: Gazelle's usual answers are assumed (a
//! login answered `302` to `index.php` with the `session` cookie, a wrong one the login page
//! again; pages without a session `302` to `login.php`; numbers as numbers, the time
//! `yyyy-MM-dd HH:mm:ss` in China's time as Prowlarr reads it); the recording shows only what
//! Prowlarr does with them.
//!
//! The credentials and cookies are fake; their dashes keep them from looking like secrets to the
//! pre-push check.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "greatposterwall",
    implementation: "GreatPosterWall",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

#[cfg(test)]
pub(super) const AJAX: &str = "ajax.php";

#[cfg(test)]
pub(super) const FILES: &str = "torrents.php";

#[cfg(test)]
pub(super) const LOGIN: &str = "login.php";

#[cfg(test)]
pub(super) const USER: &str = "dredgr-user";

#[cfg(test)]
pub(super) const PASS: &str = "dredgr-pass-fake-0000-0003";

#[cfg(test)]
mod tests {
    use super::super::Phase;
    use super::super::dicmusic::tests::{all, common_backoffs, golden, item, step, upstream};
    use super::{FILES, PASS, USER};

    /// The login form of a first search and the files asked with a token where Prowlarr's
    /// request was refused and dredgr's is not: the replay compares neither.
    #[test]
    fn greatposterwall_asks_prowlarrs_requests() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        assert_eq!(
            step(&doc, "modes-a", "search", Some("rss"))["upstream"][1]["body"],
            format!("username={USER}&password={PASS}&keeplogged=1")
        );
        let file = |q: &str| vec![("GET".to_string(), format!("/{FILES}?action=download&{q}"))];
        let grabs: Vec<_> = all(&doc, "token-preferred", "grab")
            .into_iter()
            .map(|s| (s["status"].as_u64().unwrap_or(0), upstream(s)))
            .collect();
        assert_eq!(
            grabs,
            [
                (200, file("id=9102")),
                (200, file("id=9309&usetoken=1")),
                (500, file("id=9309&usetoken=1")),
                (429, vec![])
            ]
        );
    }

    /// The values the replay does not compare, as Prowlarr's answer declares them different:
    /// `time` read as UTC+8 with an offset, seeders below 0 and peers past 32 bits.
    #[test]
    fn greatposterwall_reads_rows_as_observed() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        let one = |g: &str| item(step(&doc, g, "search", Some(g)), 9101).clone();
        assert_eq!(one("time-offset")["pubDate"], "Tue, 10 Nov 2026 03:34:56 +0000");
        assert_eq!(one("seed-neg")["attr:seeders"], "-3");
        assert_eq!(one("leech-sum")["attr:peers"], "-2147483631");
    }

    /// Prowlarr's status for a row it fails on where dredgr's search lists it, and the back-off
    /// a failure leaves: the replay compares neither.
    #[test]
    fn greatposterwall_fails_as_observed() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        for case in [
            "id-big",
            "file-null",
            "time-null",
            "time-text",
            "time-number",
            "time-zero",
            "seed-float",
            "leech-big",
            "flag-text",
            "edition-text",
            "file-missing",
            "time-missing",
        ] {
            assert_eq!(step(&doc, case, "search", Some(case))["status"], 429, "{case}");
        }
        assert_eq!(step(&doc, "grab-session-ended", "search", Some("after"))["status"], 429);
        common_backoffs(&golden(&super::TRACKER, Phase::Clocked));
    }
}
