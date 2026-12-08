//! `cargo xt compare tags`: the pinned Prowlarr's tag API (`/api/v1/tag`), recorded as golden
//! data for dredgr's own tags: which labels it takes and how it stores them, a
//! label given twice, a rename onto another tag's label, tags on an indexer (an unknown tag id
//! among them), deleting a tag an indexer holds, and whether a deleted tag's id is given again.
//!
//! Written to `verify/golden/<prowlarr>/tags/tags.json`: each step's request and Prowlarr's
//! answer. Nothing leaves loopback; the run happens inside the rig namespace (the one indexer is
//! a Generic Torznab site of the mock).

use serde_json::{Value, json};

use crate::compare::{api, mock};
use crate::compare_newznab::{RSS, answer, fixed_mock, page};
use crate::rig;

const SITE: &str = "tagsite";

/// What the golden keeps of a body: of an indexer, its id, name and tags (the rest is Prowlarr's
/// indexer resource, recorded elsewhere, with the time it was added); of an error, its message
/// (not the stack trace in `description`); of a validation error, the property, value, code and
/// message; anything else as JSON, or as text when it is not JSON.
fn kept_body(body: &Value) -> Value {
    match body {
        Value::Object(o) if o.contains_key("implementation") => {
            json!({"id": o.get("id"), "name": o.get("name"), "tags": o.get("tags")})
        }
        Value::Object(o) if o.contains_key("message") => json!({"message": o["message"]}),
        Value::Object(o) if o.contains_key("errorCode") => {
            json!({"propertyName": o.get("propertyName"), "attemptedValue": o.get("attemptedValue"), "errorCode": o["errorCode"], "errorMessage": o.get("errorMessage")})
        }
        Value::Array(a) => Value::Array(a.iter().map(kept_body).collect()),
        other => other.clone(),
    }
}

fn kept(status: u16, body: &str) -> Value {
    let body = serde_json::from_str::<Value>(body)
        .map_or_else(|_| json!(body.chars().take(1500).collect::<String>()), |v| kept_body(&v));
    json!({"status": status, "body": body})
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/tags"));
    std::fs::create_dir_all(&dir).expect("golden dir");
    let site = fixed_mock("tzcaps-all.xml", None, &answer(200, RSS, &page("tz-small.xml")));
    let r = mock("PUT", &format!("/__mock/sites/{SITE}"), Some(&site.to_string()));
    assert_eq!(r.status, 200, "mock rejected the site: {}", r.body);

    let data = rig::run_dir().join("prowlarr-tags");
    let _ = std::fs::remove_dir_all(&data);
    let prowlarr = rig::start_prowlarr_at(&data);
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let key = prowlarr.key.clone();
    let mut steps = Vec::new();
    let mut call = |label: &str, method: &str, path: &str, body: Option<Value>| -> Value {
        let text = body.as_ref().map(Value::to_string);
        let r = api(&key, method, path, text.as_deref());
        let got = kept(r.status, &r.body);
        println!(
            "{label}: {method} {path} {} -> {} {}",
            text.as_deref().unwrap_or(""),
            r.status,
            r.body.chars().take(300).collect::<String>()
        );
        let request = body.as_ref().map(kept_body);
        steps.push(json!({"step": label, "method": method, "path": path, "request": request, "answer": got}));
        got
    };
    let id_of = |v: &Value| v["body"]["id"].as_u64();

    call("list, none", "GET", "/api/v1/tag", None);
    let movies = call("add Movies", "POST", "/api/v1/tag", Some(json!({"label": "Movies"})));
    call("add movies again", "POST", "/api/v1/tag", Some(json!({"label": "movies"})));
    call("add MOVIES again", "POST", "/api/v1/tag", Some(json!({"label": "MOVIES"})));
    for label in ["tv", "4k-hdr", "tv shows", "a_b", "a.b", " padded ", "", "ünïcode", "x".repeat(300).as_str()] {
        call(&format!("add {label:?}"), "POST", "/api/v1/tag", Some(json!({"label": label})));
    }
    call("add without a label", "POST", "/api/v1/tag", Some(json!({})));
    call("add with an id", "POST", "/api/v1/tag", Some(json!({"id": 77, "label": "given-id"})));
    let movies_id = id_of(&movies).expect("Movies got an id");
    call("get Movies", "GET", &format!("/api/v1/tag/{movies_id}"), None);
    call("get missing", "GET", "/api/v1/tag/9999", None);
    call(
        "rename Movies to Films",
        "PUT",
        &format!("/api/v1/tag/{movies_id}"),
        Some(json!({"id": movies_id, "label": "Films"})),
    );
    call(
        "rename Films onto tv",
        "PUT",
        &format!("/api/v1/tag/{movies_id}"),
        Some(json!({"id": movies_id, "label": "tv"})),
    );
    call(
        "rename Films to a bad label",
        "PUT",
        &format!("/api/v1/tag/{movies_id}"),
        Some(json!({"id": movies_id, "label": "bad label"})),
    );
    call("rename missing", "PUT", "/api/v1/tag/9999", Some(json!({"id": 9999, "label": "nothing"})));
    let list = call("list", "GET", "/api/v1/tag", None);
    let tv_id = list["body"]
        .as_array()
        .and_then(|a| a.iter().find(|t| t["label"] == "tv"))
        .and_then(|t| t["id"].as_u64())
        .expect("tv");

    let schema = api(&key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    let url = format!("http://127.0.7.1:{}/site/{SITE}", rig::MOCK_PORT);
    let mut item = crate::compare_newznab::generic_item(&schema, "Torznab", SITE, &url, None, None);
    item["tags"] = json!([movies_id, 9999]);
    let added = call("add an indexer with an unknown tag", "POST", "/api/v1/indexer", Some(item.clone()));
    let indexer = match id_of(&added) {
        Some(id) => id,
        None => {
            item["tags"] = json!([movies_id, tv_id]);
            let added = call("add an indexer with two tags", "POST", "/api/v1/indexer", Some(item.clone()));
            id_of(&added).expect("indexer added")
        }
    };
    call("tag details", "GET", "/api/v1/tag/detail", None);
    call("delete a tag the indexer holds", "DELETE", &format!("/api/v1/tag/{movies_id}"), None);
    call("the indexer after", "GET", &format!("/api/v1/indexer/{indexer}"), None);
    call("list after", "GET", "/api/v1/tag", None);
    call("delete missing", "DELETE", "/api/v1/tag/9999", None);
    let last = call("list before", "GET", "/api/v1/tag", None);
    let highest = last["body"].as_array().and_then(|a| a.iter().filter_map(|t| t["id"].as_u64()).max()).expect("a tag");
    call("delete the newest tag", "DELETE", &format!("/api/v1/tag/{highest}"), None);
    call("add after deleting the newest", "POST", "/api/v1/tag", Some(json!({"label": "after-delete"})));
    call("tag details at the end", "GET", "/api/v1/tag/detail", None);

    let doc = json!({"prowlarr": version, "site": SITE, "steps": steps});
    let text = serde_json::to_string_pretty(&doc).expect("json").replace(&key, "{APIKEY}");
    std::fs::write(dir.join("tags.json"), text + "\n").expect("write golden");
    println!("\nProwlarr's answers are in {}", dir.display());
    true
}

/// Prowlarr's recorded tag steps asked of dredgr's own API (`/dredgr/v1/tags`, an indexer's
/// `tags`), in process, on a fresh store: each answers as Prowlarr's did (a success where it
/// succeeded, with the same ids, labels and holders; the same refusal where it refused), except
/// the differences `verify/EXPLAINED.toml` declares.
#[cfg(test)]
mod replay {
    use std::sync::Arc;

    use dredgr_server::api::{self, Snapshot, State, System};
    use http_body_util::{BodyExt as _, Full};
    use hyper::body::Bytes;
    use serde_json::{Value, json};

    use crate::rig;

    async fn ask(state: &Arc<State>, method: &str, path: &str, body: Option<&Value>) -> (u16, Value) {
        let mut req = hyper::Request::builder()
            .method(method)
            .uri(format!("/dredgr/v1{path}"))
            .header("host", "localhost:9696")
            .header("X-Api-Key", "k");
        if body.is_some() {
            req = req.header("Content-Type", "application/json");
        }
        let req = req.body(Full::new(Bytes::from(body.map(Value::to_string).unwrap_or_default()))).expect("request");
        let answer = api::handle(Arc::clone(state), req).await;
        let status = answer.status().as_u16();
        let bytes = answer.into_body().collect().await.expect("body").to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    /// A tag answer as (id, label, holders), in id order: Prowlarr lists by label, dredgr by id.
    fn tags_of(v: &Value, holders: &str) -> Vec<(u64, String, Value)> {
        let one = |t: &Value| {
            (
                t["id"].as_u64().unwrap_or(0),
                t["label"].as_str().unwrap_or("").to_string(),
                t.get(holders).cloned().unwrap_or(Value::Null),
            )
        };
        let mut all: Vec<_> = match v {
            Value::Array(a) => a.iter().map(one).collect(),
            other => vec![one(other)],
        };
        all.sort_by_key(|t| t.0);
        all
    }

    #[tokio::test]
    async fn tags_answer_as_prowlarr() {
        let version = rig::pin("PROWLARR_VERSION");
        let path = rig::root().join(format!("verify/golden/prowlarr-{version}/tags/tags.json"));
        let golden: Value = serde_json::from_str(
            &std::fs::read_to_string(&path)
                .unwrap_or_else(|_| panic!("{} is missing: run `cargo xt compare tags`", path.display())),
        )
        .expect("json");
        let dir = std::env::temp_dir().join(format!("dredgr-tags-replay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = dredgr_server::store::Store::open(&dir).expect("store");
        let system = System {
            store: Some(store.clone()),
            saver: Some(dredgr_server::store::Saver::new(store.clone())),
            data_dir: dir.clone(),
            ..System::default()
        };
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
        let mut prowlarr_to_dredgr_id: Vec<(u64, u64)> = Vec::new();
        let known = |v: &Value, tags: &[(u64, String, Value)]| -> Value {
            v.as_array().map_or(Value::Null, |a| {
                a.iter().filter(|t| tags.iter().any(|k| Some(k.0) == t.as_u64())).cloned().collect()
            })
        };
        let mut steps = 0;
        for step in golden["steps"].as_array().expect("steps") {
            let (name, method, prowlarr_path) = (
                step["step"].as_str().expect("step"),
                step["method"].as_str().expect("method"),
                step["path"].as_str().expect("path"),
            );
            let request = &step["request"];
            let (want_status, want) =
                (step["answer"]["status"].as_u64().expect("status") as u16, &step["answer"]["body"]);
            let segments: Vec<&str> = prowlarr_path.trim_start_matches("/api/v1/").split('/').collect();
            let all_tags = tags_of(&ask(&state, "GET", "/tags", None).await.1, "indexerIds");
            let (got_status, got) = match (method, segments.as_slice()) {
                ("GET", ["tag"] | ["tag", "detail"]) => ask(&state, "GET", "/tags", None).await,
                ("POST", ["tag"]) => ask(&state, "POST", "/tags", Some(request)).await,
                (_, ["tag", id]) => {
                    let body = request.get("label").map(|l| json!({ "label": l }));
                    ask(&state, method, &format!("/tags/{id}"), body.as_ref()).await
                }
                ("POST", ["indexer"]) => {
                    let closed_port = "http://127.0.0.1:9/";
                    let mut body = json!({ "name": request["name"], "kind": "torznab", "baseUrl": closed_port, "tags": request["tags"] });
                    let mut got = ask(&state, "POST", "/indexers?forceSave=true", Some(&body)).await;
                    if name == "add an indexer with an unknown tag" {
                        // Declared: dredgr refuses a tag id no tag has, where Prowlarr keeps it.
                        assert_eq!(got.0, 400, "{name}: {}", got.1);
                        body["tags"] = known(&request["tags"], &all_tags);
                        got = ask(&state, "POST", "/indexers?forceSave=true", Some(&body)).await;
                    }
                    if let (Some(p), Some(d)) = (want["id"].as_u64(), got.1["id"].as_u64()) {
                        prowlarr_to_dredgr_id.push((p, d));
                    }
                    got
                }
                ("GET", ["indexer", id]) => {
                    let ours = prowlarr_to_dredgr_id
                        .iter()
                        .find(|(p, _)| p.to_string() == *id)
                        .map(|(_, d)| *d)
                        .expect("an indexer added before");
                    ask(&state, "GET", &format!("/indexers/{ours}"), None).await
                }
                other => panic!("{name}: no dredgr request for {other:?}"),
            };
            steps += 1;
            match name {
                // Declared (EXPLAINED.toml): a label in other letter case is the tag of that label;
                // Prowlarr answers 409 from its database's unique index.
                "add MOVIES again" => {
                    assert_eq!(want_status, 409, "{name}");
                    assert_eq!((got_status, got["label"].as_str()), (201, Some("movies")), "{name}: {got}");
                    continue;
                }
                // An id in a new tag's body: Prowlarr fails with 500, dredgr refuses the field.
                "add with an id" => {
                    assert_eq!((want_status, got_status), (500, 400), "{name}: {got}");
                    continue;
                }
                _ => {}
            }
            let ok = |s: u16| (200..300).contains(&s);
            assert!(
                ok(want_status) == ok(got_status) && (ok(want_status) || want_status == got_status),
                "{name}: Prowlarr {want_status}, dredgr {got_status} {got}"
            );
            if !ok(got_status) || got.is_null() {
                continue;
            }
            match segments.as_slice() {
                ["indexer", ..] => assert_eq!(
                    got["tags"],
                    known(&want["tags"], &all_tags),
                    "{name}: the tags it holds, those that exist"
                ),
                ["tag", "detail"] => {
                    let map = |v: &Value| -> Value {
                        v.as_array().map_or(Value::Null, |a| {
                            a.iter()
                                .map(|p| {
                                    json!(
                                        prowlarr_to_dredgr_id
                                            .iter()
                                            .find(|(x, _)| Some(*x) == p.as_u64())
                                            .map_or(0, |(_, d)| *d)
                                    )
                                })
                                .collect()
                        })
                    };
                    let want: Vec<_> =
                        tags_of(want, "indexerIds").into_iter().map(|(i, l, h)| (i, l, map(&h))).collect();
                    assert_eq!(tags_of(&got, "indexerIds"), want, "{name}");
                }
                _ => {
                    let strip =
                        |v: Vec<(u64, String, Value)>| v.into_iter().map(|(i, l, _)| (i, l)).collect::<Vec<_>>();
                    assert_eq!(strip(tags_of(&got, "indexerIds")), strip(tags_of(want, "indexerIds")), "{name}");
                }
            }
        }
        assert_eq!(steps, golden["steps"].as_array().map_or(0, Vec::len));
        store.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
