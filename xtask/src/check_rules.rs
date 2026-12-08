//! `tools/check.sh --quick` tests only the crates a change touches: every file of the repo
//! that a crate's code, tests or build script reads must make the quick check test that crate
//! when it changes. The paths are found in the sources as they name them: `include_str!` and
//! `include_bytes!` relative to the file, `CARGO_MANIFEST_DIR` followed by `/../../<path>`,
//! `{root}/<path>` and `{}/../../<path>` in a format string, and `root().join("<path>")` (also
//! `root.join`, with a literal or `format!`); `{...}` placeholders read as one segment.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use crate::rig;

/// Every package of the workspace: its name and its folder relative to the workspace.
fn packages() -> Vec<(String, PathBuf)> {
    let root = rig::root();
    let out = std::process::Command::new("cargo")
        .args(["metadata", "--no-deps", "--format-version", "1", "--offline"])
        .current_dir(&root)
        .output()
        .expect("cargo metadata");
    let meta: serde_json::Value = serde_json::from_slice(&out.stdout).expect("cargo metadata's JSON");
    let packages = meta["packages"].as_array().expect("packages");
    packages
        .iter()
        .map(|p| {
            let dir = Path::new(p["manifest_path"].as_str().expect("manifest_path")).parent().expect("a folder");
            (
                p["name"].as_str().expect("name").to_string(),
                dir.strip_prefix(&root).expect("in the workspace").to_path_buf(),
            )
        })
        .collect()
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// `path` without `.` and `..`; None when it leaves the workspace.
fn normal(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            c => out.push(c),
        }
    }
    Some(out)
}

/// The string literals of `line` that begin right after `prefix`.
fn after<'l>(line: &'l str, prefix: &str) -> Vec<&'l str> {
    line.match_indices(prefix).filter_map(|(i, _)| line[i + prefix.len()..].split('"').next()).collect()
}

/// The repo paths `file` (in the workspace, of the package in `pkg_dir`) names, relative to
/// the workspace, placeholders as `x`.
fn named(file: &Path, pkg_dir: &Path) -> Vec<PathBuf> {
    let text = std::fs::read_to_string(rig::root().join(file)).expect("source");
    let dir = file.parent().expect("in a folder");
    let mut out = Vec::new();
    for line in text.lines().filter(|l| !l.trim_start().starts_with("//")) {
        let mut found: Vec<PathBuf> = Vec::new();
        for lit in after(line, "include_str!(\"").into_iter().chain(after(line, "include_bytes!(\"")) {
            found.push(dir.join(lit));
        }
        for lit in after(line, "\"/../../").into_iter().chain(after(line, "{}/../../")) {
            found.push(pkg_dir.join("../..").join(lit));
        }
        for prefix in ["{root}/", "root().join(\"", "root.join(\"", "root().join(format!(\"", "root.join(format!(\""] {
            found.extend(after(line, prefix).into_iter().map(PathBuf::from));
        }
        for p in found {
            let text = p
                .to_string_lossy()
                .split('{')
                .enumerate()
                .map(
                    |(i, s)| {
                        if i == 0 { s.to_string() } else { format!("x{}", s.split_once('}').map_or("", |(_, r)| r)) }
                    },
                )
                .collect::<String>();
            if let Some(p) = normal(Path::new(&text)).filter(|p| !p.as_os_str().is_empty()) {
                out.push(p);
            }
        }
    }
    out
}

/// What `tools/check.sh --crates-for` says of each path: the crates tested, `ALL`, or none.
fn crates_for(paths: &[String]) -> BTreeMap<String, String> {
    let root = rig::root();
    let out = std::process::Command::new("bash")
        .arg(root.join("tools/check.sh"))
        .arg("--crates-for")
        .args(paths)
        .output()
        .expect("run tools/check.sh");
    assert!(out.status.success(), "tools/check.sh --crates-for: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout)
        .expect("UTF-8")
        .lines()
        .map(|l| l.split_once('\t').map(|(p, c)| (p.to_string(), c.to_string())).expect("path<TAB>crates"))
        .collect()
}

#[test]
fn a_change_to_what_a_crate_reads_tests_that_crate() {
    let root = rig::root();
    let tracked = std::process::Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["ls-files", "-z"])
        .output()
        .expect("git ls-files")
        .stdout;
    let tracked: Vec<String> =
        tracked.split(|&b| b == 0).filter(|f| !f.is_empty()).map(|f| String::from_utf8_lossy(f).into_owned()).collect();
    let tops: BTreeSet<&str> = tracked.iter().map(|f| f.split('/').next().expect("a name")).collect();
    let mut readers: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (name, dir) in packages() {
        let mut files = Vec::new();
        rust_files(&root.join(&dir), &mut files);
        for file in files {
            let file = file.strip_prefix(&root).expect("in the workspace").to_path_buf();
            for p in named(&file, &dir) {
                let p = p.to_string_lossy().into_owned();
                if !tops.contains(p.split('/').next().expect("a name")) || p.starts_with(&format!("{}/", dir.display()))
                {
                    continue;
                }
                let names_folder = tracked.iter().any(|f| f.starts_with(&format!("{p}/")));
                let p = if names_folder { format!("{p}/x") } else { p };
                readers.entry(p).or_default().insert(name.clone());
            }
        }
    }
    assert!(
        readers.keys().any(|p| p.starts_with("gui/")) && readers.keys().any(|p| p.starts_with("verify/golden/")),
        "the scan finds no read paths: {readers:?}"
    );
    let paths: Vec<String> = readers.keys().cloned().collect();
    let tested = crates_for(&paths);
    let missed: Vec<String> = readers
        .iter()
        .flat_map(|(p, by)| {
            let t = tested.get(p).map_or("", String::as_str);
            by.iter()
                .filter(move |c| t != "ALL" && !t.split(' ').any(|x| x == c.as_str()))
                .map(move |c| format!("{p}: read by {c}, tested: {t:?}"))
        })
        .collect();
    assert!(
        missed.is_empty(),
        "tools/check.sh --quick does not test a crate when a file it reads changes (add the path to `touched_by`):\n{}",
        missed.join("\n")
    );
}
