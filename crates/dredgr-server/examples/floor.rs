//! Where the local CPU time of one search goes, without a server or a network: the cost floor
//! that dredgr's speed targets are set from. The bench pages are the mock's own
//! (`dredgr-mock/src/sites.rs`, included as source so the bytes are the ones the bench serves).
//!
//! `cargo run --release -p dredgr-server --example floor [-- iterations]`
//!
//! Stages, each timed alone over the same page:
//! - `scan`: one pass over the page's bytes (a lower bound for anything that reads the page);
//! - `tokenize`: dredgr's tokenizer with a sink that only counts;
//! - `parse`: `html::Document::parse` (tokenizer, tree builder, dredgr's arena, child index);
//!   for the JSON page, `parse (json)`: `json::parse`, the tree built and dropped;
//! - `search`: a whole `SearchRun` over the page (request building, parse, rows, fields,
//!   filters, releases);
//! - `feed`: writing the Torznab feed for the releases, links sealed as the server does;
//! - `search+feed`: both, which is the local work of one search apart from the HTTP layers;
//! - `search cold`, `search+feed cold`: the same with every line of the process's memory flushed
//!   from the caches and the TLBs emptied before each run, what a lone search meets.
//!
//! `FLOOR_STACK=1 floor 10` instead prints the stack lines the search and the feed each write.
//!
//! `FLOOR_CORPUS=all|even|odd` also times the corpus definitions on their L3 pages;
//! `FLOOR_PAGES=none` leaves the other pages out.

mod counters;
mod sampler;

#[path = "../../dredgr-mock/src/sites.rs"]
#[allow(dead_code, reason = "a module of the mock, of which this example uses part")]
mod sites;

use std::hint::black_box;
use std::time::Instant;

use dredgr_engine::date::{Clock, Timestamp};
use dredgr_engine::html::Document;
use dredgr_engine::login::Session;
use dredgr_engine::search::{CompiledDefinition, Config, Query, Response, SearchType, run_blocking};
use dredgr_server::links::LinkKey;
use dredgr_server::torznab::{self, FeedIndexer};
use dredgr_server::tz::LocalZone;

/// Counts allocations, so a stage's allocation count can be printed beside its time.
struct Counting;

static ALLOCS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Every `SAMPLE_EVERY`th allocation records its call stack while `SAMPLING` is on (`FLOOR_SITES=1`).
static SAMPLING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
const SAMPLE_EVERY: u64 = 7;
thread_local! {
    static IN_SAMPLER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static SITES: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn sample_site() {
    IN_SAMPLER.with(|busy| {
        if busy.get() {
            return;
        }
        busy.set(true);
        // Everything the backtrace allocates is freed inside this block, while `busy` is set.
        let site = site_of(&std::backtrace::Backtrace::force_capture());
        SITES.with(|s| s.borrow_mut().push(site));
        busy.set(false);
    });
}

/// The innermost frames of `bt` in dredgr's own source (allocator and std frames skipped), as
/// `function@file:line`; the example's own frames only when there are no others.
fn site_of(bt: &std::backtrace::Backtrace) -> String {
    let bt = bt.to_string();
    let lines: Vec<&str> = bt.lines().map(str::trim).collect();
    let mut frames = Vec::new();
    let mut harness = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if let Some(at) = l.strip_prefix("at ")
            && at.contains("/crates/dredgr-")
        {
            let file = at.rsplit_once("/src/").or_else(|| at.rsplit_once("/examples/")).map_or(at, |(_, f)| f);
            let func = lines[..i]
                .iter()
                .rev()
                .find(|x| !x.starts_with("at "))
                .map_or("", |x| x.split_once(": ").map_or(*x, |(_, f)| f));
            let into = if at.contains("/examples/") { &mut harness } else { &mut frames };
            if into.len() < 6 {
                into.push(format!("{func}@{file}"));
            }
            if frames.len() == 3 {
                frames.truncate(3);
                break;
            }
        }
    }
    if frames.is_empty() {
        // The example's own allocator frames are not the site.
        let after =
            harness.iter().rposition(|f| f.starts_with("alloc@") || f.starts_with("realloc@")).map_or(0, |i| i + 1);
        harness[after..].join(" < ")
    } else {
        frames.join(" < ")
    }
}

fn print_sites(label: &str, f: impl FnOnce()) {
    SITES.with(|s| s.borrow_mut().clear());
    SAMPLING.store(true, std::sync::atomic::Ordering::Relaxed);
    f();
    SAMPLING.store(false, std::sync::atomic::Ordering::Relaxed);
    let sites = SITES.with(|s| std::mem::take(&mut *s.borrow_mut()));
    let mut counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for site in &sites {
        *counts.entry(site.as_str()).or_default() += 1;
    }
    let mut list: Vec<_> = counts.into_iter().collect();
    list.sort_by_key(|e| std::cmp::Reverse(e.1));
    println!("\nallocation sites, {label} (1 in {SAMPLE_EVERY} sampled, {} samples):", sites.len());
    for (site, n) in list.iter().take(25) {
        println!("{:>6}  {site}", n * SAMPLE_EVERY as usize);
    }
}

// Each method out of line: one copy, called from every site, as the server calls glibc's
// `malloc` and `free`. Inlined (with LTO, into every allocation and drop in the engine) the
// probes' checks would make `floor`'s search wider and slower than the server's.
unsafe impl std::alloc::GlobalAlloc for Counting {
    #[inline(never)]
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        let n = ALLOCS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if SAMPLING.load(std::sync::atomic::Ordering::Relaxed) && n.is_multiple_of(SAMPLE_EVERY) {
            sample_site();
        }
        unsafe { std::alloc::System.alloc(layout) }
    }
    #[inline(never)]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        unsafe { std::alloc::System.dealloc(ptr, layout) }
    }
    #[inline(never)]
    unsafe fn realloc(&self, ptr: *mut u8, layout: std::alloc::Layout, new_size: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        unsafe { std::alloc::System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

/// Allocations (and reallocations) one call of `f` makes.
fn allocs(mut f: impl FnMut()) -> u64 {
    let before = ALLOCS.load(std::sync::atomic::Ordering::Relaxed);
    f();
    ALLOCS.load(std::sync::atomic::Ordering::Relaxed) - before
}

/// A sink that only looks at what it is given, for timing dredgr's own tokenizer. It lends the
/// tokenizer attribute storage and empties it after every tag, as a reused buffer.
#[derive(Default)]
struct Count(usize, String, Vec<[dredgr_engine::html::tokenizer::Span; 2]>);

impl dredgr_engine::html::tokenizer::Sink for Count {
    fn start_tag(
        &mut self,
        tag: &mut dredgr_engine::html::tokenizer::Tag<'_>,
    ) -> Option<dredgr_engine::html::tokenizer::State> {
        self.0 += tag.attr_count() + 1;
        self.1.clear();
        self.2.clear();
        None
    }
    fn end_tag(&mut self, _: &mut dredgr_engine::html::tokenizer::Tag<'_>) {
        self.0 += 1;
    }
    fn text(&mut self, t: &str) {
        self.0 += t.len();
    }
    fn comment(&mut self, _: &str) {}
    fn doctype(&mut self, _: dredgr_engine::html::tokenizer::Doctype) {}
    fn eof(&mut self) {}
    fn cdata_allowed(&self) -> bool {
        false
    }
    fn attrs(&mut self) -> dredgr_engine::html::tokenizer::Attrs<'_> {
        dredgr_engine::html::tokenizer::Attrs { text: &mut self.1, spans: &mut self.2 }
    }
}

fn tokenize_dredgr(text: &str) -> usize {
    let mut sink = Count::default();
    dredgr_engine::html::tokenizer::Tokenizer::new(text).run(&mut sink);
    sink.0
}
/// `iters` timed runs of `f`, in microseconds, after a warm-up.
fn time(iters: usize, mut f: impl FnMut()) -> Vec<f64> {
    for _ in 0..iters.div_ceil(10) {
        f();
    }
    (0..iters)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed().as_secs_f64() * 1e6
        })
        .collect()
}

thread_local! {
    /// The page being measured, for the `--json` output.
    static PAGE: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// `--json`: one JSON object per stage on stdout (page, stage, samples in microseconds,
/// allocations), for `cargo xtask floor`, instead of the table.
fn json_mode() -> bool {
    std::env::args().any(|a| a == "--json")
}

fn measure(label: &str, iters: usize, mut f: impl FnMut()) {
    let a = allocs(&mut f);
    let samples = time(iters, f);
    report(label, a, samples);
}

/// One stage's samples, as a JSON line or a table row.
fn report(label: &str, a: u64, samples: Vec<f64>) {
    if json_mode() {
        let page = PAGE.with(|p| p.borrow().clone());
        let list: Vec<String> = samples.iter().map(|v| format!("{v:.3}")).collect();
        println!(
            "{{\"page\":{page:?},\"stage\":{:?},\"allocs\":{a},\"samples_us\":[{}]}}",
            label.trim(),
            list.join(",")
        );
        return;
    }
    let mut v = samples;
    v.sort_by(f64::total_cmp);
    let mean = v.iter().sum::<f64>() / v.len() as f64;
    let (p50, p99) = (v[v.len() / 2], v[v.len() * 99 / 100]);
    println!("{label:<24} p50 {p50:>9.1} us   p99 {p99:>9.1} us   mean {mean:>9.1} us   allocs {a:>6}");
}

/// The distinct compiled field selectors of a definition, in field order.
fn field_selectors(def: &CompiledDefinition) -> Vec<&dredgr_engine::css::Selector> {
    let mut all: Vec<&dredgr_engine::css::Selector> = Vec::new();
    for f in &def.definition.search.fields {
        if let Some(css) = f.selector.selector.as_ref().and_then(|s| s.css())
            && !all.contains(&css)
        {
            all.push(css);
        }
    }
    all
}

/// `FLOOR_HUGETEXT=1` (experiment): the 2 MB-aligned part of this program's code copied
/// onto transparent huge pages and mapped over the original (same bytes, same addresses), so a
/// cold core needs one TLB entry per 2 MB of code instead of one per 4 kB. Needs a build linked
/// with `-z max-page-size=2097152` for a whole huge page to fit. Returns the bytes covered.
/// This program's mapped code, from `/proc/self/maps`.
fn text_range() -> Option<(usize, usize)> {
    let maps = std::fs::read_to_string("/proc/self/maps").ok()?;
    let exe = std::fs::read_link("/proc/self/exe").ok()?;
    let exe = exe.to_str()?;
    let line = maps.lines().find(|l| l.contains(" r-xp ") && l.ends_with(exe))?;
    let (a, b) = line.split_once(' ')?.0.split_once('-')?;
    Some((usize::from_str_radix(a, 16).ok()?, usize::from_str_radix(b, 16).ok()?))
}

fn huge_text() -> Result<usize, String> {
    const H: usize = 2 << 20;
    let maps = std::fs::read_to_string("/proc/self/maps").map_err(|e| e.to_string())?;
    let exe = std::fs::read_link("/proc/self/exe").map_err(|e| e.to_string())?;
    let exe = exe.to_str().ok_or("exe path")?;
    let line = maps.lines().find(|l| l.contains(" r-xp ") && l.ends_with(exe)).ok_or("no text mapping")?;
    let (range, _) = line.split_once(' ').ok_or("maps line")?;
    let (a, b) = range.split_once('-').ok_or("maps range")?;
    let (a, b) = (
        usize::from_str_radix(a, 16).map_err(|e| e.to_string())?,
        usize::from_str_radix(b, 16).map_err(|e| e.to_string())?,
    );
    let (start, end) = ((a + H - 1) & !(H - 1), b & !(H - 1));
    if start >= end {
        return Err(format!("text {a:#x}..{b:#x} holds no whole 2 MB page"));
    }
    let len = end - start;
    // SAFETY: the new mapping holds the same bytes as the code it replaces, mapped over it in
    // one `mremap`; nothing writes to code.
    unsafe {
        let raw = libc::mmap(
            std::ptr::null_mut(),
            len + H,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        );
        if raw == libc::MAP_FAILED {
            return Err("mmap".into());
        }
        let tmp = ((raw as usize + H - 1) & !(H - 1)) as *mut libc::c_void;
        libc::madvise(tmp, len, libc::MADV_HUGEPAGE);
        std::ptr::copy_nonoverlapping(start as *const u8, tmp as *mut u8, len);
        if libc::mprotect(tmp, len, libc::PROT_READ | libc::PROT_EXEC) != 0 {
            return Err("mprotect".into());
        }
        let moved = libc::mremap(tmp, len, len, libc::MREMAP_MAYMOVE | libc::MREMAP_FIXED, start as *mut libc::c_void);
        if moved == libc::MAP_FAILED {
            return Err("mremap".into());
        }
    }
    let smaps = std::fs::read_to_string("/proc/self/smaps").unwrap_or_default();
    let mut huge = 0;
    let mut inside = false;
    for l in smaps.lines() {
        if let Some((r, _)) = l.split_once(' ').filter(|(r, _)| r.contains('-') && !r.ends_with(':')) {
            inside = r.split_once('-').and_then(|(x, _)| usize::from_str_radix(x, 16).ok()) == Some(start);
        } else if inside && let Some(v) = l.strip_prefix("AnonHugePages:") {
            huge = v.trim().trim_end_matches(" kB").trim().parse::<usize>().unwrap_or(0) * 1024;
        }
    }
    Ok(huge)
}

/// Empties the caches and TLBs before a cold search, with the clock kept up: what a
/// search meets on a core that idled while its tracker answered, apart from the host's clock and
/// the branch predictors. Flushes every line of this process's own memory (code, data, heap,
/// stacks) out of every cache level, then touches one line per page of a 64 MB buffer so the TLBs
/// hold none of the search's pages either. `FLOOR_FLUSH_ONLY=<class>` flushes one class of
/// mapping only (code, rodata, data, heap, anon, stack, libs), to see what each adds.
struct Evictor {
    buf: Vec<u64>,
    only: Option<String>,
    exe: String,
}

impl Evictor {
    fn new() -> Evictor {
        let only = std::env::var("FLOOR_FLUSH_ONLY").ok();
        let exe = std::fs::read_link("/proc/self/exe").map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        // Written once with distinct values so every page is backed by its own memory.
        Evictor { buf: (0..(64usize << 20) / 8).map(|i| i as u64).collect(), only, exe }
    }

    fn run(&self) {
        let maps = std::fs::read_to_string("/proc/self/maps").expect("maps");
        self.flush(&maps);
    }

    /// `run` with the mappings read beforehand (`touch` reads them before the search).
    fn flush(&self, maps: &str) {
        let own = self.buf.as_ptr() as usize..self.buf.as_ptr() as usize + self.buf.len() * 8;
        for line in maps.lines() {
            let mut f = line.split_whitespace();
            let (Some(range), Some(perms)) = (f.next(), f.next()) else { continue };
            if !perms.starts_with('r') || line.ends_with("[vsyscall]") || line.contains("[vvar") {
                continue;
            }
            let Some((a, b)) = range.split_once('-') else { continue };
            let (Ok(a), Ok(b)) = (usize::from_str_radix(a, 16), usize::from_str_radix(b, 16)) else { continue };
            // The TLB buffer itself is not the search's memory.
            if a < own.end && b > own.start {
                continue;
            }
            if let Some(only) = &self.only {
                let path = line.split_whitespace().nth(5).unwrap_or("");
                let class = match path {
                    "" => "anon",
                    "[heap]" => "heap",
                    "[stack]" => "stack",
                    p if p == self.exe && perms.contains('x') => "code",
                    p if p == self.exe && perms.contains('w') => "data",
                    p if p == self.exe => "rodata",
                    _ => "libs",
                };
                if class != only {
                    continue;
                }
            }
            for line in (a..b).step_by(64) {
                // SAFETY: `line` lies in a readable mapping of this process; clflush only
                // writes the line back and drops it from the caches.
                unsafe { std::arch::x86_64::_mm_clflush(line as *const u8) };
            }
        }
        // SAFETY: a fence, no memory access of its own.
        unsafe { std::arch::x86_64::_mm_mfence() };
        black_box(self.buf.iter().step_by(512).fold(0u64, |x, v| x ^ v));
    }
}

/// `measure` for a cold search: `n` runs of `f`, each after `evictor` emptied the caches (not
/// timed). Stage names end in ` cold`.
fn measure_cold(label: &str, n: usize, evictor: &Evictor, mut f: impl FnMut()) {
    let a = allocs(&mut f);
    let samples: Vec<f64> = (0..n)
        .map(|_| {
            evictor.run();
            let t = Instant::now();
            f();
            t.elapsed().as_secs_f64() * 1e6
        })
        .collect();
    report(label, a, samples);
}

fn main() {
    if std::env::var("FLOOR_HUGETEXT").as_deref() == Ok("1") {
        match huge_text() {
            Ok(bytes) => println!("code on huge pages: {} kB", bytes / 1024),
            Err(e) => println!("code not moved to huge pages: {e}"),
        }
    }
    let iters: usize = std::env::args().skip(1).find_map(|a| a.parse().ok()).unwrap_or(2000);
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs/");
    // FLOOR_ZONE=host: the host's zone, as the server uses it, instead of UTC.
    let zone = if std::env::var("FLOOR_ZONE").as_deref() == Ok("host") {
        LocalZone::from_host().expect("host zone")
    } else {
        LocalZone::utc()
    };
    let clock = Clock { now: Timestamp(1_794_100_000), zone: &zone };
    let key = LinkKey::from_bytes([7; 32]);
    let query = Query { kind: SearchType::Search, q: Some("mock".into()), ..Query::default() };
    let evictor = Evictor::new();
    let cold_n = (iters / 10).max(50);

    for (name, site, page) in [
        ("dredgrbenchhtml", "benchhtml", sites::html_page("benchhtml", 1000, 0..100)),
        ("dredgrbenchjson", "benchjson", sites::json_page("benchjson", 1000, 0..100)),
        // The second shapes of profile-guided training: UNIT3D's HTML list and API.
        ("dredgrtrainhtml", "trainhtml", sites::html_page_unit3d("trainhtml", 1000, 0..100)),
        (
            "dredgrtrainjson",
            "trainjson",
            sites::json_page_unit3d("trainjson", "http://127.0.0.1:18100/site/trainjson/", 1000, 0..100),
        ),
    ] {
        // `FLOOR_PAGES=bench`: the bench pages only; `train`: the UNIT3D ones only.
        match std::env::var("FLOOR_PAGES").as_deref() {
            Ok("bench") if !name.starts_with("dredgrbench") => continue,
            Ok("train") if !name.starts_with("dredgrtrain") => continue,
            Ok("none") => continue,
            _ => {}
        }
        let text = std::fs::read_to_string(format!("{root}{name}.yml")).expect("definition");
        let def = CompiledDefinition::compile(&text).expect("compiles");
        let base = format!("http://127.0.0.1:18100/site/{site}/");
        let config = Config::new(&def.definition, &base);
        let indexer = FeedIndexer { id: 1, name, privacy: def.definition.privacy, protocol: Default::default() };
        let html = name.ends_with("html");
        let ct = if html { "text/html; charset=utf-8" } else { "application/json" };
        let respond = |_: &dredgr_engine::search::Request| Response {
            status: 200,
            headers: vec![("Content-Type".into(), ct.into())],
            body: page.as_bytes().to_vec(),
        };
        let search = || {
            let mut session = Session::new();
            run_blocking(def.search(&config, &mut session, &query, clock), respond).expect("search succeeds")
        };
        let feed = |releases: &dredgr_engine::release::Releases| {
            let mut body = String::new();
            // As `api::handle` builds them.
            let mut links = dredgr_server::links::FeedLinks::new(
                &key,
                "http://127.0.0.1:9696/1/download",
                1,
                &config.sitelink,
                false,
            );
            torznab::write_feed(&mut body, &indexer, releases, &mut |r, l| links.write(r, l), &zone);
            body
        };

        let releases = search().releases;
        // `FLOOR_STACK=1`: the stack lines each stage writes, then the next page.
        if std::env::var_os("FLOOR_STACK").is_some() {
            let feed_only = || drop(black_box(feed(&releases)));
            let (s, s_kib) = stack_lines(&mut || drop(black_box(search())));
            let (f, f_kib) = stack_lines(&mut { feed_only });
            println!("{name}: stack lines written: search {s} over {s_kib} KiB, feed {f} over {f_kib} KiB");
            continue;
        }
        // `FLOOR_PROFILE=html-search` (or html-tokenize, html-parse, json-search, html-feed, json-feed): sample
        // that stage for about five seconds instead of timing everything.
        if let Ok(stage) = std::env::var("FLOOR_PROFILE") {
            let kind = if html { "html" } else { "json" };
            // `FLOOR_SECONDS`: how long to sample (default 5; longer gives finer self times).
            let seconds: f64 = std::env::var("FLOOR_SECONDS").ok().and_then(|s| s.parse().ok()).unwrap_or(5.0);
            let run_for = |f: &mut dyn FnMut()| {
                let t = Instant::now();
                while t.elapsed().as_secs_f64() < seconds {
                    f();
                }
            };
            match stage.strip_prefix(kind).and_then(|s| s.strip_prefix('-')) {
                Some("search") => sampler::profile(&stage, || run_for(&mut || drop(black_box(search())))),
                Some("tokenize") => sampler::profile(&stage, || {
                    run_for(&mut || {
                        black_box(tokenize_dredgr(black_box(&page)));
                    })
                }),
                Some("parse") => {
                    sampler::profile(&stage, || run_for(&mut || drop(black_box(Document::parse(black_box(&page))))))
                }
                Some("feed") => sampler::profile(&stage, || run_for(&mut || drop(black_box(feed(&releases))))),
                Some("walk") if html => {
                    // The field selectors of every row in one walk per row (`fields, one walk`).
                    let doc = Document::parse(&page);
                    let rows_sel =
                        def.definition.search.rows.selector.as_ref().and_then(|s| s.css()).expect("rows selector");
                    let rows = rows_sel.select_all(&doc, dredgr_engine::html::DOCUMENT);
                    let all = field_selectors(&def);
                    let walk = dredgr_engine::css::FirstEach::new(&all);
                    let mut hits = Vec::new();
                    sampler::profile(&stage, || {
                        run_for(&mut || {
                            for &r in &rows {
                                walk.run(&doc, r, &mut hits);
                                black_box(&hits);
                            }
                        })
                    });
                }
                _ => {}
            }
            continue;
        }
        let out = feed(&releases);
        // `FLOOR_DUMP=<dir>`: write each page's feed there, to look at what the stage writes.
        if let Ok(dir) = std::env::var("FLOOR_DUMP") {
            std::fs::write(format!("{dir}/{name}.xml"), &out).expect("feed written");
        }
        PAGE.with(|p| *p.borrow_mut() = name.to_string());
        if !json_mode() {
            println!(
                "\n{name}: page {} bytes, {} releases, feed {} bytes, {iters} iterations",
                page.len(),
                releases.len(),
                out.len()
            );
        }
        measure("scan", iters, || {
            black_box(black_box(page.as_bytes()).iter().fold(0u8, |a, b| a ^ b));
        });
        if html {
            measure("tokenize (dredgr)", iters, || {
                black_box(tokenize_dredgr(black_box(&page)));
            });
            measure("parse (Document)", iters, || drop(black_box(Document::parse(black_box(&page)))));
            // The selector work of the search, stage by stage, on one parsed page.
            let doc = Document::parse(&page);
            let (n, a, b) = doc.arena_sizes();
            if !json_mode() {
                println!(
                    "  (arena: {n} nodes, {a} attributes, {b} bytes of strings; reserved {}, {}, {})",
                    page.len() / 24 + 16,
                    page.len() / 28 + 16,
                    page.len() / 8 * 7 + 64
                );
            }
            let rows_sel = def.definition.search.rows.selector.as_ref().and_then(|s| s.css()).expect("rows selector");
            let rows = rows_sel.select_all(&doc, dredgr_engine::html::DOCUMENT);
            measure("  rows selector", iters, || {
                drop(black_box(rows_sel.select_all(&doc, dredgr_engine::html::DOCUMENT)))
            });
            // All field selectors in one walk per row, as the search reads rows.
            let all = field_selectors(&def);
            let walk = dredgr_engine::css::FirstEach::new(&all);
            let mut hits = Vec::new();
            measure("  fields, one walk", iters, || {
                for &r in &rows {
                    walk.run(&doc, r, &mut hits);
                    black_box(&hits);
                }
            });
            // The stages below are the bench page's (its fields, its values).
            if name == "dredgrbenchhtml" {
                for f in &def.definition.search.fields {
                    if let Some(css) = f.selector.selector.as_ref().and_then(|s| s.css()) {
                        let label = format!("  field {}", f.name);
                        measure(&label, iters, || {
                            for &r in &rows {
                                black_box(if css.matches(&doc, r, r) { Some(r) } else { css.select_first(&doc, r) });
                            }
                        });
                    }
                    for (k, css) in f.selector.case_css().iter().enumerate() {
                        let label = format!("  case {} #{k}", f.name);
                        measure(&label, iters, || {
                            for &r in &rows {
                                black_box(if css.matches(&doc, r, r) { Some(r) } else { css.select_first(&doc, r) });
                            }
                        });
                    }
                }
                // Each field's filters on its real value from the first row, 100 times (one page).
                struct NoVars;
                impl dredgr_engine::template::Context for NoVars {
                    fn var(
                        &self,
                        _: &dredgr_engine::template::Var,
                    ) -> Result<dredgr_engine::template::Value<'_>, dredgr_engine::template::RenderError>
                    {
                        Err(dredgr_engine::template::RenderError("no variables here".into()))
                    }
                }
                let env = dredgr_engine::filter::Env { ctx: &NoVars, clock, encoding: &dredgr_engine::encoding::UTF8 };
                let mut date_out = String::new();
                for f in &def.definition.search.fields {
                    let (Some(css), false) =
                        (f.selector.selector.as_ref().and_then(|s| s.css()), f.selector.filters.is_empty())
                    else {
                        continue;
                    };
                    let el = if css.matches(&doc, rows[0], rows[0]) {
                        rows[0]
                    } else {
                        css.select_first(&doc, rows[0]).expect("found")
                    };
                    let raw = match &f.selector.attribute {
                        Some(a) => doc.attr(el, a).unwrap_or("").to_string(),
                        None => doc.text(el).trim().to_string(),
                    };
                    let filters: Vec<_> =
                        f.selector.filters.iter().map(|x| x.compiled.clone().expect("compiled")).collect();
                    let out = dredgr_engine::filter::apply_all(&filters, raw.clone(), &env).expect("filters");
                    if f.name == "date" {
                        date_out = out.clone();
                    }
                    if !json_mode() {
                        println!("  ({} filters: {raw:?} -> {out:?})", f.name);
                    }
                    measure(&format!("  filters {} x100", f.name), iters, || {
                        for _ in 0..100 {
                            black_box(dredgr_engine::filter::apply_all(&filters, raw.clone(), &env).expect("filters"));
                        }
                    });
                }
                measure("  release parse_date x100", iters, || {
                    for _ in 0..100 {
                        black_box(dredgr_engine::release::parse_date(black_box(&date_out), &clock).expect("date"));
                    }
                });
                measure("  release parse_size x100", iters, || {
                    for _ in 0..100 {
                        black_box(dredgr_engine::release::parse_size(black_box("2.87 GB")).expect("size"));
                    }
                });
                measure("  resolve_url x100", iters, || {
                    for _ in 0..100 {
                        black_box(dredgr_engine::release::resolve_url(
                            black_box("http://127.0.0.1:18100/site/benchhtml/browse.php?search=mock"),
                            black_box("download.php?id=17"),
                        ));
                    }
                });
                measure("  text of every row", iters, || {
                    for &r in &rows {
                        black_box(doc.text(r));
                    }
                });
            }
        } else {
            // The JSON tree alone (built and dropped), what an arena would replace.
            measure("parse (json)", iters, || {
                drop(black_box(dredgr_engine::json::parse(black_box(&page), &clock).expect("JSON")))
            });
        }
        measure("search", iters, || drop(black_box(search())));
        if name.starts_with("dredgrtrain") {
            // What filters cost the search: the same search without one field's filters, then
            // without any. `search` minus such a row is their cost, roughly: a value left
            // unfiltered can take another path through the fields and templates after it.
            for (i, f) in def.definition.search.fields.iter().enumerate() {
                if f.selector.filters.is_empty() {
                    continue;
                }
                let mut bare = def.clone();
                bare.definition.search.fields[i].selector.filters.clear();
                measure(&format!("search without {} filters", f.name), iters, || {
                    let mut session = Session::new();
                    drop(black_box(
                        run_blocking(bare.search(&config, &mut session, &query, clock), respond).expect("search"),
                    ));
                });
            }
            let mut bare = def.clone();
            for f in &mut bare.definition.search.fields {
                f.selector.filters.clear();
            }
            measure("search without filters", iters, || {
                let mut session = Session::new();
                drop(black_box(
                    run_blocking(bare.search(&config, &mut session, &query, clock), respond).expect("search"),
                ));
            });
        }
        // The same cold: caches and TLBs emptied before every run, as a lone search meets
        // its core after the tracker's 100 ms or more. A standing row, so `floor-ab` judges a
        // change cold as well as warm.
        measure_cold("search cold", cold_n, &evictor, || drop(black_box(search())));
        // The same, spaced as the bench spaces its searches: the core idles between searches,
        // which is what separates `floor` from the server's paced engine stage.
        // `FLOOR_SPIN_US=<n>`: spin that long after the pause, before the timed search, so the
        // core's clock is up again (a host can run an idle core slower for its first fraction of
        // a millisecond of work) and what is left is cold caches alone.
        let spin = std::env::var("FLOOR_SPIN_US")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .map(std::time::Duration::from_micros);
        if let Some(ms) = std::env::var("FLOOR_PACE_MS").ok().and_then(|v| v.parse::<u64>().ok()) {
            let mut samples: Vec<f64> = (0..(iters / 4).max(50))
                .map(|_| {
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                    if let Some(spin) = spin {
                        let s = Instant::now();
                        while s.elapsed() < spin {
                            black_box(0u64);
                        }
                    }
                    let t = Instant::now();
                    drop(black_box(search()));
                    t.elapsed().as_secs_f64() * 1e6
                })
                .collect();
            samples.sort_by(f64::total_cmp);
            let spun = spin.map(|d| format!(", {} us spin", d.as_micros())).unwrap_or_default();
            println!("search, {ms} ms idle before{spun}  p50 {:>9.1} us", samples[samples.len() / 2]);
        }
        // `FLOOR_COUNTERS=1`: hardware counters per search, warm (back to back) and cold
        // (caches emptied as for `search cold`; `FLOOR_COLD_BY=idle`: after `FLOOR_PACE_MS`,
        // default 500 ms, idle and `FLOOR_SPIN_US`, default 1500 us, of spinning so the clock is
        // up): medians of `FLOOR_COLD_N` (default 30) searches each. `FLOOR_COUNTERS=feed`: the
        // same for the feed of the page's releases instead of the search.
        let count_feed = std::env::var("FLOOR_COUNTERS").as_deref() == Ok("feed");
        if count_feed || std::env::var("FLOOR_COUNTERS").as_deref() == Ok("1") {
            let pace = std::time::Duration::from_millis(
                std::env::var("FLOOR_PACE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(500),
            );
            let spin = spin.unwrap_or(std::time::Duration::from_micros(1500));
            let warm_code = (std::env::var("FLOOR_WARM_CODE").as_deref() == Ok("1")).then(text_range).flatten();
            let idle = std::env::var("FLOOR_COLD_BY").as_deref() == Ok("idle");
            let n: usize = std::env::var("FLOOR_COLD_N").ok().and_then(|v| v.parse().ok()).unwrap_or(30);
            for set in counters::SETS {
                let group = match counters::Group::open(set) {
                    Ok(g) => g,
                    Err(e) => {
                        println!("counters unavailable: {e}");
                        break;
                    }
                };
                let run = |cold: bool| -> Vec<Vec<u64>> {
                    let mut rows = Vec::new();
                    while rows.len() < n {
                        if cold && !idle {
                            evictor.run();
                        } else if cold {
                            std::thread::sleep(pace);
                            let s = Instant::now();
                            while s.elapsed() < spin {
                                black_box(0u64);
                            }
                            // `FLOOR_WARM_CODE=1`: read this program's code as data first, which
                            // brings it into the unified L2 and L3, so what stays cold is data.
                            if let Some((a, b)) = warm_code {
                                // SAFETY: reads within this process's own mapped code.
                                let code = unsafe { std::slice::from_raw_parts(a as *const u64, (b - a) / 8) };
                                black_box(code.iter().step_by(8).fold(0u64, |x, v| x ^ v));
                            }
                        }
                        group.start();
                        let t = Instant::now();
                        let r = if count_feed {
                            (None, Some(black_box(feed(&releases))))
                        } else {
                            (Some(black_box(search())), None)
                        };
                        let ns = t.elapsed().as_nanos() as u64;
                        let counts = group.stop();
                        drop(r);
                        rows.extend(counts.map(|mut c| {
                            c.push(ns);
                            c
                        }));
                    }
                    rows
                };
                let warm = run(false);
                let cold = run(true);
                let med = |rows: &[Vec<u64>], i: usize| {
                    let mut v: Vec<u64> = rows.iter().map(|r| r[i]).collect();
                    v.sort_unstable();
                    v[v.len() / 2]
                };
                for (i, name) in set.iter().map(|(n, _)| *n).chain(["wall time, ns"]).enumerate() {
                    let (w, c) = (med(&warm, i), med(&cold, i));
                    println!("  counter {name:<30} warm {w:>9}  cold {c:>9}  (+{})", c.saturating_sub(w));
                }
            }
        }
        measure("feed", iters, || drop(black_box(feed(black_box(&releases)))));
        measure("seal 100 links", iters, || {
            let mut sealer = key.sealer();
            let mut out = String::new();
            for r in releases.iter() {
                out.clear();
                sealer.seal_into(1, &config.sitelink, r.download().unwrap_or(""), &mut out);
                black_box(&out);
            }
        });
        measure("seal 100, new cipher", iters, || {
            for r in releases.iter() {
                black_box(key.seal(1, &config.sitelink, r.download().unwrap_or("")));
            }
        });
        measure("search+feed", iters, || drop(black_box(feed(&search().releases))));
        measure_cold("search+feed cold", cold_n, &evictor, || drop(black_box(feed(&search().releases))));
        if std::env::var_os("FLOOR_SITES").is_some() {
            print_sites(&format!("{name} search"), || drop(black_box(search())));
            print_sites(&format!("{name} feed"), || drop(black_box(feed(&releases))));
        }
    }
    // `FLOOR_CORPUS=all|even|odd`: the corpus's L3 pages too.
    if let Ok(part) = std::env::var("FLOOR_CORPUS") {
        corpus_floor(&part, iters, &key);
    }
}

/// One corpus definition on its L3 page, ready to search: the golden's settings, the session
/// its `rss` case logged in with, the L3 query, and the site's answers to it.
struct CorpusCase {
    def: CompiledDefinition,
    config: Config,
    session: Session,
    query: Query,
    /// The answers in the order the requests are sent (status, headers, body); past the end, the
    /// page with status 200.
    upstream: Vec<Response>,
    page: Response,
    now: i64,
    items: usize,
}

/// `FLOOR_CORPUS`: every upstream definition that reached L3 in `cargo xtask corpus`, on its
/// generated page (`verify/golden/prowlarr-<v>/corpus/<id>/search.json`), as the replay test
/// runs it. `even` and `odd` take every other definition in the order of their directories,
/// the same rule as `TRAIN_CORPUS` of `cargo xtask pgo train corpus`, so a build trained on one
/// half is measured on the other. One sample is one pass over all the part's HTML (or JSON)
/// definitions: the search, and the search with its feed. Run it on a host whose zone is the
/// rig's (Europe/Amsterdam).
fn corpus_floor(part: &str, iters: usize, key: &LinkKey) {
    use serde_json::Value;
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../");
    let pins = std::fs::read_to_string(format!("{root}rig/pins.env")).expect("rig/pins.env");
    let version =
        pins.lines().find_map(|l| l.strip_prefix("PROWLARR_VERSION=")).expect("PROWLARR_VERSION").trim_matches('"');
    let dir = format!("{root}verify/golden/prowlarr-{version}/corpus");
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .expect("corpus goldens")
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
        .collect();
    names.sort();
    let zone = LocalZone::from_host().expect("host zone");
    let pairs = |v: &Value| -> Vec<(String, String)> {
        v.as_array()
            .expect("pairs")
            .iter()
            .map(|kv| (kv[0].as_str().unwrap().to_string(), kv[1].as_str().unwrap().to_string()))
            .collect()
    };
    // A golden body: a text, or `{"latin1": ...}` with one character per byte (a page in a
    // legacy encoding, as xtask's `compare::golden_body` keeps it).
    let body_bytes = |v: &Value| -> Vec<u8> {
        match v.as_str() {
            Some(text) => text.as_bytes().to_vec(),
            None => v["latin1"]
                .as_str()
                .expect("a text or {\"latin1\": ...}")
                .chars()
                .map(|c| u8::try_from(u32::from(c)).expect("latin1 body"))
                .collect(),
        }
    };
    let answer = |r: &Value, page: &Response| -> Response {
        let status = r["status"].as_u64().unwrap_or(200) as u16;
        match r.get("resp_body") {
            Some(body) => Response {
                status,
                headers: r["resp_headers"]
                    .as_array()
                    .map(|h| {
                        h.iter()
                            .filter_map(|kv| Some((kv[0].as_str()?.to_string(), kv[1].as_str()?.to_string())))
                            .collect()
                    })
                    .unwrap_or_default(),
                body: body_bytes(body),
            },
            None => Response { status, headers: page.headers.clone(), body: page.body.clone() },
        }
    };
    // As `compare::query_from` of xtask, which the replay test uses.
    let query_of = |params: &[(String, String)]| -> Query {
        let get = |k: &str| params.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        Query {
            kind: match get("t").as_deref() {
                Some("tvsearch") => SearchType::Tv,
                Some("movie") => SearchType::Movie,
                Some("music") => SearchType::Music,
                Some("book") => SearchType::Book,
                _ => SearchType::Search,
            },
            q: get("q"),
            artist: get("artist"),
            album: get("album"),
            author: get("author"),
            title: get("title"),
            categories: get("cat").map(|c| c.split(',').filter_map(|x| x.parse().ok()).collect()).unwrap_or_default(),
            season: get("season"),
            ep: get("ep"),
            imdbid: get("imdbid"),
            tvdbid: get("tvdbid"),
            tmdbid: get("tmdbid"),
            year: get("year"),
            genre: get("genre"),
            tvmazeid: get("tvmazeid"),
            limit: get("limit").and_then(|v| v.parse().ok()),
            offset: get("offset").and_then(|v| v.parse().ok()),
            ..Query::default()
        }
    };
    let mut html = Vec::new();
    let mut json = Vec::new();
    let mut l3 = 0usize;
    for id in names {
        let Ok(text) = std::fs::read_to_string(format!("{dir}/{id}/search.json")) else { continue };
        let g: Value = serde_json::from_str(&text).expect("golden");
        let Some(case) = g["cases"].as_array().and_then(|c| c.iter().find(|c| c["case"] == "l3-rss")) else { continue };
        l3 += 1;
        let take = match part {
            "even" => (l3 - 1).is_multiple_of(2),
            "odd" => !(l3 - 1).is_multiple_of(2),
            _ => true,
        };
        if !take {
            continue;
        }
        let file = g["file"].as_str().expect("file");
        let source = std::fs::read_to_string(format!("{root}vendor/indexers/definitions/{file}"))
            .expect("upstream definition (rig/fetch.sh definitions)");
        let def = CompiledDefinition::compile(&source).expect("compiles");
        let mut config = Config::new(&def.definition, g["url"].as_str().expect("url"));
        for (k, v) in pairs(&g["settings"]) {
            config.set(&k, &v);
        }
        let l2_page = Response {
            status: 200,
            headers: vec![("Content-Type".into(), g["page"]["content_type"].as_str().expect("type").into())],
            body: body_bytes(&g["page"]["body"]),
        };
        let page = Response {
            status: 200,
            headers: vec![("Content-Type".into(), case["page"]["content_type"].as_str().expect("type").into())],
            body: body_bytes(&case["page"]["body"]),
        };
        // The first case logs in where the definition does, on the recorded answers.
        let first = &g["cases"][0];
        let rec: Vec<Response> =
            first["upstream"].as_array().expect("upstream").iter().map(|r| answer(r, &l2_page)).collect();
        let mut session = Session::new();
        let clock = Clock {
            now: Timestamp(first["now"].as_i64().unwrap_or_else(|| g["now"].as_i64().expect("now"))),
            zone: &zone,
        };
        let mut n = 0;
        let _ = run_blocking(def.search(&config, &mut session, &query_of(&pairs(&first["params"])), clock), |_| {
            n += 1;
            rec.get(n - 1).cloned().unwrap_or_else(|| l2_page.clone())
        });
        let upstream = case["upstream"].as_array().expect("upstream").iter().map(|r| answer(r, &page)).collect();
        let c = CorpusCase {
            query: query_of(&pairs(&case["params"])),
            def,
            config,
            session,
            upstream,
            page,
            now: case["now"].as_i64().expect("now"),
            items: case["items"].as_u64().unwrap_or(0) as usize,
        };
        let releases = corpus_search(&c, &zone).len();
        assert_eq!(releases, c.items, "{id}: dredgr read {releases} releases, Prowlarr {}", c.items);
        if c.def.definition.search.paths.iter().all(|p| p.response == dredgr_engine::definition::ResponseKind::Json) {
            json.push((id, c));
        } else {
            html.push((id, c));
        }
    }
    let n = (iters / 20).max(20);
    for (kind, cases) in [("html", &html), ("json", &json)] {
        PAGE.with(|p| *p.borrow_mut() = format!("corpus-{part}-{kind}"));
        if !json_mode() {
            println!(
                "\ncorpus ({part}), {kind}: {} definitions on their L3 pages, one pass per sample, {n} samples",
                cases.len()
            );
        }
        measure("search", n, || {
            for (_, c) in cases.iter() {
                drop(black_box(corpus_search(c, &zone)));
            }
        });
        measure("search+feed", n, || {
            for (_, c) in cases.iter() {
                let releases = corpus_search(c, &zone);
                let indexer = FeedIndexer {
                    id: 1,
                    name: "corpus",
                    privacy: c.def.definition.privacy,
                    protocol: Default::default(),
                };
                let mut links = dredgr_server::links::FeedLinks::new(
                    key,
                    "http://127.0.0.1:9696/1/download",
                    1,
                    &c.config.sitelink,
                    false,
                );
                let mut body = String::new();
                torznab::write_feed(&mut body, &indexer, &releases, &mut |r, l| links.write(r, l), &zone);
                black_box(body);
            }
        });
    }
}

/// One search of a corpus case, on a copy of its logged-in session.
fn corpus_search(c: &CorpusCase, zone: &LocalZone) -> dredgr_engine::release::Releases {
    let mut session = c.session.clone();
    let clock = Clock { now: Timestamp(c.now), zone };
    let mut n = 0;
    run_blocking(c.def.search(&c.config, &mut session, &c.query, clock), |_| {
        n += 1;
        c.upstream.get(n - 1).cloned().unwrap_or_else(|| c.page.clone())
    })
    .expect("search succeeds")
    .releases
}

/// 64-byte stack lines `f` writes, and how deep (KiB): the 96 KiB below this frame are painted
/// with a pattern first, and lines no longer holding it are counted (FLOOR_STACK).
#[inline(never)]
fn stack_lines(f: &mut dyn FnMut()) -> (usize, usize) {
    const DEPTH: usize = 96 * 1024;
    const PATTERN: u64 = 0xA5C3_5A3C_96E1_1E69;
    let sp: usize;
    // SAFETY: reads the stack pointer only.
    unsafe { std::arch::asm!("mov {}, rsp", out(reg) sp, options(nomem, nostack, preserves_flags)) };
    let top = (sp - 256) & !63;
    let mut a = top - DEPTH;
    while a < top {
        // SAFETY: below the stack pointer, inside the main thread's stack; nothing lives there
        // until `f` is called.
        unsafe { std::ptr::write_volatile(a as *mut u64, PATTERN) };
        a += 8;
    }
    f();
    let (mut lines, mut deepest) = (0, 0);
    let mut line = top - 64;
    while line >= top - DEPTH {
        // SAFETY: as above; this frame lies above `top`.
        if (0..8).any(|w| unsafe { std::ptr::read_volatile((line + w * 8) as *const u64) } != PATTERN) {
            lines += 1;
            deepest = top - line;
        }
        line -= 64;
    }
    (lines, deepest.div_ceil(1024))
}
