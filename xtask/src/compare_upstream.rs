//! `cargo xt compare upstream`: how the pinned Prowlarr refreshes its definitions from
//! upstream, recorded as golden data for dredgr's refresh (`dredgr_server::upstream`).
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
//! Prowlarr runs on the stepped clock. Steps: a start with the proxy set (what is asked
//! at start); the definition list twice; indexers added on `dfa`, `dfb`, `dfd`; a search of each;
//! version 2 and the `IndexerDefinitionUpdate` command (Prowlarr's "refresh now"); a search of each
//! at once, 1, 3, 5, 7 and 10 min later (when does a running indexer take the changed definition?),
//! and 2 h later; the clock past 24 h (the scheduled refresh); the source failing (500) and the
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

/// Git's blob SHA-1 of a file, as the real index's `sha`.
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
/// `https://indexers.prowlarr.com/master/12`).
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
        let mtime =
            meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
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
    let headers: Vec<&Value> = e["headers"]
        .as_array()
        .map(|h| h.iter().filter(|h| !matches!(h[0].as_str(), Some("user-agent" | "traceparent" | "host"))).collect())
        .unwrap_or_default();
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
        let log =
            mock("GET", &format!("/__mock/log?since={since}"), None).json().as_array().cloned().unwrap_or_default();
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
        let mut names: Vec<String> = schema
            .as_array()
            .expect("schema")
            .iter()
            .filter_map(|i| i["definitionName"].as_str())
            .filter(|n| n.starts_with("df"))
            .map(String::from)
            .collect();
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
                let r = crate::http::request(
                    "GET",
                    &rig::prowlarr_url(&format!("/{id}/api?t=search&q={q}&apikey={}", self.key)),
                    &[],
                    None,
                    60,
                )
                .expect("search");
                let items = r.body.matches("<item>").count();
                json!({"definition": def, "status": r.status, "items": items})
            })
            .collect()
    }

    /// Record a step: `act` runs, the log settles, and what Prowlarr sent and holds is kept.
    fn step(&mut self, label: &str, list: bool, act: impl FnOnce(&mut Run) -> Value) {
        let from = mock_seq();
        let did = act(self);
        let listed = if list { json!(self.listed()) } else { Value::Null };
        let log = settle(from, Duration::from_secs(4), Duration::from_secs(60));
        let t = self.clock.now() - self.start;
        let upstream: Vec<Value> = log.iter().filter(|e| e["site"] == UPSTREAM).map(kept).collect();
        let sites: Vec<Value> = log.iter().filter(|e| e["site"] != UPSTREAM).map(kept).collect();
        let files = files(&self.data.join("Definitions"));
        eprintln!(
            "{label} (t {t} s): upstream {:?}; sites {:?}",
            upstream.iter().map(|u| u["uri"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>(),
            sites.iter().map(|u| u["uri"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>()
        );
        let mut step =
            json!({"step": label, "t_s": t, "did": did, "upstream": upstream, "sites": sites, "files": files});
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
    let mut run =
        Run { key: prowlarr.key.clone(), data: data.clone(), clock, start, ids: Vec::new(), steps: Vec::new() };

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
            let mut item = schema
                .iter()
                .find(|i| i["definitionName"] == def)
                .unwrap_or_else(|| panic!("{def} not listed"))
                .clone();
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

/// Prowlarr's refresh as recorded (`cargo xt compare upstream`), and dredgr's against it.
#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::{UPSTREAM, index_files, package, zip};
    use crate::rig;

    pub(super) fn golden() -> Value {
        let version = rig::pin("PROWLARR_VERSION");
        let path = rig::root().join(format!("verify/golden/prowlarr-{version}/upstream/upstream.json"));
        serde_json::from_str(
            &std::fs::read_to_string(&path)
                .unwrap_or_else(|_| panic!("{} is missing: run `cargo xt compare upstream`", path.display())),
        )
        .expect("json")
    }

    pub(super) fn step<'g>(g: &'g Value, label: &str) -> &'g Value {
        g["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .find(|s| s["step"] == label)
            .unwrap_or_else(|| panic!("no step {label:?} in the golden"))
    }

    fn uris(s: &Value) -> Vec<&str> {
        s["upstream"].as_array().expect("upstream").iter().map(|u| u["uri"].as_str().expect("uri")).collect()
    }

    /// The version of each file of Prowlarr's folder after a step.
    pub(super) fn folder(s: &Value) -> Vec<(String, Option<u64>)> {
        s["files"].as_object().expect("files").iter().map(|(k, v)| (k.clone(), v["version"].as_u64())).collect()
    }

    /// The package is asked whole at every start, on the update command and on the 24 h
    /// schedule, never conditionally (no `If-Modified-Since`, no `If-None-Match`), always through
    /// the global proxy over TLS; nothing else asks for it.
    #[test]
    fn the_package_is_asked_whole_at_start_on_command_and_daily() {
        let g = golden();
        let package_steps: Vec<&str> = g["steps"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| uris(s).contains(&"/master/12/package.zip"))
            .map(|s| s["step"].as_str().unwrap())
            .collect();
        assert_eq!(
            package_steps,
            ["start", "version 2, update command", "the clock past 24 h", "source failing, update command", "restart"]
        );
        for s in g["steps"].as_array().unwrap() {
            for u in s["upstream"].as_array().unwrap() {
                let headers: Vec<&str> =
                    u["headers"].as_array().unwrap().iter().map(|h| h[0].as_str().unwrap()).collect();
                assert_eq!(headers, ["accept-encoding"], "{}: {u}", s["step"]);
                assert_eq!(
                    (u["method"].as_str(), u["via"].as_str(), u["tls"].as_bool()),
                    (Some("GET"), Some(super::PROXY), Some(true)),
                    "{}: {u}",
                    s["step"]
                );
            }
        }
        assert_eq!(step(&g, "the clock past 24 h")["did"]["scheduled_refresh_seen"], true);
        let mut start = uris(step(&g, "start"));
        start.sort_unstable();
        assert_eq!(
            start,
            ["/master/12", "/master/12/package.zip"],
            "at start the package and the index, in either order"
        );
    }

    /// The folder: changed files overwritten, new ones added, a dropped one kept; a failing
    /// source changes nothing.
    #[test]
    fn the_folder_keeps_what_the_package_drops() {
        let g = golden();
        let v = |n| Some(n);
        let names =
            |files: &[(&str, Option<u64>)]| files.iter().map(|(f, v)| ((*f).to_string(), *v)).collect::<Vec<_>>();
        assert_eq!(folder(step(&g, "start")), names(&[("dfa.yml", v(1)), ("dfb.yml", v(1)), ("dfc.yml", v(1))]));
        let after = names(&[("dfa.yml", v(2)), ("dfb.yml", v(1)), ("dfc.yml", v(2)), ("dfe.yml", v(2))]);
        assert_eq!(folder(step(&g, "version 2, update command")), after);
        assert_eq!(folder(step(&g, "source failing, update command")), after);
        assert_eq!(folder(step(&g, "search after the restart")), after);
        assert!(
            g["steps"].as_array().unwrap().iter().all(|s| s["files"].get("dfd.yml").is_none()),
            "the index-only definition is never written to the folder"
        );
    }

    /// The list offers what the index lists (a dropped definition no more, the index-only one
    /// too), and the folder when the index fails.
    #[test]
    fn the_list_is_the_index_or_the_folder() {
        let g = golden();
        let listed = |label| {
            step(&g, label)["listed"]
                .as_array()
                .expect("listed")
                .iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        let index = |v| index_files(v).into_iter().map(|(f, _)| f).collect::<Vec<_>>();
        assert_eq!(listed("list"), index(1));
        assert_eq!(listed("version 2, update command"), index(2));
        assert_eq!(listed("source failing, update command"), ["dfa", "dfb", "dfc", "dfe"]);
        assert_eq!(listed("restart"), index(2));
    }

    /// The `v` a step's search of `dfa` sent: which file the running indexer used.
    fn dfa_version(s: &Value) -> u32 {
        let uri = s["sites"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["site"] == "dfa")
            .and_then(|e| e["uri"].as_str())
            .unwrap_or_else(|| panic!("{}: dfa not searched", s["step"]));
        uri.split_once("v=").map_or(0, |(_, v)| v.parse().expect("v"))
    }

    /// A running indexer keeps the definition it was made with while it is used (searches 1 to
    /// 3 min apart kept it 10 min past the update) and takes the file after an idle spell (2 h
    /// here) or a restart; a dropped definition's indexer keeps working from its file, a restart
    /// included; an index-only one is fetched alone.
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
    /// (same bytes); the dropped one kept while an indexer uses it (as dfb's did), removed when
    /// none does (Prowlarr keeps it regardless).
    #[test]
    fn dredgr_installs_the_recorded_packages_as_prowlarr() {
        let dir = rig::root().join(format!(".scratch/upstream-install-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dredgr_server::upstream::install(&dir, &zip(&package(1)), &|_| false).expect("v1");
        dredgr_server::upstream::install(&dir, &zip(&package(2)), &|n| n == "dfb.yml").expect("v2");
        for (file, text) in package(2) {
            assert_eq!(std::fs::read_to_string(dir.join(format!("{file}.yml"))).expect("written"), text, "{file}");
        }
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".yml"))
            .collect();
        names.sort();
        let theirs: Vec<String> =
            folder(step(&golden(), "version 2, update command")).into_iter().map(|(f, _)| f).collect();
        assert_eq!(names, theirs);
        let i = dredgr_server::upstream::install(&dir, &zip(&package(2)), &|_| false).expect("v2 again");
        assert_eq!((i.removed, i.kept), (1, 0));
        assert!(!dir.join("dfb.yml").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The golden's timeline replayed through dredgr in process: the recorded
/// packages from a local source, the sites local, indexers added and searched through the API
/// and the feed, "refresh now" through the API, a restart from the same store and folder. Where
/// dredgr does as Prowlarr did, the golden's values are checked; where it differs by design,
/// what EXPLAINED says (`definitions-changed-taken-at-once`, `definitions-list-from-the-package`).
#[cfg(test)]
mod replay {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use dredgr_server::api::{Snapshot, State};
    use serde_json::{Value, json};

    use super::tests::{folder, golden, step};
    use super::{LAST_MODIFIED, index_files, package, zip};
    use crate::rig;

    /// Answers a request head (`GET /path?query HTTP/1.1` and headers): status, headers, body.
    type Answer = Arc<dyn Fn(&str) -> (u16, Vec<(String, String)>, Vec<u8>) + Send + Sync>;

    async fn serve(answer: Answer) -> String {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let answer = Arc::clone(&answer);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        let end = loop {
                            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                                break i + 4;
                            }
                            match s.read(&mut chunk).await {
                                Ok(0) | Err(_) => return,
                                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                            }
                        };
                        let head = String::from_utf8_lossy(&buf[..end]).into_owned();
                        buf.drain(..end);
                        let (status, headers, body) = answer(&head);
                        let mut out = format!("HTTP/1.1 {status} X\r\ncontent-length: {}\r\n", body.len()).into_bytes();
                        for (k, v) in headers {
                            out.extend_from_slice(format!("{k}: {v}\r\n").as_bytes());
                        }
                        out.extend_from_slice(b"\r\n");
                        out.extend_from_slice(&body);
                        if s.write_all(&out).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        format!("http://{addr}")
    }

    fn header(head: &str, name: &str) -> Option<String> {
        head.lines().find_map(|l| {
            l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string())
        })
    }

    /// The source: the package of a version (`Last-Modified` as recorded), 304 to its own
    /// `Last-Modified`, or every request answered with a status.
    #[derive(Default)]
    struct Source {
        version: Mutex<(u32, u16)>,
        asked: Mutex<Vec<String>>,
    }

    /// A site of the test definitions: the JSON page, the `uri` of each request kept.
    #[derive(Default)]
    struct Site {
        asked: Mutex<Vec<String>>,
    }

    fn page() -> Vec<u8> {
        let rows: Vec<Value> = (1..=3).map(|i| json!({"category_id": 1, "name": format!("Release {i} 1080p"), "id": i, "size": 1_000_000 * i, "seeders": i, "leechers": 0, "created_unix": 1_794_000_000 + i})).collect();
        json!({ "data": rows }).to_string().into_bytes()
    }

    fn data_dir() -> std::path::PathBuf {
        rig::root().join(format!(".scratch/upstream-replay-{}", std::process::id()))
    }

    /// dredgr as a start makes it: the store's indexers (none at first) on the folder's files,
    /// the catalogue the custom and upstream folders, `definitionsUrl` the source.
    async fn start(dir: &std::path::Path, url: &str) -> Arc<State> {
        let store = dredgr_server::store::Store::open(dir).expect("store");
        let saver = dredgr_server::store::Saver::new(store.clone());
        let stored = store.call(|c| dredgr_server::store::indexers::load(c)).await.expect("indexers");
        let indexers = stored
            .into_iter()
            .map(|c| (c.id, Arc::new(dredgr_server::indexer::Indexer::new(c).saving(&saver, None, None, None))))
            .collect();
        let mut settings = dredgr_server::settings::Settings::default();
        settings
            .set(dredgr_server::settings::Name::DefinitionsUrl, url, dredgr_server::settings::Source::Api)
            .expect("url");
        let dirs = vec![dir.join("definitions").join("custom"), dredgr_server::upstream::dir(dir, url)];
        let system = dredgr_server::api::System {
            catalogue: Arc::new(dredgr_server::catalogue::Catalogue::new(dirs)),
            store: Some(store),
            saver: Some(saver),
            data_dir: dir.to_path_buf(),
            settings: Mutex::new(settings),
            ..Default::default()
        };
        Arc::new(State {
            api_key: "k".into(),
            url_base: String::new(),
            deadline: Duration::from_secs(30).into(),
            config: dredgr_server::store::Current::new(Snapshot { indexers }),
            hosts: Default::default(),
            zone: dredgr_server::tz::LocalZone::utc(),
            links: dredgr_server::links::LinkKey::from_bytes([7; dredgr_server::links::KEY_LEN]),
            system,
        })
    }

    async fn native(state: &Arc<State>, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        use http_body_util::BodyExt as _;
        let mut req = hyper::Request::builder()
            .method(method)
            .uri(format!("/dredgr/v1{path}"))
            .header("host", "localhost:9696")
            .header("X-Api-Key", "k");
        if body.is_some() {
            req = req.header("Content-Type", "application/json");
        }
        let req = req
            .body(http_body_util::Full::new(hyper::body::Bytes::from(body.map(|b| b.to_string()).unwrap_or_default())))
            .expect("request");
        let answer = dredgr_server::api::handle(Arc::clone(state), req).await;
        let status = answer.status().as_u16();
        let bytes = answer.into_body().collect().await.expect("body").to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    /// The ids the definition list offers.
    async fn listed(state: &Arc<State>) -> Vec<String> {
        let (status, all) = native(state, "GET", "/definitions", None).await;
        assert_eq!(status, 200);
        all.as_array()
            .expect("list")
            .iter()
            .filter(|d| d["kind"] == "definition")
            .map(|d| d["id"].as_str().expect("id").to_string())
            .collect()
    }

    /// The golden's list after a step, without what only the index offered (dredgr lists the
    /// folder: EXPLAINED `definitions-list-from-the-package`).
    fn golden_list(g: &Value, label: &str) -> Vec<String> {
        let index_only = g["index_only"].as_str().expect("index_only");
        step(g, label)["listed"]
            .as_array()
            .expect("listed")
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .filter(|d| d != index_only)
            .collect()
    }

    /// dredgr's folder as the golden writes Prowlarr's: each definition and its version.
    fn dredgr_folder(dir: &std::path::Path, url: &str) -> Vec<(String, Option<u64>)> {
        let mut out: Vec<(String, Option<u64>)> = std::fs::read_dir(dredgr_server::upstream::dir(dir, url))
            .expect("folder")
            .filter_map(|e| e.ok())
            .filter_map(|e| {
                e.file_name().to_str().filter(|n| n.ends_with(".yml")).map(str::to_string).map(|n| (n, e.path()))
            })
            .map(|(n, p)| {
                let text = std::fs::read_to_string(p).expect("read");
                let v = [1u64, 2]
                    .into_iter()
                    .find(|&v| package(v as u32).iter().any(|(f, t)| format!("{f}.yml") == n && *t == text));
                (n, v)
            })
            .collect();
        out.sort();
        out
    }

    /// Search each indexer through its feed with `q`: the releases each answered, and the `v`
    /// its site was sent (0: none).
    async fn search(
        state: &Arc<State>,
        sites: &[(&str, Arc<Site>)],
        ids: &[(&str, u32)],
        q: &str,
    ) -> Vec<(String, usize, u32)> {
        let mut out = Vec::new();
        for (def, id) in ids {
            let site = &sites.iter().find(|(d, _)| d == def).expect("site").1;
            let before = site.asked.lock().unwrap().len();
            let got = crate::compare_options::replay::ask(state, &format!("/{id}/api?t=search&q={q}&apikey=k")).await;
            assert_eq!(got.status, 200, "{def}: {}", got.body);
            let asked = site.asked.lock().unwrap()[before..].to_vec();
            assert_eq!(asked.len(), 1, "{def}: {asked:?}");
            assert!(asked[0].contains(&format!("q={q}")), "{asked:?}");
            let v = asked[0].split_once("v=").map_or(0, |(_, v)| v.split('&').next().unwrap().parse().expect("v"));
            out.push(((*def).to_string(), got.body.matches("<item>").count(), v));
        }
        out
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_recorded_timeline_through_dredgr() {
        let g = golden();
        let source = Arc::new(Source { version: Mutex::new((1, 200)), ..Default::default() });
        let url = {
            let source = Arc::clone(&source);
            serve(Arc::new(move |head: &str| {
                source.asked.lock().unwrap().push(head.lines().next().unwrap_or_default().to_string());
                let (v, status) = *source.version.lock().unwrap();
                let lm = LAST_MODIFIED[v as usize].to_string();
                if status != 200 {
                    (status, Vec::new(), Vec::new())
                } else if header(head, "if-modified-since").as_deref() == Some(lm.as_str()) {
                    (304, Vec::new(), Vec::new())
                } else {
                    (200, vec![("Last-Modified".into(), lm)], zip(&package(v)))
                }
            }))
            .await
        } + "/master/12/package.zip";
        let mut sites = Vec::new();
        for def in ["dfa", "dfb", "dfc", "dfd", "dfe"] {
            let site = Arc::new(Site::default());
            let s = Arc::clone(&site);
            let base = serve(Arc::new(move |head: &str| {
                let uri = head.split(' ').nth(1).unwrap_or_default().to_string();
                s.asked.lock().unwrap().push(uri);
                (200, vec![("Content-Type".into(), "application/json".into())], page())
            }))
            .await;
            sites.push((def, site, format!("{base}/site/{def}/")));
        }
        let site_list: Vec<(&str, Arc<Site>)> = sites.iter().map(|(d, s, _)| (*d, Arc::clone(s))).collect();
        let dir = data_dir();
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("data dir");

        let state = start(&dir, &url).await;
        let s = &dredgr_server::upstream::once(&state, &url, true).await[0].1;
        assert_eq!(
            (s.failures, s.last_done.map(|d| matches!(d, dredgr_server::upstream::Done::Installed(_)))),
            (0, Some(true))
        );
        assert_eq!(dredgr_folder(&dir, &url), folder(step(&g, "start")));
        assert_eq!(listed(&state).await, golden_list(&g, "list"));

        let mut ids = Vec::new();
        for def in ["dfa", "dfb", "dfd"] {
            let base = &sites.iter().find(|(d, _, _)| *d == def).unwrap().2;
            let (status, ix) = native(
                &state,
                "POST",
                "/indexers",
                Some(json!({"name": def, "kind": "definition", "definition": def, "baseUrl": base})),
            )
            .await;
            if def == "dfd" {
                assert_eq!(status, 400, "dfd, only in the index, cannot be added: {ix}");
                continue;
            }
            assert_eq!(status, 201, "{ix}");
            ids.push((def, ix["id"].as_u64().expect("id") as u32));
        }
        let first = search(&state, &site_list, &ids, "one").await;
        assert_eq!(first, [("dfa".to_string(), 3, 1), ("dfb".to_string(), 3, 0)]);

        *source.version.lock().unwrap() = (2, 200);
        let (status, r) = native(&state, "POST", "/definition-refresh", None).await;
        let r = &r["sources"][0];
        assert_eq!(status, 200, "{r}");
        assert_eq!(
            (
                r["outcome"].as_str(),
                r["written"].as_u64(),
                r["removed"].as_u64(),
                r["kept"].as_u64(),
                r["definitions"].as_u64()
            ),
            (Some("installed"), Some(3), Some(0), Some(1), Some(3)),
            "{r}"
        );
        assert_eq!(r["lastModified"], LAST_MODIFIED[2]);
        assert_eq!(dredgr_folder(&dir, &url), folder(step(&g, "version 2, update command")));
        assert_eq!(listed(&state).await, golden_list(&g, "version 2, update command"));
        let (_, files) = native(&state, "GET", "/definition-files", None).await;
        let dropped: Vec<&str> = files
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["state"] == "dropped")
            .map(|f| f["id"].as_str().unwrap())
            .collect();
        assert_eq!(dropped, ["dfb"], "kept while its indexer uses it");
        assert_eq!(native(&state, "GET", "/definitions/dfb", None).await.0, 404, "not offered");
        let dfb = ids[1].1;
        let (status, ix) = native(&state, "PUT", &format!("/indexers/{dfb}"), Some(json!({"name": "dfb", "kind": "definition", "definition": "dfb", "baseUrl": sites[1].2, "priority": 20}))).await;
        assert_eq!(status, 200, "dfb's indexer stays changeable: {ix}");

        // Searches right after: dfa runs version 2 at once (Prowlarr: version 1 until an idle
        // spell or a restart; EXPLAINED `definitions-changed-taken-at-once`); dfb still works.
        let theirs = |label: &str| {
            step(&g, label)["did"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|d| d["definition"] != g["index_only"])
                .map(|d| (d["definition"].as_str().unwrap().to_string(), d["status"].as_u64().unwrap()))
                .collect::<Vec<_>>()
        };
        assert_eq!(theirs("search after the update"), [("dfa".to_string(), 200), ("dfb".to_string(), 200)]);
        assert_eq!(
            search(&state, &site_list, &ids, "two").await,
            [("dfa".to_string(), 3, 2), ("dfb".to_string(), 3, 0)]
        );

        *source.version.lock().unwrap() = (2, 500);
        let (status, r) = native(&state, "POST", "/definition-refresh", None).await;
        let r = &r["sources"][0];
        assert_eq!(
            (status, r["outcome"].as_str(), r["failures"].as_u64(), r["error"].as_str()),
            (200, Some("failed"), Some(1), Some("answered 500")),
            "{r}"
        );
        assert_eq!(dredgr_folder(&dir, &url), folder(step(&g, "source failing, update command")));
        // Prowlarr's list falls back to its folder (dfb again); dredgr's stays the folder without
        // the dropped file.
        assert_eq!(golden_list(&g, "source failing, update command"), ["dfa", "dfb", "dfc", "dfe"]);
        assert_eq!(listed(&state).await, ["dfa", "dfc", "dfe"]);
        assert_eq!(
            search(&state, &site_list, &ids, "six").await,
            [("dfa".to_string(), 3, 2), ("dfb".to_string(), 3, 0)]
        );

        *source.version.lock().unwrap() = (2, 200);
        let asked = source.asked.lock().unwrap().len();
        drop(state);
        let state = start(&dir, &url).await;
        let s = &dredgr_server::upstream::once(&state, &url, true).await[0].1;
        assert_eq!((s.last_try, source.asked.lock().unwrap().len()), (None, asked), "not due");
        assert_eq!(dredgr_folder(&dir, &url), folder(step(&g, "search after the restart")));
        assert_eq!(listed(&state).await, golden_list(&g, "restart"));
        assert_eq!(
            search(&state, &site_list, &ids, "seven").await,
            [("dfa".to_string(), 3, 2), ("dfb".to_string(), 3, 0)]
        );

        assert_eq!(native(&state, "DELETE", &format!("/indexers/{dfb}"), None).await.0, 204);
        let (status, r) = native(&state, "POST", "/definition-refresh", None).await;
        let r = &r["sources"][0];
        assert_eq!((status, r["outcome"].as_str()), (200, Some("unchanged")), "{r}");
        assert!(source.asked.lock().unwrap().len() > asked);
        let mut names: Vec<String> = std::fs::read_dir(dredgr_server::upstream::dir(&dir, &url))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["dfa.yml", "dfc.yml", "dfe.yml"], "the dropped file removed once no indexer uses it");
        let index: Vec<String> = index_files(2).into_iter().map(|(f, _)| f).filter(|f| f != "dfd").collect();
        assert_eq!(listed(&state).await, index);
        drop(state);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
