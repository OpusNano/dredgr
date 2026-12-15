//! Mylar's provider API (`GET /api?cmd=…&apikey=…`), as the planner reads and writes it: Mylar's
//! Newznab and Torznab providers become entries of the planner's shape (`id`, `name`,
//! `implementation`, `enabled`, and the fields `baseUrl`, `apiKey` and `categories`), and the
//! planner's adds, updates and deletes become Mylar's commands.
//!
//! Mylar's quirks (its 0.8.3 `api.py`, and the recording `verify/golden/<prowlarr>/sync/syncbooks.json`):
//! every answer is a `200` whose JSON says `success`, with `data` or an `error` and its `message`;
//! `addProvider` enables the provider whatever `enabled` says, and refuses a Torznab provider without
//! `categories`; `delProvider` and `changeProvider` by name compare the given name lowered with the
//! stored one, so they miss names with capitals: dredgr names the provider by `prov_id`; Mylar
//! stores its providers joined with ", " and splits them again on ", " when it starts, so no value
//! may hold one ([`listable`]); `listProviders` gives each provider's `id` from Mylar 0.5.9.

use serde_json::{Value, json};

use super::Op;

pub const SYNCED: &str = "0.5.9 and later";

/// `name` with the spaces after each comma left out, so that Mylar keeps it whole.
pub fn listable(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut after_comma = false;
    for c in name.chars() {
        if !(after_comma && c == ' ') {
            out.push(c);
        }
        after_comma = c == ',' || (after_comma && c == ' ');
    }
    out
}

/// The planner's indexer schema for Mylar: an entry of each kind with exactly Mylar's fields.
pub fn template() -> Vec<Value> {
    ["Newznab", "Torznab"]
        .map(|implementation| {
            let fields: Vec<Value> = ["baseUrl", "apiKey", "categories"].map(|n| json!({ "name": n })).into();
            json!({ "implementation": implementation, "fields": fields })
        })
        .into()
}

/// The planner's entries for `listProviders`' `data`. Err when a provider has no `id`: a Mylar
/// before 0.5.9.
pub fn entries(data: &Value) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    for (list, implementation) in [("newznabs", "Newznab"), ("torznabs", "Torznab")] {
        let Some(providers) = data.get(list).and_then(Value::as_array) else {
            return Err(format!("Mylar's provider list has no {list}"));
        };
        for p in providers {
            let Some(id) = p.get("id").and_then(Value::as_u64) else {
                return Err(format!("Mylar is too old: dredgr syncs Mylar {SYNCED}"));
            };
            let text = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or_default();
            // A Torznab provider's categories are listed as stored, joined with "#".
            let categories: Vec<u32> =
                text("categories").split([',', '#']).filter_map(|c| c.trim().parse().ok()).collect();
            out.push(json!({
                "id": id,
                "name": text("name"),
                "implementation": implementation,
                "enabled": p.get("enabled") == Some(&Value::Bool(true)),
                "fields": [
                    { "name": "baseUrl", "value": text("host") },
                    { "name": "apiKey", "value": text("apikey") },
                    { "name": "categories", "value": categories },
                ],
            }));
        }
    }
    Ok(out)
}

/// The query of Mylar's command for `op` (without the key), or None for a delete of an entry not
/// in `listed`.
pub fn command(op: &Op, listed: &[Value]) -> Option<String> {
    let mut q = String::new();
    let mut push = |k: &str, v: &str| {
        q.push_str(if q.is_empty() { "" } else { "&" });
        q.push_str(k);
        q.push('=');
        q.push_str(&dredgr_engine::filter::url_encode(v));
    };
    let kind = |e: &Value| e.get("implementation").and_then(Value::as_str).unwrap_or_default().to_ascii_lowercase();
    let entry = match op {
        Op::Add { entry, .. } => {
            push("cmd", "addProvider");
            entry
        }
        Op::Update { id, entry, .. } => {
            push("cmd", "changeProvider");
            push("prov_id", &id.to_string());
            entry
        }
        Op::Delete { id, .. } => {
            let listed = listed.iter().find(|e| e.get("id").and_then(Value::as_u64) == Some(*id))?;
            push("cmd", "delProvider");
            push("prov_id", &id.to_string());
            push("providertype", &kind(listed));
            return Some(q);
        }
    };
    let field = |n: &str| super::field(entry, n);
    let categories: Vec<String> = field("categories")
        .and_then(Value::as_array)
        .map(|c| c.iter().filter_map(Value::as_u64).map(|c| c.to_string()).collect())
        .unwrap_or_default();
    push("providertype", &kind(entry));
    push("name", entry.get("name").and_then(Value::as_str).unwrap_or_default());
    push("host", field("baseUrl").and_then(Value::as_str).unwrap_or_default());
    push("prov_apikey", field("apiKey").and_then(Value::as_str).unwrap_or_default());
    push("enabled", if entry.get("enabled") == Some(&Value::Bool(true)) { "true" } else { "false" });
    push("categories", &categories.join(","));
    Some(q)
}

/// The id of the provider an `addProvider` answer's `data` says it made (`… [prov_id: 3]`).
pub fn added(data: &Value) -> Option<u64> {
    let (_, after) = data.as_str()?.rsplit_once("[prov_id:")?;
    after.split(']').next()?.trim().parse().ok()
}
