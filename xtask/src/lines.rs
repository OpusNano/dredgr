//! `cargo xtask lines [html|json] [top]`: the code lines one search runs (D-095). Builds the
//! `floor` example, runs it on the bench page of that kind (`FLOOR_PROFILE=<kind>-step`: one
//! search after a warm-up, between two SIGUSR1s), single-steps that search with `ptrace` and
//! records every instruction's address. Prints the distinct 64-byte code lines and 4 KiB pages it
//! ran, by function. A cold search fetches each of those lines from memory (and about as many
//! again by prefetch and wrong-path fetch, D-095), so this is the list to shorten for less code
//! on the search path. JSON takes about a minute, HTML about five (each step traps to the host).
//! Nothing leaves the machine; the floor example reads its pages from memory.

use std::collections::HashMap;
use std::os::unix::process::CommandExt;

use crate::rig;

pub fn run(args: &[String]) -> bool {
    let kind = args.first().map_or("json", String::as_str);
    if !matches!(kind, "html" | "json") {
        eprintln!("usage: cargo xtask lines [html|json] [top, default 40]");
        return false;
    }
    let top: usize = args.get(1).and_then(|t| t.parse().ok()).unwrap_or(40);
    let root = rig::root();
    let built = std::process::Command::new("cargo")
        .args(["build", "--release", "-p", "dredgr-server", "--example", "floor"])
        .current_dir(&root)
        .status()
        .is_ok_and(|s| s.success());
    if !built {
        return false;
    }
    let exe = root.join("target/release/examples/floor");
    let mut cmd = std::process::Command::new(&exe);
    cmd.arg("10").env("FLOOR_PAGES", "bench").env("FLOOR_PROFILE", format!("{kind}-step"));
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
    let mut steps = 0u64;
    loop {
        unsafe { libc::ptrace(libc::PTRACE_SINGLESTEP, pid, 0, 0) };
        match stopped_by(wait()) {
            Some(libc::SIGUSR1) | None => break,
            Some(_) => {}
        }
        let rip = unsafe { libc::ptrace(libc::PTRACE_PEEKUSER, pid, rip_at, 0) } as u64;
        lines.entry(rip >> 6).or_insert((0, steps)).0 += 1;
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
    true
}
