//! `cargo xt compare webhookgrab`: what the pinned Prowlarr's Webhook notification
//! sends when an app grabs a release through Prowlarr's download link (`Grab` events): which
//! grabs send one (a file, a failure, a magnet the site redirects to, an indexer that hands out
//! the site's link, a grab Prowlarr's own UI makes),
//! to which webhooks (`onGrab`, `includeManualGrabs`, tags), with what body, and what a receiver
//! answering 500 does to Prowlarr's health.
//!
//! Five receivers: every grab by POST (manual ones too); API grabs only, by PUT with a user and
//! password; one with a tag only one indexer has; one wanting health events only; one answering
//! 500. Four indexers: Generic Torznab without and with the tag, one set to hand out the site's
//! link (`redirect`), and a public Cardigann definition (`dredgrbenchjson`).
//!
//! Written to `verify/golden/<prowlarr>/webhook/grab.json`: each grab with Prowlarr's answer, the
//! site's requests and what each receiver got (method, path, headers, the body as JSON). Nothing
//! leaves loopback; it runs inside the rig namespace. Replayed by `dredgr_server`'s webhook tests.

use std::time::Duration;

use serde_json::{Value, json};

use crate::compare::{api, feed_items, install_defs, mock, mock_log, mock_seq};
use crate::compare_grabfail::{CARDIGANN, MAGNET, cardigann_page};
use crate::compare_newznab::{RSS, page};
use crate::compare_options::{CAPS, TORRENT, item_links};
use crate::compare_sync::set_field;
use crate::{http, rig};

/// The receivers: (name, answer status).
const RECEIVERS: &[(&str, u16)] = &[("hgall", 200), ("hgapi", 200), ("hgtag", 200), ("hghealth", 200), ("hgdown", 500)];
/// The indexers' sites: (site, kind).
const SITES: &[(&str, &str)] =
    &[("hgtz", "torznab"), ("hgtztag", "torznab"), ("hgtzredir", "torznab"), ("hgcard", "cardigann")];
/// Release titles of the Torznab feeds: a file, a link the site refuses, a magnet behind a
/// redirect.
const TITLES: &[&str] =
    &["Show.S01E01.1080p.WEB-DL.x264-GRP", "Film (2024) [1080p] Ünïcode & more", "Magnet.Show.S02E03.720p"];
/// Prowlarr's per-host spacing (2 s) and the event's sending after the answer.
const SETTLE: Duration = Duration::from_millis(3000);
const SONARR: &str = "Sonarr/4.0.9.2244 (ubuntu 22.04)";

fn site_url(site: &str) -> String {
    format!("http://127.0.7.1:{}/site/{site}/", rig::MOCK_PORT)
}

/// A Torznab feed of [`TITLES`], linking to `dl/1.torrent` (a file), `dl/2.torrent` (404) and
/// `dl/3.torrent` (a redirect to a magnet).
fn feed(base: &str) -> String {
    let mut items = String::new();
    for (i, title) in TITLES.iter().enumerate() {
        let n = i + 1;
        let title = title.replace('&', "&amp;");
        items.push_str(&format!(
            "<item>\n  <title>{title}</title>\n  <guid>{base}details/{n}</guid>\n  <link>{base}dl/{n}.torrent</link>\n  <pubDate>Tue, 10 Nov 2026 1{n}:00:00 +0000</pubDate>\n  <size>{}</size>\n  <description>A description</description>\n  <enclosure url=\"{base}dl/{n}.torrent\" length=\"1000\" type=\"application/x-bittorrent\"/>\n  <torznab:attr name=\"category\" value=\"5040\"/>\n  <torznab:attr name=\"genre\" value=\"Drama\"/>\n  <torznab:attr name=\"seeders\" value=\"5\"/>\n  <torznab:attr name=\"downloadvolumefactor\" value=\"0\"/>\n</item>\n",
            1000 * n
        ));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rss version=\"2.0\" xmlns:atom=\"http://www.w3.org/2005/Atom\" xmlns:torznab=\"http://torznab.com/schemas/2015/feed\">\n<channel>\n<title>dredgr grab events</title>\n<link>{base}</link>\n{items}</channel>\n</rss>\n"
    )
}

fn site_config(site: &str, kind: &str) -> Value {
    let base = site_url(site);
    if kind == "torznab" {
        let routes = json!([
            {"path": "api", "query": "t=caps", "content_type": "application/xml", "body": page(CAPS)},
            {"path": "dl/1.torrent", "content_type": "application/x-bittorrent", "body": TORRENT},
            {"path": "dl/2.torrent", "status": 404, "content_type": "text/plain", "body": "no such torrent"},
            {"path": "dl/3.torrent", "status": 302, "content_type": "text/plain", "headers": [["Location", MAGNET]], "body": ""},
        ]);
        json!({"kind": "xml", "total": 0, "record": true, "routes": routes, "fallback": {"status": 200, "content_type": RSS, "body": feed(&base)}})
    } else {
        let routes = json!([
            {"path": "download/1.torrent", "content_type": "application/x-bittorrent", "body": TORRENT},
            {"path": "api/torrents", "content_type": "application/json", "body": cardigann_page()},
        ]);
        json!({"kind": "json", "total": 0, "record": true, "routes": routes})
    }
}

struct Run {
    key: String,
    since: u64,
    steps: Vec<Value>,
}

impl Run {
    /// What each receiver and the site got since the last step.
    fn step(&mut self, label: &str, extra: Value) {
        std::thread::sleep(SETTLE);
        let mut got = serde_json::Map::new();
        for (r, _) in RECEIVERS {
            let entries: Vec<Value> = mock_log(r, self.since)
                .into_iter()
                .map(|e| {
                    let headers: Vec<Value> = e["headers"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|h| {
                            let n = h[0].as_str().unwrap_or("").to_ascii_lowercase();
                            !matches!(n.as_str(), "host" | "content-length" | "traceparent")
                        })
                        .cloned()
                        .collect();
                    let text = e["body"].as_str().unwrap_or("").replace(&self.key, "{APIKEY}");
                    let body = serde_json::from_str::<Value>(&text).unwrap_or(Value::String(text));
                    json!({"method": e["method"], "uri": e["uri"], "headers": headers, "body": body, "status": e["status"]})
                })
                .collect();
            got.insert((*r).to_string(), Value::Array(entries));
        }
        let mut sites = Vec::new();
        for (s, _) in SITES {
            for e in mock_log(s, self.since) {
                sites.push(json!({"site": e["site"], "method": e["method"], "uri": e["uri"], "status": e["status"]}));
            }
        }
        self.since = mock_seq();
        let summary: Vec<String> =
            got.iter().map(|(k, v)| format!("{k} {}", v.as_array().map_or(0, Vec::len))).collect();
        println!("--- {label}: {}", summary.join(", "));
        for (k, v) in &got {
            for e in v.as_array().into_iter().flatten() {
                println!("    {k}: {} {}", e["method"], e["body"].to_string().chars().take(600).collect::<String>());
            }
        }
        let mut step = json!({"step": label, "got": got, "site": sites});
        if !extra.is_null() {
            step["extra"] = extra;
        }
        self.steps.push(step);
    }

    /// A grab of `link` with these request headers: Prowlarr's answer.
    fn grab(&self, link: &str, headers: &[(&str, &str)]) -> Value {
        let t = std::time::Instant::now();
        let (r, body) = http::request_bytes("GET", link, headers, None, 150).unwrap_or_else(|e| panic!("{link}: {e}"));
        let ms = t.elapsed().as_millis() as u64;
        let shown = if body == TORRENT.as_bytes() {
            "torrent".to_string()
        } else {
            String::from_utf8_lossy(&body).chars().take(300).collect::<String>().replace(&self.key, "{APIKEY}")
        };
        json!({"status": r.status, "location": r.header("location").map(|l| l.replace(&self.key, "{APIKEY}")), "body": shown, "ms": ms})
    }
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/webhook"));
    std::fs::create_dir_all(&dir).expect("golden dir");
    for (site, kind) in SITES {
        let r = mock("PUT", &format!("/__mock/sites/{site}"), Some(&site_config(site, kind).to_string()));
        assert_eq!(r.status, 200, "mock rejected {site}: {}", r.body);
    }
    // Every receiver answers 200 while the webhooks are added (Prowlarr saves none whose test
    // fails, `forceSave` or not); the one answering 500 is switched after.
    let receiver = |r: &str, status: u16| {
        let c = json!({"kind": "xml", "total": 0, "fallback": {"status": status, "content_type": "text/plain", "body": ""}});
        let m = mock("PUT", &format!("/__mock/sites/{r}"), Some(&c.to_string()));
        assert_eq!(m.status, 200, "mock rejected the receiver: {}", m.body);
    };
    for (r, _) in RECEIVERS {
        receiver(r, 200);
    }

    let data = rig::run_dir().join("prowlarr-webhookgrab");
    let _ = std::fs::remove_dir_all(&data);
    install_defs(&data, &[CARDIGANN], &[(CARDIGANN, &site_url("hgcard"))]);
    let prowlarr = rig::start_prowlarr_at(&data);
    let key = prowlarr.key.clone();
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let mut run = Run { key: key.clone(), since: mock_seq(), steps: Vec::new() };

    let tag = api(&key, "POST", "/api/v1/tag", Some(&json!({"label": "hooktag"}).to_string())).json()["id"]
        .as_u64()
        .expect("tag id");

    let schema = api(&key, "GET", "/api/v1/notification/schema", None).json();
    let webhook = schema
        .as_array()
        .and_then(|s| s.iter().find(|i| i["implementation"] == "Webhook"))
        .cloned()
        .expect("Webhook in the schema");
    for (r, _) in RECEIVERS {
        let mut item = webhook.clone();
        item["name"] = json!(*r);
        set_field(&mut item, "url", json!(format!("{}hook?x=1", site_url(r))));
        item["onGrab"] = json!(*r != "hghealth");
        item["includeManualGrabs"] = json!(*r == "hgall" || *r == "hgdown");
        item["onHealthIssue"] = json!(*r == "hghealth");
        item["onHealthRestored"] = json!(false);
        item["onApplicationUpdate"] = json!(false);
        item["includeHealthWarnings"] = json!(false);
        if *r == "hgapi" {
            set_field(&mut item, "method", json!(2));
            set_field(&mut item, "username", json!("hookuser"));
            set_field(&mut item, "password", json!("hookpass"));
        }
        if *r == "hgtag" {
            item["tags"] = json!([tag]);
        }
        let saved = api(&key, "POST", "/api/v1/notification", Some(&item.to_string()));
        assert_eq!(saved.status, 201, "adding {r}: {:.400}", saved.body);
    }
    run.step("webhooks added", Value::Null);
    for (r, status) in RECEIVERS {
        if *status != 200 {
            receiver(r, *status);
        }
    }

    let ix_schema =
        api(&key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("indexer schema");
    let mut ids = Vec::new();
    for (site, kind) in SITES {
        let url = site_url(site);
        let mut item = if *kind == "torznab" {
            crate::compare_newznab::generic_item(&ix_schema, "Torznab", site, url.trim_end_matches('/'), None, None)
        } else {
            let mut item = ix_schema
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
        if *site == "hgtztag" {
            item["tags"] = json!([tag]);
        }
        if *site == "hgtzredir" {
            item["redirect"] = json!(true);
        }
        let r = api(&key, "POST", "/api/v1/indexer?forceSave=true", Some(&item.to_string()));
        assert_eq!(r.status, 201, "adding {site}: {:.400}", r.body);
        ids.push(r.json()["id"].as_u64().expect("id"));
        std::thread::sleep(Duration::from_millis(2100));
    }
    run.step("indexers added", json!({"ids": ids}));

    let mut links: Vec<Vec<String>> = Vec::new();
    let mut feeds = Vec::new();
    for (i, id) in ids.iter().enumerate() {
        let r = http::request(
            "GET",
            &rig::prowlarr_url(&format!("/{id}/api?t=search&q=x&apikey={key}")),
            &[("User-Agent", SONARR)],
            None,
            120,
        )
        .expect("feed");
        let l: Vec<String> = item_links(&r.body).into_iter().flatten().collect();
        let titles: Vec<String> =
            feed_items(&r.body).iter().map(|it| it.get("title").cloned().unwrap_or_default()).collect();
        assert!(!l.is_empty(), "{}: no links in {:.600}", SITES[i].0, r.body);
        feeds.push(json!({"site": SITES[i].0, "status": r.status, "titles": titles, "links": l.iter().map(|l| l.replace(&key, "{APIKEY}")).collect::<Vec<_>>()}));
        links.push(l);
        std::thread::sleep(Duration::from_millis(2100));
    }
    run.step("searched", json!({"feeds": feeds}));

    /// (label, indexer, release, request headers).
    type Case<'a> = (&'a str, usize, usize, &'a [(&'a str, &'a str)]);
    let cases: &[Case] = &[
        ("file, Sonarr", 0, 0, &[("User-Agent", SONARR)]),
        ("file, Radarr", 0, 0, &[("User-Agent", "Radarr/5.14.0.9383 (ubuntu 22.04)")]),
        ("file, a browser", 0, 0, &[("User-Agent", "Mozilla/5.0 (X11; Linux x86_64) Firefox/131.0")]),
        (
            "file, Prowlarr's UI",
            0,
            0,
            &[("User-Agent", "Mozilla/5.0 (X11; Linux x86_64) Firefox/131.0"), ("X-Prowlarr-Client", "true")],
        ),
        ("file, a bare agent", 0, 0, &[("User-Agent", "curl")]),
        ("404, Sonarr", 0, 1, &[("User-Agent", SONARR)]),
        ("magnet, Sonarr", 0, 2, &[("User-Agent", SONARR)]),
        ("tagged indexer, Sonarr", 1, 0, &[("User-Agent", SONARR)]),
        ("redirect indexer, Sonarr", 2, 0, &[("User-Agent", SONARR)]),
        ("redirect indexer 404, Sonarr", 2, 1, &[("User-Agent", SONARR)]),
        ("cardigann, Sonarr", 3, 0, &[("User-Agent", SONARR)]),
    ];
    for (label, ix, n, headers) in cases {
        let Some(link) = links[*ix].get(*n) else {
            run.step(label, json!({"missing": true}));
            continue;
        };
        let g = run.grab(link, headers);
        run.step(label, json!({"grab": g, "headers": headers.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>()}));
    }
    let bare: String = links[0][0].split('&').filter(|p| !p.starts_with("file=")).collect::<Vec<_>>().join("&");
    let g = run.grab(&bare, &[("User-Agent", SONARR)]);
    run.step("file, no title", json!({"grab": g}));

    let health = api(&key, "GET", "/api/v1/health", None).json();
    let status = api(&key, "GET", "/api/v1/notification", None).json();
    let shown: Vec<Value> = status.as_array().into_iter().flatten().map(|n| json!({"name": n["name"], "onGrab": n["onGrab"], "supportsOnGrab": n["supportsOnGrab"], "includeManualGrabs": n["includeManualGrabs"], "tags": n["tags"]})).collect();
    run.step("after", json!({"health": health, "notifications": shown}));

    let mut kept_schema = webhook.clone();
    kept_schema["infoLink"] = Value::Null;
    let doc = json!({"prowlarr": version, "schema": kept_schema, "tag": tag, "titles": TITLES, "steps": run.steps});
    let text = serde_json::to_string_pretty(&doc).expect("json").replace(&key, "{APIKEY}");
    std::fs::write(dir.join("grab.json"), text + "\n").expect("write golden");
    println!("\nProwlarr's grab events are in {}", dir.display());
    true
}
