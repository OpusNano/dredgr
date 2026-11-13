//! Where the local CPU time of one search goes, without a server or a network: the cost floor of
//! VERIFICATION 3.3 (D-049). The bench pages are the mock's own (`dredgr-mock/src/sites.rs`,
//! included as source so the bytes are the ones the bench serves).
//!
//! `cargo run --release -p dredgr-server --example floor [-- iterations]`
//!
//! Stages, each timed alone over the same page:
//! - `scan`: one pass over the page's bytes (a lower bound for anything that reads the page);
//! - `tokenize`: html5ever's tokenizer with a sink that does nothing (the parse floor of the
//!   parser in use);
//! - `parse`: `html::Document::parse` (tokenizer, tree builder, dredgr's arena, child index);
//!   for the JSON page, `parse (json)`: `json::parse`, the tree built and dropped;
//! - `search`: a whole `SearchRun` over the page (request building, parse, rows, fields,
//!   filters, releases);
//! - `feed`: writing the Torznab feed for the releases, links sealed as the server does;
//! - `search+feed`: both, which is the local work of one search apart from the HTTP layers.

mod counters;
mod sampler;

#[path = "../../dredgr-mock/src/sites.rs"]
#[allow(dead_code)]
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
use html5ever::tendril::StrTendril;
use html5ever::tokenizer::{BufferQueue, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts};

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
        let bt = std::backtrace::Backtrace::force_capture().to_string();
        // The innermost frames in dredgr's own source (allocator and std frames skipped):
        // `function@file:line`.
        let lines: Vec<&str> = bt.lines().map(str::trim).collect();
        let mut frames = Vec::new();
        for (i, l) in lines.iter().enumerate() {
            if let Some(at) = l.strip_prefix("at ")
                && at.contains("/crates/dredgr-")
                && !at.contains("/examples/")
            {
                let file = at.rsplit_once("/src/").map_or(at, |(_, f)| f);
                let func = lines[..i].iter().rev().find(|x| !x.starts_with("at ")).map_or("", |x| x.split_once(": ").map_or(*x, |(_, f)| f));
                frames.push(format!("{func}@{file}"));
                if frames.len() == 3 {
                    break;
                }
            }
        }
        SITES.with(|s| s.borrow_mut().push(frames.join(" < ")));
        busy.set(false);
    });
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

unsafe impl std::alloc::GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        let n = ALLOCS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if SAMPLING.load(std::sync::atomic::Ordering::Relaxed) && n.is_multiple_of(SAMPLE_EVERY) {
            sample_site();
        }
        unsafe { std::alloc::System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        unsafe { std::alloc::System.dealloc(ptr, layout) }
    }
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

struct Nothing;

impl TokenSink for Nothing {
    type Handle = ();
    fn process_token(&self, token: Token, _line: u64) -> TokenSinkResult<()> {
        black_box(&token);
        TokenSinkResult::Continue
    }
}

/// A sink that only looks at what it is given, for timing dredgr's own tokenizer. It lends the
/// tokenizer attribute storage and empties it after every tag, as a reused buffer.
#[derive(Default)]
struct Count(usize, String, Vec<[dredgr_engine::html::tokenizer::Span; 2]>);

impl dredgr_engine::html::tokenizer::Sink for Count {
    fn start_tag(&mut self, tag: &mut dredgr_engine::html::tokenizer::Tag) -> Option<dredgr_engine::html::tokenizer::State> {
        self.0 += tag.attr_count() + 1;
        self.1.clear();
        self.2.clear();
        None
    }
    fn end_tag(&mut self, _: &mut dredgr_engine::html::tokenizer::Tag) {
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

fn tokenize(text: &str) {
    let tok = Tokenizer::new(Nothing, TokenizerOpts::default());
    let queue = BufferQueue::default();
    queue.push_back(StrTendril::from(text));
    let _ = tok.feed(&queue);
    tok.end();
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
    if json_mode() {
        let page = PAGE.with(|p| p.borrow().clone());
        let list: Vec<String> = samples.iter().map(|v| format!("{v:.3}")).collect();
        println!("{{\"page\":{page:?},\"stage\":{:?},\"allocs\":{a},\"samples_us\":[{}]}}", label.trim(), list.join(","));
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
        if let Some(css) = f.selector.selector.as_ref().and_then(|s| s.css.as_ref())
            && !all.contains(&css)
        {
            all.push(css);
        }
    }
    all
}

/// `FLOOR_HUGETEXT=1` (experiment, D-093): the 2 MB-aligned part of this program's code copied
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
    let (a, b) = (usize::from_str_radix(a, 16).map_err(|e| e.to_string())?, usize::from_str_radix(b, 16).map_err(|e| e.to_string())?);
    let (start, end) = ((a + H - 1) & !(H - 1), b & !(H - 1));
    if start >= end {
        return Err(format!("text {a:#x}..{b:#x} holds no whole 2 MB page"));
    }
    let len = end - start;
    // SAFETY: the new mapping holds the same bytes as the code it replaces, mapped over it in
    // one `mremap`; nothing writes to code.
    unsafe {
        let raw = libc::mmap(std::ptr::null_mut(), len + H, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS, -1, 0);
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
    let zone = if std::env::var("FLOOR_ZONE").as_deref() == Ok("host") { LocalZone::from_host().expect("host zone") } else { LocalZone::utc() };
    let clock = Clock { now: Timestamp(1_794_100_000), zone: &zone };
    let key = LinkKey::from_bytes([7; 32]);
    let query = Query { kind: SearchType::Search, q: Some("mock".into()), ..Query::default() };

    for (name, site, page) in [
        ("dredgrbenchhtml", "benchhtml", sites::html_page("benchhtml", 1000, 0..100)),
        ("dredgrbenchjson", "benchjson", sites::json_page("benchjson", 1000, 0..100)),
        // The second shapes of profile-guided training (D-088): UNIT3D's HTML list and API.
        ("dredgrtrainhtml", "trainhtml", sites::html_page_unit3d("trainhtml", 1000, 0..100)),
        ("dredgrtrainjson", "trainjson", sites::json_page_unit3d("trainjson", "http://127.0.0.1:18100/site/trainjson/", 1000, 0..100)),
    ] {
        // `FLOOR_PAGES=bench`: the bench pages only, as before D-088.
        if std::env::var("FLOOR_PAGES").as_deref() == Ok("bench") && !name.starts_with("dredgrbench") {
            continue;
        }
        let text = std::fs::read_to_string(format!("{root}{name}.yml")).expect("definition");
        let def = CompiledDefinition::compile(&text).expect("compiles");
        let base = format!("http://127.0.0.1:18100/site/{site}/");
        let config = Config::new(&def.definition, &base);
        let indexer = FeedIndexer { id: 1, name, privacy: def.definition.privacy };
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
            let mut links = dredgr_server::links::FeedLinks::new(&key, "http://127.0.0.1:9696/1/download", 1, &config.sitelink);
            torznab::write_feed(&mut body, &indexer, releases, &mut |r, l| links.write(r, l), &zone);
            body
        };

        let releases = search().releases;
        // `FLOOR_PROFILE=html-search` (or html-parse, json-search, html-feed, json-feed): sample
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
                Some("parse") => sampler::profile(&stage, || run_for(&mut || drop(black_box(Document::parse(black_box(&page)))))),
                Some("feed") => sampler::profile(&stage, || run_for(&mut || drop(black_box(feed(&releases))))),
                Some("walk") if html => {
                    // The field selectors of every row in one walk per row (`fields, one walk`).
                    let doc = Document::parse(&page);
                    let rows_sel = def.definition.search.rows.selector.as_ref().and_then(|s| s.css.as_ref()).expect("rows selector");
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
            println!("\n{name}: page {} bytes, {} releases, feed {} bytes, {iters} iterations", page.len(), releases.len(), out.len());
        }
        measure("scan", iters, || {
            black_box(black_box(page.as_bytes()).iter().fold(0u8, |a, b| a ^ b));
        });
        if html {
            measure("tokenize (html5ever)", iters, || tokenize(black_box(&page)));
            measure("tokenize (dredgr)", iters, || { black_box(tokenize_dredgr(black_box(&page))); });
            measure("parse (Document)", iters, || drop(black_box(Document::parse(black_box(&page)))));
            // The selector work of the search, stage by stage, on one parsed page.
            let doc = Document::parse(&page);
            let (n, a, b) = doc.arena_sizes();
            if !json_mode() {
                println!("  (arena: {n} nodes, {a} attributes, {b} bytes of strings; reserved {}, {}, {})", page.len() / 24 + 16, page.len() / 28 + 16, page.len() / 4 * 3 + 64);
            }
            let rows_sel = def.definition.search.rows.selector.as_ref().and_then(|s| s.css.as_ref()).expect("rows selector");
            let rows = rows_sel.select_all(&doc, dredgr_engine::html::DOCUMENT);
            measure("  rows selector", iters, || drop(black_box(rows_sel.select_all(&doc, dredgr_engine::html::DOCUMENT))));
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
                if let Some(css) = f.selector.selector.as_ref().and_then(|s| s.css.as_ref()) {
                    let label = format!("  field {}", f.name);
                    measure(&label, iters, || {
                        for &r in &rows {
                            black_box(if css.matches(&doc, r, r) { Some(r) } else { css.select_first(&doc, r) });
                        }
                    });
                }
                for (k, css) in f.selector.case_css.iter().enumerate() {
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
                fn var(&self, _: &dredgr_engine::template::Var) -> Result<dredgr_engine::template::Value<'_>, dredgr_engine::template::RenderError> {
                    Err(dredgr_engine::template::RenderError("no variables here".into()))
                }
            }
            let env = dredgr_engine::filter::Env { ctx: &NoVars, clock };
            let mut date_out = String::new();
            for f in &def.definition.search.fields {
                let (Some(css), false) = (f.selector.selector.as_ref().and_then(|s| s.css.as_ref()), f.selector.filters.is_empty()) else { continue };
                let el = if css.matches(&doc, rows[0], rows[0]) { rows[0] } else { css.select_first(&doc, rows[0]).expect("found") };
                let raw = match &f.selector.attribute {
                    Some(a) => doc.attr(el, a).unwrap_or("").to_string(),
                    None => doc.text(el).trim().to_string(),
                };
                let filters: Vec<_> = f.selector.filters.iter().map(|x| x.compiled.clone().expect("compiled")).collect();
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
                    black_box(dredgr_engine::release::resolve_url(black_box("http://127.0.0.1:18100/site/benchhtml/browse.php?search=mock"), black_box("download.php?id=17")));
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
            measure("parse (json)", iters, || drop(black_box(dredgr_engine::json::parse(black_box(&page), &clock).expect("JSON"))));
        }
        measure("search", iters, || drop(black_box(search())));
        // The same with the caches emptied first (8 MB written before every run, not timed), as
        // a server meets a page after other searches ran on its core.
        if std::env::var_os("FLOOR_COLD").is_some() {
            let mut junk = vec![0u8; 8 << 20];
            let mut samples: Vec<f64> = (0..iters / 4)
                .map(|i| {
                    junk.iter_mut().step_by(64).for_each(|b| *b = b.wrapping_add(i as u8));
                    black_box(&junk);
                    let t = Instant::now();
                    drop(black_box(search()));
                    t.elapsed().as_secs_f64() * 1e6
                })
                .collect();
            samples.sort_by(f64::total_cmp);
            println!("search, caches emptied   p50 {:>9.1} us", samples[samples.len() / 2]);
        }
        // The same paced as the bench's B rows: the core idles between searches (session 13,
        // D-076), which is what separates `floor` from the server's paced engine stage.
        // `FLOOR_SPIN_US=<n>`: spin that long after the pause, before the timed search, so the
        // core's clock is up again (this VM's host runs an idle core at a third of its speed for
        // the first 0.25 to 0.7 ms of work, D-093) and what is left is cold caches alone.
        let spin = std::env::var("FLOOR_SPIN_US").ok().and_then(|v| v.parse::<u64>().ok()).map(std::time::Duration::from_micros);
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
        // `FLOOR_COUNTERS=1`: hardware counters per search (D-094), warm (back to back) and cold
        // (after `FLOOR_PACE_MS`, default 500 ms, idle and `FLOOR_SPIN_US`, default 1500 us, of
        // spinning so the clock is up): medians of `FLOOR_COLD_N` (default 30) searches each.
        if std::env::var("FLOOR_COUNTERS").as_deref() == Ok("1") {
            let pace = std::time::Duration::from_millis(std::env::var("FLOOR_PACE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(500));
            let spin = spin.unwrap_or(std::time::Duration::from_micros(1500));
            let warm_code = (std::env::var("FLOOR_WARM_CODE").as_deref() == Ok("1")).then(text_range).flatten();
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
                        if cold {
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
                        let r = black_box(search());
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
        if std::env::var_os("FLOOR_SITES").is_some() {
            print_sites(&format!("{name} search"), || drop(black_box(search())));
            print_sites(&format!("{name} feed"), || drop(black_box(feed(&releases))));
        }
    }
}
