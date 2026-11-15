//! `cargo xtask compare newznab`: how the pinned Prowlarr runs its Generic Torznab and Generic
//! Newznab indexers (row B3's substep B3a, D-137), recorded as golden data for dredgr's own.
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
//! in `bodies/<sha1>`, shared between cases). dredgr's side comes with its own Generic Torznab
//! (substep B3b). Nothing here leaves loopback; the run happens inside the rig namespace.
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
/// pages itself here, D-133 (5)), ids alone, `season=0`, `+` in a term, two categories.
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
    "rss", "keyword", "tv-episode", "tv-season", "tv-ids-only", "tv-tvmaze-rid", "tv-tmdb", "tv-season0", "movie-ids", "movie-keyword", "movie-tmdb-only", "movie-imdb-tt",
    "music-keyword", "music-artist-only", "book-keyword", "book-author-only", "cat-parent", "cat-child", "cat-two", "cat-custom", "cat-unmapped", "limit", "rss-limit-below",
    "limit-above", "page-2",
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

fn page(name: &str) -> String {
    std::fs::read_to_string(rig::root().join(format!("rig/pages/{name}"))).unwrap_or_else(|e| panic!("rig/pages/{name}: {e}"))
}

/// A fixed answer for every request but caps.
fn answer(status: u16, content_type: &str, body: &str) -> Value {
    json!({"status": status, "content_type": content_type, "body": body})
}

const RSS: &str = "application/rss+xml; charset=utf-8";

/// A mock site serving fixed caps (`rig/pages/<caps>`) at `api?t=caps` and `feed` to every other
/// request.
fn fixed_mock(caps: &str, key: Option<&str>, feed: &Value) -> Value {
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
    let mut add = |name: &str, implementation: &'static str, key: Option<&'static str>, additional: Option<&'static str>, mock: Value, add_mock: Option<Value>, caps_page: Option<&str>, cases: Vec<&'static str>| {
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
    let all_cases: Vec<&'static str> = matrix().into_iter().map(|(c, _)| c).chain(extra_cases().into_iter().map(|(c, _)| c)).collect();

    // The mock's generated Torznab site: its own caps, 150 items paged by offset and limit.
    add("tzfull", "Torznab", None, None, json!({"kind": "xml", "total": 150, "record": true}), None, None, all_cases);

    // Caps variants, each with a small feed.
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
    // Custom categories: caps and items.
    let custom = answer(200, RSS, &page("tz-customcats.xml"));
    add(
        "tzcustom",
        "Torznab",
        None,
        None,
        fixed_mock("tzcaps-custom.xml", None, &custom),
        None,
        Some("tzcaps-custom.xml"),
        vec!["rss", "keyword", "cat-parent", "cat-child", "cat-two", "cat-anime", "cat-other", "cat-site-custom", "cat-custom", "cat-unmapped", "tv-episode", "movie-keyword"],
    );
    // Items with every field and the edges of each, on the generated site's caps (fixed).
    let caps_default = "tzcaps-all.xml";
    let items = answer(200, RSS, &page("tz-items.xml"));
    add("tzitems", "Torznab", None, None, fixed_mock(caps_default, None, &items), None, Some(caps_default), vec!["rss", "keyword"]);

    // Whole-feed modes and failures, each added while serving the small feed.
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
        ("tzhtml200", answer(200, "text/html; charset=utf-8", "<html><body><form action=\"login.php\">Log in</form></body></html>"), None),
        ("tzgarbage", answer(200, RSS, "not xml at all <<< &&&"), None),
        ("tzemptybody", answer(200, RSS, ""), None),
        ("tzbom", answer(200, RSS, &bom), None),
        ("tzjson", answer(200, "application/json", "{\"error\": \"Request limit reached\"}"), None),
    ];
    for (name, feed, key) in tz_fail {
        add(name, "Torznab", key, None, fixed_mock(caps_default, key, &feed), Some(fixed_mock(caps_default, key, &small)), Some(caps_default), FAIL_CASES.to_vec());
    }
    // A 429 with Retry-After, as headers on a fixed answer.
    let mut limited = answer(429, "text/plain", "slow down");
    limited["headers"] = json!([["Retry-After", "120"]]);
    add("tzhttp429", "Torznab", None, None, fixed_mock(caps_default, None, &limited), Some(fixed_mock(caps_default, None, &small)), Some(caps_default), FAIL_CASES.to_vec());

    // Generic Newznab.
    let nz_items = answer(200, RSS, &page("nz-items.xml"));
    add(
        "nzitems",
        "Newznab",
        Some(SITE_KEY),
        None,
        fixed_mock("nzcaps-main.xml", Some(SITE_KEY), &nz_items),
        None,
        Some("nzcaps-main.xml"),
        vec!["rss", "keyword", "tv-episode", "tv-tvmaze-rid", "movie-ids", "cat-parent", "cat-child", "limit", "page-2", "plus", "tv-season0"],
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
        add(name, "Newznab", key, None, fixed_mock("nzcaps-main.xml", key, &feed), Some(fixed_mock("nzcaps-main.xml", key, &nz_small)), Some("nzcaps-main.xml"), FAIL_CASES.to_vec());
    }
    out
}

/// The schema item of Prowlarr's generic indexer of this implementation, filled in for a site.
fn indexer_item(schema: &[Value], s: &Site) -> Value {
    let generic = format!("Generic {}", s.implementation);
    let candidates: Vec<&Value> = schema.iter().filter(|i| i["implementation"] == s.implementation).collect();
    assert!(!candidates.is_empty(), "no {} in Prowlarr's schema", s.implementation);
    // The generic preset, when the schema lists presets; else the implementation's own item.
    let mut item = candidates
        .iter()
        .find_map(|i| i["presets"].as_array().and_then(|p| p.iter().find(|p| p["name"] == generic.as_str())).cloned())
        .or_else(|| candidates.iter().find(|i| i["name"] == generic.as_str()).map(|i| (*i).clone()))
        .unwrap_or_else(|| candidates[0].clone());
    item["enable"] = json!(true);
    item["appProfileId"] = json!(1);
    item["priority"] = json!(25);
    item["name"] = json!(s.name);
    for field in item["fields"].as_array_mut().expect("fields") {
        match field["name"].as_str().unwrap_or("") {
            "baseUrl" => field["value"] = json!(s.url),
            "apiPath" => field["value"] = json!("/api"),
            "apiKey" => field["value"] = json!(s.api_key.unwrap_or("")),
            "additionalParameters" => field["value"] = json!(s.additional.unwrap_or("")),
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
fn upstream_of(log: &[Value], site: &str, bodies: Option<&Path>) -> Vec<Value> {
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
    let only: Option<Vec<String>> = std::env::var("COMPARE_ONLY").ok().map(|v| v.split(',').map(str::to_string).collect());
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
            std::fs::write(dir.join(format!("{name}.json")), serde_json::to_string_pretty(doc).expect("json") + "\n").expect("write golden");
        }
    };
    for s in &sites {
        let r = mock("PUT", &format!("/__mock/sites/{}", s.name), Some(&s.add_mock.as_ref().unwrap_or(&s.mock).to_string()));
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
                let reply = http::get(&rig::prowlarr_url(&format!("/{id}/api?t=caps&apikey={key}")), 30).unwrap_or_else(|e| panic!("caps of {}: {e}", s.name));
                doc["indexer_id"] = json!(id);
                doc["caps"] = json!({"status": reply.status, "headers": kept_headers(&reply), "body": scrub_key(&reply.body, &key)});
                let item = api(&key, "GET", &format!("/api/v1/indexer/{id}"), None).json();
                doc["stored"] = json!({
                    "protocol": item["protocol"],
                    "privacy": item["privacy"],
                    "supportsPagination": item["supportsPagination"],
                    "capabilities": item["capabilities"],
                });
                summary.push(format!("{:<16} added as {id}; add sent {}", s.name, upstream.iter().map(|u| u["uri"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>().join(" | ")));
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
    let order: Vec<&str> = matrix().into_iter().map(|(c, _)| c).chain(extra_cases().into_iter().map(|(c, _)| c)).collect();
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
            let reply: Reply = http::get(&rig::prowlarr_url(&query.replace("{APIKEY}", &key)), 120).unwrap_or_else(|e| panic!("{case} on {}: {e}", s.name));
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
                "upstream": upstream,
                "items": items,
            });
            // The generated site's feeds are large and alike: their items are enough.
            if s.name != "tzfull" || reply.status != 200 {
                doc["body"] = json!(body);
            }
            save(&format!("{}-{case}", s.name), &doc);
            let sent: Vec<String> = upstream.iter().map(|u| u["uri"].as_str().unwrap_or("").to_string()).collect();
            let what = if reply.status == 200 { format!("{} items", items.len()) } else { format!("{:.160}", body.replace('\n', " ")) };
            by_site.entry(s.name.clone()).or_default().push(format!("  {case:<18} {} {what}\n      upstream: {}", reply.status, if sent.is_empty() { "none".into() } else { sent.join(" | ") }));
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
    /// goldens must replay without the mock (dredgr's side, substep B3b).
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
                let len = std::fs::metadata(&file).unwrap_or_else(|e| panic!("{}: {}: {e}", path.display(), file.display())).len();
                assert_eq!(len, u["body_bytes"].as_u64().expect("body_bytes"), "{}", file.display());
            }
            docs += 1;
        }
        // 36 sites added, 253 cases (2026-11-16).
        assert!(docs >= 289, "{docs} golden documents in {}", dir.display());
    }
}
