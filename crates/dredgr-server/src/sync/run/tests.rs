//! The executor against a mock app that keeps indexer entries as Sonarr 4 does (recorded,
//! D-174): ids from 1, the key shown masked, `201` for an add and `202` for a change, a `400`
//! with the app's validation failures when its own test of an entry fails, unless
//! `forceSave=true`, and its version in every answer's `X-Application-Version`.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::*;
use crate::api::{Snapshot, System};
use crate::config::{IndexerConfig, TorznabConfig};
use crate::store::{Current, Store};

const APP_KEY: &str = "app-k3y";

/// What the mock app holds and was asked.
#[derive(Default)]
struct Mock {
    entries: BTreeMap<u64, Value>,
    next: u64,
    /// Method, path (query included) and body of each request, in order.
    log: Vec<(String, String, Value)>,
    version: Option<String>,
    /// Base URLs whose entries the app's own test refuses.
    failing: Vec<String>,
    /// The caps a site path (`/tv/`) answers, for the Generic indexers.
    caps: HashMap<String, String>,
    /// Whether the test of the test entry fails.
    test_fails: bool,
}

type Shared = Arc<Mutex<Mock>>;

fn sonarr_schema() -> Value {
    let field = |name: &str, value: Value| json!({ "name": name, "value": value, "label": name });
    let common = |protocol: &str, implementation: &str, extra: Vec<Value>| {
        let mut fields = vec![
            field("baseUrl", json!("")),
            field("apiPath", json!("/api")),
            field("apiKey", Value::Null),
            field("categories", json!([5030, 5040])),
            field("animeCategories", json!([])),
            field("animeStandardFormatSearch", json!(false)),
            field("additionalParameters", Value::Null),
            field("multiLanguages", json!([])),
            field("failDownloads", json!([])),
        ];
        fields.extend(extra);
        json!({
            "configContract": format!("{implementation}Settings"), "downloadClientId": 0, "enableAutomaticSearch": true,
            "enableInteractiveSearch": true, "enableRss": true, "fields": fields, "id": 0, "implementation": implementation,
            "implementationName": implementation, "infoLink": "https://wiki.servarr.com/sonarr/supported", "name": "",
            "presets": [], "priority": 25, "protocol": protocol, "seasonSearchMaximumSingleEpisodeAge": 0,
            "supportsRss": true, "supportsSearch": true, "tags": []
        })
    };
    json!([
        common("usenet", "Newznab", vec![]),
        common("torrent", "Torznab", vec![
            field("minimumSeeders", json!(1)),
            field("seedCriteria.seedRatio", Value::Null),
            field("seedCriteria.seedTime", Value::Null),
            field("seedCriteria.seasonPackSeedTime", Value::Null),
            field("rejectBlocklistedTorrentHashesWhileGrabbing", json!(false)),
        ]),
    ])
}

fn masked(e: &Value) -> Value {
    let mut e = e.clone();
    for f in e["fields"].as_array_mut().expect("fields") {
        if f["name"] == "apiKey" {
            f["value"] = json!("********");
        }
    }
    e
}

/// The mock's answer to one request.
fn answer(m: &mut Mock, method: &str, target: &str, key: Option<&str>, body: &Value) -> (u16, Value) {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if let Some(site) = path.strip_suffix("api")
        && query.starts_with("t=caps")
    {
        return match m.caps.get(site) {
            Some(caps) => (200, Value::String(caps.clone())),
            None => (404, Value::Null),
        };
    }
    m.log.push((method.into(), target.into(), body.clone()));
    if key != Some(APP_KEY) {
        return (401, Value::Null);
    }
    let forced = query.contains("forceSave=true");
    let refused = |m: &Mock, e: &Value| !forced && m.failing.iter().any(|u| crate::sync::field(e, "baseUrl").and_then(Value::as_str) == Some(u));
    let failure = json!([{ "propertyName": "", "errorMessage": "Query successful, but no results in the configured categories were returned from your indexer.", "isWarning": false }]);
    let id = path.strip_prefix("/api/v3/indexer/").and_then(|i| i.parse::<u64>().ok());
    match (method, path, id) {
        ("GET", "/api/v3/indexer/schema", _) => (200, sonarr_schema()),
        ("GET", "/api/v3/indexer", _) => (200, Value::Array(m.entries.values().map(masked).collect())),
        ("POST", "/api/v3/indexer/test", _) => {
            if m.test_fails {
                (400, failure)
            } else {
                (200, Value::Null)
            }
        }
        ("POST", "/api/v3/indexer", _) => {
            if refused(m, body) {
                return (400, failure);
            }
            m.next += 1;
            let mut e = body.clone();
            e["id"] = json!(m.next);
            m.entries.insert(m.next, e.clone());
            (201, masked(&e))
        }
        ("PUT", _, Some(id)) if m.entries.contains_key(&id) => {
            if refused(m, body) {
                return (400, failure);
            }
            m.entries.insert(id, body.clone());
            (202, masked(body))
        }
        ("DELETE", _, Some(id)) => match m.entries.remove(&id) {
            Some(_) => (200, json!({})),
            None => (404, json!({ "message": "NotFound" })),
        },
        _ => (404, json!({ "message": "NotFound" })),
    }
}

/// Serve `mock` on a local port, kept-alive connections; its base URL.
async fn serve(mock: Shared) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = listener.accept().await else { return };
            let mock = Arc::clone(&mock);
            tokio::spawn(async move {
                let mut buf = Vec::new();
                loop {
                    let end = loop {
                        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break i + 4;
                        }
                        let mut chunk = [0u8; 4096];
                        match s.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    };
                    let head = String::from_utf8_lossy(&buf[..end]).into_owned();
                    let mut lines = head.lines();
                    let mut first = lines.next().unwrap_or("").split(' ');
                    let (method, target) = (first.next().unwrap_or("").to_string(), first.next().unwrap_or("").to_string());
                    let header = |name: &str| head.lines().skip(1).find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string()));
                    let length: usize = header("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
                    while buf.len() < end + length {
                        let mut chunk = [0u8; 4096];
                        match s.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let body: Value = serde_json::from_slice(&buf[end..end + length]).unwrap_or(Value::Null);
                    buf.drain(..end + length);
                    let (status, version, answer) = {
                        let mut m = mock.lock().expect("mock");
                        let (status, answer) = answer(&mut m, &method, &target, header("x-api-key").as_deref(), &body);
                        (status, m.version.clone(), answer)
                    };
                    let (kind, text) = match answer {
                        Value::String(xml) => ("application/xml", xml),
                        Value::Null => ("application/json", String::new()),
                        v => ("application/json", v.to_string()),
                    };
                    let version = version.map(|v| format!("X-Application-Version: {v}\r\n")).unwrap_or_default();
                    let out = format!("HTTP/1.1 {status} X\r\nContent-Type: {kind}\r\n{version}Content-Length: {}\r\n\r\n{text}", text.len());
                    if s.write_all(out.as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    base
}

fn caps(categories: &[(u32, &str)]) -> String {
    let cats: String = categories.iter().map(|(id, name)| format!("<category id=\"{id}\" name=\"{name}\"/>")).collect();
    format!("<caps><searching><search available=\"yes\"/><tv-search available=\"yes\"/></searching><categories>{cats}</categories></caps>")
}

const RIG_DEFS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs");

fn indexer(id: u32, name: &str, base_url: &str) -> IndexerConfig {
    IndexerConfig {
        id,
        name: name.into(),
        definition: None,
        torznab: None,
        newznab: None,
        base_url: base_url.into(),
        settings: Vec::new(),
        request_timeout_s: None,
        tags: Vec::new(),
        sync_profile: 1,
        source: crate::config::Source::Api,
    }
}

struct Fixture {
    state: Arc<State>,
    store: Store,
    dir: std::path::PathBuf,
    app: Shared,
    app_url: String,
}

impl Fixture {
    /// dredgr with three indexers: a definition (Movies and TV), a Generic Newznab site (TV/SD)
    /// whose caps the mock serves, and a Generic Torznab site that refuses connections; one
    /// Sonarr at the mock (full sync), profile 2 without RSS.
    async fn new(tag: &str, key: &str) -> Fixture {
        let app: Shared = Arc::new(Mutex::new(Mock { version: Some("4.0.20.3014".into()), ..Mock::default() }));
        let app_url = serve(Arc::clone(&app)).await;
        let site: Shared = Arc::new(Mutex::new(Mock::default()));
        site.lock().expect("site").caps.insert("/nzb/".into(), caps(&[(5000, "TV"), (5030, "TV/SD")]));
        let site_url = serve(site).await;
        let mut def = indexer(1, "bench", "http://127.0.0.1:9/");
        def.definition = Some(format!("{RIG_DEFS}/dredgrbenchhtml.yml").into());
        def.sync_profile = 2;
        let mut nzb = indexer(2, "nzb", &format!("{site_url}/nzb/"));
        nzb.newznab = Some(TorznabConfig { api_path: "/api".into(), api_key: None, additional_parameters: None });
        let mut down = indexer(3, "down", "http://127.0.0.1:9/down/");
        down.torznab = Some(TorznabConfig { api_path: "/api".into(), api_key: None, additional_parameters: None });
        let dir = std::env::temp_dir().join(format!("dredgr-sync-run-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::open(&dir).expect("store");
        let base = app_url.clone();
        store
            .call(move |c| {
                c.execute("INSERT INTO sync_profile (id, name, rss, automatic, interactive, minimum_seeders) VALUES (2, 'No RSS', 0, 1, 1, 3)", [])?;
                c.execute(
                    "INSERT INTO app (id, name, kind, level, base_url, api_key, dredgr_url, sync_categories, anime_categories, anime_standard_format_search, reject_blocklisted)
                        VALUES (1, 'Sonarr', 'sonarr', 'fullSync', ?1, ?2, 'http://127.0.0.1:9696', '[5000,5010,5020,5030,5040,5045,5050,5090]', '[5070]', 1, 0)",
                    [base.as_str(), APP_KEY],
                )
            })
            .await
            .expect("rows");
        let indexers = [def, nzb, down].into_iter().map(|c| (c.id, Arc::new(crate::indexer::Indexer::new(c)))).collect();
        let system = System { store: Some(store.clone()), ..System::default() };
        let state = Arc::new(State {
            api_key: key.into(),
            url_base: String::new(),
            deadline: Duration::from_secs(5).into(),
            config: Current::new(Snapshot { indexers }),
            hosts: crate::transport::HostQueue::default(),
            zone: crate::tz::LocalZone::utc(),
            links: crate::links::LinkKey::from_bytes([7; crate::links::KEY_LEN]),
            system,
        });
        Fixture { state, store, dir, app, app_url }
    }

    /// The same, with dredgr's key changed (the store and the app kept).
    fn rekeyed(&self, key: &str) -> Arc<State> {
        let s = &self.state;
        let indexers = s.config.with(|c| c.indexers.clone());
        Arc::new(State {
            api_key: key.into(),
            url_base: String::new(),
            deadline: Duration::from_secs(5).into(),
            config: Current::new(Snapshot { indexers }),
            hosts: crate::transport::HostQueue::default(),
            zone: crate::tz::LocalZone::utc(),
            links: crate::links::LinkKey::from_bytes([7; crate::links::KEY_LEN]),
            system: System { store: Some(self.store.clone()), ..System::default() },
        })
    }

    fn log(&self) -> Vec<String> {
        self.app.lock().expect("mock").log.drain(..).map(|(m, p, _)| format!("{m} {p}")).collect()
    }

    fn entries(&self) -> BTreeMap<u64, Value> {
        self.app.lock().expect("mock").entries.clone()
    }

    async fn known(&self) -> Vec<(u64, u32, bool)> {
        let digest = key_digest(&self.state.api_key);
        let rows = self.store.call(|c| stored::entries(c, 1)).await.expect("entries");
        rows.into_iter().map(|e| (e.entry, e.indexer, e.key == digest)).collect()
    }

    async fn done(self) {
        self.store.close().await;
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn value<'a>(e: &'a Value, name: &str) -> &'a Value {
    crate::sync::field(e, name).unwrap_or(&Value::Null)
}

/// A sync adds what is wanted with the indexer's categories and profile, deletes what is not,
/// leaves the user's own entries and an indexer whose caps cannot be fetched alone, records the
/// entries with the key's digest, and a second sync with nothing changed only reads.
#[tokio::test]
async fn a_sync_writes_the_plan_and_records_it() {
    let fx = Fixture::new("plan", "dredgr-k3y").await;
    {
        let mut m = fx.app.lock().expect("mock");
        let own = |id: u64, name: &str, url: &str| {
            let mut e = sonarr_schema()[1].clone();
            e["id"] = json!(id);
            e["name"] = json!(name);
            for f in e["fields"].as_array_mut().expect("fields") {
                if f["name"] == "baseUrl" {
                    f["value"] = json!(url);
                }
            }
            e
        };
        m.entries.insert(1, own(1, "Mine", "http://tracker.example/api/"));
        m.entries.insert(2, own(2, "down (dredgr)", "http://127.0.0.1:9696/3/"));
        m.entries.insert(3, own(3, "gone (dredgr)", "http://127.0.0.1:9696/99/"));
        m.next = 3;
    }
    let report = sync(&fx.state, 1).await.expect("sync");
    assert_eq!(report.version, "4.0.20.3014");
    assert_eq!((report.added.clone(), report.updated.clone(), report.deleted.clone()), (vec![1, 2], vec![], vec![99]), "{report:?}");
    assert!(report.problems.is_empty(), "{report:?}");
    assert_eq!(report.warnings.len(), 1, "{report:?}");
    assert!(report.warnings[0].starts_with("Indexer 3 was left out"), "{report:?}");
    assert_eq!(fx.log(), ["GET /api/v3/indexer/schema", "GET /api/v3/indexer", "DELETE /api/v3/indexer/3", "POST /api/v3/indexer", "POST /api/v3/indexer"]);

    let entries = fx.entries();
    assert_eq!(entries.keys().copied().collect::<Vec<_>>(), [1, 2, 4, 5], "the user's entry and the left-out indexer's kept");
    let def = &entries[&4];
    assert_eq!((&def["name"], &def["implementation"], &def["enableRss"], &def["enableAutomaticSearch"]), (&json!("bench (dredgr)"), &json!("Torznab"), &json!(false), &json!(true)));
    assert_eq!((value(def, "baseUrl"), value(def, "apiKey"), value(def, "categories"), value(def, "minimumSeeders")), (&json!("http://127.0.0.1:9696/1/"), &json!("dredgr-k3y"), &json!([5000]), &json!(3)));
    let nzb = &entries[&5];
    assert_eq!((&nzb["name"], &nzb["implementation"], &nzb["configContract"], value(nzb, "categories")), (&json!("nzb (dredgr)"), &json!("Newznab"), &json!("NewznabSettings"), &json!([5000, 5030])));
    assert!(crate::sync::field(nzb, "minimumSeeders").is_none());
    assert_eq!(fx.known().await, [(4, 1, true), (5, 2, true)]);

    let again = sync(&fx.state, 1).await.expect("again");
    assert_eq!((again.added.len(), again.updated.len(), again.deleted.len(), again.problems.len()), (0, 0, 0, 0), "{again:?}");
    assert_eq!(fx.log(), ["GET /api/v3/indexer/schema", "GET /api/v3/indexer"], "nothing to write: only reads");
    fx.done().await;
}

/// dredgr's key changed: every entry of dredgr's is written again with the new key (the app
/// shows it masked, so only the recorded digest tells); at `addOnly`, the key alone. An entry
/// deleted by hand in the app is added again.
#[tokio::test]
async fn a_changed_key_is_pushed_and_a_hand_delete_restored() {
    let fx = Fixture::new("key", "old-k3y").await;
    sync(&fx.state, 1).await.expect("first");
    fx.log();
    // Full sync: the entries written whole again, a hand edit overwritten.
    fx.app.lock().expect("mock").entries.get_mut(&2).expect("entry 2")["priority"] = json!(40);
    let report = sync(&fx.rekeyed("mid-k3y"), 1).await.expect("full");
    assert_eq!(report.updated, [1, 2], "{report:?}");
    let entries = fx.entries();
    assert!(entries.values().all(|e| value(e, "apiKey") == "mid-k3y"), "{entries:?}");
    assert_eq!(entries[&2]["priority"], 25);
    fx.log();
    let state = fx.rekeyed("new-k3y");
    {
        // A hand edit at addOnly is the user's: kept, the key written beside it.
        let mut m = fx.app.lock().expect("mock");
        m.entries.get_mut(&2).expect("entry 2")["priority"] = json!(40);
    }
    fx.store.call(|c| c.execute("UPDATE app SET level = 'addOnly' WHERE id = 1", [])).await.expect("addOnly");
    let report = sync(&state, 1).await.expect("rekeyed");
    assert_eq!((report.updated.clone(), report.added.len()), (vec![1, 2], 0), "{report:?}");
    let entries = fx.entries();
    assert!(entries.values().all(|e| value(e, "apiKey") == "new-k3y"), "{entries:?}");
    assert_eq!(entries[&2]["priority"], 40, "addOnly writes the key alone");
    assert_eq!(fx.log(), ["GET /api/v3/indexer/schema", "GET /api/v3/indexer", "PUT /api/v3/indexer/1", "PUT /api/v3/indexer/2"]);

    fx.app.lock().expect("mock").entries.remove(&1);
    let report = sync(&state, 1).await.expect("restored");
    assert_eq!((report.added.clone(), report.updated.len(), report.deleted.len()), (vec![1], 0, 0), "{report:?}");
    let digest = key_digest("new-k3y");
    let rows = fx.store.call(|c| stored::entries(c, 1)).await.expect("rows");
    assert_eq!(rows.iter().map(|e| (e.entry, e.indexer, e.key == digest)).collect::<Vec<_>>(), [(2, 2, true), (3, 1, true)], "the deleted entry forgotten, the new one recorded");
    fx.done().await;
}

/// An entry the app refuses because its own test of it failed is sent again with
/// `forceSave=true` (as Prowlarr's PUTs, recorded in step 24 of D-174's golden), and the report
/// says so; a write the app refuses for another reason is a problem, tried again next time.
#[tokio::test]
async fn refused_entries_are_forced_or_reported() {
    let fx = Fixture::new("force", "k").await;
    fx.app.lock().expect("mock").failing.push("http://127.0.0.1:9696/2/".into());
    let report = sync(&fx.state, 1).await.expect("sync");
    assert_eq!(report.added, [1, 2]);
    assert_eq!(report.warnings.len(), 2, "{report:?}");
    assert!(report.warnings[1].contains("Indexer 2 added though the app's own test of it failed") && report.warnings[1].contains("no results in the configured categories"), "{report:?}");
    assert_eq!(fx.log()[2..], ["POST /api/v3/indexer", "POST /api/v3/indexer", "POST /api/v3/indexer?forceSave=true"]);

    // The app gone for a moment: no entry is added, and nothing is recorded for it.
    fx.store.call(|c| c.execute("UPDATE app SET base_url = 'http://127.0.0.1:9' WHERE id = 1", [])).await.expect("moved");
    let failed = sync(&fx.state, 1).await.expect_err("unreachable");
    assert!(matches!(&failed, Failed::App(why) if why.starts_with("GET /api/v3/indexer/schema: connection failed")), "{failed:?}");
    assert_eq!(fx.known().await.len(), 2);
    assert_eq!(sync(&fx.state, 9).await.expect_err("no app"), Failed::NoApp);
    fx.done().await;
}

/// An app that does not say its version, an old one, and a wrong key are refused with the
/// reason; a disabled app is not asked anything.
#[tokio::test]
async fn apps_that_cannot_be_synced_say_why() {
    let fx = Fixture::new("refused", "k").await;
    fx.app.lock().expect("mock").version = None;
    let why = sync(&fx.state, 1).await.expect_err("no version");
    assert!(matches!(&why, Failed::App(w) if w.contains("without saying its version") && w.contains("Sonarr")), "{why:?}");
    fx.app.lock().expect("mock").version = Some("2.0.0.5344".into());
    let why = sync(&fx.state, 1).await.expect_err("old");
    assert!(matches!(&why, Failed::App(w) if w.contains("Sonarr 2.0.0.5344 is too old")), "{why:?}");
    fx.app.lock().expect("mock").version = Some("3.0.10.1567".into());
    fx.store.call(|c| c.execute("UPDATE app SET api_key = 'wrong' WHERE id = 1", [])).await.expect("key");
    let why = sync(&fx.state, 1).await.expect_err("key");
    assert!(matches!(&why, Failed::App(w) if w.contains("401")), "{why:?}");
    fx.store.call(|c| c.execute("UPDATE app SET level = 'disabled' WHERE id = 1", [])).await.expect("disabled");
    fx.log();
    let report = sync(&fx.state, 1).await.expect("disabled");
    assert!(report.added.is_empty() && fx.log().is_empty(), "{report:?}");
    assert!(fx.entries().is_empty());
    fx.done().await;
}

/// The app test sends the entry Prowlarr sends (recorded in D-174's golden, step 2), named for
/// dredgr: a Newznab entry at dredgr's indexer 0 with every category the app syncs and its
/// search flags off; the app's refusal is the reason.
#[tokio::test]
async fn the_app_test_sends_prowlarrs_test_entry() {
    let fx = Fixture::new("test", "dredgr-k3y").await;
    assert_eq!(test_stored(&fx.state, 1).await, Ok(Ok("4.0.20.3014".to_string())));
    let sent = fx.app.lock().expect("mock").log.last().cloned().expect("sent");
    assert_eq!((sent.0.as_str(), sent.1.as_str()), ("POST", "/api/v3/indexer/test"));

    let golden_path = format!("{}/../../verify/golden/prowlarr-{}/sync/sync.json", env!("CARGO_MANIFEST_DIR"), pin("PROWLARR_VERSION"));
    let golden: Value = serde_json::from_str(&std::fs::read_to_string(&golden_path).expect("golden")).expect("json");
    let recorded = golden["steps"][2]["sent_to_apps"].as_array().expect("sent").iter().find(|r| r["path"] == "/api/v3/indexer/test").expect("the test")["request"].clone();
    for k in ["configContract", "enableAutomaticSearch", "enableInteractiveSearch", "enableRss", "id", "implementation", "priority", "tags"] {
        assert_eq!(sent.2[k], recorded[k], "{k}");
    }
    assert_eq!((&sent.2["name"], &recorded["name"]), (&json!("Test (dredgr)"), &json!("Test (Prowlarr)")));
    for f in recorded["fields"].as_array().expect("fields") {
        let name = f["name"].as_str().expect("name");
        let want = match name {
            "baseUrl" => json!("http://127.0.0.1:9696/0/"),
            "apiKey" => json!("dredgr-k3y"),
            _ => f["value"].clone(),
        };
        assert_eq!(value(&sent.2, name), &want, "{name}");
    }

    fx.app.lock().expect("mock").test_fails = true;
    let failed = test_stored(&fx.state, 1).await.expect("ran");
    assert!(matches!(&failed, Err(w) if w.starts_with("the app's test of dredgr: the app answered 400: Query successful")), "{failed:?}");
    assert_eq!(test_stored(&fx.state, 7).await, Err(Failed::NoApp));
    assert!(!fx.app_url.is_empty());
    fx.done().await;
}

/// A value pinned in `rig/pins.env`.
fn pin(name: &str) -> String {
    let pins = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/pins.env")).expect("pins");
    pins.lines().find_map(|l| l.strip_prefix(&format!("{name}=")).map(|v| v.trim().trim_matches('"').to_string())).expect("pinned")
}
