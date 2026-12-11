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

use serde_json::{Value, json};

use super::Tracker;
use super::avistaz::TORRENT;

pub const TRACKER: Tracker = Tracker {
    name: "greatposterwall",
    implementation: "GreatPosterWall",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

pub(super) const AJAX: &str = "ajax.php";

pub(super) const FILES: &str = "torrents.php";

pub(super) const LOGIN: &str = "login.php";

/// What the site says on a file asked with a token it cannot spend (one of Prowlarr's four).
pub(super) const NO_TOKENS: &str =
    "<html><body><p>You do not have any freeleech tokens left. Please use the regular DL link.</p></body></html>";

/// The session cookie the login hands out, and another for a session renewed.
pub(super) const SESSION: &str = "session=dredgr-session-fake-0001";

pub(super) const SESSION2: &str = "session=dredgr-session-fake-0002";

pub(super) const USER: &str = "dredgr-user";

pub(super) const PASS: &str = "dredgr-pass-fake-0000-0003";

/// The settings of a login by username and password, and `extra`.
pub(super) fn creds(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("username", json!(USER)), ("password", json!(PASS))];
    s.extend(extra.iter().cloned());
    s
}

/// The site's answer to a search: `groups` of torrents.
pub(super) fn answer(groups: &[Value]) -> String {
    json!({"status": "success", "response": {"currentPage": 1, "pages": 1, "results": groups}}).to_string()
}

/// The login route: `302` to `index.php` with the session cookie, as Gazelle answers it.
pub(super) fn login_ok() -> Value {
    json!({"method": "POST", "path": LOGIN, "status": 302, "content_type": "text/html; charset=UTF-8", "headers": [["Location", "index.php"]], "body": "", "login": true})
}

/// The login page again: Gazelle's answer to wrong credentials (no cookie).
pub(super) fn login_wrong() -> Value {
    json!({"method": "POST", "path": LOGIN, "status": 200, "content_type": "text/html; charset=UTF-8", "body": "<html><body><form action=\"login.php\" method=\"post\"><span class=\"warning\">Your username or password was incorrect.</span></form></body></html>"})
}

/// The route of every search answered `status` with `body`, needing the session.
pub(super) fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": AJAX, "status": status, "content_type": content_type, "body": body, "needs_session": true})
}

/// The site with `login` its login route, `cookie` its session, `search` the answer to every
/// search, a file at `torrents.php` for any torrent (`file`: its route, the session needed),
/// and pages without the session `302` to `login.php`.
pub(super) fn site_full(login: Value, cookie: &str, search: Value, file: Option<Value>) -> Value {
    let file = file.unwrap_or_else(|| json!({"method": "GET", "path": FILES, "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT, "needs_session": true}));
    let index = json!({"method": "GET", "path": "index.php", "status": 200, "content_type": "text/html; charset=UTF-8", "body": "<html><body>Welcome</body></html>", "needs_session": true});
    let login_page = json!({"method": "GET", "path": LOGIN, "status": 200, "content_type": "text/html; charset=UTF-8", "body": "<html><body><form action=\"login.php\" method=\"post\"></form></body></html>"});
    json!({"kind": "json", "total": 0, "routes": [login, login_page, index, file, search],
        "session": {"cookie": cookie, "logged_out": {"status": 302, "content_type": "text/html; charset=UTF-8", "headers": [["Location", "login.php"]], "body": ""}}})
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::{Phase, digest};
    use super::{AJAX, FILES, LOGIN, PASS, USER};
    use crate::rig;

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
            "the model changed: `cargo xt compare native greatposterwall`"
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

    /// A request: its method and URI.
    type Ask = (String, String);

    fn upstream(s: &Value) -> Vec<Ask> {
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

    fn items(s: &Value) -> &[Value] {
        s["items"].as_array().map_or(&[], Vec::as_slice)
    }

    /// The item of torrent `id`.
    fn item(s: &Value, id: i64) -> &Value {
        items(s)
            .iter()
            .find(|i| i["guid"].as_str().is_some_and(|g| g.ends_with(&format!("&torrentid={id}"))))
            .unwrap_or_else(|| panic!("no torrent {id}"))
    }

    /// The requests: `ajax.php?action=browse&order_by=time&order_way=desc`, then `freetorrent`,
    /// `searchstr` (dots as spaces, the IMDb id in place of the term), `filter_cat[1]` only for a
    /// category mapped to the site's one; searches the caps lack ask nothing (TV, TMDb, year), as
    /// do pages past the first. No session after the add: the first search is redirected, logs in
    /// (`POST login.php`, the form as given, spaces kept) and asks again; a cookie setting never
    /// logs in, even with credentials.
    #[test]
    fn greatposterwall_asks_prowlarrs_requests() {
        let doc = golden(Phase::Cases);
        let base = format!("/{AJAX}?action=browse&order_by=time&order_way=desc");
        let one = |q: &str| vec![("GET".to_string(), format!("{base}{q}"))];
        let want: Vec<(&str, &str, Vec<Ask>)> = vec![
            ("modes-a", "q-dots", one("&searchstr=Some+Film+2024")),
            ("modes-a", "q-special", one("&searchstr=Caf%C3%A9++co+%2B1+quoted+a%27b-c+100%25+%E6%97%A5%E6%9C%AC")),
            ("modes-a", "spaces", one("&searchstr=lead++and+++trail")),
            ("modes-b", "movie-q-dots", one("&searchstr=Some+Film%3A+2024!")),
            ("modes-b", "movie-imdb-q", one("&searchstr=tt0111161")),
            ("modes-b", "movie-imdb-bare", one("&searchstr=tt0111161")),
            ("modes-b", "movie-tmdb", vec![]),
            ("modes-b", "movie-year", vec![]),
            ("modes-c", "tv-q", one("&searchstr=Some+Show+S01E02")),
            ("modes-c", "tv-imdb", vec![]),
            ("cats-a", "movies-hd", vec![]),
            ("cats-a", "custom", one("&filter_cat[1]=1")),
            ("cats-b", "tv", vec![]),
            ("cats-b", "movies-other", vec![]),
            ("paging", "limit-offset", vec![]),
            ("paging", "offset-only", vec![]),
            ("free-only", "movie-imdb", one("&freetorrent=1&searchstr=tt0111161")),
            ("cookie", "rss", one("")),
        ];
        for (g, case, expected) in want {
            assert_eq!(upstream(step(&doc, g, "search", Some(case))), expected, "{g} {case}");
        }
        let login = ("POST".to_string(), format!("/{LOGIN}"));
        assert_eq!(
            upstream(step(&doc, "cats-b", "search", Some("part-mapped"))),
            [one("&filter_cat[1]=1")[0].clone(), login.clone(), one("&filter_cat[1]=1")[0].clone()]
        );
        let first = &step(&doc, "modes-a", "search", Some("rss"))["upstream"][1];
        assert_eq!(first["body"], format!("username={USER}&password={PASS}&keeplogged=1"));
        assert_eq!(
            step(&doc, "creds-escape", "add", None)["upstream"][1]["body"],
            "username=+dredgr+user%26%3D%2B%C3%A9+&password=p%40ss+w%26rd%3D%2B%25%3B%C3%A9&keeplogged=1"
        );
        assert_eq!(upstream(step(&doc, "cookie-and-creds", "add", None)), one(""));
        assert_eq!(
            upstream(step(&doc, "login", "search", Some("renewed"))).len(),
            3,
            "a session the site ended is logged in again"
        );
        assert_eq!(
            (
                step(&doc, "cookie", "search", Some("ended"))["status"].as_u64(),
                upstream(step(&doc, "cookie", "search", Some("ended"))).len()
            ),
            (Some(429), 1),
            "with a cookie setting an ended session fails the search"
        );
        let file = |q: &str| vec![("GET".to_string(), format!("/{FILES}?action=download&{q}"))];
        let grabs = |g: &str| {
            all(&doc, g, "grab")
                .into_iter()
                .map(|s| (s["status"].as_u64().unwrap_or(0), upstream(s)))
                .collect::<Vec<_>>()
        };
        let refusal_not_asked_again =
            "`usetoken=1` on what can use a token and is not free; a refusal not asked again without it";
        assert_eq!(
            grabs("token-preferred"),
            [
                (200, file("id=9102")),
                (200, file("id=9309&usetoken=1")),
                (500, file("id=9309&usetoken=1")),
                (429, vec![])
            ],
            "{refusal_not_asked_again}"
        );
        assert_eq!(
            grabs("token-required"),
            [(200, file("id=9309&usetoken=1")), (500, file("id=9309&usetoken=1"))],
            "{refusal_not_asked_again}"
        );
        assert_eq!(grabs("rows"), [(200, file("id=9102")), (200, file("id=9308"))]);
    }

    /// Every step of kind `kind` in group `g`, in order.
    fn all<'a>(doc: &'a Value, g: &str, kind: &str) -> Vec<&'a Value> {
        let group = doc["groups"]
            .as_array()
            .expect("groups")
            .iter()
            .find(|x| x["name"] == g)
            .unwrap_or_else(|| panic!("no group {g}"));
        group["steps"].as_array().expect("steps").iter().filter(|s| s["step"] == kind).collect()
    }

    /// Rows: newest first by `time` read as UTC+8 (ties in the site's order), an RSS search
    /// cut to 50, other searches every row (no limit, no term filter); categories Movies plus
    /// HD for `1080p`, `1080i`, `720p` exactly, UHD for `2160p`, SD for anything else; the free
    /// flags give 0/1 (neutral 0/0), a known free type overrides them; titles HTML-decoded once
    /// and trimmed, a blank one left out; the cover made absolute against the site; IMDb ids
    /// only as `tt` and digits or digits; tokens required leave out what can use none.
    #[test]
    fn greatposterwall_reads_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let rss = step(&doc, "rows", "search", Some("rss"));
        assert_eq!(items(rss).len(), 19);
        let order: Vec<i64> = items(rss)
            .iter()
            .map(|i| i["guid"].as_str().and_then(|g| g.rsplit('=').next()).and_then(|x| x.parse().ok()).unwrap_or(0))
            .collect();
        assert_eq!(
            order,
            [
                9102, 9310, 9309, 9308, 9307, 9306, 9305, 9304, 9101, 9104, 9205, 9204, 9203, 9202, 9201, 9302, 9301,
                9303, 9103
            ]
        );
        assert_eq!(item(rss, 9102)["pubDate"], "Thu, 12 Nov 2026 00:00:00 +0000");
        let cats: Vec<&str> = [9101, 9102, 9104, 9201, 9203, 9204, 9205]
            .iter()
            .map(|&id| item(rss, id)["category"].as_str().unwrap_or(""))
            .collect();
        assert_eq!(cats, ["2000,2040", "2000,2045", "2000,2030", "2000,2040", "2000,2030", "2000,2030", "2000,2030"]);
        let factors: Vec<(&str, &str)> = [9101, 9102, 9103, 9104, 9304, 9305, 9306, 9307, 9308, 9309, 9310]
            .iter()
            .map(|&id| {
                (
                    item(rss, id)["attr:downloadvolumefactor"].as_str().unwrap_or(""),
                    item(rss, id)["attr:uploadvolumefactor"].as_str().unwrap_or(""),
                )
            })
            .collect();
        assert_eq!(
            factors,
            [
                ("1", "1"),
                ("0", "1"),
                ("0", "0"),
                ("0", "1"),
                ("0.75", "1"),
                ("0.5", "1"),
                ("0.25", "1"),
                ("0", "1"),
                ("0", "0"),
                ("1", "1"),
                ("0.5", "1")
            ]
        );
        assert_eq!(
            (item(rss, 9301)["title"].as_str(), item(rss, 9302)["title"].as_str()),
            (Some("Café & <Spécial> \"Quoted\" 2022 1080p"), Some("Spaced.Film.2022.720p-GRP"))
        );
        assert!(item(rss, 9201)["attr:coverurl"].as_str().is_some_and(|c| c.ends_with(":18100/static/covers/902.jpg")));
        assert_eq!(
            (
                item(rss, 9301)["attr:coverurl"].as_str(),
                item(rss, 9301)["attr:imdb"].as_str(),
                item(rss, 9201)["attr:imdb"].as_str()
            ),
            (None, Some("12345678"), None)
        );
        assert_eq!(
            item(rss, 9101)["comments"].as_str().and_then(|c| c.split_once("/torrents.php")).map(|x| x.1),
            Some("?id=901&torrentid=9101")
        );
        assert_eq!(
            (item(rss, 9101)["attr:minimumratio"].as_str(), item(rss, 9101)["attr:minimumseedtime"].as_str()),
            (Some("1"), Some("172800"))
        );
        for (g, case, n) in [
            ("paging", "rss", 50),
            ("paging", "movie-rss", 50),
            ("paging", "limit-big", 50),
            ("paging", "keyword", 80),
            ("paging", "limit-small", 80),
            ("filter", "none", 19),
            ("free-only", "rss", 19),
            ("token-required", "rss", 18),
            ("cats-a", "movies", 19),
            ("file-empty", "file-empty", 3),
            ("file-blank", "file-blank", 3),
        ] {
            assert_eq!(items(step(&doc, g, "search", Some(case))).len(), n, "{g} {case}");
        }
        let one = |g: &str| item(step(&doc, g, "search", Some(g)), 9101).clone();
        assert_eq!(one("file-entities")["title"], "A's &amp; B\u{a0}C A &unknown;");
        assert_eq!(one("time-date")["pubDate"], "Mon, 09 Nov 2026 16:00:00 +0000");
        assert_eq!(one("time-offset")["pubDate"], "Tue, 10 Nov 2026 03:34:56 +0000");
        assert_eq!(one("imdb-bare")["attr:imdb"], "0111161");
        assert!(one("imdb-upper")["attr:imdb"].is_null() && one("imdb-zero")["attr:imdb"].is_null());
        assert_eq!(one("res-spaced")["category"], "2000,2030");
        assert_eq!(one("free-spaced")["attr:downloadvolumefactor"], "1");
        assert_eq!(
            (one("seed-neg")["attr:seeders"].as_str(), one("seed-neg")["attr:peers"].as_str()),
            (Some("-3"), Some("1"))
        );
        assert_eq!(one("leech-sum")["attr:peers"], "-2147483631");
    }

    /// Failures: a status other than 200 (5xx asked again), a redirect, an answer not of
    /// `application/json` (a charset allowed), JSON Newtonsoft refuses (the wrong kind
    /// for a typed field, no `results`) fail the search and back the indexer off; a status
    /// other than `success` (case kept), no `response` or no rows are no releases. A grab
    /// failing (but 404, answered 410) backs off; a magnet is answered 301.
    #[test]
    fn greatposterwall_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for g in [
            "e400",
            "e401",
            "e403",
            "e429",
            "e500",
            "redirect-login",
            "redirect-other",
            "html",
            "notjson",
            "response-list",
            "results-null",
            "results-missing",
            "pages-text",
            "list",
            "empty-body",
            "text-plain",
            "no-type",
        ] {
            assert_eq!(
                (
                    step(&doc, g, "search", Some("keyword"))["status"].as_u64(),
                    step(&doc, g, "search", Some("after"))["status"].as_u64()
                ),
                (Some(429), Some(429)),
                "{g}"
            );
        }
        assert_eq!(
            (
                step(&doc, "bom", "search", Some("keyword"))["status"].as_u64(),
                step(&doc, "bom", "search", Some("after"))["status"].as_u64()
            ),
            (Some(200), Some(200)),
            "bom: skipped on 3.1"
        );
        for g in [
            "failure",
            "bad-creds-200",
            "failure-rows",
            "status-upper",
            "status-missing",
            "response-null",
            "results-empty",
            "object",
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), items(s).len()), (Some(200), 0), "{g}");
        }
        for g in ["trailing-comma", "comment", "charset"] {
            assert_eq!(items(step(&doc, g, "search", Some("keyword"))).len(), 4, "{g}");
        }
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
            "gid-float",
            "torrents-null",
        ] {
            assert_eq!(step(&doc, case, "search", Some(case))["status"], 429, "{case}");
        }
        for (g, status, after) in [
            ("grab-403", 500, 429),
            ("grab-404", 410, 200),
            ("grab-500", 500, 429),
            ("grab-html", 500, 429),
            ("grab-bad", 500, 429),
            ("grab-magnet", 301, 200),
            ("grab-redirect", 200, 200),
            ("grab-login", 500, 429),
            ("grab-session-ended", 500, 429),
        ] {
            assert_eq!(
                (
                    step(&doc, g, "grab", None)["status"].as_u64(),
                    step(&doc, g, "search", Some("after"))["status"].as_u64()
                ),
                (Some(status), Some(after)),
                "{g}"
            );
        }
        for g in ["add-none", "add-user-only", "add-blank", "add-cookie-blank", "add-none-force"] {
            assert_eq!(
                (step(&doc, g, "add", None)["status"].as_u64(), upstream(step(&doc, g, "add", None)).len()),
                (Some(400), 0),
                "{g}: what the validator refuses asks nothing"
            );
        }
        for g in ["login-500", "login-403", "login-429", "login-json", "login-banned", "cookie-and-creds"] {
            assert_eq!(
                step(&doc, g, "force", None)["status"],
                400,
                "{g}: a login failing refuses the add, `forceSave` too"
            );
        }
        let clock = golden(Phase::Clocked);
        for (g, backoff, asks) in [
            ("c-401", 60, 3),
            ("c-403", 60, 1),
            ("c-429", 3600, 1),
            ("c-429-after", 300, 1),
            ("c-503", 60, 3),
            ("c-login-wrong", 60, 3),
        ] {
            let s = step(&clock, g, "search", Some("limited"));
            assert_eq!((s["indexer_status"]["backoff_s"].as_i64(), upstream(s).len()), (Some(backoff), asks), "{g}");
        }
    }
}
