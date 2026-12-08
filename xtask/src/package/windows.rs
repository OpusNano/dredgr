//! `cargo xt package x86_64-pc-windows-gnu`: the Windows package.
//!
//! The plain release build cross-built by Ubuntu's mingw-w64, into `target/package/`:
//!
//! - `dredgr-<version>-<commit>-x86_64-windows.zip`: `dredgr-<version>-<commit>/` with
//!   `dredgr.exe`, `service.ps1` (the service installed as install.md says, from
//!   `packaging/windows/`), `LICENSE`, `NOTICE` and the users' guides in `docs/`;
//! - `dredgr-<version>-<commit>-x86_64-windows.debug.zip`: `dredgr.debug` (PE has no compressed
//!   sections; the zip compresses it), the line tables the
//!   `.exe` names (`.gnu_debuglink`, its CRC); PE files carry no GNU build id;
//! - the release's `SHA256SUMS`, as for the other systems.
//!
//! Checked before it is written: a 64-bit console program, stripped, its debug file linked and
//! `main` read back to `main.rs` through it, importing only Windows' own DLLs ([`DLLS`]: a mingw
//! DLL such as `libwinpthread-1.dll` would be missing on the user's machine), `--version` and
//! `--help` under Wine; then started in the rig under Wine by `rig/wine.sh` (a console run on
//! `C:\` and on `Z:`, a search of the mock, a restore, Ctrl-C; the service through Wine's
//! `sc.exe`). The archives are reproducible from the same binary: names sorted, the commit's
//! time (UTC; also the PE header's time stamp), no extra attributes.

use std::path::Path;
use std::process::Command;

use super::{USER_DOCS, label, mkdir, output, run_tool};

/// The Rust target `cargo xt package` builds for Windows.
pub const TARGET: &str = "x86_64-pc-windows-gnu";

/// The package's platform name.
pub const SYSTEM: &str = "x86_64-windows";

/// The DLLs the program may import: Windows' own, present on every Windows 10 and later (as
/// the build imports them; compared without case).
const DLLS: [&str; 9] = [
    "advapi32.dll",
    "api-ms-win-core-synch-l1-2-0.dll",
    "bcrypt.dll",
    "bcryptprimitives.dll",
    "crypt32.dll",
    "kernel32.dll",
    "msvcrt.dll",
    "ntdll.dll",
    "ws2_32.dll",
];

/// A Windows program: the DOS header's `MZ`.
pub fn is_windows(bin: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 2];
    std::fs::File::open(bin).and_then(|mut f| f.read_exact(&mut head)).is_ok_and(|()| &head == b"MZ")
}

fn tool(name: &str) -> Command {
    Command::new(format!("x86_64-w64-mingw32-{name}"))
}

/// `wine64 <exe>` in the rig's Wine prefix (`.rig/wine`, made on first use). Wine makes the
/// prefix's own directory only: `.rig` first, which a fresh clone lacks.
fn wine(root: &Path, exe: &Path) -> Command {
    let _ = std::fs::create_dir_all(root.join(".rig"));
    let mut cmd = Command::new("wine64");
    cmd.arg(exe)
        .env("WINEPREFIX", root.join(".rig/wine"))
        .env("WINEDEBUG", "-all")
        .env("WINEDLLOVERRIDES", "mscoree,mshtml=")
        .env("WINEARCH", "win64");
    cmd
}

pub fn package(root: &Path, bin: &Path) -> Result<Vec<String>, String> {
    // Wine prints with CRLF.
    let version_line = output(wine(root, bin).arg("--version"))?.trim_end().to_string();
    let label = label(&version_line).ok_or_else(|| format!("{} --version said {version_line:?}", bin.display()))?;
    let out = root.join("target/package");
    let work = out.join("work");
    let _ = std::fs::remove_dir_all(&work);
    let top = format!("dredgr-{label}");
    let dir = work.join(&top);
    let debug_dir = work.join("debug");
    mkdir(&dir)?;
    mkdir(&debug_dir)?;

    let shipped = dir.join("dredgr.exe");
    let debug = debug_dir.join("dredgr.debug");
    // binutils writes the PE header's time stamp as the time it runs unless SOURCE_DATE_EPOCH
    // gives one: the commit's, so the same build packs to the same bytes.
    let mtime = output(Command::new("git").args(["log", "-1", "--format=%ct"]).current_dir(root))?;
    let pe = |name: &str| {
        let mut cmd = tool(name);
        cmd.env("SOURCE_DATE_EPOCH", &mtime);
        cmd
    };
    run_tool(pe("objcopy").arg("--only-keep-debug").arg(bin).arg(&debug))?;
    run_tool(pe("strip").args(["--strip-all", "-o"]).arg(&shipped).arg(bin))?;
    run_tool(pe("objcopy").arg("--add-gnu-debuglink=dredgr.debug").arg(&shipped).current_dir(&debug_dir))?;
    std::fs::copy(root.join("packaging/windows/service.ps1"), dir.join("service.ps1"))
        .map_err(|e| format!("service.ps1: {e}"))?;
    std::fs::copy(root.join("LICENSE"), dir.join("LICENSE")).map_err(|e| format!("LICENSE: {e}"))?;
    std::fs::copy(root.join("NOTICE"), dir.join("NOTICE")).map_err(|e| format!("NOTICE: {e}"))?;
    mkdir(&dir.join("docs"))?;
    for doc in USER_DOCS {
        std::fs::copy(root.join("docs/user").join(doc), dir.join("docs").join(doc))
            .map_err(|e| format!("docs/user/{doc}: {e}"))?;
    }

    let mut lines = check(root, &shipped, &debug, &version_line)?;
    if !root.join("target/release/dredgr-mock").is_file() {
        run_tool(
            Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
                .args(["build", "--release", "-q", "-p", "dredgr-mock"])
                .current_dir(root),
        )?;
    }
    if !Command::new(root.join("rig/ns.sh")).arg("up").status().is_ok_and(|s| s.success()) {
        return Err("could not bring the rig namespace up".into());
    }
    if !Command::new(root.join("rig/in.sh"))
        .arg(root.join("rig/wine.sh"))
        .arg(&shipped)
        .status()
        .is_ok_and(|s| s.success())
    {
        return Err("the packaged program's run under Wine failed (above)".into());
    }
    lines.push("started in the rig under Wine (rig/wine.sh): console on C:\\ and Z:, a search, a restore, Ctrl-C; the service through sc.exe".into());

    let name = format!("dredgr-{label}-{SYSTEM}");
    let main_archive = format!("{name}.zip");
    let debug_archive = format!("{name}.debug.zip");
    zip(&work, &top, &mtime, &out.join(&main_archive))?;
    zip(&debug_dir, "dredgr.debug", &mtime, &out.join(&debug_archive))?;
    super::sums(&out, &label)?;
    for f in [&main_archive, &debug_archive] {
        let len = std::fs::metadata(out.join(f)).map_or(0, |m| m.len());
        lines.push(format!("{}: {} bytes", out.join(f).display(), len));
    }
    lines.push(format!(
        "program {} bytes, debug file {} bytes",
        std::fs::metadata(&shipped).map_or(0, |m| m.len()),
        std::fs::metadata(&debug).map_or(0, |m| m.len())
    ));
    let _ = std::fs::remove_dir_all(&work);
    Ok(lines)
}

/// What makes the Windows package right, read from the files themselves.
fn check(root: &Path, shipped: &Path, debug: &Path, version_line: &str) -> Result<Vec<String>, String> {
    let headers = output(tool("objdump").arg("-p").arg(shipped))?;
    if !headers.contains("file format pei-x86-64") {
        return Err("not a 64-bit x86 Windows program".into());
    }
    if subsystem(&headers) != Some(3) {
        return Err(
            "not a console program (Subsystem 3, Windows CUI): the service and the console both need one".into()
        );
    }
    let dlls = dlls(&headers);
    if let Some(bad) = dlls.iter().find(|d| !DLLS.contains(&d.to_ascii_lowercase().as_str())) {
        return Err(format!("the program imports {bad}, which is not Windows' own"));
    }
    let mut lines = vec![format!("a 64-bit Windows console program; imports {} only", dlls.join(", "))];

    let names = sections(&output(tool("objdump").arg("-h").arg(shipped))?);
    if let Some(bad) = names.iter().find(|n| n.starts_with(".debug_")) {
        return Err(format!("the program is not stripped: it has {bad}"));
    }
    if !names.iter().any(|n| n == ".gnu_debuglink") {
        return Err("the program does not name its debug file (.gnu_debuglink)".into());
    }
    let link = output(tool("objdump").args(["-s", "-j", ".gnu_debuglink"]).arg(shipped))?;
    if !link.contains("dredgr.debug") {
        return Err(format!("the debug link names another file: {link}"));
    }
    let debug_names = sections(&output(tool("objdump").arg("-h").arg(debug))?);
    for want in [".debug_line", ".debug_info"] {
        if !debug_names.iter().any(|n| n == want) {
            return Err(format!("the debug file has no {want}"));
        }
    }
    let symbols = output(tool("nm").arg(debug))?;
    let main = symbols.lines().find_map(|l| {
        let mut f = l.split_whitespace();
        let (addr, kind, name) = (f.next()?, f.next()?, f.next()?);
        (kind.eq_ignore_ascii_case("t") && name.ends_with("6dredgr4main")).then(|| addr.to_string())
    });
    let main = main.ok_or("no dredgr::main in the debug file's symbols")?;
    let place = output(tool("addr2line").arg("-e").arg(debug).arg(format!("0x{main}")))?;
    if !place.contains("dredgr-server/src/main.rs:") {
        return Err(format!("dredgr::main at 0x{main} reads back as {place:?}, not main.rs"));
    }
    lines.push(format!(
        "stripped; debug file linked; dredgr::main at 0x{main} is {}",
        place.rsplit('/').next().unwrap_or(&place)
    ));

    let said = output(wine(root, shipped).arg("--version"))?;
    if said.trim_end() != version_line {
        return Err(format!("the stripped program says {said:?}, the build {version_line:?}"));
    }
    let help = wine(root, shipped).arg("--help").output().map_err(|e| e.to_string())?;
    if !help.status.success() || !String::from_utf8_lossy(&help.stdout).starts_with("usage: dredgr") {
        return Err("`dredgr.exe --help` does not print the usage".into());
    }
    lines.push(format!("{version_line} (under Wine); --help prints the usage"));
    Ok(lines)
}

/// The `Subsystem` of `objdump -p`'s optional header.
fn subsystem(objdump: &str) -> Option<u32> {
    let line = objdump.lines().find(|l| l.starts_with("Subsystem"))?;
    u32::from_str_radix(line.split_whitespace().nth(1)?, 16).ok()
}

/// The imported DLLs of `objdump -p`, each once, in their order.
fn dlls(objdump: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for name in objdump.lines().filter_map(|l| l.trim().strip_prefix("DLL Name: ")) {
        if !found.iter().any(|f| f.eq_ignore_ascii_case(name.trim())) {
            found.push(name.trim().to_string());
        }
    }
    found
}

/// Section names from `objdump -h`: the word after each entry's index.
fn sections(objdump: &str) -> Vec<String> {
    objdump
        .lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            f.next()?.parse::<u32>().ok()?;
            f.next().map(str::to_string)
        })
        .collect()
}

/// A reproducible zip of `name` under `dir`: files only (no folder entries), names sorted, each
/// file's time the commit's (as UTC: zip stores local time), no extra attributes.
fn zip(dir: &Path, name: &str, mtime: &str, to: &Path) -> Result<(), String> {
    let _ = std::fs::remove_file(to);
    let mut files = Vec::new();
    let mut stack = vec![dir.join(name)];
    while let Some(p) = stack.pop() {
        if p.is_dir() {
            for e in std::fs::read_dir(&p).map_err(|e| format!("{}: {e}", p.display()))? {
                stack.push(e.map_err(|e| e.to_string())?.path());
            }
        } else {
            files.push(p.strip_prefix(dir).map_err(|e| e.to_string())?.to_string_lossy().into_owned());
        }
    }
    files.sort();
    run_tool(Command::new("touch").env("TZ", "UTC").arg("-d").arg(format!("@{mtime}")).args(&files).current_dir(dir))?;
    run_tool(
        Command::new("zip").env("TZ", "UTC").args(["-q", "-X", "-9", "-D"]).arg(to).args(&files).current_dir(dir),
    )?;
    if !to.is_file() {
        return Err(format!("zip did not write {}", to.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As `objdump` 2.45 prints the release build.
    #[test]
    fn the_headers_are_read() {
        let p = "dredgr.exe:     file format pei-x86-64\n\nMajorSubsystemVersion\t5\nSubsystem\t\t00000003\t(Windows CUI)\n\
                 \tDLL Name: advapi32.dll\n\tDLL Name: kernel32.dll\n\tDLL Name: KERNEL32.dll\n\tDLL Name: msvcrt.dll\n";
        assert_eq!(subsystem(p), Some(3));
        assert_eq!(subsystem(&p.replace("00000003\t(Windows CUI)", "00000002\t(Windows GUI)")), Some(2));
        assert_eq!(dlls(p), ["advapi32.dll", "kernel32.dll", "msvcrt.dll"]);
        assert!(dlls("\tDLL Name: libwinpthread-1.dll\n").iter().all(|d| !DLLS.contains(&d.as_str())));
        let h = "dredgr.exe:     file format pei-x86-64\n\nSections:\nIdx Name          Size      VMA               LMA               File off  Algn\n  0 .text         00a5f0f8  0000000140001000  0000000140001000  00000600  2**4\n                  CONTENTS, ALLOC, LOAD, READONLY, CODE\n 13 .gnu_debuglink 00000014  0000000141000000  0000000141000000  00c47e00  2**2\n";
        assert_eq!(sections(h), [".text", ".gnu_debuglink"]);
    }
}
