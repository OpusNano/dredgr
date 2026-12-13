//! `cargo xt compare tags`: the pinned Prowlarr's tag API (`/api/v1/tag`), recorded as golden
//! data for dredgr's own tags: which labels it takes and how it stores them, a
//! label given twice, a rename onto another tag's label, tags on an indexer (an unknown tag id
//! among them), deleting a tag an indexer holds, and whether a deleted tag's id is given again.
//!
//! Written to `verify/golden/<prowlarr>/tags/tags.json`: each step's request and Prowlarr's
//! answer. Nothing leaves loopback; the run happens inside the rig namespace (the one indexer is
//! a Generic Torznab site of the mock).

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::compare::api;
use crate::compare_newznab::generic_item;
use crate::rig;
use crate::scenario::with_ids;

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

/// The golden, which also stores the scenario a recording reads back (`--scenario <file>`
/// records from `<file>`): the mock site `site` given the configuration `sites.site`, then `run`,
/// API calls (`label`, `method`, `path`, `body`), with `indexer` the indexer item of the site
/// with its `tags` as the body. Paths and bodies name earlier answers as
/// [`crate::scenario::with_ids`] reads them.
const GOLDEN: &str = "tags/tags.json";

pub fn run() -> bool {
    let Some(scenario) = crate::scenario::stored("tags", GOLDEN) else { return false };
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/tags"));
    std::fs::create_dir_all(&dir).expect("golden dir");
    let site = scenario["site"].as_str().expect("site");
    crate::scenario::put_site(&scenario, site, "site");

    let data = rig::run_dir().join("prowlarr-tags");
    let _ = std::fs::remove_dir_all(&data);
    let prowlarr = rig::start_prowlarr_at(&data);
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let key = prowlarr.key.clone();
    let (mut steps, mut bodies) = (Vec::new(), BTreeMap::new());
    for step in scenario["run"].as_array().expect("run") {
        let (label, method) = (step["label"].as_str().expect("label"), step["method"].as_str().expect("method"));
        let path = with_ids(step["path"].as_str().expect("path"), &bodies);
        let mut body = (!step["body"].is_null()).then(|| step["body"].clone());
        if let Some(tags) = step.get("indexer") {
            let schema = api(&key, "GET", "/api/v1/indexer/schema", None).json();
            let url = format!("http://127.0.7.1:{}/site/{site}", rig::MOCK_PORT);
            let mut item = generic_item(schema.as_array().expect("schema array"), "Torznab", site, &url, None, None);
            item["tags"] = tags.clone();
            body = Some(item);
        }
        let text = body.map(|b| with_ids(&b.to_string(), &bodies));
        let r = api(&key, method, &path, text.as_deref());
        let got = kept(r.status, &r.body);
        println!("{label}: {method} {path} {} -> {} {:.300}", text.as_deref().unwrap_or(""), r.status, r.body);
        let request = text.map(|t| kept_body(&serde_json::from_str(&t).expect("json")));
        bodies.insert(label.to_string(), got["body"].clone());
        steps.push(json!({"step": label, "method": method, "path": path, "request": request, "answer": got}));
    }

    let doc = json!({"prowlarr": version, "site": site, "steps": steps, "scenario": scenario});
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

    use dredgr_server::api::{self, State, System};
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
        let dir = dredgr_server::testkit::dir("tags-replay");
        let store = dredgr_server::store::Store::open(&dir).expect("store");
        let system = System { ..System::stored(&store, &dir) };
        let state = Arc::new(State::test(std::time::Duration::from_secs(5), Default::default(), system));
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
