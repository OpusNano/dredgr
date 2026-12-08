//! `cargo xtask compare test`: the pinned Prowlarr's indexer test action on a Generic Torznab
//! indexer, and the feed it answers for indexer id 0, recorded as golden data for dredgr's own.
//! The test action on definition indexers, where sessions and logins matter, is in
//! `cargo xtask login test-`.
//!
//! Written to `verify/golden/<prowlarr>/test/`: `id0.json` (each request to `/0/api` and what
//! Prowlarr answered, and what it sent upstream meanwhile: nothing is expected) and
//! `torznab.json` (a Generic Torznab indexer added, tested, searched, failing, tested again:
//! for each step Prowlarr's answer and the requests the site got). Nothing leaves loopback; the
//! run happens inside the rig namespace.

use std::time::Duration;

use serde_json::{Value, json};

use crate::compare::{api, encode, feed_items, kept_headers, mock, scrub_key};
use crate::compare_newznab::{RSS, answer, fixed_mock, page};
use crate::http;
use crate::rig;

/// Long enough for Prowlarr's per-host spacing (2 s) and for requests it sends after answering.
const SETTLE: Duration = Duration::from_millis(2300);

const SITE: &str = "tztest";

/// Requests to indexer id 0, as an app testing Prowlarr's connection might send them: (label,
/// path and query, with the API key).
const ID0: &[(&str, &str, bool)] = &[
    ("caps", "/0/api?t=caps", true),
    ("caps-nokey", "/0/api?t=caps", false),
    ("search", "/0/api?t=search", true),
    ("search-q", "/0/api?t=search&q=test", true),
    ("search-paged", "/0/api?t=search&offset=100&limit=100", true),
    ("tvsearch", "/0/api?t=tvsearch&q=x&season=1&ep=2", true),
    ("movie", "/0/api?t=movie&imdbid=tt0111161", true),
    ("music", "/0/api?t=music&q=x", true),
    ("book", "/0/api?t=book&q=x", true),
    ("unknown-t", "/0/api?t=nothing", true),
    ("no-t", "/0/api", true),
    ("search-nokey", "/0/api?t=search", false),
    ("newznab-caps", "/api/v1/indexer/0/newznab?t=caps", true),
    ("newznab-search", "/api/v1/indexer/0/newznab?t=search", true),
    ("missing-id-caps", "/987/api?t=caps", true),
    ("missing-id-search", "/987/api?t=search", true),
];

enum Step {
    Add,
    Test,
    Search(&'static str),
    /// Replace the mock site with this configuration.
    Site(Value),
}

fn with_key(path: &str, key: &str) -> String {
    let sep = if path.contains('?') { '&' } else { '?' };
    format!("{path}{sep}apikey={key}")
}

/// The site's requests in the mock's log: method, URI, status.
fn upstream(site: &str) -> Vec<Value> {
    let log = mock("GET", "/__mock/log", None).json().as_array().cloned().unwrap_or_default();
    log.into_iter()
        .filter(|e| e["site"] == site)
        .map(|e| json!({"method": e["method"], "uri": e["uri"], "status": e["status"]}))
        .collect()
}

fn short(s: &str) -> String {
    s.chars().take(1500).collect()
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/test"));
    std::fs::create_dir_all(&dir).expect("golden dir");

    let caps = "tzcaps-all.xml";
    let ok_site = fixed_mock(caps, None, &answer(200, RSS, &page("tz-small.xml")));
    let failing_site = fixed_mock(caps, None, &answer(500, "text/plain", "broken"));
    let empty_site = fixed_mock(caps, None, &answer(200, RSS, &page("tz-emptychannel.xml")));
    let r = mock("PUT", &format!("/__mock/sites/{SITE}"), Some(&ok_site.to_string()));
    assert_eq!(r.status, 200, "mock rejected the site: {}", r.body);

    let data = rig::run_dir().join("prowlarr-test");
    let _ = std::fs::remove_dir_all(&data);
    let prowlarr = rig::start_prowlarr_at(&data);
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let key = prowlarr.key.clone();

    let id0 = |when: &str| -> Vec<Value> {
        mock("DELETE", "/__mock/log", None);
        let mut out = Vec::new();
        for (label, path, keyed) in ID0 {
            let url = rig::prowlarr_url(&if *keyed { with_key(path, &key) } else { path.to_string() });
            let r = http::get(&url, 60).unwrap_or_else(|e| panic!("{path}: {e}"));
            let items = feed_items(&r.body);
            println!("id 0 ({when}) {label}: {} {} items", r.status, items.len());
            out.push(json!({"label": label, "path": path, "apikey": keyed, "status": r.status, "headers": kept_headers(&r), "items": items.len(), "body": scrub_key(&r.body, &key)}));
        }
        if let Some(search) = out.iter().find(|v| v["label"] == "search").cloned() {
            let body = search["body"].as_str().unwrap_or("").replace("{APIKEY}", &key);
            for link in body
                .split("<enclosure url=\"")
                .skip(1)
                .filter_map(|s| s.split('"').next())
                .map(|l| l.replace("&amp;", "&"))
                .take(1)
            {
                // A link off this machine (Prowlarr's test release points at its own site) is not
                // followed.
                if !link.starts_with(&rig::prowlarr_url("")) {
                    out.push(json!({"label": "grab", "path": link, "apikey": false, "status": 0, "headers": [], "items": 0, "body": "not followed: not dredgr's or Prowlarr's address"}));
                    continue;
                }
                let r = http::get(&link, 60).unwrap_or_else(|e| panic!("{link}: {e}"));
                println!("id 0 ({when}) grab: {}", r.status);
                out.push(json!({"label": "grab", "path": scrub_key(&link, &key).replace(&rig::prowlarr_url(""), ""), "apikey": true, "status": r.status, "headers": kept_headers(&r), "items": 0, "body": short(&scrub_key(&r.body, &key))}));
            }
        }
        std::thread::sleep(Duration::from_millis(300));
        let up = mock("GET", "/__mock/log", None).json().as_array().map_or(0, Vec::len);
        out.push(json!({"label": "upstream requests meanwhile", "count": up}));
        out
    };
    let id0_empty = id0("no indexers");

    let schema = api(&key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    let url = format!("http://127.0.7.1:{}/site/{SITE}", rig::MOCK_PORT);
    let mut item = crate::compare_newznab::generic_item(&schema, "Torznab", SITE, &url, None, None);
    let mut id: u64 = 0;
    let steps = vec![
        Step::Add,
        Step::Test,
        Step::Search(""),
        Step::Site(failing_site.clone()),
        Step::Search("fails"),
        Step::Search("held"),
        Step::Test,
        Step::Site(ok_site.clone()),
        Step::Search("still held"),
        Step::Test,
        Step::Search("after test"),
        Step::Site(empty_site),
        Step::Test,
        Step::Search("after empty test"),
        Step::Site(ok_site),
    ];
    let mut out = Vec::new();
    for step in &steps {
        mock("DELETE", "/__mock/log", None);
        let (label, answer) = match step {
            Step::Add => {
                let r = api(&key, "POST", "/api/v1/indexer", Some(&item.to_string()));
                assert_eq!(r.status, 201, "adding the indexer failed: {} {:.600}", r.status, r.body);
                item = r.json();
                id = item["id"].as_u64().expect("id");
                ("add".to_string(), json!({"status": r.status}))
            }
            Step::Test => {
                let r = api(&key, "POST", "/api/v1/indexer/test", Some(&item.to_string()));
                ("test".to_string(), json!({"status": r.status, "body": short(&r.body)}))
            }
            Step::Search(q) => {
                let mut params = vec![("t", "search")];
                if !q.is_empty() {
                    params.push(("q", q));
                }
                let r = http::get(&rig::prowlarr_url(&format!("/{id}/api?{}&apikey={key}", encode(&params))), 120)
                    .expect("feed");
                let items = if r.status == 200 { feed_items(&r.body).len() } else { 0 };
                let error = if r.status != 200 || r.body.contains("<error") { short(&r.body) } else { String::new() };
                (format!("search {q:?}"), json!({"status": r.status, "items": items, "error": error}))
            }
            Step::Site(cfg) => {
                let r = mock("PUT", &format!("/__mock/sites/{SITE}"), Some(&cfg.to_string()));
                assert_eq!(r.status, 200, "mock rejected the site change: {}", r.body);
                ("site change".to_string(), json!({}))
            }
        };
        std::thread::sleep(SETTLE);
        let up = upstream(SITE);
        println!("--- {label}: {answer}");
        for e in &up {
            println!(
                "    {} {} -> {}",
                e["method"].as_str().unwrap_or(""),
                e["uri"].as_str().unwrap_or(""),
                e["status"]
            );
        }
        out.push(json!({"step": label, "answer": answer, "upstream": up}));
    }
    let id0_one = id0("one indexer");

    let write = |name: &str, doc: &Value| {
        std::fs::write(dir.join(name), serde_json::to_string_pretty(doc).expect("json") + "\n").expect("write golden")
    };
    write("id0.json", &json!({"prowlarr": version, "no_indexers": id0_empty, "one_indexer": id0_one}));
    write("torznab.json", &json!({"prowlarr": version, "site": SITE, "url": url, "caps_page": caps, "steps": out}));
    println!("\nProwlarr's answers are in {}", dir.display());
    true
}

/// Replays of `verify/golden/<prowlarr>/test/` through dredgr's server, in process. The test
/// action on definition indexers is replayed by `login`'s replay (its requests, through the
/// engine), the back-off around it here and in `dredgr-server`'s own tests.
#[cfg(test)]
mod replay {
    use std::collections::BTreeSet;
    use std::sync::{Arc, Mutex};

    use dredgr_server::api::{self, Snapshot, State};
    use dredgr_server::config::IndexerConfig;
    use dredgr_server::indexer::Indexer;
    use http_body_util::BodyExt as _;
    use serde_json::Value;

    use crate::rig;

    fn golden(name: &str) -> Value {
        let version = rig::pin("PROWLARR_VERSION");
        let path = rig::root().join(format!("verify/golden/prowlarr-{version}/test/{name}"));
        serde_json::from_str(
            &std::fs::read_to_string(&path)
                .unwrap_or_else(|_| panic!("{} is missing: run `cargo xtask compare test`", path.display())),
        )
        .expect("json")
    }

    fn state(indexers: Vec<IndexerConfig>) -> Arc<State> {
        let limits =
            dredgr_server::transport::Limits { spacing: std::time::Duration::from_millis(20), ..Default::default() };
        Arc::new(State {
            api_key: "k".into(),
            url_base: String::new(),
            deadline: std::time::Duration::from_secs(20).into(),
            config: dredgr_server::store::Current::new(Snapshot {
                indexers: indexers.into_iter().map(|c| (c.id, Arc::new(Indexer::with_limits(c, limits)))).collect(),
            }),
            hosts: Default::default(),
            zone: dredgr_server::tz::LocalZone::utc(),
            links: dredgr_server::links::LinkKey::from_bytes([7; dredgr_server::links::KEY_LEN]),
            system: Default::default(),
        })
    }

    /// A dredgr with a store and no indexer, its requests 20 ms apart: indexers are added
    /// through the API, tested before they are saved.
    async fn stored_state(tag: &str) -> (Arc<State>, dredgr_server::store::Store, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("dredgr-compare-test-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = dredgr_server::store::Store::open(&dir).expect("store");
        let system = dredgr_server::api::System {
            store: Some(store.clone()),
            saver: Some(dredgr_server::store::Saver::new(store.clone())),
            data_dir: dir.clone(),
            limits: dredgr_server::transport::Limits {
                spacing: std::time::Duration::from_millis(20),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut state = Arc::try_unwrap(state(Vec::new())).ok().expect("unshared");
        state.system = system;
        (Arc::new(state), store, dir)
    }

    struct Got {
        status: u16,
        content_type: Option<String>,
        body: String,
    }

    async fn ask(state: &Arc<State>, method: &str, uri: &str) -> Got {
        ask_with(state, method, uri, None).await
    }

    /// [`ask`] with a JSON body.
    async fn ask_with(state: &Arc<State>, method: &str, uri: &str, json: Option<&Value>) -> Got {
        let mut req = hyper::Request::builder().method(method).uri(uri).header("host", "localhost:9696");
        if json.is_some() {
            req = req.header("content-type", "application/json");
        }
        let req = req
            .body(http_body_util::Full::new(hyper::body::Bytes::from(json.map(Value::to_string).unwrap_or_default())))
            .expect("request");
        let answer = api::handle(Arc::clone(state), req).await;
        let status = answer.status().as_u16();
        let content_type = answer.headers().get("content-type").and_then(|v| v.to_str().ok()).map(str::to_string);
        let body =
            String::from_utf8(answer.into_body().collect().await.expect("body").to_bytes().to_vec()).expect("UTF-8");
        Got { status, content_type, body }
    }

    /// A feed or caps with the server's name and the release dates made comparable.
    fn normalized(body: &str) -> String {
        let body = body
            .replace("<server title=\"Prowlarr\" />", "<server title=\"dredgr\" />")
            .replace("<title>Prowlarr</title>", "<title>dredgr</title>");
        match (body.find("<pubDate>"), body.find("</pubDate>")) {
            (Some(a), Some(b)) => format!("{}<pubDate>DATE{}", &body[..a], &body[b..]),
            _ => body,
        }
    }

    /// Indexer id 0 answers every recorded request as Prowlarr did: the same status, and for a
    /// 200 the same document (the server's name aside, a declared difference) and type; the
    /// release is dated now. Whether indexers exist changes nothing (recorded both ways).
    #[tokio::test]
    async fn indexer_id_0_answers_as_prowlarr() {
        let g = golden("id0.json");
        let (indexers, empty) =
            (g["one_indexer"].as_array().expect("one_indexer"), g["no_indexers"].as_array().expect("no_indexers"));
        let s = state(Vec::new());
        let mut checked = 0;
        for recorded in indexers.iter().chain(empty) {
            let Some(path) = recorded["path"].as_str().filter(|p| p.starts_with('/')) else { continue };
            let uri = if recorded["apikey"] == true {
                format!("{path}{}apikey=k", if path.contains('?') { '&' } else { '?' })
            } else {
                path.to_string()
            };
            let got = ask(&s, "GET", &uri).await;
            let status = recorded["status"].as_u64().expect("status") as u16;
            assert_eq!(got.status, status, "{uri}: {}", got.body);
            if status == 200 {
                assert_eq!(normalized(&got.body), normalized(recorded["body"].as_str().expect("body")), "{uri}");
                assert_eq!(got.content_type.as_deref(), Some("application/rss+xml"), "{uri}");
                if got.body.contains("<pubDate>") {
                    let date = &got.body
                        [got.body.find("<pubDate>").expect("date") + 9..got.body.find("</pubDate>").expect("date")];
                    assert_eq!(
                        date,
                        dredgr_server::torznab::pub_date(
                            dredgr_engine::date::Timestamp(dredgr_server::indexer::unix_now()),
                            &s.zone
                        ),
                        "{uri}: dated now"
                    );
                }
            }
            checked += 1;
        }
        assert_eq!(checked, 32, "recorded requests");
        assert_eq!(indexers.last().expect("last")["count"], 0, "Prowlarr asked no site for id 0");
    }

    /// A local Generic Torznab site: caps from `rig/pages/<caps_page>`, every other request the
    /// answer `mode` names (`ok`: `tz-small.xml`, `failing`: 500, `empty`: an empty channel).
    #[derive(Default)]
    struct Site {
        caps: String,
        mode: Mutex<&'static str>,
        asked: Mutex<Vec<String>>,
    }

    async fn serve(site: Arc<Site>) -> std::net::SocketAddr {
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
                            let mode = *site.mode.lock().unwrap();
                            site.asked.lock().unwrap().push(target.clone());
                            let (status, body) = match (target.contains("t=caps"), mode) {
                                (true, _) => (200, site.caps.clone()),
                                (false, "failing") => (500, "broken".to_string()),
                                (false, "empty") => (200, crate::compare_newznab::page("tz-emptychannel.xml")),
                                (false, _) => (200, crate::compare_newznab::page("tz-small.xml")),
                            };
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

    /// What dredgr does on purpose otherwise than Prowlarr in `torznab.json`, each in
    /// `verify/EXPLAINED.toml`: a test fetches the site's caps again first (Prowlarr's test of a
    /// saved indexer does not; its add-time test does), and a test the site answers with no
    /// releases does not back the indexer off.
    const DIFFERENT: &[&str] = &[
        "step 1 (test): caps fetched: prowlarr 0 | dredgr 1",
        "step 6 (test): caps fetched: prowlarr 0 | dredgr 1",
        "step 9 (test): caps fetched: prowlarr 0 | dredgr 1",
        "step 12 (test): caps fetched: prowlarr 0 | dredgr 1",
        "step 13 (search \"after empty test\"): status: prowlarr 429 | dredgr 200",
        "step 13 (search \"after empty test\"): requests: prowlarr [] | dredgr [\"/site/tztest/api?t=search&extended=1&q=after+empty+test\"]",
    ];

    /// The Generic Torznab indexer's steps as Prowlarr met them, through dredgr's feed and its
    /// test action: the requests the site got (caps apart), each search's status, each test's
    /// verdict and reason, and the back-off between them (a test sent while the indexer is in
    /// back-off, a working test ending it, a failing one starting it).
    #[tokio::test]
    async fn generic_test_action_as_prowlarr() {
        let g = golden("torznab.json");
        let site = Arc::new(Site {
            caps: crate::compare_newznab::page(g["caps_page"].as_str().expect("caps_page")),
            mode: Mutex::new("ok"),
            ..Site::default()
        });
        let addr = serve(Arc::clone(&site)).await;
        let (s, store, dir) = stored_state("generic").await;
        let mut modes = ["failing", "ok", "empty", "ok"].into_iter();
        let mut found = BTreeSet::new();
        for (n, step) in g["steps"].as_array().expect("steps").iter().enumerate() {
            let what = step["step"].as_str().expect("step");
            let label = format!("step {n} ({what})");
            let answer = &step["answer"];
            let theirs: Vec<&str> =
                step["upstream"].as_array().expect("upstream").iter().filter_map(|u| u["uri"].as_str()).collect();
            site.asked.lock().unwrap().clear();
            match what {
                // Tested before it is saved, as Prowlarr's add.
                "add" => {
                    let body = serde_json::json!({ "name": "tztest", "kind": "torznab", "baseUrl": format!("http://{addr}/site/tztest") });
                    let got = ask_with(&s, "POST", "/dredgr/v1/indexers?apikey=k", Some(&body)).await;
                    let ours: Value = serde_json::from_str(&got.body).expect("json");
                    if got.status != answer["status"] || ours["id"] != 1 {
                        found.insert(format!(
                            "{label}: prowlarr {} | dredgr {} {}",
                            answer["status"], got.status, got.body
                        ));
                    }
                }
                "site change" => {
                    *site.mode.lock().unwrap() = modes.next().expect("a mode for each site change");
                    continue;
                }
                "test" => {
                    let got = ask(&s, "POST", "/dredgr/v1/indexers/1/test?apikey=k").await;
                    assert_eq!(got.status, 200, "{label}: {}", got.body);
                    let ours: Value = serde_json::from_str(&got.body).expect("json");
                    let their_ok = answer["status"] == 200;
                    if ours["ok"] != their_ok {
                        found.insert(format!("{label}: works: prowlarr {their_ok} | dredgr {}", ours["ok"]));
                    }
                    let their_reason = answer["body"].as_str().unwrap_or("");
                    let ours_reason = ours["reason"].as_str().unwrap_or("");
                    let agree = match () {
                        _ if their_ok => ours_reason.is_empty(),
                        _ if their_reason.contains("no results were returned") => ours_reason.contains("no releases"),
                        _ => their_reason.contains("[500:InternalServerError]") && ours_reason.contains("500"),
                    };
                    if !agree {
                        found.insert(format!("{label}: reason: prowlarr {their_reason:?} | dredgr {ours_reason:?}"));
                    }
                }
                w if w.starts_with("search ") => {
                    let q: String = serde_json::from_str(&w["search ".len()..]).expect("query");
                    let uri = if q.is_empty() {
                        "/1/api?t=search&apikey=k".to_string()
                    } else {
                        format!("/1/api?t=search&q={}&apikey=k", q.replace(' ', "+"))
                    };
                    let got = ask(&s, "GET", &uri).await;
                    let status = answer["status"].as_u64().expect("status") as u16;
                    if got.status != status {
                        found.insert(format!("{label}: status: prowlarr {status} | dredgr {}", got.status));
                    } else if status == 200
                        && crate::compare::feed_items(&got.body).len() as u64
                            != answer["items"].as_u64().expect("items")
                    {
                        found.insert(format!(
                            "{label}: items: prowlarr {} | dredgr {}",
                            answer["items"],
                            crate::compare::feed_items(&got.body).len()
                        ));
                    }
                }
                other => panic!("{label}: unknown step {other}"),
            }
            let asked = site.asked.lock().unwrap().clone();
            let (caps, ours): (Vec<&String>, Vec<&String>) = asked.iter().partition(|t| t.contains("t=caps"));
            let their_caps = theirs.iter().filter(|t| t.contains("t=caps")).count();
            let theirs: Vec<&str> = theirs.into_iter().filter(|t| !t.contains("t=caps")).collect();
            if theirs != ours {
                found.insert(format!("{label}: requests: prowlarr {theirs:?} | dredgr {ours:?}"));
            }
            // Prowlarr's searches fetch its caps again now and then (its cache); dredgr keeps them,
            // so only an add's and a test's are compared.
            if (what == "test" || what == "add") && caps.len() != their_caps {
                found.insert(format!("{label}: caps fetched: prowlarr {their_caps} | dredgr {}", caps.len()));
            }
        }
        store.close().await;
        let _ = std::fs::remove_dir_all(&dir);
        let expected: BTreeSet<String> = DIFFERENT.iter().map(|d| d.to_string()).collect();
        assert_eq!(found, expected, "differences other than the declared ones");
    }
}
