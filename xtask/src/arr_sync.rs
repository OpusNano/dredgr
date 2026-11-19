//! `cargo xt arr sync`: dredgr's app sync against the real Sonarr 4 and Radarr 6 of the rig,
//! step by step as Prowlarr's was recorded (SY-b3, D-179; the recording: `cargo xt compare
//! sync`, D-174).
//!
//! The same mock sites, indexers (same ids), user entries and steps as `compare_sync::run`, with
//! dredgr (`DREDGR_BIN`, the debug server for this check) on Prowlarr's address
//! (`http://127.0.0.1:9696`) and driven through its own API. dredgr reaches each app through the
//! same logging proxy. After each step settles (no automatic sync pending, the proxy quiet for
//! `QUIET`), each app's entries must equal those Prowlarr's golden holds after that step, but for
//! what `verify/EXPLAINED.toml` declares:
//! - names (P1): an entry dredgr made is `{Name} (dredgr)`; a name it found (an adopted entry,
//!   one the user renamed) is kept;
//! - an app's tags apply when they are set (Prowlarr: at the next full sync), so the step that
//!   tags Sonarr is compared with the golden's next step.
//!
//! What dredgr cannot do yet is listed in `PENDING`, each with the substep that removes it: the
//! steps or values it touches are left out and named in the report. Entries' ids are the apps'
//! own and may differ; entries are matched by feed URL. Twice each app tests all its entries
//! (`POST /api/v3/indexer/testall`): every entry dredgr wrote must work, its key included. A record of the run goes to `.rig/run/arr-sync.json`; nothing is written to
//! `verify/` or `bench/`. Loopback only, inside the rig namespace.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::arr::{self, api};
use crate::baseline::set_site;
use crate::compare_sync::{self as recorded, Log, PROWLARR_URL, Proxy, SITE_KEY};
use crate::rig::{self, Arr};

/// How long the proxy must have seen nothing, with no sync pending, for a step to count as
/// settled.
const QUIET: Duration = Duration::from_millis(1000);
const SETTLE_LIMIT: Duration = Duration::from_secs(120);

/// dredgr's API key in this run (not a secret: loopback, a throwaway store).
pub(crate) const KEY: &str = "syncdredgrkey0123456789ab";

/// What dredgr cannot do yet, and the substep that removes each from this list (none since
/// SY-d2, D-184: Sonarr refuses the user's entry at the disabled indexer 8's feed as with
/// Prowlarr).
const PENDING: &[(&str, &str)] = &[];

pub(crate) struct Run {
    /// The two apps, in the golden's order: the first plays Sonarr's part (the user's own
    /// entries, tags), the second Radarr's (add and remove only, narrower categories).
    apps: [Arr; 2],
    log: Log,
    golden: Vec<Value>,
    /// Each app's entries in the golden as of the last step compared.
    expected: [Vec<Value>; 2],
    /// Names dredgr keeps (feed URL, name) per app: adopted entries and those the user renamed.
    pub(crate) kept: [Vec<(String, String)>; 2],
    differences: Vec<String>,
    /// Entries that failed the app's own test.
    failing: Vec<String>,
    record: Vec<Value>,
}

fn dredgr(method: &str, path: &str, body: Option<&Value>) -> (u16, Value) {
    call(KEY, method, path, body)
}

/// A call to the API of the dredgr on Prowlarr's address with API key `key`: its status and
/// answer.
pub(crate) fn call(key: &str, method: &str, path: &str, body: Option<&Value>) -> (u16, Value) {
    let text = body.map(Value::to_string);
    let r = api(PROWLARR_URL, key, method, &format!("/dredgr/v1{path}"), text.as_deref());
    (r.status, serde_json::from_str(&r.body).unwrap_or_else(|_| json!(r.body.chars().take(1500).collect::<String>())))
}

/// A call to dredgr's API that must answer `want`; its answer.
pub(crate) fn must(method: &str, path: &str, body: Option<Value>, want: u16) -> Value {
    let (status, answer) = dredgr(method, path, body.as_ref());
    eprintln!("  dredgr {method} {path} -> {status}");
    assert_eq!(status, want, "{method} {path}: {answer}");
    answer
}

pub(crate) fn feed_of(e: &Value) -> String {
    e["fields"].as_array().and_then(|f| f.iter().find(|f| f["name"] == "baseUrl")).and_then(|f| f["value"].as_str()).unwrap_or("").to_string()
}

/// A value as compared: numbers by value, lists of numbers as sorted sets.
fn norm(v: &Value) -> Value {
    match v {
        Value::Number(n) => json!(n.as_f64()),
        Value::Array(a) if !a.is_empty() && a.iter().all(Value::is_number) => {
            let mut n: Vec<f64> = a.iter().filter_map(Value::as_f64).collect();
            n.sort_by(f64::total_cmp);
            n.dedup();
            json!(n)
        }
        other => other.clone(),
    }
}

/// An entry's values as compared, by name (fields by their own name): all but its id and name.
pub(crate) fn values(e: &Value) -> Vec<(String, Value)> {
    let mut out: Vec<(String, Value)> = Vec::new();
    for (k, v) in e.as_object().expect("entry") {
        match k.as_str() {
            "id" | "name" => {}
            "fields" => out.extend(v.as_array().expect("fields").iter().map(|f| (f["name"].as_str().unwrap_or("").to_string(), norm(&f["value"])))),
            _ => out.push((k.clone(), norm(v))),
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// What differs between Prowlarr's entries after a step (`want`, in Prowlarr's names) and
/// dredgr's (`got`), names as P1 has them (`kept`).
pub(crate) fn compare(want: &[Value], got: &[Value], kept: &[(String, String)]) -> Vec<String> {
    let mut out = Vec::new();
    for w in want {
        let feed = feed_of(w);
        let Some(g) = got.iter().find(|g| feed_of(g) == feed) else {
            out.push(format!("{feed}: Prowlarr's {:?} is missing", w["name"]));
            continue;
        };
        let name = kept.iter().find(|(f, _)| *f == feed).map_or_else(
            || {
                let n = w["name"].as_str().unwrap_or("");
                n.strip_suffix(" (Prowlarr)").map_or_else(|| n.to_string(), |base| format!("{base} (dredgr)"))
            },
            |(_, n)| n.clone(),
        );
        if g["name"] != name.as_str() {
            out.push(format!("{feed}: name {}, want {name:?}", g["name"]));
        }
        let (wv, gv) = (values(w), values(g));
        for (k, v) in &wv {
            let other = gv.iter().find(|(gk, _)| gk == k).map(|(_, g)| g);
            if other != Some(v) {
                out.push(format!("{feed}: {k}: Prowlarr {v}, dredgr {}", other.map_or("none".into(), Value::to_string)));
            }
        }
        for (k, v) in gv.iter().filter(|(k, _)| !wv.iter().any(|(wk, _)| wk == k)) {
            out.push(format!("{feed}: {k}: dredgr {v}, not in Prowlarr's"));
        }
    }
    for g in got.iter().filter(|g| !want.iter().any(|w| feed_of(w) == feed_of(g))) {
        out.push(format!("{}: dredgr's {:?} is not in Prowlarr's", feed_of(g), g["name"]));
    }
    out
}

/// Wait until the dredgr on Prowlarr's address (API key `key`) has no automatic sync pending and
/// the proxies (`log`) have seen nothing for `QUIET`; the time it took.
pub(crate) fn settle(key: &str, log: &Log) -> Duration {
    let started = Instant::now();
    let mut seen = log.lock().expect("log").len();
    let mut quiet_from = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(100));
        let now = log.lock().expect("log").len();
        let busy = call(key, "GET", "/system/status", None).1["appSyncsPending"] != false;
        if now != seen || busy {
            seen = now;
            quiet_from = Instant::now();
        } else if quiet_from.elapsed() >= QUIET {
            return started.elapsed() - QUIET;
        }
        assert!(started.elapsed() < SETTLE_LIMIT, "dredgr's syncs did not settle within {SETTLE_LIMIT:?}");
    }
}

impl Run {
    /// A run against `apps` (as named in `golden`, Prowlarr's recorded steps), dredgr reaching
    /// them through the proxies logging into `log`.
    pub(crate) fn new(apps: [Arr; 2], log: Log, golden: &Value) -> Run {
        for app in &apps {
            assert_eq!(golden[app.name], app.version.as_str(), "{} is not the version Prowlarr's golden was recorded with", app.name);
        }
        let steps = golden["steps"].as_array().expect("steps").clone();
        Run { apps, log, golden: steps, expected: [vec![], vec![]], kept: [vec![], vec![]], differences: vec![], failing: vec![], record: vec![] }
    }

    /// Each app tests all its entries (`POST <api>/indexer/testall`), as its user can: every
    /// entry must work, dredgr's key included. Failures go into `failing`.
    pub(crate) fn test_all(&mut self, after: &str) {
        for n in 0..2 {
            let a = self.app(n);
            let r = api(&a.url(""), &a.key, "POST", &format!("{}/indexer/testall", a.api()), None);
            let results = r.json();
            let list = results.as_array().unwrap_or_else(|| panic!("{} testall: {} {}", a.name, r.status, r.body));
            eprintln!("  {}: all {} entries tested", a.name, list.len());
            let failing: Vec<String> = list.iter().filter(|t| t["isValid"] != true).map(|t| format!("after {after:?}: {}: entry {} fails its test: {}", a.name, t["id"], t["validationFailures"])).collect();
            self.failing.extend(failing);
        }
    }

    pub(crate) fn app(&self, n: usize) -> &Arr {
        &self.apps[n]
    }

    fn entries(&self, n: usize) -> Vec<Value> {
        let a = self.app(n);
        api(&a.url(""), &a.key, "GET", &format!("{}/indexer", a.api()), None).json().as_array().expect("indexer list").iter().map(recorded::entry).collect()
    }

    fn settle(&self) -> Duration {
        settle(KEY, &self.log)
    }

    /// The golden's step `label`: its index.
    fn golden_step(&self, label: &str) -> usize {
        self.golden.iter().position(|s| s["step"] == label).unwrap_or_else(|| panic!("no step {label:?} in Prowlarr's golden: re-recorded? model it here"))
    }

    /// One step: `act` runs it through dredgr's API (or an app's, as its user), then the step
    /// settles and each app's entries are compared with the golden's after step `label` (or
    /// after `compare_with`), but for the apps in `not_compared`.
    pub(crate) fn step(&mut self, label: &str, compare_with: Option<&str>, not_compared: &[&str], act: impl FnOnce(&mut Run)) {
        self.step_expecting(label, compare_with, not_compared, |_, _| {}, act);
    }

    /// [`Run::step`], the golden's entries for app `n` changed by `expect(n, entries)` first
    /// (a declared difference the golden's steps do not hold as such).
    pub(crate) fn step_expecting(&mut self, label: &str, compare_with: Option<&str>, not_compared: &[&str], expect: impl Fn(usize, &mut Vec<Value>), act: impl FnOnce(&mut Run)) {
        let from = self.log.lock().expect("log").len();
        act(self);
        let settled = self.settle();
        let sent: Vec<Value> = self.log.lock().expect("log")[from..].to_vec();
        let n = self.golden_step(label);
        let with = compare_with.map_or(n, |l| self.golden_step(l));
        let mut found = Vec::new();
        let mut lists = Vec::new();
        for a in 0..2 {
            let name = self.apps[a].name;
            if let Value::Array(after) = &self.golden[with][name] {
                self.expected[a] = after.clone();
            }
            expect(a, &mut self.expected[a]);
            let got = self.entries(a);
            // A kept name lasts while Prowlarr's entry at that feed does.
            let expected = self.expected[a].clone();
            self.kept[a].retain(|(f, _)| expected.iter().any(|e| feed_of(e) == *f));
            if !not_compared.contains(&name) {
                found.extend(compare(&self.expected[a], &got, &self.kept[a]).into_iter().map(|d| format!("{name}: {d}")));
            }
            lists.push(got);
        }
        let brief = |s: &[Value]| s.iter().map(|r| format!("{} {} {} -> {}", r["app"].as_str().unwrap_or(""), r["method"].as_str().unwrap_or(""), r["path"].as_str().unwrap_or(""), r["status"])).collect::<Vec<_>>();
        eprintln!(
            "{label}: settled after {:.1} s; {} request(s) to the apps ({}); Prowlarr sent {}\n  {}",
            settled.as_secs_f64(),
            sent.len(),
            brief(&sent).join("; "),
            self.golden[n]["sent_to_apps"].as_array().map_or(0, Vec::len),
            if found.is_empty() { "the apps' entries are Prowlarr's".to_string() } else { found.join("\n  ") },
        );
        let mut record = json!({"step": label, "compared_with": self.golden[with]["step"], "not_compared": not_compared, "settled_ms": settled.as_millis() as u64, "sent_to_apps": sent, "differences": found});
        for (app, list) in self.apps.iter().zip(lists) {
            record[app.name] = Value::Array(list);
        }
        self.record.push(record);
        self.differences.extend(found.into_iter().map(|d| format!("{label}: {d}")));
    }
}

/// dredgr's indexer as its API's input to change it: every value as it is (secrets left out
/// keep theirs).
fn indexer_input(v: &Value) -> Value {
    let mut i = json!({"name": v["name"], "kind": v["kind"], "baseUrl": v["baseUrl"], "tags": v["tags"], "syncProfileId": v["syncProfileId"], "requestTimeoutSeconds": v["requestTimeoutSeconds"], "enable": v["enable"], "priority": v["priority"], "torrent": v["torrent"]});
    if v["kind"] == "definition" {
        i["definition"] = v["definition"].clone();
        i["settings"] = Value::Array(v["settings"].as_array().expect("settings").iter().map(|s| json!({"name": s["name"], "value": s["value"]})).collect());
    } else {
        i["generic"] = json!({"apiPath": v["generic"]["apiPath"], "additionalParameters": v["generic"]["additionalParameters"]});
    }
    i
}

pub(crate) fn edit_indexer(id: u64, change: impl FnOnce(&mut Value)) {
    let mut i = indexer_input(&must("GET", &format!("/indexers/{id}"), None, 200));
    change(&mut i);
    must("PUT", &format!("/indexers/{id}?forceSave=true"), Some(i), 200);
}

/// dredgr's app as its API's input to change it (the app's key left out: kept).
pub(crate) fn edit_app(id: u64, change: impl FnOnce(&mut Value)) {
    let v = must("GET", &format!("/apps/{id}"), None, 200);
    let mut a = json!({"name": v["name"], "kind": v["kind"], "baseUrl": v["baseUrl"], "dredgrUrl": v["dredgrUrl"], "syncLevel": v["syncLevel"], "syncCategories": v["syncCategories"], "tags": v["tags"], "rejectBlocklistedTorrentHashes": v["rejectBlocklistedTorrentHashes"]});
    if v["kind"] == "sonarr" {
        a["animeSyncCategories"] = v["animeSyncCategories"].clone();
        a["animeStandardFormatSearch"] = v["animeStandardFormatSearch"].clone();
    }
    change(&mut a);
    must("PUT", &format!("/apps/{id}"), Some(a), 200);
}

/// Prowlarr's full sync (`ApplicationIndexerSync`): every app dredgr has, synced now.
pub(crate) fn full_sync() {
    let apps = must("GET", "/apps", None, 200);
    for a in apps.as_array().expect("apps") {
        must("POST", &format!("/apps/{}/sync", a["id"]), None, 200);
    }
}

/// The app's entry at dredgr's feed for indexer `id`.
pub(crate) fn app_entry_for(app: &Arr, id: u64) -> Value {
    let list = api(&app.url(""), &app.key, "GET", &format!("{}/indexer", app.api()), None).json();
    let feed = format!("{PROWLARR_URL}/{id}/");
    list.as_array().and_then(|l| l.iter().find(|e| feed_of(e) == feed)).cloned().unwrap_or_else(|| panic!("{} has no entry for indexer {id}", app.name))
}

/// Prowlarr's recorded sync golden `file` (written by `cargo xt compare <command>`).
pub(crate) fn golden(file: &str, command: &str) -> Value {
    let version = rig::pin("PROWLARR_VERSION");
    let path = rig::root().join(format!("verify/golden/prowlarr-{version}/sync/{file}"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("Prowlarr's sync golden {}: cargo xt compare {command}", path.display()));
    serde_json::from_str(&text).expect("golden json")
}

/// dredgr (`DREDGR_BIN`) on Prowlarr's address with API key [`KEY`], a fresh store in the run
/// directory's `name`, the rig's definitions, no upstream refresh; its folder is `dir`.
pub(crate) fn start_dredgr(name: &str) -> (rig::Sut, std::path::PathBuf) {
    let dir = rig::run_dir().join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("run dir");
    let config = json!({"listen": format!("127.0.0.1:{}", rig::PROWLARR_PORT), "api_key": KEY, "data_dir": dir.join("dredgr"), "definitions_url": "", "definitions": [rig::root().join("rig/defs")]});
    let config_path = dir.join("dredgr.json");
    std::fs::write(&config_path, config.to_string()).expect("dredgr config");
    let sut = rig::start_dredgr_at(&rig::dredgr_bin(), &config_path, &format!("{name}-dredgr.log"));
    eprintln!("dredgr {} is up ({})", sut.version, rig::dredgr_bin().display());
    (sut, dir)
}

impl Run {
    /// Every step of the golden run, the record written to the run directory's `record`; whether
    /// dredgr left the apps as Prowlarr did and every entry passed the apps' tests.
    pub(crate) fn finish(self, dredgr: &str, record: &str) -> bool {
        assert_eq!(self.record.len(), self.golden.len(), "every step of Prowlarr's golden run");
        let doc = json!({"dredgr": dredgr, "prowlarr_golden": rig::pin("PROWLARR_VERSION"), "pending": PENDING.iter().map(|(what, by)| json!({"what": what, "until": by})).collect::<Vec<_>>(), "steps": self.record, "testall_failures": self.failing});
        let path = rig::run_dir().join(record);
        std::fs::write(&path, serde_json::to_string_pretty(&doc).expect("json")).expect("write the record");
        eprintln!("\nNot checked yet (PENDING):");
        for (what, by) in PENDING {
            eprintln!("  - {what} (until {by})");
        }
        let ok = self.differences.is_empty() && self.failing.is_empty();
        for d in self.differences.iter().chain(&self.failing) {
            eprintln!("DIFFERENT: {d}");
        }
        eprintln!("{}; the run's record: {}", if ok { "dredgr's sync left the apps as Prowlarr's did (but for the declared differences)" } else { "differences from Prowlarr's sync" }, path.display());
        ok
    }
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let golden = golden("sync.json", "sync");

    let cardigann = arr::sites();
    for s in &cardigann {
        set_site(&s.name, json!({"kind": s.kind, "total": 100}));
    }
    let generic = recorded::generic_sites();
    for g in &generic {
        set_site(g.name, recorded::mock_site(g));
    }
    let (sut, dir) = start_dredgr("arrsync");

    let log: Log = Arc::default();
    Proxy::start("sonarr", 18989, 8989, Arc::clone(&log));
    Proxy::start("radarr", 17878, 7878, Arc::clone(&log));
    let sonarr = rig::start_arr("sonarr", &dir.join("sonarr"), true);
    let radarr = rig::start_arr("radarr", &dir.join("radarr"), true);
    eprintln!("Sonarr {} and Radarr {} are up", sonarr.version, radarr.version);
    let mut run = Run::new([sonarr, radarr], log, &golden);

    for s in &cardigann {
        let a = must("POST", "/indexers?forceSave=true", Some(json!({"name": s.name, "kind": "definition", "definition": format!("dredgrbench{}", s.kind), "baseUrl": s.url})), 201);
        assert_eq!(a["id"].as_u64(), Some(s.id), "dredgr's id for {}", s.name);
    }
    // The generic sites, in `generic_sites` order, with Prowlarr's ids (3 on).
    let add_generic = |n: usize| {
        let g = &generic[n];
        let (kind, key) = if g.implementation == "Newznab" { ("newznab", Some(SITE_KEY)) } else { ("torznab", None) };
        let mut input = json!({"name": g.name, "kind": kind, "baseUrl": recorded::site_url(n, g.name), "generic": {"apiPath": "/api", "apiKey": key}});
        // As `compare_sync::run` set them in Prowlarr.
        match g.name {
            "synctv" => {
                input["priority"] = json!(10);
                input["torrent"] = json!({"seedRatio": 2.5, "seedTimeMinutes": 60, "packSeedTimeMinutes": 120, "minimumSeeders": 3});
            }
            "syncoff" => input["enable"] = json!(false),
            _ => {}
        }
        let a = must("POST", "/indexers?forceSave=true", Some(input), 201);
        assert_eq!(a["id"].as_u64(), Some(n as u64 + 3), "dredgr's id for {}", g.name);
    };
    run.step("indexers added, no apps yet", None, &[], |_| (0..6).for_each(add_generic));
    run.step("the user's own entries in Sonarr", None, &[], |run| {
        let entries = [
            ("Mine (Prowlarr)", format!("{PROWLARR_URL}/7/"), KEY.to_string(), vec![5000, 5040]),
            ("Direct", recorded::site_url(4, "syncall"), String::new(), vec![5000]),
            ("Disabled (Prowlarr)", format!("{PROWLARR_URL}/8/"), KEY.to_string(), vec![5000]),
        ];
        for (name, url, key, cats) in entries {
            recorded::user_entry(run.app(0), name, &url, &key, &cats);
        }
        // Adopted: dredgr keeps the user's name (P1).
        run.kept[0].push((format!("{PROWLARR_URL}/7/"), "Mine (Prowlarr)".into()));
    });
    let app_input = |kind: &str, port: u16, key: &str| json!({"name": if kind == "sonarr" { "Sonarr" } else { "Radarr" }, "kind": kind, "syncLevel": "fullSync", "baseUrl": format!("http://127.0.0.1:{port}"), "apiKey": key, "dredgrUrl": PROWLARR_URL});
    let (sonarr_key, radarr_key) = (run.app(0).key.clone(), run.app(1).key.clone());
    run.step("Sonarr added (full sync)", None, &[], |_| {
        let a = must("POST", "/apps", Some(app_input("sonarr", 18989, &sonarr_key)), 201);
        assert_eq!(a["id"].as_u64(), Some(1), "Sonarr: {a}");
    });
    run.step("Radarr added (full sync)", None, &[], |_| {
        let a = must("POST", "/apps", Some(app_input("radarr", 17878, &radarr_key)), 201);
        assert_eq!(a["id"].as_u64(), Some(2), "Radarr: {a}");
    });
    // Every kind of entry, the Newznab one too, as first written.
    run.test_all("Radarr added (full sync)");
    run.step("indexer 3 renamed, priority 5", None, &[], |_| {
        edit_indexer(3, |i| {
            i["name"] = json!("synctv renamed");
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
    run.step("indexer 3's seed settings changed", None, &[], |_| edit_indexer(3, |i| i["torrent"] = json!({"seedRatio": 1.0, "packSeedTimeMinutes": 30})));
    run.step("indexer 6 deleted", None, &[], |_| {
        must("DELETE", "/indexers/6", None, 204);
    });
    run.step("Sonarr's entry for indexer 3 edited in Sonarr, then a full sync", None, &[], |run| {
        let mut e = app_entry_for(run.app(0), 3);
        let id = e["id"].as_u64().expect("id");
        e["name"] = json!("edited in Sonarr");
        e["priority"] = json!(50);
        e["enableRss"] = json!(false);
        let cats = e["fields"].as_array_mut().expect("fields").iter_mut().find(|f| f["name"] == "categories").expect("categories");
        cats["value"] = json!([5040]);
        let r = api(&run.app(0).url(""), &run.app(0).key, "PUT", &format!("/api/v3/indexer/{id}?forceSave=true"), Some(&e.to_string()));
        assert_eq!(r.status, 202, "Sonarr's own edit: {}", r.body);
        // A name the user gave is kept (P1).
        run.kept[0].push((format!("{PROWLARR_URL}/3/"), "edited in Sonarr".into()));
        full_sync();
    });
    run.step("Radarr's entry for indexer 4 deleted in Radarr, then a full sync", None, &[], |run| {
        let id = app_entry_for(run.app(1), 4)["id"].as_u64().expect("id");
        let r = api(&run.app(1).url(""), &run.app(1).key, "DELETE", &format!("/api/v3/indexer/{id}"), None);
        assert_eq!(r.status, 200, "Radarr's own delete: {}", r.body);
        full_sync();
    });
    run.step("a full sync with nothing changed", None, &[], |_| full_sync());
    run.step("Radarr set to add and remove only", None, &[], |_| edit_app(2, |a| a["syncLevel"] = json!("addOnly")));
    run.step("add and remove only: indexer 7 renamed", None, &[], |_| edit_indexer(7, |i| i["name"] = json!("syncall renamed")));
    run.step("add and remove only: indexer 9 added", None, &[], |_| add_generic(6));
    run.step("add and remove only: indexer 9 deleted", None, &[], |_| {
        must("DELETE", "/indexers/9", None, 204);
    });
    run.step("add and remove only: a full sync", None, &[], |_| full_sync());
    run.step("Sonarr set to disabled, indexer 10 added", None, &[], |_| {
        edit_app(1, |a| a["syncLevel"] = json!("disabled"));
        add_generic(7);
    });
    run.step("Sonarr set to full sync again", None, &[], |_| edit_app(1, |a| a["syncLevel"] = json!("fullSync")));
    // Declared: an app's tags apply at once; Prowlarr's apply at the next full sync.
    run.step("Sonarr tagged", Some("Sonarr tagged: a full sync"), &[], |_| {
        let t = must("POST", "/tags", Some(json!({"label": "synced"})), 201);
        let tag = t["id"].as_u64().expect("tag id");
        edit_app(1, |a| a["tags"] = json!([tag]));
    });
    run.step("Sonarr tagged: a full sync", None, &[], |_| full_sync());
    run.step("indexer 3 given Sonarr's tag", None, &[], |_| {
        let tags = must("GET", "/tags", None, 200);
        let tag = tags.as_array().and_then(|a| a.iter().find(|t| t["label"] == "synced")).and_then(|t| t["id"].as_u64()).expect("tag");
        edit_indexer(3, |i| i["tags"] = json!([tag]));
    });
    run.step("indexer 3 tagged: a full sync", None, &[], |_| full_sync());
    // After the key-only writes of add-and-remove-only and the hand edits. (Not after the next
    // step: Radarr's own test refuses its entries with categories 2040 only, which the mock's
    // releases lack; dredgr, as Prowlarr, saves them with `forceSave`.)
    run.test_all("indexer 3 tagged: a full sync");
    run.step("Radarr: full sync, sync categories 2040 only", None, &[], |_| {
        edit_app(2, |a| {
            a["syncLevel"] = json!("fullSync");
            a["syncCategories"] = json!([2040]);
        });
    });
    run.step("Radarr removed from Prowlarr", None, &[], |_| {
        must("DELETE", "/apps/2", None, 204);
    });
    run.finish(&sut.version, "arr-sync.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, feed: &str, cats: Value, priority: u32) -> Value {
        json!({"id": 9, "name": name, "priority": priority, "enableRss": true, "fields": [{"name": "baseUrl", "value": feed}, {"name": "categories", "value": cats}]})
    }

    #[test]
    fn entries_compare_by_feed_with_dredgrs_names() {
        let feed = format!("{PROWLARR_URL}/4/");
        let want = vec![entry("syncmovies (Prowlarr)", &feed, json!([2000, 2040]), 25)];
        let mut got = vec![entry("syncmovies (dredgr)", &feed, json!([2040, 2000]), 25)];
        got[0]["id"] = json!(3);
        assert!(compare(&want, &got, &[]).is_empty(), "ids differ, categories as a set: {:?}", compare(&want, &got, &[]));
        got[0]["name"] = json!("syncmovies (Prowlarr)");
        assert_eq!(compare(&want, &got, &[]).len(), 1, "an entry dredgr made is named its way");
        assert!(compare(&want, &got, &[(feed.clone(), "syncmovies (Prowlarr)".into())]).is_empty(), "a kept name");
        got[0]["name"] = json!("syncmovies (dredgr)");
        got[0]["enableRss"] = json!(false);
        assert_eq!(compare(&want, &got, &[]), vec![format!("{feed}: enableRss: Prowlarr true, dredgr false")]);
        assert_eq!(compare(&want, &[], &[]).len(), 1, "a missing entry");
        assert_eq!(compare(&[], &want, &[]).len(), 1, "an entry too many");
    }

    /// Every value is compared (priority and seeds too, since D-183), and no entry is left out
    /// (since D-184): one at the disabled indexer 8's feed is one too many.
    #[test]
    fn every_entry_is_compared() {
        let three = format!("{PROWLARR_URL}/3/");
        let want = vec![entry("synctv (Prowlarr)", &three, json!([5000]), 5)];
        assert_eq!(compare(&want, &[entry("synctv (dredgr)", &three, json!([5000]), 25)], &[]).len(), 1, "priority compared");
        let eight = format!("{PROWLARR_URL}/8/");
        assert_eq!(compare(&[], &[entry("Disabled (Prowlarr)", &eight, json!([5000]), 25)], &[]).len(), 1, "one too many");
        assert_eq!(compare(&[entry("Disabled (Prowlarr)", &eight, json!([5000]), 25)], &[], &[]).len(), 1, "and never missing");
    }
}
