//! `cargo xtask compare`: differential check of dredgr's engine against the pinned Prowlarr, on
//! the rig's own JSON definitions served by the mock (coverage levels L2 and L3 of
//! `docs/VERIFICATION.md`).
//!
//! For every query of a fixed matrix and every indexer, Prowlarr is asked through its Torznab feed
//! while the mock records what Prowlarr sent upstream. Then dredgr's engine runs the same query
//! against the same mock site. The two are compared on structure: the upstream requests (method,
//! path and query, body, definition headers) and the releases (field by field).
//!
//! Prowlarr's side of every case is also written to `verify/golden/` so that the answers stay
//! available without running Prowlarr. Nothing here leaves loopback; the run happens inside the
//! rig namespace.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use dredgr_engine::date::{self, Clock, Timestamp, Zone};
use dredgr_engine::json::dotnet_double;
use dredgr_engine::login::Session;
use dredgr_engine::release::Release;
use dredgr_engine::search::{CompiledDefinition, Config, Method, Query, Request, Response, SearchType, run_blocking};
use serde_json::{Value, json};

use crate::http::{self, Reply};
use crate::rig;

const HOST_SPACING: Duration = Duration::from_millis(2100);

/// One indexer under comparison: a definition, a mock site on its own loopback address, and the
/// settings that differ from the definition's defaults.
struct Target {
    def_name: &'static str,
    site: String,
    url: String,
    settings: Vec<(&'static str, String)>,
    /// For a value probe: the setting under test and the release field it lands in.
    probe: Option<(&'static str, &'static str)>,
    prowlarr_id: u64,
    /// Prowlarr refuses to add an indexer whose test search fails; that failure is then its
    /// answer, with the requests of the test search.
    add_error: Option<(String, Vec<Value>)>,
    compiled: CompiledDefinition,
}

/// Value probes: (setting of the probe definition, release field it ends up in, values).
const VALUE_PROBES: &[(&str, &str, &[&str])] = &[
    ("sizestr", "size", &["1,5 GB", "1.024,5 MB", "1,024 KB", "700 MiB", "1.5 TB", "512", "3 GiB", "1 234 MB", "2,5", "1.234.567", "12.5kb", "1.5GB", "100 B", "2 Gb", "nonsense", ""]),
    ("countstr", "attr:seeders", &["1,234", "1.234", "12abc", " 7 ", "-5", "3.0", "1 000", "2,5", "+4", "0x10", "", "abc"]),
    (
        "datestr",
        "published",
        &[
            "2024-11-07 10:00:00",
            "11/07/2024 10:00:00",
            "Thu, 07 Nov 2024 10:00:00 GMT",
            "2024-11-07T10:00:00Z",
            "2024-11-07T10:00:00+02:00",
            "7 Nov 2024",
            "07.11.2024 10:00",
            "2024-11-07",
            "Nov 7, 2024 10:00 PM",
            "1730973600000",
            "17309736",
            "yesterday",
            "2 hours ago",
            "now",
            "",
        ],
    ),
    ("factorstr", "attr:downloadvolumefactor", &["0,5", "0.25", "2", "free", ""]),
];

pub(crate) fn mock(method: &str, path: &str, body: Option<&str>) -> Reply {
    http::request(method, &rig::mock_url(path), &[], body, 10).unwrap_or_else(|e| panic!("mock {method} {path}: {e}"))
}

pub(crate) fn api(key: &str, method: &str, path: &str, body: Option<&str>) -> Reply {
    http::request(method, &rig::prowlarr_url(path), &[("X-Api-Key", key), ("Content-Type", "application/json")], body, 60)
        .unwrap_or_else(|e| panic!("Prowlarr {method} {path}: {e}"))
}

/// The local zone of this machine, which is Prowlarr's zone too, read through `date(1)` and
/// cached per hour. Good enough for a developer tool; the engine itself never reads it.
struct SystemZone {
    cache: Mutex<HashMap<i64, i32>>,
}

impl Zone for SystemZone {
    fn offset_at(&self, utc: i64) -> i32 {
        let hour = utc.div_euclid(3600);
        if let Some(o) = self.cache.lock().unwrap().get(&hour) {
            return *o;
        }
        let out = std::process::Command::new("date").args(["-d", &format!("@{utc}"), "+%z"]).output().expect("run date");
        let z = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let sign = if z.starts_with('-') { -1 } else { 1 };
        let digits = z.trim_start_matches(['+', '-']);
        let offset = sign * (digits[..2].parse::<i32>().unwrap_or(0) * 3600 + digits[2..].parse::<i32>().unwrap_or(0) * 60);
        self.cache.lock().unwrap().insert(hour, offset);
        offset
    }
}

/// The query matrix. Each entry is a name and the Torznab parameters a client would send.
fn matrix() -> Vec<(&'static str, Vec<(&'static str, &'static str)>)> {
    vec![
        ("rss", vec![("t", "search")]),
        ("keyword", vec![("t", "search"), ("q", "hello world")]),
        ("punctuation", vec![("t", "search"), ("q", "Hello, World! (2024) - Ünïcode & more's")]),
        ("tv-episode", vec![("t", "tvsearch"), ("q", "The Show"), ("season", "1"), ("ep", "2"), ("imdbid", "tt0944947"), ("tvdbid", "121361")]),
        ("tv-season", vec![("t", "tvsearch"), ("q", "The Show"), ("season", "3")]),
        ("tv-daily", vec![("t", "tvsearch"), ("q", "Daily Show"), ("season", "2024"), ("ep", "01/15")]),
        ("tv-ids-only", vec![("t", "tvsearch"), ("tvdbid", "121361"), ("season", "1"), ("ep", "2")]),
        ("tv-rss", vec![("t", "tvsearch")]),
        ("movie-ids", vec![("t", "movie"), ("imdbid", "0133093"), ("tmdbid", "603"), ("year", "1999")]),
        ("movie-keyword", vec![("t", "movie"), ("q", "The Matrix")]),
        ("cat-parent", vec![("t", "search"), ("q", "x"), ("cat", "5000")]),
        ("cat-child", vec![("t", "search"), ("q", "x"), ("cat", "5040")]),
        ("cat-mixed", vec![("t", "search"), ("q", "x"), ("cat", "2000,100001")]),
        ("cat-custom", vec![("t", "search"), ("q", "x"), ("cat", "100003")]),
        ("cat-unmapped", vec![("t", "search"), ("q", "x"), ("cat", "7000")]),
        ("limit", vec![("t", "search"), ("q", "x"), ("limit", "50"), ("offset", "0")]),
    ]
}

fn query_from(params: &[(&str, &str)]) -> Query {
    let get = |k: &str| params.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string());
    Query {
        kind: match get("t").as_deref() {
            Some("tvsearch") => SearchType::Tv,
            Some("movie") => SearchType::Movie,
            Some("music") => SearchType::Music,
            Some("book") => SearchType::Book,
            _ => SearchType::Search,
        },
        q: get("q"),
        categories: get("cat").map(|c| c.split(',').filter_map(|x| x.parse().ok()).collect()).unwrap_or_default(),
        season: get("season"),
        ep: get("ep"),
        imdbid: get("imdbid"),
        tvdbid: get("tvdbid"),
        tmdbid: get("tmdbid"),
        year: get("year"),
        limit: get("limit").and_then(|v| v.parse().ok()),
        offset: get("offset").and_then(|v| v.parse().ok()),
        ..Query::default()
    }
}

pub(crate) fn encode(params: &[(&str, &str)]) -> String {
    params.iter().map(|(k, v)| format!("{k}={}", dredgr_engine::filter::url_encode(v))).collect::<Vec<_>>().join("&")
}

/// Write the rig definitions into Prowlarr's custom definitions folder, each pointing at the first
/// target that uses it (the base URL is set per indexer anyway).
fn install(data: &Path, targets: &[Target]) {
    let links: Vec<(&str, &str)> = targets.iter().map(|t| (t.def_name, t.url.as_str())).collect();
    install_defs(data, &["dredgrbenchjson", "dredgrprobejson"], &links);
}

/// Write rig definitions into Prowlarr's custom definitions folder, with the `links` of each set
/// to the given (definition, URL) pairs (the base URL is set per indexer anyway).
pub(crate) fn install_defs(data: &Path, names: &[&str], targets: &[(&str, &str)]) {
    let dir = data.join("Definitions/Custom");
    std::fs::create_dir_all(&dir).expect("custom definitions dir");
    for &name in names {
        let text = std::fs::read_to_string(rig::root().join(format!("rig/defs/{name}.yml"))).expect("definition");
        let links: String = targets.iter().filter(|(d, _)| *d == name).map(|(_, url)| format!("  - {url}\n")).collect();
        let mut out = String::new();
        let mut replaced = false;
        for line in text.lines() {
            if line.starts_with("  - http://127.0.0.1:") && !links.is_empty() {
                out.push_str(&links);
                replaced = true;
            } else {
                out.push_str(line);
                out.push('\n');
            }
        }
        assert!(replaced || links.is_empty(), "{name}: no link line to replace");
        std::fs::write(dir.join(format!("{name}.yml")), out).expect("write definition");
    }
}

fn add_indexer(key: &str, schema: &[Value], t: &Target) -> Result<u64, String> {
    // `forceSave`: a value probe whose search fails would otherwise not be added; the failure is
    // the answer.
    let mut item = schema
        .iter()
        .find(|s| s["definitionName"] == t.def_name)
        .unwrap_or_else(|| panic!("{} is not in Prowlarr's schema: Prowlarr did not load it (see .rig/run/prowlarr.log)", t.def_name))
        .clone();
    item["enable"] = json!(true);
    item["appProfileId"] = json!(1);
    item["priority"] = json!(25);
    item["name"] = json!(t.site);
    for field in item["fields"].as_array_mut().expect("fields") {
        if field["name"] == "baseUrl" {
            field["value"] = json!(t.url);
        }
        for (name, value) in &t.settings {
            if field["name"] != *name {
                continue;
            }
            if let Some(options) = field["selectOptions"].as_array() {
                let option = options.iter().find(|o| o["name"] == value.as_str()).unwrap_or_else(|| panic!("no select option {value}: {field}"));
                field["value"] = option["value"].clone();
            } else {
                field["value"] = json!(value);
            }
        }
    }
    let r = api(key, "POST", "/api/v1/indexer?forceSave=true", Some(&item.to_string()));
    if r.status == 400 {
        let v = r.json();
        let message = v[0]["errorMessage"].as_str().unwrap_or(&r.body).to_string();
        let detail = v[0]["detailedDescription"].as_str().unwrap_or("").to_string();
        return Err(if detail.is_empty() { message } else { format!("{message} [{detail}]") });
    }
    assert_eq!(r.status, 201, "adding {} failed: {} {:.600}", t.site, r.status, r.body);
    Ok(r.json()["id"].as_u64().expect("indexer id"))
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

fn tag<'a>(item: &'a str, name: &str) -> Vec<&'a str> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let mut out = Vec::new();
    let mut rest = item;
    while let Some(i) = rest.find(&open) {
        let after = &rest[i + open.len()..];
        let Some(j) = after.find(&close) else { break };
        out.push(&after[..j]);
        rest = &after[j + close.len()..];
    }
    out
}

fn attr<'a>(element: &'a str, name: &str) -> Option<&'a str> {
    let key = format!("{name}=\"");
    let i = element.find(&key)? + key.len();
    let j = element[i..].find('"')?;
    Some(&element[i..i + j])
}

/// A feed item or a release, as comparable key/value text.
type Item = BTreeMap<String, String>;

pub(crate) fn feed_items(body: &str) -> Vec<Item> {
    let mut items = Vec::new();
    for chunk in body.split("<item>").skip(1) {
        let chunk = chunk.split("</item>").next().unwrap_or("");
        let mut item = Item::new();
        for name in ["title", "guid", "comments", "size", "pubDate"] {
            if let Some(v) = tag(chunk, name).first() {
                item.insert(name.to_string(), unescape(v));
            }
        }
        let cats: Vec<String> = tag(chunk, "category").iter().map(|c| unescape(c)).collect();
        item.insert("category".into(), cats.join(","));
        for el in chunk.split("<torznab:attr ").skip(1) {
            let el = el.split("/>").next().unwrap_or("");
            if let (Some(n), Some(v)) = (attr(el, "name"), attr(el, "value")) {
                if n == "category" {
                    continue;
                }
                item.insert(format!("attr:{n}"), unescape(v));
            }
        }
        items.push(item);
    }
    items
}

fn release_item(r: &Release) -> Item {
    let mut item = Item::new();
    let mut put = |k: &str, v: Option<String>| {
        if let Some(v) = v {
            item.insert(k.to_string(), v);
        }
    };
    put("title", Some(r.title.clone()));
    put("guid", r.download.clone().or_else(|| r.magnet.clone()).or_else(|| r.details.clone()));
    put("comments", r.details.clone());
    put("size", r.size.map(|v| v.to_string()));
    put("category", Some(r.categories.iter().map(u32::to_string).collect::<Vec<_>>().join(",")));
    put("attr:seeders", r.seeders.map(|v| v.to_string()));
    put("attr:peers", r.peers().map(|v| v.to_string()));
    put("attr:grabs", r.grabs.map(|v| v.to_string()));
    put("attr:files", r.files.map(|v| v.to_string()));
    put("attr:infohash", r.infohash.clone());
    put("attr:downloadvolumefactor", Some(dotnet_double(r.download_volume_factor)));
    put("attr:uploadvolumefactor", Some(dotnet_double(r.upload_volume_factor)));
    put("attr:minimumratio", r.minimum_ratio.map(dotnet_double));
    put("attr:minimumseedtime", r.minimum_seed_time.map(|v| v.to_string()));
    put("attr:imdb", r.imdb.map(|v| format!("{v:07}")));
    // Prowlarr's feed tags releases by their download factor (observed: 0 and 0.5 only).
    put(
        "attr:tag",
        match r.download_volume_factor {
            0.0 => Some("freeleech".to_string()),
            0.5 => Some("halfleech".to_string()),
            _ => None,
        },
    );
    put("attr:tmdbid", r.tmdb.map(|v| v.to_string()));
    put("attr:tvdbid", r.tvdb.map(|v| v.to_string()));
    put("attr:genre", r.genre.clone());
    item.insert("published".into(), r.published.0.to_string());
    item
}

/// Differences between Prowlarr's item and dredgr's, as `key: prowlarr | dredgr` lines. Keys
/// only one side has are listed too, except attributes Prowlarr always writes empty.
fn diff_items(p: &Item, d: &Item, clock: &Clock<'_>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut keys: Vec<&String> = p.keys().chain(d.keys()).collect();
    keys.sort();
    keys.dedup();
    for k in keys {
        match k.as_str() {
            "pubDate" | "published" => continue,
            _ => {}
        }
        let (pv, dv) = (p.get(k).map(String::as_str), d.get(k).map(String::as_str));
        if pv == dv || (pv == Some("") && dv.is_none()) {
            continue;
        }
        out.push((k.clone(), format!("prowlarr {pv:?} | dredgr {dv:?}")));
    }
    // Relative dates (`2 hours ago`, `now`) depend on each side's clock: a few seconds apart.
    let pd = p.get("pubDate").and_then(|t| date::parse_loose(t, clock).ok());
    let dd = d.get("published").and_then(|t| t.parse::<i64>().ok()).map(Timestamp);
    let close = matches!((pd, dd), (Some(a), Some(b)) if (a.0 - b.0).abs() <= 5);
    if !close {
        out.push(("published".into(), format!("prowlarr {:?} ({:?}) | dredgr {:?}", p.get("pubDate"), pd.map(|t| t.0), dd.map(|t| t.0))));
    }
    out
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let load = |name: &str| {
        let text = std::fs::read_to_string(rig::root().join(format!("rig/defs/{name}.yml"))).expect("definition");
        CompiledDefinition::compile(&text).unwrap_or_else(|d| panic!("{name} does not load in dredgr: {d:#?}"))
    };
    let mut targets = vec![Target {
        def_name: "dredgrbenchjson",
        site: "cmpbench".into(),
        url: format!("http://127.0.3.1:{}/site/cmpbench/", rig::MOCK_PORT),
        settings: Vec::new(),
        probe: None,
        prowlarr_id: 0,
        add_error: None,
        compiled: load("dredgrbenchjson"),
    }];
    for (i, mode) in ["main", "failfield"].into_iter().enumerate() {
        let site = format!("probe{mode}");
        targets.push(Target {
            def_name: "dredgrprobejson",
            url: format!("http://127.0.3.{}:{}/site/{site}/", 10 + i, rig::MOCK_PORT),
            site,
            settings: vec![("mode", mode.to_string())],
            probe: None,
            prowlarr_id: 0,
        add_error: None,
            compiled: load("dredgrprobejson"),
        });
    }
    let mut n = 0;
    for (setting, field, values) in VALUE_PROBES {
        for value in *values {
            n += 1;
            let site = format!("value{n}");
            targets.push(Target {
                def_name: "dredgrprobejson",
                url: format!("http://127.0.4.{n}:{}/site/{site}/", rig::MOCK_PORT),
                site,
                settings: vec![(setting, value.to_string())],
                probe: Some((setting, field)),
                prowlarr_id: 0,
        add_error: None,
                compiled: load("dredgrprobejson"),
            });
        }
    }
    for t in &targets {
        let total = if t.def_name == "dredgrprobejson" { 12 } else { 30 };
        let r = mock("PUT", &format!("/__mock/sites/{}", t.site), Some(&json!({"kind": "json", "total": total}).to_string()));
        assert_eq!(r.status, 200, "mock rejected site {}", t.site);
    }

    let data = rig::run_dir().join("prowlarr-compare");
    let _ = std::fs::remove_dir_all(&data);
    install(&data, &targets);
    let prowlarr = rig::start_prowlarr_at(&data);
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let schema = api(&prowlarr.key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    for t in &mut targets {
        mock("DELETE", "/__mock/log", None);
        match add_indexer(&prowlarr.key, &schema, t) {
            Ok(id) => t.prowlarr_id = id,
            Err(e) => {
                let log = mock("GET", "/__mock/log", None).json().as_array().cloned().unwrap_or_default();
                let upstream = log.into_iter().filter(|e| e["site"] == t.site.as_str()).collect();
                t.add_error = Some((e, upstream));
            }
        }
    }
    // Adding an indexer makes Prowlarr test it with a search of its own; let those finish.
    std::thread::sleep(HOST_SPACING);

    let zone = SystemZone { cache: Mutex::new(HashMap::new()) };
    let golden_dir = rig::root().join(format!("verify/golden/prowlarr-{version}/json"));
    let _ = std::fs::remove_dir_all(&golden_dir);
    std::fs::create_dir_all(&golden_dir).expect("golden dir");
    let mut last_hit: HashMap<u64, Instant> = HashMap::new();
    let mut request_diffs: Vec<String> = Vec::new();
    let mut field_diffs: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let mut outcome_diffs: Vec<String> = Vec::new();
    let mut cases = 0usize;
    let mut value_table: Vec<String> = Vec::new();
    let mut items_compared = 0usize;

    for (case, params) in matrix() {
        for t in &targets {
            // Risky probes only need one search each.
            let main = t.settings.iter().any(|(k, v)| *k == "mode" && v == "main");
            if t.def_name == "dredgrprobejson" && !main && case != "rss" {
                continue;
            }
            if t.def_name == "dredgrbenchjson" && !matches!(case, "rss" | "keyword" | "tv-episode" | "cat-parent" | "cat-mixed") {
                continue;
            }
            if let Some(last) = last_hit.get(&t.prowlarr_id)
                && last.elapsed() < HOST_SPACING
            {
                std::thread::sleep(HOST_SPACING - last.elapsed());
            }
            cases += 1;
            let label = format!("{case} on {}", t.site);
            let (reply, log) = match &t.add_error {
                // The add-time test search is an RSS search; only the RSS case runs for these.
                Some((e, upstream)) => (Reply { status: 0, headers: Vec::new(), body: format!("add-time test failed: {e}"), sent_us: 0, done_us: 0 }, upstream.clone()),
                None => {
                    mock("DELETE", "/__mock/log", None);
                    let feed_url = rig::prowlarr_url(&format!("/{}/api?{}&extended=1&apikey={}", t.prowlarr_id, encode(&params), prowlarr.key));
                    let reply = http::get(&feed_url, 120).unwrap_or_else(|e| panic!("{label}: Prowlarr feed: {e}"));
                    last_hit.insert(t.prowlarr_id, Instant::now());
                    (reply, mock("GET", "/__mock/log", None).json().as_array().cloned().unwrap_or_default())
                }
            };
            let upstream: Vec<&Value> = log.iter().filter(|e| e["site"] == t.site.as_str()).collect();

            // dredgr, against the same site. The mock answers the same for any query.
            let mut config = Config::new(&t.compiled.definition, &t.url);
            for (k, v) in &t.settings {
                config.set(k, v);
            }
            let query = query_from(&params);
            let clock = Clock { now: Timestamp(http::now_us() as i64 / 1_000_000), zone: &zone };
            let mut sent: Vec<Request> = Vec::new();
            let mut responses: Vec<String> = Vec::new();
            let mut session = Session::new();
            let outcome = run_blocking(t.compiled.search(&config, &mut session, &query, clock), |req| {
                sent.push(req.clone());
                let method = if req.method == Method::Post { "POST" } else { "GET" };
                let headers: Vec<(&str, &str)> = req.headers.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                match http::request(method, &req.url, &headers, req.body.as_deref(), 30) {
                    Ok(r) => {
                        assert_eq!(r.status, 200, "{label}: the mock answered {}", r.status);
                        responses.push(r.body.clone());
                        Response { status: r.status, headers: r.headers.clone(), body: r.body.into_bytes() }
                    }
                    Err(e) => panic!("{label}: dredgr request to the mock failed: {e}"),
                }
            });

            // Requests.
            if upstream.len() != sent.len() {
                request_diffs.push(format!("{label}: Prowlarr sent {} request(s), dredgr {}", upstream.len(), sent.len()));
            }
            for (p, d) in upstream.iter().zip(&sent) {
                let d_uri = d.url.splitn(4, '/').nth(3).map(|rest| format!("/{rest}")).unwrap_or_default();
                let p_uri = p["uri"].as_str().unwrap_or("");
                if p_uri != d_uri {
                    request_diffs.push(format!("{label}: uri\n      prowlarr {p_uri}\n      dredgr   {d_uri}"));
                }
                let d_method = if d.method == Method::Post { "POST" } else { "GET" };
                if p["method"] != d_method {
                    request_diffs.push(format!("{label}: method prowlarr {} dredgr {d_method}", p["method"]));
                }
                if p["body"].as_str().unwrap_or("") != d.body.as_deref().unwrap_or("") {
                    request_diffs.push(format!("{label}: body prowlarr {:?} dredgr {:?}", p["body"], d.body));
                }
                let p_headers: Vec<(String, String)> = p["headers"]
                    .as_array()
                    .map(|h| h.iter().filter_map(|kv| Some((kv[0].as_str()?.to_ascii_lowercase(), kv[1].as_str()?.to_string()))).collect())
                    .unwrap_or_default();
                for (name, value) in &d.headers {
                    let found = p_headers.iter().find(|(n, _)| *n == name.to_ascii_lowercase()).map(|(_, v)| v.as_str());
                    if found != Some(value.as_str()) {
                        request_diffs.push(format!("{label}: header {name}: prowlarr {found:?} dredgr {value:?}"));
                    }
                }
            }

            // Results.
            let p_items = if reply.status == 200 { feed_items(&reply.body) } else { Vec::new() };
            if let Some((setting, field)) = t.probe {
                let value = &t.settings[0].1;
                let p_repr = if reply.status != 200 {
                    format!("HTTP {} {:.150}", reply.status, reply.body)
                } else {
                    match p_items.first() {
                        None => "no items".into(),
                        Some(item) if field == "published" => item.get("pubDate").map_or("-".into(), |d| {
                            format!("{} ({})", d, date::parse_loose(d, &clock).map_or("?".into(), |t| t.0.to_string()))
                        }),
                        Some(item) => item.get(field).cloned().unwrap_or_else(|| "absent".into()),
                    }
                };
                let d_repr = match &outcome {
                    Err(e) => format!("error: {e}"),
                    Ok(o) => match o.releases.first() {
                        None => "no items".into(),
                        Some(r) => release_item(r).get(field).cloned().unwrap_or_else(|| "absent".into()),
                    },
                };
                value_table.push(format!("{setting:<9} {value:>32?}  prowlarr {p_repr:<40} dredgr {d_repr}"));
            }
            match &outcome {
                Err(e) if reply.status == 200 => {
                    outcome_diffs.push(format!("{label}: Prowlarr answered 200 with {} items, dredgr failed: {e}", p_items.len()))
                }
                Err(_) => {}
                Ok(_) if reply.status != 200 => {
                    outcome_diffs.push(format!("{label}: Prowlarr answered {} ({:.200}), dredgr succeeded", reply.status, reply.body))
                }
                Ok(o) => {
                    if p_items.len() != o.releases.len() {
                        outcome_diffs.push(format!(
                            "{label}: Prowlarr {} items, dredgr {} releases",
                            p_items.len(),
                            o.releases.len()
                        ));
                    }
                    let d_items: Vec<Item> = o.releases.iter().map(release_item).collect();
                    // Pair items by title prefix up to the first `|`, falling back to position.
                    for (i, p) in p_items.iter().enumerate() {
                        let key = |it: &Item| it.get("guid").cloned().unwrap_or_default();
                        let d = d_items.iter().find(|d| key(d) == key(p)).or_else(|| d_items.get(i));
                        let Some(d) = d else { continue };
                        items_compared += 1;
                        for (k, what) in diff_items(p, d, &clock) {
                            let e = field_diffs.entry(format!("{}: {k}", t.def_name)).or_insert((0, String::new()));
                            e.0 += 1;
                            if e.1.is_empty() {
                                e.1 = format!("{label}, item {i}: {what}");
                            }
                        }
                    }
                }
            }

            // Prowlarr's side, kept as golden data.
            let golden = json!({
                "prowlarr": version,
                "definition": t.def_name,
                "url": t.url,
                "settings": t.settings.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
                "now": clock.now.0,
                "zone": "the rig's local zone, Central European time",
                "responses": responses,
                "case": case,
                "params": params.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
                "status": reply.status,
                "upstream": upstream.iter().map(|e| json!({"method": e["method"], "uri": e["uri"], "body": e["body"],
                    "headers": e["headers"].as_array().map(|h| h.iter().filter(|kv| !matches!(kv[0].as_str(), Some("traceparent" | "user-agent" | "host"))).cloned().collect::<Vec<_>>())})).collect::<Vec<_>>(),
                "items": if reply.status == 200 { json!(p_items) } else { json!(reply.body) },
            });
            let file = golden_dir.join(format!("{}-{case}.json", t.site));
            std::fs::write(&file, serde_json::to_string_pretty(&golden).expect("json") + "\n").expect("write golden");
        }
    }

    println!("compare: {cases} cases, {items_compared} items compared against Prowlarr {version}");
    println!("\nrequests: {} difference(s)", request_diffs.len());
    for d in &request_diffs {
        println!("  {d}");
    }
    println!("\noutcomes: {} difference(s)", outcome_diffs.len());
    for d in &outcome_diffs {
        println!("  {d}");
    }
    println!("\nfields: {} kind(s) of difference", field_diffs.len());
    for (k, (n, example)) in &field_diffs {
        println!("  x{n:<4} {k}\n         e.g. {example}");
    }
    println!("\nvalue probes (first item of each search):");
    for line in &value_table {
        println!("  {line}");
    }
    println!("\nProwlarr's answers are in {}", golden_dir.display());
    request_diffs.is_empty() && outcome_diffs.is_empty() && field_diffs.is_empty()
}

/// Central European time (+01:00, +02:00 from the last Sunday of March to the last Sunday of
/// October, switching at 01:00 UTC): the rig's zone when the golden answers were recorded.
#[cfg(test)]
struct CentralEurope;

#[cfg(test)]
impl Zone for CentralEurope {
    fn offset_at(&self, utc: i64) -> i32 {
        let (year, _, _) = date::civil_from_days(utc.div_euclid(86_400));
        let last_sunday = |month: u32| {
            let last = date::days_from_civil(year, month, 31);
            last - (last + 4).rem_euclid(7) // 1970-01-01 was a Thursday
        };
        let start = last_sunday(3) * 86_400 + 3600;
        let end = last_sunday(10) * 86_400 + 3600;
        if (start..end).contains(&utc) { 7200 } else { 3600 }
    }
}

/// Replays Prowlarr's recorded answers (`verify/golden/`) through dredgr's engine: the same
/// queries against the same mock pages must give the same upstream requests and the same
/// releases. This keeps every behaviour learned from Prowlarr under test without running it.
#[cfg(test)]
mod replay {
    use super::*;

    #[test]
    fn golden_answers_replay_without_differences() {
        let version = rig::pin("PROWLARR_VERSION");
        let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/json"));
        let Ok(entries) = std::fs::read_dir(&dir) else {
            panic!("{} is missing: run `cargo xtask compare`", dir.display());
        };
        let mut defs: HashMap<String, CompiledDefinition> = HashMap::new();
        let mut failures: Vec<String> = Vec::new();
        let mut cases = 0;
        for entry in entries {
            let path = entry.expect("entry").path();
            let g: Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("read")).expect("golden json");
            let label = path.file_name().unwrap().to_string_lossy().into_owned();
            let def_name = g["definition"].as_str().expect("definition").to_string();
            let compiled = defs.entry(def_name.clone()).or_insert_with(|| {
                let text = std::fs::read_to_string(rig::root().join(format!("rig/defs/{def_name}.yml"))).expect("definition");
                CompiledDefinition::compile(&text).expect("compiles")
            });
            let mut config = Config::new(&compiled.definition, g["url"].as_str().expect("url"));
            for kv in g["settings"].as_array().expect("settings") {
                config.set(kv[0].as_str().unwrap(), kv[1].as_str().unwrap());
            }
            let params: Vec<(String, String)> = g["params"].as_array().expect("params").iter().map(|kv| (kv[0].as_str().unwrap().to_string(), kv[1].as_str().unwrap().to_string())).collect();
            let params: Vec<(&str, &str)> = params.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            let clock = Clock { now: Timestamp(g["now"].as_i64().expect("now")), zone: &CentralEurope };
            let responses: Vec<String> = g["responses"].as_array().expect("responses").iter().map(|r| r.as_str().unwrap().to_string()).collect();
            let mut sent: Vec<Request> = Vec::new();
            let mut session = Session::new();
            let outcome = run_blocking(compiled.search(&config, &mut session, &query_from(&params), clock), |req| {
                let body = responses.get(sent.len()).cloned().unwrap_or_default();
                sent.push(req.clone());
                Response { status: 200, headers: Vec::new(), body: body.into_bytes() }
            });
            cases += 1;
            let upstream = g["upstream"].as_array().expect("upstream");
            if upstream.len() != sent.len() {
                failures.push(format!("{label}: Prowlarr sent {} request(s), dredgr {}", upstream.len(), sent.len()));
            }
            for (p, d) in upstream.iter().zip(&sent) {
                let d_uri = d.url.splitn(4, '/').nth(3).map(|rest| format!("/{rest}")).unwrap_or_default();
                if p["uri"].as_str() != Some(d_uri.as_str()) {
                    failures.push(format!("{label}: uri\n  prowlarr {}\n  dredgr   {d_uri}", p["uri"]));
                }
            }
            match (g["status"].as_u64(), &outcome) {
                (Some(200), Err(e)) => failures.push(format!("{label}: Prowlarr succeeded, dredgr failed: {e}")),
                (Some(200), Ok(o)) => {
                    let items = g["items"].as_array().expect("items");
                    if items.len() != o.releases.len() {
                        failures.push(format!("{label}: Prowlarr {} items, dredgr {}", items.len(), o.releases.len()));
                    }
                    for (p, r) in items.iter().zip(&o.releases) {
                        let p: Item = serde_json::from_value(p.clone()).expect("item");
                        for (k, what) in diff_items(&p, &release_item(r), &clock) {
                            failures.push(format!("{label}: {k}: {what}"));
                        }
                    }
                }
                (_, Ok(_)) => failures.push(format!("{label}: Prowlarr failed ({}), dredgr succeeded", g["items"])),
                (_, Err(_)) => {}
            }
        }
        assert!(cases > 0, "no golden answers in {}", dir.display());
        assert!(failures.is_empty(), "{} difference(s) in {cases} recorded cases:\n{}", failures.len(), failures.join("\n"));
    }

    #[test]
    fn central_european_offsets() {
        let z = CentralEurope;
        assert_eq!(z.offset_at(1_730_973_600), 3600, "November");
        assert_eq!(z.offset_at(1_720_684_800), 7200, "July");
        assert_eq!(z.offset_at(1_711_846_799), 3600, "2024-03-31 00:59:59 UTC");
        assert_eq!(z.offset_at(1_711_846_800), 7200, "2024-03-31 01:00:00 UTC");
        assert_eq!(z.offset_at(1_729_990_799), 7200, "2024-10-27 00:59:59 UTC");
        assert_eq!(z.offset_at(1_729_990_800), 3600, "2024-10-27 01:00:00 UTC");
    }
}
