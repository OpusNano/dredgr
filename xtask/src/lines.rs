//! `cargo xtask lines [html|json] [top]`: the code lines one search runs (D-095). Builds the
//! `floor` example, runs it on the bench page of that kind (`LINES_PAGES=train`: the UNIT3D one)
//! with `FLOOR_PROFILE=<kind>-step` (one search after a warm-up, between two SIGUSR1s),
//! single-steps that search with `ptrace` and
//! records every instruction's address. Prints the distinct 64-byte code lines and 4 KiB pages it
//! ran, by function. A cold search fetches each of those lines from memory (and about as many
//! again by prefetch and wrong-path fetch, D-095), so this is the list to shorten for less code
//! on the search path. JSON takes about a minute, HTML about five (each step traps to the host).
//! Nothing leaves the machine; the floor example reads its pages from memory.
//!
//! `cargo xtask lines [html|json] rodata [top]`: the program's read-only data one search reads
//! instead (D-096: `.rodata`, `.data.rel.ro`, the GOT; about 160 cycles a line when cold, D-095),
//! by the function that reads it. The floor example traces every read itself
//! (`FLOOR_PROFILE=<kind>-rodata`, `examples/rotrace`); a few seconds.

use std::collections::HashMap;
use std::os::unix::process::CommandExt;

use crate::rig;

/// The floor example's pages to step: `bench` unless `LINES_PAGES=train` (the UNIT3D pages).
fn pages() -> &'static str {
    if std::env::var("LINES_PAGES").as_deref() == Ok("train") { "train" } else { "bench" }
}

pub fn run(args: &[String]) -> bool {
    let kind = args.first().map_or("json", String::as_str);
    if !matches!(kind, "html" | "json") {
        eprintln!("usage: cargo xtask lines [html|json] [top, default 40]");
        return false;
    }
    let rodata = args.get(1).is_some_and(|a| a == "rodata");
    let top: usize = args.get(if rodata { 2 } else { 1 }).and_then(|t| t.parse().ok()).unwrap_or(40);
    let root = rig::root();
    // `LINES_BIN=<saved floor build>`: that build as it is (an older commit's, to compare), else
    // the tree's, built first.
    let exe = match std::env::var("LINES_BIN") {
        Ok(bin) => std::path::PathBuf::from(bin),
        Err(_) => {
            let built = std::process::Command::new("cargo")
                .args(["build", "--release", "-p", "dredgr-server", "--example", "floor"])
                .current_dir(&root)
                .status()
                .is_ok_and(|s| s.success());
            if !built {
                return false;
            }
            root.join("target/release/examples/floor")
        }
    };
    if rodata {
        return read_only(&exe, kind, top);
    }
    let mut cmd = std::process::Command::new(&exe);
    cmd.arg("10").env("FLOOR_PAGES", pages()).env("FLOOR_PROFILE", format!("{kind}-step"));
    // SAFETY: only `ptrace(PTRACE_TRACEME)` runs between fork and exec, which is async-signal-safe.
    unsafe {
        cmd.pre_exec(|| {
            if libc::ptrace(libc::PTRACE_TRACEME, 0, 0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{}: {e}", exe.display());
            return false;
        }
    };
    let pid = child.id() as libc::pid_t;
    let wait = || {
        let mut st = 0;
        // SAFETY: waiting for our own traced child.
        unsafe { libc::waitpid(pid, &mut st, 0) };
        st
    };
    let stopped_by = |st: i32| libc::WIFSTOPPED(st).then(|| libc::WSTOPSIG(st));
    // SAFETY (all ptrace calls below): requests on our own child, stopped at each call.
    let cont = |sig: i32| unsafe { libc::ptrace(libc::PTRACE_CONT, pid, 0, sig) };
    wait(); // the stop at exec
    cont(0);
    // Run to the first marker, passing on any other signal.
    loop {
        match stopped_by(wait()) {
            Some(libc::SIGUSR1) => break,
            Some(sig) => {
                cont(if sig == libc::SIGTRAP { 0 } else { sig });
            }
            None => {
                eprintln!("the floor example ended before its marker");
                return false;
            }
        }
    }
    let maps = std::fs::read_to_string(format!("/proc/{pid}/maps")).unwrap_or_default();
    eprintln!("[lines] stepping one {kind} search...");
    let rip_at = std::mem::offset_of!(libc::user_regs_struct, rip);
    // Line -> (times run, first step).
    let mut lines: HashMap<u64, (u64, u64)> = HashMap::new();
    // Every distinct instruction address and how often it ran, for `LINES_SOURCE`.
    let mut ips: HashMap<u64, u64> = HashMap::new();
    let mut steps = 0u64;
    loop {
        unsafe { libc::ptrace(libc::PTRACE_SINGLESTEP, pid, 0, 0) };
        match stopped_by(wait()) {
            Some(libc::SIGUSR1) | None => break,
            Some(_) => {}
        }
        let rip = unsafe { libc::ptrace(libc::PTRACE_PEEKUSER, pid, rip_at, 0) } as u64;
        lines.entry(rip >> 6).or_insert((0, steps)).0 += 1;
        *ips.entry(rip).or_insert(0) += 1;
        steps += 1;
    }
    // SAFETY: ending our own child.
    unsafe { libc::kill(pid, libc::SIGKILL) };
    wait();

    let regions: Vec<(u64, u64, u64, &str)> = maps
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let (lo, hi) = f.first()?.split_once('-')?;
            Some((u64::from_str_radix(lo, 16).ok()?, u64::from_str_radix(hi, 16).ok()?, u64::from_str_radix(f.get(2)?, 16).ok()?, f.get(5).copied().unwrap_or("")))
        })
        .collect();
    let exe_path = std::fs::canonicalize(&exe).unwrap_or(exe.clone());
    let exe_str = exe_path.to_string_lossy();
    let base = regions.iter().filter(|r| r.3 == exe_str).map(|r| r.0 - r.2).min().unwrap_or(0);
    let nm = std::process::Command::new("nm").args(["-n", "-C", "--defined-only"]).arg(&exe).output().expect("nm");
    let syms: Vec<(u64, String)> = String::from_utf8_lossy(&nm.stdout)
        .lines()
        .filter_map(|l| {
            let mut p = l.splitn(3, ' ');
            let (a, t, n) = (p.next()?, p.next()?, p.next()?);
            matches!(t, "t" | "T" | "w" | "W").then(|| Some((u64::from_str_radix(a, 16).ok()?, n.to_string())))?
        })
        .collect();
    let owner = |line: u64| -> String {
        let ip = line << 6;
        match regions.iter().find(|r| r.0 <= ip && ip < r.1) {
            Some(r) if r.3 == exe_str => {
                let i = syms.partition_point(|s| s.0 <= ip - base);
                if i == 0 { "?".into() } else { syms[i - 1].1.clone() }
            }
            Some(r) => r.3.rsplit('/').next().unwrap_or("?").to_string(),
            None => "?".into(),
        }
    };
    let mut by: HashMap<String, (usize, u64, u64)> = HashMap::new();
    for (&line, &(n, first)) in &lines {
        let e = by.entry(owner(line)).or_insert((0, 0, u64::MAX));
        e.0 += 1;
        e.1 += n;
        e.2 = e.2.min(first);
    }
    let pages = lines.keys().map(|l| l >> 6).collect::<std::collections::HashSet<_>>().len();
    println!("{kind} search: {steps} instructions, {} distinct code lines ({} KiB) on {pages} pages of 4 KiB", lines.len(), lines.len() * 64 / 1024);
    let mut list: Vec<_> = by.into_iter().collect();
    list.sort_by_key(|e| std::cmp::Reverse(e.1.0));
    println!("{:>6} {:>10}  function (by distinct lines; libraries as one entry)", "lines", "ran");
    for (name, (n, ran, _)) in list.iter().take(top) {
        println!("{n:>6} {ran:>10}  {}", name.chars().take(150).collect::<String>());
    }
    // `LINES_FILL=1`: per function, how full its code lines are: the distinct instructions run
    // and the lines on which at most 3 ran (rare code laid out between the run ones, D-421).
    if std::env::var_os("LINES_FILL").is_some() {
        let mut per_line: HashMap<u64, u32> = HashMap::new();
        for ip in ips.keys() {
            *per_line.entry(ip >> 6).or_insert(0) += 1;
        }
        let mut fill: HashMap<String, (usize, u32, usize)> = HashMap::new();
        for (&line, &n) in &per_line {
            let e = fill.entry(owner(line)).or_insert((0, 0, 0));
            e.0 += 1;
            e.1 += n;
            e.2 += usize::from(n <= 3);
        }
        let mut v: Vec<_> = fill.into_iter().collect();
        v.sort_by_key(|e| std::cmp::Reverse(e.1.2));
        let sparse: usize = v.iter().map(|e| e.1.2).sum();
        println!("\ncode lines with at most 3 distinct instructions run: {sparse} of {}", per_line.len());
        println!("{:>6} {:>7} {:>7}  function (by sparse lines)", "lines", "instrs", "sparse");
        for (name, (n, d, sp)) in v.iter().take(top) {
            println!("{n:>6} {d:>7} {sp:>7}  {}", name.chars().take(150).collect::<String>());
        }
        // The sparse lines' instructions by source line (innermost workspace frame, and the
        // outermost function it was inlined into).
        let mut chosen: Vec<u64> = ips.keys().copied().filter(|ip| per_line[&(ip >> 6)] <= 3).collect();
        chosen.sort_unstable();
        let mut a2l = std::process::Command::new("addr2line");
        a2l.args(["-i", "-f", "-C", "-a", "-e"]).arg(&exe);
        for ip in &chosen {
            a2l.arg(format!("{:#x}", ip - base));
        }
        let out = a2l.output().expect("addr2line");
        let text = String::from_utf8_lossy(&out.stdout);
        let mut frames: HashMap<u64, Vec<(String, String)>> = HashMap::new();
        let mut cur = 0u64;
        let mut it = text.lines();
        while let Some(l) = it.next() {
            if let Some(hex) = l.strip_prefix("0x") {
                cur = u64::from_str_radix(hex, 16).unwrap_or(0) + base;
                continue;
            }
            let at = it.next().unwrap_or("?").split(" (").next().unwrap_or("?");
            let at = at.split_once("/crates/").map_or_else(|| at.rsplit_once("/src/").map_or(at, |(_, f)| f).to_string(), |(_, f)| format!("crates/{f}"));
            frames.entry(cur).or_default().push((l.chars().take(60).collect(), at));
        }
        let mut by_src: HashMap<String, std::collections::HashSet<u64>> = HashMap::new();
        for ip in &chosen {
            let Some(f) = frames.get(ip) else { continue };
            let inner = f.iter().find(|(_, at)| at.starts_with("crates/")).unwrap_or(&f[0]);
            let outer = &f[f.len() - 1].0;
            by_src.entry(format!("{}  {}  in {}", inner.1, inner.0, outer)).or_default().insert(ip >> 6);
        }
        let mut v: Vec<_> = by_src.into_iter().map(|(k, s)| (s.len(), k)).collect();
        v.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        println!("\nsparse lines by innermost source line (lines)");
        for (n, k) in v.iter().take(top) {
            println!("{n:>6}  {k}");
        }
    }
    // `LINES_SOURCE=<text>`: for the functions whose name contains it, which source lines (with
    // everything inlined into them) fill their code lines: each code line counts once for every
    // source location of the instructions run on it, innermost inlined frame first; with the
    // instructions each ran (`LINES_SOURCE=` empty: the whole search, which also gives the
    // instructions by innermost workspace function, whatever was inlined where, D-199).
    if let Ok(want) = std::env::var("LINES_SOURCE") {
        let mut chosen: Vec<u64> = ips.keys().copied().filter(|&ip| owner(ip >> 6).contains(&want)).collect();
        chosen.sort_unstable();
        let mut a2l = std::process::Command::new("addr2line");
        a2l.args(["-i", "-f", "-C", "-a", "-e"]).arg(&exe);
        for ip in &chosen {
            a2l.arg(format!("{:#x}", ip - base));
        }
        let out = a2l.output().expect("addr2line");
        let text = String::from_utf8_lossy(&out.stdout);
        // Per address: the frames, innermost first, as (function, file:line).
        let mut frames: HashMap<u64, Vec<(String, String)>> = HashMap::new();
        let mut cur = 0u64;
        let mut it = text.lines();
        while let Some(l) = it.next() {
            if let Some(hex) = l.strip_prefix("0x") {
                cur = u64::from_str_radix(hex, 16).unwrap_or(0) + base;
                continue;
            }
            let at = it.next().unwrap_or("?");
            // Workspace files as `crates/...`, everything else by its file below `src/`.
            let at = at.split(" (").next().unwrap_or("?");
            let at = match at.split_once("/crates/") {
                Some((_, f)) => format!("crates/{f}"),
                None => at.rsplit_once("/src/").map_or(at, |(_, f)| f).to_string(),
            };
            frames.entry(cur).or_default().push((l.chars().take(90).collect(), at));
        }
        // Innermost frame from this workspace (or the innermost of all), and the outermost
        // inlined callee below the chosen function: two views of the same code lines.
        type View = HashMap<String, (std::collections::HashSet<u64>, u64)>;
        let (mut by_src, mut by_callee, mut by_fn): (View, View, View) = Default::default();
        for ip in &chosen {
            let Some(f) = frames.get(ip) else { continue };
            let ran = ips[ip];
            let inner = f.iter().find(|(_, at)| at.starts_with("crates/")).unwrap_or(&f[0]);
            let e = by_src.entry(format!("{}  {}", inner.1, inner.0)).or_default();
            e.0.insert(ip >> 6);
            e.1 += ran;
            let e = by_fn.entry(format!("{}  {}", inner.0, inner.1.rsplit_once(':').map_or(inner.1.as_str(), |(f, _)| f))).or_default();
            e.0.insert(ip >> 6);
            e.1 += ran;
            let callee = if f.len() >= 2 { &f[f.len() - 2] } else { &f[0] };
            let e = by_callee.entry(format!("{}  {}", callee.0, callee.1)).or_default();
            e.0.insert(ip >> 6);
            e.1 += ran;
        }
        for (title, map) in [("by the outermost inlined call", by_callee), ("by innermost source line (workspace first)", by_src), ("by innermost function (workspace first)", by_fn)] {
            let mut v: Vec<_> = map.into_iter().map(|(k, (s, ran))| (s.len(), ran, k)).collect();
            v.sort_by(|a, b| b.0.cmp(&a.0).then(a.2.cmp(&b.2)));
            println!("\n{want}: code lines {title} (lines, instructions run)");
            for (n, ran, k) in v.iter().take(top) {
                println!("{n:>6} {ran:>10}  {k}");
            }
        }
    }
    true
}

/// Symbols by address, as `nm -n` lists them.
type Symbols = Vec<(u64, String)>;

/// Function symbols of an executable, sorted by address (`nm`), and every symbol for data.
fn symbols(exe: &std::path::Path) -> (Symbols, Symbols) {
    let nm = std::process::Command::new("nm").args(["-n", "-C", "--defined-only"]).arg(exe).output().expect("nm");
    let (mut code, mut data) = (Vec::new(), Vec::new());
    for l in String::from_utf8_lossy(&nm.stdout).lines() {
        let mut p = l.splitn(3, ' ');
        let (Some(a), Some(t), Some(n)) = (p.next(), p.next(), p.next()) else { continue };
        let Ok(a) = u64::from_str_radix(a, 16) else { continue };
        if matches!(t, "t" | "T" | "w" | "W") {
            code.push((a, n.to_string()));
        } else {
            data.push((a, n.to_string()));
        }
    }
    (code, data)
}

/// The symbol at or before `at`, if `at` is inside the executable's span of them.
fn symbol_at(syms: &[(u64, String)], at: u64) -> Option<&str> {
    let i = syms.partition_point(|s| s.0 <= at);
    (i > 0 && at < syms.last()?.0 + (1 << 20)).then(|| syms[i - 1].1.as_str())
}

fn read_only(exe: &std::path::Path, kind: &str, top: usize) -> bool {
    let out = std::process::Command::new(exe).arg("10").env("FLOOR_PAGES", pages()).env("FLOOR_PROFILE", format!("{kind}-rodata")).output();
    let out = match out {
        Ok(o) if o.status.success() => o,
        Ok(o) => {
            eprintln!("the floor example failed: {}\n{}", o.status, String::from_utf8_lossy(&o.stderr));
            return false;
        }
        Err(e) => {
            eprintln!("{}: {e}", exe.display());
            return false;
        }
    };
    let reads: Vec<(u64, u64)> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut p = l.strip_prefix("R ")?.split(' ');
            Some((u64::from_str_radix(p.next()?, 16).ok()?, u64::from_str_radix(p.next()?, 16).ok()?))
        })
        .collect();
    let (code, data) = symbols(exe);
    let text_end = code.last().map_or(0, |c| c.0);
    let lines: std::collections::HashSet<u64> = reads.iter().map(|r| r.0 >> 6).collect();
    let pages = reads.iter().map(|r| r.0 >> 12).collect::<std::collections::HashSet<_>>().len();
    println!("{kind} search: {} reads of read-only data, {} distinct lines on {pages} pages", reads.len(), lines.len());
    // By reader: instruction addresses past the executable's code are a shared library's
    // (libc's `memcpy` copying a constant, mostly).
    let mut by: HashMap<&str, (std::collections::HashSet<u64>, usize)> = HashMap::new();
    let mut by_data: HashMap<&str, std::collections::HashSet<u64>> = HashMap::new();
    for &(a, ip) in &reads {
        let reader = if ip > text_end + (1 << 20) { "(a shared library: libc's memcpy and the like)" } else { symbol_at(&code, ip).unwrap_or("?") };
        let e = by.entry(reader).or_default();
        e.0.insert(a >> 6);
        e.1 += 1;
        by_data.entry(symbol_at(&data, a).unwrap_or("?")).or_default().insert(a >> 6);
    }
    let mut list: Vec<_> = by.into_iter().map(|(k, (l, n))| (l.len(), n, k)).collect();
    list.sort_by(|a, b| b.0.cmp(&a.0).then(a.2.cmp(b.2)));
    println!("{:>6} {:>8}  reading function", "lines", "reads");
    for (l, n, k) in list.iter().take(top) {
        println!("{l:>6} {n:>8}  {}", k.chars().take(150).collect::<String>());
    }
    let mut list: Vec<_> = by_data.into_iter().map(|(k, l)| (l.len(), k)).collect();
    list.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
    println!("\n{:>6}  nearest data symbol at or before (unnamed constants count under the one before them)", "lines");
    for (l, k) in list.iter().take(top.min(15)) {
        println!("{l:>6}  {}", k.chars().take(150).collect::<String>());
    }
    true
}
