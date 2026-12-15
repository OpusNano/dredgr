//! The executor against a mock app that keeps indexer entries as Sonarr 4 does (recorded,
//! `verify/golden/<prowlarr>/sync/`): ids from 1, the key shown masked, `201` for an add and
//! `202` for a change, a `400` with the app's validation failures when its own test of an entry
//! fails, unless `forceSave=true`, and its version in every answer's `X-Application-Version`;
//! or, with `v3`, as Sonarr v3 does (its source): its own field set, and adds tested even with
//! `forceSave=true` (v3 reads that flag on a change only).

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use super::*;
use crate::api::System;
use crate::config::{IndexerConfig, TorznabConfig};
use crate::store::Store;

const APP_KEY: &str = "app-k3y";

#[derive(Default)]
struct Mock {
    entries: BTreeMap<u64, Value>,
    next: u64,
    log: Vec<(String, String, Value)>,
    version: Option<String>,
    failing: Vec<String>,
    caps: HashMap<String, String>,
    test_fails: bool,
    v3: bool,
    /// Down: each request is recorded, then answered `503` (Some(503)), or its connection
    /// closed without an answer (Some(0)), as the recording's proxy played an app down.
    down: Option<u16>,
    caps_asked: usize,
    api: &'static str,
    schema: Option<Value>,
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
        common(
            "torrent",
            "Torznab",
            vec![
                field("minimumSeeders", json!(1)),
                field("seedCriteria.seedRatio", Value::Null),
                field("seedCriteria.seedTime", Value::Null),
                field("seedCriteria.seasonPackSeedTime", Value::Null),
                field("rejectBlocklistedTorrentHashesWhileGrabbing", json!(false)),
            ]
        ),
    ])
}

/// Sonarr v3's indexer schema (3.0.10's `NewznabSettings`, `TorznabSettings` and
/// `IndexerResource`): no `multiLanguages`, `failDownloads`,
/// `rejectBlocklistedTorrentHashesWhileGrabbing` or `seasonSearchMaximumSingleEpisodeAge`.
fn sonarr_v3_schema() -> Value {
    const V4_ONLY: [&str; 3] = ["multiLanguages", "failDownloads", "rejectBlocklistedTorrentHashesWhileGrabbing"];
    let mut schema = sonarr_schema();
    for e in schema.as_array_mut().expect("schema") {
        e.as_object_mut().expect("entry").remove("seasonSearchMaximumSingleEpisodeAge");
        e["fields"].as_array_mut().expect("fields").retain(|f| !V4_ONLY.contains(&f["name"].as_str().unwrap_or("")));
    }
    schema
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

fn answer(m: &mut Mock, method: &str, target: &str, key: Option<&str>, body: &Value) -> (u16, Value) {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if let Some(site) = path.strip_suffix("api")
        && query.starts_with("t=caps")
    {
        m.caps_asked += 1;
        return match m.caps.get(site) {
            Some(caps) => (200, Value::String(caps.clone())),
            None => (404, Value::Null),
        };
    }
    m.log.push((method.into(), target.into(), body.clone()));
    if let Some(status) = m.down {
        return (status, Value::Null);
    }
    if key != Some(APP_KEY) {
        return (401, Value::Null);
    }
    // Sonarr v3 tests every enabled entry it is sent to add (`CreateProvider`).
    let forced = query.contains("forceSave=true") && !(m.v3 && method == "POST");
    let refused = |m: &Mock, e: &Value| {
        !forced && m.failing.iter().any(|u| crate::sync::field(e, "baseUrl").and_then(Value::as_str) == Some(u))
    };
    let failure = json!([{ "propertyName": "", "errorMessage": "Query successful, but no results in the configured categories were returned from your indexer.", "isWarning": false }]);
    let api = if m.api.is_empty() { "/api/v3" } else { m.api };
    let Some(path) = path.strip_prefix(api) else { return (404, json!({ "message": "NotFound" })) };
    let id = path.strip_prefix("/indexer/").and_then(|i| i.parse::<u64>().ok());
    match (method, path, id) {
        ("GET", "/indexer/schema", _) => {
            (200, m.schema.clone().unwrap_or_else(|| if m.v3 { sonarr_v3_schema() } else { sonarr_schema() }))
        }
        ("GET", "/indexer", _) => (200, Value::Array(m.entries.values().map(masked).collect())),
        ("POST", "/indexer/test", _) => {
            if m.test_fails {
                (400, failure)
            } else {
                (200, Value::Null)
            }
        }
        ("POST", "/indexer", _) => {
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

async fn serve(mock: Shared) -> String {
    let addr = crate::testkit::site::serve(false, move |r| {
        let body: Value = serde_json::from_slice(&r.body).unwrap_or(Value::Null);
        let (status, version, answer) = {
            let mut m = mock.lock().expect("mock");
            let (status, answer) = answer(&mut m, r.method(), r.target(), r.header("x-api-key"), &body);
            (status, m.version.clone(), answer)
        };
        if status == 0 {
            return None;
        }
        let (kind, text) = match answer {
            Value::String(xml) => ("application/xml", xml),
            Value::Null => ("application/json", String::new()),
            v => ("application/json", v.to_string()),
        };
        let version = version.map(|v| format!("X-Application-Version: {v}\r\n")).unwrap_or_default();
        let out = format!(
            "HTTP/1.1 {status} X\r\nContent-Type: {kind}\r\n{version}Content-Length: {}\r\n\r\n{text}",
            text.len()
        );
        Some(out.into_bytes())
    })
    .await;
    format!("http://{addr}")
}

fn caps(categories: &[(u32, &str)]) -> String {
    let cats: String = categories.iter().map(|(id, name)| format!("<category id=\"{id}\" name=\"{name}\"/>")).collect();
    format!(
        "<caps><searching><search available=\"yes\"/><tv-search available=\"yes\"/></searching><categories>{cats}</categories></caps>"
    )
}

const RIG_DEFS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs");

fn indexer(id: u32, name: &str, base_url: &str) -> IndexerConfig {
    IndexerConfig { name: name.into(), source: crate::config::Source::Api, ..IndexerConfig::test(id, base_url) }
}

struct Fixture {
    state: Arc<State>,
    store: Store,
    dir: std::path::PathBuf,
    app: Shared,
    app_url: String,
    site: Shared,
}

impl Fixture {
    async fn new(tag: &str, key: &str) -> Fixture {
        let app: Shared = Arc::new(Mutex::new(Mock { version: Some("4.0.20.3014".into()), ..Mock::default() }));
        let app_url = serve(Arc::clone(&app)).await;
        let site: Shared = Arc::new(Mutex::new(Mock::default()));
        site.lock().expect("site").caps.insert("/nzb/".into(), caps(&[(5000, "TV"), (5030, "TV/SD")]));
        let site_url = serve(Arc::clone(&site)).await;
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
        let rows = [def.clone(), nzb.clone(), down.clone()];
        let ids = store
            .call(move |c| {
                rows.iter()
                    .map(|r| {
                        crate::store::indexers::insert(c, r)
                            .map_err(|e| rusqlite::Error::InvalidParameterName(e.to_string()))
                    })
                    .collect::<rusqlite::Result<Vec<u32>>>()
            })
            .await
            .expect("indexers");
        assert_eq!(ids, [1, 2, 3]);
        let indexers =
            [def, nzb, down].into_iter().map(|c| (c.id, Arc::new(crate::indexer::Indexer::new(c)))).collect();
        let catalogue = Arc::new(crate::catalogue::Catalogue::new(vec![RIG_DEFS.into()]));
        let system = System { store: Some(store.clone()), catalogue, ..System::default() };
        let state = Arc::new(State { api_key: key.into(), ..State::test(Duration::from_secs(5), indexers, system) });
        Fixture { state, store, dir, app, app_url, site }
    }

    fn rekeyed(&self, key: &str) -> Arc<State> {
        let s = &self.state;
        let indexers = s.config.with(|c| c.indexers.clone());
        Arc::new(State {
            api_key: key.into(),
            ..State::test(
                Duration::from_secs(5),
                indexers,
                System { store: Some(self.store.clone()), ..System::default() },
            )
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
    assert_eq!(
        (report.added.clone(), report.updated.clone(), report.deleted.clone()),
        (vec![1, 2], vec![], vec![99]),
        "{report:?}"
    );
    assert!(report.problems.is_empty(), "{report:?}");
    assert_eq!(report.warnings.len(), 1, "{report:?}");
    assert_eq!(report.warnings[0].indexer, Some(3), "{report:?}");
    assert!(report.warnings[0].text.starts_with("Left out"), "{report:?}");
    assert_eq!(
        fx.log(),
        [
            "GET /api/v3/indexer/schema",
            "GET /api/v3/indexer",
            "DELETE /api/v3/indexer/3",
            "POST /api/v3/indexer",
            "POST /api/v3/indexer"
        ]
    );

    let entries = fx.entries();
    assert_eq!(
        entries.keys().copied().collect::<Vec<_>>(),
        [1, 2, 4, 5],
        "the user's entry and the left-out indexer's kept"
    );
    let def = &entries[&4];
    assert_eq!(
        (&def["name"], &def["implementation"], &def["enableRss"], &def["enableAutomaticSearch"]),
        (&json!("bench (dredgr)"), &json!("Torznab"), &json!(false), &json!(true))
    );
    assert_eq!(
        (value(def, "baseUrl"), value(def, "apiKey"), value(def, "categories"), value(def, "minimumSeeders")),
        (&json!("http://127.0.0.1:9696/1/"), &json!("dredgr-k3y"), &json!([5000]), &json!(3))
    );
    let nzb = &entries[&5];
    assert_eq!(
        (&nzb["name"], &nzb["implementation"], &nzb["configContract"], value(nzb, "categories")),
        (&json!("nzb (dredgr)"), &json!("Newznab"), &json!("NewznabSettings"), &json!([5000, 5030]))
    );
    assert!(crate::sync::field(nzb, "minimumSeeders").is_none());
    assert_eq!(fx.known().await, [(4, 1, true), (5, 2, true)]);

    let again = sync(&fx.state, 1).await.expect("again");
    assert_eq!(
        (again.added.len(), again.updated.len(), again.deleted.len(), again.problems.len()),
        (0, 0, 0, 0),
        "{again:?}"
    );
    assert_eq!(fx.log(), ["GET /api/v3/indexer/schema", "GET /api/v3/indexer"], "nothing to write: only reads");
    fx.done().await;
}

#[tokio::test]
async fn a_changed_key_is_pushed_and_a_hand_delete_restored() {
    let fx = Fixture::new("key", "old-k3y").await;
    sync(&fx.state, 1).await.expect("first");
    fx.log();
    fx.app.lock().expect("mock").entries.get_mut(&2).expect("entry 2")["priority"] = json!(40);
    let report = sync(&fx.rekeyed("mid-k3y"), 1).await.expect("full");
    assert_eq!(report.updated, [1, 2], "{report:?}");
    let entries = fx.entries();
    assert!(entries.values().all(|e| value(e, "apiKey") == "mid-k3y"), "{entries:?}");
    assert_eq!(entries[&2]["priority"], 25, "a full sync overwrites a hand edit");
    fx.log();
    let state = fx.rekeyed("new-k3y");
    {
        let mut m = fx.app.lock().expect("mock");
        m.entries.get_mut(&2).expect("entry 2")["priority"] = json!(40);
    }
    fx.store.call(|c| c.execute("UPDATE app SET level = 'addOnly' WHERE id = 1", [])).await.expect("addOnly");
    let report = sync(&state, 1).await.expect("rekeyed");
    assert_eq!((report.updated.clone(), report.added.len()), (vec![1, 2], 0), "{report:?}");
    let entries = fx.entries();
    assert!(entries.values().all(|e| value(e, "apiKey") == "new-k3y"), "{entries:?}");
    assert_eq!(entries[&2]["priority"], 40, "addOnly writes the key alone");
    assert_eq!(
        fx.log(),
        ["GET /api/v3/indexer/schema", "GET /api/v3/indexer", "PUT /api/v3/indexer/1", "PUT /api/v3/indexer/2"]
    );

    fx.app.lock().expect("mock").entries.remove(&1);
    let report = sync(&state, 1).await.expect("restored");
    assert_eq!((report.added.clone(), report.updated.len(), report.deleted.len()), (vec![1], 0, 0), "{report:?}");
    let digest = key_digest("new-k3y");
    let rows = fx.store.call(|c| stored::entries(c, 1)).await.expect("rows");
    assert_eq!(
        rows.iter().map(|e| (e.entry, e.indexer, e.key == digest)).collect::<Vec<_>>(),
        [(2, 2, true), (3, 1, true)],
        "the deleted entry forgotten, the new one recorded"
    );
    fx.done().await;
}

#[tokio::test]
async fn refused_entries_are_forced_or_reported() {
    let fx = Fixture::new("force", "k").await;
    fx.app.lock().expect("mock").failing.push("http://127.0.0.1:9696/2/".into());
    let report = sync(&fx.state, 1).await.expect("sync");
    assert_eq!(report.added, [1, 2]);
    assert_eq!(report.warnings.len(), 2, "{report:?}");
    assert_eq!(report.warnings[1].indexer, Some(2), "{report:?}");
    assert!(
        report.warnings[1].text.starts_with("Added though the app's own test of it failed")
            && report.warnings[1].text.contains("no results in the configured categories"),
        "{report:?}"
    );
    assert_eq!(fx.log()[2..], ["POST /api/v3/indexer", "POST /api/v3/indexer", "POST /api/v3/indexer?forceSave=true"]);

    fx.store
        .call(|c| c.execute("UPDATE app SET base_url = 'http://127.0.0.1:9' WHERE id = 1", []))
        .await
        .expect("moved");
    let failed = sync(&fx.state, 1).await.expect_err("unreachable");
    assert!(
        matches!(&failed, Failed::App(why) if why.starts_with("GET /api/v3/indexer/schema: connection failed")),
        "{failed:?}"
    );
    assert_eq!(fx.known().await.len(), 2, "nothing recorded for an app gone for a moment");
    assert_eq!(sync(&fx.state, 9).await.expect_err("no app"), Failed::NoApp);
    fx.done().await;
}

#[tokio::test]
async fn apps_that_cannot_be_synced_say_why() {
    let fx = Fixture::new("refused", "k").await;
    fx.app.lock().expect("mock").version = None;
    let why = sync(&fx.state, 1).await.expect_err("no version");
    assert!(
        matches!(&why, Failed::App(w) if w.contains("without saying its version") && w.contains("Sonarr")),
        "{why:?}"
    );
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

#[test]
fn the_versions_synced_are_prowlarrs() {
    let path = format!(
        "{}/../../verify/golden/prowlarr-{}/sync/versions.json",
        env!("CARGO_MANIFEST_DIR"),
        pin("PROWLARR_VERSION")
    );
    let golden: Value = serde_json::from_str(
        &std::fs::read_to_string(&path).expect("versions golden: run `cargo xt compare arrversion`"),
    )
    .expect("json");
    let tests = golden["tests"].as_array().expect("tests");
    assert!(tests.len() >= 40, "{} recorded versions", tests.len());
    let mut seen = Vec::new();
    for t in tests {
        let kind =
            AppKind::ALL.into_iter().find(|k| t["app"] == k.word()).unwrap_or_else(|| panic!("app {}", t["app"]));
        if !seen.contains(&kind) {
            seen.push(kind);
        }
        let version = t["version"].as_str().expect("version");
        let prowlarr = t["test"]["status"] == 200;
        let dredgr = supported(kind, version);
        assert_eq!(dredgr.is_ok(), prowlarr, "{kind:?} {version}: Prowlarr {}, dredgr {dredgr:?}", t["test"]);
        if let Err(why) = dredgr {
            // Prowlarr's test failing on a version it cannot read says so ("cannot connect").
            let unreadable = t["test"]["answer"].to_string().contains("cannot connect");
            assert!(
                if unreadable { why.contains("cannot read") } else { why.contains("is too old") }
                    && why.contains(version),
                "{why}"
            );
        }
    }
    // Mylar's answers say no version (`super::mylar`) and LazyLibrarian's is a commit or a date:
    // dredgr syncs any.
    let versioned: Vec<AppKind> = AppKind::ALL.into_iter().filter(|k| !k.commands()).collect();
    assert_eq!(seen, versioned, "every app's versions recorded");
    for kind in versioned {
        let app = kind.word();
        let header = golden[format!("{app}_header")].as_str().unwrap_or_else(|| panic!("{app}'s header in the golden"));
        assert!(supported(kind, header).is_ok(), "{app}'s own version {header}");
    }
    assert!(supported(AppKind::Sonarr, "4.0.20.3014").is_ok() && supported(AppKind::Radarr, "6.4.4.10685").is_ok());
    for odd in ["", "v4.0.1", "4.0.x", "4..0"] {
        assert!(supported(AppKind::Sonarr, odd).is_err_and(|w| w.contains("cannot read")), "{odd:?}");
    }
    assert!(supported(AppKind::Radarr, "3").is_err(), "Radarr 3 itself is before 3.1.1");
}

#[tokio::test]
async fn apps_that_sync_are_tested_at_start() {
    let fx = Fixture::new("at-start", "dredgr-k3y").await;
    let sent = |fx: &Fixture| fx.app.lock().expect("mock").log.iter().filter(|l| l.1 == "/api/v3/indexer/test").count();
    assert_eq!(health(&fx.state).get(1).last_check, None);
    test_at_start(&fx.state).await;
    assert_eq!(sent(&fx), 1);
    assert!(health(&fx.state).get(1).last_check.is_some_and(|c| c.1), "{:?}", health(&fx.state).get(1));
    fx.app.lock().expect("mock").test_fails = true;
    test_at_start(&fx.state).await;
    let st = health(&fx.state).get(1);
    assert!(st.failing_since.is_some() && st.last_check.is_some_and(|c| !c.1), "{st:?}");
    let store = fx.state.system.store.clone().expect("store");
    store.call(|c| c.execute("UPDATE app SET level = 'disabled' WHERE id = 1", [])).await.expect("disabled");
    test_at_start(&fx.state).await;
    assert_eq!(sent(&fx), 2, "a disabled app is not asked");
    fx.done().await;
}

async fn api(state: &Arc<State>, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
    use http_body_util::BodyExt as _;
    let req = hyper::Request::builder()
        .method(method)
        .uri(format!("/dredgr/v1{path}"))
        .header("host", "localhost:9696")
        .header("X-Api-Key", state.api_key.as_str())
        .header("Content-Type", "application/json");
    let body = http_body_util::Full::new(bytes::Bytes::from(body.map(|b| b.to_string()).unwrap_or_default()));
    let r = crate::api::handle(Arc::clone(state), req.body(body).expect("request")).await;
    let status = r.status().as_u16();
    let bytes = r.into_body().collect().await.expect("body").to_bytes();
    (status, if bytes.is_empty() { Value::Null } else { serde_json::from_slice(&bytes).expect("JSON") })
}

#[tokio::test]
async fn apps_are_tested_before_they_are_saved() {
    let fx = Fixture::new("save", "dredgr-k3y").await;
    let s = &fx.state;
    let stored_apps = || async { fx.store.call(|c| stored::apps(c)).await.expect("apps").len() };
    let app = |key: &str| json!({ "name": "Sonarr 2", "kind": "sonarr", "baseUrl": fx.app_url, "apiKey": key, "dredgrUrl": "http://127.0.0.1:9696" });

    fx.app.lock().expect("mock").test_fails = true;
    let (status, refused) = api(s, "POST", "/apps", Some(app(APP_KEY))).await;
    assert_eq!(status, 400, "{refused}");
    let detail = refused["detail"].as_str().expect("detail");
    assert!(detail.starts_with("The app's test failed, so it was not saved: the app's test of dredgr: the app answered 400: Query successful") && detail.contains("?forceSave=true"), "{detail}");
    assert_eq!(fx.log(), ["GET /api/v3/indexer/schema", "POST /api/v3/indexer/test"]);
    let (status, refused) = api(s, "POST", "/apps", Some(app("wrong"))).await;
    assert!(
        status == 400 && refused["detail"].as_str().expect("detail").contains("refused dredgr's key for it (401)"),
        "{refused}"
    );
    let mut disabled = app(APP_KEY);
    disabled["syncLevel"] = json!("disabled");
    let (status, made) = api(s, "POST", "/apps", Some(disabled)).await;
    assert_eq!((status, &made["id"]), (201, &json!(2)), "{made}");
    settled(s).await;
    assert_eq!(
        (fx.log(), stored_apps().await),
        (vec!["GET /api/v3/indexer/schema".to_string()], 2),
        "the wrong key's one request; the disabled app was not asked"
    );

    let mut forced = app(APP_KEY);
    forced["name"] = json!("Sonarr 3");
    let (status, made) = api(s, "POST", "/apps?forceSave=true", Some(forced)).await;
    assert_eq!((status, &made["id"]), (201, &json!(3)), "{made}");
    settled(s).await;
    assert_eq!(
        fx.log(),
        ["GET /api/v3/indexer/schema", "GET /api/v3/indexer", "POST /api/v3/indexer", "POST /api/v3/indexer"],
        "no test; the sync of app 3"
    );
    assert_eq!(fx.store.call(|c| stored::entries(c, 3)).await.expect("entries").len(), 2);

    fx.app.lock().expect("mock").test_fails = false;
    let (status, changed) = api(s, "PUT", "/apps/2", Some(app(APP_KEY))).await;
    assert_eq!((status, &changed["syncLevel"]), (200, &json!("fullSync")), "{changed}");
    settled(s).await;
    assert_eq!(fx.log()[..2], ["GET /api/v3/indexer/schema", "POST /api/v3/indexer/test"]);
    assert_eq!(fx.entries().len(), 2, "one entry per indexer: app 2 adopts app 3's at dredgr's feed URL");
    fx.done().await;
}

#[tokio::test]
async fn changes_sync_the_apps() {
    let fx = Fixture::new("changes", "dredgr-k3y").await;
    let s = &fx.state;
    let (status, _) = api(s, "DELETE", "/indexers/3", None).await;
    assert_eq!(status, 204, "the unreachable site removed: each sync would wait out its host's spacing");
    settled(s).await;
    assert_eq!(
        fx.log(),
        ["GET /api/v3/indexer/schema", "GET /api/v3/indexer", "POST /api/v3/indexer", "POST /api/v3/indexer"],
        "the first sync"
    );
    let entry_of = |indexer: u32| {
        fx.entries().into_values().find(|e| value(e, "baseUrl") == &json!(format!("http://127.0.0.1:9696/{indexer}/")))
    };

    let (status, made) = api(
        s,
        "POST",
        "/indexers?forceSave=true",
        Some(json!({ "name": "json", "kind": "definition", "definition": "dredgrbenchjson" })),
    )
    .await;
    assert_eq!((status, &made["id"]), (201, &json!(4)), "{made}");
    settled(s).await;
    assert_eq!(entry_of(4).map(|e| e["name"].clone()), Some(json!("json (dredgr)")), "added");

    let (status, _) =
        api(s, "PUT", "/syncprofiles/2", Some(json!({ "name": "No RSS", "enableRss": true, "minimumSeeders": 3 })))
            .await;
    assert_eq!(status, 200);
    settled(s).await;
    assert_eq!(entry_of(1).map(|e| e["enableRss"].clone()), Some(json!(true)), "the profile's indexer");

    fx.log();
    let held = s.system.sync.lock().await;
    for seeders in [4, 5, 6] {
        let (status, _) =
            api(s, "PUT", "/syncprofiles/2", Some(json!({ "name": "No RSS", "minimumSeeders": seeders }))).await;
        assert_eq!(status, 200);
    }
    let (_, status) = api(s, "GET", "/system/status", None).await;
    assert_eq!(status["appSyncsPending"], true, "the held syncs are pending");
    drop(held);
    settled(s).await;
    let (_, status) = api(s, "GET", "/system/status", None).await;
    assert_eq!(status["appSyncsPending"], false, "the syncs ended");
    let syncs = fx.log().iter().filter(|l| *l == "GET /api/v3/indexer/schema").count();
    assert!((1..=2).contains(&syncs), "at most two syncs for three changes made while one held the app: {syncs}");
    assert_eq!(
        entry_of(1).map(|e| value(&e, "minimumSeeders").clone()),
        Some(json!(6)),
        "the last change is in the app"
    );

    let (status, _) = api(s, "DELETE", "/indexers/4", None).await;
    assert_eq!(status, 204);
    settled(s).await;
    assert!(entry_of(4).is_none(), "deleted");

    fx.log();
    let (status, _) = api(
        s,
        "PUT",
        "/indexers/2?forceSave=true",
        Some(json!({ "name": "nzb", "kind": "newznab", "baseUrl": s.indexer(2).expect("nzb").cfg.base_url })),
    )
    .await;
    assert_eq!(status, 200);
    settled(s).await;
    assert!(fx.log().is_empty(), "an unchanged indexer syncs nothing");
    fx.store.call(|c| c.execute("UPDATE app SET level = 'disabled' WHERE id = 1", [])).await.expect("disabled");
    let (status, _) = api(s, "DELETE", "/indexers/1", None).await;
    assert_eq!(status, 204);
    settled(s).await;
    assert!(entry_of(1).is_some() && fx.log().is_empty(), "a disabled app is not asked");
    fx.done().await;
}

#[tokio::test]
async fn an_indexers_options_reach_the_app() {
    let fx = Fixture::new("options", "dredgr-k3y").await;
    let s = &fx.state;
    let (status, _) = api(s, "DELETE", "/indexers/3", None).await;
    assert_eq!(status, 204);
    settled(s).await;
    let entry_of = |indexer: u32| {
        fx.entries().into_values().find(|e| value(e, "baseUrl") == &json!(format!("http://127.0.0.1:9696/{indexer}/")))
    };
    let def = json!({ "name": "bench", "kind": "definition", "definition": "dredgrbenchhtml", "baseUrl": "http://127.0.0.1:9/", "syncProfileId": 2 });
    let mut opts = def.clone();
    opts["priority"] = json!(5);
    opts["torrent"] =
        json!({ "minimumSeeders": 7, "seedRatio": 1.5, "seedTimeMinutes": 90, "packSeedTimeMinutes": 300 });
    let (status, body) = api(s, "PUT", "/indexers/1?forceSave=true", Some(opts)).await;
    assert_eq!(status, 200, "{body}");
    settled(s).await;
    let e = entry_of(1).expect("indexer 1's entry");
    assert_eq!(e["priority"], 5);
    assert_eq!(
        (
            value(&e, "minimumSeeders"),
            value(&e, "seedCriteria.seedRatio"),
            value(&e, "seedCriteria.seedTime"),
            value(&e, "seedCriteria.seasonPackSeedTime")
        ),
        (&json!(7), &json!(1.5), &json!(90), &json!(300)),
        "the indexer's over the profile's 3"
    );
    assert_eq!(api(s, "PUT", "/indexers/1?forceSave=true", Some(def)).await.0, 200);
    settled(s).await;
    let e = entry_of(1).expect("indexer 1's entry");
    assert_eq!(
        (&e["priority"], value(&e, "minimumSeeders"), value(&e, "seedCriteria.seedRatio")),
        (&json!(25), &json!(3), &Value::Null),
        "unset: the profile's and the client's"
    );

    let nzb_url = s.indexer(2).expect("nzb").cfg.base_url.clone();
    let asked = fx.site.lock().expect("site").caps_asked;
    assert_eq!(asked, 1, "the first sync fetched the caps");
    let (status, body) = api(
        s,
        "PUT",
        "/indexers/2",
        Some(json!({ "name": "nzb", "kind": "newznab", "baseUrl": nzb_url, "enable": false })),
    )
    .await;
    assert_eq!((status, &body["enable"]), (200, &json!(false)), "{body}");
    settled(s).await;
    let e = entry_of(2).expect("kept");
    assert_eq!(
        (&e["enableRss"], &e["enableAutomaticSearch"], &e["enableInteractiveSearch"]),
        (&json!(false), &json!(false), &json!(false)),
        "a disabled indexer's searches off"
    );
    assert_eq!(value(&e, "categories"), &json!([5000, 5030]), "a disabled indexer's categories kept");
    assert_eq!(fx.site.lock().expect("site").caps_asked, asked, "a disabled indexer's site is not asked");
    let (status, made) = api(
        s,
        "POST",
        "/indexers",
        Some(json!({ "name": "json", "kind": "definition", "definition": "dredgrbenchjson", "enable": false })),
    )
    .await;
    assert_eq!(status, 201, "{made}");
    settled(s).await;
    assert!(entry_of(4).is_none(), "a disabled indexer is not added");

    let (status, _) = api(
        s,
        "PUT",
        "/indexers/2?forceSave=true",
        Some(json!({ "name": "nzb", "kind": "newznab", "baseUrl": nzb_url })),
    )
    .await;
    assert_eq!(status, 200);
    settled(s).await;
    let e = entry_of(2).expect("kept");
    assert_eq!(
        (&e["enableRss"], &e["enableAutomaticSearch"], &e["enableInteractiveSearch"]),
        (&json!(true), &json!(true), &json!(true))
    );
    assert_eq!(fx.site.lock().expect("site").caps_asked, asked + 1, "enabled again: its caps fetched");
    fx.done().await;
}

async fn set_down(fx: &Fixture, mode: &str, down: bool) {
    match mode {
        "closed" => fx.app.lock().expect("mock").down = down.then_some(0),
        "error" => fx.app.lock().expect("mock").down = down.then_some(503),
        _ => {
            let url = if down { "http://127.0.0.1:9".to_string() } else { fx.app_url.clone() };
            fx.store.call(move |c| c.execute("UPDATE app SET base_url = ?1 WHERE id = 1", [url])).await.expect("moved");
        }
    }
}

fn feeds(entries: &BTreeMap<u64, Value>) -> Vec<String> {
    let mut v: Vec<String> = entries.values().map(|e| value(e, "baseUrl").as_str().expect("url").to_string()).collect();
    v.sort();
    v
}

#[tokio::test]
async fn an_app_down_is_left_alone_then_caught_up() {
    for mode in ["closed", "refused", "error"] {
        let fx = Fixture::new(&format!("down-{mode}"), "dredgr-k3y").await;
        let s = &fx.state;
        let (status, _) = api(s, "DELETE", "/indexers/3", None).await;
        assert_eq!(status, 204, "the unreachable site removed: each sync would wait out its host's spacing");
        settled(s).await;
        let whole = feeds(&fx.entries());
        assert_eq!(whole.len(), 2, "{mode}: the first sync");
        fx.log();
        let status_of = || async { api(s, "GET", "/apps/1", None).await.1["status"].clone() };
        let health = || async { api(s, "GET", "/health/checks", None).await.1 };
        let asked = |log: Vec<String>| {
            if mode == "refused" {
                log.is_empty()
            } else {
                !log.is_empty()
                    && log.iter().all(|l| l.starts_with("GET /api/v3/indexer") || l == "POST /api/v3/indexer/test")
            }
        };

        set_down(&fx, mode, true).await;
        let (code, problem) = api(s, "POST", "/apps/1/sync", None).await;
        assert_eq!(code, 502, "{mode}: {problem}");
        assert!(asked(fx.log()), "{mode}: the user's sync is sent");
        let st = status_of().await;
        assert!(
            st["disabledUntil"].is_string()
                && st["failingSince"].is_string()
                && st["lastFailureReason"].is_string()
                && st["lastSync"].is_string(),
            "{mode}: {st}"
        );
        assert!(
            st["lastCheck"] == st["lastFailure"] && st["lastCheckOk"] == false,
            "{mode}: the failed sync is the last check: {st}"
        );
        let issues = health().await;
        assert_eq!(
            issues,
            json!([{ "check": "appsFailing", "level": "error", "message": "Apps failing: Sonarr; dredgr reaches no app.", "indexers": [], "definitions": [], "apps": [1], "proxies": [], "webhooks": [] }]),
            "{mode}"
        );

        let lost = *fx.entries().keys().next().expect("an entry");
        fx.app.lock().expect("mock").entries.remove(&lost);
        soon(s, Which::All);
        settled(s).await;
        assert!(fx.log().is_empty(), "{mode}: an automatic sync skips the app in back-off");
        let level = |s: &Arc<State>| health_of(s).get(1).level;
        assert_eq!(level(s), 1);

        let (code, test) = api(s, "POST", "/apps/1/test", None).await;
        assert_eq!((code, &test["ok"]), (200, &json!(false)), "{mode}: {test}");
        assert!(asked(fx.log()), "{mode}: the test is sent");
        let (code, all) = api(s, "POST", "/apptests", None).await;
        assert_eq!(code, 200);
        assert_eq!(
            (all[0]["id"].clone(), all[0]["name"].clone(), all[0]["ok"].clone(), all.as_array().map(Vec::len)),
            (json!(1), json!("Sonarr"), json!(false), Some(1)),
            "{mode}: {all}"
        );
        assert!(all[0]["reason"].is_string(), "{all}");
        assert!(asked(fx.log()), "{mode}");
        assert_eq!(level(s), 3, "{mode}: two tests failed");

        set_down(&fx, mode, false).await;
        let (code, all) = api(s, "POST", "/apptests", None).await;
        assert_eq!(
            (code, &all[0]["ok"], &all[0]["version"]),
            (200, &json!(true), &json!("4.0.20.3014")),
            "{mode}: {all}"
        );
        settled(s).await;
        assert_eq!(
            fx.log(),
            [
                "GET /api/v3/indexer/schema",
                "POST /api/v3/indexer/test",
                "GET /api/v3/indexer/schema",
                "GET /api/v3/indexer",
                "POST /api/v3/indexer"
            ],
            "{mode}: the test, then the missed sync"
        );
        assert_eq!(feeds(&fx.entries()), whole, "{mode}: the app holds what a full sync gives");
        let st = status_of().await;
        assert!(
            st["disabledUntil"].is_null() && st["failingSince"].is_null() && st["lastFailure"].is_string(),
            "{mode}: {st}"
        );
        assert!(
            st["lastCheck"].is_string()
                && st["lastCheck"].as_str() >= st["lastFailure"].as_str()
                && st["lastCheckOk"] == true,
            "{mode}: the passing test, then the sync: {st}"
        );
        assert_eq!(health().await, json!([]), "{mode}");

        let now = crate::indexer::unix_now();
        let lost = *fx.entries().keys().next().expect("an entry");
        fx.app.lock().expect("mock").entries.remove(&lost);
        {
            let mut h = health_of(s);
            h.forget(1);
            h.failed(1, now - 7 * 3600, "down".into(), true);
            h.failed(1, now - 100, "down".into(), false);
            assert!(h.skip(1, now - 90), "in back-off until 40 s ago");
        }
        let issues = health().await;
        assert_eq!(
            (
                issues[0]["check"].clone(),
                issues[0]["level"].clone(),
                issues[0]["apps"].clone(),
                issues.as_array().map(Vec::len)
            ),
            (json!("appsFailingLong"), json!("error"), json!([1]), Some(1)),
            "failing for 6 hours: {issues}"
        );
        tick(s);
        settled(s).await;
        assert_eq!(
            fx.log(),
            ["GET /api/v3/indexer/schema", "GET /api/v3/indexer", "POST /api/v3/indexer"],
            "{mode}: the missed sync"
        );
        assert_eq!(feeds(&fx.entries()), whole);
        tick(s);
        settled(s).await;
        assert!(fx.log().is_empty(), "{mode}: taken once");

        health_of(s).syncing(1, now - crate::sync::status::SCHEDULE_S);
        tick(s);
        settled(s).await;
        assert_eq!(fx.log(), ["GET /api/v3/indexer/schema", "GET /api/v3/indexer"], "{mode}: the scheduled sync");
        fx.store.call(|c| c.execute("UPDATE app SET level = 'disabled' WHERE id = 1", [])).await.expect("disabled");
        health_of(s).syncing(1, now - crate::sync::status::SCHEDULE_S);
        tick(s);
        settled(s).await;
        assert!(fx.log().is_empty(), "{mode}: a disabled app is not scheduled");
        fx.done().await;
    }
}

#[tokio::test]
async fn one_app_failing_of_several_is_a_warning() {
    let fx = Fixture::new("one-of-two", "dredgr-k3y").await;
    let s = &fx.state;
    let app = |name: &str| json!({ "name": name, "kind": "sonarr", "baseUrl": fx.app_url, "apiKey": APP_KEY, "dredgrUrl": "http://127.0.0.1:9696" });
    let (status, made) = api(s, "POST", "/apps", Some(app("Sonarr 2"))).await;
    assert_eq!((status, &made["id"]), (201, &json!(2)), "{made}");
    let mut disabled = app("Sonarr 3");
    disabled["syncLevel"] = json!("disabled");
    let (status, made) = api(s, "POST", "/apps", Some(disabled)).await;
    assert_eq!((status, &made["id"]), (201, &json!(3)), "{made}");
    settled(s).await;
    let health = || async { api(s, "GET", "/health/checks", None).await.1 };
    assert_eq!(health().await, json!([]));

    let now = crate::indexer::unix_now();
    health_of(s).failed(1, now - 100, "down".into(), false);
    health_of(s).failed(3, now - 100, "down".into(), false);
    assert_eq!(
        health().await,
        json!([{ "check": "appsFailing", "level": "warning", "message": "Apps failing: Sonarr.", "indexers": [], "definitions": [], "apps": [1], "proxies": [], "webhooks": [] }])
    );
    health_of(s).failed(2, now - 100, "down".into(), false);
    assert_eq!(
        health().await,
        json!([{ "check": "appsFailing", "level": "error", "message": "Apps failing: Sonarr, Sonarr 2; dredgr reaches no app.", "indexers": [], "definitions": [], "apps": [1, 2], "proxies": [], "webhooks": [] }])
    );
    fx.done().await;
}

fn health_of(s: &State) -> std::sync::MutexGuard<'_, crate::sync::status::Apps> {
    health(s)
}

fn pin(name: &str) -> String {
    let pins = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/pins.env")).expect("pins");
    pins.lines()
        .find_map(|l| l.strip_prefix(&format!("{name}=")).map(|v| v.trim().trim_matches('"').to_string()))
        .expect("pinned")
}

/// The app test sends the entry Prowlarr sends (recorded in the sync golden, step 2), named for
/// dredgr: a Newznab entry at dredgr's indexer 0 with every category the app syncs and its
/// search flags off; the app's refusal is the reason.
#[tokio::test]
async fn the_app_test_sends_prowlarrs_test_entry() {
    let fx = Fixture::new("test", "dredgr-k3y").await;
    assert_eq!(test_stored(&fx.state, 1).await, Ok(Ok("4.0.20.3014".to_string())));
    let sent = fx.app.lock().expect("mock").log.last().cloned().expect("sent");
    assert_eq!((sent.0.as_str(), sent.1.as_str()), ("POST", "/api/v3/indexer/test"));

    let golden_path = format!(
        "{}/../../verify/golden/prowlarr-{}/sync/sync.json",
        env!("CARGO_MANIFEST_DIR"),
        pin("PROWLARR_VERSION")
    );
    let golden: Value = serde_json::from_str(&std::fs::read_to_string(&golden_path).expect("golden")).expect("json");
    let recorded = golden["steps"][2]["sent_to_apps"]
        .as_array()
        .expect("sent")
        .iter()
        .find(|r| r["path"] == "/api/v3/indexer/test")
        .expect("the test")["request"]
        .clone();
    for k in [
        "configContract",
        "enableAutomaticSearch",
        "enableInteractiveSearch",
        "enableRss",
        "id",
        "implementation",
        "priority",
        "tags",
    ] {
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
    assert!(
        matches!(&failed, Err(w) if w.starts_with("the app's test of dredgr: the app answered 400: Query successful")),
        "{failed:?}"
    );
    assert_eq!(test_stored(&fx.state, 7).await, Err(Failed::NoApp));
    assert!(!fx.app_url.is_empty());
    fx.done().await;
}

/// Mylar's provider API as its 0.8.3 `api.py` answers it: every answer a `200` saying `success`,
/// ids from 1 across both kinds, an add enabled whatever `enabled` says.
#[derive(Default)]
struct Mylar {
    providers: Vec<(String, Value)>,
    next: u64,
    log: Vec<String>,
    no_ids: bool,
}

fn mylar_answer(m: &mut Mylar, q: &HashMap<String, String>) -> Value {
    if q.get("apikey").map(String::as_str) != Some(APP_KEY) {
        return json!({ "success": false, "error": { "code": 460, "message": "Incorrect API key" } });
    }
    let (cmd, id) = (q["cmd"].as_str(), q.get("prov_id").and_then(|i| i.parse::<u64>().ok()));
    m.log.push(id.map_or(cmd.to_string(), |id| format!("{cmd} {id}")));
    let at = m.providers.iter().position(|(_, p)| id.is_some() && p["id"].as_u64() == id);
    match (cmd, at) {
        ("listProviders", _) => {
            let of = |kind: &str| -> Vec<Value> {
                let listed = m.providers.iter().filter(|(k, _)| k == kind).map(|(_, p)| p.clone());
                listed.map(|mut p| if m.no_ids { json!({ "name": p["name"].take() }) } else { p }).collect()
            };
            json!({ "success": true, "data": { "newznabs": of("newznab"), "torznabs": of("torznab") } })
        }
        ("addProvider", _) => {
            m.next += 1;
            let p = json!({ "id": m.next, "name": q["name"], "host": q["host"], "apikey": q["prov_apikey"], "categories": q["categories"], "enabled": true });
            m.providers.push((q["providertype"].clone(), p));
            json!({ "success": true, "data": format!("Successfully added provider [prov_id: {}]", m.next) })
        }
        ("changeProvider", Some(at)) => {
            let p = &mut m.providers[at].1;
            for (k, field) in
                [("name", "name"), ("host", "host"), ("prov_apikey", "apikey"), ("categories", "categories")]
            {
                if let Some(v) = q.get(k) {
                    p[field] = json!(v);
                }
            }
            p["enabled"] = json!(q.get("enabled").is_none_or(|e| e == "true"));
            json!({ "success": true, "data": "Successfully changed" })
        }
        ("delProvider", Some(at)) => {
            m.providers.remove(at);
            json!({ "success": true, "data": "Successfully removed" })
        }
        _ => json!({ "success": false, "error": { "code": 460, "message": "does not exist" } }),
    }
}

#[tokio::test]
async fn mylar_is_synced_through_its_provider_commands() {
    let fx = Fixture::new("mylar", "dredgr-k3y").await;
    fx.site.lock().expect("site").caps.insert("/nzb/".into(), caps(&[(7000, "Books"), (7030, "Books/Comics")]));
    let mylar = Arc::new(Mutex::new(Mylar::default()));
    {
        let mut m = mylar.lock().expect("mylar");
        let own = |id: u64, name: &str, host: &str| json!({ "id": id, "name": name, "host": host, "apikey": "k", "categories": "7030", "enabled": true });
        m.providers.push(("torznab".into(), own(1, "gone (dredgr)", "http://127.0.0.1:9696/99/api")));
        m.providers.push(("torznab".into(), own(2, "Mine", "http://tracker.example/api")));
        m.next = 2;
    }
    let shared = Arc::clone(&mylar);
    let addr = crate::testkit::site::serve(false, move |r| {
        let q = crate::api::params(r.target().strip_prefix("/api?"));
        let text = mylar_answer(&mut shared.lock().expect("mylar"), &q).to_string();
        Some(
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{text}",
                text.len()
            )
            .into_bytes(),
        )
    })
    .await;
    let base = format!("http://{addr}");
    fx.store
        .call(move |c| {
            c.execute(
                "INSERT INTO app (id, name, kind, level, base_url, api_key, dredgr_url, sync_categories, anime_categories, anime_standard_format_search, reject_blocklisted)
                    VALUES (2, 'Mylar', 'mylar', 'fullSync', ?1, ?2, 'http://127.0.0.1:9696', '[7030]', '[]', 0, 0)",
                [base.as_str(), APP_KEY],
            )
        })
        .await
        .expect("app");
    let log = || std::mem::take(&mut mylar.lock().expect("mylar").log);
    let providers = || mylar.lock().expect("mylar").providers.clone();

    assert_eq!(test_stored(&fx.state, 2).await, Ok(Ok(String::new())));
    let report = sync(&fx.state, 2).await.expect("sync");
    assert_eq!(
        (report.added.clone(), report.deleted.clone(), report.problems.len()),
        (vec![2], vec![99], 0),
        "{report:?}"
    );
    assert_eq!(log(), ["listProviders", "listProviders", "delProvider 1", "addProvider"]);
    let (kind, made) = providers().pop().expect("added");
    assert_eq!(
        (kind.as_str(), &made["name"], &made["host"], &made["apikey"], &made["categories"]),
        (
            "newznab",
            &json!("nzb (dredgr)"),
            &json!("http://127.0.0.1:9696/2/api"),
            &json!("dredgr-k3y"),
            &json!("7030")
        )
    );
    sync(&fx.state, 2).await.expect("again");
    assert_eq!(log(), ["listProviders"], "nothing changed: nothing written");

    // No search of the profile on: the add, enabled by Mylar whatever it is sent, is disabled.
    fx.store
        .call(|c| c.execute("UPDATE sync_profile SET rss = 0, automatic = 0, interactive = 0 WHERE id = 1", []))
        .await
        .expect("profile");
    mylar.lock().expect("mylar").providers.retain(|(_, p)| p["id"] != 3);
    let report = sync(&fx.state, 2).await.expect("off");
    assert_eq!((report.added.clone(), report.problems.len()), (vec![2], 0), "{report:?}");
    assert_eq!(log(), ["listProviders", "addProvider", "changeProvider 4"]);
    assert_eq!(providers().last().expect("added").1["enabled"], false);
    sync(&fx.state, 2).await.expect("again");
    assert_eq!(log(), ["listProviders"]);

    mylar.lock().expect("mylar").no_ids = true;
    let old = sync(&fx.state, 2).await.expect_err("too old");
    assert_eq!(old, Failed::App("Mylar is too old: dredgr syncs Mylar 0.5.9 and later".into()));
    fx.done().await;
}

/// LazyLibrarian's provider API as its `api.py` answers it: `Success` in every answer but the
/// lists of `listProviders`, providers
/// found by display name within `providertype`, every value listed as a string, a delete that
/// empties the host, an empty slot listed after each kind, `UPDATED` set when the caps were read.
#[derive(Default)]
struct LazyLibrarian {
    providers: Vec<(String, Value)>,
    caps_fail: bool,
    log: Vec<String>,
}

fn lazylibrarian_answer(m: &mut LazyLibrarian, q: &HashMap<String, String>) -> Value {
    if q.get("apikey").map(String::as_str) != Some(APP_KEY) {
        return json!({ "Success": false, "Error": { "Code": 401, "Message": "Incorrect API key" } });
    }
    let cmd = q["cmd"].as_str();
    m.log.push(q.get("name").map_or(cmd.to_string(), |n| format!("{cmd} {n}")));
    let ok = |data: &str| json!({ "Success": true, "Data": data, "Error": { "Code": 200, "Message": "OK" } });
    let kind = q.get("providertype").cloned().unwrap_or_default();
    let at = m.providers.iter().position(|(k, p)| *k == kind && q.get("name").is_some_and(|n| p["DISPNAME"] == **n));
    let set = |p: &mut Value| {
        for (k, v) in q.iter().filter(|(k, _)| !["cmd", "apikey", "name", "providertype"].contains(&k.as_str())) {
            let v = if k == "enabled" { if v == "true" { "1" } else { "" } } else { v };
            let k = match k.as_str() {
                "altername" => "DISPNAME",
                "prov_apikey" => "API",
                k => &k.to_ascii_uppercase(),
            };
            p[k] = json!(v);
        }
    };
    match (cmd, at) {
        ("getVersion", _) => json!({ "Success": true, "current_version": "4f00d" }),
        ("listProviders", _) => {
            let of = |k: &str| -> Vec<Value> {
                let mut l: Vec<Value> = m.providers.iter().filter(|p| p.0 == k).map(|p| p.1.clone()).collect();
                l.push(json!({ "DISPNAME": "", "HOST": "", "API": "", "ENABLED": "", "UPDATED": "" }));
                l
            };
            json!({ "newznab": of("newznab"), "torznab": of("torznab"), "rss": [] })
        }
        ("addProvider", _) => {
            let mut p = json!({ "DISPNAME": q["name"], "UPDATED": if m.caps_fail { "" } else { "2026-12-15" } });
            set(&mut p);
            m.providers.push((kind, p));
            ok("Added")
        }
        ("changeProvider", Some(at)) => {
            set(&mut m.providers[at].1);
            ok("Changed")
        }
        ("delProvider", Some(at)) => {
            m.providers.remove(at);
            ok("Deleted")
        }
        _ => json!({ "Success": false, "Error": { "Code": 404, "Message": "Provider not found" } }),
    }
}

#[tokio::test]
async fn lazylibrarian_is_synced_through_its_provider_commands() {
    let fx = Fixture::new("lazylibrarian", "dredgr-k3y").await;
    fx.site.lock().expect("site").caps.insert("/nzb/".into(), caps(&[(7000, "Books"), (7020, "Books/EBook")]));
    let ll = Arc::new(Mutex::new(LazyLibrarian::default()));
    let own = |name: &str, host: &str| json!({ "DISPNAME": name, "HOST": host, "API": "k", "ENABLED": "1", "UPDATED": "", "DLPRIORITY": "0", "SEEDERS": "0", "SEED_RATIO": "0.0", "SEED_DURATION": "0" });
    ll.lock().expect("ll").providers = vec![
        ("torznab".into(), own("gone (dredgr)", "http://127.0.0.1:9696/99/api")),
        ("torznab".into(), own("Elsewhere (Prowlarr)", "http://prowlarr:9696/2/api")),
    ];
    let shared = Arc::clone(&ll);
    let addr = crate::testkit::site::serve(false, move |r| {
        let q = crate::api::params(r.target().strip_prefix("/api?"));
        let text = lazylibrarian_answer(&mut shared.lock().expect("ll"), &q).to_string();
        Some(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{text}", text.len()).into_bytes())
    })
    .await;
    let base = format!("http://{addr}");
    fx.store
        .call(move |c| {
            c.execute(
                "INSERT INTO app (id, name, kind, level, base_url, api_key, dredgr_url, sync_categories, anime_categories, anime_standard_format_search, reject_blocklisted)
                    VALUES (2, 'LazyLibrarian', 'lazylibrarian', 'fullSync', ?1, ?2, 'http://127.0.0.1:9696', '[3030,7000,7020]', '[]', 0, 0)",
                [base.as_str(), APP_KEY],
            )
        })
        .await
        .expect("app");
    let log = || std::mem::take(&mut ll.lock().expect("ll").log);
    let ours = || {
        ll.lock()
            .expect("ll")
            .providers
            .iter()
            .filter(|p| p.1["HOST"] == "http://127.0.0.1:9696/2/api")
            .cloned()
            .collect::<Vec<_>>()
    };

    assert_eq!(test_stored(&fx.state, 2).await, Ok(Ok("4f00d".into())));
    assert_eq!(log(), ["getVersion", "listProviders"]);
    let unread =
        |r: &Report| r.warnings.iter().filter(|w| w.text.contains("could not read this indexer's caps")).count();
    let report = sync(&fx.state, 2).await.expect("sync");
    assert_eq!((report.added.clone(), report.deleted.clone(), unread(&report)), (vec![2], vec![99], 0), "{report:?}");
    assert_eq!(log(), ["listProviders", "delProvider gone (dredgr)", "addProvider nzb (dredgr)", "listProviders"]);
    let added = ours();
    assert_eq!(added.len(), 1);
    let p = &added[0].1;
    assert_eq!(
        (added[0].0.as_str(), &p["API"], &p["ENABLED"], &p["DLPRIORITY"]),
        ("newznab", &json!("dredgr-k3y"), &json!("1"), &json!("26"))
    );
    assert_eq!(p.get("CATEGORIES"), None, "LazyLibrarian reads them from the caps");
    sync(&fx.state, 2).await.expect("again");
    assert_eq!(log(), ["listProviders"], "nothing changed: nothing written");

    // Renamed in LazyLibrarian: renamed back, not added again; the other Prowlarr's entry is left alone.
    ll.lock().expect("ll").providers.iter_mut().for_each(|p| {
        if p.1["DISPNAME"] == "nzb (dredgr)" {
            p.1["DISPNAME"] = json!("old (dredgr)")
        }
    });
    sync(&fx.state, 2).await.expect("rename");
    assert_eq!(log(), ["listProviders", "changeProvider old (dredgr)"]);
    assert_eq!(ours().iter().map(|p| p.1["DISPNAME"].clone()).collect::<Vec<_>>(), [json!("nzb (dredgr)")]);
    assert_eq!(ll.lock().expect("ll").providers.len(), 2);

    // An add whose caps LazyLibrarian could not read is warned of.
    {
        let mut m = ll.lock().expect("ll");
        (m.caps_fail, m.providers) = (true, vec![]);
    }
    let report = sync(&fx.state, 2).await.expect("caps");
    assert_eq!((report.added.clone(), unread(&report)), (vec![2], 1), "{report:?}");
    fx.done().await;
}
