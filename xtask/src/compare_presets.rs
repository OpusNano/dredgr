//! `cargo xt compare presets`: the pinned Prowlarr's Generic Newznab and Torznab presets
//! (its list of known Usenet sites and two torrent sites), recorded as golden data for dredgr's
//! own presets (`dredgr_server::presets`).
//!
//! The presets come from Prowlarr's public schema API (`/api/v1/indexer/schema`): every
//! `Newznab` and `Torznab` item with a base URL. Each preset's site is played by the mock at the
//! preset's own host (HTTPS from the rig's CA, reached through Prowlarr's global proxy, the mock's
//! HTTP proxy at 127.0.21.1, as `compare upstream` does), so Prowlarr is added and searched with
//! the preset exactly as a user gets it: its base URL and API path untouched. The site answers
//! caps at the preset's API path (`nzcaps-main.xml` for Usenet, `tzcaps-all.xml` for torrents)
//! and a fixed feed to everything else (`nz-items.xml`, `tz-items.xml`).
//!
//! Per preset, all presets at once: an add without an API key (`forceSave`: the settings'
//! own checks only; deleted again when Prowlarr takes it), the add with a key (Prowlarr's test
//! included), its caps document, and [`CASES`] through its feed. Written to
//! `verify/golden/<prowlarr>/presets/presets.json` (answer bodies in `bodies/<sha1>`), replayed
//! through dredgr by [`replay`]. Nothing leaves loopback; the run happens inside the rig
//! namespace.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::compare::{api, encode, feed_items, kept_headers, matrix, mock, mock_log, mock_seq, scrub_key};
use crate::compare_newznab::{RSS, page, upstream_of};
use crate::http;
use crate::rig;

/// The key the presets' sites are given: not a secret, the mock checks only that it is sent.
pub const SITE_KEY: &str = "dredgrfakekey";
/// The mock proxy Prowlarr's global proxy points at.
const PROXY: &str = "127.0.21.1";
/// Searches each preset answers (names in `compare::matrix`).
pub const CASES: &[&str] = &["rss", "keyword", "tv-episode", "movie-ids", "cat-parent", "limit"];
const HOST_SPACING: Duration = Duration::from_millis(2100);

/// A preset as the golden keeps it: what the schema says of it.
pub fn preset_of(item: &Value) -> Value {
    let fields: Vec<Value> = item["fields"]
        .as_array()
        .expect("fields")
        .iter()
        .map(|f| json!([f["name"], f.get("value").cloned().unwrap_or(Value::Null)]))
        .collect();
    let cats: Vec<Value> = item["capabilities"]["categories"]
        .as_array()
        .expect("categories")
        .iter()
        .map(|c| json!({"id": c["id"], "name": c["name"], "sub": c["subCategories"].as_array().expect("subCategories").iter().map(|s| json!([s["id"], s["name"]])).collect::<Vec<_>>()}))
        .collect();
    json!({
        "name": item["name"], "implementation": item["implementation"], "protocol": item["protocol"], "privacy": item["privacy"],
        "language": item["language"], "description": item["description"], "encoding": item["encoding"], "redirect": item["redirect"],
        "supportsRedirect": item["supportsRedirect"], "infoLink": item["infoLink"], "fields": fields, "categories": cats,
    })
}

/// A field's value in a schema item.
fn field<'a>(item: &'a Value, name: &str) -> &'a str {
    item["fields"]
        .as_array()
        .and_then(|f| f.iter().find(|f| f["name"] == name))
        .and_then(|f| f["value"].as_str())
        .unwrap_or("")
}

/// The mock site of a preset: its host, caps at its API path, the feed everywhere else.
fn site(item: &Value) -> Value {
    let url = field(item, "baseUrl");
    let host = url.split("://").nth(1).expect("absolute base URL").split('/').next().expect("host");
    let path = field(item, "apiPath").trim_start_matches('/').to_string();
    let usenet = item["protocol"] == "usenet";
    let (caps, feed) = if usenet { ("nzcaps-main.xml", "nz-items.xml") } else { ("tzcaps-all.xml", "tz-items.xml") };
    json!({"kind": "xml", "total": 0, "record": true, "host": host,
        "routes": [
            {"path": path, "query": format!("t=caps&apikey={SITE_KEY}"), "content_type": "application/xml", "body": page(caps)},
            {"path": path, "query": "t=caps", "content_type": "application/xml", "body": page(caps)},
        ],
        "fallback": {"status": 200, "content_type": RSS, "body": page(feed)}})
}

/// The host settings with the global proxy at the mock's HTTP proxy (the presets' hosts reach
/// the mock through it).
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

/// A validation answer as the golden keeps it.
fn errors(body: &str) -> Value {
    match serde_json::from_str::<Value>(body) {
        Ok(Value::Array(a)) => Value::Array(
            a.iter().map(|e| json!({"propertyName": e["propertyName"], "errorMessage": e["errorMessage"]})).collect(),
        ),
        Ok(v) => v.get("message").cloned().unwrap_or(v),
        Err(_) => json!(body),
    }
}

/// Base URLs whose Generic Newznab or Torznab add without an API key shows Prowlarr's key rule:
/// which addresses need a key (Sonarr's lists, the presets' hosts, others), and how they are
/// matched (letter case, anywhere in the address).
pub const KEY_PROBES: &[(&str, &str)] = &[
    ("Newznab", "https://api.dognzb.cr"),
    ("Newznab", "https://API.DogNZB.CR"),
    ("Newznab", "https://example.org/dognzb.cr/"),
    ("Newznab", "https://nzbs.org"),
    ("Newznab", "https://nzb.su"),
    ("Newznab", "https://nzbplanet.net"),
    ("Newznab", "https://nzbid.org"),
    ("Newznab", "https://www.nzbndx.com"),
    ("Newznab", "https://nzbindex.in"),
    ("Newznab", "https://api.nzb.life"),
    ("Newznab", "https://nzb.life.example.org"),
    ("Newznab", "https://api.nzbgeek.info"),
    ("Newznab", "https://hd4free.xyz"),
    ("Torznab", "https://hd4free.xyz"),
    ("Torznab", "https://api.dognzb.cr"),
    ("Torznab", "https://api.nzb.life"),
];

/// Everything recorded of one preset, its site set up first.
fn record(key: &str, item: &Value, site_name: &str, bodies: Option<&std::path::Path>) -> Value {
    let r = mock("PUT", &format!("/__mock/sites/{site_name}"), Some(&site(item).to_string()));
    assert_eq!(r.status, 200, "mock refused the site of {}: {}", item["name"], r.body);
    let mut doc = preset_of(item);
    doc["site"] = json!(site_name);
    let mut add = item.clone();
    add["enable"] = json!(true);
    add["appProfileId"] = json!(1);

    // Without an API key: the settings' own checks (no test).
    let seq = mock_seq();
    let r = api(key, "POST", "/api/v1/indexer?forceSave=true", Some(&add.to_string()));
    let mut keyless = json!({"status": r.status});
    if r.status == 201 {
        let id = r.json()["id"].as_u64().expect("id");
        let d = api(key, "DELETE", &format!("/api/v1/indexer/{id}"), None);
        assert_eq!(d.status, 200, "deleting the keyless {}: {}", item["name"], d.body);
    } else {
        keyless["errors"] = errors(&r.body);
    }
    keyless["upstream"] = json!(upstream_of(&mock_log(site_name, seq), site_name, bodies));
    doc["add_without_key"] = keyless;
    std::thread::sleep(HOST_SPACING);

    // With a key, tested as a user's add is.
    for f in add["fields"].as_array_mut().expect("fields") {
        if f["name"] == "apiKey" {
            f["value"] = json!(SITE_KEY);
        }
    }
    let seq = mock_seq();
    let r = api(key, "POST", "/api/v1/indexer", Some(&add.to_string()));
    std::thread::sleep(Duration::from_millis(300));
    let upstream = upstream_of(&mock_log(site_name, seq), site_name, bodies);
    if r.status != 201 {
        doc["add"] = json!({"status": r.status, "errors": errors(&r.body), "upstream": upstream});
        return doc;
    }
    let id = r.json()["id"].as_u64().expect("id");
    let stored = api(key, "GET", &format!("/api/v1/indexer/{id}"), None).json();
    let caps = http::get(&rig::prowlarr_url(&format!("/{id}/api?t=caps&apikey={key}")), 30)
        .unwrap_or_else(|e| panic!("caps of {}: {e}", item["name"]));
    doc["add"] = json!({
        "status": r.status, "indexer_id": id, "upstream": upstream,
        "stored": {"protocol": stored["protocol"], "privacy": stored["privacy"], "language": stored["language"], "description": stored["description"],
            "redirect": stored["redirect"], "supportsPagination": stored["supportsPagination"], "capabilities": stored["capabilities"],
            "fields": stored["fields"].as_array().expect("fields").iter().map(|f| json!([f["name"], f.get("value").cloned().unwrap_or(Value::Null)])).collect::<Vec<_>>()},
        "caps": {"status": caps.status, "headers": kept_headers(&caps), "body": scrub_key(&caps.body, key)},
    });

    let all: HashMap<&str, Vec<(&str, &str)>> = matrix().into_iter().collect();
    let mut cases = Vec::new();
    let mut last = Instant::now();
    for case in CASES {
        let params = &all[case];
        let wait = HOST_SPACING.saturating_sub(last.elapsed());
        std::thread::sleep(wait);
        let query = format!("/{id}/api?{}&extended=1&apikey={{APIKEY}}", encode(params));
        let seq = mock_seq();
        let reply = http::get(&rig::prowlarr_url(&query.replace("{APIKEY}", key)), 120)
            .unwrap_or_else(|e| panic!("{case} on {}: {e}", item["name"]));
        last = Instant::now();
        let upstream = upstream_of(&mock_log(site_name, seq), site_name, bodies);
        let items = if reply.status == 200 { feed_items(&reply.body) } else { Vec::new() };
        cases.push(json!({
            "case": case, "params": params.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(), "query": query,
            "status": reply.status, "headers": kept_headers(&reply), "items": items, "upstream": upstream,
        }));
    }
    doc["cases"] = Value::Array(cases);
    doc
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/presets"));
    let bodies = dir.join("bodies");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&bodies).expect("golden dir");

    let data = rig::run_dir().join("prowlarr-presets");
    let _ = std::fs::remove_dir_all(&data);
    let prowlarr = rig::start_prowlarr_for_cases(&data);
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let key = prowlarr.key.clone();
    proxy_settings(&key);
    let schema = api(&key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    let generic: Vec<Value> = schema
        .iter()
        .filter(|i| {
            matches!(i["implementation"].as_str(), Some("Newznab" | "Torznab")) && field(i, "baseUrl").is_empty()
        })
        .map(preset_of)
        .collect();
    let presets: Vec<&Value> = schema
        .iter()
        .filter(|i| {
            matches!(i["implementation"].as_str(), Some("Newznab" | "Torznab")) && !field(i, "baseUrl").is_empty()
        })
        .collect();
    // One site and one group a host: presets on the same host (AnimeTosho's two) are recorded in
    // turn, each with its own site answers.
    let host = |i: &Value| field(i, "baseUrl").split('/').nth(2).unwrap_or("").to_string();
    let mut groups: Vec<(String, Vec<(usize, Value)>)> = Vec::new();
    for (n, item) in presets.iter().enumerate() {
        match groups.iter_mut().find(|(_, g)| host(&g[0].1) == host(item)) {
            Some((_, g)) => g.push((n, (*item).clone())),
            None => groups.push((format!("preset{n:02}"), vec![(n, (*item).clone())])),
        }
    }
    let started = Instant::now();
    let threads = rig::record_threads(groups.len());
    let mut docs: Vec<(usize, Value)> = crate::corpus_search::par_map(&groups, threads, |(name, g)| {
        g.iter()
            .enumerate()
            .map(|(k, (n, item))| {
                if k > 0 {
                    std::thread::sleep(HOST_SPACING);
                }
                (*n, record(&key, item, name, Some(&bodies)))
            })
            .collect::<Vec<_>>()
    })
    .into_iter()
    .flatten()
    .collect();
    docs.sort_by_key(|d| d.0);
    let docs: Vec<Value> = docs.into_iter().map(|d| d.1).collect();
    println!("{} presets in {:.0} s ({threads} at once)", docs.len(), started.elapsed().as_secs_f64());
    for d in &docs {
        let add = &d["add"];
        let statuses: Vec<String> = d["cases"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| {
                format!(
                    "{}={}/{}",
                    c["case"].as_str().unwrap_or(""),
                    c["status"],
                    c["upstream"].as_array().map_or(0, Vec::len)
                )
            })
            .collect();
        println!(
            "{:<22} keyless {} {} | add {} sent {} | {}",
            d["name"].as_str().unwrap_or(""),
            d["add_without_key"]["status"],
            d["add_without_key"]["errors"],
            add["status"],
            add["upstream"].as_array().map_or(0, Vec::len),
            statuses.join(" ")
        );
    }
    // The key rule: each probe added without a key, `forceSave` (no site answers these hosts:
    // a refusal for the key comes before the test).
    let mut probes = Vec::new();
    for (n, (implementation, url)) in KEY_PROBES.iter().enumerate() {
        let item = crate::compare_newznab::generic_item(&schema, implementation, &format!("probe{n}"), url, None, None);
        let r = api(&key, "POST", "/api/v1/indexer?forceSave=true", Some(&item.to_string()));
        let mut p = json!({"implementation": implementation, "baseUrl": url, "status": r.status});
        if r.status == 201 {
            api(&key, "DELETE", &format!("/api/v1/indexer/{}", r.json()["id"]), None);
        } else {
            p["errors"] = errors(&r.body);
        }
        println!("key probe {implementation} {url}: {} {}", r.status, p["errors"]);
        probes.push(p);
    }
    let doc = json!({"prowlarr": version, "generic": generic, "presets": docs, "key_probes": probes});
    std::fs::write(dir.join("presets.json"), serde_json::to_string_pretty(&doc).expect("json") + "\n")
        .expect("write golden");
    println!("\nProwlarr's answers are in {}", dir.display());
    true
}

#[cfg(test)]
mod replay {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use dredgr_engine::date::{Clock, Timestamp};
    use dredgr_server::presets::{Kind, PRESETS, needs_api_key};
    use serde_json::Value;

    use super::SITE_KEY;
    use crate::compare::{CentralEurope, Item, diff_items};
    use crate::compare_newznab::replay::{DIFFERENT, Site, by_title, http_answer, serve};
    use crate::rig;

    fn golden() -> (std::path::PathBuf, Value) {
        let dir = rig::root().join(format!("verify/golden/prowlarr-{}/presets", rig::pin("PROWLARR_VERSION")));
        let doc = serde_json::from_str(&std::fs::read_to_string(dir.join("presets.json")).expect("presets.json"))
            .expect("JSON");
        (dir, doc)
    }

    fn field<'a>(p: &'a Value, name: &str) -> &'a str {
        p["fields"].as_array().and_then(|f| f.iter().find(|f| f[0] == name)).and_then(|f| f[1].as_str()).unwrap_or("")
    }

    fn optional_field<'a>(p: &'a Value, name: &str) -> Option<&'a str> {
        p["fields"].as_array().and_then(|f| f.iter().find(|f| f[0] == name)).and_then(|f| f[1].as_str())
    }

    /// dredgr's presets are Prowlarr's, in its order: name, kind, base URL, API path,
    /// description, language, additional parameters, categories (standard ones, named as dredgr's
    /// table names them); every one private. The schema's own fields are only those dredgr
    /// takes (base URL, API path, key, additional parameters), the limits and options it has
    /// elsewhere, and the VIP expiry it does not take.
    #[test]
    fn the_presets_are_prowlarrs() {
        let (_, doc) = golden();
        let theirs = doc["presets"].as_array().expect("presets");
        assert_eq!(theirs.len(), PRESETS.len());
        for (p, ours) in theirs.iter().zip(PRESETS) {
            let kind = if p["implementation"] == "Newznab" { Kind::Newznab } else { Kind::Torznab };
            assert_eq!(
                (
                    p["name"].as_str(),
                    kind,
                    field(p, "baseUrl"),
                    field(p, "apiPath"),
                    p["description"].as_str(),
                    p["language"].as_str(),
                    p["privacy"].as_str(),
                    optional_field(p, "additionalParameters")
                ),
                (
                    Some(ours.name),
                    ours.kind,
                    ours.base_url,
                    ours.api_path,
                    Some(ours.description),
                    Some(ours.language),
                    Some("private"),
                    ours.additional_parameters
                ),
            );
            let mut categories = Vec::new();
            for c in p["categories"].as_array().expect("categories") {
                categories.push((c["id"].as_u64().expect("id") as u32, c["name"].as_str().expect("name")));
                categories.extend(
                    c["sub"]
                        .as_array()
                        .expect("sub")
                        .iter()
                        .map(|s| (s[0].as_u64().expect("id") as u32, s[1].as_str().expect("name"))),
                );
            }
            let named: Vec<(u32, &str)> = ours
                .categories
                .iter()
                .map(|c| *dredgr_engine::categories::STANDARD.iter().find(|s| s.0 == *c).expect("a standard category"))
                .collect();
            assert_eq!(categories, named, "{}: categories", ours.name);
            assert_eq!(p["protocol"], if kind == Kind::Newznab { "usenet" } else { "torrent" }, "{}", ours.name);
            let known = [
                "baseUrl",
                "apiPath",
                "apiKey",
                "additionalParameters",
                "vipExpiration",
                "baseSettings.queryLimit",
                "baseSettings.grabLimit",
                "baseSettings.limitsUnit",
                "baseSettings.queryTimeout",
            ];
            let torrent = [
                "torrentBaseSettings.appMinimumSeeders",
                "torrentBaseSettings.seedRatio",
                "torrentBaseSettings.seedTime",
                "torrentBaseSettings.packSeedTime",
                "torrentBaseSettings.preferMagnetUrl",
            ];
            for f in p["fields"].as_array().expect("fields") {
                let name = f[0].as_str().expect("name");
                assert!(
                    known.contains(&name) || (kind == Kind::Torznab && torrent.contains(&name)),
                    "{}: field {name}",
                    ours.name
                );
            }
        }
        let generic: Vec<&str> =
            doc["generic"].as_array().expect("generic").iter().filter_map(|g| g["name"].as_str()).collect();
        assert_eq!(
            generic,
            ["Generic Newznab", "Generic Torznab"],
            "besides the presets, the schema's Newznab and Torznab items are the two generic ones"
        );
    }

    /// Prowlarr's key rule: every add it refused for its API key, and only those, is
    /// one dredgr refuses: the presets added without a key and the probes of the rule.
    #[test]
    fn the_key_rule_is_prowlarrs() {
        let (_, doc) = golden();
        let refused =
            |r: &Value| r["errors"].as_array().is_some_and(|e| e.iter().any(|e| e["propertyName"] == "ApiKey"));
        let mut n = 0;
        for p in doc["presets"].as_array().expect("presets") {
            let kind = if p["implementation"] == "Newznab" { Kind::Newznab } else { Kind::Torznab };
            assert_eq!(refused(&p["add_without_key"]), needs_api_key(kind, field(p, "baseUrl")), "{}", p["name"]);
            assert!(
                refused(&p["add_without_key"]) || p["add_without_key"]["status"] == 201,
                "{}: {}",
                p["name"],
                p["add_without_key"]
            );
            n += usize::from(refused(&p["add_without_key"]));
        }
        assert_eq!(n, 4, "DOGnzb, Nzb.life, NZBNDX, NzbPlanet");
        for probe in doc["key_probes"].as_array().expect("key_probes") {
            let kind = if probe["implementation"] == "Newznab" { Kind::Newznab } else { Kind::Torznab };
            assert_eq!(refused(probe), needs_api_key(kind, probe["baseUrl"].as_str().expect("url")), "{probe}");
        }
    }

    /// Each preset through dredgr's server in process, as Prowlarr was recorded: an indexer of
    /// dredgr's preset (its API path, the site's key), the site played locally with the recorded
    /// answers. Its caps request and caps document, and for every case the requests the site got
    /// (path and query), the answer's status and its items equal Prowlarr's; item differences only
    /// those the Generic replay declares for the same page (`nzitems`, `tzitems`).
    #[tokio::test]
    async fn every_preset_asks_and_answers_as_prowlarr() {
        use dredgr_server::api::{self, State};
        use dredgr_server::config::{IndexerConfig, TorznabConfig};
        use dredgr_server::indexer::Indexer as ServerIndexer;
        use http_body_util::BodyExt as _;

        let (dir, doc) = golden();
        let clock = Clock { now: Timestamp(1_794_960_000), zone: &CentralEurope };
        let berlin = dredgr_server::tz::LocalZone::from_tzif(
            "Europe/Berlin",
            &std::fs::read("/usr/share/zoneinfo/Europe/Berlin").expect("Europe/Berlin zone file"),
        )
        .expect("zone");
        let mut found: BTreeSet<String> = BTreeSet::new();
        let mut cases = 0;
        for (p, preset) in doc["presets"].as_array().expect("presets").iter().zip(PRESETS) {
            let name = preset.name;
            let add = &p["add"];
            assert_eq!(add["status"], 201, "{name}");
            let id = add["indexer_id"].as_u64().expect("indexer_id") as u32;
            let site = Arc::new(Site { caps: http_answer(&dir, &add["upstream"][0]), ..Site::default() });
            let addr = serve(Arc::clone(&site)).await;
            let generic = TorznabConfig {
                api_path: preset.api_path.into(),
                api_key: Some(SITE_KEY.into()),
                additional_parameters: preset.additional_parameters.map(str::to_string),
            };
            let (torznab, newznab) =
                if preset.kind == Kind::Newznab { (None, Some(generic)) } else { (Some(generic), None) };
            assert_eq!(preset.base_url.matches('/').count(), 2, "{name}: a base URL without a path");
            let cfg = IndexerConfig {
                id,
                name: name.into(),
                definition: None,
                torznab,
                native: None,
                newznab,
                base_url: format!("http://{addr}"),
                settings: Vec::new(),
                request_timeout_s: None,
                tags: Vec::new(),
                sync_profile: 1,
                options: Default::default(),
                source: Default::default(),
            };
            let limits = dredgr_server::transport::Limits {
                spacing: std::time::Duration::from_millis(20),
                ..Default::default()
            };
            let state = Arc::new(State {
                api_key: "k".into(),
                url_base: String::new(),
                deadline: std::time::Duration::from_secs(20).into(),
                config: dredgr_server::store::Current::new(dredgr_server::api::Snapshot {
                    indexers: std::collections::HashMap::from([(
                        id,
                        Arc::new(ServerIndexer::with_limits(cfg, limits)),
                    )]),
                }),
                hosts: Default::default(),
                zone: berlin.clone(),
                links: dredgr_server::links::LinkKey::from_bytes([7; dredgr_server::links::KEY_LEN]),
                system: Default::default(),
            });
            let ask = |uri: String| {
                let state = Arc::clone(&state);
                async move {
                    let req = hyper::Request::builder()
                        .uri(&uri)
                        .header("host", "localhost:9696")
                        .body(http_body_util::Empty::<hyper::body::Bytes>::new())
                        .expect("request");
                    let answer = api::handle(state, req).await;
                    let status = answer.status().as_u16();
                    (
                        status,
                        String::from_utf8(answer.into_body().collect().await.expect("body").to_bytes().to_vec())
                            .expect("UTF-8"),
                    )
                }
            };

            let (status, ours) = ask(format!("/{id}/api?t=caps&apikey=k")).await;
            assert_eq!(status, add["caps"]["status"].as_u64().expect("status") as u16, "{name}: caps");
            assert_eq!(
                site.asked.lock().unwrap().first().map(String::as_str),
                add["upstream"][0]["uri"].as_str(),
                "{name}: the caps request"
            );
            let ours = ours.replace(
                &format!("<server title=\"{}\" />", dredgr_server::torznab::SERVER_TITLE),
                "<server title=\"Prowlarr\" />",
            );
            if let Err(first) = crate::corpus::caps_compare(add["caps"]["body"].as_str().expect("caps body"), &ours) {
                panic!("{name}: caps: {first}");
            }

            for c in p["cases"].as_array().expect("cases") {
                cases += 1;
                let label = format!("{name} {}", c["case"].as_str().expect("case"));
                let upstream = c["upstream"].as_array().expect("upstream");
                if !upstream.is_empty() {
                    *site.answers.lock().unwrap() = upstream.iter().map(|u| http_answer(&dir, u)).collect();
                }
                site.asked.lock().unwrap().clear();
                let (status, body) = ask(c["query"].as_str().expect("query").replace("{APIKEY}", "k")).await;
                let asked: Vec<String> = site.asked.lock().unwrap().clone();
                let theirs: Vec<&str> = upstream.iter().filter_map(|u| u["uri"].as_str()).collect();
                assert_eq!(asked, theirs, "{label}: the site's requests");
                assert_eq!(status, c["status"].as_u64().expect("status") as u16, "{label}: status");
                let page = if preset.kind == Kind::Newznab { "nzitems" } else { "tzitems" };
                let theirs: Vec<Item> = c["items"]
                    .as_array()
                    .expect("items")
                    .iter()
                    .map(|i| {
                        i.as_object()
                            .expect("item")
                            .iter()
                            .map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string()))
                            .collect()
                    })
                    .collect();
                // The local site stands in for the preset's: its address in links is the preset's.
                let ours = crate::compare::feed_items(&body.replace(&format!("http://{addr}"), preset.base_url));
                let (theirs, ours) = (by_title(theirs), by_title(ours));
                for (title, pi) in &theirs {
                    match ours.get(title) {
                        None => _ = found.insert(format!("{page}: only prowlarr: {title}")),
                        Some(d) => {
                            for (k, what) in diff_items(pi, d, &clock, 0) {
                                found.insert(format!("{page}: {title}: {k}: {what}"));
                            }
                        }
                    }
                }
                for title in ours.keys().filter(|t| !theirs.contains_key(*t)) {
                    found.insert(format!("{page}: only dredgr: {title}"));
                }
            }
            assert_eq!(site.caps_asked.load(std::sync::atomic::Ordering::SeqCst), 1, "{name}: caps fetches");
        }
        assert_eq!(cases, 126, "21 presets, 6 cases each");
        let declared: BTreeSet<String> = DIFFERENT
            .iter()
            .filter(|(site, _, _)| matches!(*site, "nzitems" | "tzitems"))
            .map(|(site, _, what)| format!("{site}: {what}"))
            .collect();
        let undeclared: Vec<&String> = found.difference(&declared).collect();
        assert!(
            undeclared.is_empty(),
            "differences the Generic replay does not declare:\n{}",
            undeclared.iter().map(|s| format!("  {s}")).collect::<Vec<_>>().join("\n")
        );
        assert!(!found.is_empty(), "the declared item differences of the pages show here too");
    }
}
