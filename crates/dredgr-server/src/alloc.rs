//! glibc malloc settings for this server's allocation pattern (D-077); the static build's
//! allocator is mimalloc (`main.rs`, D-310).
//!
//! Every search allocates and frees a few large buffers: the site's answer (up to a few hundred
//! kB), the release list, the feed it writes (about 150 kB for 100 items). With glibc's defaults
//! those are mapped and unmapped per search, or the heap top is grown and trimmed back, and each
//! time the kernel hands out fresh zeroed pages again (page faults). Keeping large blocks on the
//! heap and the freed heap top mapped makes the next search reuse them.

/// Apply the settings; call once at start, before other threads allocate.
pub fn tune() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    tune_glibc();
    #[cfg(target_env = "musl")]
    sqlite_on_mimalloc();
}

/// glibc's two settings; true when glibc took both (it refuses a value out of its range and
/// keeps its own, which a fixed trim threshold then stops from rising).
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn tune_glibc() -> bool {
    // SAFETY: `mallopt` only changes allocator parameters; called before other threads start.
    unsafe {
        // Blocks below this come from the heap rather than their own mapping (default: 128 kB,
        // rising with use).
        let mmap = libc::mallopt(libc::M_MMAP_THRESHOLD, MMAP_THRESHOLD);
        // Freed space at the heap top is returned to the kernel only above this (default: 128
        // kB, rising with use).
        let trim = libc::mallopt(libc::M_TRIM_THRESHOLD, TRIM_THRESHOLD);
        mmap == 1 && trim == 1
    }
}

/// SQLite's memory from mimalloc too in the static build (D-328): on musl's own `malloc` the
/// store thread mapped and unmapped its page cache and statement buffers on every write (about 7
/// `mmap`/`munmap` pairs a search) and took 94 against glibc's 17 us of CPU a search in
/// a fan-out load test. Must run before SQLite starts (the first connection), which `tune` does;
/// later SQLite refuses it and keeps `malloc`. True when SQLite took it.
#[cfg(target_env = "musl")]
fn sqlite_on_mimalloc() -> bool {
    use core::ffi::{c_int, c_void};
    use rusqlite::ffi;
    unsafe extern "C" fn malloc(n: c_int) -> *mut c_void {
        // SAFETY: SQLite asks for a positive size; mimalloc's alignment (16) covers its 8.
        unsafe { mi_malloc(usize::try_from(n).unwrap_or(0)) }
    }
    unsafe extern "C" fn free(p: *mut c_void) {
        // SAFETY: `p` came from `malloc` or `realloc` here (SQLite frees only its own).
        unsafe { mi_free(p) }
    }
    unsafe extern "C" fn realloc(p: *mut c_void, n: c_int) -> *mut c_void {
        // SAFETY: as `free`; SQLite asks for a positive size.
        unsafe { mi_realloc(p, usize::try_from(n).unwrap_or(0)) }
    }
    unsafe extern "C" fn size(p: *mut c_void) -> c_int {
        // SAFETY: as `free`.
        c_int::try_from(unsafe { mi_usable_size(p) }).unwrap_or(c_int::MAX)
    }
    unsafe extern "C" fn roundup(n: c_int) -> c_int {
        // SAFETY: only computes a size.
        c_int::try_from(unsafe { mi_good_size(usize::try_from(n).unwrap_or(0)) }).unwrap_or(n)
    }
    unsafe extern "C" fn init(_: *mut c_void) -> c_int {
        ffi::SQLITE_OK
    }
    unsafe extern "C" fn shutdown(_: *mut c_void) {}
    let methods = ffi::sqlite3_mem_methods {
        xMalloc: Some(malloc),
        xFree: Some(free),
        xRealloc: Some(realloc),
        xSize: Some(size),
        xRoundup: Some(roundup),
        xInit: Some(init),
        xShutdown: Some(shutdown),
        pAppData: core::ptr::null_mut(),
    };
    // SAFETY: SQLite copies the methods; it refuses (SQLITE_MISUSE) once started, and is not
    // started by anything before `tune`.
    unsafe { ffi::sqlite3_config(ffi::SQLITE_CONFIG_MALLOC, &raw const methods) == ffi::SQLITE_OK }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
const MMAP_THRESHOLD: libc::c_int = 4 << 20;
#[cfg(all(target_os = "linux", target_env = "gnu"))]
const TRIM_THRESHOLD: libc::c_int = 32 << 20;

/// Requests begun and ended (`api::serve_connection`), read by the idle sweep to tell a quiet
/// spell (I1e, D-211): two relaxed additions a request.
static BEGUN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static ENDED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Requests begun and ended so far (the metrics endpoint).
pub fn requests() -> (u64, u64) {
    let ended = ENDED.load(std::sync::atomic::Ordering::Relaxed);
    (BEGUN.load(std::sync::atomic::Ordering::Relaxed), ended)
}

/// A request being served: counted begun now, ended when dropped (answered, or its connection
/// gone).
pub struct Busy(());

impl Busy {
    pub fn begin() -> Busy {
        BEGUN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Busy(())
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        ENDED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// How long nothing must have been served before the memory the allocator keeps is given back:
/// the upstream pool's idle limit, so every pooled connection has closed and every finished
/// search has been dropped (`Indexer::close_idle`) by then, and what they held goes back too.
pub const QUIET_BEFORE_TRIM: std::time::Duration = crate::transport::IDLE_TIMEOUT;

/// Gives the memory kept for the next search (`tune`'s thresholds, D-077) back to the system once
/// per quiet spell (I1e, D-211), with the HTML parser's spare buffers (D-322): after a burst, the heap stays at its peak (D-195 (3): RssAnon
/// 13.6 MB with 9.0 MB of it free) until the process ends. The search after a trim faults its
/// pages in again (measured in D-211); one that comes sooner finds them kept.
pub struct Trim {
    /// The counts (begun, ended) the last sweep read.
    seen: (u64, u64),
    since: std::time::Instant,
    done: bool,
}

impl Trim {
    pub fn new(now: std::time::Instant) -> Trim {
        Trim { seen: (0, 0), since: now, done: false }
    }

    /// Called by the idle sweep: trims when nothing has been served for [`QUIET_BEFORE_TRIM`]
    /// since the last trim's spell; whether it did.
    pub fn sweep(&mut self, now: std::time::Instant) -> bool {
        // Ended first: begun is then at least ended, and equal only with nothing in flight.
        let ended = ENDED.load(std::sync::atomic::Ordering::Relaxed);
        let begun = BEGUN.load(std::sync::atomic::Ordering::Relaxed);
        let due = self.due(begun, ended, now);
        if due {
            release_spares();
            trim();
        }
        due
    }

    /// Whether a sweep at `now` that read these counts should trim.
    fn due(&mut self, begun: u64, ended: u64, now: std::time::Instant) -> bool {
        if begun != ended || (begun, ended) != self.seen {
            // Still serving, or something begun or ended since the last sweep: the quiet starts
            // anew.
            self.seen = (begun, ended);
            self.since = now;
            self.done = false;
            return false;
        }
        if self.done || now.duration_since(self.since) < QUIET_BEFORE_TRIM {
            return false;
        }
        self.done = true;
        true
    }
}

/// Frees the buffers the HTML parser keeps on each thread for its next page (D-322), so that the
/// trim after it can give them back. A thread's spares are often the top of its glibc arena,
/// which `malloc_trim` never returns (only the main arena's top; measured with glibc 2.43,
/// D-322): freed under glibc's default trim threshold instead of [`tune`]'s, a top freed whole
/// is returned as it is freed. Only at a quiet spell: a search freeing meanwhile just gives
/// back its top a little early.
fn release_spares() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: `mallopt` only changes allocator parameters (under the allocator's lock).
    unsafe {
        libc::mallopt(libc::M_TRIM_THRESHOLD, QUIET_TRIM_THRESHOLD);
    }
    dredgr_engine::html::release_spares();
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: as above.
    unsafe {
        libc::mallopt(libc::M_TRIM_THRESHOLD, TRIM_THRESHOLD);
    }
}

/// glibc's default trim threshold, while the parser's spares are freed.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
const QUIET_TRIM_THRESHOLD: libc::c_int = 128 << 10;

/// Return the allocator's free memory to the system: every arena's free pages, the heap's top
/// (glibc); this thread's free pages and the arenas' freed ones (mimalloc, the static build's,
/// D-310: each thread's pages are its own; the store's writer trims its own, `Store::trim`).
pub fn trim() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: `malloc_trim` only returns free memory to the kernel.
    unsafe {
        libc::malloc_trim(0);
    }
    #[cfg(target_env = "musl")]
    // SAFETY: `mi_collect` only frees the allocator's own unused memory.
    unsafe {
        mi_collect(true);
    }
}

// mimalloc linked into every static build of this crate (`trim` calls it); the server installs it
// as its allocator (`main.rs`), the profiling examples their own.
#[cfg(target_env = "musl")]
use mimalloc as _;

#[cfg(target_env = "musl")]
unsafe extern "C" {
    /// mimalloc's: gives back what the allocator holds free (`force`: from every thread too).
    fn mi_collect(force: bool);
    fn mi_malloc(size: usize) -> *mut core::ffi::c_void;
    fn mi_free(p: *mut core::ffi::c_void);
    fn mi_realloc(p: *mut core::ffi::c_void, size: usize) -> *mut core::ffi::c_void;
    fn mi_usable_size(p: *const core::ffi::c_void) -> usize;
    fn mi_good_size(size: usize) -> usize;
    #[cfg(test)]
    fn mi_is_in_heap_region(p: *const core::ffi::c_void) -> bool;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// The static build's SQLite allocates from mimalloc (D-328). In a process of its own (this
    /// test binary run again for this test alone), since SQLite takes its allocator only before
    /// it starts and other tests in this process may have started it.
    #[cfg(target_env = "musl")]
    #[test]
    fn sqlite_allocates_from_mimalloc() {
        if std::env::var_os("DREDGR_SQLITE_ALLOC_CHILD").is_none() {
            let exe = std::env::current_exe().expect("test binary");
            let out = std::process::Command::new(exe)
                .args(["--exact", "alloc::tests::sqlite_allocates_from_mimalloc", "--test-threads=1"])
                .env("DREDGR_SQLITE_ALLOC_CHILD", "1")
                .output()
                .expect("run the test alone");
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && text.contains("1 passed"), "{text}{}", String::from_utf8_lossy(&out.stderr));
            return;
        }
        assert!(sqlite_on_mimalloc(), "SQLite refused the allocator before starting");
        let conn = rusqlite::Connection::open_in_memory().expect("open");
        conn.execute_batch("CREATE TABLE t (a TEXT); INSERT INTO t VALUES (hex(randomblob(3000)));").expect("write");
        // SAFETY: a plain allocation and its free, through SQLite's allocator.
        unsafe {
            let p = rusqlite::ffi::sqlite3_malloc(100);
            assert!(!p.is_null() && mi_is_in_heap_region(p), "SQLite's block is not mimalloc's");
            assert!(rusqlite::ffi::sqlite3_msize(p) >= 100);
            let p = rusqlite::ffi::sqlite3_realloc(p, 100_000);
            assert!(!p.is_null() && mi_is_in_heap_region(p));
            rusqlite::ffi::sqlite3_free(p);
        }
        let n: i64 = conn.query_row("SELECT length(a) FROM t", [], |r| r.get(0)).expect("read");
        assert_eq!(n, 6000);
    }

    /// Once per quiet spell, after QUIET_BEFORE_TRIM without a request begun or in flight; a
    /// request in flight however long, or one begun and ended between sweeps, starts it anew.
    #[test]
    fn trims_once_a_quiet_spell() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let q = QUIET_BEFORE_TRIM.as_secs();
        let mut t = Trim::new(t0);
        assert!(!t.due(0, 0, at(q - 1)), "not yet");
        assert!(t.due(0, 0, at(q)), "a start's quiet spell counts too");
        assert!(!t.due(0, 0, at(q + 15)), "once a spell");
        // One begun and ended between two sweeps: the spell starts at the sweep that saw it.
        assert!(!t.due(1, 1, at(q + 30)));
        assert!(!t.due(1, 1, at(2 * q + 29)));
        assert!(t.due(1, 1, at(2 * q + 30)));
        // A long request in flight: never quiet while it runs.
        assert!(!t.due(2, 1, at(3 * q)));
        assert!(!t.due(2, 1, at(5 * q)), "in flight");
        assert!(!t.due(2, 2, at(5 * q + 15)), "it ended: the spell starts");
        assert!(!t.due(2, 2, at(6 * q + 14)));
        assert!(t.due(2, 2, at(6 * q + 15)));
    }

    /// glibc takes both settings on every system built (V13-a2): a value above its range is
    /// refused silently and the large buffers are mapped and unmapped every search again.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[test]
    fn glibc_takes_the_settings() {
        assert!(tune_glibc(), "mallopt refused M_MMAP_THRESHOLD {MMAP_THRESHOLD} or M_TRIM_THRESHOLD {TRIM_THRESHOLD}");
    }

    /// The counters follow a request's guard.
    #[test]
    fn a_request_counts_until_it_ends() {
        let ended = || ENDED.load(std::sync::atomic::Ordering::Relaxed);
        let before = ended();
        let busy = Busy::begin();
        assert!(BEGUN.load(std::sync::atomic::Ordering::Relaxed) > ended(), "in flight");
        drop(busy);
        assert!(ended() > before);
    }
}
