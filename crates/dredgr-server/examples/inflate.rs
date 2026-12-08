//! Decoding a compressed bench page: dredgr's own gzip and zlib decoding
//! (`dredgr_server::decode`) against flate2 on `miniz_oxide` with `crc32fast` (the usual Rust
//! choice), and dredgr's brotli decoder beside `brotli-decompressor` 5.0 and 6.3, on the mock's
//! bench pages compressed as the mock's sites for the compressed-answer bench send them (gzip
//! level 6; brotli quality 5, window 22).
//!
//! `cargo run --release -p dredgr-server --example inflate [-- iterations] [--json] [--disturbed]
//! [--only <part of a decoder's name>] [--page <benchhtml|benchjson|trainhtml>]`,
//! or `cargo xtask decode` (builds it, runs it on one core, hot and disturbed, and logs the
//! rows).
//!
//! `--disturbed`: about 100,000 unpredictable branches run before every timed decode (not timed),
//! so that the decode meets a branch predictor that has not learned its stream. Decoding the same
//! page again and again lets the predictor learn it; in the server a search's other work runs
//! between two decodes, and real pages differ, so the disturbed rows are the ones that match the
//! server.
//!
//! Prints per page and decoder the median and p90 microseconds of one decode and the decoded
//! megabytes per second at the median; with `--json`, one line per page and decoder with every
//! sample. Run nothing else CPU-heavy meanwhile. dredgr's decoders also report the heap one
//! decode takes at its peak (output buffer and decoder state; the compressed input, handed over
//! by value, not counted) and its number of allocations.

#[path = "../../dredgr-mock/src/sites.rs"]
#[allow(dead_code, reason = "a module of the mock, of which this example uses part")]
mod sites;

#[path = "../../dredgr-mock/src/encode.rs"]
#[allow(dead_code, reason = "a module of the mock, of which this example uses part")]
mod encode;

use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::io::Read;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

/// The system allocator, counting: bytes live now, the most live since the last `reset`, and
/// allocations since then.
struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static ALLOCS: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            let live = LIVE.fetch_add(layout.size(), Relaxed) + layout.size();
            PEAK.fetch_max(live, Relaxed);
            ALLOCS.fetch_add(1, Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        LIVE.fetch_sub(layout.size(), Relaxed);
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if !p.is_null() {
            if new_size >= layout.size() {
                let live = LIVE.fetch_add(new_size - layout.size(), Relaxed) + new_size - layout.size();
                PEAK.fetch_max(live, Relaxed);
            } else {
                LIVE.fetch_sub(layout.size() - new_size, Relaxed);
            }
            ALLOCS.fetch_add(1, Relaxed);
        }
        p
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

/// The heap one decode of `body` by `decode` takes at its peak above what was live before it
/// (the output it returns included), and its allocations (reallocations counted).
fn heap_of(body: &[u8], decode: impl Fn(Vec<u8>) -> Vec<u8>) -> (usize, usize) {
    let input = body.to_vec();
    let base = LIVE.load(Relaxed);
    PEAK.store(base, Relaxed);
    ALLOCS.store(0, Relaxed);
    let out = decode(input);
    let (peak, allocs) = (PEAK.load(Relaxed), ALLOCS.load(Relaxed));
    drop(black_box(out));
    // The input is freed inside `decode`: its bytes were live at the start, so the peak above
    // `base` is what decoding added, at least the output.
    (peak - base, allocs)
}

/// About 100,000 branches the predictor cannot learn (`--disturbed`).
fn disturb(x: &mut u64) {
    let mut acc = 0u64;
    for _ in 0..100_000 {
        *x ^= *x << 13;
        *x ^= *x >> 7;
        *x ^= *x << 17;
        let v = black_box(*x);
        if v & 1 == 1 {
            acc = acc.wrapping_add(v);
        } else {
            acc ^= v >> 3;
        }
        if v & 6 == 2 {
            acc = acc.rotate_left(3);
        }
        match (v >> 5) & 7 {
            0 => acc += 1,
            1 => acc ^= 9,
            2 => acc = acc.wrapping_mul(3),
            3 => acc >>= 1,
            4 => acc |= 4,
            _ => acc = acc.wrapping_sub(7),
        }
    }
    black_box(acc);
}

/// One way of decoding, run by [`time`]; returns the decoded size.
type Job<'a> = Box<dyn FnMut() -> usize + 'a>;

fn time(iters: usize, disturbed: bool, mut f: impl FnMut() -> usize) -> Vec<f64> {
    for _ in 0..iters / 10 + 1 {
        black_box(f());
    }
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    (0..iters)
        .map(|_| {
            if disturbed {
                disturb(&mut x);
            }
            let t = Instant::now();
            black_box(f());
            t.elapsed().as_secs_f64() * 1e6
        })
        .collect()
}

/// A brotli stream decoded by `brotli-decompressor`, the output grown ahead, RFC 7932's windows
/// only.
macro_rules! brotli_with {
    ($name:ident, $krate:ident) => {
        fn $name(data: &[u8]) -> Vec<u8> {
            use $krate::{BrotliDecompressStream, BrotliResult, BrotliState, StandardAlloc};
            let mut state =
                BrotliState::new(StandardAlloc::default(), StandardAlloc::default(), StandardAlloc::default());
            state.large_window = false;
            let (mut avail_in, mut in_at, mut total) = (data.len(), 0usize, 0usize);
            let mut out = Vec::new();
            loop {
                let have = out.len();
                let room = data.len().saturating_mul(4).max(have).max(1 << 16);
                out.resize(have + room, 0);
                let (mut avail_out, mut out_at) = (room, have);
                let r = BrotliDecompressStream(
                    &mut avail_in,
                    &mut in_at,
                    data,
                    &mut avail_out,
                    &mut out_at,
                    &mut out,
                    &mut total,
                    &mut state,
                );
                out.truncate(out_at);
                match r {
                    BrotliResult::ResultSuccess => return out,
                    BrotliResult::NeedsMoreOutput => {}
                    _ => panic!("br"),
                }
            }
        }
    };
}
brotli_with!(brotli_5, brotli_decompressor);
brotli_with!(brotli_6, brotli_reference);

fn main() {
    let iters: usize = std::env::args().skip(1).find_map(|a| a.parse().ok()).unwrap_or(2000);
    let json = std::env::args().any(|a| a == "--json");
    let disturbed = std::env::args().any(|a| a == "--disturbed");
    let after = |flag: &str| std::env::args().skip_while(|a| a != flag).nth(1);
    let (only, page) = (after("--only"), after("--page"));
    let pages = [
        ("benchhtml", sites::html_page("benchhtml", 1000, 0..100).into_bytes()),
        ("benchjson", sites::json_page("benchjson", 1000, 0..100).into_bytes()),
        ("trainhtml", sites::html_page_unit3d("trainhtml", 1000, 0..100).into_bytes()),
    ];
    let limit = dredgr_server::transport::MAX_BODY;
    for (name, plain) in &pages {
        if page.as_ref().is_some_and(|p| p != name) {
            continue;
        }
        let gz = encode::gzip(plain);
        let zl = encode::Encoding::Deflate.encode(plain);
        let br = encode::br(plain);
        let raw = encode::Encoding::DeflateRaw.encode(plain);
        if !json {
            println!("{name}: {} bytes; gzip {} bytes, zlib {}, br {}", plain.len(), gz.len(), zl.len(), br.len());
        }
        let ours = |coding: &'static str, body: &[u8]| {
            let mut h = vec![("content-encoding".to_string(), coding.to_string())];
            dredgr_server::decode::decode(&mut h, body.to_vec(), limit).expect("decodes").len()
        };
        assert_eq!(ours("gzip", &gz), plain.len());
        let ours_owned = |coding: &'static str| {
            move |body: Vec<u8>| {
                let mut h = vec![("content-encoding".to_string(), coding.to_string())];
                dredgr_server::decode::decode(&mut h, body, limit).expect("decodes")
            }
        };
        assert_eq!(ours("br", &br), plain.len());
        assert_eq!(brotli_5(&br).len(), plain.len());
        assert_eq!(brotli_6(&br).len(), plain.len());
        let heaps = [
            ("gzip, dredgr", heap_of(&gz, ours_owned("gzip"))),
            ("zlib, dredgr", heap_of(&zl, ours_owned("deflate"))),
            ("br, dredgr", heap_of(&br, ours_owned("br"))),
            ("br, brotli-decompressor (5.0, replaced)", heap_of(&br, |b| brotli_5(&b))),
            ("br, brotli-decompressor 6.3 (the tests' reference)", heap_of(&br, |b| brotli_6(&b))),
        ];
        let rows: Vec<(&str, Job)> = vec![
            ("gzip, dredgr", Box::new(|| ours("gzip", &gz))),
            (
                "gzip, flate2 + miniz_oxide + crc32fast",
                Box::new(|| {
                    let mut out = Vec::with_capacity(plain.len());
                    flate2::read::MultiGzDecoder::new(&gz[..]).read_to_end(&mut out).expect("gzip");
                    out.len()
                }),
            ),
            ("zlib, dredgr", Box::new(|| ours("deflate", &zl))),
            (
                "zlib, miniz_oxide (decompress_to_vec_zlib)",
                Box::new(|| miniz_oxide::inflate::decompress_to_vec_zlib(&zl).expect("zlib").len()),
            ),
            ("br, dredgr", Box::new(|| ours("br", &br))),
            ("br, brotli-decompressor (5.0, replaced)", Box::new(|| brotli_5(&br).len())),
            ("br, brotli-decompressor 6.3 (the tests' reference)", Box::new(|| brotli_6(&br).len())),
            ("raw inflate, dredgr", Box::new(|| dredgr_server::decode::inflate_raw(&raw, limit).expect("raw").len())),
            (
                "raw inflate, miniz_oxide (decompress_to_vec)",
                Box::new(|| miniz_oxide::inflate::decompress_to_vec(&raw).expect("raw").len()),
            ),
            ("CRC-32, dredgr", Box::new(|| dredgr_server::decode::crc32(black_box(plain)) as usize)),
            (
                "CRC-32, crc32fast",
                Box::new(|| {
                    let mut h = flate2::Crc::new();
                    h.update(black_box(plain));
                    h.sum() as usize
                }),
            ),
            ("Adler-32, dredgr", Box::new(|| dredgr_server::decode::adler32(black_box(plain)) as usize)),
        ];
        for (what, job) in rows {
            if only.as_ref().is_some_and(|o| !what.contains(o.as_str())) {
                continue;
            }
            let mut us = time(iters, disturbed, job);
            let heap = heaps.iter().find(|(w, _)| *w == what).map(|(_, h)| *h);
            if json {
                let samples: Vec<String> = us.iter().map(|u| format!("{u:.3}")).collect();
                let heap = heap.map_or(String::new(), |(bytes, allocs)| {
                    format!(",\"peak_heap_bytes\":{bytes},\"allocations\":{allocs}")
                });
                println!(
                    "{{\"page\":\"{name}\",\"decoder\":\"{what}\",\"disturbed\":{disturbed},\"plain_bytes\":{},\"gzip_bytes\":{},\"br_bytes\":{}{heap},\"samples_us\":[{}]}}",
                    plain.len(),
                    gz.len(),
                    br.len(),
                    samples.join(",")
                );
                continue;
            }
            us.sort_by(f64::total_cmp);
            let (p50, p90) = (us[us.len() / 2], us[us.len() * 9 / 10]);
            let heap = heap.map_or(String::new(), |(bytes, allocs)| {
                format!("  heap {:.0} kB in {allocs} allocations", bytes as f64 / 1024.0)
            });
            println!("  {what:<46} p50 {p50:8.1} us  p90 {p90:8.1} us  {:7.0} MB/s{heap}", plain.len() as f64 / p50);
        }
    }
}
