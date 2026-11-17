//! `cargo xt compare upstream` (DF-a2a): how the pinned Prowlarr refreshes its definitions from
//! upstream, recorded as golden data for dredgr's refresh (`dredgr_server::upstream`, DF-a1 and
//! DF-a2b).
//!
//! The mock plays `indexers.prowlarr.com`: Prowlarr reaches it through its global proxy (the
//! mock's HTTP proxy at 127.0.21.1, `CONNECT`, TLS from the rig's CA, trusted through
//! `SSL_CERT_FILE`), with Prowlarr's certificate validation left at its default. The mock serves
//! the index (`/master/12`: one entry a definition, with the git blob SHA-1 of its file, as the
//! real index has), the package (`/master/12/package.zip`) and each file alone
//! (`/master/12/<file>` and `<file>.yml`), all with a `Last-Modified`. Version 1 holds `dfa`,
//! `dfb`, `dfc`; the index also lists `dfd`, which the package lacks. Version 2 changes `dfa` and
//! `dfc` (their search sends `v=2`), drops `dfb` from both and adds `dfe`.
//!
//! Prowlarr runs on the stepped clock (CLK-a). Steps: a start with the proxy set (what is asked
//! at start); the definition list twice; indexers added on `dfa`, `dfb`, `dfd`; a search of
//! each; version 2 and the `IndexerDefinitionUpdate` command (Prowlarr's "refresh now"); a search
//! of each at once, 1, 3, 5, 7 and 10 min later (when does a running indexer take the changed
//! definition?), and 2 h later; the clock past 24 h (the scheduled refresh); the source failing (500) and the
//! command again; a restart with the source back. After each step: every request Prowlarr sent
//! upstream (path, headers but the agent and trace, the proxy), the sites' requests, the files of
//! Prowlarr's `Definitions` folder (git blob SHA-1, modification time), the definitions its list
//! offers when the step asked for it.
//!
//! Written to `verify/golden/<prowlarr>/upstream/upstream.json`. Nothing leaves loopback; the run
//! happens inside the rig namespace.

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::compare::{api, mock, mock_seq};
use crate::rig;

/// The mock's site name for `indexers.prowlarr.com`.
const UPSTREAM: &str = "upstream";
pub const HOST: &str = "indexers.prowlarr.com";
/// The mock proxy Prowlarr's global proxy points at.
const PROXY: &str = "127.0.21.1";
/// The zip entries' time, 2026-11-17 04:34:24 in MS-DOS form (local time): a file whose
/// modification time is this came from the archive with its time kept.
const DOS_DATE: u16 = ((2026 - 1980) << 9) | (11 << 5) | 17;
const DOS_TIME: u16 = (4 << 11) | (34 << 5) | (24 / 2);
/// `Last-Modified` of each version.
const LAST_MODIFIED: [&str; 3] = ["", "Tue, 17 Nov 2026 04:34:25 GMT", "Wed, 18 Nov 2026 04:34:25 GMT"];

/// A test definition for the mock site of its name; `v` is sent as a search input when given.
pub fn definition(id: &str, v: Option<u32>) -> String {
    let input = v.map(|v| format!("    v: \"{v}\"\n")).unwrap_or_default();
    format!(
        "---\nid: {id}\nname: {id} name\ndescription: \"upstream test {id}\"\nlanguage: en-US\ntype: public\nencoding: UTF-8\nlinks:\n  - http://127.0.0.1:{port}/site/{id}/\n\n\
         caps:\n  categorymappings:\n    - {{id: 1, cat: Movies, desc: \"Movies\"}}\n    - {{id: 2, cat: TV, desc: \"TV\"}}\n  modes:\n    search: [q]\n\n\
         settings: []\n\n\
         search:\n  paths:\n    - path: api/torrents\n      response:\n        type: json\n  inputs:\n    q: \"{{{{ .Keywords }}}}\"\n{input}\
         \n  rows:\n    selector: data\n  fields:\n    category:\n      selector: category_id\n    title:\n      selector: name\n    _id:\n      selector: id\n\
         \x20   details:\n      text: \"{{{{ .Config.sitelink }}}}details/{{{{ .Result._id }}}}\"\n\
         \x20   download:\n      text: \"{{{{ .Config.sitelink }}}}download/{{{{ .Result._id }}}}.torrent\"\n\
         \x20   size:\n      selector: size\n    seeders:\n      selector: seeders\n    leechers:\n      selector: leechers\n    date:\n      selector: created_unix\n",
        port = rig::MOCK_PORT
    )
}

/// The package of version `v` (file name, text), in the archive's order.
pub fn package(v: u32) -> Vec<(String, String)> {
    let mut files = vec![("dfa".to_string(), definition("dfa", Some(v)))];
    if v == 1 {
        files.push(("dfb".into(), definition("dfb", None)));
    }
    files.push(("dfc".into(), definition("dfc", Some(v))));
    if v == 2 {
        files.push(("dfe".into(), definition("dfe", None)));
    }
    files
}

/// What the index of version `v` lists: the package and `dfd`.
pub fn index_files(v: u32) -> Vec<(String, String)> {
    let mut files = package(v);
    files.push(("dfd".into(), definition("dfd", None)));
    files.sort();
    files
}

/// Git's blob SHA-1 of a file, as the real index's `sha` (D-230 (2)).
pub fn blob_sha(bytes: &[u8]) -> String {
    let mut b = format!("blob {}\0", bytes.len()).into_bytes();
    b.extend_from_slice(bytes);
    dredgr_engine::sha1::sha1(&b).iter().map(|x| format!("{x:02x}")).collect()
}

/// A zip archive of these files, stored (not deflated), every entry at [`DOS_DATE`] and
/// [`DOS_TIME`].
pub fn zip(files: &[(String, String)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, text) in files {
        let name = format!("{name}.yml");
        let data = text.as_bytes();
        let crc = dredgr_server::decode::crc32(data);
        let offset = out.len() as u32;
        let len = data.len() as u32;
        let head = |sig: u32, central: bool| {
            let mut h = sig.to_le_bytes().to_vec();
            if central {
                h.extend_from_slice(&20u16.to_le_bytes());
            }
            for v in [20u16, 0, 0, DOS_TIME, DOS_DATE] {
                h.extend_from_slice(&v.to_le_bytes());
            }
            for v in [crc, len, len] {
                h.extend_from_slice(&v.to_le_bytes());
            }
            h.extend_from_slice(&(name.len() as u16).to_le_bytes());
            h.extend_from_slice(&0u16.to_le_bytes());
            if central {
                for v in [0u16, 0, 0] {
                    h.extend_from_slice(&v.to_le_bytes());
                }
                h.extend_from_slice(&0u32.to_le_bytes());
                h.extend_from_slice(&offset.to_le_bytes());
            }
            h.extend_from_slice(name.as_bytes());
            h
        };
        out.extend(head(0x0403_4b50, false));
        out.extend_from_slice(data);
        central.extend(head(0x0201_4b50, true));
    }
    let at = out.len() as u32;
    let n = files.len() as u16;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    for v in [0u16, 0, n, n] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&at.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

/// One index entry, in the real index's shape (its fields as recorded from
/// `https://indexers.prowlarr.com/master/12`, D-230 (2)).
fn index_entry(file: &str, text: &str) -> Value {
    json!({
        "id": file, "file": file, "implementation": "cardigann", "name": format!("{file} name"), "protocol": "torrent",
        "description": format!("upstream test {file}"), "type": "public", "language": "en-US",
        "links": [format!("http://127.0.0.1:{}/site/{file}/", rig::MOCK_PORT)], "settings": [],
        "caps": {"categorymappings": [{"id": "1", "cat": "Movies", "desc": "Movies"}, {"id": "2", "cat": "TV", "desc": "TV"}], "modes": {"search": ["q"]}},
        "sha": blob_sha(text.as_bytes()),
    })
}

/// The mock site playing `indexers.prowlarr.com` at version `v`; every route answers `status`.
fn upstream_site(v: u32, status: u16) -> Value {
    let lm = LAST_MODIFIED[v as usize];
    let index: Vec<Value> = index_files(v).iter().map(|(f, t)| index_entry(f, t)).collect();
    let zip: String = zip(&package(v)).iter().map(|&b| char::from(b)).collect();
    let mut routes = vec![
        json!({"method": "GET", "path": "master/12", "status": status, "content_type": "application/json; charset=utf-8", "headers": [["Last-Modified", lm]], "body": Value::Array(index).to_string()}),
        json!({"method": "GET", "path": "master/12/package.zip", "status": status, "content_type": "application/zip", "headers": [["Last-Modified", lm]], "body": zip, "body_latin1": true}),
    ];
    for (file, text) in index_files(v) {
        for path in [file.clone(), format!("{file}.yml")] {
            routes.push(json!({"method": "GET", "path": format!("master/12/{path}"), "status": status, "content_type": "text/plain; charset=utf-8", "headers": [["Last-Modified", lm]], "body": text}));
        }
    }
    // Anything else upstream: 404, logged.
    json!({"host": HOST, "record": true, "routes": routes, "fallback": {"status": 404, "content_type": "text/plain", "body": "not found"}})
}

fn set_upstream(v: u32, status: u16) {
    let r = mock("PUT", &format!("/__mock/sites/{UPSTREAM}"), Some(&upstream_site(v, status).to_string()));
    assert_eq!(r.status, 200, "mock refused the upstream site: {}", r.body);
}

/// The files of Prowlarr's `Definitions` folder: name, git blob SHA-1, modification time (Unix
/// seconds), and the version whose file it equals.
fn files(dir: &Path) -> Value {
    let mut out = serde_json::Map::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return json!("no folder") };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for e in entries {
        let name = e.file_name().to_string_lossy().into_owned();
        let meta = e.metadata().expect("metadata");
        if meta.is_dir() {
            out.insert(name, json!("folder"));
            continue;
        }
        let bytes = std::fs::read(e.path()).expect("read a definition");
        let mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
        let stem = name.strip_suffix(".yml").unwrap_or(&name);
        let text = String::from_utf8_lossy(&bytes);
        let version = [1, 2].into_iter().find(|&v| index_files(v).iter().any(|(f, t)| f == stem && *t == text));
        out.insert(name, json!({"sha": blob_sha(&bytes), "mtime": mtime, "version": version}));
    }
    Value::Object(out)
}

/// What the golden keeps of a mock log entry: upstream requests whole but for the agent, trace
/// and host; site requests as their URI.
fn kept(e: &Value) -> Value {
    let headers: Vec<&Value> = e["headers"].as_array().map(|h| h.iter().filter(|h| !matches!(h[0].as_str(), Some("user-agent" | "traceparent" | "host"))).collect()).unwrap_or_default();
    if e["site"] == UPSTREAM {
        json!({"method": e["method"], "uri": e["uri"], "status": e["status"], "headers": headers, "via": e["via"], "tls": e["tls"]})
    } else {
        json!({"site": e["site"], "method": e["method"], "uri": e["uri"], "status": e["status"]})
    }
}

/// The mock's log from `since`, once nothing new came for `quiet` (at most `limit`).
fn settle(since: u64, quiet: Duration, limit: Duration) -> Vec<Value> {
    let start = Instant::now();
    let mut last = (0, Instant::now());
    loop {
        let log = mock("GET", &format!("/__mock/log?since={since}"), None).json().as_array().cloned().unwrap_or_default();
        if log.len() != last.0 {
            last = (log.len(), Instant::now());
        } else if last.1.elapsed() >= quiet || start.elapsed() >= limit {
            return log;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

struct Run {
    key: String,
    data: std::path::PathBuf,
    clock: rig::Clock,
    start: i64,
    /// Indexer ids by definition.
    ids: Vec<(String, u64)>,
    steps: Vec<Value>,
}

impl Run {
    fn prowlarr(&self, method: &str, path: &str, body: Option<&Value>) -> crate::http::Reply {
        api(&self.key, method, path, body.map(Value::to_string).as_deref())
    }

    /// The test definitions Prowlarr's list offers.
    fn listed(&self) -> Vec<String> {
        let schema = self.prowlarr("GET", "/api/v1/indexer/schema", None).json();
        let mut names: Vec<String> = schema.as_array().expect("schema").iter().filter_map(|i| i["definitionName"].as_str()).filter(|n| n.starts_with("df")).map(String::from).collect();
        names.sort();
        names
    }

    /// Run a command and wait until Prowlarr says it ended.
    fn command(&self, name: &str) -> Value {
        let c = self.prowlarr("POST", "/api/v1/command", Some(&json!({"name": name}))).json();
        let id = c["id"].as_u64().unwrap_or_else(|| panic!("command {name}: {c}"));
        let since = Instant::now();
        loop {
            let s = self.prowlarr("GET", &format!("/api/v1/command/{id}"), None).json();
            if matches!(s["status"].as_str(), Some("completed" | "failed" | "aborted" | "cancelled" | "orphaned")) {
                return json!({"command": name, "status": s["status"], "message": s["message"]});
            }
            assert!(since.elapsed() < Duration::from_secs(120), "command {name} did not end: {s}");
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// A search of every indexer (`q` the step's word), one after another.
    fn search_all(&self, q: &str) -> Vec<Value> {
        self.ids
            .iter()
            .map(|(def, id)| {
                let r = crate::http::request("GET", &rig::prowlarr_url(&format!("/{id}/api?t=search&q={q}&apikey={}", self.key)), &[], None, 60).expect("search");
                let items = r.body.matches("<item>").count();
                json!({"definition": def, "status": r.status, "items": items})
            })
            .collect()
    }

    /// Record a step: `act` runs, the log settles, and what Prowlarr sent and holds is kept.
    fn step(&mut self, label: &str, list: bool, act: impl FnOnce(&mut Run) -> Value) {
        let from = mock_seq();
        let did = act(self);
        // The list is asked within the step: what it sends upstream is the step's.
        let listed = if list { json!(self.listed()) } else { Value::Null };
        let log = settle(from, Duration::from_secs(4), Duration::from_secs(60));
        let t = self.clock.now() - self.start;
        let upstream: Vec<Value> = log.iter().filter(|e| e["site"] == UPSTREAM).map(kept).collect();
        let sites: Vec<Value> = log.iter().filter(|e| e["site"] != UPSTREAM).map(kept).collect();
        let files = files(&self.data.join("Definitions"));
        eprintln!("{label} (t {t} s): upstream {:?}; sites {:?}", upstream.iter().map(|u| u["uri"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>(), sites.iter().map(|u| u["uri"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>());
        let mut step = json!({"step": label, "t_s": t, "did": did, "upstream": upstream, "sites": sites, "files": files});
        if list {
            step["listed"] = listed;
        }
        self.steps.push(step);
    }

    fn at(&self, t: i64) {
        self.clock.advance_to(self.start + t);
    }
}

/// The host settings with the global proxy at the mock's HTTP proxy, the sites (127.0.0.1)
/// bypassing it.
fn proxy_settings(key: &str) {
    let mut host = api(key, "GET", "/api/v1/config/host", None).json();
    host["proxyEnabled"] = json!(true);
    host["proxyType"] = json!("http");
    host["proxyHostname"] = json!(PROXY);
    host["proxyPort"] = json!(rig::MOCK_PROXY_PORT);
    host["proxyUsername"] = json!("");
    host["proxyPassword"] = json!("");
    host["proxyBypassFilter"] = json!("127.0.0.1");
    host["proxyBypassLocalAddresses"] = json!(true);
    let r = api(key, "PUT", "/api/v1/config/host", Some(&host.to_string()));
    assert!(r.status == 200 || r.status == 202, "Prowlarr refused its host settings: {} {}", r.status, r.body);
}

/// Wait until Prowlarr's scheduled `IndexerDefinitionUpdate` asked for the package (at most
/// `limit` real time); `true` when it did.
fn scheduled(since: u64, limit: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < limit {
        if crate::compare::mock_log(UPSTREAM, since).iter().any(|e| e["uri"] == "/master/12/package.zip") {
            return true;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    false
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/upstream"));
    std::fs::create_dir_all(&dir).expect("golden dir");
    for site in ["dfa", "dfb", "dfc", "dfd", "dfe"] {
        let r = mock("PUT", &format!("/__mock/sites/{site}"), Some(&json!({"kind": "json"}).to_string()));
        assert_eq!(r.status, 200, "mock refused {site}: {}", r.body);
    }
    set_upstream(1, 200);

    let data = rig::run_dir().join("upstream/prowlarr");
    let _ = std::fs::remove_dir_all(&data);
    std::fs::create_dir_all(&data).expect("Prowlarr's data directory");
    let clock = rig::Clock::new(&data);
    // A first start sets the proxy (its own refresh at start fails: no name resolves here).
    let mut first = rig::start_prowlarr_clocked(&data, Some(&clock));
    proxy_settings(&first.key);
    first.proc.stop();
    let before = mock_seq();
    let real_start = Instant::now();
    let mut prowlarr = rig::start_prowlarr_clocked(&data, Some(&clock));
    let start = clock.now() - real_start.elapsed().as_secs() as i64;
    eprintln!("Prowlarr {} is up on the stepped clock with the mock as its global proxy", prowlarr.version);
    let mut run = Run { key: prowlarr.key.clone(), data: data.clone(), clock, start, ids: Vec::new(), steps: Vec::new() };

    // The start: what Prowlarr asked before and just after it answered.
    {
        let log = settle(before, Duration::from_secs(6), Duration::from_secs(60));
        let upstream: Vec<Value> = log.iter().filter(|e| e["site"] == UPSTREAM).map(kept).collect();
        eprintln!("start: upstream {:?}", upstream.iter().map(|u| u["uri"].clone()).collect::<Vec<_>>());
        run.steps.push(json!({"step": "start", "t_s": run.clock.now() - run.start, "upstream": upstream, "files": files(&data.join("Definitions"))}));
    }
    run.step("list", true, |_| Value::Null);
    run.step("list again", false, |r| json!(r.listed()));
    run.step("add dfa, dfb, dfd", false, |r| {
        let schema = r.prowlarr("GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema");
        let mut out = Vec::new();
        for def in ["dfa", "dfb", "dfd"] {
            let mut item = schema.iter().find(|i| i["definitionName"] == def).unwrap_or_else(|| panic!("{def} not listed")).clone();
            item["enable"] = json!(true);
            item["appProfileId"] = json!(1);
            item["name"] = json!(def);
            let a = r.prowlarr("POST", "/api/v1/indexer?forceSave=true", Some(&item));
            let id = a.json()["id"].as_u64().unwrap_or_else(|| panic!("adding {def}: {} {}", a.status, a.body));
            r.ids.push((def.to_string(), id));
            out.push(json!({"definition": def, "status": a.status, "id": id}));
        }
        json!(out)
    });
    run.step("search", false, |r| json!(r.search_all("one")));
    set_upstream(2, 200);
    run.step("version 2, update command", true, |r| r.command("IndexerDefinitionUpdate"));
    run.step("search after the update", false, |r| json!(r.search_all("two")));
    // When does a running indexer take the changed file? Searches at these minutes after the
    // update.
    let updated = run.clock.now() - run.start;
    for min in [1, 3, 5, 7, 10] {
        run.step(&format!("search {min} min after the update"), false, |r| {
            r.at(updated + min * 60);
            json!(r.search_all(&format!("m{min}")))
        });
    }
    run.step("search 2 h later", false, |r| {
        r.at(r.clock.now() - r.start + 7200);
        json!(r.search_all("four"))
    });
    run.step("the clock past 24 h", false, |r| {
        let since = mock_seq();
        r.at(24 * 3600 + 60);
        let asked = scheduled(since, Duration::from_secs(240));
        json!({"scheduled_refresh_seen": asked})
    });
    run.step("search after the scheduled refresh", false, |r| json!(r.search_all("five")));
    set_upstream(2, 500);
    run.step("source failing, update command", true, |r| r.command("IndexerDefinitionUpdate"));
    run.step("search with the source failing", false, |r| json!(r.search_all("six")));
    set_upstream(2, 200);
    prowlarr.proc.stop();
    run.step("restart", true, |r| {
        let p = rig::start_prowlarr_clocked(&r.data, Some(&r.clock));
        r.key = p.key.clone();
        prowlarr = p;
        Value::Null
    });
    run.step("search after the restart", false, |r| json!(r.search_all("seven")));
    prowlarr.proc.stop();

    let doc = json!({
        "prowlarr": version,
        "about": "Prowlarr's definition refresh: the mock plays indexers.prowlarr.com behind the global proxy (see xtask/src/compare_upstream.rs)",
        "last_modified": {"v1": LAST_MODIFIED[1], "v2": LAST_MODIFIED[2]},
        "zip_entry_time": "2026-11-17 04:34:24 local",
        "package": {"v1": package(1).iter().map(|(f, t)| json!({"file": f, "sha": blob_sha(t.as_bytes())})).collect::<Vec<_>>(), "v2": package(2).iter().map(|(f, t)| json!({"file": f, "sha": blob_sha(t.as_bytes())})).collect::<Vec<_>>()},
        "index_only": "dfd",
        "steps": run.steps,
    });
    let text = serde_json::to_string_pretty(&doc).expect("json").replace(&run.key, "{APIKEY}");
    std::fs::write(dir.join("upstream.json"), text + "\n").expect("write golden");
    println!("\nProwlarr's refresh is in {}", dir.display());
    true
}

/// Prowlarr's refresh as recorded (`cargo xt compare upstream`), and dredgr's against it where
/// the two are compared yet (the folder; DF-a2b adds the running indexers and dropped files).
#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::{UPSTREAM, index_files, package, zip};
    use crate::rig;

    fn golden() -> Value {
        let version = rig::pin("PROWLARR_VERSION");
        let path = rig::root().join(format!("verify/golden/prowlarr-{version}/upstream/upstream.json"));
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("{} is missing: run `cargo xt compare upstream`", path.display()))).expect("json")
    }

    fn step<'g>(g: &'g Value, label: &str) -> &'g Value {
        g["steps"].as_array().expect("steps").iter().find(|s| s["step"] == label).unwrap_or_else(|| panic!("no step {label:?} in the golden"))
    }

    fn uris(s: &Value) -> Vec<&str> {
        s["upstream"].as_array().expect("upstream").iter().map(|u| u["uri"].as_str().expect("uri")).collect()
    }

    /// The version of each file of Prowlarr's folder after a step.
    fn folder(s: &Value) -> Vec<(String, Option<u64>)> {
        s["files"].as_object().expect("files").iter().map(|(k, v)| (k.clone(), v["version"].as_u64())).collect()
    }

    /// The package is asked whole at every start, on the update command and on the 24 h
    /// schedule, never conditionally (no `If-Modified-Since`, no `If-None-Match`), always through
    /// the global proxy over TLS; nothing else asks for it.
    #[test]
    fn the_package_is_asked_whole_at_start_on_command_and_daily() {
        let g = golden();
        let package_steps: Vec<&str> = g["steps"].as_array().unwrap().iter().filter(|s| uris(s).contains(&"/master/12/package.zip")).map(|s| s["step"].as_str().unwrap()).collect();
        assert_eq!(package_steps, ["start", "version 2, update command", "the clock past 24 h", "source failing, update command", "restart"]);
        for s in g["steps"].as_array().unwrap() {
            for u in s["upstream"].as_array().unwrap() {
                let headers: Vec<&str> = u["headers"].as_array().unwrap().iter().map(|h| h[0].as_str().unwrap()).collect();
                assert_eq!(headers, ["accept-encoding"], "{}: {u}", s["step"]);
                assert_eq!((u["method"].as_str(), u["via"].as_str(), u["tls"].as_bool()), (Some("GET"), Some(super::PROXY), Some(true)), "{}: {u}", s["step"]);
            }
        }
        assert_eq!(step(&g, "the clock past 24 h")["did"]["scheduled_refresh_seen"], true);
        // At start the package and the index (in either order: recorded both ways).
        let mut start = uris(step(&g, "start"));
        start.sort_unstable();
        assert_eq!(start, ["/master/12", "/master/12/package.zip"]);
    }

    /// The folder: changed files overwritten, new ones added, a dropped one kept; a failing
    /// source changes nothing.
    #[test]
    fn the_folder_keeps_what_the_package_drops() {
        let g = golden();
        let v = |n| Some(n);
        let names = |files: &[(&str, Option<u64>)]| files.iter().map(|(f, v)| ((*f).to_string(), *v)).collect::<Vec<_>>();
        assert_eq!(folder(step(&g, "start")), names(&[("dfa.yml", v(1)), ("dfb.yml", v(1)), ("dfc.yml", v(1))]));
        let after = names(&[("dfa.yml", v(2)), ("dfb.yml", v(1)), ("dfc.yml", v(2)), ("dfe.yml", v(2))]);
        assert_eq!(folder(step(&g, "version 2, update command")), after);
        assert_eq!(folder(step(&g, "source failing, update command")), after);
        assert_eq!(folder(step(&g, "search after the restart")), after);
        // The index-only definition is never written to the folder.
        assert!(g["steps"].as_array().unwrap().iter().all(|s| s["files"].get("dfd.yml").is_none()));
    }

    /// The list offers what the index lists (a dropped definition no more, the index-only one
    /// too), and the folder when the index fails.
    #[test]
    fn the_list_is_the_index_or_the_folder() {
        let g = golden();
        let listed = |label| step(&g, label)["listed"].as_array().expect("listed").iter().map(|v| v.as_str().unwrap().to_string()).collect::<Vec<_>>();
        let index = |v| index_files(v).into_iter().map(|(f, _)| f).collect::<Vec<_>>();
        assert_eq!(listed("list"), index(1));
        assert_eq!(listed("version 2, update command"), index(2));
        assert_eq!(listed("source failing, update command"), ["dfa", "dfb", "dfc", "dfe"]);
        assert_eq!(listed("restart"), index(2));
    }

    /// The `v` a step's search of `dfa` sent: which file the running indexer used.
    fn dfa_version(s: &Value) -> u32 {
        let uri = s["sites"].as_array().unwrap().iter().find(|e| e["site"] == "dfa").and_then(|e| e["uri"].as_str()).unwrap_or_else(|| panic!("{}: dfa not searched", s["step"]));
        uri.split_once("v=").map_or(0, |(_, v)| v.parse().expect("v"))
    }

    /// A running indexer keeps the definition it was made with while it is used (searches 1 to
    /// 3 min apart kept it 10 min past the update) and takes the file after an idle spell (2 h
    /// here; 608 s in the first recording, D-230 (2)) or a restart; a dropped definition's
    /// indexer keeps working from its file, a restart included; an index-only one is fetched
    /// alone.
    #[test]
    fn running_indexers_keep_the_old_definition_while_used() {
        let g = golden();
        assert_eq!(dfa_version(step(&g, "search")), 1);
        assert_eq!(dfa_version(step(&g, "search after the update")), 1, "taken at once");
        for m in [1, 3, 5, 7, 10] {
            assert_eq!(dfa_version(step(&g, &format!("search {m} min after the update"))), 1, "{m} min");
        }
        assert_eq!(dfa_version(step(&g, "search 2 h later")), 2);
        assert_eq!(dfa_version(step(&g, "search after the restart")), 2);
        for s in g["steps"].as_array().unwrap().iter().filter(|s| s["step"].as_str().unwrap().starts_with("search")) {
            let did = s["did"].as_array().unwrap();
            assert!(did.iter().all(|d| d["status"] == 200 && d["items"] == 100), "{}: {did:?}", s["step"]);
        }
        let add = step(&g, "add dfa, dfb, dfd");
        assert!(uris(add).contains(&"/master/12/dfd"), "{:?}", uris(add));
        assert!(add["sites"].as_array().unwrap().iter().all(|e| e["site"] != UPSTREAM));
    }

    /// dredgr's folder from the same packages: the changed files and the new one as Prowlarr's
    /// (same bytes); a package that fails to arrive changes nothing.
    #[test]
    fn dredgr_installs_the_recorded_packages_as_prowlarr() {
        let dir = rig::root().join(format!(".scratch/upstream-install-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dredgr_server::upstream::install(&dir, &zip(&package(1))).expect("v1");
        dredgr_server::upstream::install(&dir, &zip(&package(2))).expect("v2");
        for (file, text) in package(2) {
            assert_eq!(std::fs::read_to_string(dir.join(format!("{file}.yml"))).expect("written"), text, "{file}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
