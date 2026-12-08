//! Which lines of memory one cold search touches, found by flush and reload: every line of the
//! process is flushed from the caches, the search runs, then each line is loaded once (in random
//! order, so the prefetchers cannot guess) and timed. A line the search touched answers from the
//! caches; the others come from main memory, several times slower. Heap lines are credited to
//! the allocation that covered them during the search, and each allocation to its call site, so
//! the buffers a cold search pulls in can be listed by size.
//!
//! The allocator of the floor example calls [`record`] while [`TRACING`] is on; the log is a
//! static array, so recording allocates nothing.

use std::sync::atomic::{AtomicBool, Ordering};

pub static TRACING: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Default)]
pub struct Op {
    /// b'a' alloc, b'r' realloc, b'f' free.
    pub kind: u8,
    pub ptr: usize,
    pub size: usize,
}

const MAX: usize = 1 << 16;
static mut LOG: [Op; MAX] = [Op { kind: 0, ptr: 0, size: 0 }; MAX];
static mut N: usize = 0;

/// Called by the allocator. Only the tracing thread allocates while tracing.
pub fn record(op: Op) {
    // SAFETY: one thread traces at a time (the floor example is single-threaded).
    unsafe {
        let n = N;
        if n < MAX {
            LOG[n] = op;
            N = n + 1;
        }
    }
}

/// Runs `f` with recording on; returns how many operations it logged. Read them with [`ops`]
/// afterwards, so copying the log out touches nothing before the probe.
pub fn trace(f: impl FnOnce()) -> usize {
    // SAFETY: as in `record`.
    unsafe { N = 0 };
    TRACING.store(true, Ordering::SeqCst);
    f();
    TRACING.store(false, Ordering::SeqCst);
    // SAFETY: as in `record`; recording is off.
    unsafe { N }
}

/// The first `n` logged operations: what was allocated, reallocated and freed, in order.
pub fn ops(n: usize) -> Vec<Op> {
    // SAFETY: as in `record`; recording is off.
    unsafe { (&*std::ptr::addr_of!(LOG))[..n.min(MAX)].to_vec() }
}

/// The first `n` logged operations into `out` (its length is `n`; no allocation).
pub fn copy_ops_into(n: usize, out: &mut [Op]) {
    // SAFETY: as in `record`; recording is off.
    let log = unsafe { &(&*std::ptr::addr_of!(LOG))[..n.min(MAX)] };
    out.copy_from_slice(&log[..out.len()]);
}

/// A zeroed slice in its own anonymous mapping (never freed; the probe runs once).
pub fn map_slice<T: Copy>(n: usize) -> &'static mut [T] {
    let len = (n * std::mem::size_of::<T>()).max(4096);
    // SAFETY: a fresh private anonymous mapping, zero-filled, used only through this slice; zero
    // bytes are a valid `usize`, `u32` and `Op`, the only types it is used for.
    unsafe {
        let p = libc::mmap(
            std::ptr::null_mut(),
            len,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_POPULATE,
            -1,
            0,
        );
        assert!(p != libc::MAP_FAILED, "mmap");
        std::slice::from_raw_parts_mut(p.cast::<T>(), n)
    }
}

/// The log's own lines, which the probe leaves out.
pub fn log_range() -> (usize, usize) {
    let a = (&raw const LOG) as usize;
    (a, a + std::mem::size_of::<[Op; MAX]>())
}

/// One readable mapping of this process: start, end, class (as `FLOOR_FLUSH_ONLY` names them).
pub struct Mapping {
    pub start: usize,
    pub end: usize,
    pub class: &'static str,
}

pub fn mappings(maps: &str, exe: &str) -> Vec<Mapping> {
    let mut out = Vec::new();
    for line in maps.lines() {
        let mut f = line.split_whitespace();
        let (Some(range), Some(perms)) = (f.next(), f.next()) else { continue };
        if !perms.starts_with('r') || line.ends_with("[vsyscall]") || line.contains("[vvar") || line.contains("[vdso]")
        {
            continue;
        }
        let Some((a, b)) = range.split_once('-') else { continue };
        let (Ok(start), Ok(end)) = (usize::from_str_radix(a, 16), usize::from_str_radix(b, 16)) else { continue };
        let path = line.split_whitespace().nth(5).unwrap_or("");
        let class = match path {
            "" => "anon",
            "[heap]" => "heap",
            "[stack]" => "stack",
            p if p == exe && perms.contains('x') => "code",
            p if p == exe && perms.contains('w') => "data",
            p if p == exe => "rodata",
            _ => "libs",
        };
        out.push(Mapping { start, end, class });
    }
    out
}

/// Lines to probe, in a fixed random order, leaving out `skip` ranges and pages that are not
/// backed by memory of their own (`/proc/self/pagemap`): not present, or the shared zero page
/// that every never-written anonymous page reads as (one cached copy would read as touched
/// everywhere). File pages are kept.
pub fn lines(maps: &[Mapping], skip: &[(usize, usize)]) -> Vec<usize> {
    use std::os::unix::fs::FileExt;
    let pagemap = std::fs::File::open("/proc/self/pagemap").expect("pagemap");
    let mut v = Vec::new();
    for m in maps {
        let pages = (m.end - m.start) / 4096;
        let mut raw = vec![0u8; pages * 8];
        if pagemap.read_exact_at(&mut raw, (m.start / 4096 * 8) as u64).is_err() {
            continue;
        }
        for (i, e) in raw.as_chunks::<8>().0.iter().enumerate() {
            let e = u64::from_le_bytes(*e);
            let (present, file, exclusive) = (e >> 63 & 1 == 1, e >> 61 & 1 == 1, e >> 56 & 1 == 1);
            if !present || !(file || exclusive) {
                continue;
            }
            let page = m.start + i * 4096;
            v.extend((page..page + 4096).step_by(64).filter(|&l| !skip.iter().any(|&(a, b)| l + 64 > a && l < b)));
        }
    }
    shuffle(&mut v, 0x9e37_79b9_7f4a_7c15);
    v
}

fn shuffle(v: &mut [usize], seed: u64) {
    let mut x = seed;
    for i in (1..v.len()).rev() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        v.swap(i, (x % (i as u64 + 1)) as usize);
    }
}

/// Cycles (TSC ticks) one load of `p` takes.
#[inline(always)]
pub fn load_time(p: usize) -> u32 {
    use std::arch::x86_64::{__rdtscp, _mm_lfence, _mm_mfence};
    let mut aux = 0;
    // SAFETY: `p` lies in a readable mapping of this process; fences and timestamps only.
    unsafe {
        _mm_mfence();
        _mm_lfence();
        let t0 = __rdtscp(&mut aux);
        _mm_lfence();
        let v = std::ptr::read_volatile(p as *const u8);
        _mm_lfence();
        let t1 = __rdtscp(&mut aux);
        std::hint::black_box(v);
        (t1 - t0) as u32
    }
}

/// Times one load of every line in `lines` into `out` (preallocated, same length).
pub fn probe(lines: &[usize], out: &mut [u32]) {
    for (l, o) in lines.iter().zip(out.iter_mut()) {
        *o = load_time(*l);
    }
}
