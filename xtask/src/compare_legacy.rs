//! `cargo xt compare legacy`: what the pinned Prowlarr does with an indexer saved at one
//! of its site's old addresses (a definition's `legacylinks`, a native tracker's `LegacyUrls`):
//! where its requests go, what its API and its database say the address is, and when that
//! changes.
//!
//! Every site is played by the mock at its own host (HTTPS from the rig's CA, reached through
//! Prowlarr's global proxy, the mock's HTTP proxy at 127.0.21.1, as `compare presets` does), so
//! the host a request reaches is the address Prowlarr used. Every host a case could reach has a
//! site of its own name, so the mock's log says which one was asked.
//!
//! Cases, each its own indexer, in groups run at once (cases in a group share hosts, so they run
//! in turn): [`DEF`], a definition with two `links` and four `legacylinks`, added at each of its
//! addresses written in several ways (as listed, the slash added or dropped, another letter
//! case, a path, an address in neither list); every native tracker whose schema lists
//! `legacyUrls`, added at each of them. Each case: the add as a user makes it (Prowlarr's
//! test, `forceSave` when the test refuses), the indexer as the API shows it, a search, the
//! details link of its first release. Then [`MOVE`]: an indexer at the definition's only link,
//! searched; the file changed so that link becomes a legacy link of a new one; Prowlarr
//! restarted; searched again. After the restart every indexer as the API shows it and as its
//! database row holds it, then the stored item saved back unchanged (a user's save) and the row
//! again. Before that restart a FileList row is set back to a legacy address (an older
//! Prowlarr's or a restored backup's row): shown and searched after it.
//!
//! Written to `verify/golden/<prowlarr>/legacy/legacy.json`. Nothing leaves loopback; the run
//! happens inside the rig namespace.

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use crate::compare::{api, mock, mock_log, mock_seq};
use crate::compare_native::{Step, TRACKERS, with_base};
use crate::http;
use crate::rig;

/// The mock proxy Prowlarr's global proxy and Jackett's point at.
pub(crate) const PROXY: &str = "127.0.21.1";
const SPACING: Duration = Duration::from_millis(2100);

/// The probe definition's id, links and legacy links.
pub const DEF: &str = "dredgrlegacy";
pub const DEF_LINKS: &[&str] = &["https://new.legacyprobe.test/", "https://alt.legacyprobe.test/"];
pub const DEF_LEGACY: &[&str] = &[
    "https://old.legacyprobe.test/",
    "https://older.legacyprobe.test",
    "http://plain.legacyprobe.test/",
    "https://path.legacyprobe.test/sub/",
];
/// The base URLs [`DEF`] is added at: (case, base URL).
pub const DEF_CASES: &[(&str, &str)] = &[
    ("current", "https://new.legacyprobe.test/"),
    ("second", "https://alt.legacyprobe.test/"),
    ("legacy", "https://old.legacyprobe.test/"),
    ("legacy-slash-dropped", "https://old.legacyprobe.test"),
    ("legacy-case", "https://OLD.legacyprobe.test/"),
    ("legacy-listed-bare", "https://older.legacyprobe.test"),
    ("legacy-listed-bare-slash", "https://older.legacyprobe.test/"),
    ("legacy-http", "http://plain.legacyprobe.test/"),
    ("legacy-http-as-https", "https://plain.legacyprobe.test/"),
    ("legacy-path", "https://path.legacyprobe.test/sub/"),
    ("neither", "https://other.legacyprobe.test/"),
];
/// The moved definition: its link before, and its link after (the old one then legacy).
pub const MOVE: &str = "dredgrlegacymove";
pub const MOVE_BEFORE: &str = "https://first.legacymove.test/";
pub const MOVE_AFTER: &str = "https://second.legacymove.test/";

/// A JSON definition at `links` with `legacy` links; its details link is the site link.
pub fn definition(id: &str, links: &[&str], legacy: &[&str]) -> String {
    let list = |l: &[&str]| l.iter().map(|u| format!("  - {u}\n")).collect::<String>();
    let legacy = if legacy.is_empty() { String::new() } else { format!("legacylinks:\n{}", list(legacy)) };
    format!(
        "---\nid: {id}\nname: {id} name\ndescription: \"legacy links probe\"\nlanguage: en-US\ntype: public\nencoding: UTF-8\nlinks:\n{}{legacy}\n\
         caps:\n  categorymappings:\n    - {{id: 1, cat: Movies, desc: \"Movies\"}}\n  modes:\n    search: [q]\n\n\
         settings: []\n\n\
         search:\n  paths:\n    - path: api/torrents\n      response:\n        type: json\n  inputs:\n    q: \"{{{{ .Keywords }}}}\"\n\
         \n  rows:\n    selector: data\n  fields:\n    category:\n      selector: category_id\n    title:\n      selector: name\n    _id:\n      selector: id\n\
         \x20   details:\n      text: \"{{{{ .Config.sitelink }}}}details/{{{{ .Result._id }}}}\"\n\
         \x20   download:\n      text: \"{{{{ .Config.sitelink }}}}download/{{{{ .Result._id }}}}.torrent\"\n\
         \x20   size:\n      selector: size\n    seeders:\n      selector: seeders\n    leechers:\n      selector: leechers\n    date:\n      selector: created_unix\n",
        list(links)
    )
}

/// The host of an address, lower case.
fn host(url: &str) -> String {
    url.split("://").nth(1).and_then(|r| r.split('/').next()).expect("absolute URL").to_ascii_lowercase()
}

/// The mock site name of a host in a group.
fn site_name(group: &str, host: &str) -> String {
    format!("lg-{group}-{}", host.replace('.', "-"))
}

/// The host settings with the global proxy at the mock's HTTP proxy.
pub(crate) fn proxy_settings(key: &str) {
    let mut h = api(key, "GET", "/api/v1/config/host", None).json();
    h["proxyEnabled"] = json!(true);
    h["proxyType"] = json!("http");
    h["proxyHostname"] = json!(PROXY);
    h["proxyPort"] = json!(rig::MOCK_PROXY_PORT);
    h["proxyUsername"] = json!("");
    h["proxyPassword"] = json!("");
    h["proxyBypassFilter"] = json!("127.0.0.1");
    h["proxyBypassLocalAddresses"] = json!(true);
    let r = api(key, "PUT", "/api/v1/config/host", Some(&h.to_string()));
    assert!(r.status == 200 || r.status == 202, "Prowlarr refused its host settings: {} {}", r.status, r.body);
}

fn errors(body: &str) -> Value {
    match serde_json::from_str::<Value>(body) {
        Ok(Value::Array(a)) => Value::Array(
            a.iter().map(|e| json!({"propertyName": e["propertyName"], "errorMessage": e["errorMessage"]})).collect(),
        ),
        Ok(v) => v.get("message").cloned().unwrap_or(v),
        Err(_) => json!(body),
    }
}

/// A field's value in an indexer item.
fn field(item: &Value, name: &str) -> Value {
    item["fields"]
        .as_array()
        .and_then(|f| f.iter().find(|f| f["name"] == name))
        .and_then(|f| f.get("value").cloned())
        .unwrap_or(Value::Null)
}

fn set_field(item: &mut Value, name: &str, value: Value) {
    let f = item["fields"]
        .as_array_mut()
        .expect("fields")
        .iter_mut()
        .find(|f| f["name"] == name)
        .unwrap_or_else(|| panic!("no field {name}"));
    f["value"] = value;
}

/// The requests of a group's sites since `seq`: (site's host, method, path with query, via).
fn reached(group: &str, hosts: &[String], seq: u64) -> Vec<Value> {
    let mut out = Vec::new();
    for h in hosts {
        for e in mock_log(&site_name(group, h), seq) {
            let uri = e["uri"].as_str().unwrap_or("");
            let path = if uri.starts_with('/') {
                uri.to_string()
            } else {
                uri.splitn(4, '/').nth(3).map_or("/".into(), |p| format!("/{p}"))
            };
            out.push(json!({"seq": e["seq"], "host": h, "tls": e["tls"].as_bool().unwrap_or(false), "method": e["method"], "path": path, "via": e["via"]}));
        }
    }
    out.sort_by_key(|e| e["seq"].as_u64());
    for e in &mut out {
        e.as_object_mut().expect("entry").remove("seq");
    }
    out
}

/// The `<comments>` (details) links of a feed, in order.
fn details(feed: &str) -> Vec<String> {
    feed.split("<comments>")
        .skip(1)
        .filter_map(|c| c.split("</comments>").next().map(|l| l.replace("&amp;", "&")))
        .collect()
}

/// One case: added at `base`, shown, searched.
fn record_case(
    key: &str,
    group: &str,
    hosts: &[String],
    case: &str,
    mut item: Value,
    base: &str,
    search: &str,
) -> Value {
    item["name"] = json!(format!("{group}-{case}"));
    item["enable"] = json!(true);
    item["appProfileId"] = json!(1);
    item["priority"] = json!(25);
    set_field(&mut item, "baseUrl", json!(base));
    let mut doc = json!({"case": case, "baseUrl": base});
    let seq = mock_seq();
    let r = api(key, "POST", "/api/v1/indexer", Some(&item.to_string()));
    std::thread::sleep(Duration::from_millis(300));
    doc["add"] = json!({"status": r.status, "errors": if r.status == 201 { Value::Null } else { errors(&r.body) }, "reached": reached(group, hosts, seq)});
    let r = if r.status == 201 {
        r
    } else {
        std::thread::sleep(SPACING);
        let seq = mock_seq();
        let f = api(key, "POST", "/api/v1/indexer?forceSave=true", Some(&item.to_string()));
        std::thread::sleep(Duration::from_millis(300));
        doc["forced_add"] = json!({"status": f.status, "errors": if f.status == 201 { Value::Null } else { errors(&f.body) }, "reached": reached(group, hosts, seq)});
        if f.status != 201 {
            return doc;
        }
        f
    };
    let id = r.json()["id"].as_u64().expect("id");
    doc["indexer_id"] = json!(id);
    let stored = api(key, "GET", &format!("/api/v1/indexer/{id}"), None).json();
    doc["shown"] = json!({"baseUrl": field(&stored, "baseUrl"), "indexerUrls": stored["indexerUrls"], "legacyUrls": stored["legacyUrls"]});
    std::thread::sleep(SPACING);
    let seq = mock_seq();
    let reply = http::get(&rig::prowlarr_url(&format!("/{id}/api?{search}&apikey={key}")), 120)
        .unwrap_or_else(|e| panic!("{group}-{case}: {e}"));
    std::thread::sleep(Duration::from_millis(300));
    doc["search"] = json!({"query": search, "status": reply.status, "reached": reached(group, hosts, seq), "details": details(&reply.body).into_iter().take(1).collect::<Vec<_>>(),
        "body": if reply.status == 200 { Value::Null } else { json!(reply.body.replace(key, "{APIKEY}")) }});
    std::thread::sleep(SPACING);
    doc
}

/// The definition probe's sites: the generated JSON pages at every host it may reach.
fn def_sites(group: &str, hosts: &[String]) {
    for h in hosts {
        let r = mock(
            "PUT",
            &format!("/__mock/sites/{}", site_name(group, h)),
            Some(&json!({"kind": "json", "total": 2, "host": h}).to_string()),
        );
        assert_eq!(r.status, 200, "mock refused the site at {h}: {}", r.body);
    }
}

/// The indexer rows of Prowlarr's database: id, the base URL its settings hold.
fn rows(data: &Path) -> Value {
    let out = std::process::Command::new("sqlite3")
        .arg("-json")
        .arg(data.join("prowlarr.db"))
        .arg("SELECT Id, Settings FROM Indexers ORDER BY Id")
        .output()
        .expect("sqlite3");
    assert!(out.status.success(), "sqlite3: {}", String::from_utf8_lossy(&out.stderr));
    let rows: Value = serde_json::from_slice(&out.stdout).unwrap_or(json!([]));
    Value::Array(
        rows.as_array()
            .expect("rows")
            .iter()
            .map(|r| {
                let s: Value = serde_json::from_str(r["Settings"].as_str().unwrap_or("{}")).unwrap_or(Value::Null);
                json!({"id": r["Id"], "baseUrl": s["baseUrl"]})
            })
            .collect(),
    )
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/legacy"));
    std::fs::create_dir_all(&dir).expect("golden dir");
    let data = rig::run_dir().join("prowlarr-legacy");
    let _ = std::fs::remove_dir_all(&data);
    let custom = data.join("Definitions/Custom");
    std::fs::create_dir_all(&custom).expect("custom definitions");
    std::fs::write(custom.join(format!("{DEF}.yml")), definition(DEF, DEF_LINKS, DEF_LEGACY)).expect("definition");
    std::fs::write(custom.join(format!("{MOVE}.yml")), definition(MOVE, &[MOVE_BEFORE], &[])).expect("definition");
    let mut prowlarr = rig::start_prowlarr_for_cases(&data);
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let key = prowlarr.key.clone();
    proxy_settings(&key);
    let schema = api(&key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    let item_of = |pick: &dyn Fn(&Value) -> bool, what: &str| {
        schema.iter().find(|i| pick(i)).unwrap_or_else(|| panic!("{what} is not in Prowlarr's schema")).clone()
    };

    struct Group {
        name: String,
        item: Value,
        hosts: Vec<String>,
        cases: Vec<(String, String)>,
        site: Option<Value>,
        search: &'static str,
    }
    let mut groups = Vec::new();
    let def_item = item_of(&|i| i["definitionName"] == DEF, DEF);
    let mut hosts: Vec<String> =
        DEF_LINKS.iter().chain(DEF_LEGACY).chain(DEF_CASES.iter().map(|(_, b)| b)).map(|u| host(u)).collect();
    hosts.sort();
    hosts.dedup();
    groups.push(Group {
        name: "def".into(),
        item: def_item,
        hosts,
        cases: DEF_CASES.iter().map(|(c, b)| ((*c).to_string(), (*b).to_string())).collect(),
        site: None,
        search: "t=search&q=probe",
    });
    let mut natives = Vec::new();
    for t in TRACKERS {
        let item = item_of(&|i| i["implementation"] == t.implementation, t.implementation);
        let legacy: Vec<String> = item["legacyUrls"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|u| u.as_str().map(str::to_string))
            .collect();
        let links: Vec<String> = item["indexerUrls"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|u| u.as_str().map(str::to_string))
            .collect();
        natives.push(
            json!({"tracker": t.name, "implementation": t.implementation, "indexerUrls": links, "legacyUrls": legacy}),
        );
        if legacy.is_empty() {
            continue;
        }
        let first = crate::compare_native::stored_groups(&crate::compare_native::golden_dir(), t.name)
            .into_iter()
            .next()
            .expect("a group");
        let mut item = item;
        for (k, v) in &first.settings {
            set_field(&mut item, k, v.clone());
        }
        let site = first
            .steps
            .iter()
            .find_map(|s| if let Step::Site { site } = s { Some(site.clone()) } else { None })
            .expect("a site step");
        let mut hosts: Vec<String> = links.iter().chain(&legacy).map(|u| host(u)).collect();
        hosts.extend(crate::compare_native::fixed_api(t.name).map(str::to_string));
        hosts.sort();
        hosts.dedup();
        let mut cases: Vec<(String, String)> =
            legacy.iter().enumerate().map(|(n, u)| (format!("legacy{n}"), u.clone())).collect();
        // Whether a native tracker matches as a definition does: its first legacy address with
        // the host in capitals, and with the slash added or dropped.
        let l = &legacy[0];
        let upper = l.replacen(&host(l), &host(l).to_ascii_uppercase(), 1);
        let slash = if l.ends_with('/') { l.trim_end_matches('/').to_string() } else { format!("{l}/") };
        cases.push(("legacy0-case".into(), upper));
        if !links.contains(&slash) {
            cases.push(("legacy0-slash".into(), slash));
        }
        groups.push(Group { name: t.name.to_string(), item, hosts, cases, site: Some(site), search: "t=search" });
    }
    for g in &groups {
        match &g.site {
            None => def_sites(&g.name, &g.hosts),
            Some(model) => {
                for h in &g.hosts {
                    let mut cfg: Value = serde_json::from_str(&with_base(&model.to_string(), &format!("https://{h}/")))
                        .expect("site JSON");
                    cfg["host"] = json!(h);
                    let r = mock("PUT", &format!("/__mock/sites/{}", site_name(&g.name, h)), Some(&cfg.to_string()));
                    assert_eq!(r.status, 200, "mock refused the site of {} at {h}: {}", g.name, r.body);
                }
            }
        }
    }
    let threads = rig::record_threads(groups.len());
    let started = std::time::Instant::now();
    let docs: Vec<Value> = crate::corpus_search::par_map(&groups, threads, |g| {
        let cases: Vec<Value> =
            g.cases.iter().map(|(c, b)| record_case(&key, &g.name, &g.hosts, c, g.item.clone(), b, g.search)).collect();
        json!({"group": g.name, "hosts": g.hosts, "cases": cases})
    });
    eprintln!("{} groups in {:.0} s ({threads} at once)", docs.len(), started.elapsed().as_secs_f64());

    let move_hosts = vec![host(MOVE_BEFORE), host(MOVE_AFTER)];
    def_sites("move", &move_hosts);
    let move_item = item_of(&|i| i["definitionName"] == MOVE, MOVE);
    let before = record_case(&key, "move", &move_hosts, "before", move_item, MOVE_BEFORE, "t=search&q=probe");
    let move_id = before["indexer_id"].as_u64().expect("the moved indexer");
    prowlarr.proc.stop();
    std::fs::write(custom.join(format!("{MOVE}.yml")), definition(MOVE, &[MOVE_AFTER], &[MOVE_BEFORE]))
        .expect("definition");
    let rows_before_restart = rows(&data);
    // A native tracker's row at a legacy address, as an older Prowlarr or a restored backup
    // leaves it: written while Prowlarr is stopped.
    let planted = docs
        .iter()
        .flat_map(|g| g["cases"].as_array().expect("cases").iter().map(move |c| (g, c)))
        .find(|(g, c)| g["group"] == "filelist" && c["baseUrl"] == "https://filelist.ro/")
        .map(|(_, c)| c["indexer_id"].as_u64().expect("id"))
        .expect("the FileList case at filelist.ro");
    let sql = format!(
        "UPDATE Indexers SET Settings = json_set(Settings, '$.baseUrl', 'https://filelist.ro/') WHERE Id = {planted}"
    );
    let out = std::process::Command::new("sqlite3").arg(data.join("prowlarr.db")).arg(&sql).output().expect("sqlite3");
    assert!(out.status.success(), "sqlite3: {}", String::from_utf8_lossy(&out.stderr));
    let prowlarr = rig::start_prowlarr_at(&data);
    let key2 = prowlarr.key.clone();
    assert_eq!(key, key2, "the API key changed over the restart");
    let mut after = json!({});
    let stored = api(&key, "GET", &format!("/api/v1/indexer/{move_id}"), None).json();
    after["shown"] = json!({"baseUrl": field(&stored, "baseUrl"), "indexerUrls": stored["indexerUrls"], "legacyUrls": stored["legacyUrls"]});
    let seq = mock_seq();
    let reply = http::get(&rig::prowlarr_url(&format!("/{move_id}/api?t=search&q=probe&apikey={key}")), 120)
        .expect("search after the move");
    std::thread::sleep(Duration::from_millis(300));
    after["search"] = json!({"status": reply.status, "reached": reached("move", &move_hosts, seq), "details": details(&reply.body).into_iter().take(1).collect::<Vec<_>>()});

    let filelist_hosts: Vec<String> =
        groups.iter().find(|g| g.name == "filelist").expect("filelist group").hosts.clone();
    let mut planted_doc = json!({"id": planted, "row": "https://filelist.ro/"});
    let stored = api(&key, "GET", &format!("/api/v1/indexer/{planted}"), None).json();
    planted_doc["shown"] = field(&stored, "baseUrl");
    let seq = mock_seq();
    let reply = http::get(&rig::prowlarr_url(&format!("/{planted}/api?t=search&apikey={key}")), 120)
        .expect("search of the planted row");
    std::thread::sleep(Duration::from_millis(300));
    planted_doc["search"] = json!({"status": reply.status, "reached": reached("filelist", &filelist_hosts, seq), "details": details(&reply.body).into_iter().take(1).collect::<Vec<_>>()});
    let planted_doc = planted_doc;

    let ids: Vec<(u64, String)> = api(&key, "GET", "/api/v1/indexer", None)
        .json()
        .as_array()
        .expect("indexers")
        .iter()
        .map(|i| (i["id"].as_u64().expect("id"), i["name"].as_str().unwrap_or("").to_string()))
        .collect();
    let rows_after_restart = rows(&data);
    let mut shown = Vec::new();
    for (id, name) in &ids {
        let item = api(&key, "GET", &format!("/api/v1/indexer/{id}"), None).json();
        shown.push(json!({"id": id, "name": name, "baseUrl": field(&item, "baseUrl")}));
        let r = api(&key, "PUT", &format!("/api/v1/indexer/{id}?forceSave=true"), Some(&item.to_string()));
        assert!(r.status == 202 || r.status == 200, "saving {name}: {} {}", r.status, r.body);
    }
    let rows_after_save = rows(&data);
    let mut prowlarr = prowlarr;
    prowlarr.proc.stop();

    let doc = json!({
        "prowlarr": version,
        "about": "Prowlarr's handling of an indexer at a legacy address: sites at their own hosts behind the global proxy (see xtask/src/compare_legacy.rs)",
        "definition": {"id": DEF, "links": DEF_LINKS, "legacylinks": DEF_LEGACY},
        "natives": natives,
        "groups": docs,
        "planted_native": planted_doc,
        "move": {"id": MOVE, "before_link": MOVE_BEFORE, "after_link": MOVE_AFTER, "before": before, "after_restart": after},
        "after_restart": {"ids": ids.iter().map(|(i, n)| json!([i, n])).collect::<Vec<_>>(), "rows_before_restart": rows_before_restart, "rows": rows_after_restart, "shown": shown, "rows_after_save": rows_after_save},
    });
    let text = serde_json::to_string_pretty(&doc).expect("json").replace(&key, "{APIKEY}");
    std::fs::write(dir.join("legacy.json"), text + "\n").expect("write golden");
    for g in doc["groups"].as_array().expect("groups") {
        for c in g["cases"].as_array().expect("cases") {
            let hosts = |v: &Value| {
                v["reached"].as_array().map(|a| {
                    a.iter().map(|e| e["host"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>().join(",")
                })
            };
            println!(
                "{:<12} {:<26} {:<42} add {} {:?} | shown {} | search {} {:?} {}",
                g["group"].as_str().unwrap_or(""),
                c["case"].as_str().unwrap_or(""),
                c["baseUrl"].as_str().unwrap_or(""),
                c["add"]["status"],
                hosts(&c["add"]),
                c["shown"]["baseUrl"],
                c["search"]["status"],
                hosts(&c["search"]),
                c["search"]["details"]
            );
        }
    }
    println!("move: before {:?}, after {}", doc["move"]["before"]["search"]["reached"], doc["move"]["after_restart"]);
    println!("\nProwlarr's answers are in {}", dir.display());
    true
}

/// Prowlarr's answers as recorded (`cargo xt compare legacy`), and dredgr's rule against them:
/// every case's requests reach the host dredgr's current link names.
#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::{DEF, DEF_LEGACY, DEF_LINKS, MOVE, MOVE_AFTER, MOVE_BEFORE, definition, host};
    use crate::rig;
    use dredgr_engine::definition::current_link;

    fn golden() -> Value {
        let version = rig::pin("PROWLARR_VERSION");
        let path = rig::root().join(format!("verify/golden/prowlarr-{version}/legacy/legacy.json"));
        serde_json::from_str(
            &std::fs::read_to_string(&path)
                .unwrap_or_else(|_| panic!("{} is missing: run `cargo xt compare legacy`", path.display())),
        )
        .expect("json")
    }

    /// The hosts a step's requests reached, deduplicated.
    fn reached(step: &Value) -> Vec<String> {
        let mut h: Vec<String> = step["reached"]
            .as_array()
            .expect("reached")
            .iter()
            .map(|e| e["host"].as_str().expect("host").to_string())
            .collect();
        h.dedup();
        h
    }

    /// The site link dredgr compiles for a definition at `base` (`indexer::compile`'s rule).
    fn sitelink(text: &str, base: &str) -> String {
        let def = dredgr_engine::definition::load(text).definition.expect("the probe definition loads");
        let mut s = current_link(base, &def.links, &def.legacy_links).to_string();
        if !s.ends_with('/') {
            s.push('/');
        }
        s
    }

    /// A definition at exactly one of its `legacylinks` goes to its first link (the add's test,
    /// searches, details links); any other address, a legacy one written another way included
    /// (letter case, the slash, the scheme), as it is. The address shown and stored stays as
    /// written, after a restart and a save too.
    #[test]
    fn definitions_go_to_the_first_link_from_an_exact_legacy_link() {
        let g = golden();
        let text = definition(DEF, DEF_LINKS, DEF_LEGACY);
        let group = g["groups"].as_array().unwrap().iter().find(|g| g["group"] == "def").expect("def group");
        for c in group["cases"].as_array().unwrap() {
            let base = c["baseUrl"].as_str().unwrap();
            let link = sitelink(&text, base);
            assert_eq!(reached(&c["add"]), [host(&link)], "{}: the add's test", c["case"]);
            assert_eq!(reached(&c["search"]), [host(&link)], "{}: the search", c["case"]);
            assert_eq!(c["shown"]["baseUrl"], base, "{}: shown as written", c["case"]);
            // The details link: Prowlarr's site link has no slash added (`legacy-slash-dropped`:
            // `https://old.legacyprobe.testdetails/1`); dredgr's has (EXPLAINED
            // `sitelink-slash-added`).
            // Prowlarr writes the host in lower case (`legacy-case`); the same host.
            let lower_host = |u: &str| u.replacen(&u.split('/').nth(2).unwrap().to_string(), &host(u), 1);
            let details = c["search"]["details"][0].as_str().unwrap();
            if base.ends_with('/') || DEF_LEGACY.contains(&base) {
                assert_eq!(details, lower_host(&format!("{link}details/1")), "{}", c["case"]);
            } else {
                assert_eq!(details, format!("{base}details/1"), "{}", c["case"]);
            }
        }
        let rows = &g["after_restart"]["rows_after_save"];
        for c in group["cases"].as_array().unwrap() {
            let row = rows.as_array().unwrap().iter().find(|r| r["id"] == c["indexer_id"]).expect("row");
            assert_eq!(row["baseUrl"], c["baseUrl"], "{}: the row keeps the address", c["case"]);
        }
    }

    /// Native trackers whose first link is another in Prowlarr: (tracker, Prowlarr's), where an
    /// indexer at a legacy address goes there and to dredgr's first link in dredgr
    /// (`verify/EXPLAINED.toml` `revolutiontt-revopeers`).
    const MOVED_ELSEWHERE: &[(&str, &str)] = &[("revolutiontt", "https://revott.me/")];

    /// Native trackers that ask the site nothing for a search without a term (the case's search
    /// has none), in Prowlarr and in dredgr (`dredgr-native/src/torrentscsv.rs`).
    const ASK_NOTHING_WITHOUT_A_TERM: &[&str] = &["torrentscsv"];

    /// Native trackers whose requests Prowlarr makes by joining the indexer's address and the
    /// path without a slash: at an address without its trailing slash (not one of the legacy
    /// ones, which go to the first link) the add fails asking a host such as
    /// `www.shazbat.tvtorrents` (its log), where dredgr adds the slash
    /// (`verify/EXPLAINED.toml` `native-base-without-slash`).
    const JOINED_WITHOUT_SLASH: &[&str] = &["shazbat", "dicmusic", "revolutiontt", "retroflix", "speedapp"];

    /// Addresses a native tracker's site left after the pinned Prowlarr was made, which dredgr
    /// lists as legacy and Prowlarr does not (`verify/EXPLAINED.toml` `rutracker-nl-legacy`,
    /// `revolutiontt-revopeers`): (tracker, address).
    const LEGACY_AHEAD_OF_PROWLARR: &[(&str, &str)] = &[
        ("rutracker", "https://rutracker.nl/"),
        ("revolutiontt", "https://revott.me/"),
        ("revolutiontt", "https://www.gimmepeers.com/"),
    ];

    /// The same rule for native trackers, with the legacy addresses Prowlarr's schema lists,
    /// which dredgr's specs must list alike; an address in an older row is kept and shown, its
    /// requests going to the first link (a native add alone stores the first link: EXPLAINED
    /// `native-legacy-address-kept`).
    #[test]
    fn native_trackers_follow_the_same_rule() {
        let g = golden();
        for n in g["natives"].as_array().unwrap() {
            let spec = dredgr_native::spec(n["tracker"].as_str().unwrap()).expect("a native tracker");
            let mut legacy: Vec<&str> =
                n["legacyUrls"].as_array().unwrap().iter().map(|u| u.as_str().unwrap()).collect();
            for &(_, moved) in LEGACY_AHEAD_OF_PROWLARR.iter().filter(|(id, _)| *id == spec.id) {
                assert!(
                    !legacy.contains(&moved),
                    "{}: in LEGACY_AHEAD_OF_PROWLARR, but Prowlarr has {moved} as legacy too",
                    spec.id
                );
                legacy.push(moved);
            }
            let mut ours = spec.legacy.to_vec();
            ours.sort_unstable();
            legacy.sort_unstable();
            assert_eq!(ours, legacy, "{}: the legacy addresses", spec.id);
        }
        for group in g["groups"].as_array().unwrap().iter().filter(|g| g["group"] != "def") {
            let name = group["group"].as_str().unwrap();
            let spec = dredgr_native::spec(name).expect("a native tracker");
            let first = crate::compare_native::stored_groups(&crate::compare_native::golden_dir(), name)
                .into_iter()
                .next()
                .expect("a group");
            let settings = crate::compare_native::replay::settings(&first, spec);
            for c in group["cases"].as_array().unwrap() {
                let base = c["baseUrl"].as_str().unwrap();
                let native = dredgr_native::Native::new(spec.id, base, &settings)
                    .unwrap_or_else(|e| panic!("{name} {}: {e}", c["case"]));
                if JOINED_WITHOUT_SLASH.contains(&name) && !base.ends_with('/') && !spec.legacy.contains(&base) {
                    assert!(
                        c["add"]["status"] == 400 && reached(&c["add"]).is_empty(),
                        "{name} {}: in JOINED_WITHOUT_SLASH, but Prowlarr's add reached the site",
                        c["case"]
                    );
                    assert_eq!(native.base_url(), format!("{base}/"), "{name} {}: dredgr adds the slash", c["case"]);
                    continue;
                }
                // Where a legacy address goes: the first link, Prowlarr's where dredgr's is another.
                let first =
                    MOVED_ELSEWHERE.iter().find(|(id, _)| *id == name).map_or(spec.links[0], |(_, theirs)| *theirs);
                let ours = if native.base_url() == spec.links[0] { first } else { native.base_url() };
                let asked = crate::compare_native::fixed_api(name).map_or_else(|| host(ours), str::to_string);
                assert_eq!(reached(&c["add"]), [asked.as_str()], "{name} {}: the add's test", c["case"]);
                let searched: &[&str] =
                    if ASK_NOTHING_WITHOUT_A_TERM.contains(&name) { &[] } else { &[asked.as_str()] };
                assert_eq!(reached(&c["search"]), searched, "{name} {}: the search", c["case"]);
                let exact = spec.legacy.contains(&base);
                assert_eq!(
                    c["shown"]["baseUrl"].as_str().unwrap(),
                    if exact { first } else { base },
                    "{name} {}: Prowlarr's add",
                    c["case"]
                );
            }
        }
        let p = &g["planted_native"];
        assert_eq!(
            (p["row"].as_str(), p["shown"].as_str()),
            (Some("https://filelist.ro/"), Some("https://filelist.ro/"))
        );
        assert_eq!(reached(&p["search"]), ["filelist.io"]);
        let row =
            g["after_restart"]["rows_after_save"].as_array().unwrap().iter().find(|r| r["id"] == p["id"]).expect("row");
        assert_eq!(row["baseUrl"], "https://filelist.ro/", "a save keeps the older row's address");
    }

    /// A definition whose link becomes a legacy link of a new one: the indexer at the old link
    /// goes to the new one once the changed file is read (here at the restart), its address
    /// shown as before.
    #[test]
    fn a_moved_definition_takes_its_indexer_along() {
        let g = golden();
        let m = &g["move"];
        assert_eq!(reached(&m["before"]["search"]), [host(MOVE_BEFORE)]);
        let after = definition(MOVE, &[MOVE_AFTER], &[MOVE_BEFORE]);
        assert_eq!(reached(&m["after_restart"]["search"]), [host(&sitelink(&after, MOVE_BEFORE))]);
        assert_eq!(m["after_restart"]["shown"]["baseUrl"], MOVE_BEFORE);
    }
}
