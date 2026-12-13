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

use crate::compare::{api, feed_items, install_defs, mock_log, mock_seq};
use crate::compare_grabfail::CARDIGANN;
use crate::compare_options::{TORRENT, item_links};
use crate::compare_sync::set_field;
use crate::{http, rig};

/// Prowlarr's per-host spacing (2 s) and the event's sending after the answer.
const SETTLE: Duration = Duration::from_millis(3000);

/// The golden, which also stores the scenario a recording reads back (`--scenario <file>`
/// records from `<file>`): the `tag`'s label; the mock `sites` (configurations as
/// [`crate::scenario::put_site`] reads them); the `receivers`, a Webhook notification each, its
/// top-level keys `set` and its `fields` (`{tag}` is the tag's id), each receiver's site given
/// the configuration of its name, then `switch`ed to another once they are added (Prowlarr saves
/// none whose test fails); the `indexers`, by site (Generic Torznab, or the `definition`), their
/// keys `set`; `search_headers`, those of each indexer's search; the `grabs` (a release of an
/// indexer's search, with these request headers) and the `bare` grab (the first link, without
/// its title); and the feeds' `titles`.
const GOLDEN: &str = "webhook/grab.json";

fn site_url(site: &str) -> String {
    format!("http://127.0.7.1:{}/site/{site}/", rig::MOCK_PORT)
}

fn headers(v: &Value) -> Vec<(&str, &str)> {
    v.as_array()
        .expect("headers")
        .iter()
        .map(|h| (h[0].as_str().expect("a header name"), h[1].as_str().expect("a header value")))
        .collect()
}

struct Run {
    key: String,
    receivers: Vec<String>,
    sites: Vec<String>,
    since: u64,
    steps: Vec<Value>,
}

impl Run {
    /// What each receiver and the site got since the last step.
    fn step(&mut self, label: &str, extra: Value) {
        std::thread::sleep(SETTLE);
        let mut got = serde_json::Map::new();
        for r in &self.receivers {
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
            got.insert(r.clone(), Value::Array(entries));
        }
        let mut sites = Vec::new();
        for s in &self.sites {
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
    let Some(scenario) = crate::scenario::stored("webhookgrab", GOLDEN) else { return false };
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/webhook"));
    std::fs::create_dir_all(&dir).expect("golden dir");
    let names = |list: &str, key: &str| -> Vec<String> {
        let list = scenario[list].as_array().unwrap_or_else(|| panic!("no {list}"));
        list.iter().map(|v| v.pointer(key).and_then(Value::as_str).expect("a name").to_string()).collect()
    };
    let (sites, receivers) = (names("indexers", "/site"), names("receivers", "/set/name"));
    for site in sites.iter().chain(&receivers) {
        crate::scenario::put_site(&scenario, site, site);
    }

    let data = rig::run_dir().join("prowlarr-webhookgrab");
    let _ = std::fs::remove_dir_all(&data);
    install_defs(&data, &[CARDIGANN], &[(CARDIGANN, &site_url("hgcard"))]);
    let prowlarr = rig::start_prowlarr_at(&data);
    let key = prowlarr.key.clone();
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let mut run = Run { key: key.clone(), receivers, sites, since: mock_seq(), steps: Vec::new() };

    let tag = api(&key, "POST", "/api/v1/tag", Some(&json!({"label": scenario["tag"]}).to_string())).json()["id"]
        .as_u64()
        .expect("tag id");
    let with_tag = |v: &Value| -> Value {
        let text = crate::scenario::expand_mock(&v.to_string()).replace("\"{tag}\"", &tag.to_string());
        serde_json::from_str(&text).expect("json")
    };

    let schema = api(&key, "GET", "/api/v1/notification/schema", None).json();
    let webhook = schema
        .as_array()
        .and_then(|s| s.iter().find(|i| i["implementation"] == "Webhook"))
        .cloned()
        .expect("Webhook in the schema");
    for r in scenario["receivers"].as_array().expect("receivers") {
        let r = with_tag(r);
        let mut item = webhook.clone();
        for (k, v) in r["set"].as_object().expect("set") {
            item[k] = v.clone();
        }
        for (k, v) in r["fields"].as_object().expect("fields") {
            set_field(&mut item, k, v.clone());
        }
        let saved = api(&key, "POST", "/api/v1/notification", Some(&item.to_string()));
        assert_eq!(saved.status, 201, "adding {}: {:.400}", item["name"], saved.body);
    }
    run.step("webhooks added", Value::Null);
    for (site, config) in scenario["switch"].as_object().into_iter().flatten() {
        crate::scenario::put_site(&scenario, site, config.as_str().expect("a configuration"));
    }

    let ix_schema =
        api(&key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("indexer schema");
    let mut ids = Vec::new();
    for ix in scenario["indexers"].as_array().expect("indexers") {
        let ix = with_tag(ix);
        let site = ix["site"].as_str().expect("site");
        let url = site_url(site);
        let mut item = if ix["definition"] == true {
            crate::compare_newznab::definition_item(&ix_schema, CARDIGANN, site, &url)
        } else {
            crate::compare_newznab::generic_item(&ix_schema, "Torznab", site, url.trim_end_matches('/'), None, None)
        };
        for (k, v) in ix["set"].as_object().into_iter().flatten() {
            item[k] = v.clone();
        }
        let r = api(&key, "POST", "/api/v1/indexer?forceSave=true", Some(&item.to_string()));
        assert_eq!(r.status, 201, "adding {site}: {:.400}", r.body);
        ids.push(r.json()["id"].as_u64().expect("id"));
        std::thread::sleep(Duration::from_millis(2100));
    }
    run.step("indexers added", json!({"ids": ids}));

    let mut links: Vec<Vec<String>> = Vec::new();
    let mut feeds = Vec::new();
    for (site, id) in run.sites.clone().iter().zip(&ids) {
        let r = http::request(
            "GET",
            &rig::prowlarr_url(&format!("/{id}/api?t=search&q=x&apikey={key}")),
            &headers(&scenario["search_headers"]),
            None,
            120,
        )
        .expect("feed");
        let l: Vec<String> = item_links(&r.body).into_iter().flatten().collect();
        let titles: Vec<String> =
            feed_items(&r.body).iter().map(|it| it.get("title").cloned().unwrap_or_default()).collect();
        assert!(!l.is_empty(), "{site}: no links in {:.600}", r.body);
        feeds.push(json!({"site": site, "status": r.status, "titles": titles, "links": l.iter().map(|l| l.replace(&key, "{APIKEY}")).collect::<Vec<_>>()}));
        links.push(l);
        std::thread::sleep(Duration::from_millis(2100));
    }
    run.step("searched", json!({"feeds": feeds}));

    for g in scenario["grabs"].as_array().expect("grabs") {
        let label = g["label"].as_str().expect("label");
        let index = |k: &str| g[k].as_u64().and_then(|n| usize::try_from(n).ok()).expect("an index");
        let Some(link) = links[index("indexer")].get(index("release")) else {
            run.step(label, json!({"missing": true}));
            continue;
        };
        let grabbed = run.grab(link, &headers(&g["headers"]));
        run.step(label, json!({"grab": grabbed, "headers": g["headers"]}));
    }
    let bare: String = links[0][0].split('&').filter(|p| !p.starts_with("file=")).collect::<Vec<_>>().join("&");
    let grabbed = run.grab(&bare, &headers(&scenario["bare"]["headers"]));
    run.step(scenario["bare"]["label"].as_str().expect("label"), json!({"grab": grabbed}));

    let health = api(&key, "GET", "/api/v1/health", None).json();
    let status = api(&key, "GET", "/api/v1/notification", None).json();
    let shown: Vec<Value> = status.as_array().into_iter().flatten().map(|n| json!({"name": n["name"], "onGrab": n["onGrab"], "supportsOnGrab": n["supportsOnGrab"], "includeManualGrabs": n["includeManualGrabs"], "tags": n["tags"]})).collect();
    run.step("after", json!({"health": health, "notifications": shown}));

    let mut kept_schema = webhook.clone();
    kept_schema["infoLink"] = Value::Null;
    let doc = json!({"prowlarr": version, "schema": kept_schema, "tag": tag, "titles": scenario["titles"], "steps": run.steps, "scenario": scenario});
    let text = serde_json::to_string_pretty(&doc).expect("json").replace(&key, "{APIKEY}");
    std::fs::write(dir.join("grab.json"), text + "\n").expect("write golden");
    println!("\nProwlarr's grab events are in {}", dir.display());
    true
}
