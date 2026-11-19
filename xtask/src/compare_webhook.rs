//! `cargo xt compare webhook` (~5 min, stepped clock): what the pinned Prowlarr's Webhook
//! notification sends (FEATURES V1.x "webhook for health events", D-292): its schema, the test
//! an add and `notification/test` send, health issues and their end (VIP checks, an indexer
//! failing and working again), inside Prowlarr's start-up grace and after it, to three
//! receivers: every event by POST, errors only by PUT with a user and password, one that
//! answers 500.
//!
//! Written to `verify/golden/<prowlarr>/webhook/webhook.json`: each step with what each
//! receiver got (method, path, the headers a receiver reads, the body as JSON), dates as offsets
//! from the recording's first day (`{D+3}`). Nothing leaves loopback; the run happens inside the
//! rig namespace (indexers and receivers are sites of the mock). Replayed by `dredgr_server`
//! `webhook::tests`.

use std::time::Duration;

use serde_json::{Value, json};

use crate::compare::{api, mock, mock_log, mock_seq};
use crate::compare_newznab::{RSS, answer, fixed_mock, page};
use crate::compare_sync::set_field;
use crate::compare_vip::{civil, expand};
use crate::{http, rig};

const SITE: &str = "tzhook";
const FAIL_SITE: &str = "tzhookfail";
/// The receivers: every event (POST), errors only (PUT, basic auth), one answering 500.
const RECEIVERS: &[&str] = &["hookall", "hookerr", "hookdown"];
/// Prowlarr's services, answered by the mock; the global proxy that carries Prowlarr there.
const SERVICES: &str = "prowlarr.servarr.com";
const GLOBAL: &str = "127.0.21.11";
const SETTLE: Duration = Duration::from_millis(2300);
/// Longer than Prowlarr's wait before it runs the checks an event calls.
const DEBOUNCE: Duration = Duration::from_secs(8);

fn receiver(name: &str) -> Value {
    let status = if name == "hookdown" { 500 } else { 200 };
    json!({"kind": "xml", "total": 0, "fallback": {"status": status, "content_type": "text/plain", "body": ""}})
}

/// Dates of the days around `day0` back to placeholders.
fn placeholders(text: &str, day0: i64) -> String {
    let mut out = text.to_string();
    for n in (-1..=30).rev() {
        let (y, m, d) = civil(day0 + n);
        out = out.replace(&format!("{y:04}-{m:02}-{d:02}"), &format!("{{D{n:+}}}"));
    }
    out
}

struct Run {
    key: String,
    day0: i64,
    since: u64,
    steps: Vec<Value>,
}

impl Run {
    /// What each receiver got since the last step, after `wait`.
    fn step(&mut self, label: &str, wait: Duration, extra: Value) {
        std::thread::sleep(wait);
        let mut got = serde_json::Map::new();
        for r in RECEIVERS {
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
            got.insert((*r).to_string(), Value::Array(entries));
        }
        self.since = mock_seq();
        let summary: Vec<String> = got.iter().map(|(k, v)| format!("{k} {}", v.as_array().map_or(0, Vec::len))).collect();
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

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/webhook"));
    std::fs::create_dir_all(&dir).expect("golden dir");
    for (site, body) in [(SITE, page("tz-small.xml")), (FAIL_SITE, page("tz-small.xml"))] {
        let s = fixed_mock("tzcaps-all.xml", None, &answer(200, RSS, &body));
        let r = mock("PUT", &format!("/__mock/sites/{site}"), Some(&s.to_string()));
        assert_eq!(r.status, 200, "mock rejected the site: {}", r.body);
    }
    for r in RECEIVERS {
        let m = mock("PUT", &format!("/__mock/sites/{r}"), Some(&receiver(r).to_string()));
        assert_eq!(m.status, 200, "mock rejected the receiver: {}", m.body);
    }
    let url = |site: &str| format!("http://127.0.7.1:{}/site/{site}", rig::MOCK_PORT);
    // Prowlarr's services (`prowlarr.servarr.com`) through a global proxy to the mock: without
    // them its update check throws when the start-up grace ends, which leaves it in the grace
    // for good and no health webhook is ever sent (read: `HealthCheckService.cs`, D-292).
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
    let offset = {
        let out = std::process::Command::new("date").arg("+%z").output().expect("date");
        let z = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let sign = if z.starts_with('-') { -1 } else { 1 };
        let digits: i64 = z.trim_start_matches(['+', '-']).parse().unwrap_or(0);
        sign * ((digits / 100) * 3600 + (digits % 100) * 60)
    };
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
    let mut run = Run { key: key.clone(), day0, since: mock_seq(), steps: Vec::new() };

    let schema = api(&key, "GET", "/api/v1/notification/schema", None).json();
    let webhook = schema.as_array().and_then(|s| s.iter().find(|i| i["implementation"] == "Webhook")).cloned().expect("Webhook in the schema");
    let mut kept_schema = webhook.clone();
    kept_schema["infoLink"] = Value::Null;

    // The receivers, each added with Prowlarr's test first (but the one answering 500).
    let mut ids = Vec::new();
    for r in RECEIVERS {
        let mut item = webhook.clone();
        item["name"] = json!(*r);
        set_field(&mut item, "url", json!(format!("{}/", url(r))));
        let all = *r != "hookerr";
        for flag in ["onGrab", "onHealthIssue", "onHealthRestored", "onApplicationUpdate", "includeManualGrabs", "includeHealthWarnings"] {
            item[flag] = json!(match flag {
                "onHealthIssue" | "onHealthRestored" => true,
                _ => all,
            });
        }
        if *r == "hookerr" {
            set_field(&mut item, "method", json!(2));
            set_field(&mut item, "username", json!("hookuser"));
            set_field(&mut item, "password", json!("hookpass"));
        }
        let first = api(&key, "POST", "/api/v1/notification", Some(&item.to_string()));
        let mut extra = json!({"status": first.status, "body": if first.status == 201 { Value::Null } else { first.json() }});
        let saved = if first.status == 201 {
            first.json()
        } else {
            let forced = api(&key, "POST", "/api/v1/notification?forceSave=true", Some(&item.to_string()));
            extra["forced_status"] = json!(forced.status);
            forced.json()
        };
        if saved["id"].is_u64() {
            ids.push((*r, saved.clone()));
        }
        run.step(&format!("add {r}"), SETTLE, extra);
    }

    // The test button of each.
    for (r, saved) in &ids {
        let t = api(&key, "POST", "/api/v1/notification/test", Some(&saved.to_string()));
        run.step(&format!("test {r}"), SETTLE, json!({"status": t.status, "body": t.json()}));
    }

    let ix_schema = api(&key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("indexer schema");
    let add_indexer = |run: &mut Run, name: &str, site: &str, vip: &str| -> Value {
        let mut item = crate::compare_newznab::generic_item(&ix_schema, "Torznab", name, &url(site), None, None);
        set_field(&mut item, "vipExpiration", json!(expand(vip, day0)));
        let r = api(&key, "POST", "/api/v1/indexer?forceSave=true", Some(&item.to_string()));
        assert_eq!(r.status, 201, "adding {name}: {:.400}", r.body);
        let saved = r.json();
        run.step_h(&format!("indexer {name} added (vip {vip})"), Value::Null);
        saved
    };

    // Inside the start-up grace (Prowlarr's first minutes).
    let soon = add_indexer(&mut run, "vip soon", SITE, "{D+3}");
    let gone_early = add_indexer(&mut run, "vip gone early", SITE, "{D-1}");
    let r = api(&key, "DELETE", &format!("/api/v1/indexer/{}", gone_early["id"]), None);
    assert!(r.status < 300);
    run.step_h("vip gone early deleted", Value::Null);

    // After it: 20 minutes on.
    clock.advance_to(started + 20 * 60);
    let resave = |run: &mut Run, ix: &Value, label: &str| {
        let r = api(&key, "PUT", &format!("/api/v1/indexer/{}?forceSave=true", ix["id"]), Some(&ix.to_string()));
        assert!(r.status < 300, "{label}: {:.300}", r.body);
        run.step_h(label, Value::Null);
    };
    resave(&mut run, &soon, "20 min on, vip soon saved again");
    let gone = add_indexer(&mut run, "vip gone", SITE, "{D-1}");
    let soon2 = add_indexer(&mut run, "vip soon two", SITE, "{D+5}");
    let r = api(&key, "DELETE", &format!("/api/v1/indexer/{}", gone["id"]), None);
    assert!(r.status < 300);
    run.step_h("vip gone deleted", Value::Null);
    let mut cleared = soon2.clone();
    set_field(&mut cleared, "vipExpiration", json!(""));
    resave(&mut run, &cleared, "vip soon two cleared");
    let mut cleared = soon.clone();
    set_field(&mut cleared, "vipExpiration", json!(""));
    resave(&mut run, &cleared, "vip soon cleared");

    // An indexer failing, then working again.
    let plain = add_indexer(&mut run, "plain", FAIL_SITE, "");
    let s = fixed_mock("tzcaps-all.xml", None, &answer(500, "text/html", "<html>down</html>"));
    mock("PUT", &format!("/__mock/sites/{FAIL_SITE}"), Some(&s.to_string()));
    let feed = |path: &str| http::get(&rig::prowlarr_url(&format!("{path}&apikey={key}")), 60).map(|r| r.status).unwrap_or(0);
    let st = feed(&format!("/{}/api?t=search&q=fails", plain["id"]));
    run.step_h("plain fails a search", json!({"feed": st}));
    let st = feed(&format!("/{}/api?t=search&q=again", soon["id"]));
    let st2 = feed(&format!("/{}/api?t=search&q=again", soon2["id"]));
    run.step_h("the others search", json!({"feed": [st, st2]}));
    let s = fixed_mock("tzcaps-all.xml", None, &answer(200, RSS, &page("tz-small.xml")));
    mock("PUT", &format!("/__mock/sites/{FAIL_SITE}"), Some(&s.to_string()));
    clock.advance_to(clock.now() + 3 * 3600);
    let st = feed(&format!("/{}/api?t=search&q=works", plain["id"]));
    run.step_h("3 h on, plain works again", json!({"feed": st}));

    // Every indexer failing (an error).
    let s = fixed_mock("tzcaps-all.xml", None, &answer(500, "text/html", "<html>down</html>"));
    mock("PUT", &format!("/__mock/sites/{FAIL_SITE}"), Some(&s.to_string()));
    mock("PUT", &format!("/__mock/sites/{SITE}"), Some(&s.to_string()));
    for ix in [&plain, &soon, &soon2] {
        feed(&format!("/{}/api?t=search&q=all", ix["id"]));
    }
    run.step_h("every indexer fails", Value::Null);
    for site in [SITE, FAIL_SITE] {
        let s = fixed_mock("tzcaps-all.xml", None, &answer(200, RSS, &page("tz-small.xml")));
        mock("PUT", &format!("/__mock/sites/{site}"), Some(&s.to_string()));
    }
    clock.advance_to(clock.now() + 6 * 3600);
    for ix in [&plain, &soon, &soon2] {
        feed(&format!("/{}/api?t=search&q=back", ix["id"]));
    }
    run.step_h("6 h on, every indexer works", Value::Null);

    let doc = json!({"prowlarr": version, "utc_offset_s": offset, "schema": kept_schema, "steps": run.steps});
    let text = serde_json::to_string_pretty(&doc).expect("json").replace(&key, "{APIKEY}");
    std::fs::write(dir.join("webhook.json"), text + "\n").expect("write golden");
    println!("\nProwlarr's webhooks are in {}", dir.display());
    true
}
