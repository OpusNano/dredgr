//! `cargo xt compare proxy` (PX-a1, D-207): which of the pinned Prowlarr's requests go through
//! which proxy. The mock plays every proxy (`dredgr-mock/src/proxy.rs`: one listener, one proxy
//! per loopback address 127.0.21.n, HTTP, SOCKS4 and SOCKS5, with or without credentials, down or
//! refusing) and logs each tunnel or proxied request; the site requests it carried carry `via`.
//!
//! Recorded: each indexer proxy's add (Prowlarr tests it first) and test; Generic Torznab
//! indexers bound to each proxy by a tag (add, search, grab), over HTTP, HTTPS and a host name,
//! one with two proxies' tags, one with none; a Cardigann login site behind SOCKS5 with
//! credentials; what a proxy that is down or refuses does to the answer, the indexer's status and
//! the health checks; a proxy without tags; then the global proxy (`/api/v1/config/host`): which
//! requests it carries next to the indexer proxies, its bypass list and "bypass local addresses",
//! its types, and when it is down. Written to `verify/golden/<prowlarr>/proxy/proxy.json`; the
//! rule it shows is replayed by `cargo test -p xtask compare_proxy`. Loopback only, inside the
//! rig namespace (~5 min).
//!
//! The mock answers Prowlarr's proxy test (`https://prowlarr.servarr.com/v1/ping`, served by the
//! mock itself through the tunnel; nothing leaves the namespace). The SOCKS4 proxies cannot pass
//! it in the rig (Prowlarr resolves the name itself, the namespace has no DNS): they are written
//! into Prowlarr's database while it is stopped. Artefacts of the rig in the recording: the
//! SOCKS4 proxies in the proxies' health check, and `SystemTimeCheck` while the global proxy is
//! on (the mock's ping carries no time).

use std::time::Duration;

use serde_json::{Value, json};

use crate::compare::{api, install_defs, mock, scrub_key};
use crate::compare_options::item_links;
use crate::compare_sync::set_field;
use crate::rig;

/// Long enough for Prowlarr's per-host spacing (2 s) and requests it sends after answering.
const SETTLE: Duration = Duration::from_millis(2300);

/// A port nothing listens on: a proxy there refuses connections.
pub const DOWN_PORT: u16 = 18201;

/// The proxies: (name, implementation, address, credentials Prowlarr is given, the mock's
/// settings for the address, and those it gets once every proxy is added: Prowlarr adds a proxy
/// only when its test passes, `forceSave` or not).
pub type ProxyCase = (&'static str, &'static str, &'static str, (&'static str, &'static str), &'static str, Option<&'static str>);
pub const PROXIES: &[ProxyCase] = &[
    ("phttp", "Http", "127.0.21.1", ("", ""), "{}", None),
    ("phttpauth", "Http", "127.0.21.2", ("pu", "pp"), r#"{"username":"pu","password":"pp"}"#, None),
    ("ps4", "Socks4", "127.0.21.3", ("", ""), "{}", None),
    ("ps4user", "Socks4", "127.0.21.4", ("pu", "pp"), r#"{"username":"pu"}"#, None),
    ("ps5", "Socks5", "127.0.21.5", ("", ""), "{}", None),
    ("ps5auth", "Socks5", "127.0.21.6", ("pu", "pp"), r#"{"username":"pu","password":"pp"}"#, None),
    ("pdown", "Http", "127.0.21.7", ("", ""), "{}", Some(r#"{"fault":"close"}"#)),
    ("prefuse", "Socks5", "127.0.21.8", ("", ""), "{}", Some(r#"{"fault":"refuse"}"#)),
    ("pbadauth", "Http", "127.0.21.9", ("pu", "wrong"), "{}", Some(r#"{"username":"pu","password":"pp"}"#)),
];

/// The page Prowlarr fetches through a proxy to test it, served by the mock at that host (it
/// never leaves the rig's namespace): (host, path, the answer's body).
pub const PING: (&str, &str, &str) = ("prowlarr.servarr.com", "v1/ping", "{}");

/// The proxy without tags, added late; and the global proxy's addresses.
pub const UNTAGGED: (&str, &str) = ("pnotag", "127.0.21.10");
pub const LATE: (&str, &str) = ("plate", "127.0.21.13");
pub const GLOBAL: &str = "127.0.21.11";
pub const GLOBAL_AUTH: &str = "127.0.21.12";

/// The Generic Torznab indexers: (site, base URL, the tags it holds).
pub fn torznab_sites() -> Vec<(String, String, Vec<&'static str>)> {
    let mut out = Vec::new();
    let plain = |n: usize, site: &str| format!("http://127.0.20.{n}:{}/site/{site}/", rig::MOCK_PORT);
    out.push(("tdirect".to_string(), plain(1, "tdirect"), vec![]));
    out.push(("tdirect2".to_string(), plain(2, "tdirect2"), vec![]));
    for (i, p) in PROXIES.iter().enumerate() {
        let site = format!("t{}", p.0);
        out.push((site.clone(), plain(10 + i, &site), vec![p.0]));
    }
    // Two proxies' tags. The SOCKS4 proxies' tags are older than ps5's but their ids newer
    // (written into the database later): the pair tells the indexer's tag order, the tags' ids
    // and the proxies' ids apart.
    out.push(("ttwo".to_string(), plain(3, "ttwo"), vec!["phttp", "ps5"]));
    out.push(("ttwo2".to_string(), plain(7, "ttwo2"), vec!["ps5", "ps4"]));
    out.push(("ttwo3".to_string(), plain(8, "ttwo3"), vec!["ps4", "ps5"]));
    // `plate`: a proxy added after ps5 holding a tag made before every other: proxy id against
    // tag id with two proxies that both pass their tests.
    out.push(("ttwo4".to_string(), plain(9, "ttwo4"), vec!["ps5", "plate"]));
    out.push(("ttwo5".to_string(), plain(30, "ttwo5"), vec!["plate", "ps5"]));
    out.push(("tnamedirect".to_string(), format!("http://localhost:{}/site/tnamedirect/", rig::MOCK_PORT), vec![]));
    for (n, tag) in [(4, "phttp"), (5, "ps5")] {
        let site = format!("ttls{tag}");
        out.push((site.clone(), format!("https://127.0.20.{n}:{}/site/{site}/", rig::MOCK_TLS_PORT), vec![tag]));
    }
    for tag in ["phttp", "ps4", "ps5"] {
        let site = format!("tname{tag}");
        out.push((site.clone(), format!("http://localhost:{}/site/{site}/", rig::MOCK_PORT), vec![tag]));
    }
    out
}

/// The login site (`dredgrloginpost`) and the proxy its indexer holds.
pub const LOGIN_SITE: &str = "loginpx";
pub const LOGIN_TAG: &str = "ps5auth";
pub const LOGIN_COOKIE: &str = "sid=proxy1";

fn login_url() -> String {
    format!("http://127.0.20.6:{}/site/{LOGIN_SITE}/", rig::MOCK_PORT)
}

fn short(s: &str) -> String {
    s.chars().take(600).collect()
}

/// A logged URI without scheme and host (absolute-form requests through HTTP proxies).
fn path_of(uri: &str) -> String {
    match uri.split_once("://") {
        Some((_, rest)) => rest.find('/').map_or("/".to_string(), |i| rest[i..].to_string()),
        None => uri.to_string(),
    }
}

struct Run {
    key: String,
    steps: Vec<Value>,
}

impl Run {
    fn clear(&self) {
        mock("DELETE", "/__mock/log", None);
        mock("DELETE", "/__mock/proxylog", None);
    }

    /// What reached the mock since `clear`: the site requests (which proxy carried each, on a new
    /// connection or not) and the proxies' log.
    fn traffic(&self) -> Value {
        let log = mock("GET", "/__mock/log", None).json().as_array().cloned().unwrap_or_default();
        let sites: Vec<Value> = log
            .iter()
            .map(|e| {
                let header = |name: &str| e["headers"].as_array().and_then(|h| h.iter().find(|kv| kv[0].as_str().is_some_and(|k| k.eq_ignore_ascii_case(name))).map(|kv| kv[1].clone()));
                json!({
                    "site": e["site"], "method": e["method"], "path": scrub_key(&path_of(e["uri"].as_str().unwrap_or("")), &self.key),
                    "absolute": e["uri"].as_str().is_some_and(|u| u.contains("://")), "host": header("host"),
                    "via": e["via"], "tls": e["tls"].as_bool().unwrap_or(false), "new_conn": e["conn_req"] == 0, "status": e["status"],
                    "proxy_authorization": header("proxy-authorization"), "proxy_connection": header("proxy-connection"),
                })
            })
            .collect();
        let proxies = mock("GET", "/__mock/proxylog", None).json().as_array().cloned().unwrap_or_default();
        let proxies: Vec<Value> = proxies
            .iter()
            .map(|p| {
                let mut p = p.clone();
                if let Some(o) = p.as_object_mut() {
                    o.remove("seq");
                    o.remove("conn");
                    o.remove("recv_us");
                }
                if let Some(t) = p["target"].as_str() {
                    p["target"] = json!(scrub_key(t, &self.key));
                }
                p
            })
            .collect();
        json!({"sites": sites, "proxies": proxies})
    }

    fn step(&mut self, label: &str, mut v: Value) {
        std::thread::sleep(SETTLE);
        v["traffic"] = self.traffic();
        v["step"] = json!(label);
        let t = &v["traffic"];
        println!(
            "--- {label}: {} site requests via {:?}; proxies {:?}",
            t["sites"].as_array().map_or(0, Vec::len),
            t["sites"].as_array().map(|s| s.iter().map(|e| e["via"].as_str().unwrap_or("-").to_string()).collect::<Vec<_>>()).unwrap_or_default(),
            t["proxies"].as_array().map(|s| s.iter().map(|e| format!("{} {} {}", e["proxy"].as_str().unwrap_or(""), e["kind"].as_str().unwrap_or(""), e["outcome"].as_str().unwrap_or(""))).collect::<Vec<_>>()).unwrap_or_default()
        );
        self.steps.push(v);
    }

    fn get(&self, path: &str) -> crate::http::Reply {
        let sep = if path.contains('?') { '&' } else { '?' };
        crate::http::get(&rig::prowlarr_url(&format!("{path}{sep}apikey={}", self.key)), 120).unwrap_or_else(|e| panic!("{path}: {e}"))
    }

    /// A search and a grab of the first release: answers and the traffic of each.
    fn search(&mut self, label: &str, id: u64, grab: bool) {
        self.clear();
        let r = self.get(&format!("/{id}/api?t=search&q=x"));
        let links = item_links(&r.body);
        let mut v = json!({"id": id, "status": r.status, "items": links.len()});
        if r.status != 200 || links.is_empty() {
            v["body"] = json!(short(&scrub_key(&r.body, &self.key)));
            v["retry_after"] = json!(r.header("retry-after"));
        }
        self.step(&format!("{label}: search"), v);
        if grab && let Some(Some(link)) = links.first() {
            self.clear();
            let (r, body) = crate::http::request_bytes("GET", link, &[], None, 120).unwrap_or_else(|e| panic!("{link}: {e}"));
            let file = body == crate::compare_options::TORRENT.as_bytes();
            let mut v = json!({"id": id, "status": r.status, "torrent": file});
            if !file {
                v["body"] = json!(short(&scrub_key(&String::from_utf8_lossy(&body), &self.key)));
            }
            self.step(&format!("{label}: grab"), v);
        }
    }

    /// Prowlarr's view after failures: the indexers' status, the health checks (run now).
    fn status(&mut self, label: &str) {
        self.clear();
        let r = api(&self.key, "POST", "/api/v1/command", Some(r#"{"name":"CheckHealth"}"#));
        assert!(r.status / 100 == 2, "CheckHealth: {} {}", r.status, r.body);
        std::thread::sleep(Duration::from_secs(3));
        let health = api(&self.key, "GET", "/api/v1/health", None).json();
        let statuses = api(&self.key, "GET", "/api/v1/indexerstatus", None).json();
        let statuses: Vec<Value> = statuses.as_array().cloned().unwrap_or_default().iter().map(|s| json!({"indexerId": s["indexerId"], "disabled": s["disabledTill"].is_string(), "mostRecentFailure": s["mostRecentFailure"].is_string()})).collect();
        let health: Vec<Value> = health.as_array().cloned().unwrap_or_default().iter().map(|h| json!({"source": h["source"], "type": h["type"], "message": h["message"]})).collect();
        self.step(&format!("{label}: status"), json!({"health": health, "indexerstatus": statuses}));
    }
}

fn add_tag(key: &str, label: &str) -> u64 {
    let r = api(key, "POST", "/api/v1/tag", Some(&json!({"label": label}).to_string()));
    assert_eq!(r.status, 201, "tag {label}: {}", r.body);
    r.json()["id"].as_u64().expect("tag id")
}

fn proxy_item(schema: &[Value], name: &str, implementation: &str, host: &str, port: u16, cred: (&str, &str), tags: &[u64]) -> Value {
    let mut item = schema.iter().find(|s| s["implementation"] == implementation).unwrap_or_else(|| panic!("{implementation} not in the proxy schema")).clone();
    item["name"] = json!(name);
    item["tags"] = json!(tags);
    for f in item["fields"].as_array_mut().expect("fields") {
        match f["name"].as_str().unwrap_or("") {
            "host" => f["value"] = json!(host),
            "port" => f["value"] = json!(port),
            "username" => f["value"] = json!(cred.0),
            "password" => f["value"] = json!(cred.1),
            _ => {}
        }
    }
    item
}

/// The host settings with the global proxy as given (`None`: off).
fn host_config(key: &str, proxy: Option<(&str, &str, u16, (&str, &str))>, bypass: &str, bypass_local: bool) -> Value {
    let mut host = api(key, "GET", "/api/v1/config/host", None).json();
    host["proxyEnabled"] = json!(proxy.is_some());
    if let Some((kind, addr, port, (user, pass))) = proxy {
        host["proxyType"] = json!(kind);
        host["proxyHostname"] = json!(addr);
        host["proxyPort"] = json!(port);
        host["proxyUsername"] = json!(user);
        host["proxyPassword"] = json!(pass);
    }
    host["proxyBypassFilter"] = json!(bypass);
    host["proxyBypassLocalAddresses"] = json!(bypass_local);
    host
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/proxy"));
    std::fs::create_dir_all(&dir).expect("golden dir");
    for (site, base, _) in torznab_sites() {
        let r = mock("PUT", &format!("/__mock/sites/{site}"), Some(&crate::compare_limits::site_config(&base, false).to_string()));
        assert_eq!(r.status, 200, "mock rejected {site}: {}", r.body);
    }
    let login = crate::login::cookie_site(LOGIN_COOKIE, crate::login::takelogin_ok());
    assert_eq!(mock("PUT", &format!("/__mock/sites/{LOGIN_SITE}"), Some(&login.to_string())).status, 200);
    let ping = json!({"kind": "json", "host": PING.0, "record": true, "routes": [{"path": PING.1, "content_type": "application/json", "body": PING.2}]});
    assert_eq!(mock("PUT", "/__mock/sites/ping", Some(&ping.to_string())).status, 200);
    for p in PROXIES.iter().map(|p| (p.2, p.4)).chain([(UNTAGGED.1, "{}"), (LATE.1, "{}"), (GLOBAL, "{}"), (GLOBAL_AUTH, r#"{"username":"gu","password":"gp"}"#)]) {
        assert_eq!(mock("PUT", &format!("/__mock/proxies/{}", p.0), Some(p.1)).status, 200);
    }

    let data = rig::run_dir().join("prowlarr-proxy");
    let _ = std::fs::remove_dir_all(&data);
    let login_url = login_url();
    install_defs(&data, &["dredgrloginpost"], &[("dredgrloginpost", login_url.as_str())]);
    let prowlarr = rig::start_prowlarr_at(&data);
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let key = prowlarr.key.clone();
    let mut run = Run { key: key.clone(), steps: Vec::new() };
    let pschema = api(&key, "GET", "/api/v1/indexerproxy/schema", None).json().as_array().cloned().expect("proxy schema");
    let ischema = api(&key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("indexer schema");
    run.steps.push(json!({"step": "proxy schema", "kinds": pschema.iter().map(|s| json!({"implementation": s["implementation"], "fields": s["fields"].as_array().map(|f| f.iter().map(|f| json!([f["name"], f["value"]])).collect::<Vec<_>>())})).collect::<Vec<_>>()}));

    // The proxies, each with a tag of its name: added as a user would (Prowlarr tests first),
    // then with `forceSave` where that failed; then tested.
    let mut tags = std::collections::BTreeMap::new();
    let mut proxy_ids = Vec::new();
    tags.insert(LATE.0, add_tag(&key, LATE.0));
    for &(name, imp, addr, cred, _, _) in PROXIES {
        let tag = add_tag(&key, name);
        tags.insert(name, tag);
        let item = proxy_item(&pschema, name, imp, addr, rig::MOCK_PROXY_PORT, cred, &[tag]);
        run.clear();
        let r = api(&key, "POST", "/api/v1/indexerproxy", Some(&item.to_string()));
        let mut v = json!({"proxy": name, "status": r.status, "body": if r.status == 201 { json!("") } else { json!(short(&r.body)) }});
        let id = if r.status == 201 {
            r.json()["id"].as_u64()
        } else {
            let f = api(&key, "POST", "/api/v1/indexerproxy?forceSave=true", Some(&item.to_string()));
            v["force_status"] = json!(f.status);
            v["force_body"] = json!(short(&f.body));
            f.json()["id"].as_u64()
        };
        run.step(&format!("add proxy {name}"), v);
        match id {
            Some(id) => proxy_ids.push((name, id)),
            None => eprintln!("proxy {name} not added"),
        }
    }
    let item = proxy_item(&pschema, LATE.0, "Http", LATE.1, rig::MOCK_PROXY_PORT, ("", ""), &[tags[LATE.0]]);
    run.clear();
    let r = api(&key, "POST", "/api/v1/indexerproxy", Some(&item.to_string()));
    assert_eq!(r.status, 201, "adding {}: {}", LATE.0, r.body);
    proxy_ids.push((LATE.0, r.json()["id"].as_u64().expect("id")));
    run.step(&format!("add proxy {}", LATE.0), json!({"proxy": LATE.0, "status": r.status, "tag": tags[LATE.0]}));
    // SOCKS4 proxies fail their test in the rig: Prowlarr resolves the target's name itself for
    // SOCKS4 (the proxy is never contacted) and the namespace has no DNS for the test's host.
    // They are written into Prowlarr's database, copied from the SOCKS5 rows, while it is
    // stopped; how they carry requests does not depend on how they were saved.
    let mut prowlarr = prowlarr;
    prowlarr.proc.stop();
    for &(name, _, addr, _, _, _) in PROXIES.iter().filter(|p| p.1 == "Socks4") {
        let from = if name == "ps4user" { ("ps5auth", "127.0.21.6") } else { ("ps5", "127.0.21.5") };
        let sql = format!(
            "INSERT INTO IndexerProxies (Name, Implementation, ConfigContract, Settings, Tags) SELECT '{name}', 'Socks4', 'Socks4Settings', replace(Settings, '{}', '{addr}'), '[{}]' FROM IndexerProxies WHERE Name = '{}'; SELECT last_insert_rowid();",
            from.1, tags[name], from.0
        );
        let out = std::process::Command::new("sqlite3").arg(data.join("prowlarr.db")).arg(&sql).output().expect("sqlite3");
        let id: u64 = String::from_utf8_lossy(&out.stdout).trim().parse().unwrap_or_else(|_| panic!("inserting {name}: {}", String::from_utf8_lossy(&out.stderr)));
        proxy_ids.push((name, id));
    }
    let _prowlarr = rig::start_prowlarr_at(&data);
    eprintln!("Prowlarr restarted with the SOCKS4 proxies");
    run.steps.push(json!({"step": "ids", "proxies": proxy_ids.iter().map(|(n, id)| json!([n, id])).collect::<Vec<_>>(), "tags": tags}));
    // The indexers: added as a user would (Prowlarr tests first), then searched and grabbed.
    let mut ids = std::collections::BTreeMap::new();
    for (site, base, holds) in torznab_sites() {
        let tag_ids: Vec<u64> = holds.iter().map(|t| tags[t]).collect();
        let mut item = crate::compare_newznab::generic_item(&ischema, "Torznab", &site, base.trim_end_matches('/'), None, None);
        item["tags"] = json!(tag_ids);
        run.clear();
        let r = api(&key, "POST", "/api/v1/indexer", Some(&item.to_string()));
        let mut v = json!({"site": site, "tags": holds, "status": r.status, "body": if r.status == 201 { json!("") } else { json!(short(&r.body)) }});
        let id = if r.status == 201 {
            r.json()["id"].as_u64()
        } else {
            let f = api(&key, "POST", "/api/v1/indexer?forceSave=true", Some(&item.to_string()));
            v["force_status"] = json!(f.status);
            f.json()["id"].as_u64()
        };
        let id = id.unwrap_or_else(|| panic!("indexer {site} not added: {v}"));
        v["id"] = json!(id);
        ids.insert(site.clone(), id);
        run.step(&format!("add {site}"), v);
        run.search(&site, id, true);
    }
    // The failing proxies made to fail (their indexers were added while they worked: Prowlarr
    // tests an indexer through its proxy before adding it); a proxy moved to a port nothing listens on.
    for p in PROXIES {
        if let Some(cfg) = p.5 {
            assert_eq!(mock("PUT", &format!("/__mock/proxies/{}", p.2), Some(cfg)).status, 200);
        }
    }
    let down = proxy_ids.iter().find(|p| p.0 == "pdown").expect("pdown").1;
    let mut item = api(&key, "GET", &format!("/api/v1/indexerproxy/{down}"), None).json();
    set_field(&mut item, "port", json!(DOWN_PORT));
    run.clear();
    let r = api(&key, "PUT", &format!("/api/v1/indexerproxy/{down}?forceSave=true"), Some(&item.to_string()));
    run.step("pdown moved to a port nothing listens on", json!({"status": r.status, "body": short(&r.body)}));
    for &(name, id) in &proxy_ids {
        let item = api(&key, "GET", &format!("/api/v1/indexerproxy/{id}"), None).json();
        run.clear();
        let r = api(&key, "POST", "/api/v1/indexerproxy/test", Some(&item.to_string()));
        run.step(&format!("test proxy {name}"), json!({"proxy": name, "status": r.status, "body": short(&r.body)}));
    }

    // A failing proxy's indexer searched twice: the answer, then whether it backed off.
    for p in ["pdown", "prefuse", "pbadauth"] {
        run.search(&format!("t{p} broken"), ids[&format!("t{p}")], false);
        run.search(&format!("t{p} broken, again"), ids[&format!("t{p}")], false);
    }
    run.status("failing proxies");

    // The login site behind SOCKS5 with credentials: login, test, search, grab.
    let mut item = ischema.iter().find(|s| s["definitionName"] == "dredgrloginpost").expect("dredgrloginpost in the schema").clone();
    item["enable"] = json!(true);
    item["appProfileId"] = json!(1);
    item["priority"] = json!(25);
    item["name"] = json!(LOGIN_SITE);
    item["tags"] = json!([tags[LOGIN_TAG]]);
    set_field(&mut item, "baseUrl", json!(login_url));
    set_field(&mut item, "username", json!("alice"));
    set_field(&mut item, "password", json!("secret"));
    run.clear();
    let r = api(&key, "POST", "/api/v1/indexer", Some(&item.to_string()));
    assert_eq!(r.status, 201, "adding the login site: {} {}", r.status, short(&r.body));
    let login_id = r.json()["id"].as_u64().expect("id");
    run.step("add login site", json!({"status": r.status, "id": login_id}));
    run.search("login site", login_id, true);

    // A proxy without tags: does it carry the indexers without tags, or all, or none?
    let item = proxy_item(&pschema, UNTAGGED.0, "Http", UNTAGGED.1, rig::MOCK_PROXY_PORT, ("", ""), &[]);
    run.clear();
    let r = api(&key, "POST", "/api/v1/indexerproxy?forceSave=true", Some(&item.to_string()));
    let untagged_id = r.json()["id"].as_u64().expect("untagged proxy id");
    run.step("add proxy without tags", json!({"status": r.status}));
    run.search("tdirect, a proxy without tags", ids["tdirect"], false);
    run.search("tps5, a proxy without tags", ids["tps5"], false);
    let r = api(&key, "DELETE", &format!("/api/v1/indexerproxy/{untagged_id}"), None);
    assert!(r.status / 100 == 2, "delete: {}", r.status);

    // The global proxy.
    let set = |run: &mut Run, label: &str, proxy, bypass: &str, local: bool| {
        let host = host_config(&key, proxy, bypass, local);
        run.clear();
        let r = api(&key, "PUT", "/api/v1/config/host", Some(&host.to_string()));
        let kept = api(&key, "GET", "/api/v1/config/host", None).json();
        let v = json!({"status": r.status, "body": if r.status / 100 == 2 { json!("") } else { json!(short(&r.body)) },
            "kept": {"proxyEnabled": kept["proxyEnabled"], "proxyType": kept["proxyType"], "proxyHostname": kept["proxyHostname"], "proxyPort": kept["proxyPort"], "proxyBypassFilter": kept["proxyBypassFilter"], "proxyBypassLocalAddresses": kept["proxyBypassLocalAddresses"]}});
        run.step(&format!("global: {label}"), v);
    };
    let both = |run: &mut Run, label: &str, sites: &[&str]| {
        for s in sites {
            run.search(&format!("{s}, {label}"), ids[*s], false);
        }
    };
    let all = ["tdirect", "tdirect2", "tnamedirect", "tphttp", "tps5", "tnameps4", "ttlsphttp"];
    set(&mut run, "http, local not bypassed", Some(("http", GLOBAL, rig::MOCK_PROXY_PORT, ("", ""))), "", false);
    both(&mut run, "global http", &all);
    run.search("tdirect grab, global http", ids["tdirect"], true);
    run.search("login site, global http", login_id, false);
    run.status("global http");
    set(&mut run, "http, bypass 127.0.20.1", Some(("http", GLOBAL, rig::MOCK_PROXY_PORT, ("", ""))), "127.0.20.1", false);
    both(&mut run, "bypass 127.0.20.1", &["tdirect", "tdirect2"]);
    set(&mut run, "http, bypass 127.0.20.*", Some(("http", GLOBAL, rig::MOCK_PROXY_PORT, ("", ""))), "127.0.20.*", false);
    both(&mut run, "bypass 127.0.20.*", &["tdirect", "tdirect2", "tnamedirect"]);
    set(&mut run, "http, bypass *.0.20.2,localhost", Some(("http", GLOBAL, rig::MOCK_PROXY_PORT, ("", ""))), "*.0.20.2,localhost", false);
    both(&mut run, "bypass *.0.20.2,localhost", &["tdirect", "tdirect2", "tnamedirect"]);
    set(&mut run, "http, local bypassed", Some(("http", GLOBAL, rig::MOCK_PROXY_PORT, ("", ""))), "", true);
    both(&mut run, "local bypassed", &["tdirect", "tnamedirect"]);
    set(&mut run, "socks5 with credentials", Some(("socks5", GLOBAL_AUTH, rig::MOCK_PROXY_PORT, ("gu", "gp"))), "", false);
    both(&mut run, "global socks5", &["tdirect", "tnamedirect", "tphttp", "ttlsphttp"]);
    set(&mut run, "socks4", Some(("socks4", GLOBAL, rig::MOCK_PROXY_PORT, ("", ""))), "", false);
    both(&mut run, "global socks4", &["tdirect", "tnamedirect"]);
    set(&mut run, "http, down", Some(("http", GLOBAL, DOWN_PORT, ("", ""))), "", false);
    both(&mut run, "global down", &["tdirect", "tphttp"]);
    run.status("global down");
    std::thread::sleep(Duration::from_secs(10));
    run.status("global down, 10 s later");
    set(&mut run, "off", None, "", true);
    both(&mut run, "global off", &["tdirect", "tdirect2"]);

    let doc = json!({"prowlarr": version, "steps": run.steps});
    std::fs::write(dir.join("proxy.json"), serde_json::to_string_pretty(&doc).expect("json") + "\n").expect("write golden");
    println!("\nProwlarr's answers are in {}", dir.display());
    true
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::Value;

    use super::{GLOBAL, GLOBAL_AUTH, LATE, PROXIES, UNTAGGED, torznab_sites};
    use crate::rig;

    pub(super) fn golden() -> Value {
        let version = rig::pin("PROWLARR_VERSION");
        let path = rig::root().join(format!("verify/golden/prowlarr-{version}/proxy/proxy.json"));
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("{} is missing: run `cargo xt compare proxy`", path.display()))).expect("json")
    }

    /// The global proxy as the host settings hold it.
    #[derive(Clone, Debug, Default)]
    struct Global {
        addr: String,
        bypass: Vec<String>,
        bypass_local: bool,
    }

    /// A proxy that may carry an indexer's requests: its id, address and tags.
    #[derive(Clone, Debug)]
    struct Proxy {
        id: u64,
        addr: String,
        tags: Vec<u64>,
    }

    /// The rule read from the recording, and the alternatives it must tell apart.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Rule {
        /// The indexer's proxy (the lowest id of the proxies sharing a tag with it; a proxy
        /// without tags carries nothing), else the global proxy unless the host is bypassed
        /// (its list, `*` any run, or a local address when that is on), else direct.
        Prowlarr,
        /// Prowlarr's, the indexer's proxy chosen by dredgr's own rule
        /// (`dredgr_server::proxy::Proxies::carrying`; the global proxy: PX-a3).
        Dredgr,
        GlobalFirst,
        UntaggedForAll,
        HighestId,
        LowestTagId,
        IndexerTagOrder,
        NoBypassList,
        NoLocalBypass,
    }

    /// `*` stands for any run of characters; case does not matter.
    fn wildcard(pattern: &str, host: &str) -> bool {
        let (p, h) = (pattern.to_ascii_lowercase(), host.to_ascii_lowercase());
        let parts: Vec<&str> = p.split('*').collect();
        if parts.len() == 1 {
            return p == h;
        }
        let mut rest = h.as_str();
        for (i, part) in parts.iter().enumerate() {
            if i == 0 {
                let Some(r) = rest.strip_prefix(part) else { return false };
                rest = r;
            } else if i == parts.len() - 1 {
                return rest.ends_with(part);
            } else {
                let Some(at) = rest.find(part) else { return false };
                rest = &rest[at + part.len()..];
            }
        }
        true
    }

    /// A local address: loopback, or a name without a dot (only these two kinds recorded).
    fn local(host: &str) -> bool {
        host.parse::<std::net::IpAddr>().map_or(!host.contains('.'), |ip| ip.is_loopback())
    }

    /// Which proxy (its address, without port) carries a request of an indexer holding `tags`
    /// (in the indexer's order) to `host`; `None` is direct.
    fn route(rule: Rule, tags: &[u64], proxies: &[Proxy], global: Option<&Global>, host: &str) -> Option<String> {
        let shares = |p: &Proxy| if rule == Rule::UntaggedForAll && p.tags.is_empty() { true } else { p.tags.iter().any(|t| tags.contains(t)) };
        let mut candidates: Vec<&Proxy> = proxies.iter().filter(|p| shares(p)).collect();
        match rule {
            Rule::HighestId => candidates.sort_by_key(|p| std::cmp::Reverse(p.id)),
            Rule::LowestTagId => candidates.sort_by_key(|p| p.tags.iter().filter(|t| tags.contains(t)).min().copied()),
            Rule::IndexerTagOrder => candidates.sort_by_key(|p| tags.iter().position(|t| p.tags.contains(t))),
            _ => candidates.sort_by_key(|p| p.id),
        }
        let own = if rule == Rule::Dredgr {
            use dredgr_server::proxy::{Configured, Kind, Proxies, Proxy as Wire};
            let id = |n: u64| u32::try_from(n).unwrap_or(u32::MAX);
            let all = Proxies::new(
                proxies
                    .iter()
                    .map(|p| Configured { id: id(p.id), name: p.addr.clone(), proxy: Wire { kind: Kind::Http, host: p.addr.clone(), port: 1, username: String::new(), password: String::new() }, tags: p.tags.iter().map(|&t| id(t)).collect(), indexers: Vec::new(), source: dredgr_server::config::Source::Api })
                    .collect(),
            );
            all.carrying(0, &tags.iter().map(|&t| id(t)).collect::<Vec<_>>()).map(|p| p.name.clone())
        } else {
            candidates.first().map(|p| p.addr.clone())
        };
        let global = global.filter(|g| {
            let listed = rule != Rule::NoBypassList && g.bypass.iter().any(|b| wildcard(b, host));
            let near = rule != Rule::NoLocalBypass && g.bypass_local && local(host);
            !(listed || near)
        });
        match rule {
            Rule::GlobalFirst => global.map(|g| g.addr.clone()).or(own),
            _ => own.or_else(|| global.map(|g| g.addr.clone())),
        }
    }

    /// Every indexer request in the recording against `rule`: (step, site, path, recorded via,
    /// the rule's) for each that differs, and how many were compared.
    fn mismatches(rule: Rule, doc: &Value) -> (Vec<String>, usize) {
        let steps = doc["steps"].as_array().expect("steps");
        let ids = steps.iter().find(|s| s["step"] == "ids").expect("the ids step");
        let tag_of: BTreeMap<String, u64> = ids["tags"].as_object().expect("tags").iter().map(|(k, v)| (k.clone(), v.as_u64().expect("tag id"))).collect();
        let addr_of = |name: &str| PROXIES.iter().find(|p| p.0 == name).map(|p| p.2).or((name == LATE.0).then_some(LATE.1)).unwrap_or_else(|| panic!("no proxy {name}"));
        let mut proxies: Vec<Proxy> = ids["proxies"].as_array().expect("proxies").iter().map(|p| {
            let name = p[0].as_str().expect("name");
            Proxy { id: p[1].as_u64().expect("id"), addr: addr_of(name).to_string(), tags: vec![tag_of[name]] }
        }).collect();
        let indexer_tags: BTreeMap<String, Vec<u64>> = torznab_sites().into_iter().map(|(site, _, holds)| (site, holds.iter().map(|t| tag_of[*t]).collect())).collect();
        let mut global: Option<Global> = None;
        let (mut out, mut compared) = (Vec::new(), 0);
        for s in steps {
            let label = s["step"].as_str().unwrap_or("");
            if label == "add proxy without tags" {
                proxies.push(Proxy { id: u64::MAX - 1, addr: UNTAGGED.1.into(), tags: vec![] });
            }
            if label.starts_with("global: ") {
                let k = &s["kept"];
                global = (k["proxyEnabled"] == true).then(|| Global {
                    addr: k["proxyHostname"].as_str().expect("host").to_string(),
                    bypass: k["proxyBypassFilter"].as_str().unwrap_or("").split([',', ';']).map(|b| b.trim().to_string()).filter(|b| !b.is_empty()).collect(),
                    bypass_local: k["proxyBypassLocalAddresses"] == true,
                });
                // The proxy without tags was deleted before the global steps.
                proxies.retain(|p| p.addr != UNTAGGED.1);
            }
            for r in s["traffic"]["sites"].as_array().into_iter().flatten() {
                let site = r["site"].as_str().unwrap_or("");
                let tags: &[u64] = match indexer_tags.get(site) {
                    Some(t) => t,
                    None if site == super::LOGIN_SITE => &[tag_of[super::LOGIN_TAG]][..],
                    None => continue,
                };
                let host = r["host"].as_str().unwrap_or("");
                let host = host.rsplit_once(':').map_or(host, |(h, _)| h);
                let want = route(rule, tags, &proxies, global.as_ref(), host);
                let got = r["via"].as_str().map(str::to_string);
                compared += 1;
                if want != got {
                    out.push(format!("{label}: {site} {}: recorded {got:?}, rule {want:?}", r["path"].as_str().unwrap_or("")));
                }
            }
        }
        (out, compared)
    }

    #[test]
    fn every_indexer_request_takes_the_rules_route() {
        for rule in [Rule::Prowlarr, Rule::Dredgr] {
            let (bad, compared) = mismatches(rule, &golden());
            assert!(compared >= 140, "only {compared} requests compared");
            assert!(bad.is_empty(), "{rule:?}: {} of {compared} differ:\n{}", bad.len(), bad.join("\n"));
        }
    }

    /// Each alternative rule meets a request the recording routes otherwise: the recording
    /// pins the rule down.
    #[test]
    fn the_recording_tells_the_alternatives_apart() {
        let doc = golden();
        for rule in [Rule::GlobalFirst, Rule::UntaggedForAll, Rule::HighestId, Rule::LowestTagId, Rule::IndexerTagOrder, Rule::NoBypassList, Rule::NoLocalBypass] {
            assert!(!mismatches(rule, &doc).0.is_empty(), "{rule:?} agrees with every recorded request");
        }
    }

    #[test]
    fn wildcards_match_as_recorded() {
        assert!(wildcard("127.0.20.*", "127.0.20.2") && wildcard("*.0.20.2", "127.0.20.2") && wildcard("LOCALHOST", "localhost"));
        assert!(!wildcard("127.0.20.1", "127.0.20.10") && !wildcard("*.0.20.2", "127.0.20.1"));
    }

    /// What reached each proxy, by protocol: an HTTP proxy gets plain targets in absolute form
    /// and HTTPS ones by `CONNECT`, its credentials only after a 407 and on every request anew;
    /// SOCKS4 gets addresses (names resolved by Prowlarr) and the user name as user id; SOCKS5
    /// gets names as names, and offers user name and password only when it has them.
    #[test]
    fn each_protocol_is_spoken_as_recorded() {
        let doc = golden();
        let kind_of = |addr: &str| -> (&str, bool) {
            let ip = addr.rsplit_once(':').map_or(addr, |(ip, _)| ip);
            if let Some(p) = PROXIES.iter().find(|p| p.2 == ip) {
                return (p.1, !p.3.0.is_empty());
            }
            match ip {
                a if a == GLOBAL_AUTH => ("Socks5", true),
                a if a == UNTAGGED.1 || a == LATE.1 => ("Http", false),
                a if a == GLOBAL => ("Global", false),
                _ => panic!("unknown proxy {ip}"),
            }
        };
        let mut seen = BTreeMap::new();
        for s in doc["steps"].as_array().expect("steps") {
            let entries = s["traffic"]["proxies"].as_array().cloned().unwrap_or_default();
            for (i, e) in entries.iter().enumerate() {
                let (imp, creds) = kind_of(e["proxy"].as_str().expect("proxy"));
                let (kind, target, outcome) = (e["kind"].as_str().unwrap_or(""), e["target"].as_str().unwrap_or(""), e["outcome"].as_str().unwrap_or(""));
                *seen.entry(kind.to_string()).or_insert(0) += 1;
                match kind {
                    "http" => assert!(target.starts_with("GET http://"), "{e}"),
                    "connect" => assert!(e["tls"] != false && (target.ends_with(":443") || target.ends_with(":18443")), "{e}"),
                    "socks4" => assert!(target.split(':').next().is_some_and(|h| h.parse::<std::net::Ipv4Addr>().is_ok()), "SOCKS4 with a name: {e}"),
                    "socks5" => {
                        let host = target.trim_start_matches("name ").rsplit_once(':').map_or("", |(h, _)| h);
                        assert_eq!(target.starts_with("name "), host.parse::<std::net::IpAddr>().is_err(), "{e}");
                        if imp != "Global" {
                            assert_eq!(e["methods"], if creds { serde_json::json!([0, 2]) } else { serde_json::json!([0]) }, "{e}");
                        }
                    }
                    other => panic!("kind {other}: {e}"),
                }
                if imp != "Global" {
                    let expected = match kind {
                        "http" | "connect" => "Http",
                        "socks4" | "socks4a" => "Socks4",
                        _ => "Socks5",
                    };
                    assert_eq!(imp, expected, "{e}");
                }
                if imp == "Socks4" && creds {
                    assert_eq!(e["username"], "pu", "{e}");
                }
                // HTTP with credentials: sent only after the proxy's 407 for that very request.
                if (kind == "http" || kind == "connect") && e["username"].is_string() {
                    let before = i.checked_sub(1).map(|j| &entries[j]);
                    assert!(before.is_some_and(|b| b["outcome"] == "auth required" && b["target"] == e["target"] && b["proxy"] == e["proxy"]), "credentials without a 407 first: {e}");
                }
                // Credentials never sent unasked, so an open proxy never sees them.
                if (kind == "http" || kind == "connect") && outcome == "ok" && i == 0 {
                    assert!(!e["username"].is_string(), "{e}");
                }
            }
        }
        for kind in ["http", "connect", "socks4", "socks5"] {
            assert!(seen.get(kind).copied().unwrap_or(0) > 0, "no {kind} entry recorded: {seen:?}");
        }
    }

    fn step<'a>(doc: &'a Value, label: &str) -> &'a Value {
        doc["steps"].as_array().expect("steps").iter().find(|s| s["step"] == label).unwrap_or_else(|| panic!("no step {label}"))
    }

    /// Prowlarr tests a proxy before adding it (`forceSave` changes nothing) by fetching its
    /// ping page through it; a failing proxy fails its indexer's search, which backs the
    /// indexer off (429, `Retry-After` 60 on the ladder's first rung), and the health checks
    /// name the proxies that fail their periodic test.
    #[test]
    fn failures_are_answered_as_recorded() {
        let doc = golden();
        for p in PROXIES {
            let add = step(&doc, &format!("add proxy {}", p.0));
            // SOCKS4: the ping's host is resolved by Prowlarr, and the rig has no DNS.
            let want = if p.1 == "Socks4" { 400 } else { 201 };
            assert_eq!(add["status"], want, "{}: {add}", p.0);
            if want == 400 {
                assert_eq!(add["force_status"], 400, "{add}");
            }
            let test = step(&doc, &format!("test proxy {}", p.0));
            let fails = p.5.is_some() || p.1 == "Socks4";
            assert_eq!(test["status"], if fails { 400 } else { 200 }, "{}: {test}", p.0);
            if fails {
                assert!(test["body"].as_str().is_some_and(|b| b.contains("Unable to connect to proxy")), "{test}");
            } else {
                let ping = test["traffic"]["sites"].as_array().expect("sites").iter().find(|r| r["site"] == "ping").unwrap_or_else(|| panic!("{}: no ping", p.0));
                assert_eq!((ping["path"].as_str(), ping["tls"].as_bool(), ping["host"].as_str()), (Some("/v1/ping"), Some(true), Some(super::PING.0)), "{ping}");
            }
        }
        for p in ["pdown", "prefuse", "pbadauth"] {
            let first = step(&doc, &format!("t{p} broken: search"));
            assert_eq!((first["status"].as_u64(), first["retry_after"].as_str()), (Some(429), Some("60")), "{first}");
            assert!(first["body"].as_str().is_some_and(|b| b.contains("Indexer is disabled till")), "{first}");
            let again = step(&doc, &format!("t{p} broken, again: search"));
            assert_eq!(again["status"], 429, "{again}");
            assert!(again["traffic"]["proxies"].as_array().is_some_and(Vec::is_empty), "backed off, the proxy asked again: {again}");
        }
        let status = step(&doc, "failing proxies: status");
        let proxies = status["health"].as_array().expect("health").iter().find(|h| h["source"] == "IndexerProxyStatusCheck").expect("the proxies' health check");
        assert_eq!(proxies["type"], "warning");
        assert!(proxies["message"].as_str().is_some_and(|m| m.starts_with("Indexer proxies unavailable due to failures: ") && ["pdown", "prefuse", "pbadauth"].iter().all(|p| m.contains(p))), "{proxies}");
        // The global proxy down: its indexers' searches fail and back off the same way.
        let down = step(&doc, "tdirect, global down: search");
        assert_eq!((down["status"].as_u64(), down["retry_after"].as_str()), (Some(429), Some("60")), "{down}");
    }
}
