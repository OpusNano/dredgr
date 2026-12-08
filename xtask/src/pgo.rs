//! `cargo xtask pgo`: a profile-guided build of the server.
//!
//! 1. Build an instrumented `dredgr` (`-Cprofile-generate`) into `target/pgo/gen`.
//! 2. Train it inside the rig against `dredgr-mock` (`train.rs`): the bench's searches and
//!    bursts and pages of other shapes read by definitions in the corpus's patterns (`all`, the
//!    default), or sets joined by `+` (`cargo xtask pgo bench`, `shapes`,
//!    `shapes+bench+corpus`); it writes its counts when it exits on SIGTERM.
//! 3. Merge them with `llvm-profdata` (`rustup component add llvm-tools`) into
//!    `target/pgo/dredgr.profdata`.
//! 4. For the x86_64 glibc build (linked by lld), trace a start-up alone (`pgo train startup`:
//!    started with the bench's indexers, left idle until its memory settles) and list the
//!    functions it ran in `target/pgo/startup.order`, which the linker lays out first
//!    ([`startup_order`]).
//! 5. Build `dredgr` with `-Cprofile-use` into `target/pgo/use`, alone: built with an example,
//!    Cargo turns on the dev-dependencies' features too (tokio's `test-util`), which changes the
//!    hash in every dependent crate's symbol names, so no function of dredgr's own crates would
//!    find its counts. [`same_crates`] checks it.
//! 6. For the x86_64 glibc build, start that build as in step 4 under `perf record` of its page
//!    faults, add the functions where it fetched code outside the order (the standard library's,
//!    C, ones merged in the final build), and link again, a few rounds ([`fault_order`]).
//!
//! `cargo xtask pgo [set] musl` does the same for the static build (`x86_64-unknown-linux-musl`):
//! trained on this machine as the glibc build is, the result in
//! `target/pgo/use/x86_64-unknown-linux-musl/release/dredgr`.
//!
//! The result of a clean tree is kept in `target/pgo/cache/<key>/dredgr` ([`cache_key`]: the
//! commit, the training set, the target and the toolchain); a later build with the same key
//! takes it from there instead of building (`--rebuild` builds anyway). A tree
//! with uncommitted changes is never cached. `bench --ab --pgo` builds other commits from their
//! worktrees through the same cache ([`build`]'s `src`), in `target/pgo/worktrees/`.
//!
//! Nothing here leaves loopback: training runs only inside the rig, against the mock.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::rig;

/// The flags every build of this repo carries on this host (`.cargo/config.toml`, x86_64's
/// only); an explicit `RUSTFLAGS` replaces them, so they are named again.
const BASE_FLAGS: &str = if cfg!(target_arch = "x86_64") { "-C llvm-args=-align-loops=64" } else { "" };

/// Whether the host's glibc build is linked by lld, which reads the start-up order: Rust's
/// default linker on x86_64 Linux only; elsewhere the system's GNU ld, which ignores the file.
const LLD_LINKS_GLIBC: bool = cfg!(all(target_arch = "x86_64", target_os = "linux"));

/// The static build's target (`cargo xtask pgo musl`): its training runs on this processor, so
/// only x86_64's (the arm64 builds ship plain).
pub const MUSL: &str = "x86_64-unknown-linux-musl";

pub fn run(args: &[String]) -> bool {
    if args.first().map(String::as_str) == Some("train") {
        return crate::train::run(args.get(1).map_or("all", String::as_str));
    }
    let musl = args.iter().any(|a| a == "musl");
    let rebuild = args.iter().any(|a| a == "--rebuild");
    let sets: Vec<&String> = args.iter().filter(|a| *a != "musl" && *a != "--rebuild").collect();
    let set = sets.first().map_or("all", |s| s.as_str());
    if sets.len() > 1 || crate::train::parts(set).is_none() {
        eprintln!(
            "usage: cargo xtask pgo [all|<sets joined by +: bench, shapes, corpus, avistaz, torrentday>] [musl] [--rebuild]"
        );
        return false;
    }
    let target = musl.then_some(MUSL);
    let root = rig::root();
    let Some(bin) = build(&root, set, target, rebuild) else { return false };
    // `target/pgo/use/.../dredgr` stays the last result, also when it came from the cache. It
    // is removed first: Cargo hard-links it to its own copy in `deps/`, which must not change.
    let last = use_dir(&root.join("target/pgo"), target).join("dredgr");
    let _ = std::fs::create_dir_all(last.parent().expect("use dir"));
    if bin != last
        && (std::fs::remove_file(&last).is_err_and(|e| e.kind() != std::io::ErrorKind::NotFound)
            || std::fs::copy(&bin, &last).is_err())
    {
        eprintln!("[pgo] could not copy {} to {}", bin.display(), last.display());
        return false;
    }
    eprintln!("[pgo] done: {}\n      bench it with DREDGR_BIN=<that path> cargo xtask bench", last.display());
    true
}

/// Where Cargo puts the profile-guided build for `target`: a named target one folder deeper.
fn use_dir(pgo: &Path, target: Option<&str>) -> PathBuf {
    let dir = pgo.join("use");
    target.map_or_else(|| dir.join("release"), |t| dir.join(t).join("release"))
}

/// The profile-guided build of the source tree `src` (the checkout, or a worktree of another
/// commit) for training set `set` and `target` (none: the host's glibc build); its binary.
/// Taken from the cache when `src` is clean and was built before, unless `rebuild`.
pub fn build(src: &Path, set: &str, target: Option<&str>, rebuild: bool) -> Option<PathBuf> {
    let key = cache_key(src, set, target);
    let cached = key.as_ref().map(|k| cached_bin(k));
    match &cached {
        Some(bin) if bin.exists() && !rebuild => {
            eprintln!("[pgo] built before, from the cache: {}", bin.display());
            return Some(bin.clone());
        }
        Some(_) => {}
        None => eprintln!("[pgo] uncommitted changes in {}: the build is not cached", src.display()),
    }
    let bin = build_fresh(src, set, target)?;
    let Some(cached) = cached else { return Some(bin) };
    let dir = cached.parent().expect("cache entry");
    std::fs::create_dir_all(dir).expect("target/pgo/cache");
    let part = dir.join("dredgr.part");
    if std::fs::copy(&bin, &part).and_then(|_| std::fs::rename(&part, &cached)).is_err() {
        eprintln!("[pgo] could not keep the build in {}", cached.display());
        return Some(bin);
    }
    eprintln!("[pgo] kept in the cache: {}", cached.display());
    Some(cached)
}

/// The cache key of a commit's build from a worktree of it ([`cache_key`] of a clean tree).
pub fn commit_key(commit: &str, set: &str, target: Option<&str>) -> Option<String> {
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let out = Command::new(rustc).arg("-vV").output().ok().filter(|o| o.status.success())?;
    key_of(commit, set, target, &String::from_utf8_lossy(&out.stdout))
}

/// The cache entry of `key` ([`cache_key`]).
pub fn cached_bin(key: &str) -> PathBuf {
    rig::root().join("target/pgo/cache").join(key).join("dredgr")
}

/// What a profile-guided build depends on, as a directory name: the commit, the training set,
/// the target and the toolchain (`rustc -vV` run in `src`, so a toolchain file there counts),
/// for example `518d64b2e1a3-all-glibc-1.91.0-f8297e351`. None when `src` has uncommitted
/// changes to tracked files: the commit would not name what is built. Untracked files are not
/// looked at; one that matters is named by a tracked file (`mod`), which is then changed.
///
/// The trainer (this xtask, its mock and pages) is not in the key: a worktree of an older commit
/// is trained by the checkout's xtask, so both sides of a comparison see the same training.
pub fn cache_key(src: &Path, set: &str, target: Option<&str>) -> Option<String> {
    let run = |cmd: &str, args: &[&str]| {
        let out = Command::new(cmd).args(args).current_dir(src).output().ok().filter(|o| o.status.success())?;
        String::from_utf8(out.stdout).ok()
    };
    if !run("git", &["status", "--porcelain", "--untracked-files=no"])?.trim().is_empty() {
        return None;
    }
    let commit = run("git", &["rev-parse", "HEAD"])?;
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let toolchain = run(&rustc, &["-vV"])?;
    key_of(commit.trim(), set, target, &toolchain)
}

fn key_of(commit: &str, set: &str, target: Option<&str>, rustc_vv: &str) -> Option<String> {
    let field = |name: &str| rustc_vv.lines().find_map(|l| l.strip_prefix(name)).map(str::trim);
    let release = field("release: ")?;
    // A locally built rustc has no commit hash ("unknown"): its release alone names it.
    let hash = field("commit-hash: ").unwrap_or("unknown");
    let target = target.unwrap_or("glibc");
    (commit.len() >= 12).then(|| format!("{}-{set}-{target}-{release}-{}", &commit[..12], &hash[..hash.len().min(9)]))
}

/// The profile-guided build itself, from `src`, into `target/pgo` of the checkout.
fn build_fresh(src: &Path, set: &str, target: Option<&str>) -> Option<PathBuf> {
    // Cargo puts a build for a named target one folder deeper.
    let out = |dir: &Path| target.map_or_else(|| dir.join("release"), |t| dir.join(t).join("release"));
    let target_args: Vec<&str> = target.map_or_else(Vec::new, |t| vec!["--target", t]);
    let root = rig::root();
    let pgo = root.join("target/pgo");
    // Another tree's builds go to target directories of their own. Cargo names a workspace
    // crate's build by its path within the workspace, not the checkout's, and finds it fresh
    // when its sources are older than the build: the checkout's sources, older than a build
    // just made from a worktree of another commit, would be linked with that commit's crates. A
    // new worktree's files are newer than any earlier build, so worktrees can share theirs.
    let dirs = if src == root { pgo.clone() } else { pgo.join("worktrees") };
    let (gen_target, use_target) = (dirs.join("gen"), dirs.join("use"));
    let raw = pgo.join("raw");
    let _ = std::fs::remove_dir_all(&raw);
    std::fs::create_dir_all(&raw).expect("target/pgo/raw");
    let Some(profdata) = llvm_profdata() else {
        eprintln!("llvm-profdata not found: rustup component add llvm-tools");
        return None;
    };

    eprintln!("[pgo] building the instrumented server...");
    let gen_args = [&["-p", "dredgr-server", "--bin", "dredgr"][..], &target_args].concat();
    if !cargo(src, &gen_target, &format!("{BASE_FLAGS} -Cprofile-generate={}", raw.display()), &gen_args) {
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
        .env("DREDGR_BIN", out(&gen_target).join("dredgr"))
        .env("LLVM_PROFILE_FILE", raw.join("dredgr-%p-%m.profraw"))
        .status()
        .is_ok_and(|s| s.success());
    if !trained {
        eprintln!("training failed");
        return None;
    }
    let profiles: Vec<PathBuf> = std::fs::read_dir(&raw)
        .expect("raw dir")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "profraw"))
        .collect();
    if profiles.is_empty() {
        eprintln!("training wrote no profile (did the server exit through `exit`?)");
        return None;
    }

    let merged = pgo.join("dredgr.profdata");
    let ok =
        Command::new(&profdata).arg("merge").arg("-o").arg(&merged).args(&profiles).status().is_ok_and(|s| s.success());
    if !ok {
        eprintln!("llvm-profdata merge failed");
        return None;
    }
    eprintln!("[pgo] merged {} profile(s) of training set {set} into {}", profiles.len(), merged.display());

    // lld lays out the functions the start-up trace ran first, together.
    let order = match target {
        None if LLD_LINKS_GLIBC => Some(startup_order(&root, &pgo, &exe, &out(&gen_target).join("dredgr"), &profdata)?),
        _ => None,
    };

    eprintln!("[pgo] building with the profile...");
    // Functions whose code changed since training get no profile instead of a wrong one; the
    // warning about them is noise in a build that names the profile on purpose.
    let mut flags = format!("{BASE_FLAGS} -Cprofile-use={} -Cllvm-args=-no-pgo-warn-mismatch", merged.display());
    if let Some(order) = &order {
        // A name the build does not have (a function inlined everywhere) is no error.
        flags += &format!(
            " -Clink-arg=-Wl,--symbol-ordering-file={} -Clink-arg=-Wl,--no-warn-symbol-ordering",
            order.display()
        );
    }
    // The same arguments as the instrumented build: the same features, so the same symbol names.
    if !cargo(src, &use_target, &flags, &gen_args) {
        return None;
    }
    let bin = out(&use_target).join("dredgr");
    if let Some(order) = &order {
        for round in 1..=FAULT_ROUNDS {
            let added = fault_order(&root, &pgo, &exe, &bin, order)?;
            eprintln!("[pgo] fault round {round}: {added} functions added to the order");
            if added == 0 {
                break;
            }
            // Cargo does not see the order file change: the server's crate is built again so
            // that it is linked again.
            let _ = std::fs::File::open(src.join("crates/dredgr-server/src/main.rs"))
                .and_then(|f| f.set_modified(std::time::SystemTime::now()));
            if !cargo(src, &use_target, &flags, &gen_args) {
                return None;
            }
        }
    }
    let trained = out(&gen_target).join("dredgr");
    if let Err(why) = same_crates(
        &std::fs::read(&trained).expect("instrumented build"),
        &std::fs::read(&bin).expect("profile-guided build"),
    ) {
        eprintln!("[pgo] the profile does not fit the build: {why}");
        return None;
    }
    Some(bin)
}

/// The functions dredgr runs from its start to idle with the bench's 76 indexers (`pgo train
/// startup`, the instrumented build `gen`), one symbol name a line, in `target/pgo/startup.order`
/// for the linker to lay out first. Scattered among the rest, they keep pages of the binary's code
/// resident at idle: a page stays mapped once any function on it has run, and a fault maps the
/// pages around it too.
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
    let profiles: Vec<PathBuf> = std::fs::read_dir(&raw)
        .expect("raw-startup dir")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "profraw"))
        .collect();
    if !traced || profiles.is_empty() {
        eprintln!("the start-up trace failed or wrote no profile");
        return None;
    }
    let merged = pgo.join("startup.profdata");
    if !Command::new(profdata).arg("merge").arg("-o").arg(&merged).args(&profiles).status().is_ok_and(|s| s.success()) {
        eprintln!("llvm-profdata merge of the start-up trace failed");
        return None;
    }
    let shown =
        Command::new(profdata).args(["show", "--covered"]).arg(&merged).output().ok().filter(|o| o.status.success())?;
    let names = order_names(&String::from_utf8_lossy(&shown.stdout));
    let order = pgo.join("startup.order");
    std::fs::write(&order, names.join("\n") + "\n").expect("target/pgo/startup.order");
    eprintln!("[pgo] {} functions ran from start to idle: {}", names.len(), order.display());
    Some(order)
}

/// How many times [`fault_order`] adds to the order and the build is linked again, at most.
const FAULT_ROUNDS: u32 = 8;

/// The start-up trace counts only the code compiled with counters: not the standard library's
/// precompiled functions, nor C (SQLite, ring), nor a function the final build merged into an
/// identical one under the other's name. Those still run at start and each fault on them maps the
/// 64 kB around it (the kernel's fault-around). This starts the profile-guided build `bin` as the
/// trace does, under `perf record` of its page faults, and adds to `order` the functions in which
/// an instruction fetch faulted outside it: the first function run in each such 64 kB, so a
/// round finds what the previous one hid. Returns how many it added.
fn fault_order(root: &Path, pgo: &Path, exe: &Path, bin: &Path, order: &Path) -> Option<usize> {
    let data = pgo.join("faults.data");
    let wrapper = pgo.join("faults.sh");
    let _ = std::fs::remove_file(&data);
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nexec perf record -q -e page-faults -c 1 -d -o '{}' -- '{}' \"$@\"\n",
            data.display(),
            bin.display()
        ),
    )
    .expect("target/pgo/faults.sh");
    std::fs::set_permissions(&wrapper, std::os::unix::fs::PermissionsExt::from_mode(0o755)).expect("faults.sh mode");
    let traced = Command::new(root.join("rig/in.sh"))
        .arg(exe)
        .args(["pgo", "train", "startup"])
        .env("DREDGR_BIN", &wrapper)
        .status()
        .is_ok_and(|s| s.success());
    let script = Command::new("perf")
        .arg("script")
        .arg("-i")
        .arg(&data)
        .args(["-F", "ip,addr", "--show-mmap-events"])
        .output()
        .ok()
        .filter(|o| o.status.success());
    let Some(script) = script.filter(|_| traced) else {
        eprintln!("the page fault trace failed: it needs perf (linux-tools) and kernel.perf_event_paranoid at most 2");
        return None;
    };
    let nm = Command::new(llvm_tool("llvm-nm")?)
        .args(["--defined-only", "-S"])
        .arg(bin)
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let text = std::fs::read_to_string(order).expect("startup.order");
    let known: std::collections::HashSet<&str> = text.lines().collect();
    let added: Vec<String> = faulted_functions(
        &String::from_utf8_lossy(&script.stdout),
        &bin.to_string_lossy(),
        &String::from_utf8_lossy(&nm.stdout),
    )
    .into_iter()
    .filter(|n| !known.contains(n.as_str()))
    .collect();
    std::fs::write(order, text + &added.iter().map(|n| format!("{n}\n")).collect::<String>()).expect("startup.order");
    Some(added.len())
}

/// The functions (by `llvm-nm -S` of the binary at `path`) in which an instruction fetch faulted,
/// from `perf script -F ip,addr --show-mmap-events`: a sample whose fault address is its own
/// instruction pointer, in the process whose mapping of `path` at file offset 0 gives the load
/// address. In the order they first faulted; `_start`, run once by the kernel's entry, is left
/// where the linker puts it.
fn faulted_functions(script: &str, path: &str, nm: &str) -> Vec<String> {
    let mut funcs: Vec<(u64, u64, &str)> = nm
        .lines()
        .filter_map(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            let [addr, size, kind, name] = w[..] else { return None };
            let size = u64::from_str_radix(size, 16).ok().filter(|&s| s > 0)?;
            matches!(kind, "t" | "T" | "W" | "w")
                .then(|| u64::from_str_radix(addr, 16).ok().map(|a| (a, size, name)))?
        })
        .collect();
    funcs.sort_unstable();
    let mut base = None;
    let mut out: Vec<String> = Vec::new();
    for line in script.lines() {
        if line.contains("PERF_RECORD_MMAP2") {
            // `... [0x<start>(0x<len>) @ <offset> ...]: r--p <path>`
            if base.is_none() && line.trim_end().ends_with(path) {
                let (start, offset) = (
                    line.split_once("[0x").and_then(|(_, r)| r.split_once('(')),
                    line.split_once(") @ ").and_then(|(_, r)| r.split_whitespace().next()),
                );
                if let (Some((start, _)), Some("0")) = (start, offset) {
                    base = u64::from_str_radix(start, 16).ok();
                }
            }
            continue;
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        let (Some(base), &[ip, addr]) = (base, &words[..]) else { continue };
        let (Ok(ip), Ok(addr)) = (u64::from_str_radix(ip, 16), u64::from_str_radix(addr, 16)) else { continue };
        let Some(at) = addr.checked_sub(base).filter(|_| ip == addr) else { continue };
        let i = funcs.partition_point(|f| f.0 <= at);
        if let Some(&(start, size, name)) = i.checked_sub(1).map(|i| &funcs[i])
            && at < start + size
            && name != "_start"
            && !out.iter().any(|n| n == name)
        {
            out.push(name.to_string());
        }
    }
    out
}

/// The linker's names of the functions `llvm-profdata show --covered` lists: a function local to
/// its crate is listed as `<codegen unit>;<symbol>`.
fn order_names(covered: &str) -> Vec<String> {
    covered
        .lines()
        .map(|l| l.rsplit(';').next().unwrap_or(l).trim())
        .filter(|n| !n.is_empty())
        .map(String::from)
        .collect()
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
            (a, b) => {
                return Err(format!(
                    "{name} is {} in the trained build, {} in this one",
                    a.as_deref().unwrap_or("absent"),
                    b.as_deref().unwrap_or("absent")
                ));
            }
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

const FAT_LTO_JOBS_WITHIN_MEMORY: &str = "4";

fn cargo(root: &Path, target_dir: &Path, rustflags: &str, args: &[&str]) -> bool {
    let mut cmd = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    // What `cargo xtask` (a `cargo run`) set for xtask itself is not passed on: a crate that
    // reads `CARGO_MANIFEST_DIR` (ring) is rebuilt when it differs, and the mock's build in
    // target/release would make the next `cargo xtask` rebuild itself.
    for (key, _) in std::env::vars_os() {
        let key = key.to_string_lossy();
        if key.starts_with("CARGO_PKG_")
            || key.starts_with("CARGO_MANIFEST_")
            || matches!(&*key, "CARGO_CRATE_NAME" | "CARGO_BIN_NAME" | "CARGO_PRIMARY_PACKAGE")
        {
            cmd.env_remove(&*key);
        }
    }
    cmd.current_dir(root)
        .args(["build", "--release"])
        .args(args)
        .env("CARGO_TARGET_DIR", target_dir)
        .env("RUSTFLAGS", rustflags)
        .env(
            "CARGO_BUILD_JOBS",
            std::env::var("CARGO_BUILD_JOBS").unwrap_or_else(|_| FAT_LTO_JOBS_WITHIN_MEMORY.into()),
        )
        .status()
        .is_ok_and(|s| s.success())
}

/// `llvm-profdata` of the active toolchain (the `llvm-tools` component), matching its LLVM.
fn llvm_profdata() -> Option<PathBuf> {
    llvm_tool("llvm-profdata")
}

/// A tool of the active toolchain's `llvm-tools` component.
fn llvm_tool(tool: &str) -> Option<PathBuf> {
    let out = Command::new("rustc").args(["--print", "sysroot"]).output().ok()?;
    let sysroot = String::from_utf8(out.stdout).ok()?;
    let host = Command::new("rustc").arg("-vV").output().ok()?;
    let host = String::from_utf8(host.stdout).ok()?;
    let triple = host.lines().find_map(|l| l.strip_prefix("host: "))?;
    let p = Path::new(sysroot.trim()).join("lib/rustlib").join(triple).join("bin").join(tool);
    p.exists().then_some(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cache_key_names_commit_set_target_and_toolchain() {
        let vv = "rustc 1.91.0 (f8297e351 2025-10-28)\nbinary: rustc\ncommit-hash: f8297e351a40c1439a467bbbb6879088047f50b3\nhost: x86_64-unknown-linux-gnu\nrelease: 1.91.0\n";
        let commit = "518d64b2e1a3c0ffee00518d64b2e1a3c0ffee00";
        assert_eq!(key_of(commit, "all", None, vv).as_deref(), Some("518d64b2e1a3-all-glibc-1.91.0-f8297e351"));
        assert_eq!(
            key_of(commit, "bench+shapes", Some(MUSL), vv).as_deref(),
            Some("518d64b2e1a3-bench+shapes-x86_64-unknown-linux-musl-1.91.0-f8297e351")
        );
        assert_ne!(
            key_of(commit, "all", None, vv),
            key_of(commit, "all", None, &vv.replace("f8297e351a", "0123456789")),
            "another toolchain of the same release is another entry"
        );
        assert_eq!(key_of(commit, "all", None, "binary: rustc\n"), None, "no release: no key");
        assert_eq!(key_of("518d64b", "all", None, vv), None, "a short commit is no name");
    }

    /// Only instruction fetches count (fault address equal to the instruction pointer), at the
    /// load address of the mapping at offset 0, each function once, `_start` and addresses
    /// outside a function left out.
    #[test]
    fn faulted_functions_are_instruction_fetches_in_the_binary() {
        let path = "/b/target/pgo/use/release/dredgr";
        let script = format!(
            "PERF_RECORD_MMAP2 1/1: [0x7000(0x1000) @ 0x7000 00:00 0 0]: rw-p //anon\n\
             PERF_RECORD_MMAP2 1/1: [0x100000(0xb9b000) @ 0 <ab>]: r--p {path}\n\
             PERF_RECORD_MMAP2 1/1: [0x3e9000(0x841000) @ 0x2e8000 <ab>]: r-xp {path}\n\
             \x20   102000     102000\n\
             \x20   102010     102010\n\
             \x20   102040     203000\n\
             \x20   100100     100100\n\
             \x20   102100     102100\n\
             \x20   109000     109000\n\
             \x20   102000     102000\n"
        );
        let nm = "0000000000002000 0000000000000040 t sqlite3_initialize\n\
                  0000000000003000 0000000000000010 T _RNvCs1_3std3foo\n\
                  0000000000000100 0000000000000010 T _start\n\
                  0000000000002100 0000000000000020 W memcpy_like\n\
                  0000000000004000 0000000000000000 t empty\n\
                  0000000000005000 0000000000000010 d data\n";
        assert_eq!(faulted_functions(&script, path, nm), ["sqlite3_initialize", "memcpy_like"]);
    }

    #[test]
    fn order_names_drop_the_codegen_unit() {
        let covered = "dredgr_engine.5ad12a243f247874-cgu.0;_RNvCs7NpR25vY9AC_13dredgr_engine3foo\n_RNvCsbK5cWsxQtPf_13dredgr_server4main\n\n";
        assert_eq!(
            order_names(covered),
            ["_RNvCs7NpR25vY9AC_13dredgr_engine3foo", "_RNvCsbK5cWsxQtPf_13dredgr_server4main"]
        );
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
