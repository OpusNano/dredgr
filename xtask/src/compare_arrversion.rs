//! `cargo xt compare arrversion`: which app versions the pinned Prowlarr syncs, and what it
//! sends an app that says it is Sonarr v3.
//!
//! Sonarr v3 runs on Mono only, which the rig does not have; its source (fetched as data)
//! settles its API. What remains is Prowlarr's side: the app's version is read from the
//! `X-Application-Version` header of its answers, so a proxy in front of the real,
//! pinned app says another version (`Proxy::start_as`) and Prowlarr's app test is asked for
//! each version of `VERSIONS`. Then, with Sonarr saying it is the last v3, the app is added and
//! Prowlarr's writes are recorded (do they differ from those to v4?); and, with Sonarr saying a
//! version the test refuses, the app is added with `forceSave` (does the sync write anyway?).
//!
//! Written to `verify/golden/<prowlarr>/sync/versions.json`, keys scrubbed as in
//! `compare_sync`. Nothing leaves loopback; the run happens inside the rig namespace.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::arr::{self, api};
use crate::baseline::set_site;
use crate::compare_sync::{Log, PROWLARR_URL, Proxy, Version, settle};
use crate::rig;

/// The versions each app is made to say, oldest first (the pinned version itself follows): the
/// last release before `/api/v3`, releases of each major version since, and each side of every
/// boundary Prowlarr's test draws (Sonarr 3.0.5; Radarr 3.1.1 and 4.0.4).
const VERSIONS: [(&str, &[&str]); 4] = [
    (
        "sonarr",
        &[
            "2.0.0.5344",
            "3.0.0.4204",
            "3.0.4.994",
            "3.0.4.99999",
            "3.0.5.0",
            "3.0.5.1144",
            "3.0.6.1342",
            "3.0.10.1567",
            "4.0.0.0",
        ],
    ),
    (
        "radarr",
        &[
            "0.2.0.1504",
            "3.0.0.4235",
            "3.1.0.99999",
            "3.1.1.0",
            "3.2.2.5080",
            "3.9.0.0",
            "4.0.0.5831",
            "4.0.3.99999",
            "4.0.4.0",
            "4.0.4.5922",
            "5.0.0.0",
        ],
    ),
    (
        "lidarr",
        &[
            "0.2.0.371",
            "0.8.1.2135",
            "1.0.0.2255",
            "1.0.1.99999",
            "1.0.2.0",
            "1.0.2.2592",
            "1.4.5.3639",
            "2.0.0.0",
            "2.13.3.4711",
            "3.0.0.0",
            "3.1.6-release.5079",
            "not-a-version",
        ],
    ),
    (
        "whisparr",
        &[
            "0.1.0.0",
            "1.0.0.0",
            "2.0.0.0",
            "2.0.0.168",
            "2.2.0-release.231",
            "3.0.0.0",
            "3.0.0.1000",
            "4.0.0.0",
            "not-a-version",
        ],
    ),
];

/// The version Sonarr says for the recorded add: the last v3 release.
const SONARR_V3: &str = "3.0.10.1567";

struct App {
    name: &'static str,
    implementation: &'static str,
    arr: rig::Arr,
    proxy_port: u16,
    version: Version,
    /// What the app itself says in its answers' `X-Application-Version`.
    header: String,
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let prowlarr_version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{prowlarr_version}/sync"));
    let cardigann = arr::sites();
    for s in &cardigann {
        set_site(&s.name, json!({"kind": s.kind, "total": 100}));
    }
    let prowlarr = arr::start_prowlarr(&cardigann);
    let key = prowlarr.key.clone();
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let base = rig::prowlarr_url("");
    let app_schema = api(&base, &key, "GET", "/api/v1/applications/schema", None).json();

    let log: Log = Arc::default();
    let mut apps = Vec::new();
    for (name, implementation, port, upstream) in [
        ("sonarr", "Sonarr", 18989, 8989),
        ("radarr", "Radarr", 17878, 7878),
        ("lidarr", "Lidarr", 18686, 8686),
        ("whisparr", "Whisparr", 16969, 6969),
    ] {
        let version: Version = Arc::new(Mutex::new(None));
        Proxy::start_as(name, port, upstream, Arc::clone(&log), Arc::clone(&version));
        let arr = rig::start_arr(name, &rig::run_dir().join(format!("arrversion/{name}")), true);
        eprintln!("{implementation} {} is up", arr.version);
        apps.push(App { name, implementation, arr, proxy_port: port, version, header: String::new() });
    }
    for app in &mut apps {
        let r = api(&app.arr.url(""), &app.arr.key, "GET", &format!("{}/system/status", app.arr.api()), None);
        app.header = r
            .header("X-Application-Version")
            .unwrap_or_else(|| panic!("{} answers without X-Application-Version", app.name))
            .to_string();
        eprintln!("{} says it is {}", app.implementation, app.header);
    }
    let item = |app: &App| -> Value {
        let mut item = app_schema
            .as_array()
            .and_then(|a| a.iter().find(|i| i["implementation"] == app.implementation))
            .expect("app in Prowlarr's schema")
            .clone();
        item["name"] = json!(app.implementation);
        item["syncLevel"] = json!("fullSync");
        for f in item["fields"].as_array_mut().expect("fields") {
            let value = match f["name"].as_str() {
                Some("prowlarrUrl") => json!(PROWLARR_URL),
                Some("baseUrl") => json!(format!("http://127.0.0.1:{}", app.proxy_port)),
                Some("apiKey") => json!(app.arr.key),
                _ => continue,
            };
            f["value"] = value;
        }
        item
    };
    let sent_since = |from: usize| -> Vec<Value> { log.lock().expect("log")[from..].to_vec() };
    let reply = |status: u16, body: &str| -> Value {
        let body: Value =
            serde_json::from_str(body).unwrap_or_else(|_| json!(body.chars().take(500).collect::<String>()));
        // A refusal's reasons (validation failures) or message; an application by its id.
        let answer = match &body {
            Value::Array(a) => Value::Array(a.iter().map(|e| json!({"propertyName": e["propertyName"], "errorMessage": e["errorMessage"], "isWarning": e["isWarning"]})).collect()),
            Value::Object(o) if o.contains_key("implementation") => json!({"id": o.get("id")}),
            other => other.clone(),
        };
        json!({"status": status, "answer": answer})
    };

    let mut tests = Vec::new();
    for app in &apps {
        let versions = VERSIONS.iter().find(|(n, _)| *n == app.name).map(|(_, v)| *v).unwrap_or_default();
        for said in versions.iter().map(|v| Some(v.to_string())).chain([None]) {
            *app.version.lock().expect("version") = said.clone();
            let from = log.lock().expect("log").len();
            let r = api(&base, &key, "POST", "/api/v1/applications/test", Some(&item(app).to_string()));
            let shown = said.clone().unwrap_or_else(|| app.header.clone());
            let outcome = reply(r.status, &r.body);
            eprintln!("{} {shown}: test {} {}", app.implementation, r.status, outcome["answer"]);
            let sent: Vec<Value> = sent_since(from)
                .iter()
                .map(|s| {
                    json!(format!(
                        "{} {} -> {}",
                        s["method"].as_str().unwrap_or(""),
                        s["path"].as_str().unwrap_or(""),
                        s["status"]
                    ))
                })
                .collect();
            tests.push(json!({"app": app.name, "version": shown, "test": outcome, "sent_to_app": sent}));
        }
    }

    let sonarr = &apps[0];
    let mut adds = Vec::new();
    let mut add = |said: &str, path: &str| {
        *sonarr.version.lock().expect("version") = Some(said.to_string());
        let from = log.lock().expect("log").len();
        let r = api(&base, &key, "POST", path, Some(&item(sonarr).to_string()));
        let outcome = reply(r.status, &r.body);
        settle(&key, &log);
        let sent = sent_since(from);
        eprintln!(
            "Sonarr {said}: POST {path} {} ; {} request(s) to Sonarr: {}",
            r.status,
            sent.len(),
            sent.iter()
                .map(|s| format!(
                    "{} {} -> {}",
                    s["method"].as_str().unwrap_or(""),
                    s["path"].as_str().unwrap_or(""),
                    s["status"]
                ))
                .collect::<Vec<_>>()
                .join("; ")
        );
        let health = api(&base, &key, "GET", "/api/v1/health", None).json();
        let health: Vec<Value> = health
            .as_array()
            .map(|a| {
                a.iter().map(|h| json!({"source": h["source"], "type": h["type"], "message": h["message"]})).collect()
            })
            .unwrap_or_default();
        adds.push(json!({"version": said, "path": path, "add": outcome, "sent_to_app": sent, "health": health}));
        if let Some(id) = serde_json::from_str::<Value>(&r.body).ok().and_then(|v| v["id"].as_u64()) {
            let d = api(&base, &key, "DELETE", &format!("/api/v1/applications/{id}"), None);
            assert!(d.status < 300, "removing the app: {}", d.status);
        }
        // The entries it made, gone again (an app removed from Prowlarr keeps them).
        let list = api(&sonarr.arr.url(""), &sonarr.arr.key, "GET", "/api/v3/indexer", None).json();
        for e in list.as_array().into_iter().flatten() {
            let id = e["id"].as_u64().expect("entry id");
            api(&sonarr.arr.url(""), &sonarr.arr.key, "DELETE", &format!("/api/v3/indexer/{id}"), None);
        }
    };
    add(SONARR_V3, "/api/v1/applications");
    let refused = tests
        .iter()
        .find(|t| t["app"] == "sonarr" && t["test"]["status"].as_u64() != Some(200))
        .and_then(|t| t["version"].as_str())
        .map(str::to_string);
    if let Some(v) = refused.as_deref() {
        add(v, "/api/v1/applications?forceSave=true");
    }

    let mut doc = json!({"prowlarr": prowlarr_version});
    for app in &apps {
        doc[app.name] = json!(app.arr.version);
        doc[format!("{}_header", app.name)] = json!(app.header);
    }
    doc["prowlarr_url"] = json!(PROWLARR_URL);
    doc["tests"] = json!(tests);
    doc["adds"] = json!(adds);
    let mut text = serde_json::to_string_pretty(&doc).expect("json");
    text = text.replace(&key, "{PROWLARR_KEY}");
    for app in &apps {
        text = text.replace(&app.arr.key, &format!("{{{}_KEY}}", app.name.to_uppercase()));
    }
    std::fs::create_dir_all(&dir).expect("golden dir");
    std::fs::write(dir.join("versions.json"), text + "\n").expect("write golden");
    eprintln!("\nwritten to {}", dir.join("versions.json").display());
    true
}
