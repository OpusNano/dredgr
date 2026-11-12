//! `cargo xtask baseline`: measure the pinned Prowlarr against the mock and append the results to
//! the benchmark log. `cargo xtask bench`: the same scenarios against Prowlarr and then dredgr, on
//! a setup both can serve (JSON definitions only, while dredgr runs no HTML yet), so each dredgr
//! row stands next to a Prowlarr row from the same run.
//!
//! Scenario ids follow `docs/VERIFICATION.md` section 3.3 (A startup, B local overhead, C upstream
//! economy, D fan-out and isolation, F repeat requests, G resources, X observed failure signals).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::http::{self, Reply};
use crate::rig::{self, Sut};
use crate::stats::{Run, percentile};

/// Prowlarr spaces upstream requests to one host 2 s apart (measured). Scenarios that are not
/// about that queue leave this much room between two requests to the same indexer.
const HOST_SPACING: Duration = Duration::from_millis(2100);

/// How long the client of a hung indexer waits in the D2 scenarios: only the healthy indexers are
/// measured, so this only bounds the burst (it was 8 s until session 9).
const HUNG_CLIENT_S: u64 = 3;

/// The answer deadline in the dredgr bench configuration. The default (95 s, D-024) only shows
/// in the "never answers" failure case, where it is the whole wait; that case checks that the
/// deadline fires with the right signal, which a shorter deadline shows as well. It must stay
/// above the hang limits the failure matrix checks (stall 30 s, connect 10 s; D-063), or the
/// deadline would cut those cases first (it was 10 s until session 10).
const DREDGR_BENCH_DEADLINE_S: u64 = 35;

/// The spare indexer (counted from 0) of the failure matrix's "connection never accepted" case:
/// in dredgr's configuration its base URL is the mock's port that never accepts connections.
const BLACKHOLE_SPARE: usize = 14;

/// Which indexers a run configures. Spare indexers serve the failure probes, one each, so that
/// one probe's back-off cannot leak into the next.
#[derive(Clone, Copy)]
struct Profile {
    json: usize,
    html: usize,
    spare: usize,
    spare_kind: &'static str,
}

/// The baseline of 2026-11-10: 30 JSON, 30 HTML and 16 spare HTML indexers.
const BASELINE: Profile = Profile { json: 30, html: 30, spare: 16, spare_kind: "html" };
/// `cargo xtask bench`: the baseline's indexers, now that dredgr runs HTML definitions too.
const BENCH: Profile = BASELINE;

#[derive(Clone, Copy, PartialEq, Eq)]
enum System {
    Prowlarr,
    Dredgr,
}

#[derive(Clone)]
struct Indexer {
    id: u64,
    site: String,
}

struct Ctx {
    sut: Sut,
    profile: Profile,
    json: Vec<Indexer>,
    html: Vec<Indexer>,
    spare: Vec<Indexer>,
    last_hit: HashMap<u64, Instant>,
    token: u64,
}

fn mock(method: &str, path: &str, body: Option<&str>) -> Reply {
    http::request(method, &rig::mock_url(path), &[], body, 10).unwrap_or_else(|e| panic!("mock {method} {path}: {e}"))
}

fn set_site(site: &str, config: Value) {
    let r = mock("PUT", &format!("/__mock/sites/{site}"), Some(&config.to_string()));
    assert_eq!(r.status, 200, "mock rejected site config for {site}: {}", r.body);
}

fn clear_log() {
    mock("DELETE", "/__mock/log", None);
}

fn mock_log() -> Vec<Value> {
    mock("GET", "/__mock/log", None).json().as_array().cloned().expect("log is an array")
}

fn site_url(kind: &str, i: usize) -> String {
    // One loopback address per site: Prowlarr's request spacing is per host.
    let net = if kind == "json" { 1 } else { 2 };
    format!("http://127.0.{net}.{i}:{}/site/{kind}{i}/", rig::MOCK_PORT)
}

/// The sites of a profile, in the order indexers are created (and so of their ids): JSON, HTML,
/// then the spares, which continue their kind's numbering.
fn sites(p: Profile) -> Vec<(&'static str, usize)> {
    let mut out: Vec<(&str, usize)> = (1..=p.json).map(|i| ("json", i)).collect();
    out.extend((1..=p.html).map(|i| ("html", i)));
    let first = if p.spare_kind == "json" { p.json } else { p.html };
    out.extend((first + 1..=first + p.spare).map(|i| (p.spare_kind, i)));
    out
}

/// Write the bench definitions into Prowlarr's custom definitions folder with one link per site.
fn install_definitions(p: Profile) {
    let dir = rig::prowlarr_data_dir().join("Definitions/Custom");
    std::fs::create_dir_all(&dir).expect("custom definitions dir");
    let all = sites(p);
    for kind in ["json", "html"] {
        let count = all.iter().filter(|(k, _)| *k == kind).count();
        if count == 0 {
            continue;
        }
        let name = format!("dredgrbench{kind}.yml");
        let template = std::fs::read_to_string(rig::root().join("rig/defs").join(&name)).expect("bench definition");
        let links: String = (1..=count).map(|i| format!("  - {}\n", site_url(kind, i))).collect();
        let mut out = String::new();
        let mut replaced = false;
        for line in template.lines() {
            if line.starts_with("  - http://127.0.0.1:") {
                out.push_str(&links);
                replaced = true;
            } else {
                out.push_str(line);
                out.push('\n');
            }
        }
        assert!(replaced, "{name}: no link line to replace");
        std::fs::write(dir.join(&name), out).expect("write definition");
    }
}

fn api(p: &Sut, method: &str, path: &str, body: Option<&str>) -> Reply {
    http::request(method, &rig::prowlarr_url(path), &[("X-Api-Key", &p.key), ("Content-Type", "application/json")], body, 60)
        .unwrap_or_else(|e| panic!("Prowlarr {method} {path}: {e}"))
}

fn add_indexer(p: &Sut, schema: &[Value], kind: &str, i: usize) -> Indexer {
    let def = format!("dredgrbench{kind}");
    let site = format!("{kind}{i}");
    let mut item = schema.iter().find(|s| s["definitionName"] == def.as_str()).unwrap_or_else(|| panic!("{def} not in Prowlarr's schema")).clone();
    item["enable"] = json!(true);
    item["appProfileId"] = json!(1);
    item["priority"] = json!(25);
    item["name"] = json!(site);
    let url = site_url(kind, i);
    for field in item["fields"].as_array_mut().expect("fields") {
        if field["name"] == "baseUrl" {
            field["value"] = json!(url);
        }
    }
    let r = api(p, "POST", "/api/v1/indexer", Some(&item.to_string()));
    assert_eq!(r.status, 201, "adding {site} failed: {} {:.400}", r.status, r.body);
    Indexer { id: r.json()["id"].as_u64().expect("indexer id"), site }
}

impl Ctx {
    fn setup(system: System, profile: Profile) -> Ctx {
        let all = sites(profile);
        for &(kind, i) in &all {
            set_site(&format!("{kind}{i}"), json!({"kind": kind, "total": 100}));
        }
        clear_log();
        let (sut, indexers) = match system {
            System::Prowlarr => {
                let _ = std::fs::remove_dir_all(rig::prowlarr_data_dir());
                install_definitions(profile);
                let sut: Sut = rig::start_prowlarr().into();
                eprintln!("Prowlarr {} answered /ping after {:.2} s (first run, creates its database)", sut.version, sut.ready_after.as_secs_f64());
                let schema = api(&sut, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
                let indexers: Vec<Indexer> = all.iter().map(|&(kind, i)| add_indexer(&sut, &schema, kind, i)).collect();
                // Guard: every indexer must have been tested against its own site, proving the
                // base URL selection took effect and each indexer has its own host.
                let log = mock_log();
                for ix in &indexers {
                    assert!(log.iter().any(|e| e["site"] == ix.site.as_str()), "Prowlarr never contacted site {}", ix.site);
                }
                (sut, indexers)
            }
            System::Dredgr => {
                let config = write_dredgr_config(&all, profile);
                let sut = rig::start_dredgr(&config);
                eprintln!("dredgr {} answered /ping after {:.3} s", sut.version, sut.ready_after.as_secs_f64());
                let indexers = all.iter().enumerate().map(|(n, &(kind, i))| Indexer { id: n as u64 + 1, site: format!("{kind}{i}") }).collect();
                (sut, indexers)
            }
        };
        let json = indexers[..profile.json].to_vec();
        let html = indexers[profile.json..profile.json + profile.html].to_vec();
        let spare = indexers[profile.json + profile.html..].to_vec();
        eprintln!("configured {} indexers", indexers.len());
        Ctx { sut, profile, json, html, spare, last_hit: HashMap::new(), token: 0 }
    }

    fn token(&mut self, prefix: &str) -> String {
        self.token += 1;
        format!("{prefix}{}q", self.token)
    }

    /// Sleep until this indexer's host may be hit again without queueing inside Prowlarr.
    fn wait_turn(&mut self, ix: &Indexer) {
        if let Some(last) = self.last_hit.get(&ix.id) {
            let since = last.elapsed();
            if since < HOST_SPACING {
                std::thread::sleep(HOST_SPACING - since);
            }
        }
        self.last_hit.insert(ix.id, Instant::now());
    }

    fn feed_url(&self, ix: &Indexer, params: &str) -> String {
        format!("{}/{}/api?{params}&apikey={}", self.sut.base, ix.id, self.sut.key)
    }

    fn search(&self, ix: &Indexer, token: &str, timeout_s: u64) -> Result<Reply, String> {
        http::get(&self.feed_url(ix, &format!("t=search&q={token}")), timeout_s)
    }
}

fn items(body: &str) -> usize {
    body.matches("<item>").count()
}

/// Upstream time (mock service time) and the split of the rest, for one client request.
#[derive(Clone, Copy)]
struct Split {
    total: f64,
    upstream: f64,
    before: f64,
    after: f64,
}

fn split(reply: &Reply, entry: &Value) -> Split {
    let recv = entry["recv_us"].as_u64().expect("recv_us") as f64;
    let resp = entry["resp_us"].as_u64().expect("resp_us") as f64;
    Split {
        total: reply.total_ms(),
        upstream: (resp - recv) / 1000.0,
        before: (recv - reply.sent_us as f64) / 1000.0,
        after: (reply.done_us as f64 - resp) / 1000.0,
    }
}

fn entry_for<'a>(log: &'a [Value], token: &str) -> &'a Value {
    let mut hits = log.iter().filter(|e| e["uri"].as_str().is_some_and(|u| u.contains(token)));
    let first = hits.next().unwrap_or_else(|| panic!("no upstream request for token {token}"));
    assert!(hits.next().is_none(), "more than one upstream request for token {token}");
    first
}

/// B0: what one HTTP exchange costs in this rig when nothing is done behind it: the bench client
/// fetches a body of B1's answer size (150 kB) from the mock's hyper server, paced like B1 (one
/// request per host spacing over the JSON indexers, so the machine idles in between). The B
/// rows cannot go below this; it moves with the machine, not with the system under test
/// (D-062).
fn rig_floor(ctx: &Ctx, run: &mut Run, samples: usize) {
    let pause = HOST_SPACING / ctx.json.len().max(1) as u32;
    let url = rig::mock_url("/__mock/blob/149530");
    let mut ms = Vec::with_capacity(samples);
    for i in 0..samples + 10 {
        std::thread::sleep(pause);
        let r = http::get(&url, 10).expect("blob");
        assert_eq!(r.body.len(), 149_530);
        if i >= 10 {
            ms.push(r.total_ms());
        }
    }
    let mut warm = Vec::with_capacity(samples);
    for _ in 0..samples {
        warm.push(http::get(&url, 10).expect("blob").total_ms());
    }
    let warm_p50 = (percentile(&warm, 50.0) * 1000.0).round() / 1000.0;
    run.dist(
        "B",
        "B0",
        &format!("rig floor: a 150 kB answer from a server doing no work, {} ms apart", pause.as_millis()),
        "ms",
        &ms,
        json!({"back_to_back_p50": warm_p50}),
    );
}

/// B: client-observed time minus upstream time, for searches that do not queue.
fn overhead(ctx: &mut Ctx, run: &mut Run, id: &str, label: &str, indexers: &[Indexer], samples: usize) {
    clear_log();
    let cpu_before = rig::cpu_ms(ctx.sut.proc.pid());
    let mut replies = Vec::with_capacity(samples);
    for s in 0..samples {
        let ix = indexers[s % indexers.len()].clone();
        ctx.wait_turn(&ix);
        let token = ctx.token("b");
        let reply = ctx.search(&ix, &token, 30).expect("search");
        assert_eq!(reply.status, 200, "{label}: status {} body {:.200}", reply.status, reply.body);
        assert_eq!(items(&reply.body), 100, "{label}: expected 100 items");
        replies.push((token, reply));
    }
    let cpu_ms = rig::cpu_ms(ctx.sut.proc.pid()) - cpu_before;
    let log = mock_log();
    let splits: Vec<Split> = replies.iter().map(|(t, r)| split(r, entry_for(&log, t))).collect();
    let overheads: Vec<f64> = splits.iter().map(|s| s.total - s.upstream).collect();
    let med = |f: fn(&Split) -> f64| (percentile(&splits.iter().map(f).collect::<Vec<_>>(), 50.0) * 100.0).round() / 100.0;
    let mut extra = json!({
        "before_upstream_p50": med(|s| s.before),
        "upstream_p50": med(|s| s.upstream),
        "after_upstream_p50": med(|s| s.after),
        "response_bytes": replies[0].1.body.len(),
        "cpu_ms_per_search": (cpu_ms as f64 / samples as f64 * 100.0).round() / 100.0,
    });
    let timings: Vec<Option<&str>> = replies.iter().map(|(_, r)| r.header("server-timing")).collect();
    stage_times(&mut extra, &timings, &splits, false);
    run.dist("B", id, label, "ms", &overheads, extra);
}

/// dredgr's own stage times (`Server-Timing`, D-062) into `extra`: medians per stage in
/// microseconds (`server_us_p50`, and `server_us_p90` with `p90`), with what lies outside the
/// handler (the client, hyper writing the answer) and `head` minus the mock's own time (the
/// upstream exchange beyond the site's work). Nothing when a reply has no such header (Prowlarr).
fn stage_times(extra: &mut Value, timings: &[Option<&str>], splits: &[Split], p90: bool) {
    let stages: Vec<HashMap<String, f64>> = timings.iter().filter_map(|t| t.map(server_timing)).collect();
    if stages.is_empty() || stages.len() != timings.len() {
        return;
    }
    let mut names: Vec<String> = stages[0].keys().cloned().collect();
    names.sort();
    let mut columns: Vec<(String, Vec<f64>)> = names.into_iter().map(|n| (n.clone(), stages.iter().map(|m| m.get(&n).copied().unwrap_or(0.0)).collect())).collect();
    columns.push(("outside_handler".into(), splits.iter().zip(&stages).map(|(s, m)| s.total - m.get("total").copied().unwrap_or(0.0)).collect()));
    columns.push(("head_minus_site".into(), splits.iter().zip(&stages).map(|(s, m)| m.get("head").copied().unwrap_or(0.0) - s.upstream).collect()));
    let at = |p: f64| Value::Object(columns.iter().map(|(n, v)| (n.clone(), json!((percentile(v, p) * 1000.0).round()))).collect());
    extra["server_us_p50"] = at(50.0);
    if p90 {
        extra["server_us_p90"] = at(90.0);
    }
}

/// `pre;dur=0.012, hop;dur=0.004, ...` into stage name and milliseconds.
fn server_timing(v: &str) -> HashMap<String, f64> {
    v.split(',')
        .filter_map(|part| {
            let mut it = part.trim().split(';');
            let name = it.next()?.to_string();
            let dur = it.find_map(|p| p.strip_prefix("dur="))?.parse().ok()?;
            Some((name, dur))
        })
        .collect()
}

fn caps(ctx: &mut Ctx, run: &mut Run) {
    let ix = ctx.json[0].clone();
    let url = ctx.feed_url(&ix, "t=caps");
    let samples: Vec<f64> = (0..500)
        .map(|_| {
            let r = http::get(&url, 10).expect("caps");
            assert_eq!(r.status, 200);
            assert!(r.body.contains("<caps>"));
            r.total_ms()
        })
        .collect();
    run.dist("B", "B4", "t=caps", "ms", &samples, Value::Null);
}

/// C: does the system reuse upstream connections, and what does it cost when it does not.
/// C1 (connection reuse, on one indexer) and C3 (cost when a connection costs 150 ms, on another)
/// take turns, so their waits for the host spacing overlap; the searches stay sequential.
fn connections(ctx: &mut Ctx, run: &mut Run) {
    let ix = ctx.json[0].clone();
    let ix3 = ctx.json[2].clone();
    clear_log();
    set_site(&ix3.site, json!({"kind": "json", "total": 100, "conn_setup_ms": 150}));
    let n = 10;
    let mut c1_tokens = Vec::new();
    let mut totals = Vec::new();
    for _ in 0..n {
        ctx.wait_turn(&ix);
        let token = ctx.token("c");
        assert_eq!(ctx.search(&ix, &token, 30).expect("search").status, 200);
        c1_tokens.push(token);
        ctx.wait_turn(&ix3);
        let token = ctx.token("c");
        let r = ctx.search(&ix3, &token, 30).expect("search");
        assert_eq!(r.status, 200);
        totals.push(r.total_ms());
    }
    set_site(&ix3.site, json!({"kind": "json", "total": 100}));
    let log: Vec<Value> = mock_log().into_iter().filter(|e| e["site"] == ix.site.as_str()).collect();
    let new_conns = log.iter().filter(|e| e["conn_req"] == 0).count();
    let sends_close = log.iter().all(|e| e["headers"].as_array().is_some_and(|h| h.iter().any(|kv| kv[0] == "connection" && kv[1] == "close")));
    run.value(
        "C",
        "C1",
        "new upstream connections per 100 searches to one indexer (2.1 s apart)",
        "connections",
        new_conns as f64 / n as f64 * 100.0,
        json!({"searches": n, "new_connections": new_conns, "sends_connection_close": sends_close}),
    );
    let _ = c1_tokens;
    run.dist("C", "C3", &format!("search latency when a new connection costs 150 ms (searches 1 to {n})"), "ms", &totals, json!({"first_search_ms": totals[0]}));
}

/// F1: several apps asking one indexer for the same RSS feed at the same moment.
fn same_indexer_queue(ctx: &mut Ctx, run: &mut Run) {
    let ix = ctx.json[1].clone();
    let url = ctx.feed_url(&ix, "t=tvsearch&cat=5000&extended=1&offset=0&limit=100");
    let rounds = 5;
    let apps = 3;
    let mut all = Vec::new();
    let mut first_round = Vec::new();
    let mut upstream_counts = Vec::new();
    for round in 0..rounds {
        ctx.wait_turn(&ix);
        clear_log();
        let mut latencies: Vec<f64> = std::thread::scope(|s| {
            let handles: Vec<_> = (0..apps).map(|_| s.spawn(|| http::get(&url, 60).expect("rss").total_ms())).collect();
            handles.into_iter().map(|h| h.join().expect("thread")).collect()
        });
        ctx.last_hit.insert(ix.id, Instant::now());
        latencies.sort_by(|a, b| a.partial_cmp(b).unwrap());
        upstream_counts.push(mock_log().len());
        if round == 0 {
            first_round = latencies.iter().map(|v| v.round()).collect();
        }
        all.extend(latencies);
    }
    run.dist(
        "F",
        "F1",
        "3 clients request the same RSS feed of one indexer at once",
        "ms",
        &all,
        json!({"first_round_sorted_ms": first_round, "upstream_requests_per_round": upstream_counts}),
    );
}

/// How the per-host spacing is measured: between request starts, or after the previous response.
fn spacing_semantics(ctx: &mut Ctx, run: &mut Run) {
    let ix = ctx.json[2].clone();
    set_site(&ix.site, json!({"kind": "json", "total": 100, "latency_ms": 3000}));
    ctx.wait_turn(&ix);
    clear_log();
    let (a, b) = (ctx.token("s"), ctx.token("s"));
    std::thread::scope(|s| {
        let first = s.spawn(|| ctx.search(&ix, &a, 60).expect("search").status);
        std::thread::sleep(Duration::from_millis(50));
        let second = s.spawn(|| ctx.search(&ix, &b, 60).expect("search").status);
        assert_eq!((first.join().unwrap(), second.join().unwrap()), (200, 200));
    });
    ctx.last_hit.insert(ix.id, Instant::now());
    set_site(&ix.site, json!({"kind": "json", "total": 100}));
    let log = mock_log();
    let gap = (entry_for(&log, &b)["recv_us"].as_u64().unwrap() as f64 - entry_for(&log, &a)["recv_us"].as_u64().unwrap() as f64) / 1000.0;
    run.value(
        "C",
        "C5",
        "gap between two upstream requests to one host when the first takes 3 s",
        "ms",
        gap,
        json!({"reading": "about 2000 means spacing between starts with overlapping requests; 3000 or more means one at a time"}),
    );
}

/// D: one request per indexer, all at once, as an app's RSS sync or search issues them.
fn fan_out(ctx: &mut Ctx, run: &mut Run, id: &str, label: &str, indexers: Vec<Indexer>, hang_every: Option<usize>, bursts: usize) {
    let hung: Vec<bool> = (0..indexers.len()).map(|i| hang_every.is_some_and(|n| i % n == 0)).collect();
    for (ix, &is_hung) in indexers.iter().zip(&hung) {
        let kind = if ix.site.starts_with("json") { "json" } else { "html" };
        let fault = if is_hung { "hang" } else { "none" };
        set_site(&ix.site, json!({"kind": kind, "total": 100, "latency_ms": 200, "fault": fault}));
    }
    let mut overheads = Vec::new();
    let mut healthy: Vec<(Option<String>, Split)> = Vec::new();
    // Overheads per kind of indexer (session 13): in a mixed burst, whether the cheap JSON
    // searches wait behind the HTML ones.
    let mut by_kind: std::collections::BTreeMap<&str, Vec<f64>> = std::collections::BTreeMap::new();
    let mut walls = Vec::new();
    let mut hung_outcomes: HashMap<String, usize> = HashMap::new();
    let mut healthy_failures: HashMap<String, usize> = HashMap::new();
    // CPU of the system under test, the mock and the bench client over the bursts (the D rows
    // follow the CPU of the whole burst on shared cores, D-049).
    let mut cpu = [0u64; 3];
    // One client thread per indexer for all bursts: spawning 50 threads per burst cost the bench
    // CPU on the cores the system under test uses (session 11).
    let fleet = Fleet::new(indexers.len());
    // The system's CPU split into user and kernel time (session 12): the kernel's share is the
    // sockets, which no engine work changes.
    let (mut sut_user, mut sut_sys, mut sut_faults) = (0u64, 0u64, 0u64);
    for _ in 0..bursts {
        for ix in &indexers {
            ctx.wait_turn(ix);
        }
        clear_log();
        let tokens: Vec<String> = indexers.iter().map(|_| ctx.token("d")).collect();
        let pids = [ctx.sut.proc.pid(), rig::mock_pid(), std::process::id()];
        let cpu_before = pids.map(rig::cpu_ms);
        let sut_before = rig::cpu_split_ms(pids[0]);
        let faults_before = rig::minor_faults(pids[0]);
        let started = Instant::now();
        // Healthy indexers get the apps' own 100 s timeout, so a slow answer is measured, not lost.
        let jobs: Vec<(String, u64)> = indexers
            .iter()
            .zip(&tokens)
            .zip(&hung)
            .map(|((ix, token), &is_hung)| (ctx.feed_url(ix, &format!("t=search&q={token}")), if is_hung { HUNG_CLIENT_S } else { 100 }))
            .collect();
        let replies = fleet.run(jobs);
        for (c, (pid, before)) in cpu.iter_mut().zip(pids.iter().zip(cpu_before)) {
            *c += rig::cpu_ms(*pid) - before;
        }
        let sut_after = rig::cpu_split_ms(pids[0]);
        sut_user += sut_after.0 - sut_before.0;
        sut_sys += sut_after.1 - sut_before.1;
        sut_faults += rig::minor_faults(pids[0]).saturating_sub(faults_before);
        let wall_healthy = replies.iter().zip(&hung).filter(|(_, h)| !**h).filter_map(|(r, _)| r.as_ref().ok()).map(|r| r.done_us).max().unwrap_or(0);
        let first_sent = replies.iter().filter_map(|r| r.as_ref().ok()).map(|r| r.sent_us).min().unwrap_or(0);
        let _ = started;
        walls.push((wall_healthy - first_sent) as f64 / 1000.0);
        for ix in &indexers {
            ctx.last_hit.insert(ix.id, Instant::now());
        }
        let log = mock_log();
        for (((reply, token), &is_hung), ix) in replies.iter().zip(&tokens).zip(&hung).zip(&indexers) {
            if is_hung {
                let outcome = match reply {
                    Ok(r) => format!("http {}", r.status),
                    Err(_) => format!("client gave up after {HUNG_CLIENT_S} s"),
                };
                *hung_outcomes.entry(outcome).or_default() += 1;
                continue;
            }
            // A healthy indexer that fails is a result (it happened to Prowlarr on 2026-11-11),
            // counted and kept out of the overhead distribution.
            let reply = match reply {
                Ok(r) if r.status == 200 && items(&r.body) == 100 => r,
                Ok(r) => {
                    *healthy_failures.entry(format!("http {} after {:.0} ms", r.status, r.total_ms())).or_default() += 1;
                    continue;
                }
                Err(e) => {
                    *healthy_failures.entry(format!("{e:.80}")).or_default() += 1;
                    continue;
                }
            };
            let s = split(reply, entry_for(&log, token));
            overheads.push(s.total - s.upstream);
            by_kind.entry(if ix.site.starts_with("json") { "json" } else { "html" }).or_default().push(s.total - s.upstream);
            healthy.push((reply.header("server-timing").map(str::to_string), s));
        }
    }
    for ix in &indexers {
        let kind = if ix.site.starts_with("json") { "json" } else { "html" };
        set_site(&ix.site, json!({"kind": kind, "total": 100}));
    }
    let per_burst = |ms: u64| (ms as f64 / bursts as f64 * 10.0).round() / 10.0;
    let mut extra = json!({
            "bursts": bursts,
            "hung_indexers": hung.iter().filter(|h| **h).count(),
            "hung_outcomes": hung_outcomes,
            "healthy_failures": healthy_failures,
            "cpu_ms_per_burst": {"system": per_burst(cpu[0]), "system_user": per_burst(sut_user), "system_kernel": per_burst(sut_sys), "mock": per_burst(cpu[1]), "client": per_burst(cpu[2])},
            // Pages the system had mapped fresh per search (D-072), healthy ones and hung alike.
            "minor_faults_per_search": (sut_faults as f64 / (bursts * indexers.len()).max(1) as f64 * 10.0).round() / 10.0,
    });
    if by_kind.len() > 1 {
        let pct = |v: &mut Vec<f64>, q: f64| {
            v.sort_by(f64::total_cmp);
            (v[((v.len() - 1) as f64 * q).round() as usize] * 100.0).round() / 100.0
        };
        extra["overhead_by_kind"] = by_kind.iter_mut().map(|(k, v)| (k.to_string(), json!({"p50": pct(v, 0.5), "p90": pct(v, 0.9), "n": v.len()}))).collect::<serde_json::Map<_, _>>().into();
    }
    // What the searches' own stages add up to per burst, next to the process's CPU: the rest is
    // the server around them (sockets, runtime, HTTP) and waiting is not in it.
    let stage_sum = |name: &str| -> f64 {
        healthy.iter().filter_map(|(t, _)| t.as_deref().map(server_timing)).map(|m| m.get(name).copied().unwrap_or(0.0)).sum::<f64>() / bursts as f64
    };
    if healthy.iter().all(|(t, _)| t.is_some()) && !healthy.is_empty() {
        extra["stage_ms_per_burst"] = json!({"engine": (stage_sum("engine") * 10.0).round() / 10.0, "feed": (stage_sum("feed") * 10.0).round() / 10.0});
    }
    let (timings, splits): (Vec<Option<&str>>, Vec<Split>) = healthy.iter().map(|(t, s)| (t.as_deref(), *s)).unzip();
    stage_times(&mut extra, &timings, &splits, true);
    run.dist("D", id, label, "ms", &overheads, extra);
    run.dist("D", &format!("{id}w"), &format!("{label}: time until the last healthy answer"), "ms", &walls, Value::Null);
}

/// Client threads that live across bursts: each takes one URL per burst and answers it.
struct Fleet {
    jobs: Vec<std::sync::mpsc::Sender<(String, u64)>>,
    done: std::sync::mpsc::Receiver<(usize, Result<Reply, String>)>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

impl Fleet {
    fn new(n: usize) -> Fleet {
        let (done_tx, done) = std::sync::mpsc::channel();
        let mut jobs = Vec::with_capacity(n);
        let mut threads = Vec::with_capacity(n);
        for i in 0..n {
            let (tx, rx) = std::sync::mpsc::channel::<(String, u64)>();
            let done_tx = done_tx.clone();
            jobs.push(tx);
            threads.push(std::thread::spawn(move || {
                for (url, timeout_s) in rx {
                    if done_tx.send((i, http::get(&url, timeout_s))).is_err() {
                        return;
                    }
                }
            }));
        }
        Fleet { jobs, done, threads }
    }

    /// One request per thread, all at once; the answers in the order of `urls`.
    fn run(&self, urls: Vec<(String, u64)>) -> Vec<Result<Reply, String>> {
        assert_eq!(urls.len(), self.jobs.len());
        for (tx, job) in self.jobs.iter().zip(urls) {
            tx.send(job).expect("client thread");
        }
        let mut out: Vec<Option<Result<Reply, String>>> = (0..self.jobs.len()).map(|_| None).collect();
        for _ in 0..self.jobs.len() {
            let (i, r) = self.done.recv().expect("client thread");
            out[i] = Some(r);
        }
        out.into_iter().map(|r| r.expect("every answer")).collect()
    }
}

impl Drop for Fleet {
    fn drop(&mut self) {
        self.jobs.clear();
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

/// First answer, second answer, and the indexer status in between, for one failure probe.
type ProbeOutcome = (Result<Reply, String>, Result<Reply, String>, Value);

/// X: what the client sees for each upstream failure, and what the system does upstream.
fn failure_matrix(ctx: &mut Ctx, run: &mut Run) {
    let kind = ctx.profile.spare_kind;
    let cases: Vec<(&str, Value, u64)> = vec![
        ("upstream HTTP 500", json!({"kind": kind, "status": 500}), 120),
        ("upstream HTTP 503", json!({"kind": kind, "status": 503}), 120),
        ("upstream HTTP 429 with Retry-After 120", json!({"kind": kind, "status": 429, "retry_after_s": 120}), 120),
        ("upstream HTTP 429 without Retry-After", json!({"kind": kind, "status": 429}), 120),
        ("upstream HTTP 404", json!({"kind": kind, "status": 404}), 120),
        ("upstream HTTP 403", json!({"kind": kind, "status": 403}), 120),
        ("upstream HTTP 401", json!({"kind": kind, "status": 401}), 120),
        ("connection reset", json!({"kind": kind, "fault": "reset"}), 120),
        ("body truncated", json!({"kind": kind, "fault": "truncate"}), 120),
        ("garbage body", json!({"kind": kind, "fault": "garbage"}), 120),
        ("Cloudflare-style challenge", json!({"kind": kind, "fault": "challenge"}), 120),
        ("site returns zero results", json!({"kind": kind, "total": 0}), 120),
        ("upstream never answers", json!({"kind": kind, "fault": "hang"}), 420),
        ("upstream stalls inside the body", json!({"kind": kind, "chunk_delay_ms": 40_000}), 420),
        // dredgr only: its indexer's base URL is the mock's never-accepting port (D-063).
        ("connection never accepted", json!({"kind": kind}), 420),
    ];
    assert_eq!(cases.len(), BLACKHOLE_SPARE + 1, "the connect case is the last one and uses spare {BLACKHOLE_SPARE}");
    assert!(cases.len() <= ctx.spare.len(), "not enough spare indexers for the failure matrix");
    for ix in &ctx.spare.clone() {
        ctx.wait_turn(ix);
    }
    clear_log();
    let spare = ctx.spare.clone();
    let key = ctx.sut.key.clone();
    let is_prowlarr = ctx.sut.name == "prowlarr";
    let cases = if is_prowlarr { cases[..BLACKHOLE_SPARE].to_vec() } else { cases };
    // Every case has its own indexer and host, so they can run side by side.
    let outcomes: Vec<ProbeOutcome> = std::thread::scope(|s| {
        let ctx = &*ctx;
        let handles: Vec<_> = cases
            .iter()
            .zip(&spare)
            .map(|((_, config, timeout), ix)| {
                let key = key.clone();
                s.spawn(move || {
                    set_site(&ix.site, config.clone());
                    let first = ctx.search(ix, &format!("x{}first", ix.id), *timeout);
                    // Prowlarr's own status API; dredgr has none yet.
                    let status = if is_prowlarr {
                        http::request("GET", &rig::prowlarr_url("/api/v1/indexerstatus"), &[("X-Api-Key", &key)], None, 30).map(|r| r.json()).unwrap_or(Value::Null)
                    } else {
                        Value::Null
                    };
                    let second = ctx.search(ix, &format!("x{}second", ix.id), 60);
                    (first, second, status)
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().expect("thread")).collect()
    });
    let log = mock_log();
    for (((label, _, _), ix), (first, second, status)) in cases.iter().zip(&spare).zip(&outcomes) {
        let upstream: Vec<&Value> = log.iter().filter(|e| e["site"] == ix.site.as_str()).collect();
        let first_tok = format!("x{}first", ix.id);
        let for_first: Vec<&&Value> = upstream.iter().filter(|e| e["uri"].as_str().is_some_and(|u| u.contains(&first_tok))).collect();
        let gaps: Vec<f64> = for_first.windows(2).map(|w| ((w[1]["recv_us"].as_u64().unwrap() - w[0]["recv_us"].as_u64().unwrap()) as f64 / 1000.0).round()).collect();
        let describe = |r: &Result<Reply, String>| match r {
            Ok(r) => json!({
                "http": r.status,
                "retry_after": r.header("Retry-After"),
                "content_type": r.header("Content-Type"),
                "items": items(&r.body),
                "body": r.body.chars().take(220).collect::<String>().replace('\n', " "),
                "ms": r.total_ms().round(),
            }),
            Err(e) => json!({"client_error": e}),
        };
        let disabled = status.as_array().and_then(|a| a.iter().find(|s| s["indexerId"] == ix.id)).cloned().unwrap_or(Value::Null);
        let first_ms = first.as_ref().map(|r| r.total_ms()).unwrap_or(f64::NAN);
        run.value(
            "X",
            "X",
            &match *label {
                "upstream never answers" if !is_prowlarr => format!("failure signal: {label} (bench deadline {DREDGR_BENCH_DEADLINE_S} s; default 95 s, D-024)"),
                "upstream stalls inside the body" if !is_prowlarr => format!("failure signal: {label} (40 s pauses; stall limit 30 s, P16)"),
                "upstream stalls inside the body" => format!("failure signal: {label} (40 s pauses)"),
                "connection never accepted" => format!("failure signal: {label} (connect limit 10 s, P16)"),
                _ => format!("failure signal: {label}"),
            },
            "ms",
            if first_ms.is_nan() { -1.0 } else { first_ms },
            json!({
                "first_request": describe(first),
                "upstream_requests_for_first": for_first.len(),
                "upstream_gaps_ms": gaps,
                "indexer_status_after": disabled,
                "second_request": describe(second),
                "upstream_requests_total": upstream.len(),
            }),
        );
    }

    // D4: how fast an indexer in back-off answers, and that it stays off the wire.
    let ix = spare[0].clone();
    clear_log();
    let url = ctx.feed_url(&ix, "t=search&q=backoff");
    // The matrix above can outlast the first 60 s back-off. One unmeasured request puts the
    // indexer back into back-off if it has expired, so that every sample is a back-off answer.
    let _ = http::get(&url, 60).expect("priming request");
    clear_log();
    let mut statuses: HashMap<u16, usize> = HashMap::new();
    let samples: Vec<f64> = (0..200)
        .map(|_| {
            let r = http::get(&url, 10).expect("back-off answer");
            *statuses.entry(r.status).or_default() += 1;
            r.total_ms()
        })
        .collect();
    let upstream = mock_log().iter().filter(|e| e["site"] == ix.site.as_str()).count();
    run.dist("D", "D4", "answer from an indexer in back-off", "ms", &samples, json!({"statuses": statuses.iter().map(|(k, v)| (k.to_string(), *v)).collect::<HashMap<_, _>>(), "upstream_requests": upstream}));
}

fn startup(run: &mut Run, start: &dyn Fn() -> Sut, configured: usize, first_caps_path: &str, iterations: usize) {
    let mut to_ping = Vec::new();
    let mut to_caps = Vec::new();
    // What the caps poll saw over time in the slowest iteration, to explain outliers.
    let mut slowest: (f64, Vec<String>) = (0.0, Vec::new());
    for i in 0..iterations {
        let started = Instant::now();
        let p = start();
        let url = format!("{}{first_caps_path}&apikey={}", p.base, p.key);
        let mut seen: Vec<String> = Vec::new();
        loop {
            let outcome = match http::get(&url, 5) {
                Ok(r) if r.status == 200 && r.body.contains("<caps>") => break,
                Ok(r) => format!("http {} {:.160}", r.status, r.body.replace('\n', " ")),
                Err(e) => format!("error {e:.80}"),
            };
            if seen.last().is_none_or(|last| !last.ends_with(&outcome)) {
                seen.push(format!("{:.0} ms: {outcome}", started.elapsed().as_secs_f64() * 1000.0));
            }
            assert!(started.elapsed() < Duration::from_secs(180), "caps never answered after restart: {seen:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
        let caps_ms = started.elapsed().as_secs_f64() * 1000.0;
        to_caps.push(caps_ms);
        to_ping.push(p.ready_after.as_secs_f64() * 1000.0);
        drop(p);
        let log = format!("{}.log", run.system);
        let _ = std::fs::copy(rig::run_dir().join(&log), rig::run_dir().join(format!("{}-startup-{i}.log", run.system)));
        if caps_ms > slowest.0 {
            slowest = (caps_ms, seen);
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    run.dist("A", "A0", &format!("process start to first /ping answer, {configured} indexers configured"), "ms", &to_ping, Value::Null);
    run.dist(
        "A",
        "A1",
        &format!("process start to first successful t=caps, {configured} indexers configured"),
        "ms",
        &to_caps,
        json!({"all_ms": to_caps.iter().map(|v| v.round()).collect::<Vec<_>>(), "slowest_iteration_saw": slowest.1}),
    );
}

/// `cargo xtask baseline startup`: only the startup scenario, on the data directory the last full
/// baseline run left behind. Appends its two rows to the log.
pub fn startup_only() {
    rig::ensure_contained();
    assert!(rig::prowlarr_data_dir().join("prowlarr.db").exists(), "run a full `cargo xtask baseline` first");
    let _mock = rig::start_mock();
    let mut run = Run { date: chrono_free_date(), commit: rig::git_commit(), system: "prowlarr".into(), version: rig::pin("PROWLARR_VERSION"), rows: Vec::new(), load: None, last_others: (0, 0.0) };
    // Indexer ids are assigned in creation order, JSON indexers first, so the last JSON indexer
    // has the id of the JSON count. It takes part in no failure scenario (see `run`).
    let p = BASELINE;
    startup(&mut run, &|| rig::start_prowlarr().into(), p.json + p.html + p.spare, &format!("/{}/api?t=caps", p.json), 12);
    run.append(&rig::root().join("bench"), "Startup scenario only, on the data directory of the previous full baseline run.");
}

pub fn run() {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let run = run_system(System::Prowlarr, BASELINE, false);
    run.append(
        &rig::root().join("bench"),
        "Baseline of the pinned Prowlarr, default configuration, against `dredgr-mock` on loopback inside the rig namespace. \
         4-core machine, nothing pinned to cores in this run.",
    );
    eprintln!("appended {} rows to bench/LOG.md and bench/log.jsonl", run.rows.len());
}

/// `cargo xtask bench`: Prowlarr, then dredgr, on the JSON-only profile, appended as two
/// sections of one run.
/// `cargo xtask bench [dredgr|prowlarr|both]`: dredgr alone by default. Prowlarr's rows change
/// only with its pin or the rig, so it is measured again only when asked; the summary compares
/// dredgr with the latest Prowlarr rows in the log.
pub fn bench(which: &str) -> bool {
    let mut b_only = false;
    let systems: &[System] = match which {
        "" | "dredgr" => &[System::Dredgr],
        "b" => {
            b_only = true;
            &[System::Dredgr]
        }
        "prowlarr" => &[System::Prowlarr],
        "both" => &[System::Prowlarr, System::Dredgr],
        other => {
            eprintln!("unknown bench target `{other}`: use dredgr (default), b (dredgr's B rows only), prowlarr or both");
            return false;
        }
    };
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let note = "`cargo xtask bench`: the bench scenarios against `dredgr-mock` on loopback inside the rig namespace. \
                30 JSON and 30 HTML indexers plus 16 HTML ones for the failure probes, as in the baseline. \
                4-core machine, nothing pinned to cores.";
    // A build other than target/release (DREDGR_BIN: a saved or profile-guided one) is named in
    // the run's note, so its rows are not read as the committed build's.
    let note = match std::env::var("DREDGR_BIN") {
        Ok(bin) => format!("{note} Binary under test: `{bin}` (DREDGR_BIN), not target/release."),
        Err(_) => note.to_string(),
    };
    let note = note.as_str();
    let b_note = format!("{note} B rows only (`cargo xtask bench b`), for working on the local overhead; G1 as usual.");
    for &system in systems {
        let started = Instant::now();
        let run = run_system(system, BENCH, b_only);
        let previous = crate::summary::load_log(&rig::root().join("bench/log.jsonl"));
        run.append(&rig::root().join("bench"), if b_only { &b_note } else { note });
        eprintln!("appended {} {} rows to bench/LOG.md and bench/log.jsonl ({:.0} s)", run.rows.len(), run.system, started.elapsed().as_secs_f64());
        if system == System::Dredgr {
            crate::summary::print(&run, &previous);
        }
    }
    true
}

fn write_dredgr_config(all: &[(&str, usize)], profile: Profile) -> std::path::PathBuf {
    let dir = rig::run_dir().join("dredgr-bench");
    std::fs::create_dir_all(&dir).expect("dredgr dir");
    let blackhole = profile.json + profile.html + BLACKHOLE_SPARE;
    let indexers: Vec<Value> = all
        .iter()
        .enumerate()
        .map(|(n, &(kind, i))| {
            let url = site_url(kind, i);
            // The connect case of the failure matrix: the mock's port that never accepts.
            let url = if n == blackhole { url.replace(&format!(":{}/", rig::MOCK_PORT), &format!(":{}/", rig::MOCK_PORT + 1)) } else { url };
            json!({
                "id": n + 1,
                "name": format!("{kind}{i}"),
                "definition": rig::root().join(format!("rig/defs/dredgrbench{kind}.yml")),
                "base_url": url,
            })
        })
        .collect();
    let config = json!({
        "listen": format!("127.0.0.1:{}", rig::DREDGR_PORT),
        "api_key": "benchkey0123456789abcdef",
        "deadline_s": DREDGR_BENCH_DEADLINE_S,
        "data_dir": dir.join("data"),
        "indexers": indexers,
    });
    let path = dir.join("dredgr.json");
    std::fs::write(&path, serde_json::to_string_pretty(&config).expect("json")).expect("write dredgr config");
    path
}

/// The training load of profile-guided optimisation (D-075): the bench's searches and bursts
/// against the system started by `rig::start_dredgr` (an instrumented build through
/// `DREDGR_BIN`), measured as usual but recorded nowhere. Failure paths are left out on purpose:
/// what training never runs is laid out as cold code.
pub fn train() {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let mut ctx = Ctx::setup(System::Dredgr, BENCH);
    let mut run = Run { date: chrono_free_date(), commit: rig::git_commit(), system: ctx.sut.name.to_string(), version: ctx.sut.version.clone(), rows: Vec::new(), load: None, last_others: (0, 0.0) };
    caps(&mut ctx, &mut run);
    let (json, html) = (ctx.json.clone(), ctx.html.clone());
    overhead(&mut ctx, &mut run, "B1", "training: JSON searches", &json, 300);
    overhead(&mut ctx, &mut run, "B2", "training: HTML searches", &html, 300);
    let mixed: Vec<Indexer> = json.iter().take(25).chain(html.iter().take(25)).cloned().collect();
    fan_out(&mut ctx, &mut run, "D1", "training: bursts", mixed, None, 6);
    for r in &run.rows {
        eprintln!("training {}: p50 {:.2} {}", r.id, r.p50, r.unit);
    }
    // Dropping the context stops dredgr with SIGTERM; it exits through `exit`, which writes the
    // profile.
}

/// All scenarios, or with `b_only` G1 and the B rows only (a quick look at the local overhead).
fn run_system(system: System, profile: Profile, b_only: bool) -> Run {
    let mut ctx = Ctx::setup(system, profile);
    let mut run = Run { date: chrono_free_date(), commit: rig::git_commit(), system: ctx.sut.name.to_string(), version: ctx.sut.version.clone(), rows: Vec::new(), load: Some(rig::Load::now()), last_others: (0, 0.0) };
    let configured = ctx.json.len() + ctx.html.len() + ctx.spare.len();
    let pid = ctx.sut.proc.pid();

    // Read once resident memory has settled (two readings 1 s apart within 1%), at most 30 s
    // after setup: dredgr settles in a second or two, Prowlarr takes longer.
    eprintln!("[{}] waiting for resident memory to settle (at most 30 s)...", run.system);
    let settle_start = Instant::now();
    let mut last = rig::memory_kb(pid).0;
    let rss = loop {
        std::thread::sleep(Duration::from_secs(1));
        let now = rig::memory_kb(pid).0;
        if settle_start.elapsed() >= Duration::from_secs(30) || (settle_start.elapsed() >= Duration::from_secs(2) && now.abs_diff(last) * 100 <= last) {
            break now;
        }
        last = now;
    };
    run.value(
        "G",
        "G1",
        &format!("resident memory, idle after setup once settled (at most 30 s), {configured} indexers"),
        "MB",
        rss as f64 / 1024.0,
        json!({"settled_after_s": settle_start.elapsed().as_secs()}),
    );

    caps(&mut ctx, &mut run);
    rig_floor(&ctx, &mut run, 300);
    let (json, html) = (ctx.json.clone(), ctx.html.clone());
    overhead(&mut ctx, &mut run, "B1", "local overhead per search, JSON definition, 100 rows (46 kB)", &json, 500);
    if !html.is_empty() {
        overhead(&mut ctx, &mut run, "B2", "local overhead per search, HTML definition, 100 rows (168 kB)", &html, 500);
    }
    if b_only {
        return run;
    }
    connections(&mut ctx, &mut run);
    same_indexer_queue(&mut ctx, &mut run);
    spacing_semantics(&mut ctx, &mut run);
    if html.is_empty() {
        let all: Vec<Indexer> = json.clone();
        fan_out(&mut ctx, &mut run, "D1j", &format!("fan-out overhead, {} healthy JSON indexers at 200 ms", all.len()), all.clone(), None, 10);
        fan_out(&mut ctx, &mut run, "D2j", &format!("fan-out overhead of healthy JSON indexers while {} of {} hang", all.len().div_ceil(5), all.len()), all, Some(5), 3);
    } else {
        let mixed: Vec<Indexer> = json.iter().take(25).chain(html.iter().take(25)).cloned().collect();
        fan_out(&mut ctx, &mut run, "D1", "fan-out overhead, 50 healthy indexers at 200 ms", mixed.clone(), None, 10);
        fan_out(&mut ctx, &mut run, "D2", "fan-out overhead of healthy indexers while 10 of 50 hang", mixed, Some(5), 3);
    }
    failure_matrix(&mut ctx, &mut run);

    let (rss, peak) = rig::memory_kb(pid);
    run.value("G", "G2", "peak resident memory over the whole run", "MB", peak as f64 / 1024.0, json!({"resident_at_end_mb": (rss as f64 / 1024.0).round()}));

    // The last JSON indexer takes part in no failure scenario. An indexer in back-off answers
    // even t=caps with HTTP 429, which would be measured as a slow start.
    let caps_path = format!("/{}/api?t=caps", ctx.json[profile.json - 1].id);
    drop(ctx);
    // The startup scenario restarts the system and overwrites its log; keep the run's log, which
    // holds the reason for every failure in the matrix.
    let log = format!("{}.log", run.system);
    let _ = std::fs::copy(rig::run_dir().join(&log), rig::run_dir().join(format!("{}-bench.log", run.system)));
    std::thread::sleep(Duration::from_secs(1));
    match system {
        System::Prowlarr => {
            startup(&mut run, &|| rig::start_prowlarr().into(), configured, &caps_path, 10);
            let install = du_mb(&rig::root().join(format!("vendor/prowlarr/{}/Prowlarr", rig::pin("PROWLARR_VERSION"))));
            run.value("G", "G3", "install size on disk", "MB", install, Value::Null);
        }
        System::Dredgr => {
            let config = rig::run_dir().join("dredgr-bench/dredgr.json");
            startup(&mut run, &|| rig::start_dredgr(&config), configured, &caps_path, 10);
            let stripped = rig::run_dir().join("dredgr.stripped");
            let ok = std::process::Command::new("strip").arg("-o").arg(&stripped).arg(std::env::var_os("DREDGR_BIN").map_or_else(|| rig::root().join("target/release/dredgr"), std::path::PathBuf::from)).status().is_ok_and(|s| s.success());
            let size = if ok { std::fs::metadata(&stripped).map_or(0.0, |m| m.len() as f64 / 1_048_576.0) } else { -1.0 };
            run.value("G", "G3", "install size on disk (the stripped release binary)", "MB", (size * 10.0).round() / 10.0, json!({"profile": "release, fat LTO, one codegen unit, debug line tables stripped"}));
        }
    }
    run
}

fn du_mb(path: &std::path::Path) -> f64 {
    fn walk(p: &std::path::Path) -> u64 {
        let Ok(meta) = std::fs::symlink_metadata(p) else { return 0 };
        if meta.is_dir() {
            std::fs::read_dir(p).map(|d| d.filter_map(Result::ok).map(|e| walk(&e.path())).sum()).unwrap_or(0)
        } else {
            meta.len()
        }
    }
    (walk(path) as f64 / 1_048_576.0 * 10.0).round() / 10.0
}

/// Today's date in UTC as `YYYY-MM-DD HH:MM`, without a date library.
fn chrono_free_date() -> String {
    let out = std::process::Command::new("date").args(["-u", "+%Y-%m-%d %H:%M UTC"]).output().expect("date");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}
