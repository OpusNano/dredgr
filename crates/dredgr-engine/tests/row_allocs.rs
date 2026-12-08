//! Allocator calls per row of an HTML search. A test binary of its own: the counting allocator
//! sees every thread, so no other test may run meanwhile.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use dredgr_engine::date::{Clock, Timestamp, UTC};
use dredgr_engine::login::Session;
use dredgr_engine::release::Release;
use dredgr_engine::search::{CompiledDefinition, Config, Query, Response, run_blocking};

struct Counting;

static CALLS: AtomicU64 = AtomicU64::new(0);

// SAFETY: every call is passed on to `System` unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        CALLS.fetch_add(1, Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        CALLS.fetch_add(1, Relaxed);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

const SITE: &str = "http://127.0.0.1:18100/site/benchhtml/";

/// The bench HTML definition plus a field that reads other fields back (`.Result`), so that
/// values are also given Prowlarr's form of them.
fn definition() -> CompiledDefinition {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs/dredgrbenchhtml.yml"))
        .expect("bench definition");
    let text = text.replace("    uploadvolumefactor:\n", "    description:\n      text: \"{{ .Result.size }} {{ .Result.date }} {{ .Result.title }}\"\n    uploadvolumefactor:\n");
    assert!(text.contains("description:"), "the field was added");
    CompiledDefinition::compile(&text).expect("compiles")
}

/// Rows in the shape of `dredgr-mock`'s HTML site, their texts of varied lengths.
fn page(rows: usize) -> String {
    let mut s =
        String::from("<!DOCTYPE html><html><head><title>t</title></head><body><table id=\"torrents\"><tbody>\n");
    for i in 1..=rows {
        let title = format!(
            "Mock.Release.{i:04}.S01E{:02}{}.1080p.WEB-DL.DDP5.1.H.264-MOCK",
            i % 30,
            ".Extended".repeat(i % 3)
        );
        let free = if i % 5 == 0 { "<img class=\"pro_free\" src=\"pic/trans.gif\">" } else { "" };
        s.push_str(&format!(
            "<tr class=\"torrent\"><td><a href=\"browse.php?cat={cat}\"><img></a></td>\
             <td><a title=\"{title}\" href=\"details.php?id={i}&amp;hit=1\"><b>{title}</b></a> {free}</td>\
             <td><a href=\"download.php?id={i}\">dl</a></td><td class=\"files\">{files}</td>\
             <td class=\"added\"><span title=\"2024-11-0{day} 1{h}:2{m}:00\">x</span></td>\
             <td class=\"size\">{size}.{frac} {unit}</td><td class=\"snatched\">{grabs}</td>\
             <td class=\"seeders\">{seeders}</td><td class=\"leechers\">{leechers}</td></tr>\n",
            cat = 1 + i % 2,
            files = 1 + i % 40,
            day = 1 + i % 9,
            h = i % 10,
            m = i % 10,
            size = 1 + i % 900,
            frac = i % 100,
            unit = ["MB", "GB", "KB"][i % 3],
            grabs = i * 37 % 10_000,
            seeders = i * 7 % 1000,
            leechers = i % 50,
        ));
    }
    s.push_str("</tbody></table></body></html>");
    s
}

/// Allocator calls (allocations and reallocations) of one search of `body`, and its releases.
fn search(def: &CompiledDefinition, config: &Config, body: &str) -> (u64, Vec<Release>) {
    let clock = Clock { now: Timestamp(1_731_000_000), zone: &UTC };
    let query = Query::default();
    let mut session = Session::new();
    let before = CALLS.load(Relaxed);
    let outcome = run_blocking(def.search(config, &mut session, &query, clock), |_| Response {
        status: 200,
        headers: Vec::new(),
        body: body.as_bytes().to_vec(),
    });
    let calls = CALLS.load(Relaxed) - before;
    (calls, outcome.expect("search succeeds").releases.to_vec())
}

/// A page's releases are kept in a few buffers that grow by doubling, and a row's field values
/// reuse the buffers of the row before: past the first rows, a row costs next to no allocator
/// calls. A row loop that lets go of a buffer it could reuse (such as a value swapped with the
/// buffer its Prowlarr form was written to, rather than copied) costs at least one a row.
#[test]
fn rows_reuse_the_buffers_of_the_row_before() {
    let def = definition();
    let config = Config::new(&def.definition, SITE);
    let (small, large) = (page(100), page(300));
    search(&def, &config, &small);
    let (a, releases) = search(&def, &config, &small);
    assert_eq!(releases.len(), 100);
    let r = &releases[2];
    assert_eq!(
        r.description.as_deref(),
        Some("4508876 Mon, 04 Nov 2024 13:23:00 +0 Mock.Release.0003.S01E03.1080p.WEB-DL.DDP5.1.H.264-MOCK")
    );
    let (b, releases) = search(&def, &config, &large);
    assert_eq!(releases.len(), 300);
    let per_row = (b - a) as f64 / 200.0;
    eprintln!("{a} and {b} allocator calls: {per_row} a row");
    assert!(per_row <= LIMIT, "{per_row} allocator calls a row, at most {LIMIT} expected");
}

const LIMIT: f64 = 0.1;
