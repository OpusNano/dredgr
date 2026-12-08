//! `cargo xtask compare options`: what the pinned Prowlarr's feed answers for a Generic Torznab
//! indexer as its options change: prefer magnet off and on (each release's guid and
//! where its download link leads: the site's file or a redirect to the magnet), then the indexer
//! disabled (caps, searches and a grab of a link handed out before), then failing while enabled,
//! disabled and enabled again (Prowlarr's health after a `CheckHealth`, and whether the back-off
//! outlives the switch).
//!
//! The site serves `rig/pages/tz-magnets.xml` (its `http://tracker.invalid/` made the mock's
//! address) and a small torrent file at each `dl/<n>.torrent`. Written to
//! `verify/golden/<prowlarr>/options/feed.json`, replayed by `cargo test -p xtask
//! compare_options`. Loopback only, inside the rig namespace.

use std::time::Duration;

use serde_json::{Value, json};

use crate::compare::{api, feed_items, kept_headers, mock, scrub_key};
use crate::compare_newznab::{RSS, answer, page};
use crate::compare_sync::set_field;
use crate::http;
use crate::rig;

/// Long enough for Prowlarr's per-host spacing (2 s) and for requests it sends after answering.
const SETTLE: Duration = Duration::from_millis(2300);

pub const SITE: &str = "tzopt";
pub const PAGE: &str = "tz-magnets.xml";
pub const CAPS: &str = "tzcaps-all.xml";

/// The file each `dl/<n>.torrent` answers: a minimal torrent (bencoded, one 1-byte file).
pub const TORRENT: &str = "d4:infod6:lengthi1e4:name1:a12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaaee";

/// The torrent files the page links to.
pub const FILES: &[u32] = &[1, 3, 5, 6, 7];

/// The page with its links on `base` (the site's address, ending in `/`).
pub fn site_page(base: &str) -> String {
    page(PAGE).replace("http://tracker.invalid/", base)
}

/// Each item's download link, as written (unescaped).
pub fn item_links(body: &str) -> Vec<Option<String>> {
    body.split("<item>")
        .skip(1)
        .map(|chunk| {
            let chunk = chunk.split("</item>").next().unwrap_or("");
            let i = chunk.find("<link>")? + "<link>".len();
            let j = chunk[i..].find("</link>")?;
            Some(chunk[i..i + j].replace("&amp;", "&"))
        })
        .collect()
}

/// The site's requests in the mock's log: (method, URI, status).
fn upstream() -> Vec<Value> {
    let log = mock("GET", "/__mock/log", None).json().as_array().cloned().unwrap_or_default();
    log.into_iter()
        .filter(|e| e["site"] == SITE)
        .map(|e| json!({"method": e["method"], "uri": e["uri"], "status": e["status"]}))
        .collect()
}

fn short(s: &str) -> String {
    s.chars().take(1500).collect()
}

struct Run {
    key: String,
    id: u64,
    item: Value,
    base: String,
    steps: Vec<Value>,
}

impl Run {
    fn get(&self, path: &str) -> http::Reply {
        let sep = if path.contains('?') { '&' } else { '?' };
        http::get(&rig::prowlarr_url(&format!("{path}{sep}apikey={}", self.key)), 120)
            .unwrap_or_else(|e| panic!("{path}: {e}"))
    }

    /// A feed request: status, headers, the body (with the key scrubbed) when it is not a feed of
    /// items, else the items and where each one's link leads.
    fn feed(&mut self, label: &str, path: &str, grab: bool) -> Vec<Option<String>> {
        mock("DELETE", "/__mock/log", None);
        let r = self.get(path);
        std::thread::sleep(SETTLE);
        let up = upstream();
        let items = feed_items(&r.body);
        let links = item_links(&r.body);
        let mut answer = json!({"status": r.status, "headers": kept_headers(&r), "items": items.len(), "upstream": up});
        if items.is_empty() {
            answer["body"] = json!(short(&scrub_key(&r.body, &self.key)));
        } else {
            answer["feed_items"] = json!(items);
        }
        if grab {
            answer["grabs"] = json!(links.iter().map(|l| l.as_ref().map(|l| self.grab(l))).collect::<Vec<_>>());
        }
        println!(
            "--- {label}: {} {} items, {} upstream",
            r.status,
            items.len(),
            answer["upstream"].as_array().map_or(0, Vec::len)
        );
        self.steps.push(json!({"step": label, "path": path, "answer": answer}));
        links
    }

    /// Where a download link leads: Prowlarr's answer and the site's requests meanwhile.
    fn grab(&self, link: &str) -> Value {
        mock("DELETE", "/__mock/log", None);
        let r = http::get(link, 60).unwrap_or_else(|e| panic!("{link}: {e}"));
        std::thread::sleep(SETTLE);
        let location = r.header("location").map(|l| l.replace(&self.base, "{SITE}/"));
        let body = if r.status == 200 && r.body == TORRENT {
            "the torrent file".to_string()
        } else {
            short(&scrub_key(&r.body, &self.key))
        };
        let out = json!({"status": r.status, "location": location, "content_type": r.header("content-type"), "body": body, "upstream": upstream()});
        println!("    grab: {} {}", r.status, location.as_deref().unwrap_or(""));
        out
    }

    /// The indexer saved with a change.
    fn put(&mut self, label: &str, change: impl FnOnce(&mut Value)) {
        mock("DELETE", "/__mock/log", None);
        change(&mut self.item);
        let r =
            api(&self.key, "PUT", &format!("/api/v1/indexer/{}?forceSave=true", self.id), Some(&self.item.to_string()));
        assert!(r.status == 202 || r.status == 200, "{label}: {} {:.600}", r.status, r.body);
        self.item = r.json();
        std::thread::sleep(SETTLE);
        println!("--- {label}");
        self.steps.push(json!({"step": label, "upstream": upstream()}));
    }

    /// Prowlarr's health after a `CheckHealth` command, and the indexer's status.
    fn health(&mut self, label: &str) {
        api(&self.key, "POST", "/api/v1/command", Some(&json!({"name": "CheckHealth"}).to_string()));
        std::thread::sleep(SETTLE);
        let health: Vec<Value> = api(&self.key, "GET", "/api/v1/health", None)
            .json()
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|h| json!({"source": h["source"], "type": h["type"], "message": h["message"]}))
            .collect();
        let status: Vec<Value> = api(&self.key, "GET", "/api/v1/indexerstatus", None)
            .json()
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|s| json!({"indexerId": s["indexerId"], "disabledTill": s["disabledTill"].is_string()}))
            .collect();
        println!("--- {label}: health {health:?}; status {status:?}");
        self.steps.push(json!({"step": label, "health": health, "indexer_status": status}));
    }

    fn site(&mut self, label: &str, failing: bool) {
        let cfg = site_config(&self.base, failing);
        let r = mock("PUT", &format!("/__mock/sites/{SITE}"), Some(&cfg.to_string()));
        assert_eq!(r.status, 200, "mock rejected the site: {}", r.body);
        self.steps.push(json!({"step": label}));
    }
}

/// The mock site: caps, the torrent files, and the page (or a 500) for every other request.
fn site_config(base: &str, failing: bool) -> Value {
    let mut routes =
        vec![json!({"path": "api", "query": "t=caps", "content_type": "application/xml", "body": page(CAPS)})];
    for n in FILES {
        routes.push(
            json!({"path": format!("dl/{n}.torrent"), "content_type": "application/x-bittorrent", "body": TORRENT}),
        );
    }
    let fallback = if failing { answer(500, "text/plain", "broken") } else { answer(200, RSS, &site_page(base)) };
    json!({"kind": "xml", "total": 0, "record": true, "routes": routes, "fallback": fallback})
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/options"));
    std::fs::create_dir_all(&dir).expect("golden dir");
    let url = format!("http://127.0.7.1:{}/site/{SITE}", rig::MOCK_PORT);
    let base = format!("{url}/");

    let data = rig::run_dir().join("prowlarr-options");
    let _ = std::fs::remove_dir_all(&data);
    let prowlarr = rig::start_prowlarr_at(&data);
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let key = prowlarr.key.clone();
    let schema = api(&key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    let item = crate::compare_newznab::generic_item(&schema, "Torznab", SITE, &url, None, None);
    let mut run = Run { key: key.clone(), id: 0, item, base: base.clone(), steps: Vec::new() };
    run.site("site up", false);

    let r = api(&key, "POST", "/api/v1/indexer?forceSave=true", Some(&run.item.to_string()));
    assert_eq!(r.status, 201, "adding the indexer failed: {} {:.600}", r.status, r.body);
    run.item = r.json();
    run.id = run.item["id"].as_u64().expect("id");
    let id = run.id;
    run.steps.push(json!({"step": "add"}));

    let search = format!("/{id}/api?t=search");
    let caps = format!("/{id}/api?t=caps");
    let tv = format!("/{id}/api?t=tvsearch&q=x");
    let newznab = format!("/api/v1/indexer/{id}/newznab?t=search");
    run.feed("caps", &caps, false);
    let before = run.feed("search, prefer magnet off", &search, true);
    run.put("prefer magnet on", |i| set_field(i, "torrentBaseSettings.preferMagnetUrl", json!(true)));
    run.feed("search, prefer magnet on", &search, true);
    run.feed("tvsearch, prefer magnet on", &tv, false);

    run.put("disabled", |i| i["enable"] = json!(false));
    run.feed("caps, disabled", &caps, false);
    run.feed("search, disabled", &search, false);
    run.feed("tvsearch, disabled", &tv, false);
    run.feed("newznab path, disabled", &newznab, false);
    // Links handed out while it was enabled: the first release's (a file) and the second's (a
    // magnet), both from the search with prefer magnet off.
    let grabs: Vec<Value> = before.iter().take(2).flatten().map(|l| run.grab(l)).collect();
    run.steps.push(json!({"step": "grabs of earlier links, disabled", "grabs": grabs}));
    run.health("health, disabled and never failed");

    run.put("enabled, prefer magnet off", |i| {
        i["enable"] = json!(true);
        set_field(i, "torrentBaseSettings.preferMagnetUrl", json!(false));
    });
    run.site("site failing", true);
    run.feed("search, failing", &format!("/{id}/api?t=search&q=fails"), false);
    run.health("health, failing");
    run.put("disabled while failing", |i| i["enable"] = json!(false));
    run.health("health, disabled while failing");
    run.site("site up again", false);
    run.put("enabled again", |i| i["enable"] = json!(true));
    run.health("health, enabled again");
    run.feed("search, enabled again", &format!("/{id}/api?t=search&q=again"), false);

    let doc =
        json!({"prowlarr": version, "site": SITE, "url": url, "page": PAGE, "caps_page": CAPS, "steps": run.steps});
    std::fs::write(dir.join("feed.json"), serde_json::to_string_pretty(&doc).expect("json") + "\n")
        .expect("write golden");
    println!("\nProwlarr's answers are in {}", dir.display());
    true
}

/// Replays `verify/golden/<prowlarr>/options/feed.json` through dredgr's server, in process:
/// the same steps against a local site serving the same page, the indexer's
/// options changed as Prowlarr's were (the way the API's change does it: a new indexer taking
/// over the old one's back-off).
#[cfg(test)]
pub(crate) mod replay {
    use std::collections::BTreeSet;
    use std::sync::{Arc, Mutex};

    use dredgr_server::api::{self, Snapshot, State};
    use dredgr_server::config::{IndexerConfig, TorznabConfig};
    use dredgr_server::indexer::Indexer;
    use http_body_util::BodyExt as _;
    use serde_json::Value;

    use super::{CAPS, TORRENT, item_links, site_page};
    use crate::compare::feed_items;
    use crate::compare_newznab::page;
    use crate::rig;

    fn golden() -> Value {
        let version = rig::pin("PROWLARR_VERSION");
        let path = rig::root().join(format!("verify/golden/prowlarr-{version}/options/feed.json"));
        serde_json::from_str(
            &std::fs::read_to_string(&path)
                .unwrap_or_else(|_| panic!("{} is missing: run `cargo xt compare options`", path.display())),
        )
        .expect("json")
    }

    pub(crate) fn limits() -> dredgr_server::transport::Limits {
        dredgr_server::transport::Limits { spacing: std::time::Duration::from_millis(20), ..Default::default() }
    }

    pub(crate) struct Got {
        pub status: u16,
        pub content_type: Option<String>,
        pub location: Option<String>,
        pub retry_after: Option<String>,
        pub body: String,
    }

    pub(crate) async fn ask(state: &Arc<State>, uri: &str) -> Got {
        let req = hyper::Request::builder()
            .uri(uri)
            .header("host", "localhost:9696")
            .body(http_body_util::Empty::<hyper::body::Bytes>::new())
            .expect("request");
        let answer = api::handle(Arc::clone(state), req).await;
        let header = |name: hyper::header::HeaderName| {
            answer.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string)
        };
        let (content_type, location, retry_after) =
            (header(hyper::header::CONTENT_TYPE), header(hyper::header::LOCATION), header(hyper::header::RETRY_AFTER));
        let status = answer.status().as_u16();
        let body =
            String::from_utf8(answer.into_body().collect().await.expect("body").to_bytes().to_vec()).expect("UTF-8");
        Got { status, content_type, location, retry_after, body }
    }

    /// The site: caps, the torrent files, and the page (or a 500 while failing) for the rest.
    /// `answered` runs before each answer is written (the limits' replay steps dredgr's clock
    /// there to when Prowlarr's request ended).
    #[derive(Default)]
    pub(crate) struct Site {
        pub base: Mutex<String>,
        pub failing: Mutex<bool>,
        pub asked: Mutex<Vec<String>>,
        #[allow(clippy::type_complexity, reason = "a boxed callback, named nowhere else")]
        pub answered: Mutex<Option<Box<dyn Fn() + Send>>>,
    }

    pub(crate) async fn serve(site: Arc<Site>) -> std::net::SocketAddr {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            loop {
                let (mut s, _) = listener.accept().await.expect("accept");
                let site = Arc::clone(&site);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        while let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let target =
                                String::from_utf8_lossy(&buf[..end]).split(' ').nth(1).unwrap_or("").to_string();
                            buf.drain(..end + 4);
                            site.asked.lock().unwrap().push(target.clone());
                            let failing = *site.failing.lock().unwrap();
                            let (status, body) = if target.ends_with("api?t=caps") {
                                (200, page(CAPS))
                            } else if target.contains("/dl/") && target.ends_with(".torrent") {
                                (200, TORRENT.to_string())
                            } else if failing {
                                (500, "broken".to_string())
                            } else {
                                (200, site_page(&site.base.lock().unwrap()))
                            };
                            if let Some(f) = site.answered.lock().unwrap().as_ref() {
                                f();
                            }
                            let answer = format!("HTTP/1.1 {status} X\r\ncontent-length: {}\r\n\r\n{body}", body.len());
                            if s.write_all(answer.as_bytes()).await.is_err() {
                                return;
                            }
                        }
                        match s.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                });
            }
        });
        addr
    }

    /// The site's requests since the last look, without its caps (Prowlarr fetches them again on
    /// each save and now and then; dredgr when an indexer changes: both when needed).
    pub(crate) fn asked(site: &Site) -> Vec<String> {
        site.asked.lock().unwrap().drain(..).filter(|t| !t.ends_with("api?t=caps")).collect()
    }

    /// The same request as Prowlarr's, the path made the site's (Prowlarr's mock site is
    /// `/site/tzopt`, so is this one).
    pub(crate) fn theirs(v: &Value) -> Vec<String> {
        v.as_array()
            .expect("upstream")
            .iter()
            .filter_map(|u| u["uri"].as_str())
            .filter(|u| !u.ends_with("api?t=caps"))
            .map(str::to_string)
            .collect()
    }

    /// What dredgr does on purpose otherwise than Prowlarr here, in `verify/EXPLAINED.toml`: a
    /// release without a guid keeps its download link as the guid (Prowlarr: a random one).
    const DIFFERENT: &[&str] = &[
        "search, prefer magnet off: item 4 guid: prowlarr random | dredgr its download link",
        "search, prefer magnet on: item 4 guid: prowlarr random | dredgr its download link",
        "tvsearch, prefer magnet on: item 4 guid: prowlarr random | dredgr its download link",
    ];

    /// The dredgr check a message of Prowlarr's health list is.
    fn check_of(message: &str) -> &'static str {
        if message.starts_with("No indexers enabled") {
            "noIndexersEnabled"
        } else if message == "All indexers are unavailable due to failures" {
            "indexersFailing"
        } else {
            "other"
        }
    }

    /// Each step as Prowlarr answered it: the feed's status and items (guid and title), where each
    /// release's link leads (the site's file, or a redirect to which magnet), the switched-off
    /// indexer's answer to every request and grab without asking the site, the back-off kept
    /// through switching off and on, and the health checks.
    #[tokio::test]
    async fn options_in_the_feed_as_prowlarr() {
        let g = golden();
        let site = Arc::new(Site::default());
        let addr = serve(Arc::clone(&site)).await;
        let base = format!("http://{addr}/site/tzopt/");
        *site.base.lock().unwrap() = base.clone();
        let generic = TorznabConfig { api_path: "/api".into(), api_key: None, additional_parameters: None };
        let mut cfg = IndexerConfig {
            id: 1,
            name: "tzopt".into(),
            definition: None,
            torznab: Some(generic),
            native: None,
            newznab: None,
            base_url: format!("http://{addr}/site/tzopt"),
            settings: Vec::new(),
            request_timeout_s: None,
            tags: Vec::new(),
            sync_profile: 1,
            options: Default::default(),
            source: Default::default(),
        };
        let s = Arc::new(State {
            api_key: "k".into(),
            url_base: String::new(),
            deadline: std::time::Duration::from_secs(20).into(),
            config: dredgr_server::store::Current::new(Snapshot {
                indexers: [(1, Arc::new(Indexer::with_limits(cfg.clone(), limits())))].into_iter().collect(),
            }),
            hosts: Default::default(),
            zone: dredgr_server::tz::LocalZone::utc(),
            links: dredgr_server::links::LinkKey::from_bytes([7; dredgr_server::links::KEY_LEN]),
            system: Default::default(),
        });
        // As the API's change does (`native::indexers::build`).
        let change = |cfg: &IndexerConfig| {
            let old = s.indexer(1).expect("indexer");
            let ix = Arc::new(Indexer::with_limits(cfg.clone(), limits()).continuing(&old));
            s.config.replace(Snapshot { indexers: [(1, ix)].into_iter().collect() });
        };
        let mut found = BTreeSet::new();
        let mut first_links: Vec<Option<String>> = Vec::new();
        let mut steps = 0;
        for step in g["steps"].as_array().expect("steps") {
            let label = step["step"].as_str().expect("step");
            steps += 1;
            asked(&site);
            match label {
                "site up" | "site up again" | "site failing" => *site.failing.lock().unwrap() = label == "site failing",
                "add" => {}
                "prefer magnet on"
                | "enabled, prefer magnet off"
                | "disabled"
                | "disabled while failing"
                | "enabled again" => {
                    match label {
                        "prefer magnet on" => cfg.options.prefer_magnet_url = true,
                        "enabled, prefer magnet off" => {
                            (cfg.options.enable, cfg.options.prefer_magnet_url) = (true, false)
                        }
                        "enabled again" => cfg.options.enable = true,
                        _ => cfg.options.enable = false,
                    }
                    change(&cfg);
                }
                l if l.starts_with("health") => {
                    let got = ask(&s, "/dredgr/v1/health/checks?apikey=k").await;
                    assert_eq!(got.status, 200, "{label}: {}", got.body);
                    let ours: Vec<String> = serde_json::from_str::<Value>(&got.body)
                        .expect("json")
                        .as_array()
                        .expect("array")
                        .iter()
                        .map(|i| i["check"].as_str().expect("check").to_string())
                        .collect();
                    let their: Vec<&str> = step["health"]
                        .as_array()
                        .expect("health")
                        .iter()
                        .map(|h| h["message"].as_str().expect("message"))
                        .collect();
                    let their_checks: Vec<&str> = their.iter().map(|m| check_of(m)).collect();
                    if their_checks != ours {
                        found.insert(format!("{label}: prowlarr {their:?} | dredgr {ours:?}"));
                    }
                }
                "grabs of earlier links, disabled" => {
                    for (n, (theirs_grab, link)) in
                        step["grabs"].as_array().expect("grabs").iter().zip(first_links.iter().flatten()).enumerate()
                    {
                        let got = ask(&s, link.strip_prefix("http://localhost:9696").expect("dredgr's link")).await;
                        assert_eq!(
                            got.status as u64,
                            theirs_grab["status"].as_u64().expect("status"),
                            "{label} {n}: {}",
                            got.body
                        );
                        assert_eq!(got.body, theirs_grab["body"].as_str().expect("body"), "{label} {n}");
                        assert_eq!(asked(&site), Vec::<String>::new(), "{label} {n}: the site is not asked");
                    }
                }
                _ => {
                    let path = step["path"].as_str().expect("path");
                    let answer = &step["answer"];
                    let got = ask(&s, &format!("{path}&apikey=k")).await;
                    let status = answer["status"].as_u64().expect("status") as u16;
                    assert_eq!(got.status, status, "{label}: {}", got.body);
                    let ours_asked = asked(&site);
                    let their_asked = theirs(&answer["upstream"]);
                    if ours_asked != their_asked {
                        found.insert(format!("{label}: requests: prowlarr {their_asked:?} | dredgr {ours_asked:?}"));
                    }
                    match status {
                        // The switched-off answer: Prowlarr's document, as a feed.
                        410 => {
                            assert_eq!(got.body, answer["body"].as_str().expect("body"), "{label}");
                            assert_eq!(got.content_type.as_deref(), Some("application/rss+xml"), "{label}");
                        }
                        // The back-off's answer (its text is checked by the ladder's replay).
                        429 => assert!(
                            got.body.contains("<error code=\"429\" description=\"Indexer is disabled till "),
                            "{label}: {}",
                            got.body
                        ),
                        _ => {}
                    }
                    let Some(items) = answer["feed_items"].as_array() else { continue };
                    let ours = feed_items(&got.body);
                    assert_eq!(ours.len(), items.len(), "{label}: items");
                    let links = item_links(&got.body);
                    if label == "search, prefer magnet off" {
                        first_links = links.clone();
                    }
                    for (n, (theirs_item, ours_item)) in items.iter().zip(&ours).enumerate() {
                        assert_eq!(
                            ours_item["title"],
                            theirs_item["title"].as_str().expect("title"),
                            "{label}: item {n}"
                        );
                        let their_guid = theirs_item["guid"]
                            .as_str()
                            .expect("guid")
                            .replace("http://127.0.7.1:18100/site/tzopt/", &base);
                        if ours_item["guid"] != their_guid {
                            // A random guid (a UUID) against the link.
                            assert!(
                                their_guid.len() == 36 && their_guid.matches('-').count() == 4,
                                "{label}: item {n}: guid {their_guid} | {}",
                                ours_item["guid"]
                            );
                            found.insert(format!("{label}: item {n} guid: prowlarr random | dredgr its download link"));
                        }
                    }
                    // Where each link leads: the redirect's magnet, or the site's file fetched.
                    let Some(grabs) = answer["grabs"].as_array() else { continue };
                    for (n, (theirs_grab, link)) in grabs.iter().zip(&links).enumerate() {
                        let link = link.as_deref().expect("a link");
                        let got = ask(&s, link.strip_prefix("http://localhost:9696").expect("dredgr's link")).await;
                        let fetched = asked(&site);
                        let their_status = theirs_grab["status"].as_u64().expect("status") as u16;
                        assert_eq!(got.status, their_status, "{label}: grab {n}: {}", got.body);
                        assert_eq!(got.location.as_deref(), theirs_grab["location"].as_str(), "{label}: grab {n}");
                        assert_eq!(fetched, theirs(&theirs_grab["upstream"]), "{label}: grab {n}: the site's requests");
                        if their_status == 200 {
                            assert_eq!(got.body, TORRENT, "{label}: grab {n}");
                            assert_eq!(
                                got.content_type.as_deref(),
                                theirs_grab["content_type"].as_str(),
                                "{label}: grab {n}"
                            );
                        }
                    }
                }
            }
        }
        assert_eq!(steps, 24, "recorded steps");
        let expected: BTreeSet<String> = DIFFERENT.iter().map(|d| d.to_string()).collect();
        assert_eq!(found, expected, "differences other than the declared ones");
    }
}
