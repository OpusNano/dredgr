//! `cargo xt compare proxy`: which of the pinned Prowlarr's requests go through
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
//! its types, and when it is down; last, a Sonarr entry's test under it.
//! Written to `verify/golden/<prowlarr>/proxy/proxy.json`; the rule it shows is replayed by
//! `cargo test -p xtask compare_proxy`. Loopback only, inside the rig namespace.
//!
//! Steps whose order decides ids (the proxies' and indexers' adds) or that change what every
//! request takes (the global proxy, health checks) run alone; the rest run side by side, one
//! site's steps after another (`SERIAL=1`: one site at a time). The mock's logs are
//! never cleared: each step keeps the window of sequence numbers it ran in and claims from it
//! (`claim`) its site's requests and the proxy entries that carried them, or for a proxy test its
//! proxy's entries for the test page; what no step of a phase claims (Prowlarr's own proxy health
//! checks, mostly) is the phase's `<phase>: background` step.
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
pub type ProxyCase =
    (&'static str, &'static str, &'static str, (&'static str, &'static str), &'static str, Option<&'static str>);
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
    let plain = |n: usize, site: &str| rig::Range::ProxySites.site_url(n, site);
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
        out.push((
            site.clone(),
            format!("https://{}:{}/site/{site}/", rig::Range::ProxySites.host(n), rig::MOCK_TLS_PORT),
            vec![tag],
        ));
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

/// The app the global proxy's app steps test: served by the mock as `appip` under a
/// loopback address and as `appname` at the dotted host [`APP_HOST`]; its API key.
pub const APP_HOST: &str = "sonarr.example";
pub const APP_KEY: &str = "rig-app-key";

fn app_ip_url() -> String {
    format!("http://127.0.20.40:{}/site/appip", rig::MOCK_PORT)
}

fn app_name_url() -> String {
    format!("http://{APP_HOST}:{}", rig::MOCK_PORT)
}

/// What the mock answers as Sonarr: its status (the first request of Prowlarr's test).
fn app_site(host: Option<&str>) -> Value {
    let status = r#"{"appName":"Sonarr","version":"4.0.0.0","isProduction":true}"#;
    let mut site = json!({"kind": "json", "record": true, "routes": [{"path": "api/v3/system/status", "content_type": "application/json", "body": status}]});
    if let Some(h) = host {
        site["host"] = json!(h);
    }
    site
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

/// The mock's next sequence numbers in its request log and its proxy log: what it logs from
/// now on has these or later ones. Steps read their traffic from the shared logs by these,
/// which are never cleared.
#[derive(Clone, Copy, Debug)]
struct Mark {
    log: u64,
    proxy: u64,
}

fn mark() -> Mark {
    let s = mock("GET", "/__mock/stats", None).json();
    Mark {
        log: s["requests"].as_u64().expect("the mock's request count"),
        proxy: s["proxy_entries"]
            .as_u64()
            .expect("the mock's proxy entries: rebuild it (`cargo build --release -p dredgr-mock`)"),
    }
}

/// Whose traffic a step records from its window.
#[derive(Clone, Debug)]
enum Scope {
    /// Everything: the step ran alone.
    All,
    /// One site's requests (by the site's name) and the proxy entries that carried them:
    /// tunnels by their inner connection, HTTP-proxy requests by their URI, tunnels that were
    /// never granted by their target (`host:port`).
    Site { name: String, authority: String },
    /// The proxy test's page fetched through one proxy (its address, without port), and that
    /// proxy's entries aimed at the page's host.
    Ping(String),
}

/// A step whose traffic is read once the run is over: the mock's entries from `from` up to
/// `to` that its scope claims and no earlier step claimed.
struct Pending {
    label: String,
    value: Value,
    window: Option<(Scope, Mark, Mark)>,
}

impl Pending {
    fn plain(label: &str, value: Value) -> Pending {
        Pending { label: label.into(), value, window: None }
    }
}

/// `host:port` of a site's base URL.
fn authority_of(base: &str) -> String {
    let rest = base.split_once("://").map_or(base, |(_, r)| r);
    rest.split('/').next().unwrap_or("").to_string()
}

/// The proxy address an entry or `via` names, without the port.
fn ip_of(addr: &str) -> &str {
    addr.rsplit_once(':').map_or(addr, |(ip, _)| ip)
}

fn is_tunnel(kind: &str) -> bool {
    matches!(kind, "connect" | "socks4" | "socks4a" | "socks5")
}

/// A site's requests from one window, as the golden holds them.
fn site_traffic(key: &str, log: &[&Value]) -> Vec<Value> {
    log.iter()
        .map(|e| {
            let header = |name: &str| e["headers"].as_array().and_then(|h| h.iter().find(|kv| kv[0].as_str().is_some_and(|k| k.eq_ignore_ascii_case(name))).map(|kv| kv[1].clone()));
            json!({
                "site": e["site"], "method": e["method"], "path": scrub_key(&path_of(e["uri"].as_str().unwrap_or("")), key),
                "absolute": e["uri"].as_str().is_some_and(|u| u.contains("://")), "host": header("host"),
                "via": e["via"], "tls": e["tls"].as_bool().unwrap_or(false), "new_conn": e["conn_req"] == 0, "status": e["status"],
                "proxy_authorization": header("proxy-authorization"), "proxy_connection": header("proxy-connection"),
            })
        })
        .collect()
}

fn proxy_traffic(key: &str, log: &[&Value]) -> Vec<Value> {
    log.iter()
        .map(|p| {
            let mut p = (*p).clone();
            if let Some(o) = p.as_object_mut() {
                o.remove("seq");
                o.remove("conn");
                o.remove("recv_us");
            }
            if let Some(t) = p["target"].as_str() {
                p["target"] = json!(scrub_key(t, key));
            }
            p
        })
        .collect()
}

/// Which of the not yet claimed entries in a step's window its scope claims: (request log,
/// proxy log), each in the order logged.
fn claim<'a>(scope: &Scope, sites: &[&'a Value], proxies: &[&'a Value]) -> (Vec<&'a Value>, Vec<&'a Value>) {
    match scope {
        Scope::All => (sites.to_vec(), proxies.to_vec()),
        Scope::Ping(ip) => (
            sites.iter().copied().filter(|e| e["site"] == "ping" && e["via"].as_str() == Some(ip.as_str())).collect(),
            proxies
                .iter()
                .copied()
                .filter(|p| {
                    p["proxy"].as_str().map(ip_of) == Some(ip.as_str())
                        && p["target"].as_str().is_some_and(|t| {
                            t.trim_start_matches("name ").strip_prefix(PING.0).is_some_and(|r| r.starts_with(':'))
                        })
                })
                .collect(),
        ),
        Scope::Site { name, authority } => {
            let own: Vec<&Value> =
                sites.iter().copied().filter(|e| e["site"].as_str() == Some(name.as_str())).collect();
            let conns: std::collections::HashSet<u64> = own.iter().filter_map(|e| e["conn"].as_u64()).collect();
            let path = format!("/site/{name}/");
            let carried = proxies
                .iter()
                .copied()
                .filter(|p| {
                    let (kind, target, ok) =
                        (p["kind"].as_str().unwrap_or(""), p["target"].as_str().unwrap_or(""), p["outcome"] == "ok");
                    if kind == "http" {
                        target.contains(&path)
                    } else if ok {
                        is_tunnel(kind) && p["conn"].as_u64().is_some_and(|c| conns.contains(&c))
                    } else {
                        target.trim_start_matches("name ") == authority
                    }
                })
                .collect();
            (own, carried)
        }
    }
}

/// Every step's traffic, read from the mock's logs since `first`; after each phase of steps
/// that ran side by side, what none of them claimed (Prowlarr's own health checks, mostly) as
/// a step of its own, `<phase>: background`.
fn resolve(key: &str, first: Mark, steps: Vec<Pending>, phases: &[Phase]) -> Vec<Value> {
    let log =
        mock("GET", &format!("/__mock/log?since={}", first.log), None).json().as_array().cloned().unwrap_or_default();
    let plog = mock("GET", &format!("/__mock/proxylog?since={}", first.proxy), None)
        .json()
        .as_array()
        .cloned()
        .unwrap_or_default();
    let seq = |e: &Value| e["seq"].as_u64().expect("seq");
    let mut taken_log = std::collections::HashSet::new();
    let mut taken_proxy = std::collections::HashSet::new();
    let mut out = Vec::new();
    let take = |from: Mark,
                to: Mark,
                scope: &Scope,
                taken_log: &mut std::collections::HashSet<u64>,
                taken_proxy: &mut std::collections::HashSet<u64>| {
        let sites: Vec<&Value> =
            log.iter().filter(|e| (from.log..to.log).contains(&seq(e)) && !taken_log.contains(&seq(e))).collect();
        let proxies: Vec<&Value> = plog
            .iter()
            .filter(|e| (from.proxy..to.proxy).contains(&seq(e)) && !taken_proxy.contains(&seq(e)))
            .collect();
        let (sites, proxies) = claim(scope, &sites, &proxies);
        taken_log.extend(sites.iter().map(|e| seq(e)));
        taken_proxy.extend(proxies.iter().map(|e| seq(e)));
        json!({"sites": site_traffic(key, &sites), "proxies": proxy_traffic(key, &proxies)})
    };
    for (i, step) in steps.into_iter().enumerate() {
        let mut v = step.value;
        if let Some((scope, from, to)) = &step.window {
            v["traffic"] = take(*from, *to, scope, &mut taken_log, &mut taken_proxy);
            print_step(&step.label, &v["traffic"]);
        }
        v["step"] = json!(step.label);
        out.push(v);
        for p in phases.iter().filter(|p| p.after == i + 1) {
            let t = take(p.from, p.to, &Scope::All, &mut taken_log, &mut taken_proxy);
            if t["sites"].as_array().is_some_and(|a| !a.is_empty())
                || t["proxies"].as_array().is_some_and(|a| !a.is_empty())
            {
                let label = format!("{}: background", p.name);
                print_step(&label, &t);
                out.push(json!({"traffic": t, "step": label}));
            }
        }
    }
    out
}

fn print_step(label: &str, t: &Value) {
    println!(
        "--- {label}: {} site requests via {:?}; proxies {:?}",
        t["sites"].as_array().map_or(0, Vec::len),
        t["sites"]
            .as_array()
            .map(|s| s.iter().map(|e| e["via"].as_str().unwrap_or("-").to_string()).collect::<Vec<_>>())
            .unwrap_or_default(),
        t["proxies"]
            .as_array()
            .map(|s| s
                .iter()
                .map(|e| format!(
                    "{} {} {}",
                    e["proxy"].as_str().unwrap_or(""),
                    e["kind"].as_str().unwrap_or(""),
                    e["outcome"].as_str().unwrap_or("")
                ))
                .collect::<Vec<_>>())
            .unwrap_or_default()
    );
}

/// Steps that ran side by side: their window, and how many steps were recorded when it ended.
struct Phase {
    name: String,
    from: Mark,
    to: Mark,
    after: usize,
}

/// One search (and grab) of a phase run side by side: (label, site, indexer id, grab).
type Action = (String, String, u64, bool);

struct Run {
    key: String,
    first: Mark,
    steps: Vec<Pending>,
    phases: Vec<Phase>,
    /// Every site's `host:port`, for `Scope::Site`.
    authority: std::collections::BTreeMap<String, String>,
}

impl Run {
    /// A step that ran alone, from `from` on: everything until it settled is its traffic.
    fn alone(&mut self, label: &str, v: Value, from: Mark) {
        std::thread::sleep(SETTLE);
        self.steps.push(Pending { label: label.into(), value: v, window: Some((Scope::All, from, mark())) });
    }

    fn site(&self, site: &str) -> Scope {
        Scope::Site {
            name: site.into(),
            authority: self.authority.get(site).cloned().unwrap_or_else(|| panic!("no site {site}")),
        }
    }

    fn search_alone(&mut self, label: &str, id: u64, grab: bool) {
        let (steps, _) = search(&self.key, label, &Scope::All, id, grab, mark());
        self.steps.extend(steps);
    }

    /// Searches side by side, one site's one after another: each site's steps read only
    /// that site's requests and the proxy entries that carried them. `leading`: a step per site
    /// recorded before the phase (its add), which ends where the site's first search begins.
    fn side_by_side(
        &mut self,
        phase: &str,
        from: Mark,
        actions: &[Action],
        mut leading: std::collections::BTreeMap<String, Pending>,
    ) {
        let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
        for (i, a) in actions.iter().enumerate() {
            match groups.iter_mut().find(|g| g.0 == a.1) {
                Some(g) => g.1.push(i),
                None => groups.push((a.1.clone(), vec![i])),
            }
        }
        let threads = rig::record_threads(groups.len());
        let started = std::time::Instant::now();
        let done = crate::corpus_search::par_map(&groups, threads, |(site, members)| {
            let start = mark();
            let mut at = start;
            let mut out = Vec::new();
            for &i in members {
                let (label, _, id, grab) = &actions[i];
                let (steps, next) = search(&self.key, label, &self.site(site), *id, *grab, at);
                at = next;
                out.extend(steps.into_iter().enumerate().map(|(k, s)| ((i, k + 1), s)));
            }
            (site.clone(), members[0], start, out)
        });
        let mut ordered = Vec::new();
        for (site, first, start, steps) in done {
            if let Some(mut add) = leading.remove(&site) {
                if let Some(w) = add.window.as_mut() {
                    w.2 = start;
                }
                ordered.push(((first, 0), add));
            }
            ordered.extend(steps);
        }
        assert!(leading.is_empty(), "leading steps without searches: {:?}", leading.keys().collect::<Vec<_>>());
        ordered.sort_by_key(|o| o.0);
        self.steps.extend(ordered.into_iter().map(|o| o.1));
        self.phases.push(Phase { name: phase.into(), from, to: mark(), after: self.steps.len() });
        eprintln!("{phase}: {} sites in {:.0} s ({threads} at once)", groups.len(), started.elapsed().as_secs_f64());
    }

    /// Prowlarr's view after failures: the indexers' status, the health checks (run now).
    fn status(&mut self, label: &str) {
        let from = mark();
        let r = api(&self.key, "POST", "/api/v1/command", Some(r#"{"name":"CheckHealth"}"#));
        assert!(r.status / 100 == 2, "CheckHealth: {} {}", r.status, r.body);
        std::thread::sleep(Duration::from_secs(3));
        let health = api(&self.key, "GET", "/api/v1/health", None).json();
        let statuses = api(&self.key, "GET", "/api/v1/indexerstatus", None).json();
        let statuses: Vec<Value> = statuses.as_array().cloned().unwrap_or_default().iter().map(|s| json!({"indexerId": s["indexerId"], "disabled": s["disabledTill"].is_string(), "mostRecentFailure": s["mostRecentFailure"].is_string()})).collect();
        let health: Vec<Value> = health
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|h| json!({"source": h["source"], "type": h["type"], "message": h["message"]}))
            .collect();
        self.alone(&format!("{label}: status"), json!({"health": health, "indexerstatus": statuses}), from);
    }
}

fn get(key: &str, path: &str) -> crate::http::Reply {
    let sep = if path.contains('?') { '&' } else { '?' };
    crate::http::get(&rig::prowlarr_url(&format!("{path}{sep}apikey={key}")), 120)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// A search and a grab of the first release from `from` on: answers, each step's window, and
/// where the last one ended.
fn search(key: &str, label: &str, scope: &Scope, id: u64, grab: bool, from: Mark) -> (Vec<Pending>, Mark) {
    let r = get(key, &format!("/{id}/api?t=search&q=x"));
    let links = item_links(&r.body);
    let mut v = json!({"id": id, "status": r.status, "items": links.len()});
    if r.status != 200 || links.is_empty() {
        v["body"] = json!(short(&scrub_key(&r.body, key)));
        v["retry_after"] = json!(r.header("retry-after"));
    }
    std::thread::sleep(SETTLE);
    let mut at = mark();
    let mut out =
        vec![Pending { label: format!("{label}: search"), value: v, window: Some((scope.clone(), from, at)) }];
    if grab && let Some(Some(link)) = links.first() {
        let from = at;
        let (r, body) =
            crate::http::request_bytes("GET", link, &[], None, 120).unwrap_or_else(|e| panic!("{link}: {e}"));
        let file = body == crate::compare_options::TORRENT.as_bytes();
        let mut v = json!({"id": id, "status": r.status, "torrent": file});
        if !file {
            v["body"] = json!(short(&scrub_key(&String::from_utf8_lossy(&body), key)));
        }
        std::thread::sleep(SETTLE);
        at = mark();
        out.push(Pending { label: format!("{label}: grab"), value: v, window: Some((scope.clone(), from, at)) });
    }
    (out, at)
}

fn add_tag(key: &str, label: &str) -> u64 {
    let r = api(key, "POST", "/api/v1/tag", Some(&json!({"label": label}).to_string()));
    assert_eq!(r.status, 201, "tag {label}: {}", r.body);
    r.json()["id"].as_u64().expect("tag id")
}

pub fn proxy_item(
    schema: &[Value],
    name: &str,
    implementation: &str,
    host: &str,
    port: u16,
    cred: (&str, &str),
    tags: &[u64],
) -> Value {
    let mut item = schema
        .iter()
        .find(|s| s["implementation"] == implementation)
        .unwrap_or_else(|| panic!("{implementation} not in the proxy schema"))
        .clone();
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
    assert!(
        PROXIES
            .iter()
            .map(|p| p.2)
            .chain([UNTAGGED.1, LATE.1, GLOBAL, GLOBAL_AUTH])
            .all(|h| rig::Range::Proxies.contains(h)),
        "a proxy outside the proxies' range"
    );
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/proxy"));
    std::fs::create_dir_all(&dir).expect("golden dir");
    for (site, base, _) in torznab_sites() {
        let r = mock(
            "PUT",
            &format!("/__mock/sites/{site}"),
            Some(&crate::compare_limits::site_config(&base, false).to_string()),
        );
        assert_eq!(r.status, 200, "mock rejected {site}: {}", r.body);
    }
    let login = crate::login::cookie_site(LOGIN_COOKIE, crate::login::takelogin_ok());
    assert_eq!(mock("PUT", &format!("/__mock/sites/{LOGIN_SITE}"), Some(&login.to_string())).status, 200);
    let ping = json!({"kind": "json", "host": PING.0, "record": true, "routes": [{"path": PING.1, "content_type": "application/json", "body": PING.2}]});
    assert_eq!(mock("PUT", "/__mock/sites/ping", Some(&ping.to_string())).status, 200);
    for (name, host) in [("appip", None), ("appname", Some(APP_HOST))] {
        assert_eq!(mock("PUT", &format!("/__mock/sites/{name}"), Some(&app_site(host).to_string())).status, 200);
    }
    for p in PROXIES.iter().map(|p| (p.2, p.4)).chain([
        (UNTAGGED.1, "{}"),
        (LATE.1, "{}"),
        (GLOBAL, "{}"),
        (GLOBAL_AUTH, r#"{"username":"gu","password":"gp"}"#),
    ]) {
        assert_eq!(mock("PUT", &format!("/__mock/proxies/{}", p.0), Some(p.1)).status, 200);
    }

    let data = rig::run_dir().join("prowlarr-proxy");
    let _ = std::fs::remove_dir_all(&data);
    let login_url = login_url();
    install_defs(&data, &["dredgrloginpost"], &[("dredgrloginpost", login_url.as_str())]);
    let prowlarr = rig::start_prowlarr_at(&data);
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let started = std::time::Instant::now();
    let key = prowlarr.key.clone();
    let mut authority: std::collections::BTreeMap<String, String> =
        torznab_sites().into_iter().map(|(site, base, _)| (site, authority_of(&base))).collect();
    authority.insert(LOGIN_SITE.into(), authority_of(&login_url));
    let mut run = Run { key: key.clone(), first: mark(), steps: Vec::new(), phases: Vec::new(), authority };
    let pschema =
        api(&key, "GET", "/api/v1/indexerproxy/schema", None).json().as_array().cloned().expect("proxy schema");
    let ischema = api(&key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("indexer schema");
    run.steps.push(Pending::plain("proxy schema", json!({"kinds": pschema.iter().map(|s| json!({"implementation": s["implementation"], "fields": s["fields"].as_array().map(|f| f.iter().map(|f| json!([f["name"], f["value"]])).collect::<Vec<_>>())})).collect::<Vec<_>>()})));

    // One after another: Prowlarr picks the proxy that carries a request by their ids and the
    // tags'.
    let mut tags = std::collections::BTreeMap::new();
    let mut proxy_ids = Vec::new();
    tags.insert(LATE.0, add_tag(&key, LATE.0));
    for &(name, imp, addr, cred, _, _) in PROXIES {
        let tag = add_tag(&key, name);
        tags.insert(name, tag);
        let item = proxy_item(&pschema, name, imp, addr, rig::MOCK_PROXY_PORT, cred, &[tag]);
        let from = mark();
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
        run.alone(&format!("add proxy {name}"), v, from);
        match id {
            Some(id) => proxy_ids.push((name, id)),
            None => eprintln!("proxy {name} not added"),
        }
    }
    let item = proxy_item(&pschema, LATE.0, "Http", LATE.1, rig::MOCK_PROXY_PORT, ("", ""), &[tags[LATE.0]]);
    let from = mark();
    let r = api(&key, "POST", "/api/v1/indexerproxy", Some(&item.to_string()));
    assert_eq!(r.status, 201, "adding {}: {}", LATE.0, r.body);
    proxy_ids.push((LATE.0, r.json()["id"].as_u64().expect("id")));
    run.alone(
        &format!("add proxy {}", LATE.0),
        json!({"proxy": LATE.0, "status": r.status, "tag": tags[LATE.0]}),
        from,
    );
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
        let out =
            std::process::Command::new("sqlite3").arg(data.join("prowlarr.db")).arg(&sql).output().expect("sqlite3");
        let id: u64 = String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse()
            .unwrap_or_else(|_| panic!("inserting {name}: {}", String::from_utf8_lossy(&out.stderr)));
        proxy_ids.push((name, id));
    }
    // Prowlarr's download-link key written while it is stopped: searches at once would race to
    // save it.
    rig::write_download_key(&data);
    let _prowlarr = rig::start_prowlarr_at(&data);
    eprintln!("Prowlarr restarted with the SOCKS4 proxies");
    run.steps.push(Pending::plain(
        "ids",
        json!({"proxies": proxy_ids.iter().map(|(n, id)| json!([n, id])).collect::<Vec<_>>(), "tags": tags}),
    ));

    let mut ids = std::collections::BTreeMap::new();
    let phase_from = mark();
    let mut adds = std::collections::BTreeMap::new();
    let mut actions = Vec::new();
    for (site, base, holds) in torznab_sites() {
        let tag_ids: Vec<u64> = holds.iter().map(|t| tags[t]).collect();
        let mut item =
            crate::compare_newznab::generic_item(&ischema, "Torznab", &site, base.trim_end_matches('/'), None, None);
        item["tags"] = json!(tag_ids);
        let from = mark();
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
        adds.insert(
            site.clone(),
            Pending { label: format!("add {site}"), value: v, window: Some((run.site(&site), from, from)) },
        );
        actions.push((site.clone(), site, id, true));
    }
    std::thread::sleep(SETTLE);
    run.side_by_side("indexers", phase_from, &actions, adds);

    // Only now: Prowlarr tests an indexer through its proxy before adding it.
    for p in PROXIES {
        if let Some(cfg) = p.5 {
            assert_eq!(mock("PUT", &format!("/__mock/proxies/{}", p.2), Some(cfg)).status, 200);
        }
    }
    let down = proxy_ids.iter().find(|p| p.0 == "pdown").expect("pdown").1;
    let mut item = api(&key, "GET", &format!("/api/v1/indexerproxy/{down}"), None).json();
    set_field(&mut item, "port", json!(DOWN_PORT));
    let from = mark();
    let r = api(&key, "PUT", &format!("/api/v1/indexerproxy/{down}?forceSave=true"), Some(&item.to_string()));
    run.alone("pdown moved to a port nothing listens on", json!({"status": r.status, "body": short(&r.body)}), from);
    let from = mark();
    let addr_of = |name: &str| {
        PROXIES.iter().find(|p| p.0 == name).map(|p| p.2).or((name == LATE.0).then_some(LATE.1)).expect("proxy address")
    };
    let tests = crate::corpus_search::par_map(&proxy_ids, rig::record_threads(proxy_ids.len()), |&(name, id)| {
        let item = api(&key, "GET", &format!("/api/v1/indexerproxy/{id}"), None).json();
        let start = mark();
        let r = api(&key, "POST", "/api/v1/indexerproxy/test", Some(&item.to_string()));
        std::thread::sleep(SETTLE);
        Pending {
            label: format!("test proxy {name}"),
            value: json!({"proxy": name, "status": r.status, "body": short(&r.body)}),
            window: Some((Scope::Ping(addr_of(name).into()), start, mark())),
        }
    });
    run.steps.extend(tests);
    run.phases.push(Phase { name: "proxy tests".into(), from, to: mark(), after: run.steps.len() });

    let actions: Vec<Action> = ["pdown", "prefuse", "pbadauth"]
        .iter()
        .flat_map(|p| {
            let site = format!("t{p}");
            [
                (format!("{site} broken"), site.clone(), ids[&site], false),
                (format!("{site} broken, again"), site.clone(), ids[&site], false),
            ]
        })
        .collect();
    run.side_by_side("failing proxies", mark(), &actions, Default::default());
    run.status("failing proxies");

    let mut item = ischema
        .iter()
        .find(|s| s["definitionName"] == "dredgrloginpost")
        .expect("dredgrloginpost in the schema")
        .clone();
    item["enable"] = json!(true);
    item["appProfileId"] = json!(1);
    item["priority"] = json!(25);
    item["name"] = json!(LOGIN_SITE);
    item["tags"] = json!([tags[LOGIN_TAG]]);
    set_field(&mut item, "baseUrl", json!(login_url));
    set_field(&mut item, "username", json!("alice"));
    set_field(&mut item, "password", json!("secret"));
    let from = mark();
    let r = api(&key, "POST", "/api/v1/indexer", Some(&item.to_string()));
    assert_eq!(r.status, 201, "adding the login site: {} {}", r.status, short(&r.body));
    let login_id = r.json()["id"].as_u64().expect("id");
    run.alone("add login site", json!({"status": r.status, "id": login_id}), from);
    run.search_alone("login site", login_id, true);

    let item = proxy_item(&pschema, UNTAGGED.0, "Http", UNTAGGED.1, rig::MOCK_PROXY_PORT, ("", ""), &[]);
    let from = mark();
    let r = api(&key, "POST", "/api/v1/indexerproxy?forceSave=true", Some(&item.to_string()));
    let untagged_id = r.json()["id"].as_u64().expect("untagged proxy id");
    run.alone("add proxy without tags", json!({"status": r.status}), from);
    let actions = [
        ("tdirect, a proxy without tags".to_string(), "tdirect".to_string(), ids["tdirect"], false),
        ("tps5, a proxy without tags".to_string(), "tps5".to_string(), ids["tps5"], false),
    ];
    run.side_by_side("a proxy without tags", mark(), &actions, Default::default());
    let r = api(&key, "DELETE", &format!("/api/v1/indexerproxy/{untagged_id}"), None);
    assert!(r.status / 100 == 2, "delete: {}", r.status);

    let set = |run: &mut Run, label: &str, proxy, bypass: &str, local: bool| {
        let host = host_config(&key, proxy, bypass, local);
        let from = mark();
        let r = api(&key, "PUT", "/api/v1/config/host", Some(&host.to_string()));
        let kept = api(&key, "GET", "/api/v1/config/host", None).json();
        let v = json!({"status": r.status, "body": if r.status / 100 == 2 { json!("") } else { json!(short(&r.body)) },
            "kept": {"proxyEnabled": kept["proxyEnabled"], "proxyType": kept["proxyType"], "proxyHostname": kept["proxyHostname"], "proxyPort": kept["proxyPort"], "proxyBypassFilter": kept["proxyBypassFilter"], "proxyBypassLocalAddresses": kept["proxyBypassLocalAddresses"]}});
        run.alone(&format!("global: {label}"), v, from);
    };
    let both = |run: &mut Run, label: &str, sites: &[&str], more: &[Action]| {
        let mut actions: Vec<Action> =
            sites.iter().map(|s| (format!("{s}, {label}"), s.to_string(), ids[*s], false)).collect();
        actions.extend_from_slice(more);
        run.side_by_side(&format!("{label} searches"), mark(), &actions, Default::default());
    };
    let all = ["tdirect", "tdirect2", "tnamedirect", "tphttp", "tps5", "tnameps4", "ttlsphttp"];
    set(&mut run, "http, local not bypassed", Some(("http", GLOBAL, rig::MOCK_PROXY_PORT, ("", ""))), "", false);
    let more = [
        ("tdirect grab, global http".to_string(), "tdirect".to_string(), ids["tdirect"], true),
        ("login site, global http".to_string(), LOGIN_SITE.to_string(), login_id, false),
    ];
    both(&mut run, "global http", &all, &more);
    run.status("global http");
    set(
        &mut run,
        "http, bypass 127.0.20.1",
        Some(("http", GLOBAL, rig::MOCK_PROXY_PORT, ("", ""))),
        "127.0.20.1",
        false,
    );
    both(&mut run, "bypass 127.0.20.1", &["tdirect", "tdirect2"], &[]);
    set(
        &mut run,
        "http, bypass 127.0.20.*",
        Some(("http", GLOBAL, rig::MOCK_PROXY_PORT, ("", ""))),
        "127.0.20.*",
        false,
    );
    both(&mut run, "bypass 127.0.20.*", &["tdirect", "tdirect2", "tnamedirect"], &[]);
    set(
        &mut run,
        "http, bypass *.0.20.2,localhost",
        Some(("http", GLOBAL, rig::MOCK_PROXY_PORT, ("", ""))),
        "*.0.20.2,localhost",
        false,
    );
    both(&mut run, "bypass *.0.20.2,localhost", &["tdirect", "tdirect2", "tnamedirect"], &[]);
    set(&mut run, "http, local bypassed", Some(("http", GLOBAL, rig::MOCK_PROXY_PORT, ("", ""))), "", true);
    both(&mut run, "local bypassed", &["tdirect", "tnamedirect"], &[]);
    set(
        &mut run,
        "socks5 with credentials",
        Some(("socks5", GLOBAL_AUTH, rig::MOCK_PROXY_PORT, ("gu", "gp"))),
        "",
        false,
    );
    both(&mut run, "global socks5", &["tdirect", "tnamedirect", "tphttp", "ttlsphttp"], &[]);
    set(&mut run, "socks4", Some(("socks4", GLOBAL, rig::MOCK_PROXY_PORT, ("", ""))), "", false);
    both(&mut run, "global socks4", &["tdirect", "tnamedirect"], &[]);
    set(&mut run, "http, down", Some(("http", GLOBAL, DOWN_PORT, ("", ""))), "", false);
    both(&mut run, "global down", &["tdirect", "tphttp"], &[]);
    run.status("global down");
    std::thread::sleep(Duration::from_secs(10));
    run.status("global down, 10 s later");
    set(&mut run, "off", None, "", true);
    both(&mut run, "global off", &["tdirect", "tdirect2"], &[]);

    // Prowlarr's app test uses the same client as its syncs. The dotted name can be reached only
    // through a proxy: the namespace has no DNS.
    let aschema =
        api(&key, "GET", "/api/v1/applications/schema", None).json().as_array().cloned().expect("application schema");
    let app_test = |run: &mut Run, label: &str, base: &str| {
        let mut item =
            aschema.iter().find(|i| i["implementation"] == "Sonarr").expect("Sonarr in Prowlarr's schema").clone();
        item["name"] = json!("Sonarr");
        item["syncLevel"] = json!("disabled");
        set_field(&mut item, "prowlarrUrl", json!("http://localhost:9696"));
        set_field(&mut item, "baseUrl", json!(base));
        set_field(&mut item, "apiKey", json!(APP_KEY));
        let from = mark();
        let r = api(&key, "POST", "/api/v1/applications/test", Some(&item.to_string()));
        run.alone(
            &format!("app test: {label}"),
            json!({"status": r.status, "body": short(&r.body), "base": base}),
            from,
        );
    };
    let (by_ip, by_name) = (app_ip_url(), app_name_url());
    set(&mut run, "http, local not bypassed, apps", Some(("http", GLOBAL, rig::MOCK_PROXY_PORT, ("", ""))), "", false);
    app_test(&mut run, "loopback, local not bypassed", &by_ip);
    app_test(&mut run, "name, local not bypassed", &by_name);
    set(&mut run, "http, local bypassed, apps", Some(("http", GLOBAL, rig::MOCK_PROXY_PORT, ("", ""))), "", true);
    app_test(&mut run, "loopback, local bypassed", &by_ip);
    app_test(&mut run, "name, local bypassed", &by_name);
    set(
        &mut run,
        "http, bypass the app's name",
        Some(("http", GLOBAL, rig::MOCK_PROXY_PORT, ("", ""))),
        APP_HOST,
        false,
    );
    app_test(&mut run, "name, bypassed by the list", &by_name);
    set(&mut run, "off, apps", None, "", true);
    app_test(&mut run, "loopback, global off", &by_ip);

    let Run { first, steps, phases, .. } = run;
    let steps = resolve(&key, first, steps, &phases);
    println!("\n{} steps in {:.0} s", steps.len(), started.elapsed().as_secs_f64());
    let doc = json!({"prowlarr": version, "steps": steps});
    std::fs::write(dir.join("proxy.json"), serde_json::to_string_pretty(&doc).expect("json") + "\n")
        .expect("write golden");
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
        serde_json::from_str(
            &std::fs::read_to_string(&path)
                .unwrap_or_else(|_| panic!("{} is missing: run `cargo xt compare proxy`", path.display())),
        )
        .expect("json")
    }

    /// The global proxy as the host settings hold it.
    #[derive(Clone, Debug, Default)]
    struct Global {
        /// `http`, `socks4` or `socks5`.
        kind: String,
        addr: String,
        bypass: Vec<String>,
        bypass_local: bool,
    }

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
        /// dredgr's own: the indexer's proxy by `dredgr_server::proxy::Proxies::carrying`, the
        /// global proxy as the recorded host settings become dredgr's `globalProxy` setting
        /// (`settings::Values::set`), each request routed by the indexer's transport
        /// (`Transport::route_of`), as the server builds it.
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

    /// The recorded host settings read as dredgr's `globalProxy` setting (`settings::Values::set`).
    fn dredgr_global(global: Option<&Global>) -> Option<dredgr_server::proxy::Global> {
        let mut values = dredgr_server::settings::Values::default();
        if let Some(g) = global {
            let creds = if g.addr == GLOBAL_AUTH { ("gu", "gp") } else { ("", "") };
            let text = serde_json::json!({"kind": g.kind, "host": g.addr, "port": 18200, "username": creds.0, "password": creds.1, "bypass": g.bypass, "bypass_local": g.bypass_local});
            values
                .set(dredgr_server::settings::Name::GlobalProxy, &text.to_string())
                .expect("the recorded global proxy is a setting dredgr takes");
        }
        values.global_proxy
    }

    /// The global proxy a `global: ...` step left set.
    fn global_of(step: &Value) -> Option<Global> {
        let k = &step["kept"];
        (k["proxyEnabled"] == true).then(|| Global {
            kind: k["proxyType"].as_str().expect("type").to_string(),
            addr: k["proxyHostname"].as_str().expect("host").to_string(),
            bypass: k["proxyBypassFilter"]
                .as_str()
                .unwrap_or("")
                .split([',', ';'])
                .map(|b| b.trim().to_string())
                .filter(|b| !b.is_empty())
                .collect(),
            bypass_local: k["proxyBypassLocalAddresses"] == true,
        })
    }

    /// dredgr's route for a request to `host` (as logged: a port) of an indexer holding `tags`:
    /// the proxy's address, without port; `None` is direct.
    fn dredgr_route(tags: &[u64], proxies: &[Proxy], global: Option<&Global>, host: &str, tls: bool) -> Option<String> {
        use dredgr_server::proxy::{Configured, Kind, Proxies, Proxy as Wire};
        let id = |n: u64| u32::try_from(n).unwrap_or(u32::MAX);
        let all = Proxies::new(
            proxies
                .iter()
                .map(|p| Configured {
                    id: id(p.id),
                    name: p.addr.clone(),
                    via: dredgr_server::proxy::Via::Proxy(Wire {
                        kind: Kind::Http,
                        host: p.addr.clone(),
                        port: 1,
                        username: String::new(),
                        password: String::new(),
                    }),
                    tags: p.tags.iter().map(|&t| id(t)).collect(),
                    indexers: Vec::new(),
                    source: dredgr_server::config::Source::Api,
                })
                .collect(),
        );
        let own = all.carriage(0, &tags.iter().map(|&t| id(t)).collect::<Vec<_>>()).proxy;
        let transport =
            dredgr_server::transport::Transport::default().globally(dredgr_global(global).into()).through(own);
        let url = format!("{}://{host}/", if tls { "https" } else { "http" });
        transport.route_of(&url).expect("a URL").map(|p| p.host.clone())
    }

    /// Which proxy (its address, without port) carries a request of an indexer holding `tags`
    /// (in the indexer's order) to `host`; `None` is direct.
    fn route(rule: Rule, tags: &[u64], proxies: &[Proxy], global: Option<&Global>, host: &str) -> Option<String> {
        let shares = |p: &Proxy| {
            if rule == Rule::UntaggedForAll && p.tags.is_empty() {
                true
            } else {
                p.tags.iter().any(|t| tags.contains(t))
            }
        };
        let mut candidates: Vec<&Proxy> = proxies.iter().filter(|p| shares(p)).collect();
        match rule {
            Rule::HighestId => candidates.sort_by_key(|p| std::cmp::Reverse(p.id)),
            Rule::LowestTagId => candidates.sort_by_key(|p| p.tags.iter().filter(|t| tags.contains(t)).min().copied()),
            Rule::IndexerTagOrder => candidates.sort_by_key(|p| tags.iter().position(|t| p.tags.contains(t))),
            _ => candidates.sort_by_key(|p| p.id),
        }
        let own = candidates.first().map(|p| p.addr.clone());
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
        let tag_of: BTreeMap<String, u64> = ids["tags"]
            .as_object()
            .expect("tags")
            .iter()
            .map(|(k, v)| (k.clone(), v.as_u64().expect("tag id")))
            .collect();
        let addr_of = |name: &str| {
            PROXIES
                .iter()
                .find(|p| p.0 == name)
                .map(|p| p.2)
                .or((name == LATE.0).then_some(LATE.1))
                .unwrap_or_else(|| panic!("no proxy {name}"))
        };
        let mut proxies: Vec<Proxy> = ids["proxies"]
            .as_array()
            .expect("proxies")
            .iter()
            .map(|p| {
                let name = p[0].as_str().expect("name");
                Proxy { id: p[1].as_u64().expect("id"), addr: addr_of(name).to_string(), tags: vec![tag_of[name]] }
            })
            .collect();
        let indexer_tags: BTreeMap<String, Vec<u64>> = torznab_sites()
            .into_iter()
            .map(|(site, _, holds)| (site, holds.iter().map(|t| tag_of[*t]).collect()))
            .collect();
        let mut global: Option<Global> = None;
        let (mut out, mut compared) = (Vec::new(), 0);
        for s in steps {
            let label = s["step"].as_str().unwrap_or("");
            if label == "add proxy without tags" {
                proxies.push(Proxy { id: u64::MAX - 1, addr: UNTAGGED.1.into(), tags: vec![] });
            }
            if label.starts_with("global: ") {
                global = global_of(s);
                proxies.retain(|p| p.addr != UNTAGGED.1);
            }
            for r in s["traffic"]["sites"].as_array().into_iter().flatten() {
                let site = r["site"].as_str().unwrap_or("");
                let tags: &[u64] = match indexer_tags.get(site) {
                    Some(t) => t,
                    None if site == super::LOGIN_SITE => &[tag_of[super::LOGIN_TAG]][..],
                    None => continue,
                };
                let logged = r["host"].as_str().unwrap_or("");
                let host = logged.rsplit_once(':').map_or(logged, |(h, _)| h);
                let want = if rule == Rule::Dredgr {
                    dredgr_route(tags, &proxies, global.as_ref(), logged, r["tls"] == true)
                } else {
                    route(rule, tags, &proxies, global.as_ref(), host)
                };
                let got = r["via"].as_str().map(str::to_string);
                compared += 1;
                if want != got {
                    out.push(format!(
                        "{label}: {site} {}: recorded {got:?}, rule {want:?}",
                        r["path"].as_str().unwrap_or("")
                    ));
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

    /// The proxies Prowlarr's health check named failing are those dredgr names (its own
    /// failures: no connection, credentials refused) and the declared differences: a proxy
    /// refusing the site (EXPLAINED `proxies-failing-from-use`) and the SOCKS4 proxies, failing
    /// Prowlarr's ping only in the rig.
    #[test]
    fn the_proxies_failing_differ_only_as_explained() {
        let doc = golden();
        let status = doc["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .find(|s| s["step"] == "failing proxies: status")
            .expect("the status after the failures");
        let message = status["health"]
            .as_array()
            .expect("health")
            .iter()
            .find(|h| h["source"] == "IndexerProxyStatusCheck")
            .and_then(|h| h["message"].as_str())
            .expect("the proxies' check");
        let mut recorded: Vec<&str> = message
            .strip_prefix("Indexer proxies unavailable due to failures: ")
            .expect("the message")
            .split(", ")
            .collect();
        recorded.sort_unstable();
        let own = |p: &&super::ProxyCase| p.5.is_some_and(|f| !f.contains("refuse"));
        let explained = |p: &&super::ProxyCase| p.5.is_some_and(|f| f.contains("refuse")) || p.1 == "Socks4";
        let mut want: Vec<&str> = PROXIES.iter().filter(|p| own(p) || explained(p)).map(|p| p.0).collect();
        want.sort_unstable();
        assert_eq!(recorded, want);
        let dredgr: Vec<&str> = PROXIES.iter().filter(own).map(|p| p.0).collect();
        assert_eq!(dredgr, ["pdown", "pbadauth"]);
    }

    /// Prowlarr's requests to an app go through the global proxy, under the
    /// same bypass list and local rule as an indexer's (recorded: an app's test at a loopback
    /// address and at a dotted name, the local rule off and on, the name on the list, the proxy
    /// off; a bypassed name the rig cannot resolve sent nothing). dredgr's apps transport
    /// (`System::apps`) routes each the same.
    #[test]
    fn the_apps_go_through_the_global_proxy_as_recorded() {
        let doc = golden();
        let mut global = None;
        let (mut compared, mut proxied) = (0, 0);
        for s in doc["steps"].as_array().expect("steps") {
            let label = s["step"].as_str().unwrap_or("");
            if label.starts_with("global: ") {
                global = global_of(s);
            }
            if !label.starts_with("app test: ") {
                continue;
            }
            let base = s["base"].as_str().expect("the app's base URL");
            let asked: Vec<&Value> = s["traffic"]["sites"]
                .as_array()
                .expect("sites")
                .iter()
                .filter(|r| r["site"] == "appip" || r["site"] == "appname")
                .collect();
            let recorded = match asked.as_slice() {
                [] => {
                    assert!(
                        s["body"].as_str().is_some_and(|b| b.contains("cannot connect to Sonarr")),
                        "{label}: nothing asked, not a failed connection: {s}"
                    );
                    None
                }
                [one] => one["via"].as_str().map(str::to_string),
                more => panic!("{label}: {} requests to the app", more.len()),
            };
            let system = dredgr_server::api::System::default();
            system.global_proxy.set(dredgr_global(global.as_ref()));
            let route = system.apps.route_of(base).expect("a URL").map(|p| p.host.clone());
            assert_eq!(route, recorded, "{label}");
            compared += 1;
            proxied += usize::from(recorded.is_some());
        }
        assert_eq!((compared, proxied), (6, 3), "the recorded app tests");
    }

    /// Each alternative rule meets a request the recording routes otherwise: the recording
    /// pins the rule down.
    #[test]
    fn the_recording_tells_the_alternatives_apart() {
        let doc = golden();
        for rule in [
            Rule::GlobalFirst,
            Rule::UntaggedForAll,
            Rule::HighestId,
            Rule::LowestTagId,
            Rule::IndexerTagOrder,
            Rule::NoBypassList,
            Rule::NoLocalBypass,
        ] {
            assert!(!mismatches(rule, &doc).0.is_empty(), "{rule:?} agrees with every recorded request");
        }
    }

    /// Steps run side by side read one shared log; each claims only its own site's
    /// requests, the tunnels that carried them (by inner connection), the HTTP-proxy requests
    /// for its site's URIs and the tunnels to its site that were never granted; a proxy test
    /// only its proxy's entries for the test page.
    #[test]
    fn each_step_claims_only_its_own_traffic() {
        use super::{Scope, claim};
        use serde_json::json;
        let sites = [
            json!({"seq": 1, "site": "ta", "conn": 7, "via": "127.0.21.5"}),
            json!({"seq": 2, "site": "tb", "conn": 8, "via": "127.0.21.5"}),
            json!({"seq": 3, "site": "ta", "conn": 9, "via": "127.0.21.1"}),
            json!({"seq": 4, "site": "ping", "conn": 10, "via": "127.0.21.1"}),
            json!({"seq": 5, "site": "ping", "conn": 11, "via": "127.0.21.5"}),
        ];
        let proxies = [
            json!({"seq": 1, "proxy": "127.0.21.5:18200", "kind": "socks5", "target": "127.0.20.1:18100", "outcome": "ok", "conn": 7}),
            json!({"seq": 2, "proxy": "127.0.21.5:18200", "kind": "socks5", "target": "127.0.20.2:18100", "outcome": "ok", "conn": 8}),
            json!({"seq": 3, "proxy": "127.0.21.1:18200", "kind": "http", "target": "GET http://127.0.20.1:18100/site/ta/api?t=search", "outcome": "ok", "conn": 9}),
            json!({"seq": 4, "proxy": "127.0.21.1:18200", "kind": "http", "target": "GET http://127.0.20.2:18100/site/tb/api?t=search", "outcome": "auth required", "conn": 9}),
            json!({"seq": 5, "proxy": "127.0.21.8:18200", "kind": "socks5", "target": "127.0.20.1:18100", "outcome": "refused", "conn": 0}),
            json!({"seq": 6, "proxy": "127.0.21.8:18200", "kind": "socks5", "target": "name prowlarr.servarr.com:443", "outcome": "refused", "conn": 0}),
            json!({"seq": 7, "proxy": "127.0.21.1:18200", "kind": "connect", "target": "prowlarr.servarr.com:443", "outcome": "ok", "conn": 10}),
            json!({"seq": 8, "proxy": "127.0.21.5:18200", "kind": "socks5", "target": "name prowlarr.servarr.com:443", "outcome": "ok", "conn": 11}),
        ];
        let (s, p): (Vec<_>, Vec<_>) = (sites.iter().collect(), proxies.iter().collect());
        let seqs = |v: &[&serde_json::Value]| v.iter().map(|e| e["seq"].as_u64().unwrap()).collect::<Vec<_>>();
        let (a, ap) = claim(&Scope::Site { name: "ta".into(), authority: "127.0.20.1:18100".into() }, &s, &p);
        assert_eq!((seqs(&a), seqs(&ap)), (vec![1, 3], vec![1, 3, 5]));
        let (b, bp) = claim(&Scope::Site { name: "tb".into(), authority: "127.0.20.2:18100".into() }, &s, &p);
        assert_eq!((seqs(&b), seqs(&bp)), (vec![2], vec![2, 4]));
        let (g, gp) = claim(&Scope::Ping("127.0.21.1".into()), &s, &p);
        assert_eq!((seqs(&g), seqs(&gp)), (vec![4], vec![7]));
        let (all, allp) = claim(&Scope::All, &s, &p);
        assert_eq!((all.len(), allp.len()), (5, 8));
    }

    /// What no step of a phase run side by side claimed is Prowlarr's own traffic (its proxy
    /// health checks fetch the test page): an indexer's request there came after its step's
    /// window, which `SETTLE` must cover.
    #[test]
    fn background_holds_no_indexer_request() {
        let doc = golden();
        let mut seen = 0;
        for s in doc["steps"].as_array().expect("steps") {
            if !s["step"].as_str().is_some_and(|l| l.ends_with(": background")) {
                continue;
            }
            seen += 1;
            for r in s["traffic"]["sites"].as_array().expect("sites") {
                assert_eq!(r["site"], "ping", "{}: {r}", s["step"]);
            }
            for p in s["traffic"]["proxies"].as_array().expect("proxies") {
                let target = p["target"].as_str().unwrap_or("").trim_start_matches("name ");
                assert!(
                    target.starts_with(super::PING.0) || target.starts_with("indexers.prowlarr.com"),
                    "{}: {p}",
                    s["step"]
                );
            }
        }
        assert!(seen > 0, "no background step: not a parallel recording");
    }

    #[test]
    fn wildcards_match_as_recorded() {
        assert!(
            wildcard("127.0.20.*", "127.0.20.2")
                && wildcard("*.0.20.2", "127.0.20.2")
                && wildcard("LOCALHOST", "localhost")
        );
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
                let (kind, target, outcome) = (
                    e["kind"].as_str().unwrap_or(""),
                    e["target"].as_str().unwrap_or(""),
                    e["outcome"].as_str().unwrap_or(""),
                );
                *seen.entry(kind.to_string()).or_insert(0) += 1;
                match kind {
                    "http" => assert!(target.starts_with("GET http://"), "{e}"),
                    "connect" => {
                        assert!(e["tls"] != false && (target.ends_with(":443") || target.ends_with(":18443")), "{e}")
                    }
                    "socks4" => assert!(
                        target.split(':').next().is_some_and(|h| h.parse::<std::net::Ipv4Addr>().is_ok()),
                        "SOCKS4 with a name: {e}"
                    ),
                    "socks5" => {
                        let host = target.trim_start_matches("name ").rsplit_once(':').map_or("", |(h, _)| h);
                        assert_eq!(target.starts_with("name "), host.parse::<std::net::IpAddr>().is_err(), "{e}");
                        if imp != "Global" {
                            assert_eq!(
                                e["methods"],
                                if creds { serde_json::json!([0, 2]) } else { serde_json::json!([0]) },
                                "{e}"
                            );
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
                if (kind == "http" || kind == "connect") && e["username"].is_string() {
                    let before = i.checked_sub(1).map(|j| &entries[j]);
                    assert!(
                        before.is_some_and(|b| b["outcome"] == "auth required"
                            && b["target"] == e["target"]
                            && b["proxy"] == e["proxy"]),
                        "credentials without a 407 first: {e}"
                    );
                }
                if (kind == "http" || kind == "connect") && outcome == "ok" && i == 0 {
                    assert!(!e["username"].is_string(), "credentials sent unasked: {e}");
                }
            }
        }
        for kind in ["http", "connect", "socks4", "socks5"] {
            assert!(seen.get(kind).copied().unwrap_or(0) > 0, "no {kind} entry recorded: {seen:?}");
        }
    }

    fn step<'a>(doc: &'a Value, label: &str) -> &'a Value {
        doc["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .find(|s| s["step"] == label)
            .unwrap_or_else(|| panic!("no step {label}"))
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
                let ping = test["traffic"]["sites"]
                    .as_array()
                    .expect("sites")
                    .iter()
                    .find(|r| r["site"] == "ping")
                    .unwrap_or_else(|| panic!("{}: no ping", p.0));
                assert_eq!(
                    (ping["path"].as_str(), ping["tls"].as_bool(), ping["host"].as_str()),
                    (Some("/v1/ping"), Some(true), Some(super::PING.0)),
                    "{ping}"
                );
            }
        }
        for p in ["pdown", "prefuse", "pbadauth"] {
            let first = step(&doc, &format!("t{p} broken: search"));
            assert_eq!((first["status"].as_u64(), first["retry_after"].as_str()), (Some(429), Some("60")), "{first}");
            assert!(first["body"].as_str().is_some_and(|b| b.contains("Indexer is disabled till")), "{first}");
            let again = step(&doc, &format!("t{p} broken, again: search"));
            assert_eq!(again["status"], 429, "{again}");
            assert!(
                again["traffic"]["proxies"].as_array().is_some_and(Vec::is_empty),
                "backed off, the proxy asked again: {again}"
            );
        }
        let status = step(&doc, "failing proxies: status");
        let proxies = status["health"]
            .as_array()
            .expect("health")
            .iter()
            .find(|h| h["source"] == "IndexerProxyStatusCheck")
            .expect("the proxies' health check");
        assert_eq!(proxies["type"], "warning");
        assert!(
            proxies["message"].as_str().is_some_and(|m| m.starts_with("Indexer proxies unavailable due to failures: ")
                && ["pdown", "prefuse", "pbadauth"].iter().all(|p| m.contains(p))),
            "{proxies}"
        );
        let down = step(&doc, "tdirect, global down: search");
        assert_eq!((down["status"].as_u64(), down["retry_after"].as_str()), (Some(429), Some("60")), "{down}");
    }
}
