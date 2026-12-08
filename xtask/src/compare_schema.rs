//! `cargo xt compare schema`: what the pinned Prowlarr pre-fills when a user adds an
//! indexer, from its indexer schema (`/api/v1/indexer/schema`), recorded as golden data for the
//! option defaults dredgr's `/definitions` offers (`tests::definition_defaults_as_prowlarr`).
//!
//! Prowlarr is given every upstream definition dredgr's corpus has (`v11`, `v12` over it) as
//! custom definitions, so its schema holds an item for each, beside its own implementations.
//! Kept per item: its implementation, name, definition (Cardigann), protocol, `priority`,
//! `redirect`, and every field's value (null included) by name ([`kept_field`]). Written to
//! `verify/golden/<prowlarr>/schema/schema.json`. Nothing leaves loopback: the run happens
//! inside the rig namespace, and Prowlarr asks no site to list its schema.

use serde_json::{Map, Value, json};

use crate::compare::api;
use crate::rig;

/// What the golden keeps of a field: its value; of a select, also what the value means. A
/// select's value is an index into Prowlarr's own list of its options (a definition's sorted by
/// value, not in the file's order), so the golden keeps `{"index": <value>, "selected": <the
/// option's name, or the names of a multi-select's>}`.
fn kept_field(f: &Value) -> Value {
    let value = f.get("value").cloned().unwrap_or(Value::Null);
    let Some(options) = f["selectOptions"].as_array().filter(|_| f["type"] == "select") else { return value };
    let name = |v: &Value| options.iter().find(|o| o["value"] == *v).map_or(Value::Null, |o| o["name"].clone());
    let selected = match &value {
        Value::Array(vs) => Value::Array(vs.iter().map(name).collect()),
        Value::Null => Value::Null,
        v => name(v),
    };
    json!({"index": value, "selected": selected})
}

/// What the golden keeps of a schema item.
fn kept(item: &Value) -> Value {
    let fields: Map<String, Value> = item["fields"]
        .as_array()
        .expect("fields")
        .iter()
        .map(|f| (f["name"].as_str().expect("field name").to_string(), kept_field(f)))
        .collect();
    json!({
        "implementation": item["implementation"], "name": item["name"], "definitionName": item["definitionName"],
        "protocol": item["protocol"], "priority": item["priority"], "redirect": item["redirect"], "fields": fields,
    })
}

pub fn run() -> bool {
    let version = rig::pin("PROWLARR_VERSION");
    let data = rig::run_dir().join("prowlarr-schema");
    let _ = std::fs::remove_dir_all(&data);
    let custom = data.join("Definitions/Custom");
    std::fs::create_dir_all(&custom).expect("custom definitions dir");
    let sources = crate::corpus::sources();
    for s in &sources {
        std::fs::write(custom.join(format!("{}.yml", s.id)), &s.text).expect("write definition");
    }
    let prowlarr = rig::start_prowlarr_for_cases(&data);
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let schema =
        api(&prowlarr.key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    let items: Vec<Value> = schema.iter().map(kept).collect();
    let cardigann = items.iter().filter(|i| i["implementation"] == "Cardigann").count();
    println!("{} schema items, {cardigann} of {} definitions", items.len(), sources.len());
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/schema"));
    std::fs::create_dir_all(&dir).expect("golden dir");
    let lines: Vec<String> = items.iter().map(|i| serde_json::to_string(i).expect("json")).collect();
    let text = format!("{{\"prowlarr\": {},\n\"items\": [\n{}\n]}}\n", json!(version), lines.join(",\n"));
    std::fs::write(dir.join("schema.json"), text).expect("write golden");
    println!("Prowlarr's schema is in {}", dir.display());
    cardigann > 0
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use dredgr_server::api::{self, Snapshot, State, System};
    use http_body_util::{BodyExt, Full};
    use hyper::body::Bytes;
    use serde_json::Value;

    use crate::rig;

    async fn definitions(catalogue: dredgr_server::catalogue::Catalogue) -> Vec<Value> {
        let system = System { catalogue: Arc::new(catalogue), ..System::default() };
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
        let req = hyper::Request::builder()
            .uri("/dredgr/v1/definitions")
            .header("host", "localhost:9696")
            .header("X-Api-Key", "k");
        let answer = api::handle(state, req.body(Full::new(Bytes::new())).expect("request")).await;
        assert_eq!(answer.status().as_u16(), 200);
        let bytes = answer.into_body().collect().await.expect("body").to_bytes();
        serde_json::from_slice::<Value>(&bytes).expect("JSON").as_array().cloned().expect("a list")
    }

    /// What dredgr offers for one of Prowlarr's fields, in the golden's form: a checkbox's
    /// default as a bool, a select's as the label of its default option (a multi-select's as the
    /// labels of its defaults, in Prowlarr's order of them), the rest as text.
    fn offered(s: &Value, theirs: &Value) -> Value {
        let label = |v: &str| {
            s["options"]
                .as_array()
                .expect("options")
                .iter()
                .find(|o| o["value"] == v)
                .map_or(Value::Null, |o| o["label"].clone())
        };
        let default = s["default"].as_str();
        match s["type"].as_str().expect("type") {
            "checkbox" => Value::Bool(default == Some("true")),
            "number" => default
                .and_then(|d| serde_json::from_str::<serde_json::Number>(d).ok())
                .map_or(Value::Null, Value::Number),
            "select" => default.map_or(Value::Null, label),
            "multi-select" => {
                let mut labels: Vec<Value> = default.map(|d| d.split(',').map(label).collect()).unwrap_or_default();
                let order = |l: &Value| theirs["selected"].as_array().and_then(|t| t.iter().position(|x| x == l));
                labels.sort_by_key(order);
                Value::Array(labels)
            }
            _ => default.map_or(Value::Null, |d| Value::String(d.into())),
        }
    }

    /// Items of Prowlarr's schema dredgr does not offer (implementation, then a definition's
    /// file name or the item's name), and why. Each must still be missing: one built is compared
    /// from then on, and leaves this list.
    const NOT_OFFERED: &[(&str, &str, &str)] = &[(
        "Cardigann",
        "hqmusic",
        "its search query has an `if` without `else`: refused at load (EXPLAINED `if-without-else`)",
    )];

    /// The info variants: dredgr's `/definitions` gives their type and no text; its GUI words each
    /// for dredgr (`gui/screens/indexer-form.js`), where Prowlarr's text names Prowlarr
    /// (EXPLAINED `definition-info-variants`).
    const INFO_VARIANTS: &[&str] = &["info_cookie", "info_flaresolverr", "info_useragent", "info_category_8000"];

    /// The defaults dredgr's `/definitions` offers are what Prowlarr pre-fills when a user adds
    /// an indexer: for every upstream definition and native tracker, the query and grab
    /// limits and their unit (`baseSettings`; 150 an hour for PassThePopcorn, BroadcasTheNet and
    /// FileList, none otherwise), and every setting's default. Prowlarr's Generic Newznab and
    /// Torznab items (presets, not definitions) pre-fill no limit.
    #[tokio::test]
    async fn definition_defaults_as_prowlarr() {
        let version = rig::pin("PROWLARR_VERSION");
        let path = rig::root().join(format!("verify/golden/prowlarr-{version}/schema/schema.json"));
        let golden: Value = serde_json::from_str(
            &std::fs::read_to_string(&path)
                .unwrap_or_else(|_| panic!("{} is missing: run `cargo xt compare schema`", path.display())),
        )
        .expect("json");
        let base = rig::root().join("vendor/indexers/definitions");
        let ours =
            definitions(dredgr_server::catalogue::Catalogue::new(vec![base.join("v12"), base.join("v11")])).await;
        let mut wrong: Vec<String> = Vec::new();
        let (mut items, mut settings) = (0, 0);
        for item in golden["items"].as_array().expect("items") {
            let f = &item["fields"];
            let implementation = item["implementation"].as_str().expect("implementation");
            let unit = match f["baseSettings.limitsUnit"]["index"].as_u64() {
                Some(0) => "day",
                Some(1) => "hour",
                u => panic!("{implementation}: limitsUnit {u:?}"),
            };
            let def = match implementation {
                "Cardigann" => ours.iter().find(|d| d["kind"] == "definition" && d["id"] == item["definitionName"]),
                "Newznab" | "Torznab" => {
                    assert_eq!(
                        (&f["baseSettings.queryLimit"], &f["baseSettings.grabLimit"], unit),
                        (&Value::Null, &Value::Null, "day"),
                        "{}",
                        item["name"]
                    );
                    continue;
                }
                _ => {
                    let of: Vec<&dredgr_native::Spec> = dredgr_native::TRACKERS
                        .iter()
                        .copied()
                        .filter(|s| s.implementation == implementation)
                        .collect();
                    // By name where one implementation serves several sites (SpeedApp's); the
                    // only one otherwise, whatever dredgr names it (RevolutionTT's).
                    let spec =
                        of.iter().find(|s| item["name"] == s.name).or_else(|| of.first().filter(|_| of.len() == 1));
                    spec.and_then(|s| ours.iter().find(|d| d["kind"] == "native" && d["id"] == s.id))
                }
            };
            // Every add starts at priority 25 and, but for Newznab's, without redirect: dredgr's
            // add defaults too (`IndexerInput`).
            assert_eq!(
                (&item["priority"], &item["redirect"]),
                (&Value::from(25), &Value::Bool(false)),
                "{}",
                item["name"]
            );
            let key = if implementation == "Cardigann" { &item["definitionName"] } else { &item["name"] };
            let missing = NOT_OFFERED.iter().any(|(i, n, _)| implementation == *i && key == *n);
            match def {
                None if missing => continue,
                None => wrong.push(format!("{implementation} {}: not offered", item["name"])),
                Some(d) if missing => wrong.push(format!("{}: offered now; take it out of NOT_OFFERED", d["id"])),
                Some(_) => {}
            }
            let Some(def) = def else { continue };
            items += 1;
            let id = def["id"].as_str().expect("id");
            let limits = (&def["queryLimit"], &def["grabLimit"], def["limitsUnit"].as_str().expect("limitsUnit"));
            if limits != (&f["baseSettings.queryLimit"], &f["baseSettings.grabLimit"], unit) {
                wrong.push(format!(
                    "{id}: limits {limits:?}, Prowlarr's {} {} {unit}",
                    f["baseSettings.queryLimit"], f["baseSettings.grabLimit"]
                ));
            }
            for s in def["settings"].as_array().expect("settings") {
                let name = s["name"].as_str().expect("name");
                let Some((_, theirs)) =
                    f.as_object().expect("fields").iter().find(|(n, _)| n.eq_ignore_ascii_case(name))
                else {
                    wrong.push(format!("{id}: {name} is not a field of Prowlarr's"));
                    continue;
                };
                settings += 1;
                let ty = s["type"].as_str().expect("type");
                let want = match theirs {
                    Value::Object(_) => theirs["selected"].clone(),
                    // An empty text is no text (native trackers' credentials; nekobt's
                    // `default: ""`, null in Prowlarr's schema).
                    Value::String(t) if t.is_empty() && matches!(ty, "text" | "password") => Value::Null,
                    _ if INFO_VARIANTS.contains(&ty) => {
                        assert!(theirs.as_str().is_some_and(|t| !t.is_empty()), "{id}: {name}: {theirs}");
                        Value::Null
                    }
                    t => t.clone(),
                };
                let got = match offered(s, theirs) {
                    Value::String(t) if t.is_empty() && matches!(ty, "text" | "password") => Value::Null,
                    v => v,
                };
                if got != want {
                    wrong.push(format!("{id}: {name} ({ty}): {got}, Prowlarr's {want}"));
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "{} differences ({items} definitions, {settings} settings):\n{}",
            wrong.len(),
            wrong.join("\n")
        );
        assert!(items > 600 && settings > 3000, "{items} definitions, {settings} settings");
    }
}
