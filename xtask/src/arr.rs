//! `cargo xtask arr`: real Sonarr and Radarr against dredgr and Prowlarr, inside the rig
//! (VERIFICATION 1.4, the groundwork of row F3).
//!
//! Starts the mock with one JSON and one HTML bench site, dredgr and Prowlarr with an indexer
//! for each site, then the pinned Sonarr and Radarr on fresh data directories. Each app gets one
//! Torznab indexer per manager and site through its own API (`POST /api/v3/indexer`, which runs
//! the app's indexer Test), then one RSS sync. Prints per app and manager: whether the Test
//! passed and how long the add took, the requests each manager received from the app, and what
//! the app made of the RSS answers (from its log). Nothing is written to `bench/` or `verify/`.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::baseline::{log_mark, mock_log_since, set_site};
use crate::http::{self, Reply};
use crate::rig::{self, Arr, Sut};

/// One mock site and the indexer both managers have for it (same id in both).
pub(crate) struct Site {
    pub kind: &'static str,
    pub name: String,
    pub url: String,
    pub id: u64,
}

fn sites() -> Vec<Site> {
    ["json", "html"]
        .iter()
        .enumerate()
        .map(|(n, &kind)| {
            let name = format!("arr{kind}");
            // Own loopback addresses: no other xtask uses 127.0.12.x.
            let url = format!("http://127.0.12.{}:{}/site/{name}/", n + 1, rig::MOCK_PORT);
            Site { kind, name, url, id: n as u64 + 1 }
        })
        .collect()
}

pub(crate) fn api(base: &str, key: &str, method: &str, path: &str, body: Option<&str>) -> Reply {
    http::request(method, &format!("{base}{path}"), &[("X-Api-Key", key), ("Content-Type", "application/json")], body, 120)
        .unwrap_or_else(|e| panic!("{method} {base}{path}: {e}"))
}

pub(crate) fn start_dredgr(sites: &[Site]) -> Sut {
    let dir = rig::run_dir().join("arr/dredgr");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("dredgr dir");
    let indexers: Vec<Value> = sites
        .iter()
        .map(|s| {
            json!({
                "id": s.id,
                "name": s.name,
                "definition": rig::root().join(format!("rig/defs/dredgrbench{}.yml", s.kind)),
                "base_url": s.url,
            })
        })
        .collect();
    let config = json!({
        "listen": format!("127.0.0.1:{}", rig::DREDGR_PORT),
        "api_key": "arrkey0123456789abcdef01",
        "data_dir": dir.join("data"),
        "indexers": indexers,
    });
    let path = dir.join("dredgr.json");
    std::fs::write(&path, serde_json::to_string_pretty(&config).expect("json")).expect("write dredgr config");
    rig::start_dredgr_at(&rig::dredgr_bin(), &path, "arr-dredgr.log")
}

pub(crate) fn start_prowlarr(sites: &[Site]) -> Sut {
    let data = rig::run_dir().join("arr/prowlarr");
    let _ = std::fs::remove_dir_all(&data);
    let defs = data.join("Definitions/Custom");
    std::fs::create_dir_all(&defs).expect("custom definitions dir");
    // Each bench definition with one link per site of its kind (Prowlarr's base URL setting
    // must be one of them).
    for kind in ["json", "html"] {
        let links: String = sites.iter().filter(|s| s.kind == kind).map(|s| format!("  - {}\n", s.url)).collect();
        if links.is_empty() {
            continue;
        }
        let name = format!("dredgrbench{kind}.yml");
        let template = std::fs::read_to_string(rig::root().join("rig/defs").join(&name)).expect("bench definition");
        let text: String = template.lines().map(|l| if l.starts_with("  - http://127.0.0.1:") { links.clone() } else { format!("{l}\n") }).collect();
        assert!(text.contains(&links), "{name}: no link line to replace");
        std::fs::write(defs.join(&name), text).expect("write definition");
    }
    let sut: Sut = rig::start_prowlarr_at(&data).into();
    let base = rig::prowlarr_url("");
    let schema = api(&base, &sut.key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    for s in sites {
        let def = format!("dredgrbench{}", s.kind);
        let mut item = schema.iter().find(|i| i["definitionName"] == def.as_str()).unwrap_or_else(|| panic!("{def} not in Prowlarr's schema")).clone();
        item["enable"] = json!(true);
        item["appProfileId"] = json!(1);
        item["priority"] = json!(25);
        item["name"] = json!(s.name);
        for field in item["fields"].as_array_mut().expect("fields") {
            if field["name"] == "baseUrl" {
                field["value"] = json!(s.url);
            }
        }
        let r = api(&base, &sut.key, "POST", "/api/v1/indexer", Some(&item.to_string()));
        assert_eq!(r.status, 201, "Prowlarr: adding {} failed: {} {:.400}", s.name, r.status, r.body);
        assert_eq!(r.json()["id"].as_u64(), Some(s.id), "Prowlarr gave {} another id", s.name);
    }
    sut
}

/// What one app made of one indexer.
struct Added {
    manager: &'static str,
    status: u16,
    /// The app's id for the new indexer, when it was added.
    id: Option<u64>,
    took: Duration,
    message: String,
}

/// Add a Torznab indexer to the app, pointing at this manager's indexer for the site. The app
/// runs its Test on add; a 201 means it passed.
fn add_to_app(app: &Arr, schema: &[Value], manager: &Sut, s: &Site, categories: Option<&[u32]>) -> Added {
    let mut item = schema.iter().find(|i| i["implementation"] == "Torznab").expect("Torznab in the app's schema").clone();
    let label = if categories.is_some() { "" } else { " default-cats" };
    item["name"] = json!(format!("{} {}{label}", manager.name, s.kind));
    item["enableRss"] = json!(true);
    item["enableAutomaticSearch"] = json!(true);
    item["enableInteractiveSearch"] = json!(true);
    item["priority"] = json!(25);
    // As Prowlarr's app sync writes it: the manager's per-indexer base, `/api` as the path.
    let base_url = format!("{}/{}/", manager.base, s.id);
    for field in item["fields"].as_array_mut().expect("fields") {
        match field["name"].as_str() {
            Some("baseUrl") => field["value"] = json!(base_url),
            Some("apiPath") => field["value"] = json!("/api"),
            Some("apiKey") => field["value"] = json!(manager.key),
            Some("categories") if categories.is_some() => field["value"] = json!(categories),
            _ => {}
        }
    }
    let started = Instant::now();
    let r = api(&app.url(""), &app.key, "POST", "/api/v3/indexer", Some(&item.to_string()));
    let took = started.elapsed();
    let message = if r.status == 201 {
        String::new()
    } else {
        r.json().as_array().map_or_else(
            || format!("{:.300}", r.body),
            |errs| errs.iter().filter_map(|e| e["errorMessage"].as_str()).collect::<Vec<_>>().join(" | "),
        )
    };
    let id = if r.status == 201 { r.json()["id"].as_u64() } else { None };
    Added { manager: manager.name, id, status: r.status, took, message }
}

/// Run an app command (`RssSync`) and wait for it to finish; its wall time and final status.
pub(crate) fn command(app: &Arr, name: &str) -> (Duration, String) {
    let started = Instant::now();
    let r = api(&app.url(""), &app.key, "POST", "/api/v3/command", Some(&json!({"name": name}).to_string()));
    assert_eq!(r.status, 201, "{} {name}: {} {:.300}", app.name, r.status, r.body);
    let id = r.json()["id"].as_u64().expect("command id");
    loop {
        let c = api(&app.url(""), &app.key, "GET", &format!("/api/v3/command/{id}"), None).json();
        let status = c["status"].as_str().unwrap_or("").to_string();
        if matches!(status.as_str(), "completed" | "failed" | "aborted" | "cancelled" | "orphaned") {
            return (started.elapsed(), status);
        }
        assert!(started.elapsed() < Duration::from_secs(300), "{} {name} still {status} after 300 s", app.name);
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The app's debug log (its data directory's `logs/`) from byte `from` on.
fn app_log(app: &Arr, from: u64) -> String {
    let text = std::fs::read(app_log_path(app)).unwrap_or_default();
    String::from_utf8_lossy(&text[(from as usize).min(text.len())..]).into_owned()
}

fn app_log_path(app: &Arr) -> PathBuf {
    app.data.join(format!("logs/{}.debug.txt", app.name))
}

fn app_log_len(app: &Arr) -> u64 {
    std::fs::metadata(app_log_path(app)).map_or(0, |m| m.len())
}

/// What an app's RSS sync over one manager's indexers came to.
struct Sync {
    status: String,
    took: Duration,
    /// "Found N reports" in the app's log: the releases it parsed from every indexer's answer.
    found: Option<u64>,
    /// Requests the app sent to the manager ("Downloading Feed" lines, API key removed by the app).
    requests: Vec<String>,
    site_hits: usize,
}

fn rss_sync(app: &Arr) -> Sync {
    let from = app_log_len(app);
    let mark = log_mark();
    let (took, status) = command(app, "RssSync");
    let site_hits = mock_log_since(mark).len();
    let log = app_log(app, from);
    let found = log.lines().find_map(|l| l.split_once("|Found ")?.1.strip_suffix(" reports")?.parse().ok());
    let requests = log.lines().filter_map(|l| l.split_once("|Downloading Feed ").map(|(_, u)| u.to_string())).collect();
    for l in log.lines().filter(|l| l.contains("|Warn|") || l.contains("|Error|")) {
        eprintln!("    log {}", l.get(..240).unwrap_or(l));
    }
    Sync { status, took, found, requests, site_hits }
}

pub fn run() -> bool {
    rig::ensure_contained();
    let sites = sites();
    let _mock = rig::start_mock();
    for s in &sites {
        set_site(&s.name, json!({"kind": s.kind, "total": 100}));
    }
    let dredgr = start_dredgr(&sites);
    eprintln!("dredgr {} answered /ping after {:.3} s", dredgr.version, dredgr.ready_after.as_secs_f64());
    let prowlarr = start_prowlarr(&sites);
    eprintln!("Prowlarr {} up after {:.1} s; {} indexers added", prowlarr.version, prowlarr.ready_after.as_secs_f64(), sites.len());

    let mut ok = true;
    for name in ["sonarr", "radarr"] {
        let app = rig::start_arr(name, &rig::run_dir().join("arr").join(name), true);
        eprintln!("\n{name} {} answered /ping after {:.1} s", app.version, app.ready_after.as_secs_f64());
        let schema = api(&app.url(""), &app.key, "GET", "/api/v3/indexer/schema", None).json().as_array().cloned().expect("schema array");
        let defaults = schema.iter().find(|i| i["implementation"] == "Torznab").and_then(|i| {
            i["fields"].as_array()?.iter().find(|f| f["name"] == "categories").map(|f| f["value"].to_string())
        });
        eprintln!("  the app's default categories: {}", defaults.as_deref().unwrap_or("?"));
        // As Prowlarr's app sync would write them: the indexer's own categories within the
        // app's (the bench definitions map only TV 5000 and Movies 2000).
        let own: &[u32] = if name == "sonarr" { &[5000] } else { &[2000] };
        let mut outcomes: Vec<(u16, u16, Option<u64>, Vec<String>)> = Vec::new();
        for m in [&dredgr, &prowlarr] {
            let mut ids = Vec::new();
            let mut statuses = Vec::new();
            // Each site with the indexer's categories, then the JSON site once more with the
            // app's defaults (both managers must answer it alike, Test passed or not).
            for (s, cats) in sites.iter().map(|s| (s, Some(own))).chain(sites.first().map(|s| (s, None))) {
                let mark = log_mark();
                let a = add_to_app(&app, &schema, m, s, cats);
                let hits: Vec<String> = mock_log_since(mark).iter().map(|e| e["uri"].as_str().unwrap_or("").to_string()).collect();
                eprintln!(
                    "  add {:8} {:4}{}: {} in {:6.1} ms{}; site hit {} time(s){}",
                    a.manager,
                    s.kind,
                    if cats.is_some() { "" } else { " (app's default categories)" },
                    a.status,
                    a.took.as_secs_f64() * 1e3,
                    if a.message.is_empty() { String::new() } else { format!(" ({})", a.message) },
                    hits.len(),
                    hits.first().map(|u| format!(": {u}")).unwrap_or_default(),
                );
                statuses.push(a.status);
                if cats.is_some() {
                    ok &= a.status == 201;
                    ids.extend(a.id);
                } else if let Some(id) = a.id {
                    // Kept out of the RSS sync: it would fetch the JSON site twice.
                    let r = api(&app.url(""), &app.key, "DELETE", &format!("/api/v3/indexer/{id}"), None);
                    assert_eq!(r.status, 200, "{name}: delete indexer {id}: {} {:.200}", r.status, r.body);
                }
            }
            // The app spaces requests to one indexer 2 s apart; the Test just used each.
            std::thread::sleep(Duration::from_millis(2100));
            let sync = rss_sync(&app);
            eprintln!(
                "  RssSync over {}'s indexers: {} in {:.1} ms; {} report(s) found; {} site request(s)",
                m.name,
                sync.status,
                sync.took.as_secs_f64() * 1e3,
                sync.found.map_or("no".into(), |n| n.to_string()),
                sync.site_hits
            );
            for r in &sync.requests {
                eprintln!("    {r}");
            }
            ok &= sync.status == "completed" && sync.found.is_some_and(|n| n > 0) && sync.site_hits == sites.len();
            let r = api(&app.url(""), &app.key, "GET", "/api/v3/indexerstatus", None);
            let failures: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
            if failures.as_array().is_some_and(|a| !a.is_empty()) {
                eprintln!("  indexer failures recorded by {name}: {failures}");
                ok = false;
            }
            for id in ids {
                let r = api(&app.url(""), &app.key, "DELETE", &format!("/api/v3/indexer/{id}"), None);
                assert_eq!(r.status, 200, "{name}: delete indexer {id}: {} {:.200}", r.status, r.body);
            }
            // The requests with the manager's own address taken out, to compare between managers.
            let requests = sync.requests.iter().map(|u| u.replace(&m.base, "{manager}")).collect();
            outcomes.push((statuses[0], statuses[statuses.len() - 1], sync.found, requests));
        }
        let (d, p) = (&outcomes[0], &outcomes[1]);
        if d.1 != p.1 {
            eprintln!("  DIFFERENT: with the app's default categories dredgr's Test gave {}, Prowlarr's {}", d.1, p.1);
            ok = false;
        }
        if d.2 != p.2 {
            eprintln!("  DIFFERENT: {name} found {:?} reports through dredgr, {:?} through Prowlarr", d.2, p.2);
            ok = false;
        }
        if d.3 != p.3 {
            eprintln!("  DIFFERENT requests: dredgr {:?}, Prowlarr {:?}", d.3, p.3);
            ok = false;
        }
    }
    eprintln!(
        "\narr: {}",
        if ok { "every Test passed, every RSS sync completed, dredgr and Prowlarr gave each app the same" } else { "FAILED (see above)" }
    );
    ok
}
