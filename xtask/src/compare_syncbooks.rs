//! `cargo xt compare syncbooks`: what the pinned Prowlarr's application sync writes into the
//! pinned Mylar and LazyLibrarian, recorded as `cargo xt compare sync` records it for the *arr apps
//! (`compare_sync::record`, from the scenario stored in the golden).
//!
//! Both apps' APIs (`GET /api?cmd=…&apikey=…`) list, add, change and delete Newznab and Torznab
//! providers; after each step the golden keeps each app's `listProviders` answer. The sites' caps cover
//! books, audiobooks, magazines and comics, Usenet with the same, and TV only; the steps are
//! `syncmore`'s done to both apps, a provider the user made in each, and last a rename to a name with ", " in it
//! (Mylar stores providers joined with ", ").

use crate::rig;

pub fn run() -> bool {
    crate::compare_sync::record("syncbooks", "sync/syncbooks.json", rig::Range::SyncBooks)
}

/// Prowlarr's recorded sync to Mylar and LazyLibrarian (the golden of [`run`]) replayed through
/// dredgr's planner as `compare sync`'s is (`compare_sync::replay`): the apps' provider lists become
/// the planner's entries (`sync::mylar::entries`, `sync::lazylibrarian::entries`) and Prowlarr's
/// commands the writes they stand for, the provider found by the name Prowlarr gives it (Mylar's
/// lowered); dredgr gives Mylar the id (declared, EXPLAINED.toml).
#[cfg(test)]
mod replay {
    use dredgr_server::sync::{AppKind, Level, Profile, lazylibrarian, mylar};
    use serde_json::{Value, json};

    use crate::compare_sync::replay::{golden, steps};

    const APPS: [&str; 2] = ["mylar", "lazylibrarian"];

    /// The write a command of Prowlarr's to an app stands for, its provider found by name in
    /// `listed`.
    fn write(r: &Value, listed: &[Value]) -> Option<Value> {
        let app = r["app"].as_str()?;
        let q = dredgr_server::api::params(r["path"].as_str()?.strip_prefix("/api?"));
        let name = q.get("altername").or(q.get("name"))?;
        let mylar = app == "mylar";
        let id = || {
            let same = |e: &str| if mylar { e.to_lowercase() == q["name"].to_lowercase() } else { e == q["name"] };
            listed.iter().find(|e| e["name"].as_str().is_some_and(same)).expect("provider")["id"].clone()
        };
        let torznab = q["providertype"] == "torznab";
        let number = |k: &str| {
            q.get(k).map(|v| {
                if k == "seed_ratio" { json!(v.parse::<f64>().expect(k)) } else { json!(v.parse::<i64>().expect(k)) }
            })
        };
        let mut fields = vec![
            json!({ "name": "baseUrl", "value": q.get("host") }),
            json!({ "name": "apiKey", "value": q.get("prov_apikey") }),
        ];
        if mylar {
            let cats: Vec<u32> =
                q.get("categories").map_or(vec![], |c| c.split(',').filter_map(|c| c.parse().ok()).collect());
            fields.push(json!({ "name": "categories", "value": cats }));
        } else {
            let values = ["dlpriority", "seeders", "seed_ratio", "seed_duration"];
            for k in &values[..if torznab { 4 } else { 1 }] {
                fields.push(json!({ "name": k, "value": number(k) }));
            }
        }
        let entry = json!({ "name": name, "implementation": if torznab { "Torznab" } else { "Newznab" },
            "enabled": q.get("enabled").is_some_and(|e| e == "true"), "fields": fields });
        let (method, path, request) = match q["cmd"].as_str() {
            "addProvider" => ("POST", "/indexer".to_string(), entry),
            "changeProvider" => {
                let mut entry = entry;
                entry["id"] = id();
                ("PUT", format!("/indexer/{}", entry["id"]), entry)
            }
            "delProvider" => ("DELETE", format!("/indexer/{}", id()), Value::Null),
            _ => return None,
        };
        Some(json!({ "app": app, "method": method, "path": path, "request": request }))
    }

    #[test]
    fn prowlarrs_sync_to_mylar_and_lazylibrarian_plans_the_same_writes() {
        let mut golden = golden("syncbooks.json", "syncbooks");
        let url = golden["prowlarr_url"].as_str().expect("prowlarr_url").to_string();
        let mut listed: [Vec<Value>; 2] = [vec![], vec![]];
        for step in golden["steps"].as_array_mut().expect("steps") {
            let before = listed.clone();
            if step["mylar"].is_object() {
                listed[0] = mylar::entries(&step["mylar"]["data"]).expect("providers");
                step["mylar"] = json!(listed[0]);
            }
            if step["lazylibrarian"].is_object() {
                listed[1] = lazylibrarian::entries(&step["lazylibrarian"], &url).expect("providers");
                step["lazylibrarian"] = json!(listed[1]);
            }
            let sent = step["sent_to_apps"]
                .as_array()
                .expect("sent")
                .iter()
                .filter_map(|r| write(r, &before[APPS.iter().position(|a| r["app"] == *a)?]))
                .collect();
            step["sent_to_apps"] = Value::Array(sent);
        }
        // As the scenario adds them (the golden's `scenario`): indexer 3 at priority 10 with its own seed values.
        let added = |ix: &mut dredgr_server::sync::Indexer| {
            ix.enabled = ix.name != "syncoff";
            if ix.id == 3 {
                (ix.priority, ix.minimum_seeders, ix.seed_ratio, ix.seed_time) = (10, Some(4), Some(3.0), Some(45));
                ix.pack_seed_time = Some(75);
            }
        };
        let schemas = [mylar::template(), lazylibrarian::template()];
        let (compared, targets) = steps(&golden, APPS, schemas, &[1, 2], added, |label, w| match label {
            "indexers added, no apps yet" => (3..=7).for_each(|id| w.add(id)),
            "apps added (full sync)" => {
                w.apps = [Some(w.app(AppKind::Mylar)), Some(w.app(AppKind::LazyLibrarian))];
            }
            "indexer 3 renamed, priority 5" => (w.ix(3).name, w.ix(3).priority) = ("syncbooks renamed".into(), 5),
            "indexer 4 disabled" => w.disable(4),
            "indexer 4 enabled again" => w.enable(4),
            "sync profile on indexer 7 (interactive only, 7 seeders)" => {
                w.ix(7).profile = Profile { rss: false, automatic: false, interactive: true, minimum_seeders: 7 }
            }
            "indexer 3's seed settings changed" => {
                let i = w.ix(3);
                (i.seed_ratio, i.seed_time, i.pack_seed_time, i.minimum_seeders) = (Some(1.0), None, Some(30), None);
            }
            "indexer 7 deleted" => w.indexers.retain(|i| i.id != 7),
            "apps tagged" => w.apps.iter_mut().flatten().for_each(|a| a.tags = vec![1]),
            "apps tagged: indexer 3 given their tag, a full sync" => w.ix(3).tags = vec![1],
            "apps set to add and remove only, their tags removed" => {
                w.apps.iter_mut().flatten().for_each(|a| (a.level, a.tags) = (Level::AddOnly, vec![]));
            }
            "add and remove only: indexer 4 renamed" => w.ix(4).name = "syncbooksnzb renamed".into(),
            "add and remove only: indexer 8 added" => w.add(8),
            "apps back to full sync" => w.apps.iter_mut().flatten().for_each(|a| a.level = Level::Full),
            "indexer 3 renamed to a name with a comma" => w.ix(3).name = "syncbooks, renamed".into(),
            "the user's own providers in mylar and lazylibrarian"
            | "a full sync with nothing changed"
            | "the app test"
            | "the applications Prowlarr holds" => {}
            other => panic!("a step this replay does not know: {other} (re-recorded? model it here)"),
        });
        assert!(
            compared >= 19,
            "{compared} writes compared: every add and change of the golden that changes something, but the two renames of the user's provider in Mylar, whose name dredgr keeps"
        );
        assert!(targets >= 32, "{targets} steps' targets compared");
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    #[test]
    fn the_golden_is_scrubbed_and_complete() {
        let golden = crate::compare_sync::replay::golden("syncbooks.json", "syncbooks");
        // LazyLibrarian's version is the 40-digit commit it is pinned at.
        let text = golden.to_string().replace(golden["lazylibrarian"].as_str().expect("version"), "");
        let hex_run = text.as_bytes().split(|b| !b.is_ascii_hexdigit()).map(<[u8]>::len).max().unwrap_or(0);
        assert!(hex_run < 32, "a {hex_run}-digit hex run in the golden: an API key left in?");
        assert!(text.contains("prov_apikey={PROWLARR_KEY}"));
        let steps = golden["steps"].as_array().expect("steps");
        assert!(steps.len() >= 15, "{} steps", steps.len());
        assert!(steps[0]["mylar"]["success"] == true, "Mylar's providers in the first step: {}", steps[0]["mylar"]);
        assert!(steps[0]["lazylibrarian"]["torznab"].is_array(), "LazyLibrarian's: {}", steps[0]["lazylibrarian"]);
        let mappings = golden["mappings"].as_array().expect("mappings");
        for (id, app) in [(1, "mylar"), (2, "lazylibrarian")] {
            assert!(text.contains(&format!("apikey={{{}_KEY}}", app.to_uppercase())), "{app}'s key");
            let sent: Vec<&Value> = steps
                .iter()
                .flat_map(|s| s["sent_to_apps"].as_array().into_iter().flatten())
                .filter(|r| r["app"] == app)
                .collect();
            for cmd in ["addProvider", "changeProvider", "delProvider"] {
                let to = |r: &&&Value| r["path"].as_str().is_some_and(|p| p.contains(&format!("cmd={cmd}")));
                assert!(sent.iter().filter(to).all(|r| r["answer"].is_object()), "{app}: an answer to {cmd} not kept");
                assert!(sent.iter().any(|r| to(&r)), "no {cmd} to {app}");
            }
            assert!(mappings.iter().any(|m| m["appId"] == id), "no mapping of {app}'s: {mappings:?}");
        }
    }
}
