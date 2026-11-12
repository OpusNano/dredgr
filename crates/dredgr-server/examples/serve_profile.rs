//! Where the server's CPU goes around the engine: the real request path (`api::handle`, hyper,
//! the transport, the engine, the feed writer) in this process, against `dredgr-mock`, with
//! sequential searches from a plain HTTP client, under the sampling profiler of `sampler/`.
//!
//! Only inside the rig (it runs dredgr and talks to the mock on 127.0.3.x):
//! ```text
//! CARGO_TARGET_DIR=target/prof RUSTFLAGS="-C force-frame-pointers=yes" \
//!     cargo build --release -p dredgr-mock -p dredgr-server --example serve_profile
//! rig/in.sh target/prof/release/examples/serve_profile html 20
//! ```
//! Arguments: `html` or `json`, and seconds of load. 250 sites on their own loopback addresses,
//! so the 2 s host spacing allows 125 searches a second.

mod sampler;

use std::collections::HashMap;
use std::io::{Read as _, Write as _};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dredgr_server::api::{self, State};
use dredgr_server::config::IndexerConfig;
use dredgr_server::indexer::Indexer;
use dredgr_server::links::LinkKey;
use dredgr_server::transport::HostQueue;
use dredgr_server::tz::LocalZone;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;

/// Counts allocations of the whole process; with `SERVE_SITES=1`, one in `SAMPLE_EVERY` (drawn
/// at random) records where it came from (the innermost frames outside the allocator and std).
struct Counting;

static ALLOCS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static SAMPLING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static ALLOC_SITES: std::sync::Mutex<Option<HashMap<String, usize>>> = std::sync::Mutex::new(None);
const SAMPLE_EVERY: u64 = 13;
thread_local! {
    static IN_SAMPLER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static RNG: std::cell::Cell<u64> = const { std::cell::Cell::new(0x9E37_79B9_7F4A_7C15) };
}

fn sample_site() {
    let _ = IN_SAMPLER.try_with(|busy| {
        if busy.get() {
            return;
        }
        busy.set(true);
        let bt = std::backtrace::Backtrace::force_capture().to_string();
        let lines: Vec<&str> = bt.lines().map(str::trim).collect();
        let mut frames = Vec::new();
        for (i, l) in lines.iter().enumerate() {
            let Some(at) = l.strip_prefix("at ") else { continue };
            if at.contains("/rustc/") || at.contains("serve_profile.rs") {
                continue;
            }
            let file = at.rsplit_once("/src/").map_or(at, |(_, f)| f);
            let func = lines[..i].iter().rev().find(|x| !x.starts_with("at ")).map_or("", |x| x.split_once(": ").map_or(*x, |(_, f)| f));
            let func = func.rsplit("::").take(2).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("::");
            frames.push(format!("{func}@{file}"));
            if frames.len() == 3 {
                break;
            }
        }
        if let Ok(mut m) = ALLOC_SITES.lock() {
            *m.get_or_insert_with(HashMap::new).entry(frames.join(" < ")).or_default() += 1;
        }
        busy.set(false);
    });
}

unsafe impl std::alloc::GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        // The sampler's own allocations are not counted; which allocation is sampled is drawn
        // at random per thread, so a regular pattern of allocations cannot alias with it.
        if !IN_SAMPLER.try_with(std::cell::Cell::get).unwrap_or(true) {
            ALLOCS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if SAMPLING.load(std::sync::atomic::Ordering::Relaxed) && RNG.with(|r| {
                let mut x = r.get();
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                r.set(x);
                x.is_multiple_of(SAMPLE_EVERY)
            }) {
                sample_site();
            }
        }
        unsafe { std::alloc::System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        unsafe { std::alloc::System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: std::alloc::Layout, new_size: usize) -> *mut u8 {
        if !IN_SAMPLER.try_with(std::cell::Cell::get).unwrap_or(true) {
            ALLOCS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        unsafe { std::alloc::System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

const SITES: usize = 250;
const MOCK_PORT: u16 = 18100;
const PORT: u16 = 18299;
const KEY: &str = "profilekey";

fn main() {
    assert_eq!(std::env::var("DREDGR_CONTAINED").as_deref(), Ok("1"), "run inside the rig: rig/in.sh ...");
    // As `dredgr` starts (D-077); SERVE_GLIBC_DEFAULTS=1 keeps glibc's defaults, for comparison.
    if std::env::var_os("SERVE_GLIBC_DEFAULTS").is_none() {
        dredgr_server::alloc::tune();
    }
    let kind = std::env::args().nth(1).unwrap_or_else(|| "html".into());
    let secs: u64 = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(20);
    let root = std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
    let dir = std::env::temp_dir().join(format!("dredgr-serve-profile-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");

    // `SERVE_BURST=n`: n client threads search n indexers at once, as the bench's D rows do
    // (sites answer after 200 ms), instead of one search after another. Kind `mix` alternates
    // HTML and JSON indexers.
    let burst: usize = std::env::var("SERVE_BURST").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    let kind_of = |i: usize| -> &str {
        match kind.as_str() {
            "mix" => if i.is_multiple_of(2) { "html" } else { "json" },
            k => k,
        }
    };
    let latency = if burst > 0 { 200 } else { 0 };
    // The mock, with one site per indexer.
    let sites: serde_json::Map<String, serde_json::Value> =
        (0..SITES).map(|i| (format!("{}{i}", kind_of(i)), serde_json::json!({"kind": kind_of(i), "total": 100, "latency_ms": latency}))).collect();
    let sites_file = dir.join("sites.json");
    std::fs::write(&sites_file, serde_json::Value::Object(sites).to_string()).expect("sites file");
    let mock_bin = root.join("target/prof/release/dredgr-mock");
    let mock_bin = if mock_bin.exists() { mock_bin } else { root.join("target/release/dredgr-mock") };
    let mut mock = std::process::Command::new(mock_bin)
        .args(["--listen", &format!("0.0.0.0:{MOCK_PORT}"), "--sites", sites_file.to_str().expect("path")])
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("start dredgr-mock");
    std::thread::sleep(Duration::from_millis(300));

    // Only the server's threads are sampled, each by its own timer (D-086).
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(4).on_thread_start(sampler::sample_this_thread).enable_all().build().expect("runtime");
    let indexers: HashMap<u32, Arc<Indexer>> = (0..SITES)
        .map(|i| {
            let id = i as u32 + 1;
            let cfg = IndexerConfig {
                id,
                name: format!("{}{i}", kind_of(i)),
                definition: root.join(format!("rig/defs/dredgrbench{}.yml", kind_of(i))),
                base_url: format!("http://127.0.3.{}:{MOCK_PORT}/site/{}{i}/", i + 1, kind_of(i)),
                settings: Vec::new(),
                request_timeout_s: None,
            };
            (id, Arc::new(Indexer::new(cfg)))
        })
        .collect();
    let state = Arc::new(State {
        api_key: KEY.into(),
        url_base: String::new(),
        deadline: Duration::from_secs(30),
        indexers,
        hosts: HostQueue::default(),
        zone: LocalZone::utc(),
        links: LinkKey::from_bytes([7; 32]),
    });
    let st = Arc::clone(&state);
    runtime.spawn(async move {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", PORT)).await.expect("bind");
        loop {
            let (stream, _) = listener.accept().await.expect("accept");
            let _ = stream.set_nodelay(true);
            let state = Arc::clone(&st);
            tokio::spawn(async move {
                let service = service_fn(move |req| {
                    let state = Arc::clone(&state);
                    async move { Ok::<_, std::convert::Infallible>(api::handle(state, req).await) }
                });
                let _ = http1::Builder::new().keep_alive(true).serve_connection(TokioIo::new(stream), service).await;
            });
        }
    });
    std::thread::sleep(Duration::from_millis(200));

    let mut conn = std::net::TcpStream::connect(("127.0.0.1", PORT)).expect("connect");
    conn.set_nodelay(true).expect("nodelay");
    let mut search = |id: usize, q: &str| -> usize {
        let req = format!("GET /{id}/api?t=search&q={q}&apikey={KEY} HTTP/1.1\r\nHost: 127.0.0.1:{PORT}\r\n\r\n");
        conn.write_all(req.as_bytes()).expect("write");
        read_response(&mut conn)
    };
    // Warm up: every indexer compiles its definition and opens its connection.
    for i in 1..=SITES {
        assert!(search(i, "warm") > 10_000, "indexer {i}: short answer");
    }
    std::thread::sleep(Duration::from_millis(2100));
    let mut n = 0usize;
    let t = Instant::now();
    let allocs_before = ALLOCS.load(std::sync::atomic::Ordering::Relaxed);
    let faults_before = minor_faults();
    let threads_before = faults_by_thread();
    let cpu_before = cpu_by_thread();
    let process_before = process_cpu_us();
    if let Some(groups) = SITES.checked_div(burst) {
        // One client thread and connection per indexer slot; each round, every thread searches
        // its indexer of the current group at once. Groups take turns, so an indexer is asked
        // at most every 2.1 s.
        let barrier = Arc::new(std::sync::Barrier::new(burst + 1));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let round = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let threads: Vec<_> = (0..burst)
            .map(|k| {
                let (barrier, stop, round) = (Arc::clone(&barrier), Arc::clone(&stop), Arc::clone(&round));
                std::thread::spawn(move || {
                    let mut conn = std::net::TcpStream::connect(("127.0.0.1", PORT)).expect("connect");
                    conn.set_nodelay(true).expect("nodelay");
                    loop {
                        barrier.wait();
                        if stop.load(std::sync::atomic::Ordering::Relaxed) {
                            return;
                        }
                        let r = round.load(std::sync::atomic::Ordering::Relaxed);
                        let id = (r % groups) * burst + k + 1;
                        let req = format!("GET /{id}/api?t=search&q=b{r}x{k}&apikey={KEY} HTTP/1.1\r\nHost: 127.0.0.1:{PORT}\r\n\r\n");
                        conn.write_all(req.as_bytes()).expect("write");
                        read_response(&mut conn);
                        barrier.wait();
                    }
                })
            })
            .collect();
        let mut rounds = 0;
        let mut walls = Vec::new();
        // `SERVE_GAP_MS=n`: idle n ms before every burst, as the bench's D rows do (about 1 to 2 s
        // between bursts), instead of the groups' bursts back to back (D-086).
        let gap = std::env::var("SERVE_GAP_MS").ok().and_then(|v| v.parse().ok()).map(Duration::from_millis);
        sampler::profile(&format!("server, {kind} bursts of {burst}"), || {
            while t.elapsed().as_secs() < secs {
                round.store(rounds, std::sync::atomic::Ordering::Relaxed);
                if let Some(gap) = gap {
                    std::thread::sleep(gap);
                }
                let w = Instant::now();
                barrier.wait();
                barrier.wait();
                walls.push(w.elapsed().as_secs_f64() * 1000.0);
                rounds += 1;
                n += burst;
                if rounds % groups == 0 {
                    std::thread::sleep(Duration::from_millis(2100));
                }
            }
        });
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        barrier.wait();
        for th in threads {
            let _ = th.join();
        }
        walls.sort_by(f64::total_cmp);
        eprintln!("{rounds} bursts, wall p50 {:.1} ms", walls[walls.len() / 2]);
    } else if std::env::var("SERVE_SITES").is_ok() {
        // Where allocations come from instead of a CPU profile (the backtraces are slow).
        SAMPLING.store(true, std::sync::atomic::Ordering::Relaxed);
        let mut i = 0;
        while t.elapsed().as_secs() < secs {
            i = i % SITES + 1;
            search(i, &format!("q{n}"));
            n += 1;
            if i == SITES {
                std::thread::sleep(Duration::from_millis(2100));
            }
        }
        SAMPLING.store(false, std::sync::atomic::Ordering::Relaxed);
        let sites = ALLOC_SITES.lock().expect("sites").take().unwrap_or_default();
        let mut list: Vec<_> = sites.into_iter().collect();
        list.sort_by_key(|e| std::cmp::Reverse(e.1));
        println!("\nallocation sites per search (1 in {SAMPLE_EVERY} sampled at random; the client's own included):");
        for (site, c) in list.iter().take(40) {
            println!("{:>8.1}  {site}", (*c as u64 * SAMPLE_EVERY) as f64 / n as f64);
        }
    } else {
    sampler::profile(&format!("server, {kind} searches"), || {
        let mut i = 0;
        while t.elapsed().as_secs() < secs {
            i = i % SITES + 1;
            // A search per indexer at most every 2.1 s, as the bench does.
            search(i, &format!("q{n}"));
            n += 1;
            if i == SITES {
                std::thread::sleep(Duration::from_millis(2100));
            }
        }
    });
    }
    let faults = minor_faults() - faults_before;
    eprintln!("{:.1} minor page faults per search", faults as f64 / n.max(1) as f64);
    // Which threads took them: the runtime's workers are the server, the rest the clients.
    let after = faults_by_thread();
    let delta: Vec<String> = after.iter().map(|(k, v)| format!("{k} {:.1}", (v - threads_before.get(k).copied().unwrap_or(0)) as f64 / n.max(1) as f64)).collect();
    eprintln!("minor faults per search by thread: {}", delta.join(", "));
    // Exact CPU per thread name (the scheduler's run time, ns), to check the sampler's count
    // against: the runtime's workers are the server, unnamed threads the clients (D-086).
    let cpu_after = cpu_by_thread();
    let per = if burst > 0 { burst } else { 1 };
    let cpu: Vec<String> = cpu_after
        .iter()
        .map(|(k, v)| format!("{k} {:.2} ms", (v - cpu_before.get(k).copied().unwrap_or(0)) as f64 / 1e6 / (n.max(1) / per) as f64))
        .collect();
    eprintln!("CPU per {} by thread (scheduler run time): {}", if burst > 0 { "burst" } else { "search" }, cpu.join(", "));
    eprintln!("process CPU (getrusage, exited client threads included): {:.2} ms per {}", (process_cpu_us() - process_before) as f64 / 1e3 / (n.max(1) / per) as f64, if burst > 0 { "burst" } else { "search" });
    let allocs = ALLOCS.load(std::sync::atomic::Ordering::Relaxed) - allocs_before;
    eprintln!("{n} searches in {:.1} s, {:.0} allocations per search (the client's included)", t.elapsed().as_secs_f64(), allocs as f64 / n as f64);
    let _ = mock.kill();
    let _ = mock.wait();
    let _ = std::fs::remove_dir_all(&dir);
}

/// One HTTP/1.1 response with `content-length`; returns the body length.
fn read_response(conn: &mut std::net::TcpStream) -> usize {
    let mut buf = Vec::with_capacity(256 * 1024);
    let mut chunk = [0u8; 65536];
    loop {
        let n = conn.read(&mut chunk).expect("read");
        assert!(n > 0, "connection closed");
        let from = buf.len().saturating_sub(3);
        buf.extend_from_slice(&chunk[..n]);
        if let Some(end) = buf[from..].windows(4).position(|w| w == b"\r\n\r\n").map(|e| e + from) {
            let head = String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase();
            let len: usize = head.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse().ok()).expect("content-length");
            while buf.len() < end + 4 + len {
                let n = conn.read(&mut chunk).expect("read");
                assert!(n > 0, "connection closed");
                buf.extend_from_slice(&chunk[..n]);
            }
            return len;
        }
    }
}

/// Minor page faults of this process so far (memory the kernel had to map on first touch).
fn minor_faults() -> i64 {
    // SAFETY: `getrusage` fills the struct it is given.
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    u.ru_minflt
}

/// User and system CPU of this process so far, microseconds.
fn process_cpu_us() -> i64 {
    // SAFETY: `getrusage` fills the struct it is given.
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    let us = |t: libc::timeval| t.tv_sec * 1_000_000 + t.tv_usec;
    us(u.ru_utime) + us(u.ru_stime)
}

/// Run time per thread name in ns (`schedstat`'s first field), summed over live threads.
fn cpu_by_thread() -> std::collections::BTreeMap<String, u64> {
    let mut per = std::collections::BTreeMap::new();
    if let Ok(dir) = std::fs::read_dir("/proc/self/task") {
        for t in dir.flatten() {
            let name = std::fs::read_to_string(t.path().join("comm")).unwrap_or_default().trim().to_string();
            let Ok(sched) = std::fs::read_to_string(t.path().join("schedstat")) else { continue };
            let ns: u64 = sched.split(' ').next().and_then(|v| v.parse().ok()).unwrap_or(0);
            *per.entry(name).or_default() += ns;
        }
    }
    per
}

/// Minor page faults per thread name, summed over live threads.
fn faults_by_thread() -> std::collections::BTreeMap<String, u64> {
    let mut per = std::collections::BTreeMap::new();
    if let Ok(dir) = std::fs::read_dir("/proc/self/task") {
        for t in dir.flatten() {
            let Ok(stat) = std::fs::read_to_string(t.path().join("stat")) else { continue };
            let Some((name, rest)) = stat.split_once(") ") else { continue };
            let name = name.rsplit_once('(').map_or("", |(_, n)| n).to_string();
            let minflt: u64 = rest.split(' ').nth(7).and_then(|v| v.parse().ok()).unwrap_or(0);
            *per.entry(name).or_default() += minflt;
        }
    }
    per
}
