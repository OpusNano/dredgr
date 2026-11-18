//! `cargo xt arr syncmore` (AR-a3, D-264): dredgr's app sync against the real Lidarr and
//! Whisparr of the rig, step by step as Prowlarr's was recorded (`cargo xt compare syncmore`,
//! AR-a1, D-262), as `cargo xt arr sync` does for Sonarr and Radarr (its driver,
//! `arr_sync::Run`, and its declared differences).
//!
//! The same mock sites, indexers (same ids, seed settings, priority, one disabled), user entries
//! and steps as `compare_syncmore::run`, with dredgr (`DREDGR_BIN`, the debug server for this
//! check) on Prowlarr's address, driven through its own API and reaching each app through the
//! same logging proxy. After each step settles, each app's entries must equal those Prowlarr's
//! golden holds after that step, but for what `verify/EXPLAINED.toml` declares: names (P1), and
//! an app's tags applying when they are set. In this recording Prowlarr's tag step is followed by
//! one that gives indexer 3 the tag with a full sync, so the tag step is compared with that
//! step's entries without indexer 3's (dredgr deletes every entry of an indexer without the
//! app's tags at once; indexer 3's is added again, under dredgr's name, at the next step).
//! Twice each app tests all its entries: every entry dredgr wrote must pass the app's own test.
//! A record of the run goes to `.rig/run/arr-syncmore.json`; nothing is written to `verify/` or
//! `bench/`. Loopback only, inside the rig namespace.

use std::sync::Arc;

use serde_json::json;

use crate::arr::{self, api};
use crate::arr_sync::{KEY, Run, app_entry_for, edit_app, edit_indexer, feed_of, full_sync, golden, must, start_dredgr};
use crate::baseline::set_site;
use crate::compare_sync::{Log, PROWLARR_URL, Proxy, SITE_KEY, user_entry};
use crate::compare_syncmore::{APPS, implementation, mock_site, ports, site_url, sites};
use crate::rig;

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let golden = golden("syncmore.json", "syncmore");
    let cardigann = arr::sites();
    for s in &cardigann {
        set_site(&s.name, json!({"kind": s.kind, "total": 100}));
    }
    let generic = sites();
    for g in &generic {
        set_site(g.name, mock_site(g));
    }
    let (sut, dir) = start_dredgr("arrsyncmore");

    let log: Log = Arc::default();
    let apps = APPS.map(|name| {
        let (proxy, port) = ports(name);
        Proxy::start(name, proxy, port, Arc::clone(&log));
        rig::start_arr(name, &dir.join(name), true)
    });
    eprintln!("{}", apps.iter().map(|a| format!("{} {}", a.name, a.version)).collect::<Vec<_>>().join(" and ") + " are up");
    let mut run = Run::new(apps, log, &golden);
    let [first, second] = APPS;

    for s in &cardigann {
        let a = must("POST", "/indexers?forceSave=true", Some(json!({"name": s.name, "kind": "definition", "definition": format!("dredgrbench{}", s.kind), "baseUrl": s.url})), 201);
        assert_eq!(a["id"].as_u64(), Some(s.id), "dredgr's id for {}", s.name);
    }
    // The generic sites, in `sites` order, with Prowlarr's ids (3 on), set as
    // `compare_syncmore::run` set them in Prowlarr.
    let add_generic = |n: usize| {
        let g = &generic[n];
        let (kind, key) = if g.implementation == "Newznab" { ("newznab", Some(SITE_KEY)) } else { ("torznab", None) };
        let mut input = json!({"name": g.name, "kind": kind, "baseUrl": site_url(n, g.name), "generic": {"apiPath": "/api", "apiKey": key}});
        match g.name {
            "syncmusic" => {
                input["priority"] = json!(10);
                input["torrent"] = json!({"seedRatio": 2.5, "seedTimeMinutes": 60, "packSeedTimeMinutes": 120, "minimumSeeders": 3});
            }
            "syncxxx" => input["torrent"] = json!({"seedRatio": 1.5, "seedTimeMinutes": 30, "packSeedTimeMinutes": 90, "minimumSeeders": 2}),
            "syncoff" => input["enable"] = json!(false),
            _ => {}
        }
        let a = must("POST", "/indexers?forceSave=true", Some(input), 201);
        assert_eq!(a["id"].as_u64(), Some(n as u64 + 3), "dredgr's id for {}", g.name);
    };
    run.step("indexers added, no apps yet", None, &[], |_| (0..6).for_each(add_generic));
    run.step(&format!("the user's own entries in {first}"), None, &[], |run| {
        let entries = [("Mine (Prowlarr)", format!("{PROWLARR_URL}/7/"), KEY.to_string(), vec![3000, 3010]), ("Direct", site_url(4, "syncall"), String::new(), vec![3000])];
        for (name, url, key, cats) in entries {
            let (_, status) = user_entry(run.app(0), name, &url, &key, &cats);
            assert!(status < 300, "{first} refused the user's entry {name}: {status}");
        }
        // Adopted: dredgr keeps the user's name (P1).
        run.kept[0].push((format!("{PROWLARR_URL}/7/"), "Mine (Prowlarr)".into()));
    });
    for (n, name) in APPS.iter().enumerate() {
        let key = run.app(n).key.clone();
        let input = json!({"name": implementation(name), "kind": name, "syncLevel": "fullSync", "baseUrl": format!("http://127.0.0.1:{}", ports(name).0), "apiKey": key, "dredgrUrl": PROWLARR_URL});
        run.step(&format!("{name} added (full sync)"), None, &[], |_| {
            let a = must("POST", "/apps", Some(input), 201);
            assert_eq!(a["id"].as_u64(), Some(n as u64 + 1), "{name}: {a}");
        });
    }
    run.test_all(&format!("{second} added (full sync)"));
    run.step("indexer 3 renamed, priority 5", None, &[], |_| {
        edit_indexer(3, |i| {
            i["name"] = json!("syncmusic renamed");
            i["priority"] = json!(5);
        })
    });
    run.step("indexer 4 disabled", None, &[], |_| edit_indexer(4, |i| i["enable"] = json!(false)));
    run.step("indexer 4 enabled again", None, &[], |_| edit_indexer(4, |i| i["enable"] = json!(true)));
    run.step("sync profile on indexer 7 (interactive only, 7 seeders)", None, &[], |_| {
        let p = must("POST", "/syncprofiles", Some(json!({"name": "Interactive", "enableRss": false, "enableAutomaticSearch": false, "enableInteractiveSearch": true, "minimumSeeders": 7})), 201);
        let profile = p["id"].as_u64().expect("profile id");
        edit_indexer(7, |i| i["syncProfileId"] = json!(profile));
    });
    // Seed time and minimum seeders cleared, as in Prowlarr's step.
    run.step("indexer 3's seed settings changed", None, &[], |_| edit_indexer(3, |i| i["torrent"] = json!({"seedRatio": 1.0, "packSeedTimeMinutes": 30})));
    run.step("indexer 6 deleted", None, &[], |_| {
        must("DELETE", "/indexers/6", None, 204);
    });
    run.step(&format!("{first}'s entry for indexer 3 edited in {first}, then a full sync"), None, &[], |run| {
        let app = run.app(0);
        let mut e = app_entry_for(app, 3);
        let id = e["id"].as_u64().expect("id");
        e["name"] = json!(format!("edited in {first}"));
        e["priority"] = json!(50);
        e["enableRss"] = json!(false);
        let cats = e["fields"].as_array_mut().expect("fields").iter_mut().find(|f| f["name"] == "categories").expect("categories");
        cats["value"] = json!([3040]);
        let r = api(&app.url(""), &app.key, "PUT", &format!("{}/indexer/{id}?forceSave=true", app.api()), Some(&e.to_string()));
        assert!(r.status < 300, "{first}'s own edit: {} {}", r.status, r.body);
        // A name the user gave is kept (P1).
        run.kept[0].push((format!("{PROWLARR_URL}/3/"), format!("edited in {first}")));
        full_sync();
    });
    run.step(&format!("{second}'s entry for indexer 4 deleted in {second}, then a full sync"), None, &[], |run| {
        let app = run.app(1);
        let id = app_entry_for(app, 4)["id"].as_u64().expect("id");
        let r = api(&app.url(""), &app.key, "DELETE", &format!("{}/indexer/{id}", app.api()), None);
        assert!(r.status < 300, "{second}'s own delete: {} {}", r.status, r.body);
        full_sync();
    });
    run.step("a full sync with nothing changed", None, &[], |_| full_sync());
    run.step(&format!("{second} set to add and remove only"), None, &[], |_| edit_app(2, |a| a["syncLevel"] = json!("addOnly")));
    run.step("add and remove only: indexer 7 renamed", None, &[], |_| edit_indexer(7, |i| i["name"] = json!("syncall renamed")));
    run.step("add and remove only: indexer 9 added", None, &[], |_| add_generic(6));
    // Declared: an app's tags apply at once (Prowlarr's at the next full sync, here the next
    // step's, which also tags indexer 3): no indexer has the tag yet, so every entry dredgr made
    // in the first app goes now, indexer 3's too.
    let tagged = format!("{first} tagged: indexer 3 given its tag, a full sync");
    let three = format!("{PROWLARR_URL}/3/");
    run.step_expecting(
        &format!("{first} tagged"),
        Some(&tagged),
        &[],
        |n, entries| {
            if n == 0 {
                entries.retain(|e| feed_of(e) != three);
            }
        },
        |_| {
            let t = must("POST", "/tags", Some(json!({"label": "synced"})), 201);
            let tag = t["id"].as_u64().expect("tag id");
            edit_app(1, |a| a["tags"] = json!([tag]));
        },
    );
    run.step(&tagged, None, &[], |_| {
        let tags = must("GET", "/tags", None, 200);
        let tag = tags.as_array().and_then(|a| a.iter().find(|t| t["label"] == "synced")).and_then(|t| t["id"].as_u64()).expect("tag");
        edit_indexer(3, |i| i["tags"] = json!([tag]));
        full_sync();
    });
    run.test_all(&tagged);
    run.step(&format!("{second}: full sync, sync categories 6040 only"), None, &[], |_| {
        edit_app(2, |a| {
            a["syncLevel"] = json!("fullSync");
            a["syncCategories"] = json!([6040]);
        });
    });
    run.test_all(&format!("{second}: full sync, sync categories 6040 only"));
    run.step(&format!("{second} removed from Prowlarr"), None, &[], |_| {
        must("DELETE", "/apps/2", None, 204);
    });
    run.finish(&sut.version, "arr-syncmore.json")
}
