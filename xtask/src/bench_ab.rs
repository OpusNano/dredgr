//! `cargo xtask bench --ab <rev-a> <rev-b> [rows] [--rounds N]`: two revisions of dredgr, each
//! built from a git worktree, benched in turn A, B, A, B for `N` rounds (5 by default), on the
//! rows of `cargo xtask bench <rows>` (`b` by default). Per row and side it prints the median
//! and range of the rounds' p50, the errors and the work done (requests answered, bytes), and
//! whether the gap between the medians is outside the run-to-run range.
//!
//! Where `cargo xtask ab` runs two binaries side by side within one bench, this runs whole
//! benches one after the other: each round meets its own machine load, and the spread over the
//! rounds says how much of a gap that load alone makes.
//!
//! The builds: `.scratch/ab/wt-<commit>` (a detached worktree, removed after), one shared target
//! directory `.scratch/ab/target`, the binary kept as `.scratch/ab/bin/<commit>/dredgr` so that
//! a revision is built once. With `--pgo` each side is the profile-guided build of `cargo xtask
//! pgo` (training set `all`, glibc), kept in its cache under `target/pgo/cache/`, which
//! outlives `.scratch/`: a side built before is not built again. `--train-a <set>` and
//! `--train-b <set>` (implying `--pgo`) train a side on another set of `cargo xtask pgo`, so the
//! same commit can be compared with two trainings. `--pgo-b` makes only B profile-guided (with
//! `--train-b`, on that set), so A's release build can be compared with it. The rounds' rows and
//! output go to `ab/<time>-<A>-<B>/` in the bench directory; nothing is appended to the bench log.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use serde_json::{Value, json};

use crate::rig;

const DEFAULT_ROUNDS: usize = 5;
const DEFAULT_ROWS: &str = "b";

pub fn run(args: &[String]) -> bool {
    let usage = "usage: cargo xtask bench --ab [--pgo | --pgo-b] [--train-a <set>] [--train-b <set>] <rev-a> <rev-b> [rows] [--rounds N]   (rows as for `cargo xtask bench`, default b; 5 rounds; sets as for `cargo xtask pgo`, default all)";
    let mut rounds = DEFAULT_ROUNDS;
    let mut pgo = false;
    let mut only_b = false;
    let mut sets = ["all".to_string(), "all".to_string()];
    let mut words = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--rounds" {
            match it.next().and_then(|n| n.parse().ok()) {
                Some(n) if n > 0 => rounds = n,
                _ => {
                    eprintln!("{usage}");
                    return false;
                }
            }
        } else if a == "--pgo" {
            pgo = true;
        } else if a == "--pgo-b" {
            only_b = true;
        } else if a == "--train-a" || a == "--train-b" {
            match it.next().filter(|set| crate::train::parts(set).is_some()) {
                Some(set) => sets[usize::from(a == "--train-b")] = set.clone(),
                None => {
                    eprintln!("{usage}");
                    return false;
                }
            }
            pgo = true;
        } else {
            words.push(a.as_str());
        }
    }
    if only_b && args.iter().any(|a| a == "--pgo" || a == "--train-a") {
        eprintln!("bench --ab: --pgo-b leaves A the release build; it takes neither --pgo nor --train-a\n{usage}");
        return false;
    }
    let (rev_a, rev_b, rows) = match words[..] {
        [a, b] => (a, b, DEFAULT_ROWS),
        [a, b, rows] if !rows.contains("prowlarr") && rows != "both" => (a, b, rows),
        _ => {
            eprintln!("{usage}");
            return false;
        }
    };
    let (Some(a), Some(b)) = (commit_of(rev_a), commit_of(rev_b)) else { return false };
    let [set_a, set_b] = [(pgo && !only_b).then_some(sets[0].as_str()), (pgo || only_b).then_some(sets[1].as_str())];
    if !rig::contained() {
        for (rev, commit, set) in [(rev_a, &a, set_a), (rev_b, &b, set_b)] {
            if !build(rev, commit, set) {
                return false;
            }
        }
        rig::ensure_contained();
    }
    let (Some(bin_a), Some(bin_b)) = (bin_of(&a, set_a), bin_of(&b, set_b)) else { return false };
    if !bin_a.exists() || !bin_b.exists() {
        eprintln!("bench --ab: the builds are missing ({}, {})", bin_a.display(), bin_b.display());
        return false;
    }
    let stamp = crate::http::now_us() / 1_000_000;
    let out = rig::bench_dir().join("ab").join(format!("{stamp}-{}-{}", &a[..12], &b[..12]));
    std::fs::create_dir_all(&out).unwrap_or_else(|e| panic!("{}: {e}", out.display()));
    let kind = match (set_a, set_b) {
        (Some(sa), Some(sb)) => format!("profile-guided builds trained on {sa} and {sb}"),
        (None, Some(sb)) => format!("A's release build, B's profile-guided build trained on {sb}"),
        _ => "release builds".to_string(),
    };
    eprintln!(
        "bench --ab: A {rev_a} ({}), B {rev_b} ({}), {kind}, rows `{rows}`, {rounds} rounds A,B; output in {}",
        &a[..12],
        &b[..12],
        out.display()
    );
    let started = Instant::now();
    let me = std::env::current_exe().expect("own path");
    for round in 1..=rounds {
        for (side, bin) in [("A", &bin_a), ("B", &bin_b)] {
            let t = Instant::now();
            let rows_file = out.join(format!("{round}-{side}.jsonl"));
            let log = out.join(format!("{round}-{side}.log"));
            let log_file = std::fs::File::create(&log).expect("round log");
            let status = Command::new(&me)
                .args(["bench", rows])
                .env("DREDGR_BIN", bin)
                .env("BENCH_NO_LOG", "1")
                .env("BENCH_ROWS_OUT", &rows_file)
                .stdout(log_file.try_clone().expect("log handle"))
                .stderr(log_file)
                .status();
            if !status.is_ok_and(|s| s.success()) {
                eprintln!("bench --ab: round {round} {side} failed; see {}", log.display());
                return false;
            }
            eprintln!(
                "  round {round}/{rounds} {side}: {} rows, {:.0} s",
                read_rows(&rows_file).len(),
                t.elapsed().as_secs_f64()
            );
        }
    }
    let table = compare(&out, rounds);
    let header = format!(
        "bench --ab{} {rev_a} {rev_b} {rows}: A {} B {}, {rounds} rounds alternating A,B, {:.0} min; {}-core machine",
        if only_b {
            if sets[1] == "all" { " --pgo-b".to_string() } else { format!(" --pgo-b --train-b {}", sets[1]) }
        } else if !pgo {
            String::new()
        } else if sets == ["all", "all"] {
            " --pgo".to_string()
        } else {
            format!(" --pgo --train-a {} --train-b {}", sets[0], sets[1])
        },
        &a[..12],
        &b[..12],
        started.elapsed().as_secs_f64() / 60.0,
        rig::cores()
    );
    let text = format!("{header}\n{}", print(&table));
    eprint!("\n{text}");
    let _ = std::fs::write(out.join("summary.txt"), &text);
    let _ = std::fs::write(out.join("summary.json"), serde_json::to_string_pretty(&json!({"a": a, "b": b, "rev_a": rev_a, "rev_b": rev_b, "pgo": pgo || only_b, "train": [set_a, set_b], "rows": rows, "rounds": rounds, "table": table})).expect("json"));
    true
}

/// The full commit a revision names.
fn commit_of(rev: &str) -> Option<String> {
    let out = Command::new("git")
        .args(["rev-parse", "--verify", "--quiet", &format!("{rev}^{{commit}}")])
        .current_dir(rig::root())
        .output()
        .ok()?;
    let commit = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() || commit.len() < 12 {
        eprintln!("bench --ab: `{rev}` names no commit");
        return None;
    }
    Some(commit)
}

fn ab_dir() -> PathBuf {
    rig::root().join(".scratch/ab")
}

/// Where a commit's build is kept: the release profile's under `.scratch/ab/bin/`, the
/// profile-guided one trained on `set` in `xtask pgo`'s cache.
fn bin_of(commit: &str, set: Option<&str>) -> Option<PathBuf> {
    let Some(set) = set else {
        return Some(ab_dir().join("bin").join(&commit[..12]).join("dredgr"));
    };
    let key = crate::pgo::commit_key(commit, set, None);
    if key.is_none() {
        eprintln!("bench --ab: no cache key for {} (`rustc -vV` failed?)", &commit[..12]);
    }
    key.map(|k| crate::pgo::cached_bin(&k))
}

/// Build a revision's dredgr (the release profile, or with a training `set` the profile-guided
/// build) in a worktree of its own, unless built before.
fn build(rev: &str, commit: &str, set: Option<&str>) -> bool {
    let Some(bin) = bin_of(commit, set) else { return false };
    if bin.exists() {
        eprintln!("bench --ab: {rev} ({}) built before: {}", &commit[..12], bin.display());
        return true;
    }
    let root = rig::root();
    let wt = ab_dir().join(format!("wt-{}", &commit[..12]));
    let git = |args: &[&str]| Command::new("git").args(args).current_dir(&root).status().is_ok_and(|s| s.success());
    if wt.exists() {
        git(&["worktree", "remove", "--force", &wt.to_string_lossy()]);
    }
    if !git(&["worktree", "add", "--detach", "--quiet", &wt.to_string_lossy(), commit]) {
        eprintln!("bench --ab: could not make a worktree of {rev}");
        return false;
    }
    let target = ab_dir().join("target");
    eprintln!("bench --ab: building {rev} ({}) in {}", &commit[..12], wt.display());
    let t = Instant::now();
    if let Some(set) = set {
        let built = crate::pgo::build(&wt, set, None, false);
        git(&["worktree", "remove", "--force", &wt.to_string_lossy()]);
        // Its path comes from the worktree's key: a toolchain file there naming another
        // toolchain than the checkout's would put it elsewhere.
        if built.as_deref() != Some(bin.as_path()) {
            eprintln!(
                "bench --ab: the profile-guided build of {rev} failed, or landed elsewhere than {} ({built:?})",
                bin.display()
            );
            return false;
        }
        eprintln!("bench --ab: built {rev} in {:.0} min", t.elapsed().as_secs_f64() / 60.0);
        return true;
    }
    let built = Command::new(env!("CARGO"))
        .args(["build", "--release", "-p", "dredgr-server", "--bin", "dredgr"])
        .current_dir(&wt)
        .env("CARGO_TARGET_DIR", &target)
        // Fat LTO in parallel runs out of memory past about 4 jobs.
        .env("CARGO_BUILD_JOBS", std::env::var("CARGO_BUILD_JOBS").unwrap_or_else(|_| "4".into()))
        .status()
        .is_ok_and(|s| s.success());
    let copied = built && {
        std::fs::create_dir_all(bin.parent().expect("bin dir")).expect("bin dir");
        std::fs::copy(target.join("release/dredgr"), &bin).is_ok()
    };
    git(&["worktree", "remove", "--force", &wt.to_string_lossy()]);
    if !copied {
        eprintln!("bench --ab: the build of {rev} failed");
        return false;
    }
    eprintln!("bench --ab: built {rev} in {:.0} s", t.elapsed().as_secs_f64());
    true
}

fn read_rows(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// The middle value (the mean of the two middle ones for an even count), and the least and most.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spread {
    pub median: f64,
    pub min: f64,
    pub max: f64,
}

pub fn spread(samples: &[f64]) -> Option<Spread> {
    if samples.is_empty() {
        return None;
    }
    let mut s = samples.to_vec();
    s.sort_by(f64::total_cmp);
    let n = s.len();
    let median = if n % 2 == 1 { s[n / 2] } else { (s[n / 2 - 1] + s[n / 2]) / 2.0 };
    Some(Spread { median, min: s[0], max: s[n - 1] })
}

#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    /// Fewer than two rounds on a side: no run-to-run range to judge by.
    TooFew,
    /// The medians' gap is within the larger side's range (max - min over the rounds).
    NoDifference,
    /// B's median against A's, in percent, the gap outside both ranges.
    Differs(f64),
}

/// The verdict on one row: A's and B's p50 over the rounds.
pub fn verdict(a: &[f64], b: &[f64]) -> Verdict {
    let (Some(sa), Some(sb)) = (spread(a), spread(b)) else { return Verdict::TooFew };
    if a.len() < 2 || b.len() < 2 {
        return Verdict::TooFew;
    }
    let range = (sa.max - sa.min).max(sb.max - sb.min);
    if (sb.median - sa.median).abs() <= range {
        return Verdict::NoDifference;
    }
    Verdict::Differs(if sa.median != 0.0 { (sb.median / sa.median - 1.0) * 100.0 } else { f64::INFINITY })
}

impl std::fmt::Display for Verdict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Verdict::TooFew => write!(f, "too few rounds for a verdict"),
            Verdict::NoDifference => write!(f, "no measurable difference"),
            Verdict::Differs(pct) => {
                write!(f, "B {} by {:.1}%", if *pct > 0.0 { "higher" } else { "lower" }, pct.abs())
            }
        }
    }
}

/// Per row (in the bench's order) and side: the rounds' p50, and the work over the rounds.
fn compare(out: &Path, rounds: usize) -> Vec<Value> {
    let mut order: Vec<(String, String)> = Vec::new();
    let mut by: BTreeMap<(String, String), [Side; 2]> = BTreeMap::new();
    for round in 1..=rounds {
        for (i, side) in ["A", "B"].iter().enumerate() {
            for r in read_rows(&out.join(format!("{round}-{side}.jsonl"))) {
                let key =
                    (r["id"].as_str().unwrap_or("").to_string(), r["scenario"].as_str().unwrap_or("").to_string());
                if !by.contains_key(&key) {
                    order.push(key.clone());
                }
                let s = &mut by.entry(key).or_default()[i];
                s.unit = r["unit"].as_str().unwrap_or("").to_string();
                if let Some(p) = r["p50"].as_f64() {
                    s.p50.push(p);
                }
                let w = &r["extra"]["work"];
                if w.is_object() {
                    s.answered.push(w["answered"].as_u64().unwrap_or(0));
                    s.errors += w["errors"].as_u64().unwrap_or(0);
                    s.bytes.push(w["bytes"].as_u64().unwrap_or(0));
                }
                if r["extra"]["others_cores"].as_f64().is_some_and(|c| c > crate::stats::OTHERS_WARN_CORES) {
                    s.busy += 1;
                }
            }
        }
    }
    order
        .into_iter()
        .map(|key| {
            let sides = &by[&key];
            let side = |s: &Side| {
                let p = spread(&s.p50);
                let mid = |v: &[u64]| spread(&v.iter().map(|&x| x as f64).collect::<Vec<_>>()).map(|s| s.median);
                json!({"rounds": s.p50.len(), "median": p.map(|p| p.median), "min": p.map(|p| p.min), "max": p.map(|p| p.max),
                    "errors": s.errors, "answered_per_round": mid(&s.answered), "bytes_per_round": mid(&s.bytes), "busy_rounds": s.busy})
            };
            json!({"id": key.0, "scenario": key.1, "unit": sides[0].unit, "a": side(&sides[0]), "b": side(&sides[1]),
                "verdict": verdict(&sides[0].p50, &sides[1].p50).to_string()})
        })
        .collect()
}

#[derive(Default)]
struct Side {
    unit: String,
    p50: Vec<f64>,
    answered: Vec<u64>,
    errors: u64,
    bytes: Vec<u64>,
    /// Rounds in which processes outside the rig used more than `OTHERS_WARN_CORES`.
    busy: u32,
}

fn print(table: &[Value]) -> String {
    let num = |v: &Value| match v.as_f64() {
        None => "-".to_string(),
        Some(x) if x.abs() >= 100.0 => format!("{x:.0}"),
        Some(x) if x.abs() >= 10.0 => format!("{x:.1}"),
        Some(x) => format!("{x:.2}"),
    };
    let side = |s: &Value| format!("{} [{}..{}]", num(&s["median"]), num(&s["min"]), num(&s["max"]));
    let work = |s: &Value| match (s["answered_per_round"].as_f64(), s["bytes_per_round"].as_f64()) {
        (Some(ok), Some(bytes)) => format!("{ok:.0}/{}/{:.0}", s["errors"], bytes / 1000.0),
        _ => "-".to_string(),
    };
    let mut out = format!(
        "{:<6} {:<40} {:<5} {:>24} {:>24} {:>16} {:>16}  verdict\n",
        "id", "scenario", "unit", "A p50 median [range]", "B p50 median [range]", "A ok/err/kB", "B ok/err/kB"
    );
    let mut busy = 0;
    for r in table {
        let scenario: String = r["scenario"].as_str().unwrap_or("").chars().take(40).collect();
        busy += r["a"]["busy_rounds"].as_u64().unwrap_or(0) + r["b"]["busy_rounds"].as_u64().unwrap_or(0);
        out += &format!(
            "{:<6} {:<40} {:<5} {:>24} {:>24} {:>16} {:>16}  {}\n",
            r["id"].as_str().unwrap_or(""),
            scenario,
            r["unit"].as_str().unwrap_or(""),
            side(&r["a"]),
            side(&r["b"]),
            work(&r["a"]),
            work(&r["b"]),
            r["verdict"].as_str().unwrap_or("")
        );
    }
    out += "ok/err/kB: per round, the measuring client's requests answered (median), errors (all rounds) and the answers' kB (median)\n";
    if busy > 0 {
        out += &format!(
            "!! {busy} row measurements had processes outside the rig above {} cores: not evidence\n",
            crate::stats::OTHERS_WARN_CORES
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn median_and_range() {
        assert_eq!(spread(&[3.0, 1.0, 2.0]), Some(Spread { median: 2.0, min: 1.0, max: 3.0 }));
        assert_eq!(spread(&[4.0, 1.0, 2.0, 3.0]), Some(Spread { median: 2.5, min: 1.0, max: 4.0 }));
        assert_eq!(spread(&[]), None);
    }

    /// A gap inside the larger run-to-run range is no difference; one outside it is, with B's
    /// change against A; a single round gives no range to judge by.
    #[test]
    fn the_verdict_weighs_the_gap_against_the_rounds_spread() {
        assert_eq!(
            verdict(&[9.8, 10.0, 10.3], &[10.3, 10.4, 10.5]),
            Verdict::NoDifference,
            "medians 10 and 10.4 within A's span of 0.5"
        );
        assert_eq!(
            verdict(&[10.0, 10.0, 10.0], &[9.0, 11.0, 12.0]),
            Verdict::NoDifference,
            "B's spread alone covers the gap"
        );
        assert_eq!(
            verdict(&[10.0, 11.0], &[11.5, 11.5]),
            Verdict::NoDifference,
            "a gap exactly the range is inside it"
        );
        assert!(
            matches!(verdict(&[9.8, 10.0, 10.2], &[11.9, 12.0, 12.1]), Verdict::Differs(p) if (p - 20.0).abs() < 1e-9),
            "medians 10 and 12, ranges 0.4 and 0.2: B 20% higher"
        );
        assert_eq!(verdict(&[9.8, 10.0, 10.2], &[11.9, 12.0, 12.1]).to_string(), "B higher by 20.0%");
        assert_eq!(verdict(&[10.0, 10.1], &[8.0, 8.1]).to_string(), "B lower by 19.9%");
        assert_eq!(verdict(&[10.0], &[12.0]), Verdict::TooFew);
        assert_eq!(verdict(&[], &[12.0, 13.0]), Verdict::TooFew);
    }

    #[test]
    fn rounds_gathered_per_row_and_side() {
        let dir = rig::root().join(".scratch/test-bench-ab");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let row = |id: &str, p50: f64, answered: u64, errors: u64| {
            json!({"id": id, "scenario": format!("{id} scenario"), "unit": "ms", "p50": p50,
                "extra": {"work": {"requests": answered + errors, "answered": answered, "errors": errors, "bytes": answered * 1000}, "others_cores": 0.0}})
            .to_string()
        };
        for (round, a, b) in [(1, 10.0, 20.0), (2, 11.0, 21.0)] {
            std::fs::write(
                dir.join(format!("{round}-A.jsonl")),
                format!("{}\n{}\n", row("B1", a, 500, 0), row("D1", 1.0, 50, 1)),
            )
            .expect("write");
            std::fs::write(
                dir.join(format!("{round}-B.jsonl")),
                format!("{}\n{}\n", row("B1", b, 500, 0), row("D1", 1.0, 50, 0)),
            )
            .expect("write");
        }
        let t = compare(&dir, 2);
        assert_eq!(t.len(), 2);
        assert_eq!(
            (t[0]["id"].as_str(), t[0]["a"]["median"].as_f64(), t[0]["b"]["max"].as_f64()),
            (Some("B1"), Some(10.5), Some(21.0))
        );
        assert_eq!(t[0]["verdict"], "B higher by 95.2%");
        assert_eq!(
            (t[1]["a"]["errors"].as_u64(), t[1]["b"]["errors"].as_u64(), t[1]["a"]["answered_per_round"].as_f64()),
            (Some(2), Some(0), Some(50.0))
        );
        assert_eq!(t[1]["verdict"], "no measurable difference");
        let text = print(&t);
        assert!(text.contains("500/0/500") && text.contains("50/2/50"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
