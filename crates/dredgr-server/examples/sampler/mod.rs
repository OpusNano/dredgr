//! A small CPU sampling profiler for the measuring examples, for machines where `perf` is not
//! allowed (`perf_event_paranoid` above 2). A CPU-time timer interrupts the process every
//! millisecond of CPU time: by default one for the process (`setitimer(ITIMER_PROF)`), which is
//! exact for one busy thread but loses samples when several threads run at once (one pending
//! SIGPROF per process); threads that called [`sample_this_thread`] instead each have their own
//! timer and signal, and only they are sampled. The handler records the interrupted instruction
//! and the return addresses found by walking frame pointers (build with
//! `RUSTFLAGS="-C force-frame-pointers=yes"` for stacks; without, only the innermost frame is
//! meaningful). Addresses are symbolized afterwards with `addr2line -f -i -C`, inlined frames
//! included. Linux x86-64 only. Any thread can be sampled: frame pointers are followed while
//! they stay between the interrupted stack pointer and 512 KiB above it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

const MAX_SAMPLES: usize = 200_000;
const DEPTH: usize = 24;

static mut SAMPLES: [usize; MAX_SAMPLES * DEPTH] = [0; MAX_SAMPLES * DEPTH];
static COUNT: AtomicUsize = AtomicUsize::new(0);
/// Samples are taken only inside `profile`.
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// Handlers running now, so `profile` reads the samples only after the last one finished.
static IN_HANDLER: AtomicUsize = AtomicUsize::new(0);
/// Some thread has its own timer: no process timer then.
static PER_THREAD: AtomicBool = AtomicBool::new(false);

extern "C" fn on_prof(_sig: libc::c_int, _info: *mut libc::siginfo_t, ctx: *mut libc::c_void) {
    IN_HANDLER.fetch_add(1, Ordering::SeqCst);
    if ACTIVE.load(Ordering::SeqCst) {
        record(ctx);
    }
    IN_HANDLER.fetch_sub(1, Ordering::SeqCst);
}

fn record(ctx: *mut libc::c_void) {
    let i = COUNT.fetch_add(1, Ordering::Relaxed);
    if i >= MAX_SAMPLES {
        return;
    }
    // SAFETY: `ctx` is the ucontext the kernel passes to an SA_SIGINFO handler; the slots
    // written belong to this sample only (index from the atomic counter); frame pointers are
    // followed only while they stay inside this thread's stack and move upwards.
    unsafe {
        let uc = &*(ctx as *const libc::ucontext_t);
        let slots = std::ptr::addr_of_mut!(SAMPLES).cast::<usize>().add(i * DEPTH);
        *slots = uc.uc_mcontext.gregs[libc::REG_RIP as usize] as usize;
        let mut fp = uc.uc_mcontext.gregs[libc::REG_RBP as usize] as usize;
        let lo = uc.uc_mcontext.gregs[libc::REG_RSP as usize] as usize;
        let hi = lo.saturating_add(512 << 10);
        for d in 1..DEPTH {
            if fp < lo || fp + 16 > hi || !fp.is_multiple_of(8) {
                break;
            }
            let next = *(fp as *const usize);
            *slots.add(d) = *((fp + 8) as *const usize);
            if next <= fp {
                break;
            }
            fp = next;
        }
    }
}

fn install_handler() {
    // SAFETY: plain libc call with a valid action; the handler only touches statics.
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_prof as *const () as usize;
        sa.sa_flags = libc::SA_SIGINFO | libc::SA_RESTART;
        libc::sigaction(libc::SIGPROF, &sa, std::ptr::null_mut());
    }
}

/// Give the calling thread its own timer, one SIGPROF to this thread per millisecond of its CPU
/// time (for a runtime's `on_thread_start`). Once any thread has one, `profile` samples only
/// such threads.
#[allow(dead_code, reason = "`floor` samples its one thread with the process timer")]
pub fn sample_this_thread() {
    install_handler();
    // SAFETY: plain libc calls with valid arguments; the timer lives as long as the process.
    unsafe {
        let mut sev: libc::sigevent = std::mem::zeroed();
        sev.sigev_notify = libc::SIGEV_THREAD_ID;
        sev.sigev_signo = libc::SIGPROF;
        sev.sigev_notify_thread_id = libc::gettid();
        let mut timer: libc::timer_t = std::ptr::null_mut();
        assert_eq!(libc::timer_create(libc::CLOCK_THREAD_CPUTIME_ID, &mut sev, &mut timer), 0, "timer_create");
        let tick = libc::timespec { tv_sec: 0, tv_nsec: 1_000_000 };
        let spec = libc::itimerspec { it_interval: tick, it_value: tick };
        assert_eq!(libc::timer_settime(timer, 0, &spec, std::ptr::null_mut()), 0, "timer_settime");
    }
    PER_THREAD.store(true, Ordering::SeqCst);
}

/// Run `f` under the sampler and print where the CPU time went.
pub fn profile(label: &str, f: impl FnOnce()) {
    let per_thread = PER_THREAD.load(Ordering::SeqCst);
    install_handler();
    // SAFETY: plain libc calls with valid arguments; the handler only touches statics.
    unsafe {
        COUNT.store(0, Ordering::Relaxed);
        std::ptr::addr_of_mut!(SAMPLES).cast::<usize>().write_bytes(0, MAX_SAMPLES * DEPTH);
        ACTIVE.store(true, Ordering::SeqCst);
        if !per_thread {
            let tick = libc::timeval { tv_sec: 0, tv_usec: 1000 };
            let timer = libc::itimerval { it_interval: tick, it_value: tick };
            libc::setitimer(libc::ITIMER_PROF, &timer, std::ptr::null_mut());
        }
    }
    f();
    ACTIVE.store(false, Ordering::SeqCst);
    while IN_HANDLER.load(Ordering::SeqCst) > 0 {
        std::hint::spin_loop();
    }
    // SAFETY: as above; sampling has stopped and no handler runs before the samples are read.
    let samples: Vec<[usize; DEPTH]> = unsafe {
        if !per_thread {
            let off = libc::itimerval {
                it_interval: libc::timeval { tv_sec: 0, tv_usec: 0 },
                it_value: libc::timeval { tv_sec: 0, tv_usec: 0 },
            };
            libc::setitimer(libc::ITIMER_PROF, &off, std::ptr::null_mut());
        }
        let n = COUNT.load(Ordering::Relaxed).min(MAX_SAMPLES);
        let base = std::ptr::addr_of!(SAMPLES).cast::<usize>();
        (0..n).map(|i| std::array::from_fn(|d| *base.add(i * DEPTH + d))).collect()
    };
    report(label, &samples);
}

/// The executable, its load address (it is position independent) and the end of its mappings.
fn exe_base() -> (String, usize, usize) {
    let exe = std::fs::read_link("/proc/self/exe").expect("exe").to_string_lossy().into_owned();
    let maps = std::fs::read_to_string("/proc/self/maps").expect("maps");
    let ranges: Vec<(usize, usize)> = maps
        .lines()
        .filter(|l| l.ends_with(&exe))
        .filter_map(|l| {
            let (a, b) = l.split_whitespace().next()?.split_once('-')?;
            Some((usize::from_str_radix(a, 16).ok()?, usize::from_str_radix(b, 16).ok()?))
        })
        .collect();
    let base = ranges.iter().map(|r| r.0).min().expect("executable mapping");
    let end = ranges.iter().map(|r| r.1).max().expect("executable mapping");
    (exe, base, end)
}

fn report(label: &str, samples: &[[usize; DEPTH]]) {
    let (exe, base, end) = exe_base();
    // Every distinct address, relative to the file; return addresses minus one so they point
    // into the call instruction.
    let mut addrs: Vec<usize> = Vec::new();
    for s in samples {
        for (d, &a) in s.iter().enumerate() {
            if a == 0 {
                break;
            }
            let a = if d == 0 { a } else { a - 1 };
            if a >= base && a < end {
                addrs.push(a - base);
            }
        }
    }
    addrs.sort_unstable();
    addrs.dedup();
    let input: String = addrs.iter().map(|a| format!("{a:#x}\n")).collect();
    let mut child = std::process::Command::new("addr2line")
        .args(["-f", "-i", "-C", "-a", "-e", &exe])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("addr2line");
    {
        use std::io::Write as _;
        child.stdin.take().expect("stdin").write_all(input.as_bytes()).expect("write");
    }
    let out = String::from_utf8_lossy(&child.wait_with_output().expect("addr2line output").stdout).into_owned();
    // address -> inline chain, innermost first: "function (file:line)".
    let mut names: HashMap<usize, Vec<String>> = HashMap::new();
    let mut cur: Option<usize> = None;
    let mut lines = out.lines();
    while let Some(l) = lines.next() {
        if let Some(hex) = l.strip_prefix("0x") {
            cur = usize::from_str_radix(hex, 16).ok();
            continue;
        }
        let loc = lines.next().unwrap_or("");
        let loc = loc.rsplit_once("/src/").map_or(loc, |(_, f)| f);
        let loc = loc.split(" (discriminator").next().unwrap_or(loc);
        if let Some(a) = cur {
            names.entry(a).or_default().push(format!("{} ({loc})", short(l)));
        }
    }
    // Shared libraries: name the library and the nearest dynamic symbol below the address.
    let maps = std::fs::read_to_string("/proc/self/maps").unwrap_or_default();
    let mut libs: Vec<(usize, usize, usize, String)> = Vec::new(); // start, end, file offset, path
    for l in maps.lines() {
        let f: Vec<&str> = l.split_whitespace().collect();
        if f.len() >= 6 && f[1].contains('x') && f[5].starts_with('/') && f[5] != exe {
            let (a, b) = f[0].split_once('-').unwrap_or(("0", "0"));
            libs.push((
                usize::from_str_radix(a, 16).unwrap_or(0),
                usize::from_str_radix(b, 16).unwrap_or(0),
                usize::from_str_radix(f[2], 16).unwrap_or(0),
                f[5].to_string(),
            ));
        }
    }
    let mut syms: HashMap<String, Vec<(usize, String)>> = HashMap::new();
    for (_, _, _, path) in &libs {
        if syms.contains_key(path) {
            continue;
        }
        let out = std::process::Command::new("nm")
            .args(["-D", "--defined-only", path])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        let mut v: Vec<(usize, String)> = out
            .lines()
            .filter_map(|l| {
                let mut it = l.split_whitespace();
                let a = usize::from_str_radix(it.next()?, 16).ok()?;
                let _t = it.next()?;
                Some((a, it.next()?.to_string()))
            })
            .collect();
        v.sort();
        syms.insert(path.clone(), v);
    }
    let lib_name = |a: usize| -> Option<String> {
        let (start, _, off, path) = libs.iter().find(|(s, e, _, _)| a >= *s && a < *e)?;
        // File offset equals the virtual address in these libraries' text segments.
        let rel = a - start + off;
        let short = path.rsplit('/').next().unwrap_or(path);
        let sym =
            syms.get(path).and_then(|v| v.iter().rev().find(|(sa, _)| *sa <= rel)).map_or("?", |(_, n)| n.as_str());
        Some(format!("{sym} [{short}]"))
    };
    let frames = |s: &[usize; DEPTH]| -> Vec<String> {
        let mut v = Vec::new();
        for (d, &a) in s.iter().enumerate() {
            if a == 0 {
                break;
            }
            let a = if d == 0 { a } else { a - 1 };
            match (a >= base && a < end).then(|| a - base).and_then(|r| names.get(&r)) {
                Some(chain) => v.extend(chain.iter().cloned()),
                None => v.push(lib_name(a).map_or_else(|| "?".to_string(), |n| format!("{n} (lib)"))),
            }
        }
        v
    };
    let mut lib_callers: HashMap<String, usize> = HashMap::new();
    let mut self_time: HashMap<String, usize> = HashMap::new();
    let mut self_fn: HashMap<String, usize> = HashMap::new();
    let mut total: HashMap<String, usize> = HashMap::new();
    // `FLOOR_FOCUS=name`: only samples with a frame of that function (self time inside it).
    let focus = std::env::var("FLOOR_FOCUS").ok();
    let mut focused = 0;
    for s in samples {
        let f = frames(s);
        if let Some(name) = &focus {
            if !f.iter().any(|fr| fr.split(" (").next().is_some_and(|func| func.ends_with(name.as_str()))) {
                continue;
            }
            focused += 1;
        }
        if let Some(top) = f.first() {
            *self_time.entry(top.clone()).or_default() += 1;
            *self_fn.entry(top.split(" (").next().unwrap_or(top).to_string()).or_default() += 1;
        }
        if f.first().is_some_and(|t| t.ends_with("(lib)")) {
            // The nearest frames in dredgr's own code that led into the library.
            let ours: Vec<&str> = f
                .iter()
                .filter(|x| {
                    x.contains(".rs:")
                        && !x.contains("alloc/")
                        && !x.contains("core/")
                        && !x.contains("vec/")
                        && !x.contains("raw_vec")
                        && !x.contains("string.rs")
                        && !x.contains("alloc.rs")
                        && !x.contains("boxed.rs")
                })
                .take(2)
                .map(String::as_str)
                .collect();
            let sym = f[0].split(" [").next().unwrap_or("");
            *lib_callers.entry(format!("{sym} <- {}", ours.join(" < "))).or_default() += 1;
        }
        let mut seen: Vec<&str> = Vec::new();
        for fr in &f {
            let func = fr.split(" (").next().unwrap_or(fr);
            if !seen.contains(&func) {
                seen.push(func);
                *total.entry(func.to_string()).or_default() += 1;
            }
        }
    }
    let n = samples.len().max(1) as f64;
    if let Some(name) = &focus {
        println!(
            "\n(focus on {name}: {focused} of {} samples, {:.1}%; percentages below are of all samples)",
            samples.len(),
            focused as f64 * 100.0 / n
        );
    }
    let top = |m: &HashMap<String, usize>, k: usize| {
        let mut v: Vec<_> = m.iter().collect();
        v.sort_by(|a, b| b.1.cmp(a.1));
        v.into_iter()
            .take(k)
            .map(|(name, c)| format!("{:>6.1}%  {name}", *c as f64 * 100.0 / n))
            .collect::<Vec<_>>()
            .join("\n")
    };
    println!("\n== profile: {label}: {} samples (1 per ms of CPU)", samples.len());
    println!("-- self time by function (innermost frame, inlined frames resolved):\n{}", top(&self_fn, 30));
    println!("-- self time by line:\n{}", top(&self_time, 25));
    println!("-- library time (malloc, memcpy, ...) by the dredgr code that led there:\n{}", top(&lib_callers, 30));
    // `FLOOR_TOP=n`: how many inclusive rows to print (40).
    let rows = std::env::var("FLOOR_TOP").ok().and_then(|v| v.parse().ok()).unwrap_or(40);
    println!("-- inclusive time (needs frame pointers):\n{}", top(&total, rows));
}

/// A function name without generic arguments and leading module paths beyond two segments.
fn short(name: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for c in name.chars() {
        match c {
            '<' => depth += 1,
            '>' => depth -= 1,
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    let parts: Vec<&str> = out.split("::").collect();
    parts[parts.len().saturating_sub(3)..].join("::")
}
