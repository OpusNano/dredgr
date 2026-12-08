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

use std::time::Duration;

use serde_json::{Value, json};

use crate::compare::api;
use crate::http;
use crate::rig;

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

pub fn run() -> bool {
    rig::ensure_contained();
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/api"));
    std::fs::create_dir_all(&dir).expect("golden dir");
    let data = rig::run_dir().join("prowlarr-backuproutes");
    let _ = std::fs::remove_dir_all(&data);
    let prowlarr = rig::start_prowlarr_at(&data);
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let key = prowlarr.key.clone();
    let mut steps = Vec::new();
    // `auth`: "header" (X-Api-Key), "query" (`apikey=` added) or "none". A body as JSON, or a
    // multipart form's (content type, text).
    let mut call = |label: &str, method: &str, path: &str, auth: &str, body: Option<(&str, String)>| -> Value {
        let url = match auth {
            "query" => rig::prowlarr_url(&format!("{path}{}apikey={key}", if path.contains('?') { '&' } else { '?' })),
            _ => rig::prowlarr_url(path),
        };
        let content_type = body.as_ref().map_or("application/json", |(t, _)| t);
        let mut headers = vec![("Content-Type", content_type)];
        if auth == "header" {
            headers.push(("X-Api-Key", key.as_str()));
        }
        let (r, bytes) = http::request_bytes(method, &url, &headers, body.as_ref().map(|(_, b)| b.as_str()), 120)
            .unwrap_or_else(|e| panic!("Prowlarr {method} {path}: {e}"));
        let text = String::from_utf8_lossy(&bytes);
        let kept = if bytes.starts_with(b"PK\x03\x04") {
            json!({ "zip": true })
        } else {
            serde_json::from_str::<Value>(&text).unwrap_or_else(|_| json!(text.chars().take(600).collect::<String>()))
        };
        println!(
            "{label}: {method} {path} ({auth}) -> {} {}",
            r.status,
            kept.to_string().chars().take(160).collect::<String>()
        );
        let answer = json!({
            "status": r.status,
            "contentType": header(&r, "content-type"),
            "contentDisposition": header(&r, "content-disposition"),
            "length": bytes.len(),
            "body": kept,
        });
        steps.push(json!({ "step": label, "method": method, "path": path, "auth": auth, "request": body.map(|(t, b)| json!({ "contentType": t, "body": b })), "answer": answer }));
        answer
    };

    call("list, no key", "GET", "/api/v1/system/backup", "none", None);
    call("list, none yet", "GET", "/api/v1/system/backup", "header", None);
    let host = api(&key, "GET", "/api/v1/config/host", None).json();
    let settings: serde_json::Map<String, Value> = host
        .as_object()
        .expect("host config")
        .iter()
        .filter(|(k, _)| k.starts_with("backup"))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let task = |key: &str| {
        api(key, "GET", "/api/v1/system/task", None)
            .json()
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .find(|t| t["taskName"] == "Backup")
    };
    let task_before = task(&key);

    let first = command(&key, "Backup");
    println!("backup command: {}", first["status"]);
    let listed = call("list, after a backup", "GET", "/api/v1/system/backup", "header", None);
    let one = listed["body"].as_array().and_then(|a| a.first()).cloned().expect("a backup listed");
    let (id, path, name) = (
        one["id"].as_i64().expect("id"),
        one["path"].as_str().expect("path").to_string(),
        one["name"].as_str().expect("name").to_string(),
    );
    call("list, key in the query", "GET", "/api/v1/system/backup", "query", None);
    call("its file", "GET", &path, "header", None);
    call("its file, key in the query", "GET", &path, "query", None);
    call("its file, no key", "GET", &path, "none", None);
    call("its file, HEAD", "HEAD", &path, "header", None);
    let typed = path.rsplit_once('/').map_or(String::new(), |(d, _)| d.to_string());
    call("an unknown file", "GET", &format!("{typed}/nothing.zip"), "header", None);
    call("its name under the other type", "GET", &format!("/backup/scheduled/{name}"), "header", None);
    call("out of the folder", "GET", &format!("{typed}/..%2F..%2Fconfig.xml"), "header", None);
    call("out of the folder, dots", "GET", &format!("{typed}/../../config.xml"), "header", None);
    call("the folder", "GET", &typed, "header", None);

    // Names have seconds: the second backup a second later.
    std::thread::sleep(Duration::from_millis(1100));
    command(&key, "Backup");
    let two = call("list, two backups", "GET", "/api/v1/system/backup", "header", None);
    let task_after = task(&key);

    call("delete, no key", "DELETE", &format!("/api/v1/system/backup/{id}"), "none", None);
    call("delete", "DELETE", &format!("/api/v1/system/backup/{id}"), "header", None);
    call("list, after the delete", "GET", "/api/v1/system/backup", "header", None);
    call("its file, deleted", "GET", &path, "header", None);
    call("delete, again", "DELETE", &format!("/api/v1/system/backup/{id}"), "header", None);
    call("delete, an unknown id", "DELETE", "/api/v1/system/backup/12345", "header", None);
    call("delete, not a number", "DELETE", "/api/v1/system/backup/abc", "header", None);

    call("restore, an unknown id", "POST", "/api/v1/system/backup/restore/12345", "header", None);
    let boundary = "dredgrrigboundary";
    let form = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"restore\"; filename=\"notabackup.zip\"\r\nContent-Type: application/zip\r\n\r\nthis is not a zip\r\n--{boundary}--\r\n"
    );
    call(
        "restore, an upload that is not a backup",
        "POST",
        "/api/v1/system/backup/restore/upload",
        "header",
        Some((&format!("multipart/form-data; boundary={boundary}"), form)),
    );
    call("restore, no key", "POST", "/api/v1/system/backup/restore/12345", "none", None);
    let left = two["body"]
        .as_array()
        .and_then(|a| a.iter().find(|b| b["id"].as_i64() != Some(id)).cloned())
        .expect("the second backup");
    call("restore, the listed one", "POST", &format!("/api/v1/system/backup/restore/{}", left["id"]), "header", None);
    call("list, after the restore", "GET", "/api/v1/system/backup", "header", None);

    let doc = json!({ "prowlarr": version, "settings": settings, "backupTask": { "before": task_before, "afterTwoBackups": task_after }, "steps": steps });
    let text = serde_json::to_string_pretty(&doc)
        .expect("json")
        .replace(&key, "{APIKEY}")
        .replace(data.to_str().expect("utf-8 path"), "{DATA}");
    std::fs::write(dir.join("backups.json"), text + "\n").expect("write golden");
    println!("\nProwlarr's answers are in {}", dir.join("backups.json").display());
    true
}

/// The recording replayed against dredgr's routes: each step asked of dredgr as
/// it was of Prowlarr, Prowlarr's "Backup Now" (the command API, not served) through `POST
/// /dredgr/v1/backups`, the backups' `manual` folder as dredgr's `scheduled` one; the
/// differences are `verify/EXPLAINED.toml`'s `prowlarr-api-backups`.
#[cfg(test)]
mod replay {
    use std::sync::Arc;

    use dredgr_server::api::{self, Snapshot, State, System};
    use http_body_util::{BodyExt as _, Full};
    use hyper::body::Bytes;
    use serde_json::{Value, json};

    use crate::rig;

    /// Status, content type's essence, the body (`{"zip": true}` for a zip, JSON, else text).
    async fn ask(state: &Arc<State>, method: &str, path: &str, auth: &str) -> (u16, Option<String>, Value) {
        let uri = match auth {
            "query" => format!("{path}{}apikey=k", if path.contains('?') { '&' } else { '?' }),
            _ => path.to_string(),
        };
        let mut req = hyper::Request::builder().method(method).uri(uri).header("host", "localhost:9696");
        if auth == "header" {
            req = req.header("X-Api-Key", "k");
        }
        let answer = api::handle(Arc::clone(state), req.body(Full::new(Bytes::new())).expect("request")).await;
        let status = answer.status().as_u16();
        let ct = answer
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .map(|v| v.split(';').next().unwrap_or("").trim().to_string());
        let bytes = answer.into_body().collect().await.expect("body").to_bytes();
        if bytes.starts_with(b"PK\x03\x04") {
            return (status, ct, json!({ "zip": true }));
        }
        let text = String::from_utf8_lossy(&bytes).into_owned();
        (status, ct, serde_json::from_str(&text).unwrap_or(Value::String(text)))
    }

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
        let dir = std::env::temp_dir().join(format!("dredgr-backuproutes-replay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = dredgr_server::store::Store::open(&dir).expect("store");
        let system = System {
            store: Some(store.clone()),
            saver: Some(dredgr_server::store::Saver::new(store.clone())),
            data_dir: dir.clone(),
            ..System::default()
        };
        let t0 = 1_796_000_000;
        system.clock.set(t0);
        let state = Arc::new(State {
            api_key: "k".into(),
            url_base: String::new(),
            deadline: std::time::Duration::from_secs(5).into(),
            config: dredgr_server::store::Current::new(Snapshot { indexers: Default::default() }),
            hosts: Default::default(),
            zone: dredgr_server::tz::LocalZone::utc(),
            links: dredgr_server::links::LinkKey::from_bytes([7; dredgr_server::links::KEY_LEN]),
            system,
        });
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
