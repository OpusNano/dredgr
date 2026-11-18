//! `cargo xt arr flare` (PX-b3, D-224): real Sonarr 4 through dredgr and through Prowlarr to a
//! site behind a bot check, the indexer bound to a FlareSolverr (both played by the mock: its
//! `clearance` and its solver at 127.0.22.9, as `compare flare`).
//!
//! One Generic Torznab site (`arr limits`' page: two releases of the seeded episode, each with
//! a torrent file) behind Cloudflare's challenge, indexer 1 in both managers, tagged with the
//! solver's tag. Per manager, with a clearance cookie neither has seen: Sonarr (on F3's seeded
//! database, its Torrent Blackhole client) adds the indexer (its Test), searches the episode
//! interactively, grabs a release (the file written must be the site's) and runs an RSS sync;
//! then the solver fails and the site's cookie changes: Sonarr searches again and must get the
//! failure and back the indexer off. Recorded per step: what Sonarr answered, the releases, the
//! files written, the requests the site got and the solver's calls (printed; dredgr calls as
//! often or less, EXPLAINED `solver-cookies-kept-for-the-indexer`), and Sonarr's back-off. The
//! managers' records must be equal (the back-off's end to 15 s). Nothing is written to
//! `verify/` or `bench/`; loopback only, inside the rig namespace (~1.5 min).

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use crate::arr::{LogMark, add_blackhole, add_to_app, api, app_log, app_log_len, start_dredgr, start_prowlarr};
use crate::arr_limits::{TORRENT, backoff, files, site_page};
use crate::baseline::{log_mark, mock_log_since, set_site};
use crate::compare::mock;
use crate::compare_flare::{JUST_A_MOMENT, PING, SOLVER_UA};
use crate::compare_newznab::{RSS, answer, page};
use crate::rig::{self, Arr, Sut};

const SITE: &str = "arrflare";
const SOLVER: &str = "127.0.22.9";
const TAG: &str = "arrfs";

fn site_url() -> String {
    format!("http://127.0.12.6:{}/site/{SITE}/", rig::MOCK_PORT)
}

fn solver_url() -> String {
    format!("http://{SOLVER}:{}/", rig::MOCK_PORT)
}

/// The site behind Cloudflare's challenge, which lets through the cookie `clearance` sent with
/// the solver's agent.
fn put_site(url: &str, clearance: &str) {
    let routes = json!([
        {"path": "api", "query": "t=caps", "content_type": "application/xml", "body": page("tzcaps-all.xml")},
        {"path": "dl/1.torrent", "content_type": "application/x-bittorrent", "body": TORRENT},
        {"path": "dl/2.torrent", "content_type": "application/x-bittorrent", "body": TORRENT},
    ]);
    let challenge = json!({"status": 403, "headers": [["Server", "cloudflare"]], "body": JUST_A_MOMENT});
    let clearance = json!({"cookie": clearance, "user_agent": SOLVER_UA, "challenge": challenge, "unsolvable": false});
    set_site(SITE, json!({"kind": "xml", "total": 0, "record": true, "routes": routes, "fallback": answer(200, RSS, &site_page(url)), "clearance": clearance}));
}

/// The solver working (`{}`) or failing as `fault` says.
fn put_solver(fault: &str) {
    let mut cfg: Value = serde_json::from_str(fault).expect("solver config");
    cfg["user_agent"] = json!(SOLVER_UA);
    assert_eq!(mock("PUT", &format!("/__mock/solvers/{SOLVER}"), Some(&cfg.to_string())).status, 200);
}

fn solver_calls() -> u64 {
    mock("GET", "/__mock/stats", None).json()["solver_entries"].as_u64().expect("the mock's solver entries")
}

/// The solver and indexer 1 in both managers, sharing a tag.
fn add_both(dredgr: &Sut, prowlarr: &Sut, url: &str) {
    let d = |method: &str, path: &str, body: Value| {
        let r = api(&dredgr.base, &dredgr.key, method, path, Some(&body.to_string()));
        assert_eq!(r.status, 201, "dredgr {path}: {:.400}", r.body);
        r.json()["id"].as_u64().expect("id")
    };
    let tag = d("POST", "/dredgr/v1/tags", json!({"label": TAG}));
    d("POST", "/dredgr/v1/proxies", json!({"name": "fs", "kind": "flaresolverr", "url": solver_url(), "tags": [tag]}));
    assert_eq!(d("POST", "/dredgr/v1/indexers?forceSave=true", json!({"name": SITE, "kind": "torznab", "baseUrl": url, "tags": [tag]})), 1);

    let base = rig::prowlarr_url("");
    let p = |method: &str, path: &str, body: &Value| api(&base, &prowlarr.key, method, path, Some(&body.to_string()));
    let tag = p("POST", "/api/v1/tag", &json!({"label": TAG})).json()["id"].as_u64().expect("tag id");
    let pschema = api(&base, &prowlarr.key, "GET", "/api/v1/indexerproxy/schema", None).json().as_array().cloned().expect("proxy schema");
    let r = p("POST", "/api/v1/indexerproxy", &crate::compare_flare::solver_item(&pschema, "fs", &solver_url(), None, &[tag]));
    assert_eq!(r.status, 201, "Prowlarr: the solver: {:.400}", r.body);
    let schema = api(&base, &prowlarr.key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    let mut item = crate::compare_newznab::generic_item(&schema, "Torznab", SITE, url.trim_end_matches('/'), None, None);
    item["tags"] = json!([tag]);
    let r = p("POST", "/api/v1/indexer?forceSave=true", &item);
    assert_eq!((r.status, r.json()["id"].as_u64()), (201, Some(1)), "Prowlarr: adding {SITE}: {:.400}", r.body);
}

/// The requests the app sent the manager since `from` ("Downloading Feed"), and its warnings
/// and errors about the manager or its indexer (not the app's own, as its start's
/// notification and clock checks), the manager's address taken out.
fn sent(app: &Arr, m: &Sut, from: LogMark) -> (usize, Vec<String>) {
    let log = app_log(app, from);
    let feed = log.lines().filter(|l| l.contains("|Downloading Feed ")).count();
    let ours = |l: &str| l.contains(&m.base) || l.contains(&format!("{} flare", m.name));
    let warned = log.lines().filter(|l| (l.contains("|Warn|") || l.contains("|Error|")) && ours(l)).map(|l| l.split('|').skip(2).collect::<Vec<_>>().join("|").replace(&m.base, "{manager}")).collect();
    (feed, warned)
}

/// The site's requests since `mark`: path and status.
fn site_asked(mark: u64) -> Vec<String> {
    mock_log_since(mark).iter().filter(|e| e["site"] == SITE).map(|e| format!("{} {}", e["uri"].as_str().unwrap_or("?"), e["status"])).collect()
}

/// One manager's run with a clearance cookie of its own: each step's record (compared between
/// managers) and the back-offs; the solver's calls per step are printed.
fn through(app: &Arr, m: &Sut, schema: &[Value], folder: &Path, url: &str, clearance: &str) -> (Vec<Value>, Vec<Option<i64>>) {
    for f in files(folder) {
        std::fs::remove_file(f).expect("empty the blackhole folder");
    }
    put_solver("{}");
    put_site(url, clearance);
    let mut steps = Vec::new();
    let mut backoffs = Vec::new();
    let note = |label: &str, mut v: Value, from: LogMark, mark: u64, calls: u64, steps: &mut Vec<Value>| {
        let (feed, warned) = sent(app, m, from);
        let asked = site_asked(mark);
        eprintln!("  {:8} {label}: {v}; sent {feed}, site {asked:?}, solver calls {}", m.name, solver_calls() - calls);
        for w in &warned {
            eprintln!("    log {w:.300}");
        }
        v["step"] = json!(label);
        v["warned"] = json!(!warned.is_empty());
        // What the site finally answered (the challenges before a solution are the managers' own).
        v["site_answered"] = json!(asked.last().map(|a| a.rsplit(' ').next().unwrap_or("").to_string()));
        steps.push(v);
    };
    let site = crate::arr::Site { kind: "flare", name: SITE.into(), url: url.into(), id: 1 };
    let (from, mark, calls) = (app_log_len(app), log_mark(), solver_calls());
    let a = add_to_app(app, schema, m, &site, Some(&[5000]));
    note("add (the app's Test)", json!({"status": a.status, "message": a.message}), from, mark, calls, &mut steps);
    let Some(app_id) = a.id else { return (steps, backoffs) };
    backoffs.push(backoff(app, app_id));

    let search = |label: &str, steps: &mut Vec<Value>, backoffs: &mut Vec<Option<i64>>| -> Vec<Value> {
        std::thread::sleep(Duration::from_millis(2100));
        let (from, mark, calls) = (app_log_len(app), log_mark(), solver_calls());
        let r = crate::http::request("GET", &app.url("/api/v3/release?episodeId=2"), &[("X-Api-Key", &app.key)], None, 120).unwrap_or_else(|e| panic!("search: {e}"));
        let ours: Vec<Value> = serde_json::from_str::<Value>(&r.body).unwrap_or_else(|_| panic!("{label}: {} {:.300}", r.status, r.body)).as_array().cloned().unwrap_or_default().into_iter().filter(|x| x["indexerId"].as_u64() == Some(app_id)).collect();
        let mut titles: Vec<String> = ours.iter().filter_map(|x| x["title"].as_str().map(str::to_string)).collect();
        titles.sort();
        note(label, json!({"status": r.status, "releases": titles}), from, mark, calls, steps);
        backoffs.push(backoff(app, app_id));
        ours
    };
    let mut releases = search("search", &mut steps, &mut backoffs);
    releases.sort_by_key(|r| r["title"].as_str().unwrap_or("").to_string());
    if let Some(pick) = releases.first() {
        std::thread::sleep(Duration::from_millis(2100));
        let (from, mark, calls) = (app_log_len(app), log_mark(), solver_calls());
        let before = files(folder).len();
        let r = api(&app.url(""), &app.key, "POST", "/api/v3/release", Some(&json!({"guid": pick["guid"], "indexerId": app_id, "episodeId": 2}).to_string()));
        let wrote: Vec<bool> = files(folder).iter().skip(before).map(|f| std::fs::read(f).is_ok_and(|b| b == TORRENT.as_bytes())).collect();
        note("grab", json!({"status": r.status, "wrote_the_sites_file": wrote}), from, mark, calls, &mut steps);
        backoffs.push(backoff(app, app_id));
    }
    std::thread::sleep(Duration::from_millis(2100));
    let (from, mark, calls) = (app_log_len(app), log_mark(), solver_calls());
    let (_, status) = crate::arr::command(app, "RssSync");
    note("RSS sync", json!({"status": status}), from, mark, calls, &mut steps);
    backoffs.push(backoff(app, app_id));

    // The solver fails and the site's cookie changes: the search fails, the app backs off.
    put_solver(r#"{"fault":"error"}"#);
    put_site(url, &format!("{clearance}-changed"));
    search("search, the solver failing", &mut steps, &mut backoffs);
    let r = api(&app.url(""), &app.key, "DELETE", &format!("/api/v3/indexer/{app_id}"), None);
    assert_eq!(r.status, 200, "delete indexer {app_id}: {} {:.200}", r.status, r.body);
    (steps, backoffs)
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let url = site_url();
    let ping = json!({"kind": "json", "host": PING.0, "record": true, "routes": [{"path": PING.1, "content_type": "application/json", "body": PING.2}]});
    assert_eq!(mock("PUT", "/__mock/sites/ping", Some(&ping.to_string())).status, 200);
    put_solver("{}");
    put_site(&url, "cf_clearance=arr-setup");
    let dredgr = start_dredgr(&[]);
    let prowlarr = start_prowlarr(&[]);
    eprintln!("dredgr {} and Prowlarr {} up", dredgr.version, prowlarr.version);
    add_both(&dredgr, &prowlarr, &url);
    let app = crate::arr_bench::start_seeded("sonarr", &rig::run_dir().join("arr-flare/sonarr"));
    let folder = rig::run_dir().join("arr-flare/sonarr-blackhole");
    add_blackhole(&app, &folder);
    let schema = api(&app.url(""), &app.key, "GET", "/api/v3/indexer/schema", None).json().as_array().cloned().expect("schema array");
    let (d, d_off) = through(&app, &dredgr, &schema, &folder, &url, "cf_clearance=arr-dredgr");
    let (p, p_off) = through(&app, &prowlarr, &schema, &folder, &url, "cf_clearance=arr-prowlarr");
    // Each step as it should be: the add passes, the search finds both releases past the check,
    // the grab writes the site's file, the RSS sync runs; the failing solver fails the search.
    let expected = d.len() == 5
        && d[0]["status"] == 201
        && d[1]["releases"].as_array().is_some_and(|r| r.len() == 2)
        && d[2]["wrote_the_sites_file"] == json!([true])
        && d[4]["releases"] == json!([])
        && d_off.last().is_some_and(Option::is_some);
    if !expected {
        eprintln!("  dredgr's run is not as it should be: {d:?}, back-offs {d_off:?}");
    }
    let mut ok = expected && d == p;
    for (a, b) in d.iter().zip(&p) {
        if a != b {
            eprintln!("  DIFFERENT: dredgr {a}\n             Prowlarr {b}");
        }
    }
    eprintln!("  the app's back-off after each step (s from now): dredgr {d_off:?}, Prowlarr {p_off:?}");
    let close = d_off.len() == p_off.len()
        && d_off.iter().zip(&p_off).all(|(a, b)| match (a, b) {
            (Some(a), Some(b)) => (a - b).abs() <= 15,
            (None, None) => true,
            _ => false,
        });
    if !close {
        eprintln!("  DIFFERENT back-offs");
    }
    ok &= close;
    eprintln!("\narr flare: {}", if ok { "Sonarr did the same through dredgr's FlareSolverr as through Prowlarr's" } else { "FAILED (see above)" });
    ok
}
