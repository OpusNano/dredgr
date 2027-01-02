//! The table printed after a dredgr bench: each row next to the latest Prowlarr value (Jackett's
//! too, where the log has one) and the previous dredgr run in the bench log (`rig::bench_log`).

use serde_json::Value;

use crate::baseline::{JACKETT, JACKETT_CACHE_OFF};
use crate::stats::Run;

pub fn load_log(path: &std::path::Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|r| r.get("id").is_some())
        .collect()
}

fn last<'a>(log: &'a [Value], system: &str, id: &str, scenario: &str) -> Option<&'a Value> {
    let key = scenario_key(scenario);
    log.iter().rev().find(|r| {
        r["system"] == system
            && r["id"] == id
            && (id != "X" || scenario_key(r["scenario"].as_str().unwrap_or("")) == key)
    })
}

fn scenario_key(s: &str) -> &str {
    s.split(" (").next().unwrap_or(s)
}

fn fmt(v: Option<f64>) -> String {
    match v {
        None => "-".into(),
        Some(x) if x.abs() >= 100.0 => format!("{x:.0}"),
        Some(x) if x.abs() >= 10.0 => format!("{x:.1}"),
        Some(x) => format!("{x:.2}"),
    }
}

/// A row's work as the measuring client counted it (`http::Work`): requests answered, errors,
/// and the answers' kB; blank for a row of no requests of its own.
fn work(r: &crate::stats::Row) -> (String, String, String) {
    let Some(w) = r.extra.get("work") else { return (String::new(), String::new(), String::new()) };
    let n = |k: &str| w[k].as_u64().unwrap_or(0);
    (n("answered").to_string(), n("errors").to_string(), format!("{:.0}", n("bytes") as f64 / 1000.0))
}

/// The Jackett columns of the table: those with a value in the log for a row of this run.
fn jackett_columns(run: &Run, previous: &[Value]) -> Vec<&'static str> {
    let measured = |system: &&str| run.rows.iter().any(|r| last(previous, system, &r.id, &r.scenario).is_some());
    [JACKETT, JACKETT_CACHE_OFF].into_iter().filter(measured).collect()
}

pub fn print(run: &Run, previous: &[Value]) {
    let jackett = jackett_columns(run, previous);
    let heads: String = jackett.iter().map(|name| format!("{name:>19}")).collect();
    eprintln!(
        "\n{:<5} {:<60} {:>10}{heads} {:>14} {:>14} {:>9} {:>7} {:>5} {:>9}  unit",
        "id", "scenario", "Prowlarr", "dredgr before", "dredgr now", "p99 now", "ok", "err", "kB"
    );
    for r in &run.rows {
        let latest = |system: &str| last(previous, system, &r.id, &r.scenario).and_then(|v| v["p50"].as_f64());
        let (prowlarr, before) = (latest("prowlarr"), latest("dredgr"));
        let others: String = jackett.iter().map(|name| format!("{:>19}", fmt(latest(name)))).collect();
        let scenario: String = r.scenario.chars().take(60).collect();
        let p99 = if r.n > 1 { fmt(Some(r.p99)) } else { String::new() };
        let busy = r.extra.get("others_cores").and_then(Value::as_f64).filter(|&c| c > crate::stats::OTHERS_WARN_CORES);
        let mark = busy.map(|c| format!("  !! others used {c:.2} cores")).unwrap_or_default();
        let (ok, err, kb) = work(r);
        eprintln!(
            "{:<5} {:<60} {:>10}{others} {:>14} {:>14} {:>9} {ok:>7} {err:>5} {kb:>9}  {}{mark}",
            r.id,
            scenario,
            fmt(prowlarr),
            fmt(before),
            fmt(Some(r.p50)),
            p99,
            r.unit
        );
    }
    eprintln!(
        "ok, err, kB: the measuring client's requests answered (2xx), failed (other status or none) and the answers' kB since the row before"
    );
    for r in &run.rows {
        if let Some(stages) = r.extra.get("server_us_p50").and_then(|v| v.as_object()) {
            let list: Vec<String> = stages.iter().map(|(k, v)| format!("{k} {v}")).collect();
            eprintln!("{} server stages, p50 us: {}", r.id, list.join(", "));
        }
        if let Some(stages) = r.extra.get("server_us_p90").and_then(|v| v.as_object()) {
            let list: Vec<String> = stages.iter().map(|(k, v)| format!("{k} {v}")).collect();
            eprintln!("{} server stages, p90 us: {}", r.id, list.join(", "));
        }
        if let Some(kinds) = r.extra.get("overhead_by_kind").and_then(|v| v.as_object()) {
            let list: Vec<String> =
                kinds.iter().map(|(k, v)| format!("{k} p50 {} p90 {}", v["p50"], v["p90"])).collect();
            eprintln!("{} overhead by kind, ms: {}", r.id, list.join(", "));
        }
        if let Some(line) = rounds_line(r) {
            eprintln!("{} {line}", r.id);
        }
        if let Some(p) = r.extra.get("probe") {
            eprintln!("{} probe per search, first of round {} / the others {}", r.id, p["first"], p["rest"]);
        }
        if let Some(stages) =
            r.extra.get("first_of_round").and_then(|f| f.get("server_us_p50")).and_then(|v| v.as_object())
        {
            let list: Vec<String> = stages.iter().map(|(k, v)| format!("{k} {v}")).collect();
            eprintln!("{} first of each round, server stages, p50 us: {}", r.id, list.join(", "));
        }
    }
}

/// The first search of each B round (after about 2 s idle) against the others, when recorded.
fn rounds_line(r: &crate::stats::Row) -> Option<String> {
    let f = r.extra.get("first_of_round")?;
    Some(format!(
        "first of each round (after 2 s idle), ms: p50 {} max {} (n {}); the others p50 {}",
        f["p50"], f["max"], f["n"], r.extra["rest_p50"]
    ))
}

/// The table printed after `cargo xtask ab`: both builds' rows side by side, with B's change
/// against A and the CPU each used (per search for the B rows, per burst for the D rows).
pub fn print_ab(a: &Run, b: &Run, bin_a: &std::path::Path, bin_b: &std::path::Path) {
    eprintln!("\nA: {}\nB: {}", bin_a.display(), bin_b.display());
    eprintln!(
        "\n{:<5} {:<56} {:>9} {:>9} {:>8} {:>9} {:>9} {:>9} {:>9} {:>11} {:>11}  unit",
        "id", "scenario", "A p50", "B p50", "B/A", "A p99", "B p99", "A cpu", "B cpu", "A ok/err", "B ok/err"
    );
    let cpu = |r: &crate::stats::Row| {
        r.extra
            .get("cpu_ms_per_search")
            .and_then(Value::as_f64)
            .or_else(|| r.extra.get("cpu_ms_per_burst").and_then(|c| c["system"].as_f64()))
    };
    for ra in &a.rows {
        let Some(rb) = b.rows.iter().find(|rb| rb.id == ra.id && rb.scenario == ra.scenario) else { continue };
        let scenario: String = ra.scenario.chars().take(56).collect();
        let ratio = if ra.p50 != 0.0 { format!("{:+.1}%", (rb.p50 / ra.p50 - 1.0) * 100.0) } else { String::new() };
        let p99 = |r: &crate::stats::Row| if r.n > 1 { fmt(Some(r.p99)) } else { String::new() };
        let busy =
            [ra, rb].iter().filter_map(|r| r.extra.get("others_cores").and_then(Value::as_f64)).fold(0.0, f64::max);
        let mark = if busy > crate::stats::OTHERS_WARN_CORES {
            format!("  !! others used {busy:.2} cores")
        } else {
            String::new()
        };
        let ok_err = |r: &crate::stats::Row| {
            let (ok, err, _) = work(r);
            if ok.is_empty() { String::new() } else { format!("{ok}/{err}") }
        };
        eprintln!(
            "{:<5} {:<56} {:>9} {:>9} {:>8} {:>9} {:>9} {:>9} {:>9} {:>11} {:>11}  {}{mark}",
            ra.id,
            scenario,
            fmt(Some(ra.p50)),
            fmt(Some(rb.p50)),
            ratio,
            p99(ra),
            p99(rb),
            fmt(cpu(ra)),
            fmt(cpu(rb)),
            ok_err(ra),
            ok_err(rb),
            ra.unit
        );
    }
    for (name, run) in [("A", a), ("B", b)] {
        for r in &run.rows {
            if let Some(kinds) = r.extra.get("overhead_by_kind").and_then(|v| v.as_object()) {
                let list: Vec<String> =
                    kinds.iter().map(|(k, v)| format!("{k} p50 {} p90 {}", v["p50"], v["p90"])).collect();
                eprintln!("{name} {} overhead by kind, ms: {}", r.id, list.join(", "));
            }
            if let Some(line) = rounds_line(r) {
                eprintln!("{name} {} {line}", r.id);
            }
        }
    }
}
