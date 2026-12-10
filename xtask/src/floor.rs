//! `cargo xtask floor`: the local cost of one search, stage by stage, without server or network.
//! Builds and runs `crates/dredgr-server/examples/floor.rs`
//! on the bench pages (the mock's own HTML and JSON pages, 100 rows) and appends one row per
//! stage to the bench log (area `L`, microseconds). Nothing is sent
//! anywhere, so this runs outside the rig. Run nothing else CPU-heavy meanwhile. It also times
//! the profile-guided build's UNIT3D-style training pages (rows `L-trainhtml-*`,
//! `L-trainjson-*`), there also the search without each field's filters and without any, and
//! `FLOOR_BIN=<path>` times a saved build (a profile-guided one) instead of building.

use serde_json::{Value, json};

use crate::rig;
use crate::stats::Run;

pub fn run(iterations: Option<usize>) -> bool {
    // The example flushes cache lines and reads the time-stamp counter with x86-64 instructions.
    if !cfg!(target_arch = "x86_64") {
        eprintln!("cargo xtask floor runs only on x86-64 hosts");
        return false;
    }
    let root = rig::root();
    let saved = std::env::var("FLOOR_BIN").ok();
    if saved.is_none() {
        let status = std::process::Command::new("cargo")
            .args(["build", "--release", "-p", "dredgr-server", "--example", "floor"])
            .current_dir(&root)
            .status()
            .expect("cargo build");
        if !status.success() {
            return false;
        }
    }
    let bin = saved.clone().map_or_else(|| root.join("target/release/examples/floor"), std::path::PathBuf::from);
    let iters = iterations.unwrap_or(2000);
    let out = std::process::Command::new(&bin).args(["--json", &iters.to_string()]).output().expect("floor example");
    if !out.status.success() {
        eprintln!("floor example failed:\n{}", String::from_utf8_lossy(&out.stderr));
        return false;
    }
    let date = std::process::Command::new("date").args(["-u", "+%Y-%m-%d %H:%M UTC"]).output().expect("date");
    let mut run = Run {
        date: String::from_utf8_lossy(&date.stdout).trim().to_string(),
        commit: rig::git_commit(),
        system: "dredgr".into(),
        version: match &saved {
            Some(b) => format!("{} ({}; build {b})", env!("CARGO_PKG_VERSION"), rig::git_commit()),
            None => format!("{} ({})", env!("CARGO_PKG_VERSION"), rig::git_commit()),
        },
        rows: Vec::new(),
        load: None,
        last_others: (0, 0.0),
        tag: String::new(),
        client: None,
        last_work: Default::default(),
    };
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let page = v["page"].as_str().unwrap_or("");
        let stage = v["stage"].as_str().unwrap_or("");
        let samples: Vec<f64> =
            v["samples_us"].as_array().map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
        if samples.is_empty() {
            continue;
        }
        let kind = if page.ends_with("html") { "HTML" } else { "JSON" };
        let (prefix, what) = match page {
            "dredgrbenchhtml" | "dredgrbenchjson" => (kind.to_lowercase(), format!("{kind} bench page")),
            other => (other.trim_start_matches("dredgr").to_string(), format!("UNIT3D-style {kind} training page")),
        };
        let id = format!("L-{prefix}-{}", stage.replace([' ', '(', ')'], "-").replace("--", "-").trim_end_matches('-'));
        run.dist("L", &id, &format!("{what}, 100 rows: {stage}"), "us", &samples, json!({"allocations": v["allocs"]}));
    }
    run.append(
        "`cargo xtask floor`: the local cost of one search, stage by stage, on one core, without server or network \
         (`crates/dredgr-server/examples/floor.rs`). Microseconds. `search` is a whole engine search over the page \
         (request, parse, rows, fields, releases); `feed` writes the Torznab feed of its 100 releases with sealed links; \
         `cold` stages run after the process's memory was flushed from the caches and the TLBs emptied.",
    );
    true
}

/// `cargo xtask floor-ab <a> <b> [rounds] [iterations]`: two saved builds of the `floor` example
/// run in turn (`a b`, then `b a`, ...), and per stage the median over rounds of each run's p50,
/// with the change from `a` to `b`: the median of the rounds' changes (each round pairs two runs
/// taken back to back), then the lowest and highest round. Both builds must come from the
/// configured profile (its loop alignment). On a VM, separate runs of one binary differ by
/// several percent (time the host takes, its caches): only `a` and `b` inside one run compare.
/// Save a build with `cp target/release/examples/floor <path>` after
/// `cargo build --release -p dredgr-server --example floor`. Builds of the `inflate` example
/// compare the same way, per page and decoder. Appends nothing.
pub fn ab(args: &[String]) -> bool {
    let (Some(a), Some(b)) = (args.first(), args.get(1)) else {
        eprintln!("usage: cargo xtask floor-ab <build a> <build b> [rounds, default 8] [iterations, default 1500]");
        return false;
    };
    let rounds: usize = args.get(2).and_then(|r| r.parse().ok()).unwrap_or(8);
    let iters = args.get(3).cloned().unwrap_or_else(|| "1500".into());
    let root = rig::root();
    let mut order: Vec<(String, String)> = Vec::new();
    let mut p50s: std::collections::HashMap<(String, String), [Vec<f64>; 2]> = std::collections::HashMap::new();
    for r in 0..rounds {
        let turn: [usize; 2] = if r % 2 == 0 { [0, 1] } else { [1, 0] };
        for k in turn {
            let bin = if k == 0 { a } else { b };
            let out = match std::process::Command::new(bin).args([iters.as_str(), "--json"]).current_dir(&root).output()
            {
                Ok(o) if o.status.success() => o,
                Ok(o) => {
                    eprintln!("{bin} failed:\n{}", String::from_utf8_lossy(&o.stderr));
                    return false;
                }
                Err(e) => {
                    eprintln!("{bin}: {e}");
                    return false;
                }
            };
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
                let key = (
                    v["page"].as_str().unwrap_or("").to_string(),
                    v["stage"].as_str().or(v["decoder"].as_str()).unwrap_or("").to_string(),
                );
                let mut samples: Vec<f64> = v["samples_us"]
                    .as_array()
                    .map(|s| s.iter().filter_map(Value::as_f64).collect())
                    .unwrap_or_default();
                if samples.is_empty() {
                    continue;
                }
                samples.sort_by(f64::total_cmp);
                if !p50s.contains_key(&key) {
                    order.push(key.clone());
                }
                p50s.entry(key).or_default()[k].push(samples[samples.len() / 2]);
            }
        }
    }
    let median = |v: &[f64]| {
        let mut v = v.to_vec();
        v.sort_by(f64::total_cmp);
        let n = v.len();
        if n.is_multiple_of(2) { (v[n / 2 - 1] + v[n / 2]) / 2.0 } else { v[n / 2] }
    };
    println!(
        "a = {a}\nb = {b}\n{rounds} rounds of {iters} iterations; median of each run's p50 (us); change from a to b: the median \
         of the rounds' changes, then the lowest and highest round. Where the rounds include 0%, this run does not settle the change."
    );
    for key in &order {
        let [va, vb] = &p50s[key];
        if va.len() != vb.len() || va.is_empty() {
            continue;
        }
        let changes: Vec<f64> = va.iter().zip(vb).map(|(a, b)| 100.0 * (b - a) / a).collect();
        let lowest = changes.iter().copied().fold(f64::INFINITY, f64::min);
        let highest = changes.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        println!(
            "{:<16} {:<46} a {:>9.1}   b {:>9.1}   {:+6.1}%  rounds {:+5.1} .. {:+5.1}%",
            key.0,
            key.1,
            median(va),
            median(vb),
            median(&changes),
            lowest,
            highest
        );
    }
    true
}

/// `cargo xtask decode [iterations]`: what decoding a compressed bench page costs.
/// Builds and runs `crates/dredgr-server/examples/inflate.rs` on one core: dredgr's gzip, zlib
/// and raw inflate, CRC-32 and Adler-32, against flate2 on `miniz_oxide` with `crc32fast`, and
/// brotli, on the mock's bench pages compressed as its sites for the compression rows send them;
/// once hot and once with the branch predictor disturbed before every decode (the example's
/// `--disturbed`: what the server sees). Appends rows `L-decode-<page>-<decoder>` and
/// `L-decode-<page>-<decoder>-disturbed` (microseconds per decode) to the bench log.
pub fn decode(iterations: Option<usize>) -> bool {
    let root = rig::root();
    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "dredgr-server", "--example", "inflate"])
        .current_dir(&root)
        .status()
        .expect("cargo build");
    if !status.success() {
        return false;
    }
    let bin = root.join("target/release/examples/inflate");
    let iters = iterations.unwrap_or(2000);
    let date = std::process::Command::new("date").args(["-u", "+%Y-%m-%d %H:%M UTC"]).output().expect("date");
    let mut run = Run {
        date: String::from_utf8_lossy(&date.stdout).trim().to_string(),
        commit: rig::git_commit(),
        system: "dredgr".into(),
        version: format!("{} ({})", env!("CARGO_PKG_VERSION"), rig::git_commit()),
        rows: Vec::new(),
        load: Some(rig::Load::now()),
        last_others: (0, 0.0),
        tag: String::new(),
        client: None,
        last_work: Default::default(),
    };
    let mut lines = String::new();
    for mode in [None, Some("--disturbed")] {
        let out = std::process::Command::new("taskset")
            .args(["-c", "2"])
            .arg(&bin)
            .args(["--json", &iters.to_string()])
            .args(mode)
            .output()
            .expect("inflate example");
        if !out.status.success() {
            eprintln!("inflate example failed:\n{}", String::from_utf8_lossy(&out.stderr));
            return false;
        }
        lines.push_str(&String::from_utf8_lossy(&out.stdout));
    }
    for line in lines.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let page = v["page"].as_str().unwrap_or("");
        let decoder = v["decoder"].as_str().unwrap_or("");
        let samples: Vec<f64> =
            v["samples_us"].as_array().map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
        if samples.is_empty() {
            continue;
        }
        let slug: String = decoder
            .split(" (")
            .next()
            .unwrap_or(decoder)
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
            .collect();
        let slug = slug.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
        let disturbed = v["disturbed"].as_bool().unwrap_or(false);
        let (id, how) = if disturbed {
            (format!("L-decode-{page}-{slug}-disturbed"), ", branch predictor disturbed before each decode")
        } else {
            (format!("L-decode-{page}-{slug}"), "")
        };
        run.dist("L", &id, &format!("{page} page ({} bytes): {decoder}{how}", v["plain_bytes"]), "us", &samples, {
            let mut extra =
                json!({"plain_bytes": v["plain_bytes"], "gzip_bytes": v["gzip_bytes"], "br_bytes": v["br_bytes"]});
            if v.get("peak_heap_bytes").is_some() {
                extra["peak_heap_bytes"] = v["peak_heap_bytes"].clone();
                extra["allocations"] = v["allocations"].clone();
            }
            extra
        });
    }
    run.append(
        "`cargo xtask decode`: decoding one compressed bench page on one core (`crates/dredgr-server/examples/inflate.rs`). \
         Microseconds per decode, the decoded page counted whole. gzip at level 6 and brotli at quality 5, window 22, as the mock's compressed-answer sites send. \
         `-disturbed` rows: about 100,000 unpredictable branches before each decode, so the predictor has not learned the stream (as in the server).",
    );
    true
}
