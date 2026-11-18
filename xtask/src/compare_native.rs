//! `cargo xt compare native [<tracker>...]` (NT-a1, D-235): Prowlarr's native trackers (the
//! indexers it implements in code, not in definitions) recorded against the mock, as golden data
//! for `dredgr-native`.
//!
//! One Prowlarr for every tracker. A tracker is a model and a case table (`compare_native/*.rs`):
//! groups of steps, each group on its own host (from a hash of its name in `127.11.0.0/16`) and
//! its own indexer, the groups of all trackers at once (RH-a, D-212); inside a group the steps run
//! in order: the site as the mock plays it ([`Step::Site`], the model's answers with `{BASE}` for
//! the group's base URL), the add, searches, caps, grabs, test actions. The site models come from
//! reading Prowlarr's implementation of the tracker (custom-code rule, AGENTS.md) and the
//! tracker's public API documentation where there is any; the check finds where dredgr differs
//! from Prowlarr, not where both misread the site (coverage level `prowlarr-only`, D-158 (4)).
//!
//! Written per tracker to `verify/golden/<prowlarr>/native/<tracker>.json` (answer bodies in
//! `native/<tracker>/<sha1>`, emptied when the tracker is recorded again), with a digest of its model and table: a tracker whose
//! digest is unchanged is not recorded again (`NATIVE_FRESH=1` records it anyway). Nothing
//! leaves loopback; the run happens inside the rig namespace.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};

use crate::compare::{api, encode, feed_items, kept_headers, mock, mock_log, mock_seq, scrub_key};
use crate::corpus::hex;
use crate::http;
use crate::rig;

mod avistaz;
#[cfg(test)]
mod replay;

/// Bumped when what a step records or how a group runs changes: every tracker is then recorded
/// again.
const FORMAT: u32 = 1;

/// A tracker's model and case table.
pub struct Tracker {
    /// The golden's name and what `compare native <name>` picks (`avistaz`).
    pub name: &'static str,
    /// Prowlarr's schema implementation (`AvistaZ`).
    pub implementation: &'static str,
    pub groups: fn() -> Vec<Group>,
}

/// Every tracker the harness records, in the v1 batch's order (D-158 (4)).
pub const TRACKERS: &[Tracker] = &[avistaz::TRACKER];

/// A group of steps on one host and one indexer, run in order.
#[derive(Serialize)]
pub struct Group {
    pub name: &'static str,
    /// Schema fields set on the add beyond `baseUrl` (which is the group's).
    pub settings: Vec<(&'static str, Value)>,
    pub steps: Vec<Step>,
}

#[derive(Serialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum Step {
    /// The site as the mock plays it from here on: a mock site (`routes`, `session`, ...) whose
    /// text has `{BASE}` for the group's base URL (with its trailing slash).
    Site { site: Value },
    /// The indexer added as a user adds it (Prowlarr tests it first), or with `force` saved
    /// without the test.
    Add { force: bool },
    /// The add once more after a refused one (a corrected site), as a user tries again.
    Retry,
    /// The indexer's test action on its stored settings (`POST /api/v1/indexer/test`).
    Test,
    /// A Torznab request to the indexer's feed (`extended=1` added).
    Search { case: &'static str, params: Vec<(&'static str, &'static str)> },
    /// The indexer's caps document.
    Caps,
    /// The `item`th release of the last feed fetched through its download link.
    Grab { item: usize },
}

/// The settle after a step before its requests are read from the mock's log: Prowlarr answers
/// before some of its own writes (status, back-off) are done.
const SETTLE: Duration = Duration::from_millis(300);

/// The digest of a tracker's model and table: what is sent to Prowlarr and the mock, with the
/// harness's format and the pinned Prowlarr.
pub fn digest(t: &Tracker) -> String {
    let doc = json!({"format": FORMAT, "prowlarr": rig::pin("PROWLARR_VERSION"), "name": t.name, "implementation": t.implementation, "groups": (t.groups)()});
    hex(&dredgr_engine::sha1::sha1(doc.to_string().as_bytes()))
}

/// Each group's host: a hash of `<tracker>/<group>` in `127.11.0.0/16`.
pub fn hosts(trackers: &[&Tracker]) -> BTreeMap<String, String> {
    let names: Vec<String> = trackers.iter().flat_map(|t| (t.groups)().into_iter().map(move |g| format!("{}/{}", t.name, g.name))).collect();
    crate::corpus::hosts_in("127.11", names.iter().map(String::as_str))
}

/// The mock site's name of a group (the mock's log is read by it).
fn site_name(tracker: &str, group: &str) -> String {
    format!("nt-{tracker}-{group}")
}

/// A body kept in the tracker's folder (`<tracker>/<sha1>`); the document keeps that path,
/// relative to `native/`.
fn keep(bodies: &Path, bytes: &[u8]) -> String {
    let name = hex(&dredgr_engine::sha1::sha1(bytes));
    let path = bodies.join(&name);
    if !path.exists() {
        std::fs::write(&path, bytes).expect("write body");
    }
    let folder = bodies.file_name().and_then(|f| f.to_str()).expect("the tracker's folder");
    format!("{folder}/{name}")
}

/// The bytes of a logged body (`body` or `resp_body`, one character a byte when flagged).
fn logged_bytes(entry: &Value, key: &str) -> Vec<u8> {
    let text = entry[key].as_str().unwrap_or("");
    if entry[format!("{key}_latin1")] == true { text.chars().map(|c| c as u32 as u8).collect() } else { text.as_bytes().to_vec() }
}

/// The requests the site got, as the golden keeps them: method, path and query, the headers
/// that are the tracker's protocol (not `host`, `traceparent`, the agent or the connection's),
/// the request body, and the answer the mock gave.
fn upstream(log: &[Value], bodies: &Path) -> Vec<Value> {
    log.iter()
        .map(|e| {
            let headers: Vec<Value> = e["headers"].as_array().map(|h| h.iter().filter(|kv| !matches!(kv[0].as_str(), Some("traceparent" | "user-agent" | "host" | "connection" | "content-length" | "accept-encoding"))).cloned().collect()).unwrap_or_default();
            let content_type = e["resp_headers"].as_array().and_then(|h| h.iter().find(|kv| kv[0] == "content-type")).map(|kv| kv[1].clone()).unwrap_or(Value::Null);
            let sent = logged_bytes(e, "body");
            json!({
                "method": e["method"], "uri": e["uri"], "headers": headers,
                "body": if sent.is_empty() { Value::Null } else { json!(String::from_utf8_lossy(&sent)) },
                "status": e["status"], "content_type": content_type,
                "response_headers": e["resp_headers"].as_array().map(|h| h.iter().filter(|kv| kv[0] == "retry-after").cloned().collect::<Vec<_>>()).unwrap_or_default(),
                "body_file": keep(bodies, &logged_bytes(e, "resp_body")),
            })
        })
        .collect()
}

/// A validation or error answer of Prowlarr's API as the golden keeps it.
fn errors(body: &str) -> Value {
    match serde_json::from_str::<Value>(body) {
        Ok(Value::Array(a)) => Value::Array(a.iter().map(|e| json!({"propertyName": e["propertyName"], "errorMessage": e["errorMessage"]})).collect()),
        Ok(v) => v.get("message").cloned().unwrap_or(v),
        Err(_) => json!(body),
    }
}

/// The add's body: the schema item with the group's name, base URL and settings.
fn item_for(schema: &Value, group: &Group, name: &str, base: &str) -> Value {
    let mut item = schema.clone();
    item["name"] = json!(name);
    item["enable"] = json!(true);
    item["appProfileId"] = json!(1);
    item["priority"] = json!(25);
    for f in item["fields"].as_array_mut().expect("fields") {
        let key = f["name"].as_str().unwrap_or("").to_string();
        if key == "baseUrl" {
            f["value"] = json!(base);
        }
        if let Some((_, v)) = group.settings.iter().find(|(k, _)| *k == key) {
            f["value"] = v.clone();
        }
    }
    for (k, _) in &group.settings {
        assert!(item["fields"].as_array().expect("fields").iter().any(|f| f["name"] == *k), "{}: no field {k} in Prowlarr's schema", group.name);
    }
    item
}

/// The download links of a feed's items, in order.
fn links(feed: &str) -> Vec<String> {
    feed.split("<item>").skip(1).filter_map(|c| c.split("<link>").nth(1)?.split("</link>").next().map(|l| l.replace("&amp;", "&"))).collect()
}

/// One group's steps against Prowlarr, recorded.
fn record_group(key: &str, schema: &Value, tracker: &str, group: &Group, host: &str, bodies: &Path) -> Value {
    let site = site_name(tracker, group.name);
    let base = format!("http://{host}:{}/", rig::MOCK_PORT);
    let name = format!("{tracker}-{}", group.name);
    let item = item_for(schema, group, &name, &base);
    let mut id: Option<u64> = None;
    let mut last_feed = String::new();
    let mut steps = Vec::new();
    for step in &group.steps {
        let seq = mock_seq();
        let started = Instant::now();
        let mut rec = match step {
            Step::Site { site: model } => {
                let mut cfg: Value = serde_json::from_str(&model.to_string().replace("{BASE}", &base)).expect("site JSON");
                cfg["host"] = json!(host);
                cfg["record"] = json!(true);
                let r = mock("PUT", &format!("/__mock/sites/{site}"), Some(&cfg.to_string()));
                assert_eq!(r.status, 200, "mock refused the site of {name}: {}", r.body);
                steps.push(json!({"step": "site"}));
                continue;
            }
            Step::Add { .. } | Step::Retry if matches!(step, Step::Retry) || id.is_none() => {
                let force = matches!(step, Step::Add { force: true });
                let path = if force { "/api/v1/indexer?forceSave=true" } else { "/api/v1/indexer" };
                let r = api(key, "POST", path, Some(&item.to_string()));
                let mut rec = json!({"step": if matches!(step, Step::Retry) { "retry" } else { "add" }, "force": force, "status": r.status});
                if r.status == 201 {
                    let v = r.json();
                    id = v["id"].as_u64();
                    rec["indexer_id"] = json!(id);
                    rec["stored"] = json!({"protocol": v["protocol"], "privacy": v["privacy"], "supportsRss": v["supportsRss"], "supportsSearch": v["supportsSearch"], "supportsRedirect": v["supportsRedirect"], "supportsPagination": v["supportsPagination"], "capabilities": v["capabilities"],
                        "fields": v["fields"].as_array().expect("fields").iter().map(|f| json!([f["name"], f.get("value").cloned().unwrap_or(Value::Null)])).collect::<Vec<_>>()});
                } else {
                    rec["errors"] = errors(&r.body);
                }
                rec
            }
            Step::Add { .. } | Step::Retry => panic!("{name}: added twice"),
            Step::Test => {
                let id = id.unwrap_or_else(|| panic!("{name}: a test before the add"));
                let stored = api(key, "GET", &format!("/api/v1/indexer/{id}"), None);
                let r = api(key, "POST", "/api/v1/indexer/test", Some(&stored.body));
                json!({"step": "test", "status": r.status, "errors": if r.status == 200 { Value::Null } else { errors(&r.body) }})
            }
            Step::Search { case, params } => {
                let id = id.unwrap_or_else(|| panic!("{name}: a search before the add"));
                let query = format!("/{id}/api?{}&extended=1&apikey={{APIKEY}}", encode(params));
                let reply = http::get(&rig::prowlarr_url(&query.replace("{APIKEY}", key)), 120).unwrap_or_else(|e| panic!("{case} on {name}: {e}"));
                let body = scrub_key(&reply.body, key);
                if reply.status == 200 {
                    last_feed.clone_from(&body);
                }
                json!({"step": "search", "case": case, "params": params.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(), "query": query,
                    "status": reply.status, "headers": kept_headers(&reply),
                    // A feed as its items (every value and the order; Prowlarr's links change
                    // with every answer); anything else as its text.
                    "items": if reply.status == 200 { json!(feed_items(&reply.body)) } else { Value::Null },
                    "body": if reply.status == 200 { Value::Null } else { json!(body) }})
            }
            Step::Caps => {
                let id = id.unwrap_or_else(|| panic!("{name}: caps before the add"));
                let reply = http::get(&rig::prowlarr_url(&format!("/{id}/api?t=caps&apikey={key}")), 30).unwrap_or_else(|e| panic!("caps of {name}: {e}"));
                json!({"step": "caps", "status": reply.status, "headers": kept_headers(&reply), "body": scrub_key(&reply.body, key)})
            }
            Step::Grab { item: n } => {
                let links = links(&last_feed);
                let link = links.get(*n).unwrap_or_else(|| panic!("{name}: no item {n} in the last feed ({} items)", links.len()));
                let url = link.replace("{APIKEY}", key);
                let path = url.split_once("://").and_then(|(_, rest)| rest.split_once('/')).map(|(_, p)| format!("/{p}")).expect("a link with a path");
                let (reply, bytes) = http::get_bytes(&rig::prowlarr_url(&path), 60).unwrap_or_else(|e| panic!("grab {n} on {name}: {e}"));
                json!({"step": "grab", "item": n, "status": reply.status, "headers": kept_headers(&reply), "body_file": keep(bodies, &bytes)})
            }
        };
        std::thread::sleep(SETTLE);
        rec["ms"] = json!(started.elapsed().as_millis() as u64);
        rec["upstream"] = json!(upstream(&mock_log(&site, seq), bodies));
        steps.push(rec);
    }
    json!({"name": group.name, "host": host, "base": base, "settings": group.settings.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(), "steps": steps})
}

pub fn run() -> bool {
    rig::ensure_contained();
    let asked: Vec<String> = std::env::args().skip(3).collect();
    let fresh = std::env::var_os("NATIVE_FRESH").is_some_and(|v| v == "1");
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/native"));
    std::fs::create_dir_all(&dir).expect("golden dir");
    for a in &asked {
        assert!(TRACKERS.iter().any(|t| t.name == a), "no tracker {a} (known: {})", TRACKERS.iter().map(|t| t.name).collect::<Vec<_>>().join(", "));
    }
    let due: Vec<&Tracker> = TRACKERS
        .iter()
        .filter(|t| asked.is_empty() || asked.iter().any(|a| a == t.name))
        .filter(|t| {
            let kept = std::fs::read_to_string(dir.join(format!("{}.json", t.name))).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok());
            let same = kept.is_some_and(|k| k["digest"] == digest(t).as_str());
            if same && !fresh {
                println!("{}: unchanged (digest), not recorded again", t.name);
            }
            fresh || !same
        })
        .collect();
    if due.is_empty() {
        return true;
    }
    for t in &due {
        let _ = std::fs::remove_dir_all(dir.join(t.name));
        std::fs::create_dir_all(dir.join(t.name)).expect("bodies dir");
    }

    let _mock = rig::start_mock();
    let data = rig::run_dir().join("prowlarr-native");
    let _ = std::fs::remove_dir_all(&data);
    let prowlarr = rig::start_prowlarr_for_cases(&data);
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let key = prowlarr.key.clone();
    let schema = api(&key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    let hosts = hosts(&due);
    let work: Vec<(&Tracker, Group, Value)> = due
        .iter()
        .flat_map(|t| {
            let item = schema.iter().find(|i| i["implementation"] == t.implementation).unwrap_or_else(|| panic!("no {} in Prowlarr's schema", t.implementation)).clone();
            (t.groups)().into_iter().map(move |g| (*t, g, item.clone()))
        })
        .collect();
    let started = Instant::now();
    let threads = rig::record_threads(work.len());
    let done: Vec<Value> = crate::corpus_search::par_map(&work, threads, |(t, g, item)| record_group(&key, item, t.name, g, &hosts[&format!("{}/{}", t.name, g.name)], &dir.join(t.name)));
    println!("{} groups in {:.0} s ({threads} at once)", done.len(), started.elapsed().as_secs_f64());
    for t in &due {
        let item = schema.iter().find(|i| i["implementation"] == t.implementation).expect("schema item");
        let groups: Vec<&Value> = work.iter().zip(&done).filter(|((wt, _, _), _)| wt.name == t.name).map(|(_, d)| d).collect();
        for g in &groups {
            let line: Vec<String> = g["steps"].as_array().expect("steps").iter().filter(|s| s["step"] != "site").map(|s| format!("{}{}={}/{}", s["step"].as_str().unwrap_or(""), s["case"].as_str().map(|c| format!(":{c}")).unwrap_or_default(), s["status"], s["upstream"].as_array().map_or(0, Vec::len))).collect();
            println!("{}/{:<12} {}", t.name, g["name"].as_str().unwrap_or(""), line.join(" "));
        }
        let doc = json!({"prowlarr": version, "tracker": t.name, "implementation": t.implementation, "digest": digest(t), "schema": item, "groups": groups});
        std::fs::write(dir.join(format!("{}.json", t.name)), serde_json::to_string_pretty(&doc).expect("json") + "\n").expect("write golden");
    }
    println!("\nProwlarr's answers are in {}", dir.display());
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every group of every tracker has its own host and its own mock site, so that groups at
    /// once never read each other's requests.
    #[test]
    fn every_group_has_its_own_host_and_site() {
        let all: Vec<&Tracker> = TRACKERS.iter().collect();
        let hosts = hosts(&all);
        let distinct: std::collections::BTreeSet<&String> = hosts.values().collect();
        assert_eq!(distinct.len(), hosts.len());
        assert!(hosts.values().all(|h| h.starts_with("127.11.")));
        let mut sites = std::collections::BTreeSet::new();
        for t in TRACKERS {
            for g in (t.groups)() {
                assert!(sites.insert(site_name(t.name, g.name)), "{}/{}: two groups of one name", t.name, g.name);
                assert!(matches!(g.steps.first(), Some(Step::Site { .. })), "{}/{}: the site comes first", t.name, g.name);
            }
        }
    }

    /// The digest covers the model: a changed answer is a new digest.
    #[test]
    fn the_digest_follows_the_model() {
        let t = &TRACKERS[0];
        assert_eq!(digest(t), digest(t));
        let other = Tracker { name: t.name, implementation: t.implementation, groups: || vec![Group { name: "x", settings: vec![], steps: vec![Step::Caps] }] };
        assert_ne!(digest(t), digest(&other));
    }
}
