//! `cargo xt arr adopt`: dredgr takes over from Prowlarr (SY-f, D-187). Prowlarr syncs real
//! Sonarr 4 (full sync) and Radarr 6 (add and remove only) and stops; dredgr starts on its address
//! with its own API key, indexers with Prowlarr's ids and settings, the same two apps; its first
//! sync must adopt Prowlarr's entries, not add its own beside them.
//!
//! Prowlarr's indexers: the Cardigann bench sites of `cargo xt arr` (1 and 2, searched and
//! grabbed), and of `cargo xt compare sync`'s Generic sites synctv (3: priority 10 and seed
//! settings), syncmovies (4: an "Interactive" sync profile), syncnzb (5: Newznab) and syncall
//! (6, which dredgr is not given). Sonarr also holds the user's own entry straight at a site, and
//! after Prowlarr stops the user renames Prowlarr's Sonarr entry for indexer 3.
//!
//! What must hold (the apps reach dredgr through `compare_sync`'s logging proxy, so every write
//! is seen):
//! - dredgr adds nothing; it writes each adopted entry once, with its own key and otherwise the
//!   values the app holds (in full sync and at add and remove only alike), and deletes the
//!   entries of indexer 6 only; the user's own entry is never written;
//! - afterwards each app holds the same entries under the same ids with the same values, names
//!   included (P1: adopted names are kept), but for indexer 6's;
//! - a full sync right after writes nothing;
//! - each app's own test of all its entries passes (Prowlarr's key would fail it), an RSS sync
//!   asks every RSS-enabled entry's feed, and a search and a grab through indexers 1 and 2 write
//!   the mock's torrent (`arr::grabs`); the apps record no indexer failure.
//!
//! A record goes to `.rig/run/arr-adopt.json`; nothing to `verify/` or `bench/`. Loopback only,
//! inside the rig namespace; F3's seeded databases (`sqlite3`).

use std::sync::Arc;

use serde_json::{Value, json};

use crate::arr::{self, add_blackhole, api, grabs, rss_sync};
use crate::arr_sync::{call, feed_of, settle, values};
use crate::baseline::set_site;
use crate::compare_sync::{self as recorded, Log, PROWLARR_URL, Proxy, SITE_KEY, set_field};
use crate::rig::{self, Arr};

/// dredgr's API key: not Prowlarr's, so the apps' entries work only once dredgr has written its
/// own (not a secret: loopback, a throwaway store).
const KEY: &str = "adoptdredgrkey0123456789";

/// The Generic sites, by their index in `compare_sync::generic_sites`, in Prowlarr's id order
/// from 3; the last one is Prowlarr's only.
const GENERIC: [usize; 4] = [0, 1, 3, 4];
const PROWLARR_ONLY: u64 = 6;

/// The name the user gives Prowlarr's Sonarr entry for indexer 3 after Prowlarr stops.
const RENAMED: &str = "TV favourite";

fn entries(app: &Arr) -> Vec<Value> {
    api(&app.url(""), &app.key, "GET", "/api/v3/indexer", None).json().as_array().expect("indexer list").iter().map(recorded::entry).collect()
}

/// The indexer id of an entry at Prowlarr's (now dredgr's) feed.
fn indexer_of(e: &Value) -> Option<u64> {
    feed_of(e).strip_prefix(&format!("{PROWLARR_URL}/"))?.strip_suffix('/')?.parse().ok()
}

/// An entry's values but its key, which the apps never show.
fn keyless(e: &Value) -> Vec<(String, Value)> {
    values(e).into_iter().filter(|(k, _)| k != "apiKey").collect()
}

/// What dredgr sent one app (`sent`, the proxy's records) against what it should have: the app's
/// entries before (`before`) and after (`after`). Each finding is a line.
fn judge(app: &str, before: &[Value], after: &[Value], sent: &[Value]) -> Vec<String> {
    let mut out = Vec::new();
    let id_of = |e: &Value| e["id"].as_u64();
    let writes: Vec<&Value> = sent.iter().filter(|r| r["method"] != "GET" && r["path"] != "/api/v3/indexer/test").collect();
    for w in &writes {
        let path = w["path"].as_str().unwrap_or("");
        let target = path.split('?').next().unwrap_or("").strip_prefix("/api/v3/indexer/").and_then(|t| t.parse::<u64>().ok());
        let Some(was) = target.and_then(|t| before.iter().find(|e| id_of(e) == Some(t))) else {
            out.push(format!("{app}: {} {path}: not a write to an entry the app held", w["method"]));
            continue;
        };
        match (w["method"].as_str(), indexer_of(was)) {
            (Some("DELETE"), Some(PROWLARR_ONLY)) => {}
            (Some("PUT"), Some(ix)) if ix != PROWLARR_ONLY => {
                let body = &w["request"];
                let key = body["fields"].as_array().and_then(|f| f.iter().find(|f| f["name"] == "apiKey")).map(|f| f["value"].clone());
                if key != Some(json!(KEY)) {
                    out.push(format!("{app}: PUT {path} sends the key {key:?}, not dredgr's"));
                }
                if body["name"] != was["name"] {
                    out.push(format!("{app}: PUT {path} renames {} to {}", was["name"], body["name"]));
                }
                let (old, new) = (keyless(was), keyless(body));
                for (k, v) in &new {
                    let o = old.iter().find(|(ok, _)| ok == k).map(|(_, o)| o);
                    if o != Some(v) {
                        out.push(format!("{app}: PUT {path} changes {k} from {} to {v}", o.map_or("none".into(), Value::to_string)));
                    }
                }
            }
            (m, ix) => out.push(format!("{app}: {} {path} on the entry for indexer {ix:?} ({})", m.unwrap_or("?"), was["name"])),
        }
    }
    for e in before {
        let written = writes.iter().filter(|w| w["path"].as_str().unwrap_or("").split('?').next() == Some(format!("/api/v3/indexer/{}", e["id"]).as_str())).count();
        match indexer_of(e) {
            Some(PROWLARR_ONLY) => {
                if after.iter().any(|a| id_of(a) == id_of(e)) {
                    out.push(format!("{app}: the entry for Prowlarr's indexer {PROWLARR_ONLY}, which dredgr lacks, is kept"));
                }
                continue;
            }
            Some(ix) if written != 1 => out.push(format!("{app}: the adopted entry for indexer {ix} written {written} times, due once (its key)")),
            None if written != 0 => out.push(format!("{app}: the user's own entry {} written", e["name"])),
            _ => {}
        }
        match after.iter().find(|a| id_of(a) == id_of(e)) {
            None => out.push(format!("{app}: entry {} ({}) is gone", e["id"], e["name"])),
            Some(a) => {
                if a["name"] != e["name"] {
                    out.push(format!("{app}: entry {} renamed {} to {}", e["id"], e["name"], a["name"]));
                }
                if keyless(a) != keyless(e) {
                    out.push(format!("{app}: entry {} ({}) changed: {:?} to {:?}", e["id"], e["name"], keyless(e), keyless(a)));
                }
            }
        }
    }
    for a in after.iter().filter(|a| !before.iter().any(|e| id_of(e) == id_of(a))) {
        out.push(format!("{app}: a new entry {} ({}) at {}", a["id"], a["name"], feed_of(a)));
    }
    out
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let cardigann = arr::sites();
    for s in &cardigann {
        set_site(&s.name, json!({"kind": s.kind, "total": 100, "torrent_bytes": arr::GRAB_BYTES}));
    }
    let generic = recorded::generic_sites();
    for g in &generic {
        set_site(g.name, recorded::mock_site(g));
    }
    let dir = rig::run_dir().join("arradopt");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("run dir");

    let log: Log = Arc::default();
    Proxy::start("sonarr", 18989, 8989, Arc::clone(&log));
    Proxy::start("radarr", 17878, 7878, Arc::clone(&log));
    let apps = [crate::arr_bench::start_seeded("sonarr", &dir.join("sonarr")), crate::arr_bench::start_seeded("radarr", &dir.join("radarr"))];
    for a in &apps {
        add_blackhole(a, &dir.join(format!("{}-blackhole", a.name)));
    }

    // Prowlarr, its indexers and the two apps, synced.
    let prowlarr = arr::start_prowlarr(&cardigann);
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let pk = prowlarr.key.clone();
    let base = rig::prowlarr_url("");
    let schema = api(&base, &pk, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    let profile = api(&base, &pk, "POST", "/api/v1/appprofile", Some(&json!({"name": "Interactive", "enableRss": false, "enableAutomaticSearch": false, "enableInteractiveSearch": true, "minimumSeeders": 7}).to_string())).json();
    let profile = profile["id"].as_u64().unwrap_or_else(|| panic!("Prowlarr's sync profile: {profile}"));
    for (n, &g) in GENERIC.iter().enumerate() {
        let site = &generic[g];
        let key = (site.implementation == "Newznab").then_some(SITE_KEY);
        let mut item = crate::compare_newznab::generic_item(&schema, site.implementation, site.name, &recorded::site_url(g, site.name), key, None);
        match site.name {
            "synctv" => {
                item["priority"] = json!(10);
                set_field(&mut item, "torrentBaseSettings.seedRatio", json!(2.5));
                set_field(&mut item, "torrentBaseSettings.seedTime", json!(60));
                set_field(&mut item, "torrentBaseSettings.packSeedTime", json!(120));
                set_field(&mut item, "torrentBaseSettings.appMinimumSeeders", json!(3));
            }
            "syncmovies" => item["appProfileId"] = json!(profile),
            _ => {}
        }
        let r = api(&base, &pk, "POST", "/api/v1/indexer?forceSave=true", Some(&item.to_string()));
        assert_eq!(r.json()["id"].as_u64(), Some(n as u64 + 3), "Prowlarr's id for {}: {} {:.300}", site.name, r.status, r.body);
    }
    let app_schema = api(&base, &pk, "GET", "/api/v1/applications/schema", None).json();
    for (a, level, port) in [(&apps[0], "fullSync", 18989), (&apps[1], "addOnly", 17878)] {
        let implementation = if a.name == "sonarr" { "Sonarr" } else { "Radarr" };
        let mut item = app_schema.as_array().and_then(|s| s.iter().find(|i| i["implementation"] == implementation)).expect("app in Prowlarr's schema").clone();
        item["name"] = json!(implementation);
        item["syncLevel"] = json!(level);
        set_field(&mut item, "prowlarrUrl", json!(PROWLARR_URL));
        set_field(&mut item, "baseUrl", json!(format!("http://127.0.0.1:{port}")));
        set_field(&mut item, "apiKey", json!(a.key));
        let r = api(&base, &pk, "POST", "/api/v1/applications", Some(&item.to_string()));
        assert_eq!(r.status, 201, "Prowlarr: adding {implementation}: {:.300}", r.body);
    }
    // The user's own entry, straight at a site: never dredgr's to touch.
    recorded::user_entry(&apps[0], "Direct", &recorded::site_url(4, "syncall"), "", &[5000]);
    let took = recorded::settle(&pk, &log);
    eprintln!("Prowlarr's syncs settled after {:.1} s", took.as_secs_f64());
    let mut ok = true;
    for a in &apps {
        let held: Vec<Option<u64>> = entries(a).iter().map(indexer_of).collect();
        eprintln!("  {}: entries for Prowlarr's indexers {held:?}", a.name);
        // The scenario as meant: Prowlarr's sync made entries, the one dredgr lacks among them.
        assert!(held.contains(&Some(1)) && held.contains(&Some(2)) && held.contains(&Some(PROWLARR_ONLY)), "{}: Prowlarr's sync did not make the entries this check needs: {held:?}", a.name);
    }
    drop(prowlarr);
    eprintln!("Prowlarr stopped");
    let sonarr3 = entries(&apps[0]).into_iter().find(|e| indexer_of(e) == Some(3)).expect("Sonarr's entry for indexer 3");
    let id = sonarr3["id"].as_u64().expect("id");
    let mut e = api(&apps[0].url(""), &apps[0].key, "GET", &format!("/api/v3/indexer/{id}"), None).json();
    e["name"] = json!(RENAMED);
    let r = api(&apps[0].url(""), &apps[0].key, "PUT", &format!("/api/v3/indexer/{id}?forceSave=true"), Some(&e.to_string()));
    assert_eq!(r.status, 202, "the user's rename in Sonarr: {}", r.body);
    let before: Vec<Vec<Value>> = apps.iter().map(entries).collect();

    // dredgr on Prowlarr's address, its own key; the same indexers, ids and settings.
    let config = json!({"listen": format!("127.0.0.1:{}", rig::PROWLARR_PORT), "api_key": KEY, "data_dir": dir.join("dredgr"), "definitions_url": "", "definitions": [rig::root().join("rig/defs")]});
    let config_path = dir.join("dredgr.json");
    std::fs::write(&config_path, config.to_string()).expect("dredgr config");
    let sut = rig::start_dredgr_at(&rig::dredgr_bin(), &config_path, "arr-adopt-dredgr.log");
    eprintln!("dredgr {} is up on Prowlarr's address ({})", sut.version, rig::dredgr_bin().display());
    let must = |method: &str, path: &str, body: Value, want: u16| -> Value {
        let (status, answer) = call(KEY, method, path, Some(&body));
        assert_eq!(status, want, "dredgr {method} {path}: {answer}");
        answer
    };
    let p = must("POST", "/syncprofiles", json!({"name": "Interactive", "enableRss": false, "enableAutomaticSearch": false, "enableInteractiveSearch": true, "minimumSeeders": 7}), 201);
    for s in &cardigann {
        let a = must("POST", "/indexers?forceSave=true", json!({"name": s.name, "kind": "definition", "definition": format!("dredgrbench{}", s.kind), "baseUrl": s.url}), 201);
        assert_eq!(a["id"].as_u64(), Some(s.id), "dredgr's id for {}", s.name);
    }
    for (n, &g) in GENERIC.iter().enumerate().take(GENERIC.len() - 1) {
        let site = &generic[g];
        let (kind, key) = if site.implementation == "Newznab" { ("newznab", Some(SITE_KEY)) } else { ("torznab", None) };
        let mut input = json!({"name": site.name, "kind": kind, "baseUrl": recorded::site_url(g, site.name), "generic": {"apiPath": "/api", "apiKey": key}});
        match site.name {
            "synctv" => {
                input["priority"] = json!(10);
                input["torrent"] = json!({"seedRatio": 2.5, "seedTimeMinutes": 60, "packSeedTimeMinutes": 120, "minimumSeeders": 3});
            }
            "syncmovies" => input["syncProfileId"] = p["id"].clone(),
            _ => {}
        }
        let a = must("POST", "/indexers?forceSave=true", input, 201);
        assert_eq!(a["id"].as_u64(), Some(n as u64 + 3), "dredgr's id for {}", site.name);
    }
    let from = log.lock().expect("log").len();
    for (a, level, port) in [(&apps[0], "fullSync", 18989), (&apps[1], "addOnly", 17878)] {
        let name = if a.name == "sonarr" { "Sonarr" } else { "Radarr" };
        must("POST", "/apps", json!({"name": name, "kind": a.name, "syncLevel": level, "baseUrl": format!("http://127.0.0.1:{port}"), "apiKey": a.key, "dredgrUrl": PROWLARR_URL}), 201);
    }
    let took = settle(KEY, &log);
    eprintln!("dredgr's first syncs settled after {:.1} s", took.as_secs_f64());
    let sent: Vec<Value> = log.lock().expect("log")[from..].to_vec();
    let after: Vec<Vec<Value>> = apps.iter().map(entries).collect();
    let mut findings = Vec::new();
    for (n, a) in apps.iter().enumerate() {
        let mine: Vec<Value> = sent.iter().filter(|r| r["app"] == a.name).cloned().collect();
        for r in mine.iter().filter(|r| r["method"] != "GET") {
            eprintln!("  {} {} {} -> {}", a.name, r["method"].as_str().unwrap_or(""), r["path"].as_str().unwrap_or(""), r["status"]);
        }
        findings.extend(judge(a.name, &before[n], &after[n], &mine));
    }

    // A full sync right after: nothing to write.
    let from = log.lock().expect("log").len();
    for id in [1, 2] {
        must("POST", &format!("/apps/{id}/sync"), Value::Null, 200);
    }
    settle(KEY, &log);
    let again: Vec<Value> = log.lock().expect("log")[from..].to_vec();
    for r in again.iter().filter(|r| r["method"] != "GET") {
        findings.push(format!("the full sync after adoption sent {} {} {}", r["app"], r["method"], r["path"]));
    }

    // The apps use what they hold: their own test of every entry, an RSS sync, a search and grabs.
    let mut used = Vec::new();
    for (n, a) in apps.iter().enumerate() {
        let r = api(&a.url(""), &a.key, "POST", "/api/v3/indexer/testall", None);
        let results = r.json();
        let list = results.as_array().unwrap_or_else(|| panic!("{} testall: {} {}", a.name, r.status, r.body));
        let failing: Vec<String> = list.iter().filter(|t| t["isValid"] != true).map(|t| format!("{}: entry {} fails its test: {}", a.name, t["id"], t["validationFailures"])).collect();
        eprintln!("  {}: {} entries tested, {} failing", a.name, list.len(), failing.len());
        findings.extend(failing);
        std::thread::sleep(std::time::Duration::from_millis(2100));
        let sync = rss_sync(a);
        eprintln!("  {}: RSS sync {} in {:.1} s, {:?} reports, {} site requests", a.name, sync.status, sync.took.as_secs_f64(), sync.found, sync.site_hits);
        if sync.status != "completed" || !sync.found.is_some_and(|f| f > 0) {
            findings.push(format!("{}: RSS sync {}, {:?} reports", a.name, sync.status, sync.found));
        }
        for e in after[n].iter().filter(|e| e["enableRss"] == true) {
            let feed = feed_of(e);
            if !sync.requests.iter().any(|r| r.starts_with(&feed)) {
                findings.push(format!("{}: the RSS sync did not ask {} ({feed})", a.name, e["name"]));
            }
        }
        let ids: Vec<u64> = cardigann.iter().map(|s| after[n].iter().find(|e| indexer_of(e) == Some(s.id)).and_then(|e| e["id"].as_u64()).expect("the adopted entry")).collect();
        let g = grabs(a, &sut, &cardigann, &ids, &dir.join(format!("{}-blackhole", a.name)));
        for x in g.iter().filter(|g| !g.ok) {
            findings.push(format!("{}: the grab from {} failed", a.name, x.site));
        }
        findings.extend(arr::indexer_failures(a).into_iter().map(|f| format!("{}: {f}", a.name)));
        used.push(json!({"app": a.name, "tested": list.len(), "rss": {"status": sync.status, "found": sync.found, "requests": sync.requests}, "grabs": g.iter().map(|g| json!({"site": g.site, "file": g.file, "ok": g.ok})).collect::<Vec<_>>()}));
    }

    let record = json!({"dredgr": sut.version, "before": {"sonarr": before[0], "radarr": before[1]}, "sent": sent, "after": {"sonarr": after[0], "radarr": after[1]}, "full_sync_after": again, "used": used, "findings": findings});
    let path = rig::run_dir().join("arr-adopt.json");
    std::fs::write(&path, serde_json::to_string_pretty(&record).expect("json")).expect("write the record");
    for f in &findings {
        eprintln!("DIFFERENT: {f}");
    }
    ok &= findings.is_empty();
    eprintln!(
        "\n{}; the run's record: {}",
        if ok { "dredgr adopted Prowlarr's entries: same ids and values, its key written, the lacking indexer's removed; Test, RSS, search and grab work" } else { "adoption FAILED (see above)" },
        path.display()
    );
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: u64, name: &str, feed: &str, key: &str) -> Value {
        json!({"id": id, "name": name, "enableRss": true, "fields": [{"name": "baseUrl", "value": feed}, {"name": "apiKey", "value": key}, {"name": "categories", "value": [5000]}]})
    }

    fn put(id: u64, body: Value) -> Value {
        json!({"app": "sonarr", "method": "PUT", "path": format!("/api/v3/indexer/{id}"), "request": body})
    }

    /// The judge passes an adoption done right and names each way of doing it wrong.
    #[test]
    fn adoption_is_judged() {
        let one = format!("{PROWLARR_URL}/1/");
        let six = format!("{PROWLARR_URL}/{PROWLARR_ONLY}/");
        let before = vec![entry(1, "arrjson (Prowlarr)", &one, "********"), entry(2, "Direct", "http://site/", ""), entry(3, "gone (Prowlarr)", &six, "********")];
        let after = vec![before[0].clone(), before[1].clone()];
        let good = vec![put(1, entry(1, "arrjson (Prowlarr)", &one, KEY)), json!({"method": "DELETE", "path": "/api/v3/indexer/3"})];
        assert!(judge("sonarr", &before, &after, &good).is_empty(), "{:?}", judge("sonarr", &before, &after, &good));
        let renamed = vec![put(1, entry(1, "arrjson (dredgr)", &one, KEY)), good[1].clone()];
        assert_eq!(judge("sonarr", &before, &after, &renamed).len(), 1, "an adopted entry renamed");
        let old_key = vec![put(1, entry(1, "arrjson (Prowlarr)", &one, "********")), good[1].clone()];
        assert_eq!(judge("sonarr", &before, &after, &old_key).len(), 1, "the key not written");
        let unwritten = vec![good[1].clone()];
        assert_eq!(judge("sonarr", &before, &after, &unwritten).len(), 1, "the key never written");
        let mut changed = entry(1, "arrjson (Prowlarr)", &one, KEY);
        changed["enableRss"] = json!(false);
        assert_eq!(judge("sonarr", &before, &after, &[put(1, changed), good[1].clone()]).len(), 1, "a value changed");
        let added = vec![good[0].clone(), good[1].clone(), json!({"method": "POST", "path": "/api/v3/indexer"})];
        assert_eq!(judge("sonarr", &before, &after, &added).len(), 1, "an entry added");
        let users = vec![good[0].clone(), good[1].clone(), put(2, entry(2, "Direct", "http://site/", ""))];
        assert!(!judge("sonarr", &before, &after, &users).is_empty(), "the user's entry written");
        assert_eq!(judge("sonarr", &before, &before, &good[..1]).len(), 1, "the lacking indexer's entry kept");
        let mut fresh = after.clone();
        fresh.push(entry(4, "arrjson (dredgr)", &one, "********"));
        assert_eq!(judge("sonarr", &before, &fresh, &good).len(), 1, "a new entry in the app");
    }
}
