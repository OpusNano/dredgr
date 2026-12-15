//! LazyLibrarian's provider API (`GET /api?cmd=…&apikey=…`), as the planner reads and writes it:
//! its Newznab and Torznab providers become entries of the planner's shape (`id`, `name`,
//! `implementation`, `enabled`, the fields `baseUrl` and `apiKey` and the values LazyLibrarian
//! takes by their own names), and the planner's adds, updates and deletes become its commands.
//!
//! LazyLibrarian's quirks (its `api.py`, and the recording `verify/golden/<prowlarr>/sync/syncbooks.json`):
//! every answer is a `200` whose JSON says `Success`, with `Data` or an `Error` and its `Message`;
//! providers have no id (their slots are renumbered when one is deleted), so `changeProvider` and
//! `delProvider` find one by its display name within `providertype`, `altername` renaming it;
//! `delProvider` only empties the provider's host, and an empty slot is listed at the end of each
//! kind; `listProviders` gives every value as a string; an add or change reads the provider's
//! categories from its caps (`t=caps`) and stamps `UPDATED` with the day only when that worked.

use serde_json::{Value, json};

use super::Op;

pub const SYNCED: &str = "any version";

/// The values written besides name, host, key and `enabled`, by LazyLibrarian's names; the seed
/// ones only for Torznab (`SEED_RATIO` a decimal, `SEED_DURATION` in minutes).
const VALUES: [&str; 4] = ["dlpriority", "seeders", "seed_ratio", "seed_duration"];

/// The planner's indexer schema for LazyLibrarian: an entry of each kind with exactly the fields
/// dredgr writes.
pub fn template() -> Vec<Value> {
    [("Newznab", 1), ("Torznab", VALUES.len())]
        .map(|(implementation, values)| {
            let names = ["baseUrl", "apiKey"].iter().chain(&VALUES[..values]);
            json!({ "implementation": implementation, "fields": names.map(|n| json!({ "name": n })).collect::<Vec<_>>() })
        })
        .into()
}

/// The planner's entries for `listProviders`' `Data`, empty slots left out. An entry's id is the
/// indexer id its host names when the host is under `dredgr_url` (`{dredgr_url}/{id}/api`), which
/// outlives LazyLibrarian's renumbering; any other provider gets an id above every indexer's.
/// `capsRead` says whether LazyLibrarian could read the provider's caps.
pub fn entries(data: &Value, dredgr_url: &str) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    for (list, implementation) in [("newznab", "Newznab"), ("torznab", "Torznab")] {
        let Some(providers) = data.get(list).and_then(Value::as_array) else {
            return Err(format!("LazyLibrarian's provider list has no {list}"));
        };
        for p in providers {
            let text = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or_default();
            // As the planner writes them: the ratio a decimal, the others whole numbers.
            let number = |k: &str| match text(&k.to_ascii_uppercase()) {
                ratio if k == "seed_ratio" => json!(ratio.parse::<f64>().unwrap_or_default()),
                whole => json!(whole.parse::<i64>().unwrap_or_default()),
            };
            let host = text("HOST");
            if host.is_empty() {
                continue;
            }
            let id = host
                .strip_prefix(dredgr_url.trim_end_matches('/'))
                .and_then(|rest| rest.strip_prefix('/'))
                .map(|rest| rest.trim_end_matches('/'))
                .and_then(|rest| rest.strip_suffix("/api").unwrap_or(rest).parse::<u32>().ok())
                .map_or(u64::from(u32::MAX) + 1 + out.len() as u64, u64::from);
            let mut fields =
                vec![json!({ "name": "baseUrl", "value": host }), json!({ "name": "apiKey", "value": text("API") })];
            let values = if implementation == "Torznab" { VALUES.len() } else { 1 };
            fields.extend(VALUES[..values].iter().map(|k| json!({ "name": k, "value": number(k) })));
            out.push(json!({
                "id": id,
                "name": text("DISPNAME"),
                "implementation": implementation,
                "enabled": !matches!(text("ENABLED"), "" | "0" | "False"),
                "capsRead": !text("UPDATED").is_empty(),
                "fields": fields,
            }));
        }
    }
    Ok(out)
}

/// The query of LazyLibrarian's command for `op` (without the key), or None for a change or
/// delete of an entry not in `listed`.
pub fn command(op: &Op, listed: &[Value]) -> Option<String> {
    let mut q = String::new();
    let mut push = |k: &str, v: &str| {
        q.push_str(if q.is_empty() { "" } else { "&" });
        q.push_str(k);
        q.push('=');
        q.push_str(&dredgr_engine::filter::url_encode(v));
    };
    let text = |e: &Value, k: &str| e.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    let find = |id: &u64| listed.iter().find(|e| e.get("id").and_then(Value::as_u64) == Some(*id));
    let (entry, cmd, now) = match op {
        Op::Add { entry, .. } => (entry, "addProvider", None),
        Op::Update { id, entry, .. } => (entry, "changeProvider", Some(find(id)?)),
        Op::Delete { id, .. } => {
            let now = find(id)?;
            push("cmd", "delProvider");
            push("name", &text(now, "name"));
            push("providertype", &text(now, "implementation").to_ascii_lowercase());
            return Some(q);
        }
    };
    push("cmd", cmd);
    push("name", &text(now.unwrap_or(entry), "name"));
    push("providertype", &text(entry, "implementation").to_ascii_lowercase());
    if now.is_some() {
        push("altername", &text(entry, "name"));
    }
    let field = |n: &str| super::field(entry, n).cloned().unwrap_or(Value::Null);
    push("host", field("baseUrl").as_str().unwrap_or_default());
    push("prov_apikey", field("apiKey").as_str().unwrap_or_default());
    push("enabled", if entry.get("enabled") == Some(&Value::Bool(true)) { "true" } else { "false" });
    for k in VALUES.into_iter().filter(|k| super::field(entry, k).is_some()) {
        push(k, &field(k).as_f64().unwrap_or_default().to_string());
    }
    Some(q)
}
