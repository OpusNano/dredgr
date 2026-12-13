//! `cargo xt compare backuproutes`: the pinned Prowlarr's backup routes (System, Backup),
//! recorded as golden data for dredgr's Prowlarr-shaped and native backup routes: the
//! list (`GET /api/v1/system/backup`), a backup's file at the `path` the list gives, its delete
//! (`DELETE /api/v1/system/backup/{id}`), restore of a listed one (`POST
//! /api/v1/system/backup/restore/{id}`) and of an upload, with the key in the header, in the query
//! and missing; unknown ids and paths out of the folder; the Backup command (System, Tasks'
//! "Backup Now") and what the schedule shows (`system/task`, `config/host`'s backup fields).
//!
//! Written to `verify/golden/<prowlarr>/api/backups.json`: each step's request and Prowlarr's
//! answer (status, content type, disposition, length, whether a zip; JSON bodies as they are; the
//! API key and the data folder replaced by placeholders). Loopback only, inside the rig namespace.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{Value, json};

use crate::compare::api;
use crate::http;
use crate::rig;
use crate::scenario::with_ids;

fn header(r: &http::Reply, name: &str) -> Option<String> {
    r.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.clone())
}

/// Run a command through the command API and wait for it to end.
fn command(key: &str, name: &str) -> Value {
    let c = api(key, "POST", "/api/v1/command", Some(&json!({ "name": name }).to_string())).json();
    let id = c["id"].as_u64().unwrap_or_else(|| panic!("{name}: {c}"));
    for _ in 0..240 {
        let c = api(key, "GET", &format!("/api/v1/command/{id}"), None).json();
        if matches!(c["status"].as_str(), Some("completed" | "failed" | "aborted")) {
            return c;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    panic!("{name} did not end within a minute");
}

/// The golden, which also stores the scenario a recording reads back (`--scenario <file>`
/// records from `<file>`): `run`, the steps in order. A step without `do` is a call: `label`,
/// `method`, `path`, `auth` (`header` for `X-Api-Key`, `query` for `apikey=`, `none`) and an
/// optional multipart `body` (`contentType`, `body`); paths name earlier answers as
/// [`crate::scenario::with_ids`] reads them. `command` runs the command `name` and waits for its
/// end; `pause` waits `ms` milliseconds; `settings` keeps the host configuration's backup fields
/// and `task` the Backup task under `as`.
const GOLDEN: &str = "api/backups.json";

pub fn run() -> bool {
    let Some(scenario) = crate::scenario::stored("backuproutes", GOLDEN) else { return false };
    rig::ensure_contained();
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/api"));
    std::fs::create_dir_all(&dir).expect("golden dir");
    let data = rig::run_dir().join("prowlarr-backuproutes");
    let _ = std::fs::remove_dir_all(&data);
    let prowlarr = rig::start_prowlarr_at(&data);
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let key = prowlarr.key.clone();
    let (mut steps, mut bodies) = (Vec::new(), BTreeMap::new());
    let (mut settings, mut tasks) = (Value::Null, serde_json::Map::new());
    for step in scenario["run"].as_array().expect("run") {
        match step["do"].as_str() {
            Some("command") => {
                let done = command(&key, step["name"].as_str().expect("name"));
                println!("command {}: {}", step["name"], done["status"]);
            }
            Some("pause") => std::thread::sleep(Duration::from_millis(step["ms"].as_u64().expect("ms"))),
            Some("settings") => {
                let host = api(&key, "GET", "/api/v1/config/host", None).json();
                let kept = host.as_object().expect("host config").iter().filter(|(k, _)| k.starts_with("backup"));
                settings = Value::Object(kept.map(|(k, v)| (k.clone(), v.clone())).collect());
            }
            Some("task") => {
                let all = api(&key, "GET", "/api/v1/system/task", None).json();
                let task = all.as_array().and_then(|a| a.iter().find(|t| t["taskName"] == "Backup")).cloned();
                tasks.insert(step["as"].as_str().expect("as").to_string(), task.unwrap_or(Value::Null));
            }
            Some(other) => panic!("unknown step {other:?}"),
            None => {
                let label = step["label"].as_str().expect("label");
                let (method, auth) = (step["method"].as_str().expect("method"), step["auth"].as_str().expect("auth"));
                let path = with_ids(step["path"].as_str().expect("path"), &bodies);
                let answer = call(&key, method, &path, auth, &step["body"]);
                println!(
                    "{label}: {method} {path} ({auth}) -> {} {:.160}",
                    answer["status"],
                    answer["body"].to_string()
                );
                bodies.insert(label.to_string(), answer["body"].clone());
                let request = (!step["body"].is_null()).then(|| step["body"].clone());
                steps.push(json!({ "step": label, "method": method, "path": path, "auth": auth, "request": request, "answer": answer }));
            }
        }
    }

    let doc =
        json!({ "prowlarr": version, "settings": settings, "backupTask": tasks, "steps": steps, "scenario": scenario });
    let text = serde_json::to_string_pretty(&doc)
        .expect("json")
        .replace(&key, "{APIKEY}")
        .replace(data.to_str().expect("utf-8 path"), "{DATA}");
    std::fs::write(dir.join("backups.json"), text + "\n").expect("write golden");
    println!("\nProwlarr's answers are in {}", dir.join("backups.json").display());
    true
}

/// One call to Prowlarr and the answer as kept: status, content type, disposition, length, the
/// body as JSON, as text (cut at 600 characters), or `{"zip": true}`.
fn call(key: &str, method: &str, path: &str, auth: &str, body: &Value) -> Value {
    let url = match auth {
        "query" => rig::prowlarr_url(&format!("{path}{}apikey={key}", if path.contains('?') { '&' } else { '?' })),
        _ => rig::prowlarr_url(path),
    };
    let mut headers = vec![("Content-Type", body["contentType"].as_str().unwrap_or("application/json"))];
    if auth == "header" {
        headers.push(("X-Api-Key", key));
    }
    let (r, bytes) = http::request_bytes(method, &url, &headers, body["body"].as_str(), 120)
        .unwrap_or_else(|e| panic!("Prowlarr {method} {path}: {e}"));
    let text = String::from_utf8_lossy(&bytes);
    let kept = if bytes.starts_with(b"PK\x03\x04") {
        json!({ "zip": true })
    } else {
        serde_json::from_str::<Value>(&text).unwrap_or_else(|_| json!(text.chars().take(600).collect::<String>()))
    };
    json!({
        "status": r.status,
        "contentType": header(&r, "content-type"),
        "contentDisposition": header(&r, "content-disposition"),
        "length": bytes.len(),
        "body": kept,
    })
}

/// The recording replayed against dredgr's routes: each step asked of dredgr as
/// it was of Prowlarr, Prowlarr's "Backup Now" (the command API, not served) through `POST
/// /dredgr/v1/backups`, the backups' `manual` folder as dredgr's `scheduled` one; the
/// differences are `verify/EXPLAINED.toml`'s `prowlarr-api-backups`.
#[cfg(test)]
mod replay {
    use std::sync::Arc;

    use dredgr_server::api::{State, System};
    use serde_json::{Value, json};

    use crate::rig;

    use crate::compare_api::replay::ask;

    /// A list's entries made comparable: each field's JSON type, the path as the type and name
    /// make it, and the order by time.
    fn shape(list: &Value) -> Vec<Value> {
        let all = list.as_array().unwrap_or_else(|| panic!("a list: {list}"));
        let times: Vec<&str> = all.iter().map(|b| b["time"].as_str().expect("time")).collect();
        assert!(times.windows(2).all(|w| w[0] >= w[1]), "newest first: {times:?}");
        all.iter()
            .map(|b| {
                assert_eq!(
                    b["path"].as_str(),
                    Some(
                        format!("/backup/{}/{}", b["type"].as_str().expect("type"), b["name"].as_str().expect("name"))
                            .as_str()
                    ),
                    "{b}"
                );
                assert!(b["id"].as_i64().is_some_and(|i| i > 0 && i <= i64::from(i32::MAX)), "{b}");
                let o = b.as_object().expect("a BackupResource");
                json!(
                    o.iter()
                        .map(|(k, v)| (
                            k.clone(),
                            json!(match v {
                                Value::Number(_) => "number",
                                Value::String(_) => "string",
                                _ => "other",
                            })
                        ))
                        .collect::<serde_json::Map<_, _>>()
                )
            })
            .collect()
    }

    #[tokio::test]
    async fn prowlarrs_backup_routes_as_recorded() {
        let version = rig::pin("PROWLARR_VERSION");
        let path = rig::root().join(format!("verify/golden/prowlarr-{version}/api/backups.json"));
        let golden: Value = serde_json::from_str(
            &std::fs::read_to_string(&path)
                .unwrap_or_else(|_| panic!("{} is missing: run `cargo xt compare backuproutes`", path.display())),
        )
        .expect("json");
        let dir = dredgr_server::testkit::dir("backuproutes-replay");
        let store = dredgr_server::store::Store::open(&dir).expect("store");
        let system = System { ..System::stored(&store, &dir) };
        let t0 = 1_796_000_000;
        system.clock.set(t0);
        let state = Arc::new(State::test(std::time::Duration::from_secs(5), Default::default(), system));
        // Prowlarr's names and ids as dredgr's: the backups in the order they were made.
        let mut names: Vec<(String, String)> = Vec::new();
        let mut ids: Vec<(String, String)> = Vec::new();
        let mut made = 0;
        let mut compared = 0;
        let steps = golden["steps"].as_array().expect("steps");
        for step in steps {
            let (name, method, auth) = (
                step["step"].as_str().expect("step"),
                step["method"].as_str().expect("method"),
                step["auth"].as_str().expect("auth"),
            );
            let want = &step["answer"];
            // Prowlarr's Backup Now before the list that first shows each backup.
            let listed = want["body"].as_array().map_or(0, Vec::len);
            if method == "GET" && step["path"] == "/api/v1/system/backup" && listed > made && !name.contains("restore")
            {
                while made < listed {
                    state.system.clock.set(t0 + made as i64);
                    let (s, _, b) = ask(&state, "POST", "/dredgr/v1/backups", "header").await;
                    assert_eq!(s, 201, "{name}: {b}");
                    // The order Prowlarr's list gives them in: the newest first.
                    let theirs = want["body"].as_array().expect("list")[listed - 1 - made].clone();
                    names.push((
                        theirs["name"].as_str().expect("name").into(),
                        b["name"].as_str().expect("name").into(),
                    ));
                    made += 1;
                }
            }
            let mut path = step["path"].as_str().expect("path").replace("/backup/manual", "/backup/scheduled");
            for (theirs, ours) in &names {
                path = path.replace(theirs, ours);
            }
            for (theirs, ours) in &ids {
                path = path.replace(theirs, ours);
            }
            if name == "its name under the other type" {
                // Prowlarr's other folder (scheduled) is a folder dredgr does not have: `manual`.
                path = path.replace("/backup/scheduled", "/backup/manual");
            }
            let (status, ct, body) = ask(&state, method, &path, auth).await;
            let want_status = want["status"].as_u64().expect("status") as u16;
            match name {
                // Prowlarr's local exemption opens its files without the key; dredgr's never.
                "its file, no key" => assert_eq!((want_status, status), (200, 401), "{name}"),
                // Prowlarr refuses HEAD on a file; dredgr answers it as GET without the body.
                "its file, HEAD" => assert_eq!((want_status, status), (405, 200), "{name}"),
                // A folder, or a path out of it: Prowlarr's GUI or its 404; never a file.
                "its name under the other type" | "out of the folder, dots" | "the folder" => {
                    assert_ne!(body, json!({ "zip": true }), "{name}")
                }
                // The upload is not served (a form); its 404 points to `POST /dredgr/v1/restore`.
                "restore, an upload that is not a backup" => {
                    assert_eq!((want_status, status), (500, 404), "{name}");
                    assert!(
                        body["message"].as_str().is_some_and(|m| m.contains("/dredgr/v1/restore")),
                        "{name}: {body}"
                    );
                }
                _ => {
                    assert_eq!(status, want_status, "{name}: {body}");
                    if want["body"]["zip"] == true {
                        assert_eq!(body, json!({ "zip": true }), "{name}");
                    } else if want["body"].is_array() {
                        assert_eq!(shape(&body).len(), shape(&want["body"]).len(), "{name}: {body}");
                        // Prowlarr's are `manual` (Backup Now), dredgr's all `scheduled`: one folder.
                        let theirs: Vec<Value> = shape(&want["body"]);
                        assert_eq!(shape(&body), theirs, "{name}");
                        assert!(body.as_array().expect("list").iter().all(|b| b["type"] == "scheduled"), "{name}");
                        for (b, w) in body.as_array().expect("list").iter().zip(want["body"].as_array().expect("list"))
                        {
                            let (theirs, ours) = (w["id"].to_string(), b["id"].to_string());
                            if !ids.iter().any(|(t, _)| *t == theirs) {
                                ids.push((theirs, ours));
                            }
                        }
                    } else if want_status == 401 || want_status == 404 && want["contentType"].is_null() {
                        assert_eq!((ct, body), (None, json!("")), "{name}");
                    } else if want_status == 404 && name.starts_with("delete")
                        || name.starts_with("restore") && want_status == 404
                    {
                        assert_eq!(body, want["body"], "{name}");
                    } else if want_status == 404 {
                        // Prowlarr's file route's 404 is ASP.NET's problem; dredgr's a message.
                        assert!(body["message"].is_string(), "{name}: {body}");
                    } else {
                        assert_eq!(body, want["body"], "{name}");
                    }
                }
            }
            if name == "restore, the listed one" {
                // dredgr starts again once the answer is sent (Prowlarr waits for its user).
                tokio::time::timeout(std::time::Duration::from_secs(10), state.system.restart.notified())
                    .await
                    .unwrap_or_else(|_| panic!("{name}: no restart"));
            }
            compared += 1;
        }
        assert_eq!((compared, made), (steps.len(), 2));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
