//! `cargo xt compare grabfail`: what the pinned Prowlarr answers when a grab fails, and whether
//! the failure puts the indexer into back-off (DL-c1, D-205).
//!
//! One mock site per case, each on its own loopback address (127.0.18.x, no other xtask uses it,
//! so Prowlarr's per-host spacing never makes one case wait for another). A Generic Torznab site
//! serves a feed of two releases; a public Cardigann site (`dredgrbenchjson`) a JSON page of two.
//! The first release's link answers the case (a status, a redirect, a page that is not a torrent,
//! a connection closed or refused), the second a torrent. For every case: the indexer added, a
//! search, the first release grabbed (Prowlarr's answer, the site's requests), Prowlarr's
//! `/api/v1/indexerstatus` for it, the second release grabbed and a search again (what a back-off
//! does to both). Prowlarr is inside its first 15 minutes, where every failure backs off 60 s
//! (D-167): the back-off is there or not, its length is not the question.
//!
//! Written to `verify/golden/<prowlarr>/grab/grabfail.json`, checked against the rule by `cargo
//! test -p xtask compare_grabfail`. Loopback only, inside the rig namespace (~5 min).

use std::time::Duration;

use serde_json::{Value, json};

use crate::compare::{api, feed_items, install_defs, kept_headers, mock, scrub_key};
use crate::compare_newznab::{RSS, page};
use crate::compare_options::{CAPS, TORRENT, item_links};
use crate::compare_sync::set_field;
use crate::http;
use crate::rig;

/// Long enough for Prowlarr's per-host spacing (2 s) and for requests it sends after answering.
const SETTLE: Duration = Duration::from_millis(2300);

/// The Cardigann definition the Cardigann cases run on: public, JSON, links `download/<id>.torrent`.
pub const CARDIGANN: &str = "dredgrbenchjson";

/// A magnet link a site redirects to.
pub const MAGNET: &str = "magnet:?xt=urn:btih:3333333333333333333333333333333333333333&dn=three";

/// A Torznab site's error document, as Torznab sites answer a bad or exhausted API key.
pub const TORZNAB_ERROR: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<error code=\"100\" description=\"Incorrect user credentials\"/>\n";

/// How the first release's link answers.
#[derive(Clone, Copy, Debug)]
pub enum First {
    /// This status, content type and body, with these headers.
    Answer(u16, &'static str, &'static str, &'static [(&'static str, &'static str)]),
    /// A redirect to the second release's file on the same site, `Location` absolute.
    RedirectSameHost,
    /// A redirect to the second release's file, `Location` relative to the link.
    RedirectRelative,
    /// A redirect to a torrent on another host (`gfother`).
    RedirectOtherHost,
    /// A redirect to `MAGNET`.
    RedirectMagnet,
    /// A redirect to itself.
    RedirectLoop,
    /// A redirect to a path of the same site that answers 404.
    RedirectTo404,
    /// A redirect to the site that closes the connection without answering (`gfreset`).
    RedirectReset,
    /// The link is on a site that closes the connection without answering (`gfreset`).
    Reset,
    /// The link is on a port nothing listens on.
    Refused,
}

/// The cases: (site name, Torznab or Cardigann, the first link's answer).
pub const CASES: &[(&str, &str, First)] = &[
    ("gftok", "torznab", First::Answer(200, "application/x-bittorrent", TORRENT, &[])),
    ("gft404", "torznab", First::Answer(404, "text/plain", "no such torrent", &[])),
    ("gft410", "torznab", First::Answer(410, "text/plain", "gone", &[])),
    ("gft403", "torznab", First::Answer(403, "text/plain", "forbidden", &[])),
    ("gft429", "torznab", First::Answer(429, "text/plain", "slow down", &[("Retry-After", "600")])),
    ("gft500", "torznab", First::Answer(500, "text/plain", "broken", &[])),
    ("gft503", "torznab", First::Answer(503, "text/plain", "busy", &[("Retry-After", "120")])),
    ("gfthtml", "torznab", First::Answer(200, "text/html; charset=utf-8", "<html><body><p>Torrent not found</p></body></html>", &[])),
    ("gfttext", "torznab", First::Answer(200, "text/plain", "hello", &[])),
    ("gftempty", "torznab", First::Answer(200, "application/x-bittorrent", "", &[])),
    ("gftbad", "torznab", First::Answer(200, "application/x-bittorrent", "d3:fooi1ee", &[])),
    ("gftxml", "torznab", First::Answer(200, "application/xml", TORZNAB_ERROR, &[])),
    ("gft302", "torznab", First::RedirectSameHost),
    ("gft302rel", "torznab", First::RedirectRelative),
    ("gft302other", "torznab", First::RedirectOtherHost),
    ("gft302magnet", "torznab", First::RedirectMagnet),
    ("gft302loop", "torznab", First::RedirectLoop),
    ("gft302to404", "torznab", First::RedirectTo404),
    ("gftreset", "torznab", First::Reset),
    ("gftrefused", "torznab", First::Refused),
    ("gfcok", "cardigann", First::Answer(200, "application/x-bittorrent", TORRENT, &[])),
    ("gfc404", "cardigann", First::Answer(404, "text/plain", "no such torrent", &[])),
    ("gfc410", "cardigann", First::Answer(410, "text/plain", "gone", &[])),
    ("gfc429", "cardigann", First::Answer(429, "text/plain", "slow down", &[("Retry-After", "600")])),
    ("gfc500", "cardigann", First::Answer(500, "text/plain", "broken", &[])),
    ("gfctext", "cardigann", First::Answer(200, "text/plain", "hello", &[])),
    ("gfcempty", "cardigann", First::Answer(200, "application/x-bittorrent", "", &[])),
    ("gfcbad", "cardigann", First::Answer(200, "application/x-bittorrent", "d3:fooi1ee", &[])),
    ("gfc302magnet", "cardigann", First::RedirectMagnet),
    // A Cardigann definition writes its links on its own site: the closing site is reached
    // through a redirect.
    ("gfc302reset", "cardigann", First::RedirectReset),
];

/// The site serving the other host's torrent, and the one that closes every connection.
pub const OTHER: &str = "gfother";
pub const RESET: &str = "gfreset";

/// A site's address: its own loopback address.
pub fn site_url(site: &str) -> String {
    let n = match site {
        OTHER => 250,
        RESET => 251,
        _ => CASES.iter().position(|c| c.0 == site).expect("a case's site") + 1,
    };
    format!("http://127.0.18.{n}:{}/site/{site}/", rig::MOCK_PORT)
}

/// The path (under the site) of a case's first and second release.
pub fn file_paths(kind: &str) -> (&'static str, &'static str) {
    if kind == "torznab" { ("dl/1.torrent", "dl/2.torrent") } else { ("download/1.torrent", "download/2.torrent") }
}

/// The first release's link: on the case's site, or where the case puts it.
pub fn first_link(site: &str, kind: &str, first: First) -> String {
    let (one, _) = file_paths(kind);
    match first {
        First::Reset => format!("{}{one}", site_url(RESET)),
        First::Refused => format!("http://127.0.18.252:1/site/{site}/{one}"),
        _ => format!("{}{one}", site_url(site)),
    }
}

/// The Torznab feed: two releases, the first linking to `first`, the second to the site's
/// `dl/2.torrent`.
pub fn torznab_feed(base: &str, first: &str) -> String {
    let item = |n: u32, link: &str, hour: u32| {
        let link = link.replace('&', "&amp;");
        format!(
            "<item>\n  <title>Release {n}</title>\n  <guid>{base}details/{n}</guid>\n  <link>{link}</link>\n  <pubDate>Tue, 10 Nov 2026 {hour:02}:00:00 +0000</pubDate>\n  <size>1000</size>\n  <enclosure url=\"{link}\" length=\"1000\" type=\"application/x-bittorrent\"/>\n  <torznab:attr name=\"category\" value=\"5000\"/>\n  <torznab:attr name=\"seeders\" value=\"5\"/>\n</item>\n"
        )
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rss version=\"2.0\" xmlns:atom=\"http://www.w3.org/2005/Atom\" xmlns:torznab=\"http://torznab.com/schemas/2015/feed\">\n<channel>\n<title>dredgr grab failure probe</title>\n<link>{base}</link>\n{}{}</channel>\n</rss>\n",
        item(1, first, 10),
        item(2, &format!("{base}dl/2.torrent"), 9)
    )
}

/// The Cardigann site's JSON page: releases 1 (newer) and 2.
pub fn cardigann_page() -> String {
    let row = |id: u32, unix: u64| json!({"id": id, "name": format!("Release {id}"), "category_id": 2, "info_hash": format!("{id:040}"), "size": 1000, "seeders": 5, "leechers": 1, "completed": 3, "created_unix": unix, "freeleech": 0});
    json!({"data": [row(1, 1_794_312_000), row(2, 1_794_308_400)]}).to_string()
}

/// The first link's route on its site, for the cases answered there.
fn first_route(base: &str, kind: &str, first: First) -> Option<Value> {
    let (one, two) = file_paths(kind);
    let redirect = |to: String| json!({"path": one, "status": 302, "content_type": "text/plain", "headers": [["Location", to]], "body": ""});
    Some(match first {
        First::Answer(status, ct, body, headers) => {
            json!({"path": one, "status": status, "content_type": ct, "body": body, "headers": headers.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>()})
        }
        First::RedirectSameHost => redirect(format!("{base}{two}")),
        First::RedirectRelative => redirect("2.torrent".to_string()),
        First::RedirectOtherHost => redirect(format!("{}dl/9.torrent", site_url(OTHER))),
        First::RedirectMagnet => redirect(MAGNET.to_string()),
        First::RedirectLoop => redirect(format!("{base}{one}")),
        First::RedirectTo404 => redirect(format!("{base}gone/1.torrent")),
        First::RedirectReset => redirect(format!("{}{one}", site_url(RESET))),
        First::Reset | First::Refused => return None,
    })
}

/// A case's mock site.
pub fn site_config(site: &str, kind: &str, first: First) -> Value {
    let base = site_url(site);
    let (_, two) = file_paths(kind);
    let mut routes = vec![json!({"path": two, "content_type": "application/x-bittorrent", "body": TORRENT})];
    if let Some(r) = first_route(&base, kind, first) {
        routes.push(r);
    }
    if matches!(first, First::RedirectTo404) {
        routes.push(json!({"path": "gone/1.torrent", "status": 404, "content_type": "text/plain", "body": "no such torrent"}));
    }
    if kind == "torznab" {
        routes.push(json!({"path": "api", "query": "t=caps", "content_type": "application/xml", "body": page(CAPS)}));
        let feed = torznab_feed(&base, &first_link(site, kind, first));
        json!({"kind": "xml", "total": 0, "record": true, "routes": routes, "fallback": {"status": 200, "content_type": RSS, "body": feed}})
    } else {
        routes.push(json!({"path": "api/torrents", "content_type": "application/json", "body": cardigann_page()}));
        json!({"kind": "json", "total": 0, "record": true, "routes": routes})
    }
}

/// Every request the mock logged for `site` (the other host's and the closing site's too, which
/// only a case's grab reaches): method, URI, status, site.
fn upstream(site: &str) -> Vec<Value> {
    let log = mock("GET", "/__mock/log", None).json().as_array().cloned().unwrap_or_default();
    log.into_iter()
        .filter(|e| e["site"] == site || e["site"] == OTHER || e["site"] == RESET)
        .map(|e| json!({"site": e["site"], "method": e["method"], "uri": e["uri"], "status": e["status"]}))
        .collect()
}

fn short(s: &str) -> String {
    s.chars().take(800).collect()
}

struct Run {
    key: String,
}

impl Run {
    fn feed(&self, id: u64) -> (http::Reply, Value) {
        mock("DELETE", "/__mock/log", None);
        let r = http::get(&rig::prowlarr_url(&format!("/{id}/api?t=search&q=x&apikey={}", self.key)), 120).expect("feed");
        let items = feed_items(&r.body).len();
        let mut out = json!({"status": r.status, "items": items});
        if items == 0 {
            out["body"] = json!(short(&scrub_key(&r.body, &self.key)));
        }
        (r, out)
    }

    /// A grab of `link`: Prowlarr's answer and the site's requests meanwhile.
    fn grab(&self, site: &str, link: &str) -> Value {
        mock("DELETE", "/__mock/log", None);
        let t = std::time::Instant::now();
        let (r, body) = http::request_bytes("GET", link, &[], None, 150).unwrap_or_else(|e| panic!("{link}: {e}"));
        let ms = t.elapsed().as_millis() as u64;
        std::thread::sleep(SETTLE);
        let file = if body == TORRENT.as_bytes() { "torrent".to_string() } else { short(&scrub_key(&String::from_utf8_lossy(&body), &self.key)) };
        let headers: Vec<Value> = kept_headers(&r).into_iter().filter(|h| h[0] != "content-type" && h[0] != "server").collect();
        json!({"status": r.status, "content_type": r.header("content-type"), "headers": headers, "body": file, "ms": ms, "upstream": upstream(site)})
    }

    /// Prowlarr's status for the indexer: its back-off in seconds, when it has one.
    fn status(&self, id: u64) -> Value {
        let all = api(&self.key, "GET", "/api/v1/indexerstatus", None).json();
        let Some(s) = all.as_array().and_then(|a| a.iter().find(|s| s["indexerId"].as_u64() == Some(id))) else { return json!({"listed": false}) };
        let secs = |k: &str| s[k].as_str().and_then(crate::compare_ladder::unix);
        let backoff = match (secs("disabledTill"), secs("mostRecentFailure")) {
            (Some(till), Some(failed)) => json!(till - failed),
            _ => Value::Null,
        };
        json!({"listed": true, "backoff_s": backoff, "disabledTill": s["disabledTill"].is_string()})
    }
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/grab"));
    std::fs::create_dir_all(&dir).expect("golden dir");
    for &(site, kind, first) in CASES {
        let r = mock("PUT", &format!("/__mock/sites/{site}"), Some(&site_config(site, kind, first).to_string()));
        assert_eq!(r.status, 200, "mock rejected {site}: {}", r.body);
    }
    let other = json!({"kind": "xml", "total": 0, "record": true, "routes": [{"path": "dl/9.torrent", "content_type": "application/x-bittorrent", "body": TORRENT}]});
    assert_eq!(mock("PUT", &format!("/__mock/sites/{OTHER}"), Some(&other.to_string())).status, 200);
    let reset = json!({"kind": "xml", "total": 0, "record": true, "fault": "reset"});
    assert_eq!(mock("PUT", &format!("/__mock/sites/{RESET}"), Some(&reset.to_string())).status, 200);

    let data = rig::run_dir().join("prowlarr-grabfail");
    let _ = std::fs::remove_dir_all(&data);
    let targets: Vec<String> = CASES.iter().filter(|c| c.1 == "cardigann").map(|c| site_url(c.0)).collect();
    let target_refs: Vec<(&str, &str)> = targets.iter().map(|u| (CARDIGANN, u.as_str())).collect();
    install_defs(&data, &[CARDIGANN], &target_refs);
    let prowlarr = rig::start_prowlarr_at(&data);
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let key = prowlarr.key.clone();
    let schema = api(&key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    let run = Run { key: key.clone() };

    let mut cases = Vec::new();
    for &(site, kind, first) in CASES {
        let url = site_url(site);
        let item = if kind == "torznab" {
            crate::compare_newznab::generic_item(&schema, "Torznab", site, url.trim_end_matches('/'), None, None)
        } else {
            let mut item = schema.iter().find(|s| s["definitionName"] == CARDIGANN).unwrap_or_else(|| panic!("{CARDIGANN} is not in Prowlarr's schema")).clone();
            item["enable"] = json!(true);
            item["appProfileId"] = json!(1);
            item["priority"] = json!(25);
            item["name"] = json!(site);
            set_field(&mut item, "baseUrl", json!(url));
            item
        };
        let r = api(&key, "POST", "/api/v1/indexer?forceSave=true", Some(&item.to_string()));
        assert_eq!(r.status, 201, "adding {site} failed: {} {:.600}", r.status, r.body);
        let id = r.json()["id"].as_u64().expect("id");
        std::thread::sleep(SETTLE);
        let (feed, search) = run.feed(id);
        std::thread::sleep(SETTLE);
        let links: Vec<String> = item_links(&feed.body).into_iter().flatten().collect();
        assert_eq!(links.len(), 2, "{site}: the feed should hold two releases: {:.800}", feed.body);
        let grab = run.grab(site, &links[0]);
        let status = run.status(id);
        let second = run.grab(site, &links[1]);
        let (_, again) = run.feed(id);
        std::thread::sleep(SETTLE);
        println!("--- {site}: grab {} {:.120} | status {status} | second {} | search {}", grab["status"], grab["body"], second["status"], again["status"]);
        cases.push(json!({"site": site, "kind": kind, "id": id, "url": url, "config": site_config(site, kind, first), "first_link": first_link(site, kind, first), "search": search, "grab": grab, "status": status, "second": second, "search_after": again}));
    }

    let doc = json!({"prowlarr": version, "cases": cases});
    std::fs::write(dir.join("grabfail.json"), serde_json::to_string_pretty(&doc).expect("json") + "\n").expect("write golden");
    println!("\nProwlarr's answers are in {}", dir.display());
    true
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::{CASES, First, MAGNET};
    use crate::rig;

    fn golden() -> Value {
        let version = rig::pin("PROWLARR_VERSION");
        let path = rig::root().join(format!("verify/golden/prowlarr-{version}/grab/grabfail.json"));
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("{} is missing: run `cargo xt compare grabfail`", path.display()))).expect("json")
    }

    /// Prowlarr 2.7.0's answer to a failed grab, by the rule read from the recording: (status,
    /// the start of the error's description or "" for none, whether the indexer backs off, how
    /// many requests the site saw).
    fn rule(first: First) -> (u16, &'static str, bool, usize) {
        const FAILED: &str = "Download failed";
        const INVALID: &str = "Invalid torrent file contents. Reason: ";
        match first {
            // The file: answered as it is.
            First::Answer(200, _, body, _) if body == super::TORRENT => (200, "", false, 1),
            // Anything else at 200 is not a torrent: checked, refused, backed off.
            First::Answer(200, "text/html; charset=utf-8", ..) => (500, FAILED, true, 1),
            First::Answer(200, ..) => (500, INVALID, true, 1),
            // The site's 404 alone means the release is gone: 410, no back-off.
            First::Answer(404, ..) => (410, FAILED, false, 1),
            // The site's 429: passed on with its `Retry-After`, the back-off at least that long.
            First::Answer(429, ..) => (429, FAILED, true, 1),
            // Every other status (410 and 403 too): 500, backed off, not asked again (5xx
            // included).
            First::Answer(..) => (500, FAILED, true, 1),
            // Redirects are followed (each hop spaced as any request to the host), to a magnet
            // too, which the app is sent to.
            First::RedirectSameHost | First::RedirectRelative | First::RedirectOtherHost => (200, "", false, 2),
            First::RedirectMagnet => (301, "", false, 1),
            First::RedirectTo404 => (410, FAILED, false, 2),
            // Four redirects at most: the fifth answer ends the grab.
            First::RedirectLoop => (500, FAILED, true, 5),
            // A connection closed unanswered is tried four times; the exception is the message.
            First::Reset => (500, "An error occurred while sending the request.", true, 4),
            First::RedirectReset => (500, "An error occurred while sending the request.", true, 5),
            First::Refused => (500, "One or more errors occurred. (Connection refused)", true, 0),
        }
    }

    fn description(body: &str) -> &str {
        body.split("description=\"").nth(1).and_then(|d| d.split('"').next()).unwrap_or("")
    }

    #[test]
    fn every_failed_grab_is_answered_by_the_rule() {
        let g = golden();
        let cases = g["cases"].as_array().expect("cases");
        assert_eq!(cases.len(), CASES.len(), "a case was added or dropped: record again");
        for (c, &(site, kind, first)) in cases.iter().zip(CASES) {
            assert_eq!(c["site"], site);
            let (status, desc, backoff, asked) = rule(first);
            let grab = &c["grab"];
            assert_eq!(grab["status"].as_u64(), Some(status as u64), "{site}: {grab}");
            let body = grab["body"].as_str().unwrap_or("");
            if desc.is_empty() {
                assert!(!body.contains("<error"), "{site}: {body}");
            } else {
                assert!(description(body).starts_with(desc), "{site}: {body}");
                assert!(body.contains(&format!("<error code=\"{status}\"")), "{site}: the code is the status: {body}");
            }
            let ups = grab["upstream"].as_array().expect("upstream");
            // The Cardigann site's own search may share the log window: count the grab's file
            // requests only.
            let files = ups.iter().filter(|u| u["uri"].as_str().is_some_and(|p| !p.contains("api"))).count();
            assert_eq!(files, asked, "{site} ({kind}): {ups:?}");
            assert_eq!(c["status"]["listed"].as_bool(), Some(backoff), "{site}: {}", c["status"]);
            // In back-off the next grab and the search are refused with Prowlarr's 429 and the
            // time left; otherwise both work.
            let (second, search) = (c["second"]["status"].as_u64(), c["search_after"]["status"].as_u64());
            if backoff {
                assert_eq!((second, search), (Some(429), Some(429)), "{site}");
                assert!(description(c["second"]["body"].as_str().unwrap_or("")).starts_with("Indexer is disabled till "), "{site}");
                assert!(c["second"]["headers"].as_array().is_some_and(|h| h.iter().any(|kv| kv[0] == "retry-after")), "{site}");
            } else {
                assert_eq!((second, search), (Some(200), Some(200)), "{site}");
            }
            // A site's 429 is passed on with its own `Retry-After`; the back-off covers it (the
            // ladder's first step at least as long: 900 s for 600).
            if let First::Answer(429, _, _, headers) = first {
                let retry = headers.iter().find(|h| h.0 == "Retry-After").map(|h| h.1).expect("Retry-After");
                assert!(grab["headers"].as_array().is_some_and(|h| h.iter().any(|kv| kv[0] == "retry-after" && kv[1] == retry)), "{site}: {grab}");
                assert_eq!(c["status"]["backoff_s"].as_i64(), Some(900), "{site}");
            } else if backoff {
                assert_eq!(c["status"]["backoff_s"].as_i64(), Some(60), "{site}: inside Prowlarr's first 15 minutes");
            }
            if matches!(first, First::RedirectMagnet) {
                assert!(grab["headers"].as_array().is_some_and(|h| h.iter().any(|kv| kv[0] == "location" && kv[1] == MAGNET)), "{site}: {grab}");
            }
            // A redirect on the same host waits the host's spacing (2 s); to another host it
            // does not.
            if matches!(first, First::RedirectSameHost | First::RedirectRelative) {
                assert!(grab["ms"].as_u64().is_some_and(|ms| ms >= 1900), "{site}: {}", grab["ms"]);
            }
        }
    }
}
