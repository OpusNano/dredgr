//! `cargo xtask compare newznab`: how the pinned Prowlarr runs its Generic Torznab and Generic
//! Newznab indexers, recorded as golden data for dredgr's own.
//!
//! Mock sites serve Torznab and Newznab APIs: the mock's generated Torznab feed (150 items, paged
//! by `offset` and `limit`) and fixed caps and feeds from `rig/pages/` (`tzcaps-*`, `nzcaps-*`,
//! `tz-*`, `nz-*`, `nzerr-*`): caps that support more or less, custom categories, items with
//! every field and its edges, whole-feed failures, error documents and HTTP failures. Prowlarr
//! gets one indexer per site and answers a query matrix; the mock records what it sent upstream
//! and what it was answered.
//!
//! Written to `verify/golden/<prowlarr>/newznab/`: `add-<site>.json` (the indexer's settings,
//! the requests of adding it, Prowlarr's caps for it), `<site>-<case>.json` (the app's request,
//! Prowlarr's status, headers and items, the upstream requests and their answers; answer bodies
//! in `bodies/<sha1>`, shared between cases). `cargo test` replays the Torznab ones through
//! dredgr's engine ([`replay`]). Nothing here leaves loopback; the run happens
//! inside the rig namespace.
//!
//! `COMPARE_ONLY=a,b`: only the sites whose names start with one of these, nothing written; the
//! summary is printed either way.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::compare::{api, encode, feed_items, kept_headers, matrix, mock, scrub_key};
use crate::http::{self, Reply};
use crate::rig;

const HOST_SPACING: Duration = Duration::from_millis(2100);

/// The API key the sites that want one are given: not a secret, the mock checks nothing.
const SITE_KEY: &str = "dredgrfakekey";

/// Query cases beyond the matrix of `cargo xtask compare`: paging as the apps page (the site
/// pages itself here), ids alone, `season=0`, `+` in a term, two categories.
fn extra_cases() -> Vec<(&'static str, Vec<(&'static str, &'static str)>)> {
    vec![
        ("page-1", vec![("t", "search"), ("q", "x"), ("offset", "0"), ("limit", "100")]),
        ("page-2", vec![("t", "search"), ("q", "x"), ("offset", "100"), ("limit", "100")]),
        ("page-3", vec![("t", "search"), ("q", "x"), ("offset", "200"), ("limit", "100")]),
        ("rss-page-2", vec![("t", "search"), ("offset", "100"), ("limit", "100")]),
        ("tv-page-2", vec![("t", "tvsearch"), ("q", "The Show"), ("season", "1"), ("offset", "100"), ("limit", "100")]),
        ("offset-only", vec![("t", "search"), ("q", "x"), ("offset", "100")]),
        ("limit-above", vec![("t", "search"), ("q", "x"), ("limit", "500")]),
        ("limit-zero", vec![("t", "search"), ("q", "x"), ("limit", "0")]),
        ("plus", vec![("t", "search"), ("q", "a+b c&d")]),
        ("tv-season0", vec![("t", "tvsearch"), ("q", "x"), ("season", "0"), ("ep", "1")]),
        ("tv-tvmaze-rid", vec![("t", "tvsearch"), ("tvmazeid", "82"), ("rid", "24493"), ("season", "1"), ("ep", "2")]),
        ("tv-tmdb", vec![("t", "tvsearch"), ("q", "x"), ("tmdbid", "1399"), ("season", "1")]),
        ("movie-tmdb-only", vec![("t", "movie"), ("tmdbid", "603")]),
        ("movie-imdb-tt", vec![("t", "movie"), ("q", "x"), ("imdbid", "tt0133093")]),
        ("music-artist-only", vec![("t", "music"), ("artist", "An Artist")]),
        ("book-author-only", vec![("t", "book"), ("author", "An Author")]),
        ("cat-two", vec![("t", "search"), ("q", "x"), ("cat", "5000,2000")]),
        ("cat-sub-only", vec![("t", "tvsearch"), ("q", "x"), ("cat", "5040")]),
        ("cat-anime", vec![("t", "search"), ("q", "x"), ("cat", "5070")]),
        ("cat-other", vec![("t", "search"), ("q", "x"), ("cat", "8000")]),
        ("cat-site-custom", vec![("t", "search"), ("q", "x"), ("cat", "100001")]),
        ("maxage", vec![("t", "search"), ("q", "x"), ("maxage", "10")]),
    ]
}

/// The cases a caps variant answers: every search mode with and without ids, categories, limits.
const CAPS_CASES: &[&str] = &[
    "rss",
    "keyword",
    "tv-episode",
    "tv-season",
    "tv-ids-only",
    "tv-tvmaze-rid",
    "tv-tmdb",
    "tv-season0",
    "movie-ids",
    "movie-keyword",
    "movie-tmdb-only",
    "movie-imdb-tt",
    "music-keyword",
    "music-artist-only",
    "book-keyword",
    "book-author-only",
    "cat-parent",
    "cat-child",
    "cat-two",
    "cat-custom",
    "cat-unmapped",
    "limit",
    "rss-limit-below",
    "limit-above",
    "page-2",
];

/// A whole-feed or failure mode: RSS, then a keyword search straight after (the back-off answer
/// when the first failed).
const FAIL_CASES: &[&str] = &["rss", "keyword"];

struct Site {
    name: String,
    /// Prowlarr's implementation: `Torznab` or `Newznab`.
    implementation: &'static str,
    url: String,
    api_key: Option<&'static str>,
    additional: Option<&'static str>,
    /// The mock site while searched, and while Prowlarr adds the indexer when that differs (a
    /// failing feed would fail the add-time test).
    mock: Value,
    add_mock: Option<Value>,
    caps_page: Option<String>,
    cases: Vec<&'static str>,
    prowlarr_id: u64,
    add_error: Option<String>,
}

pub(crate) fn page(name: &str) -> String {
    std::fs::read_to_string(rig::root().join(format!("rig/pages/{name}")))
        .unwrap_or_else(|e| panic!("rig/pages/{name}: {e}"))
}

/// A fixed answer for every request but caps.
pub(crate) fn answer(status: u16, content_type: &str, body: &str) -> Value {
    json!({"status": status, "content_type": content_type, "body": body})
}

pub(crate) const RSS: &str = "application/rss+xml; charset=utf-8";

/// A mock site serving fixed caps (`rig/pages/<caps>`) at `api?t=caps` and `feed` to every other
/// request.
pub(crate) fn fixed_mock(caps: &str, key: Option<&str>, feed: &Value) -> Value {
    let query = match key {
        Some(k) => format!("t=caps&apikey={k}"),
        None => "t=caps".to_string(),
    };
    json!({"kind": "xml", "total": 0, "record": true,
        "routes": [{"path": "api", "query": query, "content_type": "application/xml", "body": page(caps)}],
        "fallback": feed})
}

fn sites() -> Vec<Site> {
    let mut out = Vec::new();
    let mut n = 0u32;
    let mut add = |name: &str,
                   implementation: &'static str,
                   key: Option<&'static str>,
                   additional: Option<&'static str>,
                   mock: Value,
                   add_mock: Option<Value>,
                   caps_page: Option<&str>,
                   cases: Vec<&'static str>| {
        n += 1;
        out.push(Site {
            name: name.to_string(),
            implementation,
            url: format!("http://127.0.6.{n}:{}/site/{name}", rig::MOCK_PORT),
            api_key: key,
            additional,
            mock,
            add_mock,
            caps_page: caps_page.map(str::to_string),
            cases,
            prowlarr_id: 0,
            add_error: None,
        });
    };
    let all_cases: Vec<&'static str> =
        matrix().into_iter().map(|(c, _)| c).chain(extra_cases().into_iter().map(|(c, _)| c)).collect();

    add("tzfull", "Torznab", None, None, json!({"kind": "xml", "total": 150, "record": true}), None, None, all_cases);

    let small = answer(200, RSS, &page("tz-small.xml"));
    for (name, caps, key, additional) in [
        ("tzcapsmin", "tzcaps-minimal.xml", None, None),
        ("tzcapsall", "tzcaps-all.xml", Some(SITE_KEY), Some("&dredgr=1&x=a%20b")),
        ("tzcapsnosearch", "tzcaps-nosearch.xml", None, None),
        ("tzcapstvnoq", "tzcaps-tvnoq.xml", None, None),
        ("tzcapsbig", "tzcaps-big.xml", None, None),
    ] {
        add(name, "Torznab", key, additional, fixed_mock(caps, key, &small), None, Some(caps), CAPS_CASES.to_vec());
    }
    let custom = answer(200, RSS, &page("tz-customcats.xml"));
    add(
        "tzcustom",
        "Torznab",
        None,
        None,
        fixed_mock("tzcaps-custom.xml", None, &custom),
        None,
        Some("tzcaps-custom.xml"),
        vec![
            "rss",
            "keyword",
            "cat-parent",
            "cat-child",
            "cat-two",
            "cat-anime",
            "cat-other",
            "cat-site-custom",
            "cat-custom",
            "cat-unmapped",
            "tv-episode",
            "movie-keyword",
        ],
    );
    let caps_default = "tzcaps-all.xml";
    let items = answer(200, RSS, &page("tz-items.xml"));
    add(
        "tzitems",
        "Torznab",
        None,
        None,
        fixed_mock(caps_default, None, &items),
        None,
        Some(caps_default),
        vec!["rss", "keyword"],
    );

    let bom = format!("\u{feff}{}", page("tz-small.xml"));
    let tz_fail: Vec<(&str, Value, Option<&'static str>)> = vec![
        ("tznopubdate", answer(200, RSS, &page("tz-nopubdate.xml")), None),
        ("tznzbonly", answer(200, RSS, &page("tz-nzbonly.xml")), None),
        ("tzemptychannel", answer(200, RSS, &page("tz-emptychannel.xml")), None),
        ("tzerr100", answer(200, "application/xml", &page("nzerr-100.xml")), None),
        ("tzerr101", answer(200, "application/xml", &page("nzerr-101.xml")), None),
        ("tzerrlimit", answer(200, "application/xml", &page("nzerr-limit.xml")), None),
        ("tzerr201", answer(200, "application/xml", &page("nzerr-201.xml")), None),
        ("tzerrmissing", answer(200, "application/xml", &page("nzerr-missing.xml")), None),
        ("tzerrmissingkey", answer(200, "application/xml", &page("nzerr-missing.xml")), Some(SITE_KEY)),
        ("tzerr900", answer(200, "application/xml", &page("nzerr-900.xml")), None),
        ("tzerrinchannel", answer(200, RSS, &page("nzerr-inchannel.xml")), None),
        ("tzhttp500xml", answer(500, "application/xml", &page("tz-small.xml")), None),
        ("tzhttp500err", answer(500, "application/xml", &page("nzerr-900.xml")), None),
        ("tzhttp500html", answer(500, "text/html; charset=utf-8", "<html><body>Internal error</body></html>"), None),
        ("tzhttp404", answer(404, "text/plain", "not found"), None),
        (
            "tzhtml200",
            answer(
                200,
                "text/html; charset=utf-8",
                "<html><body><form action=\"login.php\">Log in</form></body></html>",
            ),
            None,
        ),
        ("tzgarbage", answer(200, RSS, "not xml at all <<< &&&"), None),
        ("tzemptybody", answer(200, RSS, ""), None),
        ("tzbom", answer(200, RSS, &bom), None),
        ("tzjson", answer(200, "application/json", "{\"error\": \"Request limit reached\"}"), None),
    ];
    for (name, feed, key) in tz_fail {
        add(
            name,
            "Torznab",
            key,
            None,
            fixed_mock(caps_default, key, &feed),
            Some(fixed_mock(caps_default, key, &small)),
            Some(caps_default),
            FAIL_CASES.to_vec(),
        );
    }
    let mut limited = answer(429, "text/plain", "slow down");
    limited["headers"] = json!([["Retry-After", "120"]]);
    add(
        "tzhttp429",
        "Torznab",
        None,
        None,
        fixed_mock(caps_default, None, &limited),
        Some(fixed_mock(caps_default, None, &small)),
        Some(caps_default),
        FAIL_CASES.to_vec(),
    );

    let nz_items = answer(200, RSS, &page("nz-items.xml"));
    add(
        "nzitems",
        "Newznab",
        Some(SITE_KEY),
        None,
        fixed_mock("nzcaps-main.xml", Some(SITE_KEY), &nz_items),
        None,
        Some("nzcaps-main.xml"),
        vec![
            "rss",
            "keyword",
            "tv-episode",
            "tv-tvmaze-rid",
            "movie-ids",
            "cat-parent",
            "cat-child",
            "limit",
            "page-2",
            "plus",
            "tv-season0",
        ],
    );
    let nz_fail: Vec<(&str, Value, Option<&'static str>)> = vec![
        ("nztorrentonly", answer(200, RSS, &page("nz-torrentonly.xml")), Some(SITE_KEY)),
        ("nzerr100", answer(200, "application/xml", &page("nzerr-100.xml")), Some(SITE_KEY)),
        ("nzerrlimit", answer(200, "application/xml", &page("nzerr-limit.xml")), Some(SITE_KEY)),
        ("nzerrapikey", answer(200, "application/xml", &page("nzerr-apikey.xml")), None),
        ("nzerrmissing", answer(200, "application/xml", &page("nzerr-missing.xml")), None),
        ("nzerr201", answer(200, "application/xml", &page("nzerr-201.xml")), Some(SITE_KEY)),
    ];
    let nz_small = answer(200, RSS, &page("nz-items.xml"));
    for (name, feed, key) in nz_fail {
        add(
            name,
            "Newznab",
            key,
            None,
            fixed_mock("nzcaps-main.xml", key, &feed),
            Some(fixed_mock("nzcaps-main.xml", key, &nz_small)),
            Some("nzcaps-main.xml"),
            FAIL_CASES.to_vec(),
        );
    }
    out
}

/// The schema item of Prowlarr's generic indexer of this implementation, filled in for a site.
fn indexer_item(schema: &[Value], s: &Site) -> Value {
    generic_item(schema, s.implementation, &s.name, &s.url, s.api_key, s.additional)
}

/// The schema item of Prowlarr's generic indexer `implementation` (`Torznab`, `Newznab`) for a
/// site called `name` at `url`.
pub(crate) fn generic_item(
    schema: &[Value],
    implementation: &str,
    name: &str,
    url: &str,
    api_key: Option<&str>,
    additional: Option<&str>,
) -> Value {
    let generic = format!("Generic {implementation}");
    let candidates: Vec<&Value> = schema.iter().filter(|i| i["implementation"] == implementation).collect();
    assert!(!candidates.is_empty(), "no {implementation} in Prowlarr's schema");
    // The generic preset, when the schema lists presets; else the implementation's own item.
    let mut item = candidates
        .iter()
        .find_map(|i| i["presets"].as_array().and_then(|p| p.iter().find(|p| p["name"] == generic.as_str())).cloned())
        .or_else(|| candidates.iter().find(|i| i["name"] == generic.as_str()).map(|i| (*i).clone()))
        .unwrap_or_else(|| candidates[0].clone());
    item["enable"] = json!(true);
    item["appProfileId"] = json!(1);
    item["priority"] = json!(25);
    item["name"] = json!(name);
    for field in item["fields"].as_array_mut().expect("fields") {
        match field["name"].as_str().unwrap_or("") {
            "baseUrl" => field["value"] = json!(url),
            "apiPath" => field["value"] = json!("/api"),
            "apiKey" => field["value"] = json!(api_key.unwrap_or("")),
            "additionalParameters" => field["value"] = json!(additional.unwrap_or("")),
            _ => {}
        }
    }
    item
}

fn add_indexer(key: &str, schema: &[Value], s: &Site) -> Result<u64, String> {
    let item = indexer_item(schema, s);
    let r = api(key, "POST", "/api/v1/indexer?forceSave=true", Some(&item.to_string()));
    if r.status == 400 {
        let v = r.json();
        let message = v[0]["errorMessage"].as_str().unwrap_or(&r.body).to_string();
        let detail = v[0]["detailedDescription"].as_str().unwrap_or("").to_string();
        return Err(if detail.is_empty() { message } else { format!("{message} [{detail}]") });
    }
    assert_eq!(r.status, 201, "adding {} failed: {} {:.600}", s.name, r.status, r.body);
    Ok(r.json()["id"].as_u64().expect("indexer id"))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Upstream requests of one site from the mock's log, with the answers: bodies go to
/// `bodies/<sha1>` (when writing), the document keeps the file name.
pub(crate) fn upstream_of(log: &[Value], site: &str, bodies: Option<&Path>) -> Vec<Value> {
    log.iter()
        .filter(|e| e["site"] == site)
        .map(|e| {
            let body = e["resp_body"].as_str().unwrap_or("");
            let latin1 = e["resp_body_latin1"] == true;
            let bytes: Vec<u8> = if latin1 { body.chars().map(|c| c as u32 as u8).collect() } else { body.as_bytes().to_vec() };
            let name = hex(&dredgr_engine::sha1::sha1(&bytes));
            if let Some(dir) = bodies {
                let path = dir.join(&name);
                if !path.exists() {
                    std::fs::write(&path, &bytes).expect("write body");
                }
            }
            let content_type = e["resp_headers"].as_array().and_then(|h| h.iter().find(|kv| kv[0] == "content-type")).map(|kv| kv[1].clone()).unwrap_or(Value::Null);
            let extra: Vec<Value> = e["resp_headers"].as_array().map(|h| h.iter().filter(|kv| kv[0] == "retry-after").cloned().collect()).unwrap_or_default();
            json!({
                "method": e["method"],
                "uri": e["uri"],
                "headers": e["headers"].as_array().map(|h| h.iter().filter(|kv| !matches!(kv[0].as_str(), Some("traceparent" | "user-agent" | "host"))).cloned().collect::<Vec<_>>()),
                "status": e["status"],
                "content_type": content_type,
                "response_headers": extra,
                "body_file": format!("bodies/{name}"),
                "body_bytes": bytes.len(),
            })
        })
        .collect()
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let mut sites = sites();
    let only: Option<Vec<String>> =
        std::env::var("COMPARE_ONLY").ok().map(|v| v.split(',').map(str::to_string).collect());
    if let Some(only) = &only {
        sites.retain(|s| only.iter().any(|o| s.name.starts_with(o.as_str())));
        assert!(!sites.is_empty(), "COMPARE_ONLY matches no site");
        eprintln!("COMPARE_ONLY: {} sites, nothing written", sites.len());
    }
    let write = only.is_none();
    let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/newznab"));
    let bodies = dir.join("bodies");
    if write {
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&bodies).expect("golden dir");
    }
    let bodies_dir = write.then_some(bodies.as_path());
    let save = |name: &str, doc: &Value| {
        if write {
            std::fs::write(dir.join(format!("{name}.json")), serde_json::to_string_pretty(doc).expect("json") + "\n")
                .expect("write golden");
        }
    };
    for s in &sites {
        let r = mock(
            "PUT",
            &format!("/__mock/sites/{}", s.name),
            Some(&s.add_mock.as_ref().unwrap_or(&s.mock).to_string()),
        );
        assert_eq!(r.status, 200, "mock rejected site {}: {}", s.name, r.body);
    }

    let data = rig::run_dir().join("prowlarr-newznab");
    let _ = std::fs::remove_dir_all(&data);
    let prowlarr = rig::start_prowlarr_at(&data);
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let key = prowlarr.key.clone();
    let schema = api(&key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    let mut summary: Vec<String> = Vec::new();

    for s in &mut sites {
        mock("DELETE", "/__mock/log", None);
        let added = add_indexer(&key, &schema, s);
        // Adding tests the indexer with requests of its own; let them finish.
        std::thread::sleep(Duration::from_millis(300));
        let log = mock("GET", "/__mock/log", None).json().as_array().cloned().unwrap_or_default();
        let upstream = upstream_of(&log, &s.name, bodies_dir);
        let mut doc = json!({
            "prowlarr": version,
            "site": s.name,
            "implementation": s.implementation,
            "settings": {"baseUrl": s.url, "apiPath": "/api", "apiKey": s.api_key, "additionalParameters": s.additional},
            "caps_page": s.caps_page,
            "upstream": upstream,
        });
        match added {
            Ok(id) => {
                s.prowlarr_id = id;
                let reply = http::get(&rig::prowlarr_url(&format!("/{id}/api?t=caps&apikey={key}")), 30)
                    .unwrap_or_else(|e| panic!("caps of {}: {e}", s.name));
                doc["indexer_id"] = json!(id);
                doc["caps"] = json!({"status": reply.status, "headers": kept_headers(&reply), "body": scrub_key(&reply.body, &key)});
                let item = api(&key, "GET", &format!("/api/v1/indexer/{id}"), None).json();
                doc["stored"] = json!({
                    "protocol": item["protocol"],
                    "privacy": item["privacy"],
                    "supportsPagination": item["supportsPagination"],
                    "capabilities": item["capabilities"],
                });
                summary.push(format!(
                    "{:<16} added as {id}; add sent {}",
                    s.name,
                    upstream
                        .iter()
                        .map(|u| u["uri"].as_str().unwrap_or("").to_string())
                        .collect::<Vec<_>>()
                        .join(" | ")
                ));
            }
            Err(e) => {
                summary.push(format!("{:<16} NOT added: {e}", s.name));
                doc["add_error"] = json!(e);
                s.add_error = Some(e);
            }
        }
        save(&format!("add-{}", s.name), &doc);
    }
    std::thread::sleep(HOST_SPACING);
    for s in sites.iter().filter(|s| s.add_mock.is_some()) {
        let r = mock("PUT", &format!("/__mock/sites/{}", s.name), Some(&s.mock.to_string()));
        assert_eq!(r.status, 200, "mock rejected site {}: {}", s.name, r.body);
    }

    let cases: HashMap<&str, Vec<(&str, &str)>> = matrix().into_iter().chain(extra_cases()).collect();
    let order: Vec<&str> =
        matrix().into_iter().map(|(c, _)| c).chain(extra_cases().into_iter().map(|(c, _)| c)).collect();
    let mut last_hit: HashMap<u64, Instant> = HashMap::new();
    let mut by_site: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut n_cases = 0;
    for case in &order {
        let params = &cases[case];
        for s in &sites {
            if s.add_error.is_some() || !s.cases.contains(case) {
                continue;
            }
            if let Some(last) = last_hit.get(&s.prowlarr_id)
                && last.elapsed() < HOST_SPACING
            {
                std::thread::sleep(HOST_SPACING - last.elapsed());
            }
            n_cases += 1;
            mock("DELETE", "/__mock/log", None);
            let query = format!("/{}/api?{}&extended=1&apikey={{APIKEY}}", s.prowlarr_id, encode(params));
            let started = Instant::now();
            let reply: Reply = http::get(&rig::prowlarr_url(&query.replace("{APIKEY}", &key)), 120)
                .unwrap_or_else(|e| panic!("{case} on {}: {e}", s.name));
            let elapsed_ms = started.elapsed().as_millis() as u64;
            last_hit.insert(s.prowlarr_id, Instant::now());
            let log = mock("GET", "/__mock/log", None).json().as_array().cloned().unwrap_or_default();
            let upstream = upstream_of(&log, &s.name, bodies_dir);
            let items = if reply.status == 200 { feed_items(&reply.body) } else { Vec::new() };
            let body = scrub_key(&reply.body, &key);
            let mut doc = json!({
                "prowlarr": version,
                "site": s.name,
                "implementation": s.implementation,
                "case": case,
                "params": params.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
                "query": query,
                "status": reply.status,
                "headers": kept_headers(&reply),
                "elapsed_ms": elapsed_ms,
                // The replay's clock (`maxage` drops releases by it); older recordings lack it.
                "now": http::now_us() / 1_000_000,
                "upstream": upstream,
                "items": items,
            });
            let large_and_alike = s.name == "tzfull" && reply.status == 200;
            if !large_and_alike {
                doc["body"] = json!(body);
            }
            save(&format!("{}-{case}", s.name), &doc);
            let sent: Vec<String> = upstream.iter().map(|u| u["uri"].as_str().unwrap_or("").to_string()).collect();
            let what = if reply.status == 200 {
                format!("{} items", items.len())
            } else {
                format!("{:.160}", body.replace('\n', " "))
            };
            by_site.entry(s.name.clone()).or_default().push(format!(
                "  {case:<18} {} {what}\n      upstream: {}",
                reply.status,
                if sent.is_empty() { "none".into() } else { sent.join(" | ") }
            ));
        }
    }

    println!("compare newznab: {} sites, {n_cases} cases against Prowlarr {version}\n", sites.len());
    for line in &summary {
        println!("{line}");
    }
    for (site, lines) in &by_site {
        println!("\n{site}");
        for l in lines {
            println!("{l}");
        }
    }
    if write {
        println!("\nProwlarr's answers are in {}", dir.display());
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every recorded case names its site and case, and every answer it refers to is kept: the
    /// goldens must replay without the mock (dredgr's side).
    #[test]
    fn goldens_are_complete() {
        let version = rig::pin("PROWLARR_VERSION");
        let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/newznab"));
        let mut docs = 0;
        for entry in std::fs::read_dir(&dir).expect("newznab goldens") {
            let path = entry.expect("entry").path();
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let doc: Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("read")).expect("json");
            assert_eq!(doc["prowlarr"], version.as_str(), "{}", path.display());
            assert!(doc["site"].is_string() && doc["implementation"].is_string(), "{}", path.display());
            for u in doc["upstream"].as_array().expect("upstream") {
                let file = dir.join(u["body_file"].as_str().expect("body_file"));
                let len = std::fs::metadata(&file)
                    .unwrap_or_else(|e| panic!("{}: {}: {e}", path.display(), file.display()))
                    .len();
                assert_eq!(len, u["body_bytes"].as_u64().expect("body_bytes"), "{}", file.display());
            }
            docs += 1;
        }
        assert!(docs >= 289, "{docs} golden documents in {}", dir.display());
    }
}

/// Replays Prowlarr's recorded Generic Torznab answers through dredgr's engine
/// (`dredgr_engine::newznab`): each site's caps as the site sent them, then every case's
/// request and the site's answer to it. The request dredgr would send must be Prowlarr's, the
/// feed it writes must hold Prowlarr's items, and a failure must be one, of the same kind (an
/// hour's back-off for a request limit). The answers Prowlarr gives from back-off (no request)
/// are the server's part. Where dredgr differs on purpose the difference is listed in
/// [`replay::DIFFERENT`], each with its entry in `verify/EXPLAINED.toml`; every listed one must
/// occur and nothing else may differ.
#[cfg(test)]
pub(crate) mod replay {
    use std::collections::{BTreeMap, BTreeSet};

    use dredgr_engine::date::{self, Clock, Timestamp};
    use dredgr_engine::definition::Privacy;
    use dredgr_engine::newznab::{Caps, FeedError, Indexer, Protocol, Settings};
    use dredgr_engine::search::Response;
    use serde_json::Value;

    use crate::compare::{CentralEurope, Item, diff_items, dredgr_items_of, query_from};
    use crate::rig;

    /// The deliberate differences, as the replay reports them: (site, cases, what), each
    /// reported as `<site>-<case>: <what>` for every case listed. Each has its entry in
    /// `verify/EXPLAINED.toml`.
    pub(crate) const DIFFERENT: &[(&str, &[&str], &str)] = &[
        // A search term the site cannot take (`search available="no"`, no id that makes it a
        // mode search): answered empty without asking, where Prowlarr drops the term and answers
        // the latest releases as if they matched.
        (
            "tzcapsnosearch",
            &["cat-child"],
            "request: prowlarr /site/tzcapsnosearch/api?t=search&extended=1&cat=5040 | dredgr none",
        ),
        (
            "tzcapsnosearch",
            &["cat-parent", "cat-two"],
            "request: prowlarr /site/tzcapsnosearch/api?t=search&extended=1&cat=5040,5000 | dredgr none",
        ),
        (
            "tzcapsnosearch",
            &["keyword", "movie-keyword"],
            "request: prowlarr /site/tzcapsnosearch/api?t=search&extended=1 | dredgr none",
        ),
        (
            "tzcapsnosearch",
            &["limit"],
            "request: prowlarr /site/tzcapsnosearch/api?t=search&extended=1&limit=50&offset=0 | dredgr none",
        ),
        (
            "tzcapsnosearch",
            &["limit-above"],
            "request: prowlarr /site/tzcapsnosearch/api?t=search&extended=1&limit=500 | dredgr none",
        ),
        (
            "tzcapsnosearch",
            &["page-2"],
            "request: prowlarr /site/tzcapsnosearch/api?t=search&extended=1&limit=100&offset=100 | dredgr none",
        ),
        (
            "tzcapsnosearch",
            &["cat-parent", "cat-two", "keyword", "limit", "limit-above", "movie-keyword", "page-2"],
            "dredgr answers empty without asking, Prowlarr answered 1 items",
        ),
        // A standard category the caps do not list is kept (Prowlarr drops the release; caps
        // without categories answer nothing at all).
        ("tzcapsmin", Q_CASES, "only dredgr: Small One S01E02"),
        ("tzcapsmin", Q_CASES, "only dredgr: Small Two 2024"),
        ("tzcapsbig", Q_CASES, "only dredgr: Small Two 2024"),
        ("tzcapsbig", &["cat-two"], "only dredgr: Small Two 2024"),
        ("tzcapsnosearch", &["rss", "rss-limit-below", "tv-season", "tv-season0"], "only dredgr: Small Two 2024"),
        // An IMDb id with its `tt` is read (written as Prowlarr writes ids: `imdb`, 7 digits).
        (
            "tzitems",
            &["rss", "keyword"],
            "01 Every.Field.S01E02.1080p.WEB.h264-GRP: attr:imdb: prowlarr None | dredgr Some(\"0944947\")",
        ),
        (
            "tzitems",
            &["rss", "keyword"],
            "01 Every.Field.S01E02.1080p.WEB.h264-GRP: order: prowlarr Some(\"title description guid prowlarrindexer comments pubDate size link category category category category enclosure attr:category attr:category attr:category attr:category attr:tag attr:tag attr:tag attr:language attr:language attr:genre attr:rageid attr:tvdbid attr:tmdbid attr:traktid attr:tvmazeid attr:seeders attr:files attr:grabs attr:peers attr:infohash attr:downloadvolumefactor attr:uploadvolumefactor attr:coverurl\") | dredgr Some(\"title description guid prowlarrindexer comments pubDate size link category category category category enclosure attr:category attr:category attr:category attr:category attr:tag attr:tag attr:tag attr:language attr:language attr:genre attr:rageid attr:tvdbid attr:imdb attr:tmdbid attr:traktid attr:tvmazeid attr:seeders attr:files attr:grabs attr:peers attr:infohash attr:downloadvolumefactor attr:uploadvolumefactor attr:coverurl\")",
        ),
        // A `+` in the term is a space, not `%20` sent as text.
        (
            "tzfull",
            &["plus"],
            "request: prowlarr /site/tzfull/api?t=search&extended=1&q=a%2520b+c%26d | dredgr /site/tzfull/api?t=search&extended=1&q=a+b+c%26d",
        ),
        (
            "tzfull",
            &["path-chars"],
            "request: prowlarr /site/tzfull/api?t=search&extended=1&q=a+b%2Cc%26d%27e%2520f~g!h*i(j)k%24l%3Bm%3An%40o%3Dp%5Bq%5Dr%2Fs%3Ft%23u%25v+%C3%9C%E2%82%AC | dredgr /site/tzfull/api?t=search&extended=1&q=a+b%2Cc%26d%27e+f~g!h*i(j)k%24l%3Bm%3An%40o%3Dp%5Bq%5Dr%2Fs%3Ft%23u%25v+%C3%9C%E2%82%AC",
        ),
        // Never an nzb as the torrent; an enclosure without a type is the torrent, with its length.
        ("tzitems", &["rss", "keyword"], "only prowlarr: 17 Usenet enclosure among torrents"),
        (
            "tzitems",
            &["rss", "keyword"],
            "19 Enclosure without a type: enclosure: prowlarr Some(\"length=0 type=application/x-bittorrent\") | dredgr Some(\"length=19000 type=application/x-bittorrent\")",
        ),
        (
            "tzitems",
            &["rss", "keyword"],
            "19 Enclosure without a type: size: prowlarr Some(\"0\") | dredgr Some(\"19000\")",
        ),
        // RFC 822's zone names: `EST` is -05:00.
        (
            "tzitems",
            &["rss", "keyword"],
            "11 Date named zone EST: pubDate: prowlarr Some(\"Tue, 10 Nov 2026 10:00:00 +0000\") (Some(1794304800)) | dredgr Some(\"Tue, 10 Nov 2026 16:00:00 +0100\") (Some(1794322800))",
        ),
        // A magnet's info hash is kept.
        (
            "tzitems",
            &["rss", "keyword"],
            "04 Magnet only: attr:infohash: prowlarr Some(\"\") | dredgr Some(\"0123456789abcdef0123456789abcdef01234567\")",
        ),
        // Newznab's `attr` elements in a Torznab feed are read (Prowlarr drops the item: its
        // category is in one).
        ("tzitems", &["rss", "keyword"], "only dredgr: 24 Newznab attributes in a Torznab feed"),
        // Generic Newznab: an IMDb id with its `tt` is read.
        (
            "nzitems",
            NZ_ALL,
            "08 Size not a number, imdb with tt: newznab:attr:imdb: prowlarr None | dredgr Some(\"0133093\")",
        ),
        (
            "nzitems",
            NZ_ALL,
            "08 Size not a number, imdb with tt: order: prowlarr Some(\"title description guid prowlarrindexer pubDate size link category category enclosure newznab:attr:category newznab:attr:category newznab:attr:genre newznab:attr:files newznab:attr:grabs\") | dredgr Some(\"title description guid prowlarrindexer pubDate size link category category enclosure newznab:attr:category newznab:attr:category newznab:attr:genre newznab:attr:imdb newznab:attr:files newznab:attr:grabs\")",
        ),
        // A `+` in the term is a space.
        (
            "nzitems",
            &["plus"],
            "request: prowlarr /site/nzitems/api?t=search&extended=1&apikey=dredgrfakekey&q=a%2520b+c%26d | dredgr /site/nzitems/api?t=search&extended=1&apikey=dredgrfakekey&q=a+b+c%26d",
        ),
        // Torznab's `attr` elements in a Newznab feed are read (Prowlarr drops the item: its
        // category is in one), as Newznab's are in a Torznab feed.
        ("nzitems", NZ_ALL, "only dredgr: 10 Torznab attributes in a Newznab feed"),
        // A byte order mark is read past (as for definitions).
        ("tzbom", &["rss"], "Prowlarr failed, dredgr read 2 releases"),
        // A page that is not RSS (a login page) is a failure, not an empty answer.
        (
            "tzhtml200",
            &["rss", "keyword"],
            "Prowlarr answered, dredgr failed: the answer is not a Torznab document: <html> instead of <rss>",
        ),
    ];

    /// The `nzitems` cases whose answer holds every item (no categories asked for).
    const NZ_ALL: &[&str] = &["keyword", "limit", "page-2", "plus", "rss", "tv-season0"];

    /// The cases of a caps variant that reach the site with a feed to read.
    const Q_CASES: &[&str] = &[
        "keyword",
        "limit",
        "limit-above",
        "movie-keyword",
        "page-2",
        "rss",
        "rss-limit-below",
        "tv-season",
        "tv-season0",
    ];

    fn body(dir: &std::path::Path, u: &Value) -> Vec<u8> {
        std::fs::read(dir.join(u["body_file"].as_str().expect("body_file"))).expect("body")
    }

    fn response(dir: &std::path::Path, u: &Value) -> Response {
        let mut headers = Vec::new();
        if let Some(ct) = u["content_type"].as_str() {
            headers.push(("content-type".to_string(), ct.to_string()));
        }
        for h in u["response_headers"].as_array().into_iter().flatten() {
            headers.push((h[0].as_str().unwrap_or("").to_string(), h[1].as_str().unwrap_or("").to_string()));
        }
        Response { status: u["status"].as_u64().expect("status") as u16, headers, body: body(dir, u) }
    }

    fn path_of(url: &str) -> String {
        url.splitn(4, '/').nth(3).map(|rest| format!("/{rest}")).unwrap_or_default()
    }

    /// Items by title, the n-th of a title as `title #n`.
    pub(crate) fn by_title(items: Vec<Item>) -> BTreeMap<String, Item> {
        let mut out = BTreeMap::new();
        for i in items {
            let title = i.get("title").cloned().unwrap_or_default();
            let mut key = title.clone();
            let mut n = 1;
            while out.contains_key(&key) {
                n += 1;
                key = format!("{title} #{n}");
            }
            out.insert(key, i);
        }
        out
    }

    /// The recorded documents, by name (`add-<site>`, `<site>-<case>`), and their directory.
    fn goldens() -> (std::path::PathBuf, Vec<(String, Value)>) {
        let version = rig::pin("PROWLARR_VERSION");
        let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/newznab"));
        let mut docs: Vec<(String, Value)> = Vec::new();
        for entry in std::fs::read_dir(&dir).expect("newznab goldens") {
            let path = entry.expect("entry").path();
            if path.extension().is_some_and(|e| e == "json") {
                let name = path.file_stem().unwrap().to_string_lossy().into_owned();
                docs.push((name, serde_json::from_str(&std::fs::read_to_string(&path).expect("read")).expect("json")));
            }
        }
        docs.sort_by(|a, b| a.0.cmp(&b.0));
        (dir, docs)
    }

    /// Which of Prowlarr's two generic indexers recorded the document.
    fn protocol(d: &Value) -> Protocol {
        match d["implementation"].as_str() {
            Some("Torznab") => Protocol::Torrent,
            Some("Newznab") => Protocol::Usenet,
            other => panic!("implementation {other:?}"),
        }
    }

    /// An add document's settings as Prowlarr was given them.
    fn settings_of(d: &Value) -> Settings {
        let s = &d["settings"];
        let text = |v: &Value| v.as_str().map(str::to_string);
        Settings {
            protocol: protocol(d),
            base_url: text(&s["baseUrl"]).expect("baseUrl"),
            api_path: text(&s["apiPath"]).expect("apiPath"),
            api_key: text(&s["apiKey"]),
            additional: text(&s["additionalParameters"]),
        }
    }

    /// Recorded before the documents carried their clock: 2026-11-15 around 23:25 UTC (the
    /// failures' "disabled till 00:26" local, 60 s after the run's first case).
    fn recorded() -> i64 {
        date::days_from_civil(2026, 11, 15) * 86_400 + 23 * 3600 + 25 * 60
    }

    /// The caps document dredgr answers for each Generic Torznab and Newznab indexer equals
    /// Prowlarr's for it, made from the same site caps (apart from the server title, and custom
    /// categories in dredgr's order, both in `verify/EXPLAINED.toml`).
    #[test]
    fn generic_caps_equal_prowlarrs() {
        let (dir, docs) = goldens();
        let mut n = 0;
        for (name, d) in docs.iter().filter(|(n, _)| n.starts_with("add-")) {
            let req = settings_of(d).caps_request();
            let caps = Caps::parse(&response(&dir, &d["upstream"][0]), &req.url, protocol(d))
                .unwrap_or_else(|e| panic!("{name}: caps: {e}"));
            let mut ours = String::new();
            dredgr_server::torznab::write_torznab_caps(&mut ours, &caps);
            let ours = ours.replace(
                &format!("<server title=\"{}\" />", dredgr_server::torznab::SERVER_TITLE),
                "<server title=\"Prowlarr\" />",
            );
            if let Err(first) = crate::corpus::caps_compare(d["caps"]["body"].as_str().expect("caps body"), &ours) {
                panic!("{name}: {first}");
            }
            n += 1;
        }
        assert!(n >= 36, "{n} Torznab and Newznab caps documents");
    }

    /// A recorded upstream answer as the bytes of an HTTP/1.1 answer.
    pub(crate) fn http_answer(dir: &std::path::Path, u: &Value) -> Vec<u8> {
        let body = body(dir, u);
        let mut head = format!("HTTP/1.1 {} X\r\n", u["status"].as_u64().expect("status"));
        if let Some(ct) = u["content_type"].as_str() {
            head.push_str(&format!("content-type: {ct}\r\n"));
        }
        for h in u["response_headers"].as_array().into_iter().flatten() {
            head.push_str(&format!("{}: {}\r\n", h[0].as_str().unwrap_or(""), h[1].as_str().unwrap_or("")));
        }
        head.push_str(&format!("content-length: {}\r\n\r\n", body.len()));
        let mut out = head.into_bytes();
        out.extend_from_slice(&body);
        out
    }

    /// A local stand-in for one mock site: the caps answer at `t=caps`, and for every other
    /// request the current case's recorded answers in turn (the last one repeated).
    #[derive(Default)]
    pub(crate) struct Site {
        pub(crate) caps: Vec<u8>,
        pub(crate) caps_asked: std::sync::atomic::AtomicUsize,
        pub(crate) answers: std::sync::Mutex<std::collections::VecDeque<Vec<u8>>>,
        /// Request targets, in order.
        pub(crate) asked: std::sync::Mutex<Vec<String>>,
    }

    pub(crate) async fn serve(site: std::sync::Arc<Site>) -> std::net::SocketAddr {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            loop {
                let (mut s, _) = listener.accept().await.expect("accept");
                let site = std::sync::Arc::clone(&site);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        while let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&buf[..end]).into_owned();
                            buf.drain(..end + 4);
                            let target = head.split(' ').nth(1).unwrap_or("").to_string();
                            let answer = if target.contains("t=caps") {
                                site.caps_asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                                site.caps.clone()
                            } else {
                                let mut q = site.answers.lock().unwrap();
                                if q.len() > 1 {
                                    q.pop_front().unwrap()
                                } else {
                                    q.front().cloned().unwrap_or_default()
                                }
                            };
                            site.asked.lock().unwrap().push(target);
                            if s.write_all(&answer).await.is_err() {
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

    /// Differences of the server replay beyond [`DIFFERENT`]'s requests and items: how a whole
    /// answer differs when dredgr reads a feed Prowlarr fails, or fails one Prowlarr reads (each
    /// in `verify/EXPLAINED.toml`), and what follows from that for the next case.
    const SERVER_DIFFERENT: &[(&str, &[&str], &str)] = &[
        // A byte order mark is read past: dredgr answers the feed, so the next search is
        // asked too, where Prowlarr is in back-off.
        ("tzbom", &["rss", "keyword"], "status: prowlarr 429 | dredgr 200"),
        ("tzbom", &["keyword"], "request: prowlarr none | dredgr /site/tzbom/api?t=search&extended=1&q=hello+world"),
        // A page that is not RSS (a login page) is a failure: dredgr answers it with the
        // back-off answer, and the next search from back-off without asking.
        ("tzhtml200", &["rss", "keyword"], "status: prowlarr 200 | dredgr 429"),
        (
            "tzhtml200",
            &["keyword"],
            "request: prowlarr /site/tzhtml200/api?t=search&extended=1&q=hello+world | dredgr none",
        ),
    ];

    /// The recorded cases again, end to end through the server: one Generic Torznab
    /// indexer per site, configured as Prowlarr's was, asked through `api::handle` with the app's
    /// recorded request, against a local site that gives the recorded answers. Checks the caps
    /// fetch (once per site, before the first search), the requests the site got (all attempts),
    /// the answer's status, `Content-Type` and `Retry-After`, the items of the feed dredgr wrote,
    /// and Prowlarr's back-off answers (no request; `Retry-After` counting down from the
    /// failure's). `maxage` cases are left to [`generic_goldens_replay`], which has the recorded
    /// clock; the server has the real one.
    #[tokio::test]
    async fn generic_goldens_through_the_server() {
        use std::sync::Arc;

        use dredgr_server::api::{self, State};
        use dredgr_server::config::{IndexerConfig, TorznabConfig};
        use dredgr_server::indexer::Indexer as ServerIndexer;
        use http_body_util::BodyExt as _;

        let (dir, docs) = goldens();
        let clock_now = recorded();
        let clock = Clock { now: Timestamp(clock_now), zone: &CentralEurope };
        let mut found: BTreeSet<String> = BTreeSet::new();
        let mut cases = 0;
        let mut backoffs = 0;
        // The recording's zone (its "disabled till" times are Central European).
        let berlin = dredgr_server::tz::LocalZone::from_tzif(
            "Europe/Berlin",
            &std::fs::read("/usr/share/zoneinfo/Europe/Berlin").expect("Europe/Berlin zone file"),
        )
        .expect("zone");
        for (_, add) in docs.iter().filter(|(n, _)| n.starts_with("add-")) {
            let name = add["site"].as_str().expect("site");
            let indexer_id = add["indexer_id"].as_u64().expect("indexer_id") as u32;
            let settings = settings_of(add);
            let site = Arc::new(Site { caps: http_answer(&dir, &add["upstream"][0]), ..Site::default() });
            let addr = serve(Arc::clone(&site)).await;
            let path = settings.base_url.splitn(4, '/').nth(3).unwrap_or("");
            // Prowlarr's site host, for links resolved against the request URL.
            let recorded_host = settings.base_url.splitn(4, '/').take(3).collect::<Vec<_>>().join("/");
            let generic = TorznabConfig {
                api_path: settings.api_path.clone(),
                api_key: settings.api_key.clone(),
                additional_parameters: settings.additional.clone(),
            };
            let (torznab, newznab) =
                if settings.protocol == Protocol::Usenet { (None, Some(generic)) } else { (Some(generic), None) };
            let cfg = IndexerConfig {
                id: indexer_id,
                name: name.to_string(),
                definition: None,
                torznab,
                native: None,
                newznab,
                base_url: format!("http://{addr}/{path}"),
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
                        indexer_id,
                        Arc::new(ServerIndexer::with_limits(cfg, limits)),
                    )]),
                }),
                hosts: Default::default(),
                zone: berlin.clone(),
                links: dredgr_server::links::LinkKey::from_bytes([7; dredgr_server::links::KEY_LEN]),
                system: Default::default(),
            });

            // The site's cases as Prowlarr met them: those that reached the site (RSS first),
            // then its back-off answers.
            let prefix = format!("{name}-");
            let mut site_cases: Vec<&(String, Value)> =
                docs.iter().filter(|(n, d)| n.starts_with(&prefix) && d["site"] == name).collect();
            let backoff = |d: &Value| d["upstream"].as_array().is_some_and(Vec::is_empty) && d["status"] != 200;
            site_cases.sort_by_key(|(n, d)| (backoff(d), !n.ends_with("-rss"), n.clone()));
            let mut last_retry: Option<u64> = None;
            for (label, g) in site_cases {
                if g["params"].as_array().expect("params").iter().any(|kv| kv[0] == "maxage") {
                    continue;
                }
                cases += 1;
                let upstream = g["upstream"].as_array().expect("upstream");
                if !upstream.is_empty() {
                    *site.answers.lock().unwrap() = upstream.iter().map(|u| http_answer(&dir, u)).collect();
                }
                site.asked.lock().unwrap().clear();
                let uri = g["query"].as_str().expect("query").replace("{APIKEY}", "k");
                assert!(uri.starts_with(&format!("/{indexer_id}/api?")), "{label}: {uri}");
                let req = hyper::Request::builder()
                    .uri(&uri)
                    .header("host", "localhost:9696")
                    .body(http_body_util::Empty::<hyper::body::Bytes>::new())
                    .expect("request");
                let answer = api::handle(Arc::clone(&state), req).await;
                let status = answer.status().as_u16();
                let header = |n: &str| answer.headers().get(n).and_then(|v| v.to_str().ok()).map(str::to_string);
                let (content_type, retry) =
                    (header("content-type"), header("retry-after").and_then(|v| v.parse::<u64>().ok()));
                let body = String::from_utf8(answer.into_body().collect().await.expect("body").to_bytes().to_vec())
                    .expect("UTF-8");
                let asked: Vec<String> =
                    site.asked.lock().unwrap().iter().filter(|t| !t.contains("t=caps")).cloned().collect();

                let theirs: Vec<&str> = upstream.iter().filter_map(|u| u["uri"].as_str()).collect();
                if theirs.first().copied() != asked.first().map(String::as_str) {
                    found.insert(format!(
                        "{label}: request: prowlarr {} | dredgr {}",
                        theirs.first().unwrap_or(&"none"),
                        asked.first().map_or("none", String::as_str)
                    ));
                } else if theirs.len() != asked.len() {
                    found.insert(format!("{label}: attempts: prowlarr {} | dredgr {}", theirs.len(), asked.len()));
                }

                let p_status = g["status"].as_u64().expect("status") as u16;
                if p_status != status {
                    found.insert(format!("{label}: status: prowlarr {p_status} | dredgr {status}"));
                    continue;
                }
                let p_type = g["headers"]
                    .as_array()
                    .and_then(|h| h.iter().find(|kv| kv[0] == "content-type"))
                    .and_then(|kv| kv[1].as_str());
                if p_type != content_type.as_deref() {
                    found.insert(format!("{label}: content-type: prowlarr {p_type:?} | dredgr {content_type:?}"));
                }
                if status == 429 {
                    let p_retry = g["headers"]
                        .as_array()
                        .and_then(|h| h.iter().find(|kv| kv[0] == "retry-after"))
                        .and_then(|kv| kv[1].as_str())
                        .and_then(|v| v.parse::<u64>().ok());
                    let ok = match (backoff(g), retry, last_retry) {
                        // Prowlarr's back-off answer came seconds after the failure; dredgr's at once.
                        (true, Some(r), Some(last)) => {
                            backoffs += 1;
                            r <= last
                                && r + 2 >= last
                                && body.contains("code=\"429\"")
                                && body.contains("due to recent failures")
                        }
                        (false, Some(r), _) => p_retry.is_some_and(|p| r <= p && r + 2 >= p),
                        _ => false,
                    };
                    if !ok {
                        found.insert(format!(
                            "{label}: retry-after: prowlarr {p_retry:?} | dredgr {retry:?} (after {last_retry:?})"
                        ));
                    }
                    last_retry = retry;
                    continue;
                }
                if status != 200 {
                    continue;
                }
                let theirs: Vec<Item> = g["items"]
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
                // The local site stands in for Prowlarr's: its address in links is Prowlarr's.
                let ours = crate::compare::feed_items(&body.replace(&format!("http://{addr}"), &recorded_host));
                if asked.is_empty() && !upstream.is_empty() && !theirs.is_empty() {
                    found.insert(format!(
                        "{label}: dredgr answers empty without asking, Prowlarr answered {} items",
                        theirs.len()
                    ));
                    continue;
                }
                let (theirs, ours) = (by_title(theirs), by_title(ours));
                for (title, p) in &theirs {
                    match ours.get(title) {
                        None => _ = found.insert(format!("{label}: only prowlarr: {title}")),
                        Some(d) => {
                            for (k, what) in diff_items(p, d, &clock, 0) {
                                found.insert(format!("{label}: {title}: {k}: {what}"));
                            }
                        }
                    }
                }
                for title in ours.keys().filter(|t| !theirs.contains_key(*t)) {
                    found.insert(format!("{label}: only dredgr: {title}"));
                }
            }
            assert_eq!(site.caps_asked.load(std::sync::atomic::Ordering::SeqCst), 1, "{name}: caps fetches");
        }
        assert!(cases >= 252, "{cases} cases");
        assert!(backoffs >= 22, "{backoffs} back-off answers checked (tzbom's is a declared difference)");
        let whole = |what: &str| what.starts_with("Prowlarr failed") || what.starts_with("Prowlarr answered");
        let expected: BTreeSet<String> = DIFFERENT
            .iter()
            .filter(|(_, _, what)| !whole(what))
            .chain(SERVER_DIFFERENT)
            .flat_map(|(site, cases, what)| cases.iter().map(move |c| format!("{site}-{c}: {what}")))
            .collect();
        let unexpected: Vec<&String> = found.difference(&expected).collect();
        let missing: Vec<&String> = expected.difference(&found).collect();
        assert!(
            unexpected.is_empty() && missing.is_empty(),
            "{cases} cases.\nDifferences not declared:\n{}\nDeclared but not found:\n{}",
            unexpected.iter().map(|s| format!("  {s}")).collect::<Vec<_>>().join("\n"),
            missing.iter().map(|s| format!("  {s}")).collect::<Vec<_>>().join("\n")
        );
    }

    #[test]
    fn generic_goldens_replay() {
        let (dir, docs) = goldens();

        let mut indexers: BTreeMap<String, (Indexer, u64)> = BTreeMap::new();
        for (name, d) in docs.iter().filter(|(n, _)| n.starts_with("add-")) {
            assert!(d["add_error"].is_null(), "{name}: Prowlarr refused it");
            let settings = settings_of(d);
            let caps_req = settings.caps_request();
            let up = &d["upstream"][0];
            assert_eq!(up["uri"].as_str(), Some(path_of(&caps_req.url).as_str()), "{name}: caps request");
            let caps = Caps::parse(&response(&dir, up), &caps_req.url, settings.protocol)
                .unwrap_or_else(|e| panic!("{name}: caps: {e}"));
            indexers.insert(
                d["site"].as_str().expect("site").to_string(),
                (Indexer { settings, caps }, d["indexer_id"].as_u64().expect("indexer_id")),
            );
        }
        assert!(indexers.len() >= 29, "{} Torznab sites", indexers.len());

        let recorded = recorded();
        let mut found: BTreeSet<String> = BTreeSet::new();
        let mut answers = crate::feeds::Answers::new("passthrough");
        let mut cases = 0;
        for (label, g) in docs.iter().filter(|(n, _)| !n.starts_with("add-")) {
            let (ix, indexer_id) = &indexers[g["site"].as_str().expect("site")];
            let params: Vec<(String, String)> = g["params"]
                .as_array()
                .expect("params")
                .iter()
                .map(|kv| (kv[0].as_str().unwrap().to_string(), kv[1].as_str().unwrap().to_string()))
                .collect();
            let params: Vec<(&str, &str)> = params.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            let query = query_from(&params);
            let upstream = g["upstream"].as_array().expect("upstream");
            let status = g["status"].as_u64().expect("status");
            let prowlarrs_backoff_answer = upstream.is_empty() && status != 200;
            if prowlarrs_backoff_answer {
                continue;
            }
            cases += 1;
            let feed_indexer = dredgr_server::torznab::FeedIndexer {
                id: *indexer_id as u32,
                name: g["site"].as_str().expect("site"),
                privacy: Some(Privacy::Private),
                protocol: ix.settings.protocol,
            };
            let ours = ix.request(&query);
            if ours.is_none() {
                let none = dredgr_engine::release::Releases::default();
                answers.feed(label, &feed_indexer, &ix.settings.base_url, false, Ok(&none), &CentralEurope);
            }
            let theirs = upstream.first().and_then(|u| u["uri"].as_str());
            let our_path = ours.as_ref().map(|r| path_of(&r.url));
            if theirs != our_path.as_deref() {
                found.insert(format!(
                    "{label}: request: prowlarr {} | dredgr {}",
                    theirs.unwrap_or("none"),
                    our_path.as_deref().unwrap_or("none")
                ));
            }
            let (Some(req), Some(last)) = (ours, upstream.last()) else {
                if status == 200 && !upstream.is_empty() && !g["items"].as_array().is_some_and(Vec::is_empty) {
                    found.insert(format!(
                        "{label}: dredgr answers empty without asking, Prowlarr answered {} items",
                        g["items"].as_array().map_or(0, Vec::len)
                    ));
                }
                continue;
            };
            for (k, v) in &req.headers {
                let sent = last["headers"]
                    .as_array()
                    .and_then(|h| h.iter().find(|kv| kv[0].as_str().is_some_and(|n| n.eq_ignore_ascii_case(k))))
                    .and_then(|kv| kv[1].as_str());
                if sent != Some(v.as_str()) {
                    found.insert(format!("{label}: header {k}: prowlarr {sent:?} | dredgr {v:?}"));
                }
            }
            let clock = Clock { now: Timestamp(g["now"].as_i64().unwrap_or(recorded)), zone: &CentralEurope };
            let outcome = ix.read(&query, &response(&dir, last), &req.url, &clock).map(|mut r| {
                dredgr_server::indexer::after_search(&mut r, &query, clock.now);
                r
            });
            let error = outcome.as_ref().err().map(ToString::to_string);
            answers.feed(
                label,
                &feed_indexer,
                &ix.settings.base_url,
                false,
                outcome.as_ref().map_err(|_| error.as_deref().unwrap_or_default()),
                &CentralEurope,
            );
            match (status, outcome) {
                (200, Ok(releases)) => {
                    let theirs: Vec<Item> = g["items"]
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
                    let ours = dredgr_items_of(
                        &releases,
                        g["site"].as_str().unwrap(),
                        *indexer_id,
                        Some(Privacy::Private),
                        ix.settings.protocol,
                        &CentralEurope,
                    );
                    let (theirs, ours) = (by_title(theirs), by_title(ours));
                    for (title, p) in &theirs {
                        match ours.get(title) {
                            None => _ = found.insert(format!("{label}: only prowlarr: {title}")),
                            Some(d) => {
                                for (k, what) in diff_items(p, d, &clock, 0) {
                                    found.insert(format!("{label}: {title}: {k}: {what}"));
                                }
                            }
                        }
                    }
                    for title in ours.keys().filter(|t| !theirs.contains_key(*t)) {
                        found.insert(format!("{label}: only dredgr: {title}"));
                    }
                }
                (200, Err(e)) => _ = found.insert(format!("{label}: Prowlarr answered, dredgr failed: {e}")),
                (_, Ok(r)) => _ = found.insert(format!("{label}: Prowlarr failed, dredgr read {} releases", r.len())),
                (_, Err(e)) => {
                    // An hour's back-off for a request limit, the site's 429 passed on, else the
                    // first step (60 s).
                    let retry = g["headers"]
                        .as_array()
                        .and_then(|h| h.iter().find(|kv| kv[0] == "retry-after"))
                        .and_then(|kv| kv[1].as_str())
                        .and_then(|v| v.parse::<u64>().ok());
                    let ok = match &e {
                        FeedError::RequestLimit => retry == Some(3600),
                        FeedError::Status(429) => retry == Some(300),
                        _ => retry == Some(60),
                    };
                    if !ok {
                        found.insert(format!("{label}: failure {e} where Prowlarr backs off {retry:?} s"));
                    }
                }
            }
        }
        assert!(cases >= 230, "{cases} cases replayed");
        let expected: BTreeSet<String> = DIFFERENT
            .iter()
            .flat_map(|(site, cases, what)| cases.iter().map(move |c| format!("{site}-{c}: {what}")))
            .collect();
        let mut unexpected: Vec<&String> = found.difference(&expected).collect();
        let missing: Vec<&String> = expected.difference(&found).collect();
        let feeds = answers.check(unexpected.is_empty() && missing.is_empty());
        unexpected.extend(&feeds);
        assert!(
            unexpected.is_empty() && missing.is_empty(),
            "{cases} cases.\nDifferences not declared:\n{}\nDeclared but not found:\n{}",
            unexpected.iter().map(|s| format!("  {s}")).collect::<Vec<_>>().join("\n"),
            missing.iter().map(|s| format!("  {s}")).collect::<Vec<_>>().join("\n")
        );
    }
}
