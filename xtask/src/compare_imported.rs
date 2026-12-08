//! `cargo xt compare imported`: the recorded Prowlarr backup
//! (`compare backup`) imported into dredgr and checked against Prowlarr restored from the
//! same backup: for every indexer both hold, the same id answers the same caps, and the query
//! matrix makes the same requests to the site (method, path and query, body, the login's and the
//! definition's headers) through the same proxy, and the same outcome.
//!
//! Both sides are given one backup derived from the recorded one: its proxies and global proxy
//! kept but pointed at the mock's proxies ([`PROXIES`], [`GLOBAL`]; the recording's ports are
//! `compare backup`'s fake proxies, there only while it records), "bypass local addresses"
//! switched off (every mock site is on loopback: with it on the global proxy would carry
//! nothing) while the bypass list (`127.0.14.*`, the Generic sites) is kept, TorrentLeech
//! (disabled in the recording) switched on and the URL base emptied. A disabled indexer answers
//! 410 on both sides and its login would go unchecked. Everything else is the
//! recording's. So the definition sites go through the HTTP proxy (13City, by its tag) or the
//! global SOCKS5 proxy, the Newznab indexer through the SOCKS5 proxy (its tag; the FlareSolverr
//! it also holds is asked only on a challenge, none here), the other Generic sites straight
//! ([`ROUTES`], checked on Prowlarr's side before anything is compared).
//!
//! The mock serves the recording's Generic sites (`compare_backup::generic_sites`) and, for each
//! definition, a page without rows at its recorded address, with a session and login routes where
//! the definition logs in with `get`, `post` or `form` (the corpus' login site). Prowlarr
//! runs first on the derived backup's data; then `dredgr import` writes it into a new data
//! directory and dredgr serves it. Generic sites' caps fetches are compared as a set over the run
//! (Prowlarr fetches them on first use, dredgr when it starts). Each site request's proxy (`via`
//! in the mock's log) is compared with the request, and per site the proxies' tunnels and
//! proxied requests (address, protocol, the credentials sent) as a set over each side's run.
//!
//! The web interface's user is tried on both after the searches ([`SIGN_INS`]):
//! Prowlarr's sign-in page and dredgr's `POST /dredgr/v1/auth/login` must take the recorded
//! password (twice: dredgr rehashes it at the first) and refuse a wrong one.
//!
//! Written to `verify/golden/<prowlarr>/import/imported.json`: Prowlarr's side (caps, every
//! case's answer and site requests with their proxy, the proxies' uses, the sign-ins); `cargo
//! test` replays the definitions' cases through dredgr's engine with the settings the importer
//! makes of the recorded backup ([`replay`]). Loopback only, inside the rig namespace.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use dredgr_engine::search::CompiledDefinition;
use dredgr_server::catalogue::Catalogue;
use dredgr_server::import::{self, plan};
use serde_json::{Value, json};

use crate::compare::SystemZone;
use crate::compare_backup::{self as recording, DEFINITIONS, KEY};
use crate::corpus_search::{self, Answer, Page};
use crate::{corpus_login, http, rig};

/// Each side's spacing of requests to one site, waited out between cases as `compare` does.
const SPACING: Duration = Duration::from_millis(2100);

/// Headers the transport sets, not the indexer: each system's own (dredgr's user agent,
/// its connection reuse, its decoders' `Accept-Encoding`), or the mock's bookkeeping.
const TRANSPORT_HEADERS: &[&str] =
    &["host", "user-agent", "accept-encoding", "connection", "traceparent", "content-length", "accept"];

/// The backup's proxies as the derived backup points them at the mock's proxies: (Prowlarr's
/// implementation, the address, the mock's settings for it: the credentials the backup gives).
const PROXIES: &[(&str, &str, &str)] = &[
    ("Http", "127.0.21.31", r#"{"username":"proxyuser","password":"proxypass1"}"#),
    ("Socks5", "127.0.21.32", r#"{"username":"proxyuser","password":"proxypass1"}"#),
    ("Socks4", "127.0.21.33", "{}"),
];

/// The global proxy's address (SOCKS5, `globaluser`), and the mock's settings for it.
const GLOBAL: (&str, &str) = ("127.0.21.34", r#"{"username":"globaluser","password":"globalpass1"}"#);

/// The route each indexer's site requests take in the derived backup (`direct`: none), by the
/// rule recorded from Prowlarr: the proxy of lowest id sharing a tag, else the global proxy unless
/// its bypass list (or local bypass, off here) takes the host.
const ROUTES: &[(&str, &str)] = &[
    ("1337x", GLOBAL.0),
    ("TorrentLeech", GLOBAL.0),
    ("13City", PROXIES[0].1),
    ("0DayFiles", GLOBAL.0),
    ("TV feed", "direct"),
    ("Usenet", PROXIES[1].1),
    ("Failing feed", "direct"),
    ("Movies feed", "direct"),
    ("Grab feed", "direct"),
];

/// One indexer of the backup and what it is asked.
struct Job {
    id: u32,
    name: String,
    /// The mock site its requests reach (its log).
    site: String,
    /// The recording's definition (`DEFINITIONS` index), or none for Generic Torznab and Newznab.
    definition: Option<usize>,
    /// For a definition: the settings and base URL the import gives it, the page its site serves.
    settings: Vec<(String, String)>,
    url: String,
    page: Page,
    cases: Vec<(String, Vec<(String, String)>)>,
}

/// One side's answers for one indexer.
struct Side {
    caps_status: u16,
    caps: String,
    answers: Vec<Answer>,
}

fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
    v.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// The recorded backup with its proxies pointed at the mock's, TorrentLeech on and no URL base
/// (the module's comment), as a new zip in `dir`.
fn derive(recorded: &Path, dir: &Path) -> PathBuf {
    let parts = dir.join("derived");
    std::fs::create_dir_all(&parts).expect("dir");
    let ok = std::process::Command::new("unzip")
        .arg("-q")
        .arg("-o")
        .arg(recorded)
        .arg("-d")
        .arg(&parts)
        .status()
        .expect("unzip");
    assert!(ok.success(), "unzip {}", recorded.display());
    let db =
        dredgr_server::store::rusqlite::Connection::open(parts.join("prowlarr.db")).expect("the backup's database");
    let port = rig::MOCK_PROXY_PORT;
    for (implementation, addr, _) in PROXIES {
        let text: String = db
            .query_row("SELECT Settings FROM IndexerProxies WHERE Implementation = ?1", [implementation], |r| r.get(0))
            .unwrap_or_else(|e| panic!("the recording's {implementation} proxy: {e}"));
        let mut settings: Value = serde_json::from_str(&text).expect("a proxy's settings");
        settings["host"] = json!(addr);
        settings["port"] = json!(port);
        let n = db
            .execute(
                "UPDATE IndexerProxies SET Settings = ?1 WHERE Implementation = ?2",
                (serde_json::to_string_pretty(&settings).expect("json"), implementation),
            )
            .expect("point a proxy at the mock");
        assert_eq!(n, 1, "the recording holds one {implementation} proxy");
    }
    let changed = db
        .execute_batch(&format!(
            "UPDATE Config SET Value = '{}' WHERE Key = 'proxyhostname';
             UPDATE Config SET Value = '{port}' WHERE Key = 'proxyport';
             INSERT INTO Config (Key, Value) VALUES ('proxybypasslocaladdresses', 'False');
             UPDATE Indexers SET Enable = 1 WHERE Name = 'TorrentLeech';",
            GLOBAL.0
        ))
        .and_then(|()| db.query_row("SELECT COUNT(*) FROM Indexers WHERE Enable = 0", [], |r| r.get::<_, i64>(0)));
    assert_eq!(changed.expect("derive the backup"), 0, "an indexer is still disabled");
    let global: Vec<(String, String)> = db
        .prepare("SELECT Key, Value FROM Config WHERE Key IN ('proxyenabled', 'proxytype', 'proxybypassfilter') ORDER BY Key")
        .and_then(|mut q| q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
        .expect("the global proxy");
    let want = [("proxybypassfilter", "127.0.14.*,localhost"), ("proxyenabled", "True"), ("proxytype", "Socks5")]
        .map(|(k, v)| (k.to_string(), v.to_string()));
    assert_eq!(global, want, "the recording's global proxy changed");
    drop(db);
    let config = std::fs::read_to_string(parts.join("config.xml")).expect("config.xml");
    assert!(config.contains("<UrlBase>/prowlarr</UrlBase>"), "the recording's URL base changed");
    std::fs::write(parts.join("config.xml"), config.replace("<UrlBase>/prowlarr</UrlBase>", "<UrlBase></UrlBase>"))
        .expect("config.xml");
    let zip = dir.join("derived.zip");
    let ok = std::process::Command::new("zip")
        .arg("-q")
        .arg("-j")
        .arg(&zip)
        .args(["INFO", "config.xml", "prowlarr.db"].map(|f| parts.join(f)))
        .status()
        .expect("zip");
    assert!(ok.success(), "zip {}", zip.display());
    zip
}

/// The mock site of a definition: a page without rows for every request, and where it logs in,
/// a session and the login's routes made for the import's settings. The routes' paths are taken
/// under the site's `/site/<id>/`; the login's redirects lead to the host's root, which the site
/// answers by its own address (`host`).
fn definition_site(n: usize, compiled: &CompiledDefinition, settings: &[(String, String)], page: &Page) {
    let id = DEFINITIONS[n].0;
    let url = recording::mock_url(n, id);
    let host = url.trim_start_matches("http://").split(':').next().expect("host").to_string();
    let kind = if crate::corpus::kind_of(&compiled.definition) == "json" { "json" } else { "html" };
    let mut cfg = json!({"kind": kind, "total": 0, "host": host, "record": true, "fallback": page.to_mock()});
    if matches!(crate::corpus::login_of(&compiled.definition).as_str(), "get" | "post" | "form") {
        let now = unix_now();
        let mut extra = corpus_login::site(compiled, &url, settings, page, now, &SystemZone::new())
            .unwrap_or_else(|e| panic!("{id}: no login site: {e}"));
        let prefix = format!("site/{id}/");
        for route in extra["routes"].as_array_mut().expect("routes") {
            if let Some(rest) = route["path"].as_str().and_then(|p| p.strip_prefix(&prefix)) {
                route["path"] = json!(rest);
            }
        }
        cfg["session"] = extra["session"].take();
        cfg["routes"] = extra["routes"].take();
    }
    crate::baseline::set_site(id, cfg);
}

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// The jobs: every indexer of the plan but the native trackers (compared by `compare native`,
/// their backup rows pointing at the real sites), in id order.
fn jobs(plan: &plan::Plan, custom: &Path) -> Vec<Job> {
    let generic = crate::compare_sync::generic_sites();
    let matrix: Vec<(String, Vec<(String, String)>)> = crate::compare::matrix()
        .into_iter()
        .filter(|(n, _)| !matches!(*n, "path-chars" | "enc-keyword"))
        .map(|(n, p)| (n.to_string(), pairs(&p)))
        .collect();
    plan.indexers
        .iter()
        .filter(|ix| ix.native.is_none())
        .map(|ix| {
            if let Some(file) = &ix.definition {
                let n = DEFINITIONS
                    .iter()
                    .position(|(id, _)| file.file_stem().is_some_and(|s| s == *id))
                    .unwrap_or_else(|| panic!("{}: not a recorded definition", file.display()));
                let compiled = CompiledDefinition::compile(
                    &std::fs::read_to_string(custom.join(format!("{}.yml", DEFINITIONS[n].0))).expect("definition"),
                )
                .expect("compiles");
                let page = corpus_search::empty_page(&compiled.definition);
                let cases = corpus_search::cases(&compiled.definition, &compiled.categories);
                Job {
                    id: ix.id,
                    name: ix.name.clone(),
                    site: DEFINITIONS[n].0.into(),
                    definition: Some(n),
                    settings: ix.settings.clone(),
                    url: ix.base_url.clone(),
                    page,
                    cases,
                }
            } else {
                let site = generic
                    .iter()
                    .find(|g| ix.base_url.contains(&format!("/site/{}/", g.name)))
                    .unwrap_or_else(|| panic!("{}: not a recorded site", ix.base_url))
                    .name;
                let page = Page { content_type: String::new(), body: Vec::new() };
                Job {
                    id: ix.id,
                    name: ix.name.clone(),
                    site: site.into(),
                    definition: None,
                    settings: Vec::new(),
                    url: ix.base_url.clone(),
                    page,
                    cases: matrix.clone(),
                }
            }
        })
        .collect()
}

/// Caps, then the cases one after the other (stopping at the first failure, after which an
/// indexer is in back-off on both sides), through the feed at `base`.
fn ask_all(base: &str, job: &Job) -> Side {
    let caps = http::get(&format!("{base}/{}/api?t=caps&apikey={KEY}", job.id), 120)
        .unwrap_or_else(|e| panic!("{} caps: {e}", job.name));
    let mut seen = corpus_search::site_log(&job.site).len();
    let mut answers = Vec::new();
    let mut last: Option<Instant> = None;
    for (case, params) in &job.cases {
        if let Some(t) = last
            && t.elapsed() < SPACING
        {
            std::thread::sleep(SPACING - t.elapsed());
        }
        let mut a = corpus_search::ask_at(
            base,
            &job.site,
            u64::from(job.id),
            KEY,
            case.clone(),
            params.clone(),
            &job.page.body,
            &mut seen,
        );
        last = Some(Instant::now());
        // The answer's requests are the log's last before `seen`, in order.
        let log = corpus_search::site_log(&job.site);
        let logged = &log[seen - a.upstream.len()..seen];
        for (entry, e) in a.upstream.iter_mut().zip(logged) {
            routed(entry, e);
        }
        let failed = a.status != 200;
        answers.push(a);
        if failed {
            break;
        }
    }
    Side { caps_status: caps.status, caps: caps.body.replace(KEY, "{APIKEY}"), answers }
}

/// A site request's route, from its log entry `e`: the proxy that carried it (`via`, `direct`
/// for none), and a request in absolute form (an HTTP proxy's) written in origin form with
/// `absolute` set, as the engine's replay writes its requests.
fn routed(entry: &mut Value, e: &Value) {
    entry["via"] = json!(e["via"].as_str().unwrap_or("direct"));
    let uri = entry["uri"].as_str().unwrap_or("").to_string();
    if let Some(rest) = uri.strip_prefix("http://").or_else(|| uri.strip_prefix("https://")) {
        entry["uri"] = json!(rest.find('/').map_or("/", |i| &rest[i..]));
        entry["absolute"] = json!(true);
    }
}

fn ask_every(base: &str, jobs: &[Job]) -> Vec<Side> {
    corpus_search::par_map(jobs, jobs.len(), |j| ask_all(base, j))
}

fn is_caps(entry: &Value) -> bool {
    entry["uri"].as_str().is_some_and(|u| u.split(['?', '&']).any(|p| p == "t=caps"))
}

/// The differences between two sides' site requests of one case (caps fetches aside).
fn diff_upstream(p: &[Value], d: &[Value]) -> Vec<String> {
    let (p, d): (Vec<&Value>, Vec<&Value>) =
        (p.iter().filter(|e| !is_caps(e)).collect(), d.iter().filter(|e| !is_caps(e)).collect());
    let uris = |v: &[&Value]| {
        v.iter()
            .map(|e| format!("{} {}", e["method"].as_str().unwrap_or(""), e["uri"].as_str().unwrap_or("")))
            .collect::<Vec<_>>()
            .join(" ; ")
    };
    if p.len() != d.len() {
        return vec![format!(
            "Prowlarr sent {} request(s), dredgr {}: prowlarr [{}] dredgr [{}]",
            p.len(),
            d.len(),
            uris(&p),
            uris(&d)
        )];
    }
    let headers = |e: &Value| -> BTreeSet<(String, String)> {
        e["headers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|kv| Some((kv[0].as_str()?.to_ascii_lowercase(), kv[1].as_str()?.to_string())))
            .filter(|(k, _)| !TRANSPORT_HEADERS.contains(&k.as_str()))
            .collect()
    };
    let mut out = Vec::new();
    for (n, (a, b)) in p.iter().zip(&d).enumerate() {
        for k in ["method", "uri", "body", "status", "via", "absolute"] {
            if a[k] != b[k] {
                out.push(format!("request {n}: {k}: prowlarr {} | dredgr {}", a[k], b[k]));
            }
        }
        let (ha, hb) = (headers(a), headers(b));
        if ha != hb {
            out.push(format!(
                "request {n} ({}): headers only Prowlarr's {:?} | only dredgr's {:?}",
                a["uri"],
                ha.difference(&hb).collect::<Vec<_>>(),
                hb.difference(&ha).collect::<Vec<_>>()
            ));
        }
    }
    out
}

/// Items dredgr answers and Prowlarr drops, each declared in `verify/EXPLAINED.toml`: (site,
/// title, the difference).
const DECLARED_ITEMS: &[(&str, &str, &str)] = &[
    ("synctv", "Small Two 2024", "an item in a standard category the caps do not list"),
    ("syncnzb", "10 Torznab attributes in a Newznab feed", "Torznab-namespace attributes in a Newznab feed"),
];

/// Every difference between Prowlarr's side and dredgr's for one indexer. `caps_failed`: the
/// site refused the caps fetch.
fn diff(job: &Job, p: &Side, d: &Side, caps_failed: bool) -> Vec<String> {
    let mut out = Vec::new();
    // A failed caps fetch: Prowlarr answers its error (500), dredgr the back-off answer (429)
    // as for any failure of the site (EXPLAINED: a Generic indexer's caps request when the
    // site's caps fetch fails).
    if caps_failed && p.caps_status == 500 && d.caps_status == 429 && d.caps.contains("due to recent failures") {
        out.push("caps: declared difference: a failed caps fetch answers the back-off 429, Prowlarr 500".into());
    } else if p.caps_status != d.caps_status {
        out.push(format!("caps: status prowlarr {} | dredgr {}", p.caps_status, d.caps_status));
    } else if p.caps_status == 200 {
        let ours = d.caps.replace(
            &format!("<server title=\"{}\" />", dredgr_server::torznab::SERVER_TITLE),
            "<server title=\"Prowlarr\" />",
        );
        match crate::corpus::caps_compare(&p.caps, &ours) {
            Ok(None) => {}
            Ok(Some(declared)) => out.push(format!("caps: declared difference: {declared}")),
            Err(e) => out.push(format!("caps: {e}")),
        }
    }
    if p.answers.len() != d.answers.len() {
        out.push(format!("cases: Prowlarr answered {}, dredgr {}", p.answers.len(), d.answers.len()));
    }
    for (a, b) in p.answers.iter().zip(&d.answers) {
        let titles = |x: &Answer| -> Option<Vec<String>> {
            (x.status == 200).then(|| {
                crate::compare::feed_items(&x.body)
                    .iter()
                    .map(|i| i.get("title").cloned().unwrap_or_default())
                    .collect()
            })
        };
        let (theirs, mut ours) = (titles(a), titles(b));
        let mut declared = Vec::new();
        if let Some(o) = &mut ours {
            o.retain(|t| match DECLARED_ITEMS.iter().find(|(site, title, _)| *site == job.site && title == t) {
                Some((_, _, why)) if theirs.as_ref().is_some_and(|p| !p.contains(t)) => {
                    declared.push(*why);
                    false
                }
                _ => true,
            });
        }
        if theirs != ours {
            out.push(format!(
                "{}: answer prowlarr {} {:?} | dredgr {} {:?} {:.200}",
                a.case, a.status, theirs, b.status, ours, b.body
            ));
        }
        for why in declared {
            out.push(format!("{}: declared difference: {why}", a.case));
        }
        for x in diff_upstream(&a.upstream, &b.upstream) {
            out.push(format!("{}: {x}", a.case));
        }
    }
    out
}

/// The next sequence number of the mock's proxy log.
fn proxy_mark() -> u64 {
    let log = crate::compare::mock("GET", "/__mock/proxylog", None).json();
    log.as_array().and_then(|l| l.last()).and_then(|e| e["seq"].as_u64()).map_or(0, |s| s + 1)
}

/// The host a proxy log entry's target names (`host:port`, `name host:port`, or an HTTP proxy's
/// `METHOD http://host:port/...`).
fn target_host(e: &Value) -> String {
    let t = e["target"].as_str().unwrap_or("");
    let t = t.strip_prefix("name ").unwrap_or(t);
    let t = t.split_once("://").map_or(t, |(_, rest)| rest);
    t.split([':', '/']).next().unwrap_or("").to_string()
}

/// What the mock's proxies did for `host` between two marks: every tunnel or proxied request that
/// went through (proxy, protocol, the credentials sent), as a set; and every other outcome but an
/// HTTP proxy's 407 (Prowlarr sends its credentials only when asked, dredgr with the first try:
/// EXPLAINED `proxy-credentials-unasked`).
fn proxy_uses(log: &[Value], from: u64, to: u64, host: &str) -> (BTreeSet<String>, Vec<String>) {
    let mut ok = BTreeSet::new();
    let mut other = Vec::new();
    for e in log.iter().filter(|e| e["seq"].as_u64().is_some_and(|s| (from..to).contains(&s)) && target_host(e) == host)
    {
        let line = format!(
            "{} {} {}:{}",
            e["proxy"].as_str().unwrap_or(""),
            e["kind"].as_str().unwrap_or(""),
            e["username"].as_str().unwrap_or(""),
            e["password"].as_str().unwrap_or("")
        );
        match e["outcome"].as_str().unwrap_or("") {
            "ok" => {
                ok.insert(line);
            }
            "auth required" => {}
            o => other.push(format!("{line}: {o} ({})", e["target"])),
        }
    }
    (ok, other)
}

fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.split([':', '/']).next().unwrap_or("").to_string()
}

/// Where Prowlarr's site requests went over its run (caps fetches too), against [`ROUTES`]: the
/// derived backup must route as the module says, or the comparison would not test what it claims.
fn check_routes(jobs: &[Job], from: &[usize], to: &[usize]) -> Vec<String> {
    let mut out = Vec::new();
    for (i, j) in jobs.iter().enumerate() {
        let want = ROUTES
            .iter()
            .find(|(n, _)| *n == j.name)
            .map(|(_, r)| *r)
            .unwrap_or_else(|| panic!("{}: no route in ROUTES", j.name));
        let log = corpus_search::site_log(&j.site);
        let got: BTreeSet<&str> = log[from[i].min(log.len())..to[i].min(log.len())]
            .iter()
            .map(|e| e["via"].as_str().unwrap_or("direct"))
            .collect();
        if got.iter().copied().ne([want]) {
            out.push(format!("{}: Prowlarr's requests went {got:?}, the derived backup routes them {want}", j.name));
        }
    }
    out
}

/// The caps fetches a side sent a site over the run, as a set of URIs, the site's answers and
/// the proxy that carried them (`direct`: none).
fn caps_fetches(site: &str, from: usize, to: usize) -> BTreeSet<(String, u64, String)> {
    let log = corpus_search::site_log(site);
    log[from.min(log.len())..to.min(log.len())]
        .iter()
        .filter(|e| is_caps(e))
        .filter_map(|e| {
            Some((
                e["uri"].as_str()?.to_string(),
                e["status"].as_u64()?,
                e["via"].as_str().unwrap_or("direct").to_string(),
            ))
        })
        .collect()
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let golden = rig::root().join(format!("verify/golden/prowlarr-{version}/import"));
    let dir = rig::run_dir().join("compare-imported");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("dir");
    let zip_path = derive(&golden.join("backup.zip"), &dir);
    let zip = std::fs::read(&zip_path).expect("derived backup");

    let custom = dir.join("definitions");
    recording::write_definitions(&custom);
    let backup = import::read(&zip, &dir.join("scratch.db")).expect("the derived backup reads");
    let catalogue = Catalogue::new(vec![custom.clone()]);
    let planned = plan::plan(&backup, |id| catalogue.find(id), unix_now());
    let off: Vec<u32> =
        planned.indexers.iter().filter(|i| !i.options.enable && i.native.is_none()).map(|i| i.id).collect();
    assert!(off.is_empty(), "the derived backup's indexers {off:?} are imported switched off");
    let jobs = jobs(&planned, &custom);
    let not_imported: Vec<String> = backup
        .indexers
        .iter()
        .filter(|i| !planned.indexers.iter().any(|p| p.id == i.id))
        .map(|i| format!("{} {}", i.id, i.name))
        .collect();
    eprintln!(
        "indexers compared: {:?}; not imported (reported by the import): {not_imported:?}",
        jobs.iter().map(|j| (j.id, j.name.as_str())).collect::<Vec<_>>()
    );

    recording::generic_sites();
    for j in &jobs {
        if let Some(n) = j.definition {
            let compiled = CompiledDefinition::compile(
                &std::fs::read_to_string(custom.join(format!("{}.yml", DEFINITIONS[n].0))).expect("definition"),
            )
            .expect("compiles");
            definition_site(n, &compiled, &j.settings, &j.page);
        }
    }
    for (_, addr, cfg) in PROXIES.iter().chain([&("global", GLOBAL.0, GLOBAL.1)]) {
        assert_eq!(
            crate::compare::mock("PUT", &format!("/__mock/proxies/{addr}"), Some(cfg)).status,
            200,
            "the mock's proxy {addr}"
        );
    }
    let sites: Vec<String> = jobs.iter().map(|j| j.site.clone()).collect();
    let marks = || sites.iter().map(|s| corpus_search::site_log(s).len()).collect::<Vec<_>>();

    let data = dir.join("prowlarr");
    std::fs::create_dir_all(&data).expect("Prowlarr's data");
    for f in ["config.xml", "prowlarr.db"] {
        std::fs::copy(dir.join("derived").join(f), data.join(f)).expect("Prowlarr's data");
    }
    recording::write_definitions(&data.join("Definitions/Custom"));
    let before = marks();
    let p_before = proxy_mark();
    let mut prowlarr = rig::start_prowlarr_at(&data);
    assert_eq!(prowlarr.key, KEY);
    eprintln!("Prowlarr {} on the derived backup", prowlarr.version);
    let t = Instant::now();
    let theirs = ask_every(&rig::prowlarr_url(""), &jobs);
    eprintln!("Prowlarr answered in {:.0} s", t.elapsed().as_secs_f64());
    let their_logins: Vec<bool> = SIGN_INS.iter().map(|(_, password)| prowlarr_signs_in(password)).collect();
    prowlarr.proc.stop();
    let between = marks();
    let p_between = proxy_mark();
    let wrong = check_routes(&jobs, &before, &between);
    if !wrong.is_empty() {
        println!(
            "compare imported: Prowlarr did not route the derived backup as expected; nothing compared:\n{}",
            wrong.join("\n")
        );
        return false;
    }

    let bin = rig::dredgr_bin();
    let config = dir.join("dredgr.json");
    let listen = format!("127.0.0.1:{}", rig::DREDGR_PORT);
    std::fs::write(&config, json!({"listen": listen, "api_key": KEY, "data_dir": dir.join("dredgr"), "definitions_url": "", "definitions": [custom]}).to_string()).expect("config");
    let out = std::process::Command::new(&bin)
        .arg("import")
        .arg(&zip_path)
        .arg("--config")
        .arg(&config)
        .output()
        .expect("dredgr import");
    eprintln!("dredgr import:\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "dredgr import failed");
    let mut dredgr = rig::start_dredgr_at(&bin, &config, "compare-imported-dredgr.log");
    let t = Instant::now();
    let ours = ask_every(&dredgr.base, &jobs);
    eprintln!("dredgr answered in {:.0} s", t.elapsed().as_secs_f64());
    let our_logins: Vec<bool> = SIGN_INS.iter().map(|(_, password)| dredgr_signs_in(&dredgr.base, password)).collect();
    dredgr.proc.stop();
    let after = marks();
    let p_after = proxy_mark();
    let plog = crate::compare::mock("GET", &format!("/__mock/proxylog?since={p_before}"), None)
        .json()
        .as_array()
        .cloned()
        .unwrap_or_default();

    let mut failed = false;
    let mut docs = Vec::new();
    for (i, j) in jobs.iter().enumerate() {
        let (pc, dc) = (caps_fetches(&j.site, before[i], between[i]), caps_fetches(&j.site, between[i], after[i]));
        let caps_failed = !dc.is_empty() && dc.iter().all(|(_, status, _)| *status != 200);
        let mut diffs = diff(j, &theirs[i], &ours[i], caps_failed);
        if pc != dc {
            diffs.push(format!("caps fetches: prowlarr {pc:?} | dredgr {dc:?}"));
        }
        let host = host_of(&j.url);
        let ((pu, pother), (du, dother)) =
            (proxy_uses(&plog, p_before, p_between, &host), proxy_uses(&plog, p_between, p_after, &host));
        if pu != du {
            diffs.push(format!("proxies: prowlarr {pu:?} | dredgr {du:?}"));
        }
        diffs.extend(pother.iter().map(|o| format!("proxies: prowlarr's {o}")));
        diffs.extend(dother.iter().map(|o| format!("proxies: dredgr's {o}")));
        let real: Vec<&String> = diffs.iter().filter(|d| !d.contains("declared difference")).collect();
        println!(
            "{:>2} {:<14} {:>2} cases: {}",
            j.id,
            j.name,
            theirs[i].answers.len(),
            if real.is_empty() { "equal".to_string() } else { format!("{} difference(s)", real.len()) }
        );
        for d in &diffs {
            println!("     {d}");
        }
        failed |= !real.is_empty();
        let mut doc = json!({
            "id": j.id, "name": j.name, "site": j.site,
            "caps": {"status": theirs[i].caps_status, "body": theirs[i].caps},
            "capsFetches": pc,
            "proxies": pu,
        });
        if let Some(n) = j.definition {
            let src = crate::corpus::sources().into_iter().find(|s| s.id == DEFINITIONS[n].0).expect("source");
            let mut g =
                corpus_search::golden(&version, &src, &j.url, &j.settings, &j.page, unix_now(), &theirs[i].answers);
            g["cases_planned"] = json!(j.cases.len());
            doc["search"] = g;
        } else {
            // The sites' answers are the mock's fixed pages (`compare_backup::generic_sites`).
            let mut cases: Vec<Value> = theirs[i].answers.iter().map(corpus_search::case_json).collect();
            for u in cases.iter_mut().flat_map(|c| c["upstream"].as_array_mut().expect("upstream").iter_mut()) {
                let u = u.as_object_mut().expect("request");
                u.remove("resp_body");
                u.remove("resp_headers");
            }
            doc["cases"] = json!(cases);
        }
        docs.push(doc);
    }
    let sign_ins: Vec<Value> =
        SIGN_INS.iter().zip(&their_logins).map(|((what, _), ok)| json!({"password": what, "signedIn": ok})).collect();
    let same = their_logins == our_logins && their_logins == [true, false, true];
    println!(
        "   sign-in        {} tries: {}",
        SIGN_INS.len(),
        if same { "equal".to_string() } else { format!("Prowlarr {their_logins:?} | dredgr {our_logins:?}") }
    );
    failed |= !same;
    if failed {
        println!("\ncompare imported: dredgr differs from Prowlarr on the imported backup; nothing written");
        return false;
    }
    let doc = json!({
        "prowlarr": version,
        "backup": "backup.zip with its proxies and global proxy pointed at the mock's proxies, local addresses not bypassed, TorrentLeech on, no URL base (xtask/src/compare_imported.rs)",
        "notImported": not_imported,
        "indexers": docs,
        "signIn": sign_ins,
    });
    let text = serde_json::to_string_pretty(&doc).expect("json");
    std::fs::write(golden.join("imported.json"), text + "\n").expect("write golden");
    println!(
        "\ncompare imported: every imported indexer answers as Prowlarr's; written to {}",
        golden.join("imported.json").display()
    );
    true
}

/// The sign-ins tried on each side, in order (the user is the recording's `riguser`): the
/// recorded password, a wrong one, the recorded one again (dredgr has rehashed it by then).
const SIGN_INS: [(&str, &str); 3] = [
    ("the recorded one", recording::PASSWORD),
    ("a wrong one", "rigpassword2"),
    ("the recorded one again", recording::PASSWORD),
];

/// Whether Prowlarr's sign-in page takes `password`: it answers both with a redirect, to the
/// sign-in page with `loginFailed` for a wrong one; a good one sets a cookie.
fn prowlarr_signs_in(password: &str) -> bool {
    let r = http::request(
        "POST",
        &rig::prowlarr_url("/login"),
        &[("Content-Type", "application/x-www-form-urlencoded")],
        Some(&format!("username=riguser&password={password}")),
        30,
    )
    .expect("Prowlarr's sign-in");
    let location = r.header("location").unwrap_or("");
    let ok = r.status / 100 == 3 && !location.contains("loginFailed");
    assert!(
        r.status / 100 == 3 && (!ok || r.header("set-cookie").is_some()),
        "Prowlarr's sign-in: {} {:?}",
        r.status,
        r.headers
    );
    ok
}

/// Whether dredgr's `POST /dredgr/v1/auth/login` takes `password` (200, 401 otherwise), its
/// cookie then signing the GUI's API in.
fn dredgr_signs_in(base: &str, password: &str) -> bool {
    let body = json!({"username": "riguser", "password": password, "rememberMe": false}).to_string();
    let r = http::request(
        "POST",
        &format!("{base}/dredgr/v1/auth/login"),
        &[("Content-Type", "application/json")],
        Some(&body),
        30,
    )
    .expect("dredgr's sign-in");
    assert!(matches!(r.status, 200 | 401), "dredgr's sign-in: {} {:.300}", r.status, r.body);
    if r.status != 200 {
        return false;
    }
    let cookie = r.header("set-cookie").and_then(|c| c.split(';').next()).expect("the login cookie").to_string();
    let auth = http::request("GET", &format!("{base}/dredgr/v1/auth"), &[("Cookie", &cookie)], None, 30)
        .expect("GET /auth")
        .json();
    assert_eq!((&auth["signedIn"], &auth["username"]), (&json!(true), &json!("riguser")), "{auth}");
    true
}

/// The recording of the imported backup replayed: the recorded backup planned as `dredgr import`
/// plans it, each definition indexer's settings and base URL equal to those the run gave dredgr,
/// and dredgr's engine with them sends Prowlarr's requests for every case and ends as Prowlarr's
/// search did.
/// (The Generic indexers' requests are checked by the run itself, through dredgr's server.)
#[cfg(test)]
mod replay {
    use dredgr_engine::search::CompiledDefinition;
    use serde_json::Value;

    use crate::compare_backup::{DEFINITIONS, definition_text};
    use crate::rig;

    #[test]
    fn imported_definitions_search_as_prowlarrs() {
        let version = rig::pin("PROWLARR_VERSION");
        let path = rig::root().join(format!("verify/golden/prowlarr-{version}/import/imported.json"));
        let doc: Value = serde_json::from_str(
            &std::fs::read_to_string(&path)
                .unwrap_or_else(|_| panic!("{} is missing: run `cargo xt compare imported`", path.display())),
        )
        .expect("json");
        let (_, _, plan, _) = crate::compare_backup::plan_replay::planned();
        let sources = crate::corpus::sources();
        let mut failures = Vec::new();
        let mut definitions = 0;
        for ix in doc["indexers"].as_array().expect("indexers") {
            let Some(g) = ix.get("search") else { continue };
            let id = ix["id"].as_u64().expect("id") as u32;
            let planned =
                plan.indexers.iter().find(|i| i.id == id).unwrap_or_else(|| panic!("indexer {id} is not imported"));
            let settings: Vec<(String, String)> = crate::corpus_search::pairs(&g["settings"]);
            assert_eq!(planned.settings, settings, "indexer {id}: the import's settings against the run's");
            assert_eq!(planned.base_url, g["url"].as_str().expect("url"), "indexer {id}: base URL");
            let name = g["definition"].as_str().expect("definition");
            let n = DEFINITIONS.iter().position(|(d, _)| *d == name).expect("a recorded definition");
            let src = sources.iter().find(|s| s.id == name).expect("source");
            assert_eq!(
                g["sha1"].as_str(),
                Some(src.sha1.as_str()),
                "{name} changed upstream: run `cargo xt compare imported` again"
            );
            let compiled = CompiledDefinition::compile(&definition_text(n, &src.text)).expect("compiles");
            match crate::corpus_search::replay(g, &compiled, &crate::compare::CentralEurope) {
                Ok(true) => {}
                Ok(false) => failures.push(format!("{id} {name}: Prowlarr stopped before the last case")),
                Err(f) => failures.extend(f.into_iter().map(|f| format!("{id} {name}: {f}"))),
            }
            definitions += 1;
        }
        assert_eq!(definitions, DEFINITIONS.len(), "every recorded definition is replayed");
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// The proxy routes are in the recording: every request of Prowlarr's went the way [`ROUTES`]
    /// says, and each proxied site's proxy uses name that proxy with the backup's credentials.
    #[test]
    fn imported_requests_went_through_the_backups_proxies() {
        let version = rig::pin("PROWLARR_VERSION");
        let path = rig::root().join(format!("verify/golden/prowlarr-{version}/import/imported.json"));
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("imported.json")).expect("json");
        let mut proxied = 0;
        for ix in doc["indexers"].as_array().expect("indexers") {
            let name = ix["name"].as_str().expect("name");
            let want = super::ROUTES
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, r)| *r)
                .unwrap_or_else(|| panic!("{name}: no route"));
            let cases = ix["search"]["cases"].as_array().or_else(|| ix["cases"].as_array()).expect("cases");
            let caps = ix["capsFetches"].as_array().expect("capsFetches").iter().map(|f| f[2].as_str().expect("via"));
            let vias: Vec<&str> = cases
                .iter()
                .flat_map(|c| c["upstream"].as_array().expect("upstream"))
                .map(|e| e["via"].as_str().expect("via"))
                .chain(caps)
                .collect();
            assert!(!vias.is_empty() && vias.iter().all(|v| *v == want), "{name}: {vias:?}, want {want}");
            let uses: Vec<&str> =
                ix["proxies"].as_array().expect("proxies").iter().map(|u| u.as_str().expect("use")).collect();
            if want == "direct" {
                assert!(uses.is_empty(), "{name}: {uses:?}");
                continue;
            }
            let creds = if want == super::GLOBAL.0 { "globaluser:globalpass1" } else { "proxyuser:proxypass1" };
            assert!(
                !uses.is_empty() && uses.iter().all(|u| u.starts_with(&format!("{want}:")) && u.ends_with(creds)),
                "{name}: {uses:?}"
            );
            proxied += 1;
        }
        assert_eq!(proxied, 5, "the HTTP proxy, the SOCKS5 proxy and the global proxy carry five indexers");
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn proxy_log_targets_and_uses() {
        for (target, host) in [
            ("127.0.16.3:18100", "127.0.16.3"),
            ("name sonarr.example:443", "sonarr.example"),
            ("GET http://127.0.16.3:18100/site/x/?q=1", "127.0.16.3"),
        ] {
            assert_eq!(super::target_host(&json!({"target": target})), host);
        }
        let log = [
            json!({"seq": 4, "proxy": "127.0.21.31:18200", "kind": "http", "target": "GET http://127.0.16.3:18100/a", "outcome": "auth required"}),
            json!({"seq": 5, "proxy": "127.0.21.31:18200", "kind": "http", "target": "GET http://127.0.16.3:18100/a", "username": "u", "password": "p", "outcome": "ok"}),
            json!({"seq": 6, "proxy": "127.0.21.34:18200", "kind": "socks5", "target": "127.0.16.3:18100", "username": "u", "password": "x", "outcome": "auth refused"}),
            json!({"seq": 7, "proxy": "127.0.21.34:18200", "kind": "socks5", "target": "127.0.16.4:18100", "outcome": "ok"}),
            json!({"seq": 9, "proxy": "127.0.21.31:18200", "kind": "http", "target": "GET http://127.0.16.3:18100/b", "outcome": "ok"}),
        ];
        let (ok, other) = super::proxy_uses(&log, 4, 9, "127.0.16.3");
        assert_eq!(ok.into_iter().collect::<Vec<_>>(), ["127.0.21.31:18200 http u:p"]);
        assert_eq!(other.len(), 1, "{other:?}");
        assert!(other[0].contains("auth refused"));
    }

    #[test]
    fn another_route_is_a_difference() {
        let prowlarr = [json!({"method": "GET", "uri": "/a", "body": "", "status": 200, "via": "127.0.21.34"})];
        assert!(super::diff_upstream(&prowlarr, &prowlarr).is_empty());
        for (k, v) in [("via", json!("direct")), ("absolute", json!(true))] {
            let mut dredgr = prowlarr.clone();
            dredgr[0][k] = v;
            let d = super::diff_upstream(&prowlarr, &dredgr);
            assert!(d.len() == 1 && d[0].contains(k), "{k}: {d:?}");
        }
    }

    #[test]
    fn a_proxied_request_is_compared_in_origin_form() {
        let mut entry = json!({"uri": "http://127.0.16.3:18100/site/13city/browse?q=a"});
        super::routed(&mut entry, &json!({"via": "127.0.21.31"}));
        assert_eq!(entry, json!({"uri": "/site/13city/browse?q=a", "via": "127.0.21.31", "absolute": true}));
        let mut entry = json!({"uri": "/api?t=caps"});
        super::routed(&mut entry, &json!({}));
        assert_eq!(entry, json!({"uri": "/api?t=caps", "via": "direct"}));
    }
}
