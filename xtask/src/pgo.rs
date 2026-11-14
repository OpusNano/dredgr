//! `cargo xtask pgo`: a profile-guided build of the server (D-075).
//!
//! 1. Build an instrumented `dredgr` (`-Cprofile-generate`) into `target/pgo/gen`.
//! 2. Train it inside the rig against `dredgr-mock` (`train.rs`): the bench's searches and
//!    bursts and pages of other shapes read by definitions in the corpus's patterns (`all`, the
//!    default), or sets joined by `+` (`cargo xtask pgo bench`, `shapes`, `shapes+bench+corpus`;
//!    D-088, D-111); it writes its counts when it exits on SIGTERM.
//! 3. Merge them with `llvm-profdata` (`rustup component add llvm-tools`) into
//!    `target/pgo/dredgr.profdata`.
//! 4. Build `dredgr` and the `floor` example with `-Cprofile-use` into `target/pgo/use`.
//!
//! Nothing here leaves loopback: training runs only inside the rig, against the mock.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::rig;

/// The flags every build of this repo carries (`.cargo/config.toml`, D-070); an explicit
/// `RUSTFLAGS` replaces them, so they are named again.
const BASE_FLAGS: &str = "-C llvm-args=-align-loops=64";

pub fn run(args: &[String]) -> bool {
    if args.first().map(String::as_str) == Some("train") {
        return crate::train::run(args.get(1).map_or("all", String::as_str));
    }
    let set = args.first().map_or("all", String::as_str);
    if crate::train::parts(set).is_none() {
        eprintln!("usage: cargo xtask pgo [all|<sets joined by +: bench, shapes, corpus>]");
        return false;
    }
    let root = rig::root();
    let pgo = root.join("target/pgo");
    let raw = pgo.join("raw");
    let _ = std::fs::remove_dir_all(&raw);
    std::fs::create_dir_all(&raw).expect("target/pgo/raw");
    let Some(profdata) = llvm_profdata() else {
        eprintln!("llvm-profdata not found: rustup component add llvm-tools");
        return false;
    };

    eprintln!("[pgo] building the instrumented server...");
    if !cargo(&root, &pgo.join("gen"), &format!("{BASE_FLAGS} -Cprofile-generate={}", raw.display()), &["-p", "dredgr-server", "--bin", "dredgr"]) {
        return false;
    }
    if !cargo(&root, &root.join("target"), BASE_FLAGS, &["-p", "dredgr-mock"]) {
        return false;
    }
    // Build scripts of the instrumented build are instrumented too and wrote their own counts.
    let _ = std::fs::remove_dir_all(&raw);
    std::fs::create_dir_all(&raw).expect("target/pgo/raw");

    eprintln!("[pgo] training inside the rig ({set})...");
    if !Command::new(root.join("rig/ns.sh")).arg("up").status().is_ok_and(|s| s.success()) {
        eprintln!("could not bring the rig namespace up");
        return false;
    }
    let exe = std::env::current_exe().expect("own path");
    let trained = Command::new(root.join("rig/in.sh"))
        .arg(exe)
        .args(["pgo", "train", set])
        .env("DREDGR_BIN", pgo.join("gen/release/dredgr"))
        .env("LLVM_PROFILE_FILE", raw.join("dredgr-%p-%m.profraw"))
        .status()
        .is_ok_and(|s| s.success());
    if !trained {
        eprintln!("training failed");
        return false;
    }
    let profiles: Vec<PathBuf> = std::fs::read_dir(&raw).expect("raw dir").filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "profraw")).collect();
    if profiles.is_empty() {
        eprintln!("training wrote no profile (did the server exit through `exit`?)");
        return false;
    }

    let merged = pgo.join("dredgr.profdata");
    let ok = Command::new(&profdata).arg("merge").arg("-o").arg(&merged).args(&profiles).status().is_ok_and(|s| s.success());
    if !ok {
        eprintln!("llvm-profdata merge failed");
        return false;
    }
    eprintln!("[pgo] merged {} profile(s) of training set {set} into {}", profiles.len(), merged.display());

    eprintln!("[pgo] building with the profile...");
    // Functions whose code changed since training get no profile instead of a wrong one; the
    // warning about them is noise in a build that names the profile on purpose.
    let flags = format!("{BASE_FLAGS} -Cprofile-use={} -Cllvm-args=-no-pgo-warn-mismatch", merged.display());
    if !cargo(&root, &pgo.join("use"), &flags, &["-p", "dredgr-server", "--bin", "dredgr", "--example", "floor"]) {
        return false;
    }
    eprintln!(
        "[pgo] done: {}\n      bench it with DREDGR_BIN=<that path> cargo xtask bench; floor: target/pgo/use/release/examples/floor",
        pgo.join("use/release/dredgr").display()
    );
    true
}

fn cargo(root: &Path, target_dir: &Path, rustflags: &str, args: &[&str]) -> bool {
    Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .current_dir(root)
        .args(["build", "--release"])
        .args(args)
        .env("CARGO_TARGET_DIR", target_dir)
        .env("RUSTFLAGS", rustflags)
        .status()
        .is_ok_and(|s| s.success())
}

/// `llvm-profdata` of the active toolchain (the `llvm-tools` component), matching its LLVM.
fn llvm_profdata() -> Option<PathBuf> {
    let out = Command::new("rustc").args(["--print", "sysroot"]).output().ok()?;
    let sysroot = String::from_utf8(out.stdout).ok()?;
    let host = Command::new("rustc").arg("-vV").output().ok()?;
    let host = String::from_utf8(host.stdout).ok()?;
    let triple = host.lines().find_map(|l| l.strip_prefix("host: "))?;
    let p = Path::new(sysroot.trim()).join("lib/rustlib").join(triple).join("bin/llvm-profdata");
    p.exists().then_some(p)
}
