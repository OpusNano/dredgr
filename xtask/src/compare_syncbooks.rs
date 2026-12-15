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

/// Prowlarr's recorded sync to Mylar (the golden of [`run`]) replayed through dredgr's planner as
/// `compare sync`'s is (`compare_sync::replay`): Mylar's provider lists become the planner's entries
/// (`sync::mylar::entries`) and Prowlarr's commands the writes they stand for, the provider found by
/// the name Prowlarr gives it where dredgr gives its id (declared, EXPLAINED.toml).
#[cfg(test)]
mod replay {
    use dredgr_server::sync::{AppKind, Level, Profile, mylar};
    use serde_json::{Value, json};

    use crate::compare_sync::replay::{golden, steps};

    /// The write a command of Prowlarr's to Mylar stands for, its provider found by name in
    /// `listed`.
    fn write(r: &Value, listed: &[Value]) -> Option<Value> {
        if r["app"] != "mylar" {
            return None;
        }
        let q = dredgr_server::api::params(r["path"].as_str()?.strip_prefix("/api?"));
        let name = q.get("altername").or(q.get("name"))?;
        let id = || {
            let n = q["name"].to_lowercase();
            listed.iter().find(|e| e["name"].as_str().is_some_and(|e| e.to_lowercase() == n)).expect("provider")["id"]
                .clone()
        };
        let kind = if q["providertype"] == "torznab" { "Torznab" } else { "Newznab" };
        let cats: Vec<u32> =
            q.get("categories").map_or(vec![], |c| c.split(',').filter_map(|c| c.parse().ok()).collect());
        let entry = json!({ "name": name, "implementation": kind, "enabled": q.get("enabled").is_some_and(|e| e == "true"),
            "fields": [{ "name": "baseUrl", "value": q.get("host") }, { "name": "apiKey", "value": q.get("prov_apikey") }, { "name": "categories", "value": cats }] });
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
        Some(json!({ "app": "mylar", "method": method, "path": path, "request": request }))
    }

    #[test]
    fn prowlarrs_sync_to_mylar_plans_the_same_writes() {
        let mut golden = golden("syncbooks.json", "syncbooks");
        let mut listed: Vec<Value> = Vec::new();
        for step in golden["steps"].as_array_mut().expect("steps") {
            let before = listed.clone();
            if step["mylar"].is_object() {
                listed = mylar::entries(&step["mylar"]["data"]).expect("providers");
                step["mylar"] = json!(listed);
            }
            let sent =
                step["sent_to_apps"].as_array().expect("sent").iter().filter_map(|r| write(r, &before)).collect();
            step["sent_to_apps"] = Value::Array(sent);
        }
        let added = |ix: &mut dredgr_server::sync::Indexer| ix.enabled = ix.name != "syncoff";
        let (compared, targets) =
            steps(&golden, ["mylar"], [mylar::template()], &[1, 2], added, |label, w| match label {
                "indexers added, no apps yet" => (3..=7).for_each(|id| w.add(id)),
                "apps added (full sync)" => w.apps[0] = Some(w.app(AppKind::Mylar)),
                "indexer 3 renamed, priority 5" => (w.ix(3).name, w.ix(3).priority) = ("syncbooks renamed".into(), 5),
                "indexer 4 disabled" => w.disable(4),
                "indexer 4 enabled again" => w.enable(4),
                "sync profile on indexer 7 (interactive only, 7 seeders)" => {
                    w.ix(7).profile = Profile { rss: false, automatic: false, interactive: true, minimum_seeders: 7 }
                }
                "indexer 3's seed settings changed" => (w.ix(3).seed_ratio, w.ix(3).seed_time) = (Some(1.0), Some(30)),
                "indexer 7 deleted" => w.indexers.retain(|i| i.id != 7),
                "apps tagged" => w.apps[0].as_mut().expect("mylar").tags = vec![1],
                "apps tagged: indexer 3 given their tag, a full sync" => w.ix(3).tags = vec![1],
                "apps set to add and remove only, their tags removed" => {
                    let a = w.apps[0].as_mut().expect("mylar");
                    (a.level, a.tags) = (Level::AddOnly, vec![]);
                }
                "add and remove only: indexer 4 renamed" => w.ix(4).name = "syncbooksnzb renamed".into(),
                "add and remove only: indexer 8 added" => w.add(8),
                "apps back to full sync" => w.apps[0].as_mut().expect("mylar").level = Level::Full,
                "indexer 3 renamed to a name with a comma" => w.ix(3).name = "syncbooks, renamed".into(),
                "the user's own providers in mylar and lazylibrarian"
                | "a full sync with nothing changed"
                | "the app test"
                | "the applications Prowlarr holds" => {}
                other => panic!("a step this replay does not know: {other} (re-recorded? model it here)"),
            });
        assert!(
            compared >= 7,
            "{compared} writes compared: every add and change of the golden but the two renames of the user's provider, whose name dredgr keeps"
        );
        assert!(targets >= 16, "{targets} steps' targets compared");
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
