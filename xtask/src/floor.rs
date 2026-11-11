//! `cargo xtask floor`: the local cost of one search, stage by stage, without server or network
//! (VERIFICATION 3.3, D-049, D-053). Builds and runs `crates/dredgr-server/examples/floor.rs`
//! on the bench pages (the mock's own HTML and JSON pages, 100 rows) and appends one row per
//! stage to `bench/LOG.md` and `bench/log.jsonl` (area `L`, microseconds). Nothing is sent
//! anywhere, so this runs outside the rig. Run nothing else CPU-heavy meanwhile.

use serde_json::{Value, json};

use crate::rig;
use crate::stats::Run;

pub fn run(iterations: Option<usize>) -> bool {
    let root = rig::root();
    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "dredgr-server", "--example", "floor"])
        .current_dir(&root)
        .status()
        .expect("cargo build");
    if !status.success() {
        return false;
    }
    let iters = iterations.unwrap_or(2000);
    let out = std::process::Command::new(root.join("target/release/examples/floor")).args(["--json", &iters.to_string()]).output().expect("floor example");
    if !out.status.success() {
        eprintln!("floor example failed:\n{}", String::from_utf8_lossy(&out.stderr));
        return false;
    }
    let date = std::process::Command::new("date").args(["-u", "+%Y-%m-%d %H:%M UTC"]).output().expect("date");
    let mut run = Run {
        date: String::from_utf8_lossy(&date.stdout).trim().to_string(),
        commit: rig::git_commit(),
        system: "dredgr".into(),
        version: format!("{} ({})", env!("CARGO_PKG_VERSION"), rig::git_commit()),
        rows: Vec::new(),
        load: None,
        last_others: (0, 0.0),
    };
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let page = v["page"].as_str().unwrap_or("");
        let stage = v["stage"].as_str().unwrap_or("");
        let samples: Vec<f64> = v["samples_us"].as_array().map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
        if samples.is_empty() {
            continue;
        }
        let kind = if page.ends_with("html") { "HTML" } else { "JSON" };
        let id = format!("L-{}-{}", kind.to_lowercase(), stage.replace([' ', '(', ')'], "-").replace("--", "-").trim_end_matches('-'));
        run.dist("L", &id, &format!("{kind} bench page, 100 rows: {stage}"), "us", &samples, json!({"allocations": v["allocs"]}));
    }
    run.append(
        &root.join("bench"),
        "`cargo xtask floor`: the local cost of one search, stage by stage, on one core, without server or network \
         (`crates/dredgr-server/examples/floor.rs`; D-053). Microseconds. `search` is a whole engine search over the page \
         (request, parse, rows, fields, releases); `feed` writes the Torznab feed of its 100 releases with sealed links.",
    );
    eprintln!("appended {} L rows to bench/LOG.md and bench/log.jsonl", run.rows.len());
    true
}
