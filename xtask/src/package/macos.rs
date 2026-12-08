//! `cargo xt package aarch64-apple-darwin` or `x86_64-apple-darwin`: the macOS package, made
//! on a Mac only: the binary needs Apple's SDK to link (its Security and
//! CoreFoundation frameworks, through `rustls-native-certs`), whose licence allows it on Apple
//! hardware only, and its line tables need Apple's `dsymutil`. The release's `macos` jobs run it
//! on GitHub's macOS runners, one per processor; a Linux host checks the code only.
//!
//! The plain release build (its object files kept, `split-debuginfo=unpacked`, for `dsymutil`),
//! into `target/package/`:
//!
//! - `dredgr-<version>-<commit>-arm64-macos.tar.gz` (or `x86_64-macos`; `uname -m`'s names):
//!   `dredgr-<version>-<commit>/` with `dredgr`, `dredgr.plist` (the launchd job install.md
//!   describes, from `packaging/macos/`), `LICENSE`, `NOTICE` and the users' guides in `docs/`;
//! - `...-arm64-macos.debug.tar.gz`: `dredgr.dSYM`, the line tables, sharing the binary's UUID;
//! - the release's `SHA256SUMS`, as for the other systems.
//!
//! Checked before it is written: one processor, the expected one; stripped; ad-hoc signed again
//! after the strip (an arm64 Mac refuses to run an unsigned or broken signature) and the
//! signature verified; the dSYM's UUID the binary's and `main` read back to `main.rs` through it;
//! only the system's own libraries (`/usr/lib/`, `/System/Library/`: a Homebrew library would be
//! missing on the user's Mac); the oldest macOS it starts on Rust's floor for the target;
//! `--version` and `--help`; then started on the runner's loopback ([`super::smoke`]: no
//! namespaces on macOS; it starts with no indexer and reaches nothing). The archives are
//! reproducible from the same binary as the Linux ones (GNU tar, `gtar` from Homebrew).

use std::path::Path;
use std::process::Command;

use super::{USER_DOCS, label, mkdir, output, run_tool};

/// The Rust targets `cargo xt package` builds for macOS.
pub const TARGETS: [&str; 2] = ["aarch64-apple-darwin", "x86_64-apple-darwin"];

/// The packages' platform names, as `uname -m` names the processors on a Mac.
pub const SYSTEMS: [&str; 2] = ["arm64-macos", "x86_64-macos"];

/// The signature's identifier, also the launchd job's label (`packaging/macos/dredgr.plist`).
pub const LABEL: &str = "io.github.opusnano.dredgr";

/// A 64-bit Mach-O file (`MH_MAGIC_64`, little-endian on both processors).
pub fn is_macho(bin: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 4];
    std::fs::File::open(bin).and_then(|mut f| f.read_exact(&mut head)).is_ok_and(|()| head == [0xcf, 0xfa, 0xed, 0xfe])
}

/// `arm64` or `x86_64` (`lipo`'s and `uname -m`'s name) to the package's system and Rust's target.
fn of_arch(arch: &str) -> Option<(&'static str, &'static str)> {
    match arch {
        "arm64" => Some((SYSTEMS[0], TARGETS[0])),
        "x86_64" => Some((SYSTEMS[1], TARGETS[1])),
        _ => None,
    }
}

pub fn package(root: &Path, bin: &Path) -> Result<Vec<String>, String> {
    if !cfg!(target_os = "macos") {
        return Err(
            "a macOS package is made on a Mac (Apple's linker, dsymutil, codesign): the release's macos jobs".into()
        );
    }
    let archs = output(Command::new("lipo").arg("-archs").arg(bin))?;
    let (system, target) = of_arch(archs.trim())
        .ok_or_else(|| format!("{} is built for {archs:?}, not one of arm64 and x86_64", bin.display()))?;
    let version_line = output(Command::new(bin).arg("--version"))?;
    let label = label(&version_line).ok_or_else(|| format!("{} --version said {version_line:?}", bin.display()))?;
    let out = root.join("target/package");
    let work = out.join("work");
    let _ = std::fs::remove_dir_all(&work);
    let top = format!("dredgr-{label}");
    let dir = work.join(&top);
    let debug_dir = work.join("debug");
    mkdir(&dir)?;
    mkdir(&debug_dir)?;

    // The dSYM from the binary as built (its debug map names the object files), then the binary
    // stripped and signed again: the strip breaks the linker's ad-hoc signature.
    let shipped = dir.join("dredgr");
    let dsym = debug_dir.join("dredgr.dSYM");
    run_tool(Command::new("dsymutil").arg(bin).arg("-o").arg(&dsym))?;
    run_tool(Command::new("strip").arg("-o").arg(&shipped).arg(bin))?;
    run_tool(Command::new("codesign").args(["--force", "--sign", "-", "--identifier", LABEL]).arg(&shipped))?;
    std::fs::copy(root.join("packaging/macos/dredgr.plist"), dir.join("dredgr.plist"))
        .map_err(|e| format!("dredgr.plist: {e}"))?;
    std::fs::copy(root.join("LICENSE"), dir.join("LICENSE")).map_err(|e| format!("LICENSE: {e}"))?;
    std::fs::copy(root.join("NOTICE"), dir.join("NOTICE")).map_err(|e| format!("NOTICE: {e}"))?;
    mkdir(&dir.join("docs"))?;
    for doc in USER_DOCS {
        std::fs::copy(root.join("docs/user").join(doc), dir.join("docs").join(doc))
            .map_err(|e| format!("docs/user/{doc}: {e}"))?;
    }

    let mut lines = check(&shipped, &dsym, archs.trim(), target, &version_line)?;
    if !super::smoke(&shipped) {
        return Err("the packaged binary's start failed (above)".into());
    }
    lines.push("started on loopback: /ping, the API key asked, the version logged, stopped on SIGTERM".into());

    let mtime = output(Command::new("git").args(["log", "-1", "--format=%ct"]).current_dir(root))?;
    let name = format!("dredgr-{label}-{system}");
    let main_archive = format!("{name}.tar.gz");
    let debug_archive = format!("{name}.debug.tar.gz");
    for f in [&main_archive, &debug_archive] {
        let _ = std::fs::remove_file(out.join(f));
    }
    super::tar(&work, &top, &mtime, &out.join(&main_archive))?;
    super::tar(&debug_dir, "dredgr.dSYM", &mtime, &out.join(&debug_archive))?;
    super::sums(&out, &label)?;
    for f in [&main_archive, &debug_archive] {
        let len = std::fs::metadata(out.join(f)).map_or(0, |m| m.len());
        lines.push(format!("{}: {} bytes", out.join(f).display(), len));
    }
    lines.push(format!("binary {} bytes", std::fs::metadata(&shipped).map_or(0, |m| m.len())));
    let _ = std::fs::remove_dir_all(&work);
    Ok(lines)
}

/// What makes the macOS package right, read from the files by Apple's tools.
fn check(shipped: &Path, dsym: &Path, arch: &str, target: &str, version_line: &str) -> Result<Vec<String>, String> {
    let mut lines = vec![format!("built for {arch} only")];
    run_tool(Command::new("codesign").args(["--verify", "--strict"]).arg(shipped))
        .map_err(|e| format!("the signature does not verify: {e}"))?;
    lines.push(format!("ad-hoc signed as {LABEL}, verified"));

    let dwarf = dsym.join("Contents/Resources/DWARF/dredgr");
    if output(Command::new("nm").arg(shipped))?.contains("6dredgr4main") {
        return Err("the binary is not stripped: dredgr::main is in its symbols".into());
    }
    let id = uuid(&output(Command::new("dwarfdump").arg("--uuid").arg(shipped))?).ok_or("the binary has no UUID")?;
    let debug_id = uuid(&output(Command::new("dwarfdump").arg("--uuid").arg(&dwarf))?).ok_or("the dSYM has no UUID")?;
    if id != debug_id {
        return Err(format!("UUIDs differ: binary {id}, dSYM {debug_id}"));
    }
    let main = output(Command::new("nm").arg(&dwarf))?
        .lines()
        .find_map(|l| {
            let mut f = l.split_whitespace();
            let (addr, kind, name) = (f.next()?, f.next()?, f.next()?);
            (kind.eq_ignore_ascii_case("t") && name.contains("6dredgr4main")).then(|| addr.to_string())
        })
        .ok_or("no dredgr::main in the dSYM's symbols")?;
    let place = output(Command::new("atos").arg("-o").arg(&dwarf).args(["-arch", arch]).arg(format!("0x{main}")))?;
    if !place.contains("(main.rs:") {
        return Err(format!(
            "dredgr::main at 0x{main} reads back as {place:?}, not main.rs (the object files gone before dsymutil?)"
        ));
    }
    lines.push(format!("stripped; dSYM UUID {id}; dredgr::main at 0x{main} is {place}"));

    let libs = libraries(&output(Command::new("otool").arg("-L").arg(shipped))?);
    if let Some(bad) = libs.iter().find(|l| !system_library(l)) {
        return Err(format!("the binary needs {bad}, which is not the system's own"));
    }
    let floor = output(Command::new("rustc").args(["--print", "deployment-target", "--target", target]))?;
    let floor = floor.trim().strip_prefix("MACOSX_DEPLOYMENT_TARGET=").unwrap_or(&floor).to_string();
    let minos = min_os(&output(Command::new("otool").arg("-l").arg(shipped))?)
        .ok_or("no LC_BUILD_VERSION or LC_VERSION_MIN_MACOSX")?;
    if minos != floor {
        return Err(format!(
            "the binary starts on macOS {minos} and newer, not on Rust's floor {floor} (MACOSX_DEPLOYMENT_TARGET set?)"
        ));
    }
    lines.push(format!("needs {} only; macOS {minos} or later", libs.join(", ")));

    let said = output(Command::new(shipped).arg("--version"))?;
    if said != version_line {
        return Err(format!("the stripped binary says {said:?}, the build {version_line:?}"));
    }
    let help = Command::new(shipped).arg("--help").output().map_err(|e| e.to_string())?;
    if !help.status.success() || !String::from_utf8_lossy(&help.stdout).starts_with("usage: dredgr") {
        return Err("`dredgr --help` does not print the usage".into());
    }
    lines.push(format!("{said}; --help prints the usage"));
    Ok(lines)
}

/// The first UUID `dwarfdump --uuid` prints (`UUID: <uuid> (arm64) <path>`).
fn uuid(dwarfdump: &str) -> Option<String> {
    dwarfdump.lines().find_map(|l| l.trim().strip_prefix("UUID: ")?.split_whitespace().next().map(str::to_string))
}

/// The libraries `otool -L` lists (the first line names the file itself).
fn libraries(otool: &str) -> Vec<String> {
    otool
        .lines()
        .skip(1)
        .filter_map(|l| l.split(" (compatibility").next())
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

/// Part of macOS itself: `/usr/lib/` (libSystem, libiconv) and Apple's frameworks; never a
/// Homebrew prefix (`/opt/homebrew`, `/usr/local`) or one found at run time (`@rpath`).
fn system_library(path: &str) -> bool {
    path.starts_with("/usr/lib/") || path.starts_with("/System/Library/")
}

/// The oldest macOS the binary starts on, from `otool -l`: `minos` of `LC_BUILD_VERSION`, or
/// `version` of the older `LC_VERSION_MIN_MACOSX`.
fn min_os(otool: &str) -> Option<String> {
    let mut lines = otool.lines().map(str::trim);
    while let Some(l) = lines.next() {
        let key = match l.strip_prefix("cmd ") {
            Some("LC_BUILD_VERSION") => "minos ",
            Some("LC_VERSION_MIN_MACOSX") => "version ",
            _ => continue,
        };
        for f in lines.by_ref() {
            if f.starts_with("cmd ") || f.starts_with("Load command") {
                break;
            }
            if let Some(v) = f.strip_prefix(key) {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As Xcode's tools print them.
    #[test]
    fn the_tools_are_read() {
        let d = "UUID: 1B2C3D4E-5F60-3A1B-9C2D-0E1F2A3B4C5D (arm64) target/package/work/dredgr-1.3.0-0e07f944/dredgr\n";
        assert_eq!(uuid(d).as_deref(), Some("1B2C3D4E-5F60-3A1B-9C2D-0E1F2A3B4C5D"));
        assert_eq!(uuid("dredgr: file format not recognized\n"), None);
        let l = "dredgr:\n\t/System/Library/Frameworks/Security.framework/Versions/A/Security (compatibility version 1.0.0, current version 61439.120.27)\n\
                 \t/System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation (compatibility version 150.0.0, current version 3423.0.0)\n\
                 \t/usr/lib/libiconv.2.dylib (compatibility version 7.0.0, current version 7.0.0)\n\
                 \t/usr/lib/libSystem.B.dylib (compatibility version 1.0.0, current version 1351.0.0)\n";
        let libs = libraries(l);
        assert_eq!(libs.len(), 4);
        assert_eq!(libs[2], "/usr/lib/libiconv.2.dylib");
        assert!(libs.iter().all(|l| system_library(l)));
        for bad in
            ["/opt/homebrew/opt/openssl@3/lib/libssl.3.dylib", "/usr/local/lib/libz.1.dylib", "@rpath/libfoo.dylib"]
        {
            assert!(!system_library(bad), "{bad}");
        }
        let b = "Load command 9\n      cmd LC_BUILD_VERSION\n  cmdsize 32\n platform 1\n    minos 11.0\n      sdk 15.2\n   ntools 1\n";
        assert_eq!(min_os(b).as_deref(), Some("11.0"));
        let v = "Load command 8\n      cmd LC_VERSION_MIN_MACOSX\n  cmdsize 16\n  version 10.12\n      sdk 15.2\n";
        assert_eq!(min_os(v).as_deref(), Some("10.12"));
        assert_eq!(
            min_os("Load command 1\n      cmd LC_UUID\n    uuid 1B2C\nLoad command 2\n      cmd LC_MAIN\n"),
            None
        );
        assert_eq!(of_arch("arm64"), Some(("arm64-macos", "aarch64-apple-darwin")));
        assert_eq!(of_arch("x86_64"), Some(("x86_64-macos", "x86_64-apple-darwin")));
        assert_eq!(of_arch("arm64 x86_64"), None);
    }
}
