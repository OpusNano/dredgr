//! The table printed after a dredgr bench: each row next to the latest Prowlarr value and the
//! previous dredgr run in `bench/log.jsonl`, so a run reads at a glance without opening the log.

use serde_json::Value;

use crate::stats::Run;

pub fn load_log(path: &std::path::Path) -> Vec<Value> {
    std::fs::read_to_string(path).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// The last row of a system with this id; the X rows share an id and are told apart by scenario.
fn last<'a>(log: &'a [Value], system: &str, id: &str, scenario: &str) -> Option<&'a Value> {
    let key = scenario_key(scenario);
    log.iter().rev().find(|r| r["system"] == system && r["id"] == id && (id != "X" || scenario_key(r["scenario"].as_str().unwrap_or("")) == key))
}

/// A scenario without its bracketed notes (the bench deadline of the "never answers" case).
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

pub fn print(run: &Run, previous: &[Value]) {
    eprintln!("\n{:<5} {:<60} {:>10} {:>14} {:>14} {:>9}  unit", "id", "scenario", "Prowlarr", "dredgr before", "dredgr now", "p99 now");
    for r in &run.rows {
        let prowlarr = last(previous, "prowlarr", &r.id, &r.scenario).and_then(|v| v["p50"].as_f64());
        let before = last(previous, "dredgr", &r.id, &r.scenario).and_then(|v| v["p50"].as_f64());
        let scenario: String = r.scenario.chars().take(60).collect();
        let p99 = if r.n > 1 { fmt(Some(r.p99)) } else { String::new() };
        let busy = r.extra.get("others_cores").and_then(Value::as_f64).filter(|&c| c > crate::stats::OTHERS_WARN_CORES);
        let mark = busy.map(|c| format!("  !! others used {c:.2} cores")).unwrap_or_default();
        eprintln!("{:<5} {:<60} {:>10} {:>14} {:>14} {:>9}  {}{mark}", r.id, scenario, fmt(prowlarr), fmt(before), fmt(Some(r.p50)), p99, r.unit);
    }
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
            let list: Vec<String> = kinds.iter().map(|(k, v)| format!("{k} p50 {} p90 {}", v["p50"], v["p90"])).collect();
            eprintln!("{} overhead by kind, ms: {}", r.id, list.join(", "));
        }
    }
}
