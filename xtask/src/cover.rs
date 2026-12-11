//! `cargo xt cover <crates>` writes the covered code regions of those crates to
//! `.rig/cover/<commit>.tsv`; `cargo xt cover --compare <a> <b>` lists those covered at `a` and
//! not at `b`. The tests of the crates and of xtask (every golden replay) run instrumented in
//! their own target directory.
//!
//! A region is keyed by file, function and its position relative to the function's first line,
//! so a cut elsewhere in the file does not change it. Code under `tests/`, `tests.rs` and
//! `test_*.rs` is left out, and so are functions of a `tests` module and regions a function
//! takes from another file (macro expansions, inlined generics), which count in their own file.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

const DIR: &str = ".rig/cover";

fn output(cmd: &mut Command) -> Result<Vec<u8>, String> {
    let out = cmd.output().map_err(|e| format!("{cmd:?}: {e}"))?;
    if !out.status.success() {
        return Err(format!("{cmd:?}: {}", String::from_utf8_lossy(&out.stderr)));
    }
    Ok(out.stdout)
}

fn llvm_tool(name: &str) -> Result<PathBuf, String> {
    let sysroot =
        String::from_utf8_lossy(&output(Command::new("rustc").args(["--print", "sysroot"]))?).trim().to_string();
    let rustlib = Path::new(&sysroot).join("lib/rustlib");
    let entries = std::fs::read_dir(&rustlib).map_err(|e| format!("{}: {e}", rustlib.display()))?;
    entries
        .flatten()
        .map(|e| e.path().join("bin").join(name))
        .find(|p| p.exists())
        .ok_or_else(|| format!("{name} not found: run `rustup component add llvm-tools`"))
}

/// The function name without the hashes that differ between builds: the legacy mangling's
/// trailing `17h<16 hex>E` and the v0 mangling's crate disambiguators `Cs<base62>_`.
fn stable_name(mangled: &str) -> String {
    let mut name = mangled;
    if let Some(i) = name.rfind("17h").filter(|i| name.len() == i + 20 && name.ends_with('E')) {
        name = &name[..i];
    }
    let mut out = String::new();
    let mut rest = name;
    while let Some(i) = rest.find("Cs") {
        out.push_str(&rest[..i]);
        let tail = &rest[i + 2..];
        let len = tail.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(tail.len());
        if tail[len..].starts_with('_') && len > 0 {
            rest = &tail[len + 1..];
        } else {
            out.push_str("Cs");
            rest = tail;
        }
    }
    out.push_str(rest);
    out
}

fn is_test_file(file: &str) -> bool {
    let name = file.rsplit('/').next().unwrap_or(file);
    file.contains("/tests/") || name == "tests.rs" || name.starts_with("test_")
}

fn covered_regions(export: &Value) -> BTreeSet<String> {
    let mut covered: BTreeMap<String, bool> = BTreeMap::new();
    let functions = export["data"][0]["functions"].as_array().map(Vec::as_slice).unwrap_or_default();
    for function in functions {
        let (Some(name), Some(files), Some(regions)) =
            (function["name"].as_str(), function["filenames"].as_array(), function["regions"].as_array())
        else {
            continue;
        };
        let name = stable_name(name);
        if name.contains("5tests") || name.contains("tests::") {
            continue;
        }
        let Some(primary) = files.first().and_then(Value::as_str) else { continue };
        let first = regions.iter().filter(|r| r[7] == 0).map(|r| r[0].as_u64().unwrap_or(0)).min().unwrap_or(0);
        for r in regions.iter().filter(|r| r[7] == 0) {
            let n = |i: usize| r[i].as_u64().unwrap_or(0);
            let Some(file) = files.get(n(5) as usize).and_then(Value::as_str) else { continue };
            if file != primary || !file.contains("/crates/") || is_test_file(file) {
                continue;
            }
            let key = format!("{file}\t{name}\t{}\t{}\t{}\t{}", n(0) - first, n(1), n(2) - first, n(3));
            *covered.entry(key).or_default() |= n(4) > 0;
        }
    }
    covered.into_iter().filter(|(_, c)| *c).map(|(k, _)| k).collect()
}

fn measure(crates: &[String]) -> Result<(), String> {
    let target = Path::new(".rig/cover-target");
    let raw = Path::new(DIR).join("raw");
    let _ = std::fs::remove_dir_all(&raw);
    std::fs::create_dir_all(&raw).map_err(|e| e.to_string())?;
    let raw = raw.canonicalize().map_err(|e| e.to_string())?;
    let mut packages: Vec<String> = crates.iter().flat_map(|c| ["-p".to_string(), c.clone()]).collect();
    packages.extend(["-p".to_string(), "xtask".to_string()]);
    let cargo = |sub: &[&str]| {
        let mut c = Command::new("cargo");
        c.args(sub).args(&packages).env("CARGO_TARGET_DIR", target).env("CARGO_BUILD_JOBS", "4");
        c.env("RUSTFLAGS", "-C instrument-coverage").env("LLVM_PROFILE_FILE", raw.join("%p-%m.profraw"));
        c
    };
    let built = output(&mut cargo(&["test", "--no-run", "--message-format=json"]))?;
    let executables: Vec<String> = String::from_utf8_lossy(&built)
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|m| m["reason"] == "compiler-artifact" && m["profile"]["test"] == true)
        .filter_map(|m| m["executable"].as_str().map(str::to_string))
        .collect();
    if !cargo(&["test"]).status().map_err(|e| e.to_string())?.success() {
        return Err("the tests failed; a coverage of failing tests says nothing".into());
    }
    let merged = raw.join("all.profdata");
    let profraws: Vec<PathBuf> = std::fs::read_dir(&raw)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "profraw"))
        .collect();
    output(Command::new(llvm_tool("llvm-profdata")?).args(["merge", "-sparse", "-o"]).arg(&merged).args(&profraws))?;
    let others: Vec<String> = std::fs::read_dir("crates")
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !crates.contains(n))
        .collect();
    let ignore = format!("/\\.cargo/|/rustc/|/xtask/|/(vendor|target)/|/crates/({})/", others.join("|"));
    let mut export = Command::new(llvm_tool("llvm-cov")?);
    export
        .args(["export", "-skip-expansions", "-instr-profile"])
        .arg(&merged)
        .arg(format!("-ignore-filename-regex={ignore}"));
    for (i, exe) in executables.iter().enumerate() {
        if i > 0 {
            export.arg("-object");
        }
        export.arg(exe);
    }
    let json: Value = serde_json::from_slice(&output(&mut export)?).map_err(|e| e.to_string())?;
    let regions = covered_regions(&json);
    let commit = String::from_utf8_lossy(&output(Command::new("git").args(["rev-parse", "--short", "HEAD"]))?)
        .trim()
        .to_string();
    let dirty = !output(Command::new("git").args(["status", "--porcelain", "--untracked-files=no"]))?.is_empty();
    let path = Path::new(DIR).join(format!("{commit}{}.tsv", if dirty { "-dirty" } else { "" }));
    let text: String = regions.iter().map(|r| format!("{r}\n")).collect();
    std::fs::write(&path, text).map_err(|e| e.to_string())?;
    for c in crates {
        let prefix = format!("/crates/{c}/");
        println!("{c}: {} covered regions", regions.iter().filter(|r| r.contains(&prefix)).count());
    }
    println!("written to {}", path.display());
    Ok(())
}

fn load(name: &str) -> Result<BTreeSet<String>, String> {
    let path = if Path::new(name).exists() { PathBuf::from(name) } else { Path::new(DIR).join(format!("{name}.tsv")) };
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(text.lines().map(str::to_string).collect())
}

fn compare(a: &str, b: &str) -> Result<(), String> {
    let (a, b) = (load(a)?, load(b)?);
    let lost: Vec<&String> = a.difference(&b).collect();
    for r in &lost {
        println!("{r}");
    }
    eprintln!("{} regions covered at the first and not at the second", lost.len());
    Ok(())
}

pub fn run(args: &[String]) -> bool {
    let result = match args {
        [flag, a, b] if flag == "--compare" => compare(a, b),
        [] => Err("usage: cargo xt cover <crate>... | --compare <a> <b>".to_string()),
        crates => measure(crates),
    };
    result.map_err(|e| eprintln!("cover: {e}")).is_ok()
}
