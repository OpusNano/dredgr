//! `cargo xtask package`: the release package.
//!
//! The binary that ships is the profile-guided build the benches measure (`cargo xtask pgo`),
//! linked against the system's glibc (not static: a static glibc build loads the system's
//! name-service modules at its first name lookup), stripped, with its debug line tables in a
//! separate file the binary names (`.gnu_debuglink`) and shares a build id with, so a crash's
//! addresses can be read back to source lines without shipping them to every user. Into
//! `target/package/`:
//!
//! - `dredgr-<version>-<commit>-x86_64-linux-gnu.tar.gz`: `dredgr-<version>-<commit>/` with
//!   `dredgr`, `LICENSE`, `NOTICE` and the users' guides in `docs/` ([`USER_DOCS`], from
//!   `docs/user/`);
//! - `dredgr-<version>-<commit>-x86_64-linux-gnu.debug.tar.gz`: `dredgr.debug` (compressed
//!   sections);
//! - `SHA256SUMS` of every archive there of the same version and commit, so the packages of
//!   several systems ([`Arch`], [`Link`]) made one after another share one list.
//!
//! The archives are reproducible from the same binary: names sorted, owner 0, the commit's time,
//! gzip without a name or time. Before anything is written the package is checked ([`check`]):
//! stripped, the link and build id agreeing, the line tables readable through the debug file
//! (`main` read back to `main.rs`), only the C library's own libraries needed, no glibc symbol
//! version newer than [`GLIBC_FLOOR`], `--version` naming the commit, `--help`; then the packaged
//! binary is started in the rig (`package smoke`): `/ping`, the API key asked, the version in the
//! log, a clean stop on SIGTERM.
//!
//! `cargo xtask package` builds from a clean tree (the PGO build with `DREDGR_COMMIT`);
//! `cargo xtask package musl` the same for the static build; `cargo xt package <binary>`
//! packages a build already made (its own `--version` names it).
//!
//! A static musl build (`--target x86_64-unknown-linux-musl`, for Alpine and from-scratch
//! containers) is packaged the same way as `...-x86_64-linux-musl`, told apart by
//! the binary itself ([`Link`]): no interpreter and no library needed, and none of glibc's
//! name-service loader in it (a static glibc build loads the system's modules at its first name
//! lookup); the glibc floor does not apply to it.
//!
//! An arm64 build (`--target aarch64-unknown-linux-gnu` or `-musl`) is packaged as
//! `...-aarch64-linux-gnu` or `...-aarch64-linux-musl`, its processor also read from the binary
//! ([`Arch`]); on an x86_64 host the cross binutils (`aarch64-linux-gnu-*`) take it apart and
//! `qemu-aarch64` runs it, the rig's start included ([`launcher`]). A 32-bit ARM build
//! (`--target armv7-unknown-linux-gnueabihf` or `-musleabihf`) the same way as
//! `...-armv7-linux-gnueabihf` or `...-armv7-linux-musleabihf`, through `arm-linux-gnueabihf-*`
//! and `qemu-arm`; the binary must say ARMv7 and hard-float calls.
//!
//! Windows (`cargo xt package x86_64-pc-windows-gnu`): a zip, [`windows`].
//! macOS (`cargo xt package aarch64-apple-darwin` or `x86_64-apple-darwin`, on a Mac only):
//! [`macos`].

mod macos;
mod windows;

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::rig;

/// The newest glibc symbol version the binary may need: what it needs today (`GLIBC_2.34`,
/// RHEL 9; Debian 12 has 2.36, Ubuntu 22.04 2.35). A dependency that asks for a newer one would
/// silently drop those systems; the package refuses it instead.
pub const GLIBC_FLOOR: (u32, u32) = (2, 34);

/// The shared libraries the binary may need: the C library's own, present on every glibc system
/// (the loader's name is the processor's).
const ALLOWED_NEEDED: [&str; 6] =
    ["libc.so.6", "libm.so.6", "libgcc_s.so.1", "ld-linux-x86-64.so.2", "ld-linux-aarch64.so.1", "ld-linux-armhf.so.3"];

/// The processor the binary is built for, from its ELF header and ARM attributes (`readelf -h
/// -A`: `Machine:`, and for 32-bit ARM the flags and `Tag_CPU_arch`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arch {
    X86_64,
    /// arm64: Raspberry Pi 3 and later on a 64-bit system, ARM NAS boxes, Graviton.
    Aarch64,
    /// 32-bit ARMv7-A with hard-float calls (armhf): Raspberry Pi 2 and later on a 32-bit system,
    /// older ARM NAS boxes. ARMv6 (Pi 1, Zero) and soft-float are not built.
    Armv7,
}

impl Arch {
    fn read(readelf: &str) -> Result<Arch, String> {
        let field = |name: &str| readelf.lines().find_map(|l| l.trim().strip_prefix(name)).map(str::trim);
        let machine = field("Machine:").ok_or("no Machine: line in the ELF header")?;
        match machine {
            "Advanced Micro Devices X86-64" => Ok(Arch::X86_64),
            "AArch64" => Ok(Arch::Aarch64),
            "ARM" => {
                if !field("Flags:").is_some_and(|f| f.contains("hard-float ABI")) {
                    return Err(
                        "a 32-bit ARM binary without hard-float calls (armel), which dredgr is not packaged for".into(),
                    );
                }
                match (field("Tag_CPU_arch:"), field("Tag_CPU_arch_profile:")) {
                    (Some("v7"), Some("Application")) => Ok(Arch::Armv7),
                    (arch, profile) => Err(format!(
                        "a 32-bit ARM binary for {} ({}), not ARMv7-A",
                        arch.unwrap_or("no stated processor"),
                        profile.unwrap_or("no profile")
                    )),
                }
            }
            other => Err(format!("a binary for {other}, which dredgr is not packaged for")),
        }
    }

    fn of(bin: &Path) -> Result<Arch, String> {
        Arch::read(&output(Command::new("readelf").args(["-h", "-A"]).arg(bin))?)
    }

    /// The package's name for it.
    fn name(self) -> &'static str {
        match self {
            Arch::X86_64 => "x86_64",
            Arch::Aarch64 => "aarch64",
            Arch::Armv7 => "armv7",
        }
    }

    /// Rust's name (`std::env::consts::ARCH`) and qemu's (`qemu-<this>`).
    fn rust(self) -> &'static str {
        match self {
            Arch::Armv7 => "arm",
            other => other.name(),
        }
    }

    /// The GNU system name: the cross binutils' prefix and the cross glibc's folder in `/usr`.
    fn gnu(self) -> &'static str {
        match self {
            Arch::X86_64 => "x86_64-linux-gnu",
            Arch::Aarch64 => "aarch64-linux-gnu",
            Arch::Armv7 => "arm-linux-gnueabihf",
        }
    }

    /// Not this machine's: taken apart by the cross binutils, run by qemu.
    fn foreign(self) -> bool {
        self.rust() != std::env::consts::ARCH
    }

    /// `objcopy`, `strip`, `nm`, `addr2line` that read this processor's code.
    fn tool(self, name: &str) -> Command {
        if self.foreign() { Command::new(format!("{}-{name}", self.gnu())) } else { Command::new(name) }
    }
}

/// A command running `bin`: itself, or through `qemu-<arch>` with the cross glibc's folder as its
/// root for a foreign build (`gcc-aarch64-linux-gnu`'s `/usr/aarch64-linux-gnu`,
/// `gcc-arm-linux-gnueabihf`'s `/usr/arm-linux-gnueabihf`; a static build ignores it).
fn launcher(bin: &Path) -> Result<Command, String> {
    if macos::is_macho(bin) {
        return Ok(Command::new(bin));
    }
    let arch = Arch::of(bin)?;
    if !arch.foreign() {
        return Ok(Command::new(bin));
    }
    let mut cmd = Command::new(format!("qemu-{}", arch.rust()));
    cmd.arg("-L").arg(format!("/usr/{}", arch.gnu())).arg(bin);
    Ok(cmd)
}

/// How the binary gets its C library, read from the binary ([`link_kind`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Link {
    /// Linked against the system's glibc at start (the shipped build).
    Glibc,
    /// Static, with musl's C library inside.
    Musl,
}

impl Link {
    fn abi(self) -> &'static str {
        match self {
            Link::Glibc => "gnu",
            Link::Musl => "musl",
        }
    }
}

/// The package's platform name: `x86_64-linux-gnu`, `aarch64-linux-musl`, ...; 32-bit ARM's
/// says its calling convention as its toolchains do: `armv7-linux-gnueabihf`, `-musleabihf`.
fn triple(arch: Arch, link: Link) -> String {
    let eabi = if arch == Arch::Armv7 { "eabihf" } else { "" };
    format!("{}-linux-{}{eabi}", arch.name(), link.abi())
}

/// The users' guides the package carries in `docs/`, from `docs/user/`: exactly
/// that folder's files, linking only to each other (`tests::the_user_docs_are_the_folder`).
pub const USER_DOCS: [&str; 5] = ["README.md", "install.md", "switching.md", "configuration.md", "api.md"];

/// The targets `cargo xt package <target>` builds itself: the plain release
/// build, not the profile-guided one, whose training runs the server on this machine's
/// processor; the C compiler and linker for each come from `.cargo/config.toml`.
const CROSS: [&str; 4] = [
    "aarch64-unknown-linux-gnu",
    "aarch64-unknown-linux-musl",
    "armv7-unknown-linux-gnueabihf",
    "armv7-unknown-linux-musleabihf",
];

pub fn run(args: &[String]) -> bool {
    if args.first().map(String::as_str) == Some("smoke") {
        return smoke(Path::new(args.get(1).map_or("", String::as_str)));
    }
    let root = rig::root();
    let bin = match args.first().map(String::as_str) {
        Some(target) if CROSS.contains(&target) || target == windows::TARGET || macos::TARGETS.contains(&target) => {
            if macos::TARGETS.contains(&target) && !cfg!(target_os = "macos") {
                eprintln!(
                    "package: {target} links and packs on a Mac only (Apple's SDK, dsymutil): the release's macos jobs"
                );
                return false;
            }
            if !committed(&root) {
                return false;
            }
            let mut build = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
            build
                .args(["build", "--release", "--package", "dredgr-server", "--bin", "dredgr", "--target", target])
                .current_dir(&root);
            if macos::TARGETS.contains(&target) {
                // The object files kept: `dsymutil` reads the line tables from them.
                build.env("CARGO_PROFILE_RELEASE_SPLIT_DEBUGINFO", "unpacked");
            }
            let built = build.status().is_ok_and(|s| s.success());
            if !built {
                eprintln!("package: the {target} build failed (above)");
                return false;
            }
            let exe = if target == windows::TARGET { "release/dredgr.exe" } else { "release/dredgr" };
            root.join("target").join(target).join(exe)
        }
        Some(given) if given != "musl" => PathBuf::from(given),
        musl => {
            if !committed(&root) {
                return false;
            }
            match crate::pgo::build(&root, "all", musl.map(|_| crate::pgo::MUSL), false) {
                Some(bin) => bin,
                None => return false,
            }
        }
    };
    match package(&root, &bin) {
        Ok(lines) => {
            for l in lines {
                println!("{l}");
            }
            true
        }
        Err(e) => {
            eprintln!("package: {e}");
            false
        }
    }
}

/// A clean tree, its commit set as `DREDGR_COMMIT` for the build to come (`option_env!` puts
/// it into `dredgr --version`, and the package is named after it).
fn committed(root: &Path) -> bool {
    let dirty = Command::new("git")
        .args(["status", "--porcelain"])
        .current_dir(root)
        .output()
        .map(|o| !o.stdout.is_empty())
        .unwrap_or(true);
    if dirty {
        eprintln!("package: the tree has changes; commit first (the package is named after the commit)");
        return false;
    }
    let commit = rig::git_commit();
    // SAFETY: nothing else runs yet; the build's cargo inherits it.
    unsafe { std::env::set_var("DREDGR_COMMIT", &commit) };
    true
}

fn package(root: &Path, bin: &Path) -> Result<Vec<String>, String> {
    if !bin.is_file() {
        return Err(format!("no binary at {}", bin.display()));
    }
    if windows::is_windows(bin) {
        return windows::package(root, bin);
    }
    if macos::is_macho(bin) {
        return macos::package(root, bin);
    }
    let arch = Arch::of(bin)?;
    let version_line = output(launcher(bin)?.arg("--version"))?;
    let label = label(&version_line).ok_or_else(|| format!("{} --version said {version_line:?}", bin.display()))?;
    let out = root.join("target/package");
    let work = out.join("work");
    let _ = std::fs::remove_dir_all(&work);
    let dir = work.join(format!("dredgr-{label}"));
    let debug_dir = work.join("debug");
    mkdir(&dir)?;
    mkdir(&debug_dir)?;

    let shipped = dir.join("dredgr");
    let debug = debug_dir.join("dredgr.debug");
    run_tool(arch.tool("objcopy").args(["--only-keep-debug", "--compress-debug-sections=zlib"]).arg(bin).arg(&debug))?;
    run_tool(arch.tool("strip").args(["--strip-all", "-o"]).arg(&shipped).arg(bin))?;
    run_tool(arch.tool("objcopy").arg("--add-gnu-debuglink=dredgr.debug").arg(&shipped).current_dir(&debug_dir))?;
    std::fs::copy(root.join("LICENSE"), dir.join("LICENSE")).map_err(|e| format!("LICENSE: {e}"))?;
    std::fs::copy(root.join("NOTICE"), dir.join("NOTICE")).map_err(|e| format!("NOTICE: {e}"))?;
    mkdir(&dir.join("docs"))?;
    for doc in USER_DOCS {
        std::fs::copy(root.join("docs/user").join(doc), dir.join("docs").join(doc))
            .map_err(|e| format!("docs/user/{doc}: {e}"))?;
    }

    let (link, mut lines) = check(arch, &shipped, &debug, &version_line)?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    if !Command::new(root.join("rig/ns.sh")).arg("up").status().is_ok_and(|s| s.success()) {
        return Err("could not bring the rig namespace up".into());
    }
    if !Command::new(root.join("rig/in.sh"))
        .arg(exe)
        .args(["package", "smoke"])
        .arg(&shipped)
        .status()
        .is_ok_and(|s| s.success())
    {
        return Err("the packaged binary's start in the rig failed (above)".into());
    }
    lines.push("started in the rig: /ping, the API key asked, the version logged, stopped on SIGTERM".into());

    let mtime = output(Command::new("git").args(["log", "-1", "--format=%ct"]).current_dir(root))?;
    let name = format!("dredgr-{label}-{}", triple(arch, link));
    let main_archive = format!("{name}.tar.gz");
    let debug_archive = format!("{name}.debug.tar.gz");
    for f in [&main_archive, &debug_archive] {
        let _ = std::fs::remove_file(out.join(f));
    }
    tar(&work, &format!("dredgr-{label}"), &mtime, &out.join(&main_archive))?;
    tar(&debug_dir, "dredgr.debug", &mtime, &out.join(&debug_archive))?;
    sums(&out, &label)?;
    for f in [&main_archive, &debug_archive] {
        let len = std::fs::metadata(out.join(f)).map_or(0, |m| m.len());
        lines.push(format!("{}: {} bytes", out.join(f).display(), len));
    }
    lines.push(format!(
        "binary {} bytes, debug file {} bytes",
        std::fs::metadata(&shipped).map_or(0, |m| m.len()),
        std::fs::metadata(&debug).map_or(0, |m| m.len())
    ));
    let _ = std::fs::remove_dir_all(&work);
    Ok(lines)
}

/// The systems a release is packaged for, as its archives name them (`tools/release/dist.sh`
/// wants the same).
const SYSTEMS: [&str; 9] = [
    "x86_64-linux-gnu",
    "x86_64-linux-musl",
    "aarch64-linux-gnu",
    "aarch64-linux-musl",
    "armv7-linux-gnueabihf",
    "armv7-linux-musleabihf",
    windows::SYSTEM,
    macos::SYSTEMS[0],
    macos::SYSTEMS[1],
];

/// `SHA256SUMS` in `out` of every archive there of the release `label`.
fn sums(out: &Path, label: &str) -> Result<(), String> {
    let archives = same_release(out, label)?;
    // macOS has `shasum` (the same lines), not always `sha256sum`.
    let mut cmd = if cfg!(target_os = "macos") {
        let mut c = Command::new("shasum");
        c.args(["-a", "256"]);
        c
    } else {
        Command::new("sha256sum")
    };
    let sums = output(cmd.args(&archives).current_dir(out))?;
    std::fs::write(out.join("SHA256SUMS"), format!("{sums}\n")).map_err(|e| format!("SHA256SUMS: {e}"))
}

/// The archives in `out` of the release `label` (`dredgr-<label>-<system>[.debug].tar.gz`, or
/// `.zip` for Windows), sorted: another commit's are left out of its `SHA256SUMS`.
fn same_release(out: &Path, label: &str) -> Result<Vec<String>, String> {
    let names = std::fs::read_dir(out)
        .map_err(|e| format!("{}: {e}", out.display()))?
        .filter_map(|e| e.ok()?.file_name().into_string().ok());
    Ok(of_release(names, label))
}

fn of_release(names: impl Iterator<Item = String>, label: &str) -> Vec<String> {
    let prefix = format!("dredgr-{label}-");
    let mut found: Vec<String> = names
        .filter(|n| {
            let rest =
                n.strip_prefix(&prefix).and_then(|r| r.strip_suffix(".tar.gz").or_else(|| r.strip_suffix(".zip")));
            rest.is_some_and(|system| SYSTEMS.contains(&system.strip_suffix(".debug").unwrap_or(system)))
        })
        .collect();
    found.sort();
    found
}

/// What makes the package right, read from the files themselves.
fn check(arch: Arch, shipped: &Path, debug: &Path, version_line: &str) -> Result<(Link, Vec<String>), String> {
    let mut lines = vec![format!("built for {}", arch.name())];
    let sections = output(Command::new("readelf").args(["-S", "-W"]).arg(shipped))?;
    let names = section_names(&sections);
    // `.debug_gdb_scripts` is loaded (Rust's request for its gdb printers, a few bytes), so
    // strip keeps it; it holds no debug information.
    if let Some(bad) = names
        .iter()
        .find(|n| (n.starts_with(".debug_") && *n != ".debug_gdb_scripts") || *n == ".symtab" || *n == ".strtab")
    {
        return Err(format!("the binary is not stripped: it has {bad}"));
    }
    if !names.iter().any(|n| n == ".gnu_debuglink") {
        return Err("the binary does not name its debug file (.gnu_debuglink)".into());
    }
    let link = output(Command::new("readelf").args(["--string-dump=.gnu_debuglink"]).arg(shipped))?;
    if !link.contains("dredgr.debug") {
        return Err(format!("the debug link names another file: {link}"));
    }
    let debug_names = section_names(&output(Command::new("readelf").args(["-S", "-W"]).arg(debug))?);
    for want in [".debug_line", ".debug_info"] {
        if !debug_names.iter().any(|n| n == want) {
            return Err(format!("the debug file has no {want}"));
        }
    }
    let id = build_id(&output(Command::new("readelf").arg("-n").arg(shipped))?).ok_or("the binary has no build id")?;
    let debug_id =
        build_id(&output(Command::new("readelf").arg("-n").arg(debug))?).ok_or("the debug file has no build id")?;
    if id != debug_id {
        return Err(format!("build ids differ: binary {id}, debug file {debug_id}"));
    }
    lines.push(format!("stripped; debug file linked, build id {id}"));

    let symbols = output(arch.tool("nm").arg(debug))?;
    let main = symbols.lines().find_map(|l| {
        let mut f = l.split_whitespace();
        let (addr, kind, name) = (f.next()?, f.next()?, f.next()?);
        (kind.eq_ignore_ascii_case("t") && name.contains("6dredgr4main")).then(|| addr.to_string())
    });
    let main = main.ok_or("no dredgr::main in the debug file's symbols")?;
    let place = output(arch.tool("addr2line").arg("-e").arg(debug).arg(format!("0x{main}")))?;
    if !place.contains("dredgr-server/src/main.rs:") {
        return Err(format!("dredgr::main at 0x{main} reads back as {place:?}, not main.rs"));
    }
    lines.push(format!("line tables: dredgr::main at 0x{main} is {}", place.rsplit('/').next().unwrap_or(&place)));

    let headers = output(Command::new("readelf").args(["-l", "-W"]).arg(shipped))?;
    let dynamic = output(Command::new("readelf").args(["-d", "-W"]).arg(shipped))?;
    let needed = needed(&dynamic);
    let bytes = std::fs::read(shipped).map_err(|e| format!("{}: {e}", shipped.display()))?;
    let link = link_kind(&headers, &needed, &bytes)?;
    match link {
        Link::Glibc => {
            if let Some(bad) = needed.iter().find(|n| !ALLOWED_NEEDED.contains(&n.as_str())) {
                return Err(format!("the binary needs {bad}, which is not the C library's own"));
            }
            let syms = output(Command::new("readelf").args(["--dyn-syms", "-W"]).arg(shipped))?;
            let newest = newest_glibc(&syms).ok_or("no glibc symbol versions found")?;
            if newest > GLIBC_FLOOR {
                return Err(format!(
                    "the binary needs GLIBC_{}.{}, newer than the floor {}.{}",
                    newest.0, newest.1, GLIBC_FLOOR.0, GLIBC_FLOOR.1
                ));
            }
            lines.push(format!("needs {} only; glibc {}.{} or later", needed.join(", "), newest.0, newest.1));
        }
        Link::Musl => lines.push("static, musl inside: no interpreter, no library needed".into()),
    }

    let said = output(launcher(shipped)?.arg("--version"))?;
    if said != version_line {
        return Err(format!("the stripped binary says {said:?}, the build {version_line:?}"));
    }
    let help = launcher(shipped)?.arg("--help").output().map_err(|e| e.to_string())?;
    if !help.status.success() || !String::from_utf8_lossy(&help.stdout).starts_with("usage: dredgr") {
        return Err("`dredgr --help` does not print the usage".into());
    }
    lines.push(format!("{said}; --help prints the usage"));
    Ok((link, lines))
}

/// The binary's kind from its program headers (`readelf -l`), the libraries it needs and its
/// bytes: an interpreter means linked against glibc at start; none and no library needed means
/// static, and then musl unless glibc's name-service loader is inside (its `libnss_` module
/// names): such a build loads the system's modules into itself.
fn link_kind(headers: &str, needed: &[String], bytes: &[u8]) -> Result<Link, String> {
    if headers.contains("Requesting program interpreter") {
        return Ok(Link::Glibc);
    }
    if !needed.is_empty() {
        return Err(format!("the binary needs {} but has no interpreter to load it", needed.join(", ")));
    }
    if bytes.windows(7).any(|w| w == b"libnss_") {
        return Err(
            "a static glibc build (it loads the system's name-service modules); build for <arch>-unknown-linux-musl"
                .into(),
        );
    }
    Ok(Link::Musl)
}

/// Inside the rig: the packaged binary started with no config file (variables only, as in a
/// container), asked, and stopped.
fn smoke(bin: &Path) -> bool {
    // On macOS (the release's runners) no namespace: a start with no indexer on loopback.
    if cfg!(target_os = "linux") {
        rig::ensure_contained();
    }
    let dir = rig::run_dir().join("package");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("data")).expect("package run dir");
    let key = "0123456789abcdef0123456789abcdef";
    let listen = format!("127.0.0.1:{}", rig::DREDGR_PORT);
    let log = dir.join("dredgr.log");
    let mut cmd = match launcher(bin) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("package smoke: {e}");
            return false;
        }
    };
    let mut child = match cmd
        .env("DREDGR_DATA_DIR", dir.join("data"))
        .env("DREDGR_API_KEY", key)
        .env("DREDGR_LISTEN", &listen)
        .stdout(std::fs::File::create(&log).expect("log"))
        .stderr(std::fs::File::create(dir.join("dredgr.err")).expect("err"))
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("package smoke: cannot start {}: {e}", bin.display());
            return false;
        }
    };
    let base = format!("http://{listen}");
    let started = std::time::Instant::now();
    let mut up = false;
    while started.elapsed() < std::time::Duration::from_secs(20) {
        if crate::http::get(&format!("{base}/ping"), 1).is_ok_and(|r| r.status == 200) {
            up = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let mut problems = Vec::new();
    if !up {
        problems.push("no /ping answer in 20 s".to_string());
    } else {
        let without = crate::http::get(&format!("{base}/dredgr/v1/settings"), 5).map(|r| r.status);
        let with = crate::http::request("GET", &format!("{base}/dredgr/v1/settings"), &[("X-Api-Key", key)], None, 5)
            .map(|r| r.status);
        if without != Ok(401) {
            problems.push(format!("/dredgr/v1/settings without the key: {without:?}, not 401"));
        }
        if with != Ok(200) {
            problems.push(format!("/dredgr/v1/settings with the key: {with:?}, not 200"));
        }
    }
    // SAFETY: a plain signal to our own child.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let mut code = None;
    while started.elapsed() < std::time::Duration::from_secs(40) {
        if let Ok(Some(s)) = child.try_wait() {
            code = Some(s);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    if code.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    if !code.is_some_and(|s| s.success()) {
        problems.push(format!("SIGTERM: exit {code:?}, not 0"));
    }
    let text = std::fs::read_to_string(&log).unwrap_or_default();
    let version = launcher(bin)
        .and_then(|mut c| c.arg("--version").output().map_err(|e| e.to_string()))
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    if !text.contains(&format!("{version}: listening on {listen}")) {
        problems.push(format!("the log does not say \"{version}: listening on {listen}\""));
    }
    if !text.contains("stopping on signal") {
        problems.push("the log does not say it stopped on the signal".into());
    }
    for p in &problems {
        eprintln!("package smoke: {p} (log: {})", log.display());
    }
    problems.is_empty()
}

/// `dredgr 0.0.0 (4c196789)` gives `0.0.0-4c196789`; a build without a commit `0.0.0`.
fn label(version_line: &str) -> Option<String> {
    let rest = version_line.trim().strip_prefix("dredgr ")?;
    let (version, commit) = match rest.split_once(' ') {
        Some((v, c)) => (v, Some(c.strip_prefix('(')?.strip_suffix(')')?)),
        None => (rest, None),
    };
    let fine = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'));
    if !fine(version) || commit.is_some_and(|c| !fine(c)) {
        return None;
    }
    Some(commit.map_or_else(|| version.to_string(), |c| format!("{version}-{c}")))
}

/// Section names from `readelf -S -W`: the word after `[ n]`, but the header and the null
/// section 0.
fn section_names(readelf: &str) -> Vec<String> {
    readelf
        .lines()
        .filter_map(|l| {
            let (index, rest) = l.trim_start().strip_prefix('[')?.split_once(']')?;
            let index: u32 = index.trim().parse().ok()?;
            (index > 0).then(|| rest.split_whitespace().next().map(str::to_string))?
        })
        .collect()
}

/// `Build ID: <hex>` from `readelf -n`.
fn build_id(readelf: &str) -> Option<String> {
    readelf.lines().find_map(|l| l.trim().strip_prefix("Build ID: ").map(|s| s.trim().to_string()))
}

/// The `(NEEDED)` libraries from `readelf -d`.
fn needed(readelf: &str) -> Vec<String> {
    readelf
        .lines()
        .filter(|l| l.contains("(NEEDED)"))
        .filter_map(|l| Some(l.split_once("[")?.1.split_once(']')?.0.to_string()))
        .collect()
}

/// The newest `GLIBC_x.y` among the symbol versions named in `readelf --dyn-syms`.
fn newest_glibc(readelf: &str) -> Option<(u32, u32)> {
    readelf
        .split("GLIBC_")
        .skip(1)
        .filter_map(|rest| {
            let v: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
            let mut parts = v.split('.');
            Some((parts.next()?.parse().ok()?, parts.next().and_then(|m| m.parse().ok()).unwrap_or(0)))
        })
        .max()
}

fn mkdir(p: &Path) -> Result<(), String> {
    std::fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))
}

fn run_tool(cmd: &mut Command) -> Result<(), String> {
    let out = cmd.output().map_err(|e| format!("{:?}: {e}", cmd.get_program()))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("{:?} failed: {}", cmd.get_program(), String::from_utf8_lossy(&out.stderr).trim()))
    }
}

fn output(cmd: &mut Command) -> Result<String, String> {
    let out = cmd.output().map_err(|e| format!("{:?}: {e}", cmd.get_program()))?;
    if !out.status.success() {
        return Err(format!("{:?} failed: {}", cmd.get_program(), String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// A reproducible archive of `name` under `dir`: GNU tar (`gtar` from Homebrew on macOS, whose
/// own tar has no `--sort`), sorted, owner 0, the commit's time; gzip without the file's name or
/// time.
fn tar(dir: &Path, name: &str, mtime: &str, to: &Path) -> Result<(), String> {
    let tarball = to.with_extension("");
    run_tool(
        Command::new(if cfg!(target_os = "macos") { "gtar" } else { "tar" })
            .args([
                "--sort=name",
                "--owner=0",
                "--group=0",
                "--numeric-owner",
                "--mode=u+rwX,go+rX,go-w",
                "--format=gnu",
            ])
            .arg(format!("--mtime=@{mtime}"))
            .arg("-C")
            .arg(dir)
            .arg("-cf")
            .arg(&tarball)
            .arg(name),
    )?;
    run_tool(Command::new("gzip").args(["-9", "-n", "-f"]).arg(&tarball))?;
    if !to.is_file() {
        return Err(format!("gzip did not write {}", to.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The package carries every file of `docs/user/` and only those, and their links between
    /// each other land (a link to the repository's other files would be dead in the package).
    #[test]
    fn the_user_docs_are_the_folder() {
        let folder = rig::root().join("docs/user");
        let mut found: Vec<String> = std::fs::read_dir(&folder)
            .expect("docs/user")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        found.sort();
        let mut listed: Vec<String> = USER_DOCS.iter().map(|d| d.to_string()).collect();
        listed.sort();
        assert_eq!(found, listed, "docs/user and USER_DOCS differ");
        for doc in USER_DOCS {
            let text = std::fs::read_to_string(folder.join(doc)).expect("doc");
            let mut rest = text.as_str();
            while let Some(i) = rest.find("](") {
                let tail = &rest[i + 2..];
                let end = tail.find(')').expect("a link ends");
                let target = &tail[..end];
                rest = &tail[end..];
                if target.starts_with('#') || target.starts_with("http") {
                    continue;
                }
                let file = target.split('#').next().unwrap_or(target);
                assert!(USER_DOCS.contains(&file), "{doc} links to {target}, which the package does not carry");
            }
        }
    }

    #[test]
    fn the_label_comes_from_the_version_line() {
        assert_eq!(label("dredgr 0.0.0 (4c196789)\n").as_deref(), Some("0.0.0-4c196789"));
        assert_eq!(label("dredgr 1.0.0").as_deref(), Some("1.0.0"));
        for bad in ["", "dredgr", "dredgr 1.0 (x y)", "dredgr 1.0 (../x)", "prowlarr 1.0", "dredgr 1.0 4c19"] {
            assert_eq!(label(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn readelf_is_read() {
        let sections = "There are 3 section headers:\n\nSection Headers:\n  [Nr] Name              Type\n  [ 0]                   NULL\n  [ 1] .text             PROGBITS\n  [27] .gnu_debuglink    PROGBITS\n";
        assert_eq!(section_names(sections), [".text", ".gnu_debuglink"]);
        let notes = "Displaying notes found in: .note.gnu.build-id\n  Owner                Data size \tDescription\n  GNU                  0x00000014\tNT_GNU_BUILD_ID (unique build ID bitstring)\n    Build ID: d3f01531467d8e9cb46fe8046b1eacada785a08d\n";
        assert_eq!(build_id(notes).as_deref(), Some("d3f01531467d8e9cb46fe8046b1eacada785a08d"));
        let dynamic = " 0x0000000000000001 (NEEDED)             Shared library: [libgcc_s.so.1]\n 0x0000000000000001 (NEEDED)             Shared library: [libc.so.6]\n 0x000000000000000c (INIT)               0x5000\n";
        assert_eq!(needed(dynamic), ["libgcc_s.so.1", "libc.so.6"]);
        let syms = "     1: 0000000000000000     0 FUNC    GLOBAL DEFAULT  UND memcpy@GLIBC_2.14 (2)\n     2: 0000000000000000     0 FUNC    GLOBAL DEFAULT  UND __libc_start_main@GLIBC_2.34 (3)\n     3: 0000000000000000     0 FUNC    GLOBAL DEFAULT  UND free@GLIBC_2.2.5 (4)\n";
        assert_eq!(newest_glibc(syms), Some((2, 34)));
        assert!(
            newest_glibc("     4: 0 FUNC GLOBAL DEFAULT UND __isoc23_strtol@GLIBC_2.38 (5)\n")
                .is_some_and(|v| v > GLIBC_FLOOR),
            "a newer symbol is refused"
        );
        assert_eq!(newest_glibc("no versions"), None);
    }

    /// The package's kind from the binary: the interpreter, the libraries, glibc's NSS inside.
    #[test]
    fn the_link_is_read_from_the_binary() {
        let dynamic = "Elf file type is DYN (Position-Independent Executable file)\n  INTERP         0x000318 0x0000000000000318\n      [Requesting program interpreter: /lib64/ld-linux-x86-64.so.2]\n";
        let fixed = "Elf file type is DYN (Position-Independent Executable file)\n  LOAD           0x000000 0x0000000000000000\n";
        let libc = vec!["libc.so.6".to_string()];
        assert_eq!(link_kind(dynamic, &libc, b"..."), Ok(Link::Glibc));
        assert_eq!(link_kind(fixed, &[], b"\0musl's own resolver\0"), Ok(Link::Musl));
        assert!(
            link_kind(fixed, &[], b"\0libnss_files.so.2\0").is_err_and(|e| e.contains("static glibc")),
            "static glibc refused"
        );
        assert!(link_kind(fixed, &libc, b"").is_err(), "libraries without an interpreter refused");
        assert_eq!(
            (triple(Arch::X86_64, Link::Glibc), triple(Arch::X86_64, Link::Musl)),
            ("x86_64-linux-gnu".to_string(), "x86_64-linux-musl".to_string())
        );
        assert_eq!(
            (triple(Arch::Aarch64, Link::Glibc), triple(Arch::Aarch64, Link::Musl)),
            ("aarch64-linux-gnu".to_string(), "aarch64-linux-musl".to_string())
        );
        assert_eq!(
            (triple(Arch::Armv7, Link::Glibc), triple(Arch::Armv7, Link::Musl)),
            ("armv7-linux-gnueabihf".to_string(), "armv7-linux-musleabihf".to_string())
        );
    }

    /// One `SHA256SUMS` for every system's package of a release, none of another commit's.
    #[test]
    fn the_sums_list_every_system_of_the_release() {
        let names = [
            "dredgr-0.1.0-4c196789-x86_64-linux-gnu.tar.gz",
            "dredgr-0.1.0-4c196789-x86_64-linux-gnu.debug.tar.gz",
            "dredgr-0.1.0-4c196789-aarch64-linux-gnu.tar.gz",
            "dredgr-0.1.0-4c196789-aarch64-linux-gnu.debug.tar.gz",
            "dredgr-0.1.0-4c196789-armv7-linux-musleabihf.tar.gz",
            "dredgr-0.1.0-4c196789-x86_64-windows.zip",
            "dredgr-0.1.0-4c196789-x86_64-windows.debug.zip",
            "dredgr-0.1.0-4c196789-arm64-macos.tar.gz",
            "dredgr-0.1.0-4c196789-arm64-macos.debug.tar.gz",
            "dredgr-0.1.0-4c196789-aarch64-macos.tar.gz",
            "dredgr-0.1.0-0badc0de-x86_64-linux-gnu.tar.gz",
            "dredgr-0.1.0-0badc0de-x86_64-windows.zip",
            "dredgr-0.1.0-4c196789-x86_64-linux-gnu.tar",
            "SHA256SUMS",
        ];
        let got = of_release(names.iter().map(|n| n.to_string()), "0.1.0-4c196789");
        assert_eq!(
            got,
            [
                "dredgr-0.1.0-4c196789-aarch64-linux-gnu.debug.tar.gz",
                "dredgr-0.1.0-4c196789-aarch64-linux-gnu.tar.gz",
                "dredgr-0.1.0-4c196789-arm64-macos.debug.tar.gz",
                "dredgr-0.1.0-4c196789-arm64-macos.tar.gz",
                "dredgr-0.1.0-4c196789-armv7-linux-musleabihf.tar.gz",
                "dredgr-0.1.0-4c196789-x86_64-linux-gnu.debug.tar.gz",
                "dredgr-0.1.0-4c196789-x86_64-linux-gnu.tar.gz",
                "dredgr-0.1.0-4c196789-x86_64-windows.debug.zip",
                "dredgr-0.1.0-4c196789-x86_64-windows.zip",
            ]
        );
        assert_eq!(
            of_release(names.iter().map(|n| n.to_string()), "0.1.0"),
            Vec::<String>::new(),
            "a build without a commit is labelled by its version alone"
        );
    }

    /// The processor from `readelf -h -A`: the three dredgr is built for, anything else refused;
    /// 32-bit ARM only as ARMv7-A with hard-float calls (as `readelf` 2.45 prints an armv7 build).
    #[test]
    fn the_processor_is_read_from_the_elf_header() {
        let header = |m: &str| {
            format!(
                "ELF Header:\n  Class:                             ELF64\n  Type:                              DYN (Position-Independent Executable file)\n  Machine:                           {m}\n  Version:                           0x1\n"
            )
        };
        assert_eq!(Arch::read(&header("Advanced Micro Devices X86-64")), Ok(Arch::X86_64));
        assert_eq!(Arch::read(&header("AArch64")), Ok(Arch::Aarch64));
        let arm = |flags: &str, cpu: &str| {
            format!(
                "{}  Flags:                             {flags}\nAttribute Section: aeabi\nFile Attributes\n  Tag_CPU_name: \"7-A\"\n  Tag_CPU_arch: {cpu}\n  Tag_CPU_arch_profile: Application\n  Tag_ABI_VFP_args: VFP registers\n",
                header("ARM")
            )
        };
        assert_eq!(Arch::read(&arm("0x5000400, Version5 EABI, hard-float ABI", "v7")), Ok(Arch::Armv7));
        assert!(
            Arch::read(&arm("0x5000200, Version5 EABI, soft-float ABI", "v7")).is_err_and(|e| e.contains("armel")),
            "soft-float refused"
        );
        assert!(
            Arch::read(&arm("0x5000400, Version5 EABI, hard-float ABI", "v6KZ")).is_err_and(|e| e.contains("v6KZ")),
            "ARMv6 refused"
        );
        assert!(Arch::read(&header("ARM")).is_err(), "32-bit ARM without its flags refused");
        assert!(Arch::read(&header("RISC-V")).is_err_and(|e| e.contains("RISC-V")));
        assert!(Arch::read("not an ELF header").is_err());
        assert_eq!(Arch::X86_64.foreign(), std::env::consts::ARCH != "x86_64");
        assert_eq!((Arch::Armv7.rust(), Arch::Armv7.gnu()), ("arm", "arm-linux-gnueabihf"));
    }
}
