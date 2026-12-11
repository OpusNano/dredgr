//! BakaBT: the model of its pages and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/BakaBT.cs` speaks it: a login by form, `GET
//! <base>login.php` for its `loginKey`, then `POST <base>login.php` with `loginKey`, `username`,
//! `password` and `returnto=/index.php` and the login page's cookies, redirects followed;
//! a page holding `loginForm` means the session is gone. A search is `GET
//! <base>browse.php?only=0[&hentai=1]&incomplete=1&lossless=1&hd=1&multiaudio=1&bonus=1&reorder=1
//! &q=<term>` (a trailing episode number cut from the term), answered with an HTML page whose
//! `.torrents tr.torrent` and `tr.torrent_alt` rows hold the torrents: `td.category span[title]`
//! (an alternative version's row inherits the category above it), `a.title` / `a.alt_title`
//! (`Romaji | English (info) [info]`, one release per name), `span.tags`, `span.freeleech`,
//! `.size`, `.added` (`dd MMM 'yy`, `Today`, `Yesterday`), `.peers` (`<grabs> / <a>seeders</a> /
//! <a>leechers</a>`). A release's link is the first `.peers a`'s page; a grab fetches it with the
//! session and then the page's `.download_link`. No account and no public page of the site: the
//! markup beyond what Prowlarr's parser reads is assumed (a login answered `302` to `index.php`
//! with the session cookie; pages without one `302` to `login.php`, whose form is `loginForm`).

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "bakabt",
    implementation: "BakaBT",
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

    const PRE: &str = "bbt_pre=dredgr-pre-fake-0001";
    /// The session cookie the login hands out, and another for a session renewed.
    const SESSION: &str = "bbt_session=dredgr-session-fake-0001";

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
            "the model changed: `cargo xt compare native bakabt`"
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

    fn requests(s: &Value) -> Vec<String> {
        s["upstream"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|u| format!("{} {}", u["method"].as_str().unwrap_or(""), u["uri"].as_str().unwrap_or("")))
            .collect()
    }

    /// The login: a search without a session redirected to the login page, the page fetched for
    /// its key, the form posted with the page's cookie, its redirect followed; the add's session
    /// not kept for the first search; the search's term with its episode number cut.
    #[test]
    fn bakabt_logs_in_and_asks_as_prowlarr() {
        let doc = golden(Phase::Cases);
        let browse = "/browse.php?only=0&incomplete=1&lossless=1&hd=1&multiaudio=1&bonus=1&reorder=1&q=";
        let first = step(&doc, "login", "search", Some("first"));
        assert_eq!(
            requests(first),
            [
                format!("GET {browse}"),
                "GET /login.php?returnto=%2Fbrowse.php".into(),
                "GET /login.php".into(),
                "POST /login.php".into(),
                "GET /index.php".into(),
                format!("GET {browse}")
            ]
        );
        let form = &first["upstream"][3];
        assert_eq!(
            form["body"],
            "loginKey=dredgr-key-fake-0001&username=dredgr-user&password=dredgr-pass-fake-0000-0005&returnto=%2Findex.php"
        );
        let cookie = |u: &Value| {
            u["headers"]
                .as_array()
                .and_then(|h| h.iter().find(|kv| kv[0] == "cookie"))
                .and_then(|kv| kv[1].as_str())
                .map(str::to_string)
        };
        assert_eq!(cookie(form).as_deref(), Some(PRE));
        assert_eq!(cookie(&first["upstream"][5]), Some(format!("{}; {}", PRE, SESSION)));
        for (g, case, q) in [
            ("modes-a", "q-episode", "Some+Show"),
            ("modes-b", "q-ep-two-spaces", "Some++Show+"),
            ("modes-b", "q-episode-wide", "Some+Show"),
            ("modes-a", "spaces", "lead++and+++trail"),
        ] {
            assert_eq!(
                requests(step(&doc, g, "search", Some(case))).last().cloned(),
                Some(format!("GET {browse}{q}")),
                "{g} {case}"
            );
        }
        assert!(
            requests(step(&doc, "adult", "search", Some("rss")))
                .last()
                .is_some_and(|r| r.contains("only=0&hentai=1&incomplete=1"))
        );
    }

    /// Answers and grabs: 429 and 5xx fail, other statuses are read; a row Prowlarr cannot read
    /// fails the search; the release's page then its file; its failures do not back off, the
    /// file's do.
    #[test]
    fn bakabt_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, status) in [("e403", 200), ("e404", 200), ("e429", 429), ("e500", 429), ("login-page", 200)] {
            assert_eq!(step(&doc, g, "search", Some("keyword"))["status"], status, "{g}");
        }
        for g in ["added-spaces", "grabs-comma", "grabs-upper-k", "peers-one-link", "size-none"] {
            assert_eq!(step(&doc, g, "search", Some(g))["status"], 429, "{g}");
        }
        for (g, grab, after) in [
            ("grab-no-link", 500, 200),
            ("grab-details-404", 500, 200),
            ("grab-details-redirect", 500, 200),
            ("grab-file-500", 500, 429),
            ("grab-file-magnet", 500, 429),
            ("grab-link-slash", 200, 200),
        ] {
            assert_eq!(
                (
                    step(&doc, g, "grab", None)["status"].as_u64(),
                    step(&doc, g, "search", Some("after"))["status"].as_u64()
                ),
                (Some(grab), Some(after)),
                "{g}"
            );
        }
        let romaji = step(&doc, "romaji", "search", Some("rss"))["items"].as_array().expect("items").len();
        let plain = step(&doc, "rows", "search", Some("rss"))["items"].as_array().expect("items").len();
        assert_eq!(romaji, plain, "one release a row: the names share the row's link");
        let clock = golden(Phase::Clocked);
        for (g, backoff) in [
            ("c-logged-out", 60),
            ("c-login-429", 900),
            ("c-429", 3600),
            ("c-429-after", 300),
            ("c-503", 60),
            ("c-bad-row", 60),
        ] {
            assert_eq!(
                step(&clock, g, "search", Some("limited"))["indexer_status"]["backoff_s"].as_i64(),
                Some(backoff),
                "{g}"
            );
        }
    }
}
