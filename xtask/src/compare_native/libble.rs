//! Libble: the model of its site and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/Libble.cs` speaks it: a login by form, `POST <base>login.php`
//! with `username`, `password`, `code` (the 2FA code, sent blank), `keeplogged=1` and
//! `login=Login`, redirects followed; logged in when the page has `logout.php`, otherwise the
//! text of `#loginform > .warning` is the error. Every search is
//! `GET <base>torrents.php?action=advanced&order_by=time&order_way=desc[&artistname=..]
//! [&groupname=..][&recordlabel=..][&year=..][&taglist=..&tags_type=0][&searchstr=..]
//! [&filter_cat[n]=1][&page=n]`, answered with an HTML page; a page without `logout.php` means
//! the session ended (log in, ask once more). Rows: `table#torrent_table > tbody > tr.group`
//! (the album link `strong > a[href*="torrents.php?id="]`, artists `artist.php?id=`, the year
//! `[yyyy]` at the end of `td:nth-child(4) > strong`, `div.tags`, `.thumbnail`'s title, the
//! category icon `td.cats_col div.cat_icon` `cats_<name>`), then each
//! `tr.group_torrent.groupid_<id>` with the details and download links in its first cell and
//! files, date (`span[title]` `MMM dd yyyy, HH:mm`, or the time-ago text), size, snatches,
//! seeders, leechers in the next six. No account and no public page here: the markup beyond what
//! Prowlarr's parser reads is Gazelle's usual (assumed), and so are the login's answers (`302`
//! to `index.php` with the `session` cookie; pages without a session `302` to `login.php`).
//!
//! The credentials and cookies are fake; their dashes keep them from looking like secrets to the
//! pre-push check.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "libble",
    implementation: "Libble",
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

    const PASS: &str = "dredgr-pass-fake-0000-0005";

    const USER: &str = "dredgr-user";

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
            "the model changed: `cargo xt compare native libble`"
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

    /// Prowlarr's session (what dredgr's Libble is built on): a search without one is redirected,
    /// the redirect followed to the login page, the form posted (`code` sent blank), its redirect
    /// followed, the search asked again; a 429 with a session logs in again
    /// (`libble-no-login-on-failure`).
    #[test]
    fn libble_logs_in_as_observed() {
        let doc = golden(Phase::Cases);
        let s = |q: &str| format!("GET /torrents.php?action=advanced&order_by=time&order_way=desc{q}");
        assert_eq!(
            asked(step(&doc, "login", "search", Some("first"))),
            [
                format!("{} 302", s("")),
                "GET /login.php 200".into(),
                "POST /login.php 302".into(),
                "GET /index.php 200".into(),
                format!("{} 200", s(""))
            ]
        );
        let login =
            step(&doc, "login", "search", Some("first"))["upstream"][2]["body"].as_str().expect("the form").to_string();
        assert_eq!(login, format!("username={USER}&password={PASS}&code=&keeplogged=1&login=Login"));
        assert_eq!(asked(step(&doc, "paging", "search", Some("limit-100"))), [format!("{} 200", s("&page=2"))]);
        let clock = golden(Phase::Clocked);
        let limited = asked(step(&clock, "c-429", "search", Some("limited")));
        assert_eq!(
            limited.iter().map(|a| a.rsplit(' ').next().unwrap_or("")).collect::<Vec<_>>(),
            ["429", "302", "200", "429"]
        );
    }

    /// What Prowlarr fails and what it answers empty (the declared differences' evidence).
    #[test]
    fn libble_failures_as_observed() {
        let doc = golden(Phase::Cases);
        let status = |g: &str, case: &str| step(&doc, g, "search", Some(case))["status"].as_u64();
        for (g, case, want) in [
            ("cat-missing", "cat-missing", 429),
            ("download-none", "download-none", 429),
            ("leech-big", "leech-big", 429),
            ("maintenance", "keyword", 200),
            ("e403", "keyword", 200),
            ("e404", "keyword", 200),
            ("e500", "keyword", 429),
        ] {
            assert_eq!(status(g, case), Some(want), "{g}");
        }
        assert!(step(&doc, "maintenance", "search", Some("keyword"))["items"].as_array().is_none_or(Vec::is_empty));
    }
}
