//! `cargo xt compare api`: the pinned Prowlarr's REST API tier 2 (V12-a, D-395), recorded as
//! golden data for dredgr's Prowlarr-shaped routes: `/ping`, `/api`, `/api/v1/system/status`,
//! `/api/v1/health`, `/api/v1/indexer`, `/api/v1/indexerstatus`, `/api/v1/indexerstats`,
//! `/api/v1/search` (GET, and POST's refusal without a download client), `/api/v1/indexer/testall`;
//! with the key in the header, in the query and missing. The clients this serves: Homepage
//! (`indexerstats` with `?apikey=`), Homarr (`indexer`, `indexerstatus`, `system/status`, `/api`,
//! `testall`, `X-Api-Key`), mobile apps (search). Three Generic Torznab sites of the mock: one
//! that works (its first torrent grabs, its second answers 404), one whose searches fail (500),
//! one disabled and tagged. Each route is asked before and after searches and grabs, so status,
//! stats and health have something to show.
//!
//! Written to `verify/golden/<prowlarr>/api/api.json`: each step's request and Prowlarr's answer
//! (status, content type, body; the API key, data folder and checkout path replaced by
//! placeholders). Loopback only, inside the rig namespace.

use std::time::Duration;

use serde_json::{Value, json};

use crate::compare::{api, mock};
use crate::compare_grabfail::torznab_feed;
use crate::compare_newznab::{RSS, generic_item, page};
use crate::compare_options::TORRENT;
use crate::http;
use crate::rig;

/// The sites: (name, what it does). Own loopback addresses 127.0.19.n (no other xtask uses them).
pub(crate) const SITES: [(&str, &str); 3] = [("apiok", "works"), ("apifail", "searches fail"), ("apioff", "disabled, tagged")];

pub(crate) const CAPS: &str = "tzcaps-all.xml";

/// The user agent the recorder's own searches send (counted in `indexerstats`' `userAgents`).
pub(crate) const AGENT: &str = "dredgr-rig/1.0";

pub(crate) fn site_url(n: usize) -> String {
    format!("http://127.0.19.{}:{}/site/{}/", n + 1, rig::MOCK_PORT, SITES[n].0)
}

/// A site of the mock: caps at `api?t=caps`; release 1's torrent served, release 2's a 404; the
/// failing site answers 500 to every search but the add's test.
fn site_config(n: usize) -> Value {
    let base = site_url(n);
    let caps = json!({"path": "api", "query": "t=caps", "content_type": "application/xml", "body": page(CAPS)});
    if SITES[n].0 == "apifail" {
        // Prowlarr's add tests with `t=search&extended=1` and refuses a site failing it even with
        // `forceSave`; that test passes, every search after it fails.
        let test = json!({"path": "api", "query": "t=search&extended=1", "content_type": RSS, "body": torznab_feed(&base, &format!("{base}dl/1.torrent"))});
        return json!({"kind": "xml", "total": 0, "record": true, "routes": [caps, test], "fallback": {"status": 500, "content_type": "text/plain", "body": "internal error"}});
    }
    let routes = vec![
        caps,
        json!({"path": "dl/1.torrent", "content_type": "application/x-bittorrent", "body": TORRENT}),
        json!({"path": "dl/2.torrent", "status": 404, "content_type": "text/plain", "body": "no such torrent"}),
    ];
    let feed = torznab_feed(&base, &format!("{base}dl/1.torrent"));
    json!({"kind": "xml", "total": 0, "record": true, "routes": routes, "fallback": {"status": 200, "content_type": RSS, "body": feed}})
}

/// A body as kept: JSON as it is, else text (cut at 1500 characters).
fn kept_body(body: &str) -> Value {
    serde_json::from_str::<Value>(body).unwrap_or_else(|_| json!(body.chars().take(1500).collect::<String>()))
}

fn content_type(r: &http::Reply) -> Option<String> {
    r.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-type")).map(|(_, v)| v.clone())
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/api"));
    std::fs::create_dir_all(&dir).expect("golden dir");
    for (n, (name, _)) in SITES.iter().enumerate() {
        let r = mock("PUT", &format!("/__mock/sites/{name}"), Some(&site_config(n).to_string()));
        assert_eq!(r.status, 200, "mock rejected {name}: {}", r.body);
    }

    let data = rig::run_dir().join("prowlarr-api");
    let _ = std::fs::remove_dir_all(&data);
    let prowlarr = rig::start_prowlarr_at(&data);
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let key = prowlarr.key.clone();
    let mut steps = Vec::new();
    // `auth`: "header" (X-Api-Key), "query" (`apikey=` added) or "none".
    let mut call = |label: &str, method: &str, path: &str, auth: &str, body: Option<Value>| -> Value {
        let text = body.as_ref().map(Value::to_string);
        let url = match auth {
            "query" => rig::prowlarr_url(&format!("{path}{}apikey={key}", if path.contains('?') { '&' } else { '?' })),
            _ => rig::prowlarr_url(path),
        };
        let mut headers = vec![("Content-Type", "application/json"), ("User-Agent", AGENT)];
        if auth == "header" {
            headers.push(("X-Api-Key", key.as_str()));
        }
        let r = http::request(method, &url, &headers, text.as_deref(), 120).unwrap_or_else(|e| panic!("Prowlarr {method} {path}: {e}"));
        println!("{label}: {method} {path} ({auth}) -> {} {}", r.status, r.body.chars().take(160).collect::<String>());
        let answer = json!({"status": r.status, "contentType": content_type(&r), "body": kept_body(&r.body)});
        steps.push(json!({"step": label, "method": method, "path": path, "auth": auth, "request": body, "answer": answer}));
        answer
    };

    call("ping", "GET", "/ping", "none", None);
    call("ping, HEAD", "HEAD", "/ping", "none", None);
    call("api versions", "GET", "/api", "header", None);
    call("api versions, no key", "GET", "/api", "none", None);
    call("status, no key", "GET", "/api/v1/system/status", "none", None);
    call("status, wrong key", "GET", "/api/v1/system/status?apikey=wrongkey", "none", None);
    call("status", "GET", "/api/v1/system/status", "header", None);
    call("status, key in the query", "GET", "/api/v1/system/status", "query", None);
    call("health, no indexers", "GET", "/api/v1/health", "header", None);
    call("indexers, none", "GET", "/api/v1/indexer", "header", None);
    call("indexer status, none", "GET", "/api/v1/indexerstatus", "header", None);
    call("indexer stats, none", "GET", "/api/v1/indexerstats", "query", None);

    let tag = call("add a tag", "POST", "/api/v1/tag", "header", Some(json!({"label": "dash"})));
    let tag = tag["body"]["id"].as_u64().expect("tag id");
    let schema = api(&key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    let mut ids = Vec::new();
    for (n, (name, _)) in SITES.iter().enumerate() {
        let mut item = generic_item(&schema, "Torznab", name, site_url(n).trim_end_matches('/'), None, None);
        if *name == "apioff" {
            item["enable"] = json!(false);
            item["tags"] = json!([tag]);
        }
        let added = call(&format!("add {name}"), "POST", "/api/v1/indexer?forceSave=true", "header", Some(item));
        ids.push(added["body"]["id"].as_u64().unwrap_or_else(|| panic!("{name} added: {added}")));
    }
    let (ok, fail, off) = (ids[0], ids[1], ids[2]);
    call("indexers", "GET", "/api/v1/indexer", "header", None);
    call("indexer status, before searching", "GET", "/api/v1/indexerstatus", "header", None);
    call("health, before searching", "GET", "/api/v1/health", "header", None);

    let all = call("search, every indexer", "GET", "/api/v1/search?query=release&type=search", "header", None);
    call("search, the working one, movies", "GET", &format!("/api/v1/search?query=release&type=search&indexerIds={ok}&categories=2000&limit=100&offset=0"), "header", None);
    call("search, limit 1", "GET", &format!("/api/v1/search?query=release&indexerIds={ok}&limit=1&offset=0"), "header", None);
    call("search, limit 1 offset 1", "GET", &format!("/api/v1/search?query=release&indexerIds={ok}&limit=1&offset=1"), "header", None);
    call("search, tv", "GET", &format!("/api/v1/search?query=release&type=tvsearch&indexerIds={ok}&categories=5000"), "header", None);
    call("search, movie by imdb", "GET", &format!("/api/v1/search?query=%7BImdbId%3Att0111161%7D&type=movie&indexerIds={ok}"), "header", None);
    call("search, no query", "GET", &format!("/api/v1/search?indexerIds={ok}"), "header", None);
    call("search, all torrent indexers (-2)", "GET", "/api/v1/search?query=release&indexerIds=-2", "header", None);
    call("search, all usenet indexers (-1)", "GET", "/api/v1/search?query=release&indexerIds=-1", "header", None);
    call("search, the disabled one", "GET", &format!("/api/v1/search?query=release&indexerIds={off}"), "header", None);
    call("search, an unknown id", "GET", "/api/v1/search?query=release&indexerIds=999", "header", None);
    call("search, the failing one again", "GET", &format!("/api/v1/search?query=release&indexerIds={fail}"), "header", None);
    call("search, unknown type", "GET", &format!("/api/v1/search?query=release&type=nonsense&indexerIds={ok}"), "header", None);
    call("search, no key", "GET", "/api/v1/search?query=release", "none", None);

    // The grabs through the links the search gave: release 1 is a torrent, release 2 a 404.
    let releases = all["body"].as_array().cloned().unwrap_or_default();
    let mut grabs = Vec::new();
    for title in ["Release 1", "Release 2"] {
        let link = releases.iter().find(|r| r["title"] == title && r["indexerId"] == ok).and_then(|r| r["downloadUrl"].as_str()).unwrap_or_else(|| panic!("{title} from the working site"));
        let r = http::request("GET", link, &[("User-Agent", AGENT)], None, 60).expect("grab");
        println!("grab {title}: {} ({} bytes)", r.status, r.body.len());
        grabs.push(json!({"title": title, "status": r.status, "contentType": content_type(&r), "torrent": r.body.as_bytes() == TORRENT.as_bytes()}));
    }
    if let Some(r) = releases.iter().find(|r| r["indexerId"] == ok) {
        call("grab to a download client, none set", "POST", "/api/v1/search", "header", Some(json!({"guid": r["guid"], "indexerId": ok})));
        call("grab to a download client, unknown release", "POST", "/api/v1/search", "header", Some(json!({"guid": "nothing", "indexerId": ok})));
    }
    // History is written as events are handled; give it a moment before reading the stats.
    std::thread::sleep(Duration::from_secs(2));

    call("indexer status, after", "GET", "/api/v1/indexerstatus", "header", None);
    call("indexer stats", "GET", "/api/v1/indexerstats", "query", None);
    call("indexer stats, header key", "GET", "/api/v1/indexerstats", "header", None);
    call("indexer stats, one indexer", "GET", &format!("/api/v1/indexerstats?indexers={ok}"), "header", None);
    call("indexer stats, two indexers", "GET", &format!("/api/v1/indexerstats?indexers={ok},{fail}"), "header", None);
    call("indexer stats, the tag", "GET", &format!("/api/v1/indexerstats?tags={tag}"), "header", None);
    call("indexer stats, torrent", "GET", "/api/v1/indexerstats?protocols=torrent", "header", None);
    call("indexer stats, usenet", "GET", "/api/v1/indexerstats?protocols=usenet", "header", None);
    call("indexer stats, from 2099", "GET", "/api/v1/indexerstats?startDate=2099-01-01T00:00:00Z", "header", None);
    call("indexer stats, until 2000", "GET", "/api/v1/indexerstats?endDate=2000-01-01T00:00:00Z", "header", None);
    call("indexer stats, a day", "GET", "/api/v1/indexerstats?startDate=2000-01-01&endDate=2099-12-31", "header", None);
    call("indexer stats, bad date", "GET", "/api/v1/indexerstats?startDate=yesterday", "header", None);
    call("indexer stats, no key", "GET", "/api/v1/indexerstats", "none", None);

    // Health as the scheduled check would leave it: the check run through the command API.
    let command = call("run the health check", "POST", "/api/v1/command", "header", Some(json!({"name": "CheckHealth"})));
    if let Some(id) = command["body"]["id"].as_u64() {
        for _ in 0..60 {
            let c = api(&key, "GET", &format!("/api/v1/command/{id}"), None).json();
            if matches!(c["status"].as_str(), Some("completed" | "failed" | "aborted")) {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    call("health, after", "GET", "/api/v1/health", "header", None);
    call("health, key in the query", "GET", "/api/v1/health", "query", None);
    call("test all", "POST", "/api/v1/indexer/testall", "header", None);
    call("indexer status, after test all", "GET", "/api/v1/indexerstatus", "header", None);
    call("indexers, at the end", "GET", "/api/v1/indexer", "query", None);
    call("status, at the end", "GET", "/api/v1/system/status", "header", None);

    let doc = json!({"prowlarr": version, "sites": SITES.iter().map(|s| json!({"name": s.0, "is": s.1})).collect::<Vec<_>>(), "ids": {"apiok": ok, "apifail": fail, "apioff": off, "tag": tag}, "grabs": grabs, "steps": steps});
    let text = serde_json::to_string_pretty(&doc)
        .expect("json")
        .replace(&key, "{APIKEY}")
        .replace(data.to_str().expect("utf-8 path"), "{DATA}")
        .replace(rig::root().to_str().expect("utf-8 path"), "{ROOT}");
    std::fs::write(dir.join("api.json"), text + "\n").expect("write golden");
    println!("\nProwlarr's answers are in {}", dir.display());
    true
}

/// The recording replayed against dredgr's routes (V12-a2 to V12-a5, D-396): each step asked of
/// dredgr as it was of Prowlarr (the key where it was sent), the answers compared route by route.
/// A route not served yet answers the router's 404 (401 without the key, as every `/api` route).
#[cfg(test)]
mod replay {
    use std::sync::Arc;

    use dredgr_server::api::{self, Snapshot, State, System};
    use http_body_util::{BodyExt as _, Full};
    use hyper::body::Bytes;
    use serde_json::Value;

    use crate::rig;

    /// The answer's status, content type's essence and body (JSON, else the text as a string).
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
        let ct = answer.headers().get("content-type").and_then(|v| v.to_str().ok()).map(|v| v.split(';').next().unwrap_or("").trim().to_string());
        let bytes = answer.into_body().collect().await.expect("body").to_bytes();
        let text = String::from_utf8_lossy(&bytes).into_owned();
        (status, ct, serde_json::from_str(&text).unwrap_or(Value::String(text)))
    }

    /// The SystemResource fields whose values are dredgr's own (`verify/EXPLAINED.toml`:
    /// `prowlarr-api-system-status`) or the machine's (os, container, terminal): of the same JSON
    /// type as Prowlarr's. Every other field has Prowlarr's value.
    const STATUS_OWN: [&str; 19] = [
        "appName", "instanceName", "version", "buildTime", "isDebug", "isProduction", "isUserInteractive", "startupPath", "osName", "osVersion", "isNetCore", "isDocker", "isContainerized", "branch", "databaseVersion", "migrationVersion", "runtimeVersion", "runtimeName", "packageUpdateMechanism",
    ];

    fn kind(v: &Value) -> &'static str {
        match v {
            Value::Null => "null",
            Value::Bool(_) => "bool",
            Value::Number(_) => "number",
            Value::String(_) => "string",
            Value::Array(_) => "array",
            Value::Object(_) => "object",
        }
    }

    #[tokio::test]
    async fn prowlarrs_api_answers_as_recorded() {
        let version = rig::pin("PROWLARR_VERSION");
        let path = rig::root().join(format!("verify/golden/prowlarr-{version}/api/api.json"));
        let golden: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("{} is missing: run `cargo xt compare api`", path.display()))).expect("json");
        let dir = std::env::temp_dir().join(format!("dredgr-api-replay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = dredgr_server::store::Store::open(&dir).expect("store");
        let system = System { store: Some(store.clone()), saver: Some(dredgr_server::store::Saver::new(store.clone())), data_dir: dir.clone(), ..System::default() };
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
        let (mut compared, mut not_served) = (0, 0);
        for step in golden["steps"].as_array().expect("steps") {
            let (name, method, path, auth) = (step["step"].as_str().expect("step"), step["method"].as_str().expect("method"), step["path"].as_str().expect("path"), step["auth"].as_str().expect("auth"));
            let want = &step["answer"];
            let (want_status, want_ct) = (want["status"].as_u64().expect("status") as u16, want["contentType"].as_str().map(|v| v.split(';').next().unwrap_or("").trim().to_string()));
            let (status, ct, body) = ask(&state, method, path, auth).await;
            let route = path.split('?').next().unwrap_or(path);
            if !matches!(route, "/ping" | "/api" | "/api/v1/system/status") {
                // Not served yet (V12-a3 to V12-a5), or never (Prowlarr's tier 3: tags, indexers'
                // editing, commands; `prowlarr-api-tier-3`).
                not_served += 1;
                if auth == "none" {
                    assert_eq!((status, ct, body), (401, None, Value::String(String::new())), "{name}");
                } else {
                    assert_eq!((status, ct.as_deref()), (404, Some("application/json")), "{name}: {body}");
                    assert!(body["message"].as_str().is_some_and(|m| m.contains(route)), "{name}: {body}");
                }
                continue;
            }
            compared += 1;
            assert_eq!((status, &ct), (want_status, &want_ct), "{name}: {body}");
            if method == "HEAD" || status != 200 {
                assert!(status == 200 || body == Value::String(String::new()), "{name}: an empty body, as Prowlarr's: {body}");
                continue;
            }
            let want = &want["body"];
            if route != "/api/v1/system/status" {
                assert_eq!(&body, want, "{name}");
                continue;
            }
            let (got, want) = (body.as_object().expect("an object"), want.as_object().expect("an object"));
            assert_eq!(got.keys().collect::<Vec<_>>(), want.keys().collect::<Vec<_>>(), "{name}: Prowlarr's fields, no others");
            for (field, w) in want {
                let g = &got[field];
                if STATUS_OWN.contains(&field.as_str()) || field == "startTime" {
                    assert_eq!(kind(g), kind(w), "{name}: {field} {g} against {w}");
                } else if field == "appData" {
                    assert_eq!(g.as_str(), Some(dir.display().to_string().as_str()), "{name}: {field}");
                } else {
                    assert_eq!(g, w, "{name}: {field}");
                }
            }
            assert_eq!(got["version"].as_str(), Some(env!("CARGO_PKG_VERSION")), "{name}: dredgr's version (Homarr shows it)");
        }
        assert_eq!((compared, compared + not_served), (9, golden["steps"].as_array().map_or(0, Vec::len)));
        store.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
