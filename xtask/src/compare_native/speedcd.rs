//! Speed.CD: the model of its pages and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/SpeedCD.cs` speaks it (read as data, custom-code rule): a
//! login in two steps, `POST <base>checkpoint/API` with `username` answering JSON whose escaped
//! HTML holds the form's token (`name=\"a\" value=\"<token>\"`), then `POST <base>checkpoint/`
//! with `pwd` and `a`; logged in when the answer holds `/browse.php`, otherwise the first `h5`
//! (or `Wrong Captcha!`) is the error. Every search is `GET <base>browse/<segments>`: the site's
//! category ids, `freeleech`, `norar`, `deep` (an IMDb id), `q/<term>`, `p/<page>`, answered
//! with an HTML page; a page without `/browse.php` means the session ended (log in, ask once
//! more). Rows: `div.boxContent > table > tbody > tr`, fields by `td:nth-child(n)`: the
//! category link's last path segment, the title link `/t/<id>` and the date's `title`
//! (`dddd, MMMM d, yyyy at h:mmtt`, UTC) in the second, the download link in the fourth, size,
//! snatches, seeders and leechers in the sixth to ninth; `[Freeleech]` in a span of the second.
//! No account and no public page here: the markup beyond what Prowlarr's parser reads is
//! assumed. The searches' paths vary, so the site answers them as its `fallback` (any path no
//! route has, the session needed).

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "speedcd",
    implementation: "SpeedCD",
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

    /// Fake, like the token and cookies; their dashes keep them from looking like secrets to the
    /// pre-push check.
    const PASS: &str = "dredgr-pass-fake-0000-0007";

    const TOKEN: &str = "dredgr-token-fake-0001";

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
            "the model changed: `cargo xt compare native speedcd`"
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

    /// Prowlarr's session (what dredgr's Speed.CD is built on): a search answered without
    /// `/browse.php` logs in in two steps and asks once more.
    #[test]
    fn speedcd_logs_in_as_observed() {
        let doc = golden(Phase::Cases);
        let second = step(&doc, "login", "search", Some("second"));
        assert_eq!(asked(second), ["GET /browse/q/Some+Film 200"]);
        let renewed = asked(step(&doc, "login", "search", Some("renewed")));
        assert_eq!(
            renewed,
            [
                "GET /browse/q/Some+Film 200",
                "POST /checkpoint/API 200",
                "POST /checkpoint/ 200",
                "GET /browse/q/Some+Film 200"
            ]
        );
        let ups = step(&doc, "login", "search", Some("renewed"))["upstream"].as_array().expect("upstream").clone();
        assert_eq!(ups[1]["body"].as_str(), Some(format!("username={USER}").as_str()));
        assert_eq!(ups[2]["body"].as_str(), Some(format!("pwd={PASS}&a={TOKEN}").as_str()));
        assert_eq!(asked(step(&doc, "paging", "search", Some("page-2"))), ["GET /browse/p/2 200"]);
    }

    /// What Prowlarr fails and what it answers empty (the declared differences' evidence).
    #[test]
    fn speedcd_failures_as_observed() {
        let doc = golden(Phase::Cases);
        let status = |g: &str, case: &str| step(&doc, g, "search", Some(case))["status"].as_u64();
        for (g, case, want) in [
            ("title-other-link", "title-other-link", 429),
            ("date-none", "date-none", 429),
            ("header-in-body", "header-in-body", 429),
            ("download-none", "download-none", 200),
            ("logged-out", "keyword", 200),
            ("e403", "keyword", 200),
        ] {
            assert_eq!(status(g, case), Some(want), "{g}");
        }
        for (g, case) in [("logged-out", "keyword"), ("maintenance", "keyword"), ("e403", "keyword")] {
            assert!(step(&doc, g, "search", Some(case))["items"].as_array().is_none_or(Vec::is_empty), "{g}");
        }
    }
}
