//! `cargo xt compare webhook` (stepped clock): what the pinned Prowlarr's Webhook
//! notification sends for health events: its schema, the test an add and `notification/test`
//! send, health issues and their end (VIP checks, an indexer failing and working again), inside
//! Prowlarr's start-up grace and after it, to three receivers: every event by POST, errors only
//! by PUT with a user and password, one that answers 500.
//!
//! Written to `verify/golden/<prowlarr>/webhook/webhook.json`: each step with what each
//! receiver got (method, path, the headers a receiver reads, the body as JSON), dates as offsets
//! from the recording's first day (`{D+3}`). Nothing leaves loopback; the run happens inside the
//! rig namespace (indexers and receivers are sites of the mock). Replayed by `dredgr_server`
//! `webhook::tests`.

use std::time::Duration;

use serde_json::{Value, json};

use crate::compare::{api, local_offset, mock, mock_log, mock_seq};
use crate::compare_sync::set_field;
use crate::compare_vip::{civil, expand, placeholders};
use crate::{http, rig};

/// Prowlarr's services, answered by the mock; the global proxy that carries Prowlarr there.
const SERVICES: &str = "prowlarr.servarr.com";
const GLOBAL: &str = "127.0.21.11";
const SETTLE: Duration = Duration::from_millis(2300);
/// Longer than Prowlarr's wait before it runs the checks an event calls.
const DEBOUNCE: Duration = Duration::from_secs(8);

struct Run {
    key: String,
    /// The receivers' mock sites.
    names: Vec<String>,
    day0: i64,
    since: u64,
    steps: Vec<Value>,
}

impl Run {
    /// What each receiver got since the last step, after `wait`.
    fn step(&mut self, label: &str, wait: Duration, extra: Value) {
        std::thread::sleep(wait);
        let mut got = serde_json::Map::new();
        for r in &self.names {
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
                    let text = placeholders(&e["body"].as_str().unwrap_or("").replace(&self.key, "{APIKEY}"), self.day0);
                    let body = serde_json::from_str::<Value>(&text).unwrap_or(Value::String(text));
                    json!({"method": e["method"], "uri": e["uri"], "headers": headers, "body": body, "status": e["status"], "recv_us": e["recv_us"]})
                })
                .collect();
            got.insert(r.clone(), Value::Array(entries));
        }
        self.since = mock_seq();
        let summary: Vec<String> =
            got.iter().map(|(k, v)| format!("{k} {}", v.as_array().map_or(0, Vec::len))).collect();
        println!("--- {label}: {}", summary.join(", "));
        for (k, v) in &got {
            for e in v.as_array().into_iter().flatten() {
                println!("    {k}: {} {}", e["method"], e["body"].to_string().chars().take(400).collect::<String>());
            }
        }
        let mut step = json!({"step": label, "got": got});
        if !extra.is_null() {
            step["extra"] = extra;
        }
        self.steps.push(step);
    }

    /// [`Run::step`] after Prowlarr's debounce, with its health issues then.
    fn step_h(&mut self, label: &str, extra: Value) {
        std::thread::sleep(DEBOUNCE);
        let mut extra = if extra.is_null() { json!({}) } else { extra };
        extra["health"] = self.health();
        self.step(label, Duration::ZERO, extra);
    }

    fn health(&self) -> Value {
        let h = api(&self.key, "GET", "/api/v1/health", None).json();
        Value::Array(h.as_array().into_iter().flatten().map(|h| json!({"source": h["source"], "type": h["type"], "message": h["message"].as_str().map(|m| placeholders(m, self.day0))})).collect())
    }
}

/// The golden, which also stores the scenario a recording reads back (`--scenario <file>`
/// records from `<file>`): the mock `sites` (configurations as [`crate::scenario::put_site`]
/// reads them, each site given the one of its name), the `receivers` (a Webhook notification
/// each: its top-level keys `set` and its `fields`), each added then tested, then `run`, steps
/// recorded after Prowlarr's debounce with its health issues: `add` an indexer `name` on `site`
/// with the VIP expiry `vip` (`{D+n}`: n days after the recording's first day), `delete` it,
/// `save` it again as added (`vip` replacing its expiry), `search` the `indexers` for `q` (their
/// feed statuses kept when `feed`), with `label` a recorded step; unrecorded, `site` gives the
/// mock site `site` the configuration `config`, `clock` steps Prowlarr's clock `plus_s` on, or
/// to `after_start_s` after its start.
const GOLDEN: &str = "webhook/webhook.json";

pub fn run() -> bool {
    let Some(scenario) = crate::scenario::stored("webhook", GOLDEN) else { return false };
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/webhook"));
    std::fs::create_dir_all(&dir).expect("golden dir");
    for site in scenario["sites"].as_object().expect("sites").keys() {
        crate::scenario::put_site(&scenario, site, site);
    }
    let url = |site: &str| format!("http://127.0.7.1:{}/site/{site}", rig::MOCK_PORT);
    // Prowlarr's services (`prowlarr.servarr.com`) through a global proxy to the mock: without
    // them its update check throws when the start-up grace ends, which leaves it in the grace
    // for good and no health webhook is ever sent (read: `HealthCheckService.cs`).
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("clock").as_secs() as i64;
    let (y, mo, d) = civil(now.div_euclid(86_400));
    let time = format!("{{\"dateTimeUtc\": \"{y:04}-{mo:02}-{d:02}T12:00:00Z\"}}");
    let services = json!({"kind": "json", "host": SERVICES, "record": true,
        "routes": [{"path": "v1/time", "content_type": "application/json", "body": time}, {"path": "v1/notification", "content_type": "application/json", "body": "[]"}],
        "fallback": {"status": 200, "content_type": "application/json", "body": "{\"available\": false}"}});
    assert_eq!(mock("PUT", "/__mock/sites/services", Some(&services.to_string())).status, 200);
    assert_eq!(mock("PUT", &format!("/__mock/proxies/{GLOBAL}"), Some("{}")).status, 200);

    let data = rig::run_dir().join("prowlarr-webhook");
    let _ = std::fs::remove_dir_all(&data);
    let clock = rig::Clock::new(&data);
    let prowlarr = rig::start_prowlarr_clocked(&data, Some(&clock));
    let key = prowlarr.key.clone();
    let started = clock.now();
    eprintln!("Prowlarr {} is up on the stepped clock", prowlarr.version);
    let offset = local_offset(started);
    let day0 = (started + offset).div_euclid(86_400);
    let mut host = api(&key, "GET", "/api/v1/config/host", None).json();
    host["proxyEnabled"] = json!(true);
    host["proxyType"] = json!("http");
    host["proxyHostname"] = json!(GLOBAL);
    host["proxyPort"] = json!(rig::MOCK_PROXY_PORT);
    host["proxyBypassFilter"] = json!("");
    host["proxyBypassLocalAddresses"] = json!(true);
    let r = api(&key, "PUT", "/api/v1/config/host", Some(&host.to_string()));
    assert!(r.status < 300, "the global proxy: {} {:.300}", r.status, r.body);
    let receivers: Vec<&Value> = scenario["receivers"].as_array().expect("receivers").iter().collect();
    let names: Vec<String> = receivers.iter().map(|r| r["set"]["name"].as_str().expect("name").to_string()).collect();
    let mut run = Run { key: key.clone(), names, day0, since: mock_seq(), steps: Vec::new() };

    let schema = api(&key, "GET", "/api/v1/notification/schema", None).json();
    let webhook = schema
        .as_array()
        .and_then(|s| s.iter().find(|i| i["implementation"] == "Webhook"))
        .cloned()
        .expect("Webhook in the schema");
    let mut kept_schema = webhook.clone();
    kept_schema["infoLink"] = Value::Null;

    let mut saved_receivers = Vec::new();
    for r in &receivers {
        let mut item = webhook.clone();
        for (k, v) in r["set"].as_object().expect("set") {
            item[k] = v.clone();
        }
        for (k, v) in r["fields"].as_object().expect("fields") {
            set_field(&mut item, k, v.as_str().map_or_else(|| v.clone(), |s| json!(crate::scenario::expand_mock(s))));
        }
        let first = api(&key, "POST", "/api/v1/notification", Some(&item.to_string()));
        let mut extra =
            json!({"status": first.status, "body": if first.status == 201 { Value::Null } else { first.json() }});
        let saved = if first.status == 201 {
            first.json()
        } else {
            let forced = api(&key, "POST", "/api/v1/notification?forceSave=true", Some(&item.to_string()));
            extra["forced_status"] = json!(forced.status);
            forced.json()
        };
        if saved["id"].is_u64() {
            saved_receivers.push((item["name"].clone(), saved));
        }
        run.step(&format!("add {}", item["name"].as_str().expect("name")), SETTLE, extra);
    }
    for (name, saved) in &saved_receivers {
        let t = api(&key, "POST", "/api/v1/notification/test", Some(&saved.to_string()));
        run.step(
            &format!("test {}", name.as_str().expect("name")),
            SETTLE,
            json!({"status": t.status, "body": t.json()}),
        );
    }

    let ix_schema =
        api(&key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("indexer schema");
    let mut indexers = std::collections::BTreeMap::<String, Value>::new();
    let feed =
        |path: &str| http::get(&rig::prowlarr_url(&format!("{path}&apikey={key}")), 60).map(|r| r.status).unwrap_or(0);
    for step in scenario["run"].as_array().expect("run") {
        let name = step["name"].as_str().unwrap_or("");
        match step["do"].as_str().expect("do") {
            "add" => {
                let (site, vip) = (step["site"].as_str().expect("site"), step["vip"].as_str().expect("vip"));
                let mut item =
                    crate::compare_newznab::generic_item(&ix_schema, "Torznab", name, &url(site), None, None);
                set_field(&mut item, "vipExpiration", json!(expand(vip, day0)));
                let r = api(&key, "POST", "/api/v1/indexer?forceSave=true", Some(&item.to_string()));
                assert_eq!(r.status, 201, "adding {name}: {:.400}", r.body);
                indexers.insert(name.to_string(), r.json());
                run.step_h(&format!("indexer {name} added (vip {vip})"), Value::Null);
            }
            "delete" => {
                let r = api(&key, "DELETE", &format!("/api/v1/indexer/{}", indexers[name]["id"]), None);
                assert!(r.status < 300, "deleting {name}: {:.300}", r.body);
                run.step_h(&format!("{name} deleted"), Value::Null);
            }
            "save" => {
                let mut ix = indexers[name].clone();
                if let Some(vip) = step.get("vip") {
                    set_field(&mut ix, "vipExpiration", vip.clone());
                }
                let label = step["label"].as_str().expect("label");
                let r =
                    api(&key, "PUT", &format!("/api/v1/indexer/{}?forceSave=true", ix["id"]), Some(&ix.to_string()));
                assert!(r.status < 300, "{label}: {:.300}", r.body);
                run.step_h(label, Value::Null);
            }
            "search" => {
                let q = step["q"].as_str().expect("q");
                let all = step["indexers"].as_array().expect("indexers");
                let st: Vec<u16> = all
                    .iter()
                    .map(|n| feed(&format!("/{}/api?t=search&q={q}", indexers[n.as_str().expect("name")]["id"])))
                    .collect();
                let Some(label) = step["label"].as_str() else { continue };
                let extra = match (step["feed"] == true, st.as_slice()) {
                    (false, _) => Value::Null,
                    (true, [one]) => json!({"feed": one}),
                    (true, all) => json!({"feed": all}),
                };
                run.step_h(label, extra);
            }
            "site" => crate::scenario::put_site(
                &scenario,
                step["site"].as_str().expect("site"),
                step["config"].as_str().expect("config"),
            ),
            "clock" => match step["plus_s"].as_i64() {
                Some(s) => clock.advance_to(clock.now() + s),
                None => clock.advance_to(started + step["after_start_s"].as_i64().expect("after_start_s")),
            },
            other => panic!("unknown step {other:?}"),
        }
    }

    let doc = json!({"prowlarr": version, "utc_offset_s": offset, "schema": kept_schema, "steps": run.steps, "scenario": scenario});
    let text = serde_json::to_string_pretty(&doc).expect("json").replace(&key, "{APIKEY}");
    std::fs::write(dir.join("webhook.json"), text + "\n").expect("write golden");
    println!("\nProwlarr's webhooks are in {}", dir.display());
    true
}
