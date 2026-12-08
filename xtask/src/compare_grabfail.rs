//! `cargo xt compare grabfail`: what the pinned Prowlarr answers when a grab fails, and whether
//! the failure puts the indexer into back-off.
//!
//! One mock site per case, each on its own loopback address (127.0.18.x, so Prowlarr's per-host
//! spacing never makes one case wait for another). The indexers are added in the cases' order,
//! then the cases run side by side (`SERIAL=1` one at a time), each reading its own site's log;
//! cases reaching the same helper site run one after another. A Generic Torznab site serves a
//! feed of two releases; a public Cardigann site (`dredgrbenchjson`) a JSON page of two.
//! The first release's link answers the case (a status, a redirect, a page that is not a torrent,
//! a connection closed or refused), the second a torrent. For every case: the indexer added, a
//! search, the first release grabbed (Prowlarr's answer, the site's requests), Prowlarr's
//! `/api/v1/indexerstatus` for it, the second release grabbed and a search again (what a back-off
//! does to both). Prowlarr is inside its first 15 minutes, where every failure backs off 60 s:
//! whether the back-off is there is the question, not its length.
//!
//! Written to `verify/golden/<prowlarr>/grab/grabfail.json`, checked against the rule by `cargo
//! test -p xtask compare_grabfail`. Loopback only, inside the rig namespace.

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
pub const TORZNAB_ERROR: &str =
    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<error code=\"100\" description=\"Incorrect user credentials\"/>\n";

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
    (
        "gfthtml",
        "torznab",
        First::Answer(200, "text/html; charset=utf-8", "<html><body><p>Torrent not found</p></body></html>", &[]),
    ),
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
    rig::Range::GrabFail.site_url(n, site)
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
        routes.push(
            json!({"path": "gone/1.torrent", "status": 404, "content_type": "text/plain", "body": "no such torrent"}),
        );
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

/// The helper site a case's grab reaches besides its own (the other host's or the closing site).
fn helper(first: First) -> Option<&'static str> {
    match first {
        First::RedirectOtherHost => Some(OTHER),
        First::Reset | First::RedirectReset => Some(RESET),
        _ => None,
    }
}

/// Every request the mock logged from `since` on for `site` and the helper site its grab reaches:
/// method, URI, status, site.
fn upstream(site: &str, first: First, since: u64) -> Vec<Value> {
    let mut log = crate::compare::mock_log(site, since);
    if let Some(h) = helper(first) {
        log.extend(crate::compare::mock_log(h, since));
        log.sort_by_key(|e| e["seq"].as_u64());
    }
    log.into_iter()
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
        let r =
            http::get(&rig::prowlarr_url(&format!("/{id}/api?t=search&q=x&apikey={}", self.key)), 120).expect("feed");
        let items = feed_items(&r.body).len();
        let mut out = json!({"status": r.status, "items": items});
        if items == 0 {
            out["body"] = json!(short(&scrub_key(&r.body, &self.key)));
        }
        (r, out)
    }

    /// A grab of `link`: Prowlarr's answer and the site's requests meanwhile.
    fn grab(&self, site: &str, first: First, link: &str) -> Value {
        let since = crate::compare::mock_seq();
        let t = std::time::Instant::now();
        let (r, body) = http::request_bytes("GET", link, &[], None, 150).unwrap_or_else(|e| panic!("{link}: {e}"));
        let ms = t.elapsed().as_millis() as u64;
        std::thread::sleep(SETTLE);
        let file = if body == TORRENT.as_bytes() {
            "torrent".to_string()
        } else {
            short(&scrub_key(&String::from_utf8_lossy(&body), &self.key))
        };
        let headers: Vec<Value> =
            kept_headers(&r).into_iter().filter(|h| h[0] != "content-type" && h[0] != "server").collect();
        json!({"status": r.status, "content_type": r.header("content-type"), "headers": headers, "body": file, "ms": ms, "upstream": upstream(site, first, since)})
    }

    /// Prowlarr's status for the indexer: its back-off in seconds, when it has one.
    fn status(&self, id: u64) -> Value {
        let all = api(&self.key, "GET", "/api/v1/indexerstatus", None).json();
        let Some(s) = all.as_array().and_then(|a| a.iter().find(|s| s["indexerId"].as_u64() == Some(id))) else {
            return json!({"listed": false});
        };
        let secs = |k: &str| s[k].as_str().and_then(crate::compare_ladder::unix);
        let backoff = match (secs("disabledTill"), secs("mostRecentFailure")) {
            (Some(till), Some(failed)) => json!(till - failed),
            _ => Value::Null,
        };
        json!({"listed": true, "backoff_s": backoff, "disabledTill": s["disabledTill"].is_string()})
    }
}

/// One case on its indexer `id`: a search, the first release grabbed, the indexer's status, the
/// second release grabbed, a search again.
fn record_case(run: &Run, i: usize, id: u64) -> Value {
    let (site, kind, first) = CASES[i];
    let url = site_url(site);
    std::thread::sleep(SETTLE);
    let (feed, search) = run.feed(id);
    std::thread::sleep(SETTLE);
    let links: Vec<String> = item_links(&feed.body).into_iter().flatten().collect();
    assert_eq!(links.len(), 2, "{site}: the feed should hold two releases: {:.800}", feed.body);
    let grab = run.grab(site, first, &links[0]);
    let status = run.status(id);
    let second = run.grab(site, first, &links[1]);
    let (_, again) = run.feed(id);
    std::thread::sleep(SETTLE);
    println!(
        "--- {site}: grab {} {:.120} | status {status} | second {} | search {}",
        grab["status"], grab["body"], second["status"], again["status"]
    );
    json!({"site": site, "kind": kind, "id": id, "url": url, "config": site_config(site, kind, first), "first_link": first_link(site, kind, first), "search": search, "grab": grab, "status": status, "second": second, "search_after": again})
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
    let prowlarr = rig::start_prowlarr_for_cases(&data);
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let key = prowlarr.key.clone();
    let schema = api(&key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    let run = Run { key: key.clone() };

    // Every indexer added first, in the cases' order (Prowlarr's ids as when one case ran after
    // another); then the cases side by side, each on its own site and host. Cases whose
    // grab reaches the same helper site run one after another, so each reads only its own.
    let mut ids = Vec::new();
    for &(site, kind, _) in CASES {
        let url = site_url(site);
        let item = if kind == "torznab" {
            crate::compare_newznab::generic_item(&schema, "Torznab", site, url.trim_end_matches('/'), None, None)
        } else {
            let mut item = schema
                .iter()
                .find(|s| s["definitionName"] == CARDIGANN)
                .unwrap_or_else(|| panic!("{CARDIGANN} is not in Prowlarr's schema"))
                .clone();
            item["enable"] = json!(true);
            item["appProfileId"] = json!(1);
            item["priority"] = json!(25);
            item["name"] = json!(site);
            set_field(&mut item, "baseUrl", json!(url));
            item
        };
        let r = api(&key, "POST", "/api/v1/indexer?forceSave=true", Some(&item.to_string()));
        assert_eq!(r.status, 201, "adding {site} failed: {} {:.600}", r.status, r.body);
        ids.push(r.json()["id"].as_u64().expect("id"));
    }
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (i, c) in CASES.iter().enumerate() {
        match helper(c.2).and_then(|h| groups.iter_mut().find(|g| helper(CASES[g[0]].2) == Some(h))) {
            Some(g) => g.push(i),
            None => groups.push(vec![i]),
        }
    }
    let started = std::time::Instant::now();
    let threads = rig::record_threads(groups.len());
    let mut cases: Vec<(usize, Value)> = crate::corpus_search::par_map(&groups, threads, |g| {
        g.iter().map(|&i| (i, record_case(&run, i, ids[i]))).collect::<Vec<_>>()
    })
    .into_iter()
    .flatten()
    .collect();
    cases.sort_by_key(|c| c.0);
    let cases: Vec<Value> = cases.into_iter().map(|c| c.1).collect();
    println!("\n{} cases in {:.0} s ({threads} at once)", CASES.len(), started.elapsed().as_secs_f64());

    let doc = json!({"prowlarr": version, "cases": cases});
    std::fs::write(dir.join("grabfail.json"), serde_json::to_string_pretty(&doc).expect("json") + "\n")
        .expect("write golden");
    println!("\nProwlarr's answers are in {}", dir.display());
    true
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::{CASES, First, MAGNET, OTHER, RESET, first_link, helper, site_config, site_url};
    use crate::rig;

    /// A case reads the helper sites' log only when its grab can reach them (cases run at
    /// once, so another case's requests to a helper must not be counted as its own), and every
    /// helper its first link, a route or the feed names is the one `helper` gives.
    #[test]
    fn each_case_reads_only_the_helper_its_grab_reaches() {
        for &(site, kind, first) in CASES {
            let text = format!("{} {}", first_link(site, kind, first), site_config(site, kind, first));
            for h in [OTHER, RESET] {
                let named = text.contains(site_url(h).as_str());
                assert_eq!(named, helper(first) == Some(h), "{site}: names {h}: {named}, helper {:?}", helper(first));
            }
        }
    }

    pub(super) fn golden() -> Value {
        let version = rig::pin("PROWLARR_VERSION");
        let path = rig::root().join(format!("verify/golden/prowlarr-{version}/grab/grabfail.json"));
        serde_json::from_str(
            &std::fs::read_to_string(&path)
                .unwrap_or_else(|_| panic!("{} is missing: run `cargo xt compare grabfail`", path.display())),
        )
        .expect("json")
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
                assert!(
                    description(c["second"]["body"].as_str().unwrap_or("")).starts_with("Indexer is disabled till "),
                    "{site}"
                );
                assert!(
                    c["second"]["headers"].as_array().is_some_and(|h| h.iter().any(|kv| kv[0] == "retry-after")),
                    "{site}"
                );
            } else {
                assert_eq!((second, search), (Some(200), Some(200)), "{site}");
            }
            // A site's 429 is passed on with its own `Retry-After`; the back-off covers it (the
            // ladder's first step at least as long: 900 s for 600).
            if let First::Answer(429, _, _, headers) = first {
                let retry = headers.iter().find(|h| h.0 == "Retry-After").map(|h| h.1).expect("Retry-After");
                assert!(
                    grab["headers"]
                        .as_array()
                        .is_some_and(|h| h.iter().any(|kv| kv[0] == "retry-after" && kv[1] == retry)),
                    "{site}: {grab}"
                );
                assert_eq!(c["status"]["backoff_s"].as_i64(), Some(900), "{site}");
            } else if backoff {
                assert_eq!(c["status"]["backoff_s"].as_i64(), Some(60), "{site}: inside Prowlarr's first 15 minutes");
            }
            if matches!(first, First::RedirectMagnet) {
                assert!(
                    grab["headers"]
                        .as_array()
                        .is_some_and(|h| h.iter().any(|kv| kv[0] == "location" && kv[1] == MAGNET)),
                    "{site}: {grab}"
                );
            }
            // A redirect on the same host waits the host's spacing (2 s); to another host it
            // does not.
            if matches!(first, First::RedirectSameHost | First::RedirectRelative) {
                assert!(grab["ms"].as_u64().is_some_and(|ms| ms >= 1900), "{site}: {}", grab["ms"]);
            }
        }
    }
}

/// The recording replayed through dredgr's server, in process: per case, local
/// sites built from the case's recorded mock configuration (the site, the other host's and the
/// closing one, each on its own port, so spacing is per site as in the rig), one indexer as
/// Prowlarr had it, the search, the first release grabbed through the feed's link, the
/// indexer's back-off, the second release and a search again. dredgr answers by this rule:
/// Prowlarr's answer and back-off, but a release gone at the site (its link answered 404
/// or 410, after redirects) is 404 without a back-off (EXPLAINED `grab-gone-404`). dredgr's
/// site requests for the grab are Prowlarr's with some left out, in order (a 5xx asked once).
#[cfg(test)]
mod replay {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use dredgr_server::api::{Snapshot, State};
    use dredgr_server::config::{IndexerConfig, TorznabConfig};
    use dredgr_server::indexer::Indexer;
    use serde_json::Value;

    use super::{CARDIGANN, OTHER, RESET, TORRENT};
    use crate::compare_options::replay::{Got, ask};
    use crate::rig;

    /// The requests the case's sites got: site, method, URI, status (0 when closed).
    type Log = Mutex<Vec<(String, String, String, u16)>>;

    /// A local site: the recorded mock configuration of one site (routes, fallback, or the
    /// closing fault), and the case's log.
    struct Site {
        name: String,
        config: Value,
        log: Arc<Log>,
    }

    impl Site {
        /// The answer for `method` and `target`, as the mock gives it: the route of this path
        /// (and query, when the route names one), else the fallback, else 404.
        fn answer(&self, method: &str, target: &str) -> (u16, Vec<(String, String)>, Vec<u8>) {
            let prefix = format!("/site/{}/", self.name);
            let rest = target.strip_prefix(&prefix).unwrap_or(target);
            let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
            let routes = self.config["routes"].as_array().cloned().unwrap_or_default();
            let route = routes.iter().find(|r| {
                r["path"] == path
                    && r["query"].as_str().is_none_or(|q| q == query)
                    && r["method"].as_str().is_none_or(|m| m.eq_ignore_ascii_case(method))
            });
            let Some(r) = route.or(Some(&self.config["fallback"])).filter(|r| r.is_object()) else {
                return (404, Vec::new(), Vec::new());
            };
            let mut headers: Vec<(String, String)> = r["headers"]
                .as_array()
                .map(|h| {
                    h.iter().filter_map(|kv| Some((kv[0].as_str()?.to_string(), kv[1].as_str()?.to_string()))).collect()
                })
                .unwrap_or_default();
            if let Some(ct) = r["content_type"].as_str() {
                headers.push(("Content-Type".into(), ct.into()));
            }
            (r["status"].as_u64().unwrap_or(200) as u16, headers, r["body"].as_str().unwrap_or("").as_bytes().to_vec())
        }
    }

    async fn serve(site: Arc<Site>, listener: tokio::net::TcpListener) {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let reset = site.config["fault"] == "reset";
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = listener.accept().await else { return };
                let site = Arc::clone(&site);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        while let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&buf[..end]).to_string();
                            buf.drain(..end + 4);
                            let mut first = head.split(' ');
                            let (method, target) =
                                (first.next().unwrap_or("").to_string(), first.next().unwrap_or("").to_string());
                            if reset {
                                site.log.lock().unwrap().push((site.name.clone(), method, target, 0));
                                return;
                            }
                            let (status, headers, body) = site.answer(&method, &target);
                            site.log.lock().unwrap().push((site.name.clone(), method, target, status));
                            let mut out = format!("HTTP/1.1 {status} X\r\ncontent-length: {}\r\n", body.len());
                            for (k, v) in &headers {
                                out.push_str(&format!("{k}: {v}\r\n"));
                            }
                            out.push_str("\r\n");
                            let mut bytes = out.into_bytes();
                            bytes.extend_from_slice(&body);
                            if s.write_all(&bytes).await.is_err() {
                                return;
                            }
                        }
                        match s.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                });
            }
        });
    }

    /// The `host:port` part of a recorded site URL.
    fn host(url: &str) -> String {
        url.split("://").nth(1).and_then(|r| r.split('/').next()).expect("a host").to_string()
    }

    /// What dredgr answers where Prowlarr answered `c`: (status, whether the indexer backs off).
    fn due(c: &Value) -> (u64, bool) {
        let last = c["grab"]["upstream"]
            .as_array()
            .and_then(|u| u.iter().rfind(|e| !e["uri"].as_str().unwrap_or("").contains("api")))
            .and_then(|e| e["status"].as_u64());
        if matches!(last, Some(404 | 410)) {
            return (404, false);
        }
        (c["grab"]["status"].as_u64().expect("status"), c["status"]["listed"].as_bool().expect("listed"))
    }

    fn requests(log: &Log) -> Vec<(String, String)> {
        log.lock().unwrap().drain(..).filter(|e| !e.2.contains("api")).map(|e| (e.0, e.2)).collect()
    }

    /// Whether `ours` is `theirs` with some left out, in order.
    fn subsequence(ours: &[(String, String)], theirs: &[(String, String)]) -> bool {
        let mut it = theirs.iter();
        ours.iter().all(|o| it.any(|t| t == o))
    }

    fn error_code(body: &str) -> Option<&str> {
        body.split("<error code=\"").nth(1).and_then(|r| r.split('"').next())
    }

    /// One case through the server; its differences.
    async fn case(c: Value) -> Vec<String> {
        let site = c["site"].as_str().expect("site").to_string();
        let kind = c["kind"].as_str().expect("kind").to_string();
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut text = c["config"].to_string();
        let mut url = c["url"].as_str().expect("url").to_string();
        let mut configs = vec![(site.clone(), c["config"].clone())];
        configs.push((OTHER.into(), serde_json::json!({"routes": [{"path": "dl/9.torrent", "content_type": "application/x-bittorrent", "body": TORRENT}]})));
        configs.push((RESET.into(), serde_json::json!({"fault": "reset"})));
        let mut listeners = Vec::new();
        for (name, _) in &configs {
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
            let from = host(&super::site_url(name));
            let to = l.local_addr().expect("addr").to_string();
            text = text.replace(&format!("//{from}/"), &format!("//{to}/"));
            url = url.replace(&format!("//{from}/"), &format!("//{to}/"));
            listeners.push(l);
        }
        // Bound for the whole case but never listening: refused, and no other case's listener
        // can be given the port (a dropped listener's port was).
        let refusing = tokio::net::TcpSocket::new_v4().expect("socket");
        refusing.bind("127.0.0.1:0".parse().expect("addr")).expect("bind");
        let closed = refusing.local_addr().expect("addr").to_string();
        text = text.replace("//127.0.18.252:1/", &format!("//{closed}/"));
        configs[0].1 = serde_json::from_str(&text).expect("config");
        for ((name, config), l) in configs.into_iter().zip(listeners) {
            serve(Arc::new(Site { name, config, log: Arc::clone(&log) }), l).await;
        }
        let cfg = if kind == "torznab" {
            let tz = TorznabConfig { api_path: "/api".into(), api_key: None, additional_parameters: None };
            IndexerConfig {
                id: 1,
                name: site.clone(),
                definition: None,
                torznab: Some(tz),
                native: None,
                newznab: None,
                base_url: url.trim_end_matches('/').to_string(),
                settings: Vec::new(),
                request_timeout_s: None,
                tags: Vec::new(),
                sync_profile: 1,
                options: Default::default(),
                source: Default::default(),
            }
        } else {
            let def = rig::root().join(format!("rig/defs/{CARDIGANN}.yml"));
            IndexerConfig {
                id: 1,
                name: site.clone(),
                definition: Some(def),
                torznab: None,
                native: None,
                newznab: None,
                base_url: url.clone(),
                settings: Vec::new(),
                request_timeout_s: None,
                tags: Vec::new(),
                sync_profile: 1,
                options: Default::default(),
                source: Default::default(),
            }
        };
        let state = Arc::new(State {
            api_key: "k".into(),
            url_base: String::new(),
            deadline: Duration::from_secs(20).into(),
            config: dredgr_server::store::Current::new(Snapshot {
                indexers: [(1, Arc::new(Indexer::new(cfg)))].into_iter().collect(),
            }),
            hosts: Default::default(),
            zone: dredgr_server::tz::LocalZone::utc(),
            links: dredgr_server::links::LinkKey::from_bytes([7; dredgr_server::links::KEY_LEN]),
            system: Default::default(),
        });
        let mut diffs = Vec::new();
        let feed = ask(&state, "/1/api?t=search&q=x&apikey=k").await;
        let links: Vec<String> = feed
            .body
            .split("<enclosure url=\"")
            .skip(1)
            .filter_map(|s| s.split('"').next())
            .map(|l| l.replace("&amp;", "&"))
            .collect();
        if feed.status != 200 || links.len() != 2 {
            return vec![format!("{site}: the search: {} {:.300}", feed.status, feed.body)];
        }
        // As Prowlarr's run: the grab after the host's spacing has passed.
        tokio::time::sleep(super::SETTLE).await;
        requests(&log);
        let path = |l: &str| l.strip_prefix("http://localhost:9696").expect("dredgr's link").to_string();
        let started = std::time::Instant::now();
        let got: Got = ask(&state, &path(&links[0])).await;
        let ms = started.elapsed().as_millis();
        let ours = requests(&log);
        let theirs: Vec<(String, String)> = c["grab"]["upstream"]
            .as_array()
            .expect("upstream")
            .iter()
            .filter(|u| !u["uri"].as_str().unwrap_or("").contains("api"))
            .map(|u| (u["site"].as_str().unwrap_or("").to_string(), u["uri"].as_str().unwrap_or("").to_string()))
            .collect();
        let (status, backoff) = due(&c);
        if u64::from(got.status) != status {
            diffs.push(format!("{site}: grab: due {status} | dredgr {} {:.200}", got.status, got.body));
        }
        match got.status {
            200 if got.body != TORRENT => diffs.push(format!("{site}: the file: {:.100}", got.body)),
            301 if got.location.as_deref() != Some(super::MAGNET) => {
                diffs.push(format!("{site}: sent to {:?}", got.location))
            }
            200 | 301 => {}
            s if error_code(&got.body) != Some(&s.to_string()) => {
                diffs.push(format!("{site}: the error document's code is not the status: {}", got.body))
            }
            _ => {}
        }
        if status == 429 && got.retry_after.as_deref() != Some("600") {
            diffs.push(format!("{site}: Retry-After {:?}, the site's 600", got.retry_after));
        }
        // A redirect's hops are Prowlarr's exactly (the fifth answer ends a loop); elsewhere a
        // closed connection may be tried fewer times.
        let exact = site.contains("302") && !site.ends_with("reset");
        if !subsequence(&ours, &theirs) || (ours.is_empty() && !theirs.is_empty()) || (exact && ours != theirs) {
            diffs.push(format!("{site}: requests: prowlarr {theirs:?} | dredgr {ours:?}"));
        }
        if site.ends_with("302") || site.ends_with("302rel") {
            if ms < 1900 {
                diffs.push(format!("{site}: a redirect on the same host after {ms} ms, not spaced"));
            }
        } else if site.ends_with("302other") && ms >= 1900 {
            diffs.push(format!("{site}: a redirect to another host waited {ms} ms"));
        }
        let ix = state.indexer(1).expect("indexer");
        let left = ix.disabled(dredgr_server::indexer::UnixMs::now()).map(|(left, _)| left);
        if left.is_some() != backoff {
            diffs.push(format!("{site}: back-off: due {backoff} | dredgr {left:?}"));
        }
        if let (Some(left), Some(theirs)) = (left, c["status"]["backoff_s"].as_u64())
            && (left > theirs || left + 5 < theirs)
        {
            diffs.push(format!("{site}: back-off of {left} s, Prowlarr's {theirs} s"));
        }
        tokio::time::sleep(super::SETTLE).await;
        let second = ask(&state, &path(&links[1])).await;
        let again = ask(&state, "/1/api?t=search&q=x&apikey=k").await;
        let asked = requests(&log);
        if backoff {
            if (second.status, again.status) != (429, 429)
                || !second.body.contains("Indexer is disabled till ")
                || second.retry_after.is_none()
                || !asked.is_empty()
            {
                diffs.push(format!(
                    "{site}: in back-off: second grab {} {:.120}, search {}, site asked {asked:?}",
                    second.status, second.body, again.status
                ));
            }
        } else if (second.status, again.status) != (200, 200) || second.body != TORRENT {
            diffs.push(format!(
                "{site}: after the grab: second grab {} {:.120}, search {}",
                second.status, second.body, again.status
            ));
        }
        diffs
    }

    #[tokio::test]
    async fn failed_grabs_through_the_server_by_the_rule() {
        let g = super::tests::golden();
        let cases = g["cases"].as_array().cloned().expect("cases");
        assert_eq!(cases.len(), super::CASES.len());
        let runs: Vec<_> = cases.into_iter().map(|c| tokio::spawn(case(c))).collect();
        let mut all = Vec::new();
        for r in runs {
            all.extend(r.await.expect("case"));
        }
        assert!(all.is_empty(), "{} difference(s):\n{}", all.len(), all.join("\n"));
    }
}
