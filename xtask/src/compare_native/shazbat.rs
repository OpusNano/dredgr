//! Shazbat: the model of its pages and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/Shazbat.cs` speaks it (read as data, custom-code rule): a
//! login by form, `POST <base>login` with `referer`, `query`, `tv_timezone=0`, `username` and
//! `password`; an answer redirected to the login, holding `sign in now`, or `fullRedirect` and
//! `login` means the session is gone. The latest releases are `GET <base>torrents`, a search
//! `GET <base>search?search=<term>&portlet=true` (the term's `S01`, `E02`, a trailing year or
//! date cut, lower case), which lists shows (`div.show[data-id]`): the first two (the setting
//! `showPagesFetchLimit`, 1 to 5) are fetched, `GET <base>show?id=<id>&show_mode=torrents&
//! portlet=true&tab=true`. Every page's rows are `tr.eprow`: the title the third cell's first
//! text, `(<bytes>) :<seeders> / :<leechers>` the fourth's end, the fifth's `load_torrent?` and
//! `torrent_info?` links, `.datetime[data-timestamp]` (Unix seconds), `label.label-tag` genres;
//! `Freeleech until:` with a `span.datetime` makes every row free. No account and no page of
//! the site was read: the markup beyond what Prowlarr's parser reads is assumed (a login
//! answered `200` with the logged-in page and the session cookie; a page without a session the
//! login page, `Sign in now`; a search's answer sets the session cookie again).

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "shazbat",
    implementation: "Shazbat",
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

    /// Fake, like the cookies; their dashes keep them from looking like secrets to the pre-push
    /// check.
    const PASS: &str = "dredgr-pass-fake-0000-0007";

    const SESSION2: &str = "shazbat_session=dredgr-session-fake-0022";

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
            "the model changed: `cargo xt compare native shazbat`"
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

    fn header(u: &Value, name: &str) -> Option<String> {
        u["headers"]
            .as_array()
            .and_then(|h| h.iter().find(|kv| kv[0] == name))
            .and_then(|kv| kv[1].as_str())
            .map(str::to_string)
    }

    /// The login: a search answered with the login page logs in (the form, its fields in
    /// order) and is asked again; the first two shows' tabs fetched with the session, `Referer`
    /// the show's page; the term `%20`-escaped, lower case, its season and year cut.
    #[test]
    fn shazbat_logs_in_and_asks_as_prowlarr() {
        let doc = golden(Phase::Cases);
        let renewed = step(&doc, "login", "search", Some("renewed"));
        let search = "GET /search?search=some%20show&portlet=true";
        assert_eq!(
            requests(renewed),
            [
                search,
                "POST /login",
                search,
                "GET /show?id=11&show_mode=torrents&portlet=true&tab=true",
                "GET /show?id=12&show_mode=torrents&portlet=true&tab=true"
            ]
        );
        let form = &renewed["upstream"][1];
        assert_eq!(form["body"], format!("referer=&query=&tv_timezone=0&username={}&password={}", USER, PASS));
        let tab = &renewed["upstream"][3];
        assert_eq!(
            (header(tab, "cookie").as_deref(), header(tab, "x-requested-with").as_deref()),
            (Some(SESSION2), Some("XMLHttpRequest"))
        );
        assert!(header(tab, "referer").is_some_and(|r| r.ends_with("/show?id=11")));
        let first = |g: &str, case: &str| requests(step(&doc, g, "search", Some(case))).into_iter().next();
        for (g, case, sent) in [
            ("modes-b", "q-season", "some%20show"),
            ("modes-b", "q-sxxexx", "some%20show%20s01e02"),
            ("modes-b", "q-year-only", "2024"),
            ("modes-c", "q-date", "show%20name"),
            ("modes-c", "q-upper", "some%20show%20%C3%A4%C3%B6%20%C4%B0"),
            ("modes-e", "tv-season-ep", "some%20show"),
        ] {
            assert_eq!(first(g, case), Some(format!("GET /search?search={sent}&portlet=true")), "{g} {case}");
        }
        assert_eq!(first("modes-d", "q-only-season").as_deref(), Some("GET /torrents"));
        assert_eq!(requests(step(&doc, "modes-f", "search", Some("movie-q"))), Vec::<String>::new());
        assert_eq!(
            requests(step(&doc, "limit-1", "search", Some("keyword"))).len(),
            4,
            "the search, the login, the search, one tab"
        );
    }

    /// Answers: a search's 429 and 5xx fail, other statuses are read; a show's tab answered
    /// from 400 or asking to sign in fails the search; a redirect is not followed; a row without
    /// its title fails it.
    #[test]
    fn shazbat_fails_as_observed() {
        let doc = golden(Phase::Cases);
        let n = |s: &Value| s["items"].as_array().map_or(0, Vec::len);
        for (g, status) in [
            ("e403", 200),
            ("e404", 200),
            ("e429", 429),
            ("e500", 429),
            ("tab-404", 429),
            ("tab-500", 429),
            ("tab-sign-in", 429),
            ("tab-login-302", 429),
            ("tab-script", 200),
            ("redirect-page", 200),
        ] {
            assert_eq!(step(&doc, g, "search", Some("keyword"))["status"], status, "{g}");
        }
        for g in ["title-in-element", "title-blank", "td-extra", "timestamp-millis"] {
            assert_eq!(step(&doc, g, "search", Some(g))["status"], 429, "{g}");
        }
        assert_eq!(n(step(&doc, "tab-redirect", "search", Some("keyword"))), 2, "the moved tab read empty");
        assert_eq!(n(step(&doc, "rows", "search", Some("rss"))), 7);
        for (g, grab, after) in [
            ("grab-404", 410, 200),
            ("grab-500", 500, 429),
            ("grab-html", 500, 429),
            ("grab-login", 500, 429),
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
