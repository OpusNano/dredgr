//! Anidub: the model of its pages and the case table in its golden. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/Anidub.cs` speaks it: a login by form, `GET <base>` for the site's
//! cookies, then `POST <base>index.php` with `login_name`, `login_password` and `login=submit`; a
//! page without `index.php?action=logout` means the session is gone. The latest releases are `GET
//! <base>` (`#dle-content > .story > .story_h > .lcol > h2 > a`), a search `POST
//! <base>index.php?do=search` with DLE's search form (`.searchitem > h3 > a`); every link's page is
//! then fetched (no cookies, `Referer` the base) and holds one release per tab: `#news-title`,
//! `.story_inf > li:nth-child(2)`'s last text (`d-MM-yyyy, HH:mm` Moscow time, `Сегодня`, `Вчера`),
//! `#tabs .torrent_c > div` (the block's id the quality, the tab's `torrent_<id>_info`),
//! `.list.down > .red` (size), `.li_distribute_m`, `.li_swing_m`, `.li_download_m`; the category
//! from the page's path. The file is `<base>engine/download.php?id=<id>` with the session. No
//! account and no page of the site was read: the markup beyond what Prowlarr's parser reads is
//! assumed (a login answered `200` with the logged-in page and the session cookie; pages without a
//! session are the guest page, which sets the site's first cookie).
//!
//! The credentials and cookies are fake.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "anidub",
    implementation: "Anidub",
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

    const USER: &str = "dredgr-user";
    const PASS: &str = "dredgr-pass-fake-0000-0006";
    /// The cookie the guest page sets, the session cookie the login hands out, another for a
    /// session renewed.
    const PRE: &str = "PHPSESSID=dredgr-pre-fake-0002";
    const SESSION2: &str = "dle_password=dredgr-session-fake-0012";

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
            "the model changed: `cargo xt compare native anidub`"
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

    /// The login: a list without the logout link logs in (the front page for its cookie, the
    /// form with it) and is asked again; every link's page fetched without cookies; the term's
    /// tail cut.
    #[test]
    fn anidub_logs_in_and_asks_as_prowlarr() {
        let doc = golden(Phase::Cases);
        let pages = ["GET /anime_tv/full/101-ataka-titanov.html", "GET /anime_movie/105-kimi-no-na-wa.html"];
        let renewed = step(&doc, "login", "search", Some("renewed"));
        let mut want = vec!["POST /index.php?do=search", "GET /", "POST /index.php", "POST /index.php?do=search"];
        want.extend(pages);
        assert_eq!(requests(renewed), want);
        let form = &renewed["upstream"][2];
        assert_eq!(form["body"], format!("login_name={}&login_password={}&login=submit", USER, PASS));
        let header = |u: &Value, name: &str| {
            u["headers"]
                .as_array()
                .and_then(|h| h.iter().find(|kv| kv[0] == name))
                .and_then(|kv| kv[1].as_str())
                .map(str::to_string)
        };
        assert_eq!(header(form, "cookie").as_deref(), Some(PRE));
        assert_eq!(header(&renewed["upstream"][3], "cookie"), Some(format!("{}; {}", PRE, SESSION2)));
        let page = &renewed["upstream"][4];
        assert_eq!(
            (header(page, "cookie"), header(page, "referer").is_some_and(|r| r.ends_with(":18100/"))),
            (None, true)
        );
        let story = |g: &str, case: &str| {
            let s = step(&doc, g, "search", Some(case));
            s["upstream"].as_array().expect("upstream").iter().rev().find_map(|u| {
                u["body"]
                    .as_str()
                    .and_then(|b| b.split("story=").nth(1))
                    .map(|b| b.split('&').next().unwrap_or("").to_string())
            })
        };
        for (g, case, sent) in [
            ("modes-b", "q-number-title", "Mob+Psycho"),
            ("modes-b", "q-number-only", ""),
            ("modes-c", "q-word-e", "Som"),
            ("modes-c", "q-dashes", "Re-Zero+-+Starting"),
            ("modes-d", "tv-season-only", ""),
            ("modes-e", "tv-daily", "Some+Show+2024.11."),
        ] {
            assert_eq!(story(g, case).as_deref(), Some(sent), "{g} {case}");
        }
    }

    /// Answers: a list's 429 and 5xx fail, other statuses are read; a release page that cannot
    /// be read (any status from 400, a field missing, a link not absolute) fails the search; a
    /// page's redirect is not followed; a page whose path names no category gives nothing.
    #[test]
    fn anidub_fails_as_observed() {
        let doc = golden(Phase::Cases);
        let n = |s: &Value| s["items"].as_array().map_or(0, Vec::len);
        for (g, status) in [
            ("e403", 200),
            ("e404", 200),
            ("e429", 429),
            ("e500", 429),
            ("guest", 200),
            ("page-404", 429),
            ("page-403", 429),
            ("page-500", 429),
        ] {
            assert_eq!(step(&doc, g, "search", Some("keyword"))["status"], status, "{g}");
        }
        for g in ["no-title", "no-size", "no-seeders", "no-date-li", "href-relative", "href-empty"] {
            assert_eq!(step(&doc, g, "search", Some(g))["status"], 429, "{g}");
        }
        assert_eq!(n(step(&doc, "page-redirect", "search", Some("keyword"))), 1);
        assert_eq!(n(step(&doc, "path-case", "search", Some("path-case"))), 0);
        assert_eq!(n(step(&doc, "rows", "search", Some("rss"))), 18, "every tab but the page outside the categories");
        for (g, grab, after) in [
            ("grab-404", 410, 200),
            ("grab-500", 500, 429),
            ("grab-html", 500, 429),
            ("grab-magnet", 301, 200),
            ("login-grab", 500, 429),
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
    }
}
