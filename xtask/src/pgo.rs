//! `cargo xtask pgo`: a profile-guided build of the server.
//!
//! 1. Build an instrumented `dredgr` (`-Cprofile-generate`) into `target/pgo/gen`.
//! 2. Train it inside the rig against `dredgr-mock` (`train.rs`): the bench's searches and
//!    bursts and pages of other shapes read by definitions in the corpus's patterns (`all`, the
//!    default), or sets joined by `+` (`cargo xtask pgo bench`, `shapes`,
//!    `shapes+bench+corpus`); it writes its counts when it exits on SIGTERM.
//! 3. Merge them with `llvm-profdata` (`rustup component add llvm-tools`) into
//!    `target/pgo/dredgr.profdata`.
//! 4. For the glibc build, trace a start-up alone (`pgo train startup`: started with the bench's
//!    indexers, left idle until its memory settles) and list the functions it ran in
//!    `target/pgo/startup.order`, which the linker lays out first ([`startup_order`]).
//! 5. Build `dredgr` with `-Cprofile-use` into `target/pgo/use`, alone: built with an example,
//!    Cargo turns on the dev-dependencies' features too (tokio's `test-util`), which changes the
//!    hash in every dependent crate's symbol names, so no function of dredgr's own crates found
//!    its counts (this happened once). [`same_crates`] checks it.
//!
//! `cargo xtask pgo [set] musl` does the same for the static build (`x86_64-unknown-linux-musl`):
//! trained on this machine as the glibc build is, the result in
//! `target/pgo/use/x86_64-unknown-linux-musl/release/dredgr`.
//!
//! Nothing here leaves loopback: training runs only inside the rig, against the mock.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::rig;

/// The flags every build of this repo carries (`.cargo/config.toml`); an explicit
/// `RUSTFLAGS` replaces them, so they are named again.
const BASE_FLAGS: &str = "-C llvm-args=-align-loops=64";

/// The static build's target (`cargo xtask pgo musl`): its training runs on this processor, so
/// only x86_64's (the arm64 builds ship plain).
pub const MUSL: &str = "x86_64-unknown-linux-musl";

pub fn run(args: &[String]) -> bool {
    if args.first().map(String::as_str) == Some("train") {
        return crate::train::run(args.get(1).map_or("all", String::as_str));
    }
    let musl = args.iter().any(|a| a == "musl");
    let sets: Vec<&String> = args.iter().filter(|a| *a != "musl").collect();
    let set = sets.first().map_or("all", |s| s.as_str());
    if sets.len() > 1 || crate::train::parts(set).is_none() {
        eprintln!("usage: cargo xtask pgo [all|<sets joined by +: bench, shapes, corpus>] [musl]");
        return false;
    }
    build(set, musl.then_some(MUSL)).is_some()
}

/// The profile-guided build of `set` for `target` (none: the host's glibc build); its binary.
pub fn build(set: &str, target: Option<&str>) -> Option<PathBuf> {
    // Cargo puts a build for a named target one folder deeper.
    let out = |dir: &Path| target.map_or_else(|| dir.join("release"), |t| dir.join(t).join("release"));
    let target_args: Vec<&str> = target.map_or_else(Vec::new, |t| vec!["--target", t]);
    let root = rig::root();
    let pgo = root.join("target/pgo");
    let raw = pgo.join("raw");
    let _ = std::fs::remove_dir_all(&raw);
    std::fs::create_dir_all(&raw).expect("target/pgo/raw");
    let Some(profdata) = llvm_profdata() else {
        eprintln!("llvm-profdata not found: rustup component add llvm-tools");
        return None;
    };

    eprintln!("[pgo] building the instrumented server...");
    let gen_args = [&["-p", "dredgr-server", "--bin", "dredgr"][..], &target_args].concat();
    if !cargo(&root, &pgo.join("gen"), &format!("{BASE_FLAGS} -Cprofile-generate={}", raw.display()), &gen_args) {
        return None;
    }
    if !cargo(&root, &root.join("target"), BASE_FLAGS, &["-p", "dredgr-mock"]) {
        return None;
    }
    // Build scripts of the instrumented build are instrumented too (without a target: RUSTFLAGS
    // then reach them) and wrote their own counts.
    let _ = std::fs::remove_dir_all(&raw);
    std::fs::create_dir_all(&raw).expect("target/pgo/raw");

    eprintln!("[pgo] training inside the rig ({set})...");
    if !Command::new(root.join("rig/ns.sh")).arg("up").status().is_ok_and(|s| s.success()) {
        eprintln!("could not bring the rig namespace up");
        return None;
    }
    let exe = std::env::current_exe().expect("own path");
    let trained = Command::new(root.join("rig/in.sh"))
        .arg(&exe)
        .args(["pgo", "train", set])
        .env("DREDGR_BIN", out(&pgo.join("gen")).join("dredgr"))
        .env("LLVM_PROFILE_FILE", raw.join("dredgr-%p-%m.profraw"))
        .status()
        .is_ok_and(|s| s.success());
    if !trained {
        eprintln!("training failed");
        return None;
    }
    let profiles: Vec<PathBuf> = std::fs::read_dir(&raw).expect("raw dir").filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "profraw")).collect();
    if profiles.is_empty() {
        eprintln!("training wrote no profile (did the server exit through `exit`?)");
        return None;
    }

    let merged = pgo.join("dredgr.profdata");
    let ok = Command::new(&profdata).arg("merge").arg("-o").arg(&merged).args(&profiles).status().is_ok_and(|s| s.success());
    if !ok {
        eprintln!("llvm-profdata merge failed");
        return None;
    }
    eprintln!("[pgo] merged {} profile(s) of training set {set} into {}", profiles.len(), merged.display());

    // The glibc build is linked by lld (Rust's default there), which lays out the functions the
    // start-up trace ran first, together; the static build's GNU ld does not read the file.
    let order = match target {
        None => Some(startup_order(&root, &pgo, &exe, &out(&pgo.join("gen")).join("dredgr"), &profdata)?),
        Some(_) => None,
    };

    eprintln!("[pgo] building with the profile...");
    // Functions whose code changed since training get no profile instead of a wrong one; the
    // warning about them is noise in a build that names the profile on purpose.
    let mut flags = format!("{BASE_FLAGS} -Cprofile-use={} -Cllvm-args=-no-pgo-warn-mismatch", merged.display());
    if let Some(order) = order {
        // A name the build does not have (a function inlined everywhere) is no error.
        flags += &format!(" -Clink-arg=-Wl,--symbol-ordering-file={} -Clink-arg=-Wl,--no-warn-symbol-ordering", order.display());
    }
    // The same arguments as the instrumented build: the same features, so the same symbol names.
    if !cargo(&root, &pgo.join("use"), &flags, &gen_args) {
        return None;
    }
    let bin = out(&pgo.join("use")).join("dredgr");
    let trained = out(&pgo.join("gen")).join("dredgr");
    if let Err(why) = same_crates(&std::fs::read(&trained).expect("instrumented build"), &std::fs::read(&bin).expect("profile-guided build")) {
        eprintln!("[pgo] the profile does not fit the build: {why}");
        return None;
    }
    eprintln!("[pgo] done: {}\n      bench it with DREDGR_BIN=<that path> cargo xtask bench", bin.display());
    Some(bin)
}

/// The functions dredgr runs from its start to idle with the bench's 76 indexers (`pgo train
/// startup`, the instrumented build `gen`), one symbol name a line, in `target/pgo/startup.order`
/// for the linker to lay out first. Scattered among the rest, they kept about 3.8 MB of the
/// binary's code resident at idle: a page stays mapped once any function on it has run, and a
/// fault maps the pages around it too.
fn startup_order(root: &Path, pgo: &Path, exe: &Path, instrumented: &Path, profdata: &Path) -> Option<PathBuf> {
    eprintln!("[pgo] tracing the start-up inside the rig...");
    let raw = pgo.join("raw-startup");
    let _ = std::fs::remove_dir_all(&raw);
    std::fs::create_dir_all(&raw).expect("target/pgo/raw-startup");
    let traced = Command::new(root.join("rig/in.sh"))
        .arg(exe)
        .args(["pgo", "train", "startup"])
        .env("DREDGR_BIN", instrumented)
        .env("LLVM_PROFILE_FILE", raw.join("dredgr-%p-%m.profraw"))
        .status()
        .is_ok_and(|s| s.success());
    let profiles: Vec<PathBuf> = std::fs::read_dir(&raw).expect("raw-startup dir").filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "profraw")).collect();
    if !traced || profiles.is_empty() {
        eprintln!("the start-up trace failed or wrote no profile");
        return None;
    }
    let merged = pgo.join("startup.profdata");
    if !Command::new(profdata).arg("merge").arg("-o").arg(&merged).args(&profiles).status().is_ok_and(|s| s.success()) {
        eprintln!("llvm-profdata merge of the start-up trace failed");
        return None;
    }
    let shown = Command::new(profdata).args(["show", "--covered"]).arg(&merged).output().ok().filter(|o| o.status.success())?;
    let names = order_names(&String::from_utf8_lossy(&shown.stdout));
    let order = pgo.join("startup.order");
    std::fs::write(&order, names.join("\n") + "\n").expect("target/pgo/startup.order");
    eprintln!("[pgo] {} functions ran from start to idle: {}", names.len(), order.display());
    Some(order)
}

/// The linker's names of the functions `llvm-profdata show --covered` lists: a function local to
/// its crate is listed as `<codegen unit>;<symbol>`.
fn order_names(covered: &str) -> Vec<String> {
    covered.lines().map(|l| l.rsplit(';').next().unwrap_or(l).trim()).filter(|n| !n.is_empty()).map(String::from).collect()
}

/// dredgr's own crates whose code the training counted.
const OWN_CRATES: [&str; 3] = ["dredgr_engine", "dredgr_native", "dredgr_server"];

/// Whether the instrumented build and the profile-guided one name dredgr's crates alike: a
/// function's counts are found by its symbol name, and that carries the crate's hash (`Cs<hash>_`
/// before the crate's name in a v0 name), which changes with the features of anything the crate
/// depends on. Unequal: no function of that crate gets its counts, without a warning.
fn same_crates(trained: &[u8], built: &[u8]) -> Result<(), String> {
    for name in OWN_CRATES {
        let (a, b) = (crate_hash(trained, name), crate_hash(built, name));
        match (a, b) {
            (Some(a), Some(b)) if a == b => {}
            (a, b) => return Err(format!("{name} is {} in the trained build, {} in this one", a.as_deref().unwrap_or("absent"), b.as_deref().unwrap_or("absent"))),
        }
    }
    Ok(())
}

/// The hash in the first v0 symbol name of crate `name` in an unstripped binary's bytes.
fn crate_hash(bin: &[u8], name: &str) -> Option<String> {
    let tail = format!("_{}{name}", name.len());
    let at = bin.windows(tail.len()).position(|w| w == tail.as_bytes())?;
    let head = &bin[..at];
    let start = head.iter().rposition(|&c| !c.is_ascii_alphanumeric())? + 1;
    let word = std::str::from_utf8(&head[start..]).ok()?;
    // `..Cs<hash>`: the last `Cs` of the run before the crate's name.
    let hash = &word[word.rfind("Cs")? + 2..];
    (!hash.is_empty()).then(|| hash.to_string())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_names_drop_the_codegen_unit() {
        let covered = "dredgr_engine.5ad12a243f247874-cgu.0;_RNvCs7NpR25vY9AC_13dredgr_engine3foo\n_RNvCsbK5cWsxQtPf_13dredgr_server4main\n\n";
        assert_eq!(order_names(covered), ["_RNvCs7NpR25vY9AC_13dredgr_engine3foo", "_RNvCsbK5cWsxQtPf_13dredgr_server4main"]);
    }

    /// The hash is read from a v0 name; builds that differ in one crate's hash are refused.
    #[test]
    fn crates_named_alike_or_refused() {
        let a = b"\0_RNvNtCsasYD7KYe088_13dredgr_engine4html3run\0_RNvNtCsjKab_13dredgr_native1x\0_RNvCsiEB_13dredgr_server4main\0";
        let b = b"\0_RINvNtCs8uu_4core3ptr9drop_glueNtNtCsasYD7KYe088_13dredgr_engine\0_RNvCsjKab_13dredgr_native1y\0_RNvCsiEB_13dredgr_server3run\0";
        assert_eq!(crate_hash(a, "dredgr_engine").as_deref(), Some("asYD7KYe088"));
        assert_eq!(crate_hash(b, "dredgr_engine").as_deref(), Some("asYD7KYe088"), "the crate's own Cs, not core's");
        assert_eq!(same_crates(a, b), Ok(()));
        let c = b"\0_RNvNtCsaNRFOLoKwpX_13dredgr_engine4html3run\0_RNvCsjKab_13dredgr_native1x\0_RNvCsiEB_13dredgr_server4main\0";
        let why = same_crates(a, c).unwrap_err();
        assert!(why.contains("asYD7KYe088") && why.contains("aNRFOLoKwpX"), "{why}");
        assert!(same_crates(a, b"\0").unwrap_err().contains("absent"));
    }
}
