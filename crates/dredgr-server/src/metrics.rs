//! The metrics endpoint (FEATURES "a metrics endpoint"): what a Prometheus
//! scrape reads, as its text format (0.0.4).
//!
//! - Per indexer: its queries, RSS searches and grabs (worked, failed) and their latency
//!   histogram, from the same entries the history keeps (`crate::history`), counted when the
//!   saver hands them to the store's writer thread, so nothing is added to the request path; a
//!   scrape writes what is waiting first. Counters run from the start of the process.
//! - Per indexer, read at the scrape: switched on or off, seconds left in back-off, failing.
//! - The process: requests served (`crate::alloc`'s counts), resident memory, the allocator's
//!   bytes in use and free, the start time; history entries the store fell behind on.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::history::Event;
use crate::store::history::Packed;

/// The latency histogram's bucket bounds, in milliseconds: an answer from cache to a site at
/// the hang limit.
pub const BUCKETS_MS: [u32; 11] = [50, 100, 250, 500, 1_000, 2_500, 5_000, 10_000, 30_000, 60_000, 120_000];

/// The events in the order they are kept and written.
const EVENTS: [Event; 3] = [Event::Query, Event::Rss, Event::Grab];

#[derive(Clone, Debug, Default, PartialEq)]
struct Series {
    worked: u64,
    failed: u64,
    /// Entries at or under each bound of [`BUCKETS_MS`] (not cumulative: summed when written).
    buckets: [u64; BUCKETS_MS.len()],
    sum_ms: u64,
}

impl Series {
    fn count(&self) -> u64 {
        self.worked + self.failed
    }
}

/// The counters, from the history's entries as they reach the store's writer.
#[derive(Default)]
pub struct Metrics {
    by_indexer: Mutex<BTreeMap<u32, [Series; 3]>>,
    /// History entries never written because the store fell behind (`store::Saver`).
    dropped: AtomicU64,
}

/// An indexer as a scrape shows it, read from the configuration at the scrape.
pub struct IndexerGauges {
    pub id: u32,
    pub name: String,
    pub enabled: bool,
    /// Seconds left in back-off; 0 when it is not in back-off.
    pub backoff_s: u64,
    /// Whether it has failed since the site last answered.
    pub failing: bool,
}

#[derive(Default)]
pub struct Process {
    pub start_s: u64,
    pub requests_begun: u64,
    pub requests_ended: u64,
    /// None where it cannot be read (not Linux, not glibc).
    pub resident_bytes: Option<u64>,
    pub heap_in_use_bytes: Option<u64>,
    pub heap_free_bytes: Option<u64>,
    /// SQLite's page cache of the store (`store::cache_bytes`); None without a store.
    pub store_cache_bytes: Option<u64>,
}

impl Metrics {
    /// Count `entries` (on the store's writer thread).
    pub fn add(&self, entries: &Packed) {
        if entries.is_empty() {
            return;
        }
        let mut by = self.by_indexer.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        for (e, _) in entries.iter() {
            let series = by.entry(e.indexer).or_default();
            let s = &mut series[EVENTS.iter().position(|&v| v == e.event).unwrap_or(0)];
            if e.successful {
                s.worked += 1;
            } else {
                s.failed += 1;
            }
            if let Some(b) = BUCKETS_MS.iter().position(|&b| e.elapsed_ms <= b) {
                s.buckets[b] += 1;
            }
            s.sum_ms += u64::from(e.elapsed_ms);
        }
    }

    pub fn add_dropped(&self, n: usize) {
        self.dropped.fetch_add(n as u64, Ordering::Relaxed);
    }

    /// The scrape's text: `indexers` in the order given (an indexer's counters only while it is
    /// among them; a deleted indexer's are forgotten here).
    pub fn render(&self, indexers: &[IndexerGauges], process: &Process) -> String {
        let mut out = String::with_capacity(1024 + indexers.len() * 2048);
        let by = {
            let mut by = self.by_indexer.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            by.retain(|id, _| indexers.iter().any(|ix| ix.id == *id));
            by.clone()
        };
        let label = |id: u32| format!("indexer=\"{id}\"");

        head(&mut out, "dredgr_indexer_info", "gauge", "An indexer dredgr has, by id, with its name.");
        for ix in indexers {
            let _ = writeln!(out, "dredgr_indexer_info{{{},name=\"{}\"}} 1", label(ix.id), escape(&ix.name));
        }
        head(&mut out, "dredgr_indexer_enabled", "gauge", "1 when the indexer is switched on.");
        for ix in indexers {
            let _ = writeln!(out, "dredgr_indexer_enabled{{{}}} {}", label(ix.id), u8::from(ix.enabled));
        }
        head(
            &mut out,
            "dredgr_indexer_backoff_seconds",
            "gauge",
            "Seconds left before the indexer is asked again after failures; 0 when it is not in back-off.",
        );
        for ix in indexers {
            let _ = writeln!(out, "dredgr_indexer_backoff_seconds{{{}}} {}", label(ix.id), ix.backoff_s);
        }
        head(
            &mut out,
            "dredgr_indexer_failing",
            "gauge",
            "1 when the indexer has failed since its site last answered.",
        );
        for ix in indexers {
            let _ = writeln!(out, "dredgr_indexer_failing{{{}}} {}", label(ix.id), u8::from(ix.failing));
        }

        let each = |f: &mut dyn FnMut(&mut String, String, &Series)| {
            let mut text = String::new();
            for ix in indexers {
                let Some(series) = by.get(&ix.id) else { continue };
                for (event, s) in EVENTS.iter().zip(series) {
                    if s.count() > 0 {
                        f(&mut text, format!("{},event=\"{}\"", label(ix.id), event.word()), s);
                    }
                }
            }
            text
        };
        head(
            &mut out,
            "dredgr_indexer_requests_total",
            "counter",
            "Queries, RSS searches and grabs that count against the indexer's limits, by event and outcome (as the history keeps them).",
        );
        out.push_str(&each(&mut |t, l, s| {
            let _ = writeln!(t, "dredgr_indexer_requests_total{{{l},outcome=\"success\"}} {}", s.worked);
            let _ = writeln!(t, "dredgr_indexer_requests_total{{{l},outcome=\"failure\"}} {}", s.failed);
        }));
        head(
            &mut out,
            "dredgr_indexer_request_duration_seconds",
            "histogram",
            "How long each took, from the request's arrival to its end.",
        );
        out.push_str(&each(&mut |t, l, s| {
            let mut below = 0;
            for (bound, n) in BUCKETS_MS.iter().zip(s.buckets) {
                below += n;
                let _ = writeln!(
                    t,
                    "dredgr_indexer_request_duration_seconds_bucket{{{l},le=\"{}\"}} {below}",
                    seconds(u64::from(*bound))
                );
            }
            let _ = writeln!(t, "dredgr_indexer_request_duration_seconds_bucket{{{l},le=\"+Inf\"}} {}", s.count());
            let _ = writeln!(t, "dredgr_indexer_request_duration_seconds_sum{{{l}}} {}", seconds(s.sum_ms));
            let _ = writeln!(t, "dredgr_indexer_request_duration_seconds_count{{{l}}} {}", s.count());
        }));

        head(
            &mut out,
            "dredgr_history_dropped_total",
            "counter",
            "History entries not saved because the store fell behind (not in the counts above).",
        );
        let _ = writeln!(out, "dredgr_history_dropped_total {}", self.dropped.load(Ordering::Relaxed));
        head(&mut out, "dredgr_http_requests_total", "counter", "HTTP requests dredgr began serving, every route.");
        let _ = writeln!(out, "dredgr_http_requests_total {}", process.requests_begun);
        head(
            &mut out,
            "dredgr_http_requests_in_flight",
            "gauge",
            "HTTP requests being served now, this scrape among them.",
        );
        let _ = writeln!(
            out,
            "dredgr_http_requests_in_flight {}",
            process.requests_begun.saturating_sub(process.requests_ended)
        );
        if let Some(b) = process.resident_bytes {
            head(&mut out, "process_resident_memory_bytes", "gauge", "Resident memory size in bytes.");
            let _ = writeln!(out, "process_resident_memory_bytes {b}");
        }
        if let Some(b) = process.heap_in_use_bytes {
            head(&mut out, "dredgr_heap_in_use_bytes", "gauge", "Bytes the allocator has handed out and not had back.");
            let _ = writeln!(out, "dredgr_heap_in_use_bytes {b}");
        }
        if let Some(b) = process.heap_free_bytes {
            head(
                &mut out,
                "dredgr_heap_free_bytes",
                "gauge",
                "Bytes the allocator holds free for later use (given back to the system after a quiet spell).",
            );
            let _ = writeln!(out, "dredgr_heap_free_bytes {b}");
        }
        if let Some(b) = process.store_cache_bytes {
            head(
                &mut out,
                "dredgr_store_cache_bytes",
                "gauge",
                "Bytes the store's page cache holds: what was written and read lately, up to SQLite's limit of about 2 MB.",
            );
            let _ = writeln!(out, "dredgr_store_cache_bytes {b}");
        }
        head(&mut out, "process_start_time_seconds", "gauge", "Start time of the process since unix epoch in seconds.");
        let _ = writeln!(out, "process_start_time_seconds {}", process.start_s);
        out
    }
}

fn head(out: &mut String, name: &str, kind: &str, help: &str) {
    let _ = writeln!(out, "# HELP {name} {help}\n# TYPE {name} {kind}");
}

/// Milliseconds as seconds, as short as exact (`50` is `0.05`, `1000` is `1`).
fn seconds(ms: u64) -> String {
    let (s, rest) = (ms / 1000, ms % 1000);
    if rest == 0 {
        return s.to_string();
    }
    let frac = format!("{rest:03}");
    format!("{s}.{}", frac.trim_end_matches('0'))
}

/// A label value as the text format writes it: backslash, double quote and line feed escaped.
fn escape(v: &str) -> String {
    v.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n")
}

/// The process's resident memory, from `/proc/self/statm` (Linux).
#[cfg(all(unix, not(target_vendor = "apple")))]
pub fn resident_bytes() -> Option<u64> {
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
    // SAFETY: `sysconf` only reads a constant of the system.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    u64::try_from(page).ok().map(|p| pages * p)
}

/// The process's resident memory (macOS: no `/proc`): the kernel's resident size
/// of the task, as `ps`'s RSS, not Activity Monitor's "Memory" (the footprint, compressed pages
/// counted too).
#[cfg(target_vendor = "apple")]
pub fn resident_bytes() -> Option<u64> {
    // SAFETY: a zeroed record is valid; the call writes at most its given size.
    let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
    // SAFETY: this process's id and a record of `size` bytes, which the call writes only.
    let n = unsafe { libc::proc_pidinfo(libc::getpid(), libc::PROC_PIDTASKINFO, 0, (&raw mut info).cast(), size) };
    (n == size).then_some(info.pti_resident_size)
}

/// The process's resident memory: its working set (Windows).
#[cfg(windows)]
pub fn resident_bytes() -> Option<u64> {
    use windows_sys::Win32::System::{
        ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::GetCurrentProcess,
    };
    // SAFETY: a zeroed record is valid; the call writes at most its given size.
    let mut c: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: the current process's pseudo-handle and a record of `size` bytes.
    (unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, size) } != 0).then_some(c.WorkingSetSize as u64)
}

/// The allocator's bytes in use and free (glibc's `mallinfo2`).
pub fn heap_bytes() -> Option<(u64, u64)> {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: `mallinfo2` only reads the allocator's statistics.
        let m = unsafe { libc::mallinfo2() };
        Some(((m.uordblks + m.hblkhd) as u64, m.fordblks as u64))
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{Entry, Route, Upstream, What};

    fn packed(entries: &[Entry]) -> Packed {
        let mut p = Packed::default();
        entries.iter().for_each(|e| p.push(e));
        p
    }

    fn entry(indexer: u32, event: Event, successful: bool, elapsed_ms: u32) -> Entry {
        Entry {
            at_ms: 0,
            indexer,
            event,
            route: Route::Feed,
            source: String::new(),
            what: What::Title(String::new()),
            successful,
            results: None,
            elapsed_ms,
            upstream: Upstream::Asked,
            error: None,
            status: None,
            answer: None,
        }
    }

    fn gauges(id: u32, name: &str) -> IndexerGauges {
        IndexerGauges { id, name: name.into(), enabled: true, backoff_s: 0, failing: false }
    }

    #[test]
    fn seconds_are_written_short_and_exact() {
        assert_eq!(
            [50, 100, 250, 1_000, 2_500, 120_000, 1_234, 0].map(seconds),
            ["0.05", "0.1", "0.25", "1", "2.5", "120", "1.234", "0"]
        );
    }

    #[test]
    fn a_scrape_counts_each_entry_once_in_the_text_format() {
        let m = Metrics::default();
        m.add(&packed(&[
            entry(1, Event::Query, true, 40),
            entry(1, Event::Query, true, 300),
            entry(1, Event::Query, false, 95_000),
            entry(2, Event::Grab, true, 1_000),
        ]));
        m.add(&packed(&[entry(1, Event::Query, true, 200_000), entry(9, Event::Rss, true, 10)]));
        m.add_dropped(3);
        let mut quoted = gauges(2, "a \"b\" \\ c\nd");
        (quoted.enabled, quoted.backoff_s, quoted.failing) = (false, 300, true);
        let process = Process {
            start_s: 1_700_000_000,
            requests_begun: 12,
            requests_ended: 11,
            resident_bytes: Some(15_000_000),
            heap_in_use_bytes: Some(6_000_000),
            heap_free_bytes: None,
            store_cache_bytes: Some(400_000),
        };
        let text = m.render(&[gauges(1, "one"), quoted], &process);
        for line in text.lines() {
            assert!(
                line.starts_with("# HELP ")
                    || line.starts_with("# TYPE ")
                    || line.rsplit_once(' ').is_some_and(|(_, v)| v.parse::<f64>().is_ok()),
                "{line:?}"
            );
        }
        let has = |l: &str| text.lines().any(|t| t == l);
        for line in [
            "dredgr_indexer_info{indexer=\"1\",name=\"one\"} 1",
            "dredgr_indexer_info{indexer=\"2\",name=\"a \\\"b\\\" \\\\ c\\nd\"} 1",
            "dredgr_indexer_enabled{indexer=\"2\"} 0",
            "dredgr_indexer_backoff_seconds{indexer=\"2\"} 300",
            "dredgr_indexer_failing{indexer=\"2\"} 1",
            "dredgr_indexer_failing{indexer=\"1\"} 0",
            "dredgr_indexer_requests_total{indexer=\"1\",event=\"query\",outcome=\"success\"} 3",
            "dredgr_indexer_requests_total{indexer=\"1\",event=\"query\",outcome=\"failure\"} 1",
            "dredgr_indexer_requests_total{indexer=\"2\",event=\"grab\",outcome=\"failure\"} 0",
            "dredgr_indexer_request_duration_seconds_bucket{indexer=\"1\",event=\"query\",le=\"0.05\"} 1",
            "dredgr_indexer_request_duration_seconds_bucket{indexer=\"1\",event=\"query\",le=\"0.25\"} 1",
            "dredgr_indexer_request_duration_seconds_bucket{indexer=\"1\",event=\"query\",le=\"0.5\"} 2",
            "dredgr_indexer_request_duration_seconds_bucket{indexer=\"1\",event=\"query\",le=\"120\"} 3",
            "dredgr_indexer_request_duration_seconds_bucket{indexer=\"1\",event=\"query\",le=\"+Inf\"} 4",
            "dredgr_indexer_request_duration_seconds_sum{indexer=\"1\",event=\"query\"} 295.34",
            "dredgr_indexer_request_duration_seconds_count{indexer=\"1\",event=\"query\"} 4",
            "dredgr_indexer_request_duration_seconds_bucket{indexer=\"2\",event=\"grab\",le=\"1\"} 1",
            "dredgr_history_dropped_total 3",
            "dredgr_http_requests_total 12",
            "dredgr_http_requests_in_flight 1",
            "process_resident_memory_bytes 15000000",
            "dredgr_heap_in_use_bytes 6000000",
            "dredgr_store_cache_bytes 400000",
            "process_start_time_seconds 1700000000",
        ] {
            assert!(has(line), "missing {line:?} in\n{text}");
        }
        assert!(!text.contains("event=\"rss\""), "no RSS entry for a listed indexer");
        assert!(!text.contains("dredgr_heap_free_bytes"), "left out when unknown");
        assert!(!text.contains("indexer=\"9\""));
        assert!(!m.by_indexer.lock().expect("lock").contains_key(&9), "a deleted indexer's counts forgotten");
        assert_eq!(
            text.matches("# TYPE dredgr_indexer_request_duration_seconds histogram").count(),
            1,
            "each family's TYPE once"
        );
    }

    #[test]
    fn memory_is_read_from_the_system() {
        assert!(resident_bytes().is_some_and(|b| b > 1 << 20));
        if let Some((in_use, _)) = heap_bytes() {
            assert!(in_use > 0);
        }
    }
}
