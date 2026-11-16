//! Decoding a compressed bench page (Z-b, D-154): dredgr's own gzip and zlib decoding
//! (`dredgr_server::decode`) against flate2 on `miniz_oxide` with `crc32fast` (the usual Rust
//! choice), and the brotli decoder, on the mock's bench pages compressed as the mock's D9 sites
//! send them (gzip level 6; brotli quality 5, window 22).
//!
//! `cargo run --release -p dredgr-server --example inflate [-- iterations] [--json]`, or
//! `cargo xtask decode` (builds it, runs it on one core and logs the rows `L-decode-*`).
//!
//! Prints per page and decoder the median and p90 microseconds of one decode and the decoded
//! megabytes per second at the median; with `--json`, one line per page and decoder with every
//! sample. Run nothing else CPU-heavy meanwhile.

#[path = "../../dredgr-mock/src/sites.rs"]
#[allow(dead_code)]
mod sites;

#[path = "../../dredgr-mock/src/encode.rs"]
#[allow(dead_code)]
mod encode;

use std::hint::black_box;
use std::io::Read;
use std::time::Instant;

fn time(iters: usize, mut f: impl FnMut() -> usize) -> Vec<f64> {
    for _ in 0..iters / 10 + 1 {
        black_box(f());
    }
    (0..iters)
        .map(|_| {
            let t = Instant::now();
            black_box(f());
            t.elapsed().as_secs_f64() * 1e6
        })
        .collect()
}

fn main() {
    let iters: usize = std::env::args().skip(1).find_map(|a| a.parse().ok()).unwrap_or(2000);
    let json = std::env::args().any(|a| a == "--json");
    let pages = [
        ("benchhtml", sites::html_page("benchhtml", 1000, 0..100).into_bytes()),
        ("benchjson", sites::json_page("benchjson", 1000, 0..100).into_bytes()),
        ("trainhtml", sites::html_page_unit3d("trainhtml", 1000, 0..100).into_bytes()),
    ];
    let limit = dredgr_server::transport::MAX_BODY;
    for (name, plain) in &pages {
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
        let rows: Vec<(&str, Vec<f64>)> = vec![
            ("gzip, dredgr", time(iters, || ours("gzip", &gz))),
            ("gzip, flate2 + miniz_oxide + crc32fast", time(iters, || {
                let mut out = Vec::with_capacity(plain.len());
                flate2::read::MultiGzDecoder::new(&gz[..]).read_to_end(&mut out).expect("gzip");
                out.len()
            })),
            ("zlib, dredgr", time(iters, || ours("deflate", &zl))),
            ("zlib, miniz_oxide (decompress_to_vec_zlib)", time(iters, || miniz_oxide::inflate::decompress_to_vec_zlib(&zl).expect("zlib").len())),
            ("br, brotli-decompressor", time(iters, || ours("br", &br))),
            ("raw inflate, dredgr", time(iters, || dredgr_server::decode::inflate_raw(&raw, limit).expect("raw").len())),
            ("raw inflate, miniz_oxide (decompress_to_vec)", time(iters, || miniz_oxide::inflate::decompress_to_vec(&raw).expect("raw").len())),
            ("CRC-32, dredgr", time(iters, || dredgr_server::decode::crc32(black_box(plain)) as usize)),
            ("CRC-32, crc32fast", time(iters, || {
                let mut h = flate2::Crc::new();
                h.update(black_box(plain));
                h.sum() as usize
            })),
            ("Adler-32, dredgr", time(iters, || dredgr_server::decode::adler32(black_box(plain)) as usize)),
        ];
        for (what, mut us) in rows {
            if json {
                let samples: Vec<String> = us.iter().map(|u| format!("{u:.3}")).collect();
                println!("{{\"page\":\"{name}\",\"decoder\":\"{what}\",\"plain_bytes\":{},\"gzip_bytes\":{},\"br_bytes\":{},\"samples_us\":[{}]}}", plain.len(), gz.len(), br.len(), samples.join(","));
                continue;
            }
            us.sort_by(f64::total_cmp);
            let (p50, p90) = (us[us.len() / 2], us[us.len() * 9 / 10]);
            println!("  {what:<46} p50 {p50:8.1} us  p90 {p90:8.1} us  {:7.0} MB/s", plain.len() as f64 / p50);
        }
    }
}
