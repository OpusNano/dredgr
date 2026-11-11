//! `cargo xtask baseline`: measure the pinned Prowlarr against the mock and append the results to
//! the benchmark log. Every scenario here will later run unchanged against dredgr.
//!
//! Scenario ids follow `docs/VERIFICATION.md` section 3.3 (A startup, B local overhead, C upstream
//! economy, D fan-out and isolation, F repeat requests, G resources, X observed failure signals).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::http::{self, Reply};
use crate::rig::{self, Prowlarr};
use crate::stats::{Run, percentile};

/// Prowlarr spaces upstream requests to one host 2 s apart (measured). Scenarios that are not
/// about that queue leave this much room between two requests to the same indexer.
const HOST_SPACING: Duration = Duration::from_millis(2100);

const N_JSON: usize = 30;
const N_HTML: usize = 30;
/// Extra HTML-kind indexers, one per failure probe, so that one probe's back-off cannot leak
/// into the next.
const N_SPARE: usize = 16;

#[derive(Clone)]
struct Indexer {
    id: u64,
    site: String,
}

struct Ctx {
    prowlarr: Prowlarr,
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

/// Write the bench definitions into Prowlarr's custom definitions folder with one link per site.
fn install_definitions() {
    let dir = rig::prowlarr_data_dir().join("Definitions/Custom");
    std::fs::create_dir_all(&dir).expect("custom definitions dir");
    for (kind, count) in [("json", N_JSON), ("html", N_HTML + N_SPARE)] {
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

fn api(p: &Prowlarr, method: &str, path: &str, body: Option<&str>) -> Reply {
    http::request(method, &rig::prowlarr_url(path), &[("X-Api-Key", &p.key), ("Content-Type", "application/json")], body, 60)
        .unwrap_or_else(|e| panic!("Prowlarr {method} {path}: {e}"))
}

fn add_indexer(p: &Prowlarr, schema: &[Value], kind: &str, i: usize) -> Indexer {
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
    fn setup() -> Ctx {
        let _ = std::fs::remove_dir_all(rig::prowlarr_data_dir());
        install_definitions();
        for i in 1..=N_JSON {
            set_site(&format!("json{i}"), json!({"kind": "json", "total": 100}));
        }
        for i in 1..=N_HTML + N_SPARE {
            set_site(&format!("html{i}"), json!({"kind": "html", "total": 100}));
        }
        let prowlarr = rig::start_prowlarr();
        eprintln!("Prowlarr {} answered /ping after {:.2} s (first run, creates its database)", prowlarr.version, prowlarr.ready_after.as_secs_f64());
        let schema = api(&prowlarr, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
        clear_log();
        let json: Vec<Indexer> = (1..=N_JSON).map(|i| add_indexer(&prowlarr, &schema, "json", i)).collect();
        let all_html: Vec<Indexer> = (1..=N_HTML + N_SPARE).map(|i| add_indexer(&prowlarr, &schema, "html", i)).collect();
        // Guard: every indexer must have been tested against its own site, proving the base URL
        // selection took effect and each indexer has its own host.
        let log = mock_log();
        for ix in json.iter().chain(&all_html) {
            assert!(log.iter().any(|e| e["site"] == ix.site.as_str()), "Prowlarr never contacted site {}", ix.site);
        }
        let (html, spare) = all_html.split_at(N_HTML);
        eprintln!("configured {} indexers", json.len() + all_html.len());
        Ctx { prowlarr, json, html: html.to_vec(), spare: spare.to_vec(), last_hit: HashMap::new(), token: 0 }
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
        rig::prowlarr_url(&format!("/{}/api?{params}&apikey={}", ix.id, self.prowlarr.key))
    }

    fn search(&self, ix: &Indexer, token: &str, timeout_s: u64) -> Result<Reply, String> {
        http::get(&self.feed_url(ix, &format!("t=search&q={token}")), timeout_s)
    }
}

fn items(body: &str) -> usize {
    body.matches("<item>").count()
}

/// Upstream time (mock service time) and the split of the rest, for one client request.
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

/// B: client-observed time minus upstream time, for searches that do not queue.
fn overhead(ctx: &mut Ctx, run: &mut Run, id: &str, label: &str, indexers: &[Indexer], samples: usize) {
    clear_log();
    let cpu_before = rig::cpu_ms(ctx.prowlarr.proc.pid());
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
    let cpu_ms = rig::cpu_ms(ctx.prowlarr.proc.pid()) - cpu_before;
    let log = mock_log();
    let splits: Vec<Split> = replies.iter().map(|(t, r)| split(r, entry_for(&log, t))).collect();
    let overheads: Vec<f64> = splits.iter().map(|s| s.total - s.upstream).collect();
    let med = |f: fn(&Split) -> f64| (percentile(&splits.iter().map(f).collect::<Vec<_>>(), 50.0) * 100.0).round() / 100.0;
    run.dist(
        "B",
        id,
        label,
        "ms",
        &overheads,
        json!({
            "before_upstream_p50": med(|s| s.before),
            "upstream_p50": med(|s| s.upstream),
            "after_upstream_p50": med(|s| s.after),
            "response_bytes": replies[0].1.body.len(),
            "cpu_ms_per_search": (cpu_ms as f64 / samples as f64 * 100.0).round() / 100.0,
        }),
    );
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
fn connections(ctx: &mut Ctx, run: &mut Run) {
    let ix = ctx.json[0].clone();
    clear_log();
    let n = 20;
    for _ in 0..n {
        ctx.wait_turn(&ix);
        let token = ctx.token("c");
        assert_eq!(ctx.search(&ix, &token, 30).expect("search").status, 200);
    }
    let log = mock_log();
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

    set_site(&ix.site, json!({"kind": "json", "total": 100, "conn_setup_ms": 150}));
    let mut totals = Vec::new();
    for _ in 0..n {
        ctx.wait_turn(&ix);
        let token = ctx.token("c");
        let r = ctx.search(&ix, &token, 30).expect("search");
        assert_eq!(r.status, 200);
        totals.push(r.total_ms());
    }
    set_site(&ix.site, json!({"kind": "json", "total": 100}));
    run.dist("C", "C3", "search latency when a new connection costs 150 ms (searches 1 to 20)", "ms", &totals, json!({"first_search_ms": totals[0]}));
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
fn fan_out(ctx: &mut Ctx, run: &mut Run, id: &str, label: &str, hang_every: Option<usize>, bursts: usize) {
    let indexers: Vec<Indexer> = ctx.json.iter().take(25).chain(ctx.html.iter().take(25)).cloned().collect();
    let hung: Vec<bool> = (0..indexers.len()).map(|i| hang_every.is_some_and(|n| i % n == 0)).collect();
    for (ix, &is_hung) in indexers.iter().zip(&hung) {
        let kind = if ix.site.starts_with("json") { "json" } else { "html" };
        let fault = if is_hung { "hang" } else { "none" };
        set_site(&ix.site, json!({"kind": kind, "total": 100, "latency_ms": 200, "fault": fault}));
    }
    let mut overheads = Vec::new();
    let mut walls = Vec::new();
    let mut hung_outcomes: HashMap<String, usize> = HashMap::new();
    for _ in 0..bursts {
        for ix in &indexers {
            ctx.wait_turn(ix);
        }
        clear_log();
        let tokens: Vec<String> = indexers.iter().map(|_| ctx.token("d")).collect();
        let started = Instant::now();
        let replies: Vec<Result<Reply, String>> = std::thread::scope(|s| {
            let ctx = &*ctx;
            let handles: Vec<_> = indexers
                .iter()
                .zip(&tokens)
                .zip(&hung)
                .map(|((ix, token), &is_hung)| s.spawn(move || ctx.search(ix, token, if is_hung { 8 } else { 30 })))
                .collect();
            handles.into_iter().map(|h| h.join().expect("thread")).collect()
        });
        let wall_healthy = replies.iter().zip(&hung).filter(|(_, h)| !**h).filter_map(|(r, _)| r.as_ref().ok()).map(|r| r.done_us).max().unwrap_or(0);
        let first_sent = replies.iter().filter_map(|r| r.as_ref().ok()).map(|r| r.sent_us).min().unwrap_or(0);
        let _ = started;
        walls.push((wall_healthy - first_sent) as f64 / 1000.0);
        for ix in &indexers {
            ctx.last_hit.insert(ix.id, Instant::now());
        }
        let log = mock_log();
        for ((reply, token), &is_hung) in replies.iter().zip(&tokens).zip(&hung) {
            if is_hung {
                let outcome = match reply {
                    Ok(r) => format!("http {}", r.status),
                    Err(_) => "client gave up after 8 s".to_string(),
                };
                *hung_outcomes.entry(outcome).or_default() += 1;
                continue;
            }
            let reply = reply.as_ref().unwrap_or_else(|e| panic!("{label}: healthy indexer failed: {e}"));
            assert_eq!(reply.status, 200, "{label}: healthy indexer answered {}", reply.status);
            assert_eq!(items(&reply.body), 100);
            let s = split(reply, entry_for(&log, token));
            overheads.push(s.total - s.upstream);
        }
    }
    for ix in &indexers {
        let kind = if ix.site.starts_with("json") { "json" } else { "html" };
        set_site(&ix.site, json!({"kind": kind, "total": 100}));
    }
    run.dist("D", id, label, "ms", &overheads, json!({"bursts": bursts, "hung_indexers": hung.iter().filter(|h| **h).count(), "hung_outcomes": hung_outcomes}));
    run.dist("D", &format!("{id}w"), &format!("{label}: time until the last healthy answer"), "ms", &walls, Value::Null);
}

/// First answer, second answer, and the indexer status in between, for one failure probe.
type ProbeOutcome = (Result<Reply, String>, Result<Reply, String>, Value);

/// X: what the client sees for each upstream failure, and what the system does upstream.
fn failure_matrix(ctx: &mut Ctx, run: &mut Run) {
    let cases: Vec<(&str, Value, u64)> = vec![
        ("upstream HTTP 500", json!({"kind": "html", "status": 500}), 120),
        ("upstream HTTP 503", json!({"kind": "html", "status": 503}), 120),
        ("upstream HTTP 429 with Retry-After 120", json!({"kind": "html", "status": 429, "retry_after_s": 120}), 120),
        ("upstream HTTP 429 without Retry-After", json!({"kind": "html", "status": 429}), 120),
        ("upstream HTTP 404", json!({"kind": "html", "status": 404}), 120),
        ("upstream HTTP 403", json!({"kind": "html", "status": 403}), 120),
        ("upstream HTTP 401", json!({"kind": "html", "status": 401}), 120),
        ("connection reset", json!({"kind": "html", "fault": "reset"}), 120),
        ("body truncated", json!({"kind": "html", "fault": "truncate"}), 120),
        ("garbage body", json!({"kind": "html", "fault": "garbage"}), 120),
        ("Cloudflare-style challenge", json!({"kind": "html", "fault": "challenge"}), 120),
        ("site returns zero results", json!({"kind": "html", "total": 0}), 120),
        ("upstream never answers", json!({"kind": "html", "fault": "hang"}), 420),
    ];
    assert!(cases.len() <= ctx.spare.len(), "not enough spare indexers for the failure matrix");
    for ix in &ctx.spare.clone() {
        ctx.wait_turn(ix);
    }
    clear_log();
    let spare = ctx.spare.clone();
    let key = ctx.prowlarr.key.clone();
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
                    let status = http::request("GET", &rig::prowlarr_url("/api/v1/indexerstatus"), &[("X-Api-Key", &key)], None, 30)
                        .map(|r| r.json())
                        .unwrap_or(Value::Null);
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
            &format!("failure signal: {label}"),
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

fn startup(run: &mut Run, configured: usize, first_caps_path: &str, iterations: usize) {
    let mut to_ping = Vec::new();
    let mut to_caps = Vec::new();
    // What the caps poll saw over time in the slowest iteration, to explain outliers.
    let mut slowest: (f64, Vec<String>) = (0.0, Vec::new());
    for i in 0..iterations {
        let started = Instant::now();
        let p = rig::start_prowlarr();
        let url = rig::prowlarr_url(&format!("{first_caps_path}&apikey={}", p.key));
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
        let _ = std::fs::copy(rig::run_dir().join("prowlarr.log"), rig::run_dir().join(format!("prowlarr-startup-{i}.log")));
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
    let mut run = Run { date: chrono_free_date(), commit: rig::git_commit(), system: "prowlarr".into(), version: rig::pin("PROWLARR_VERSION"), rows: Vec::new() };
    // Indexer ids are assigned in creation order, JSON indexers first, so the last JSON indexer
    // has id N_JSON. It takes part in no failure scenario (see `run`).
    startup(&mut run, N_JSON + N_HTML + N_SPARE, &format!("/{N_JSON}/api?t=caps"), 12);
    run.append(&rig::root().join("bench"), "Startup scenario only, on the data directory of the previous full baseline run.");
}

pub fn run() {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let mut ctx = Ctx::setup();
    let mut run = Run {
        date: chrono_free_date(),
        commit: rig::git_commit(),
        system: "prowlarr".to_string(),
        version: ctx.prowlarr.version.clone(),
        rows: Vec::new(),
    };
    let configured = ctx.json.len() + ctx.html.len() + ctx.spare.len();
    let pid = ctx.prowlarr.proc.pid();

    eprintln!("idle for 30 s before the memory reading...");
    std::thread::sleep(Duration::from_secs(30));
    let (rss, _) = rig::memory_kb(pid);
    run.value("G", "G1", &format!("resident memory, idle 30 s after setup, {configured} indexers"), "MB", rss as f64 / 1024.0, Value::Null);

    caps(&mut ctx, &mut run);
    let (json, html) = (ctx.json.clone(), ctx.html.clone());
    overhead(&mut ctx, &mut run, "B1", "local overhead per search, JSON definition, 100 rows (46 kB)", &json, 500);
    overhead(&mut ctx, &mut run, "B2", "local overhead per search, HTML definition, 100 rows (168 kB)", &html, 500);
    connections(&mut ctx, &mut run);
    same_indexer_queue(&mut ctx, &mut run);
    spacing_semantics(&mut ctx, &mut run);
    fan_out(&mut ctx, &mut run, "D1", "fan-out overhead, 50 healthy indexers at 200 ms", None, 10);
    fan_out(&mut ctx, &mut run, "D2", "fan-out overhead of healthy indexers while 10 of 50 hang", Some(5), 3);
    failure_matrix(&mut ctx, &mut run);

    let (rss, peak) = rig::memory_kb(pid);
    run.value("G", "G2", "peak resident memory over the whole run", "MB", peak as f64 / 1024.0, json!({"resident_at_end_mb": (rss as f64 / 1024.0).round()}));

    // The last JSON indexer takes part in no failure scenario. An indexer in back-off answers
    // even t=caps with HTTP 429, which would be measured as a slow start.
    let caps_path = format!("/{}/api?t=caps", ctx.json[N_JSON - 1].id);
    drop(ctx);
    std::thread::sleep(Duration::from_secs(1));
    startup(&mut run, configured, &caps_path, 10);

    let install = du_mb(&rig::root().join(format!("vendor/prowlarr/{}/Prowlarr", run.version)));
    run.value("G", "G3", "install size on disk", "MB", install, Value::Null);

    run.append(
        &rig::root().join("bench"),
        "Baseline of the pinned Prowlarr, default configuration, against `dredgr-mock` on loopback inside the rig namespace. \
         4-core machine, nothing pinned to cores in this run.",
    );
    eprintln!("appended {} rows to bench/LOG.md and bench/log.jsonl", run.rows.len());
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
