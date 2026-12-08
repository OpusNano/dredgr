//! `unsafe` may appear only in the files listed here, each with the reason it needs it. A new
//! file with `unsafe` fails this test until it is listed; a listed file that no longer has any
//! fails it too, so the list stays true.

use std::collections::BTreeSet;
use std::path::Path;

const ALLOWED: &[(&str, &str)] = &[
    ("src/alloc.rs", "mallopt on glibc and the mimalloc C interface"),
    ("src/api.rs", "listen backlog on Windows and the somaxconn lookup on macOS, which std does not expose"),
    ("src/cli.rs", "execv to restart into the service binary"),
    ("src/decode/checksum.rs", "SIMD CRC-32 and Adler-32 intrinsics"),
    ("src/links.rs", "getrandom for unguessable keys"),
    ("src/mem.rs", "memcpy and memmove for the static musl build, #[no_mangle] and raw pointers"),
    ("src/metrics.rs", "process memory and CPU counters from the OS (libc, Windows API)"),
    ("src/os.rs", "Windows file identity by handle"),
    ("src/service.rs", "Windows service control manager callbacks"),
    ("src/store.rs", "SQLite's page-cache counter through the C API"),
    ("src/timer.rs", "timerfd and Windows waitable timers wired into the runtime"),
    ("src/tls.rs", "the handshake's per-thread CPU time for the metrics"),
    (
        "src/transport.rs",
        "peeking a pooled socket for a closed peer, and the TCP initial retransmission timeout on Windows",
    ),
    ("src/tz.rs", "Windows time zone lookup"),
    ("src/webhook.rs", "socket address conversion for the address check (libc, Windows API)"),
    ("examples/counters/mod.rs", "perf_event_open hardware counters for profiling"),
    ("examples/floor.rs", "cost-floor measurements: counting allocator, cache flushes, stack probing"),
    ("examples/inflate.rs", "counting allocator for the decoder's allocation measurements"),
    ("examples/sampler/mod.rs", "signal-based stack sampler for profiling"),
    ("examples/serve_profile.rs", "counting allocator, stack probing, rusage for profiling"),
    ("examples/touch/mod.rs", "page-touch tracing with signal handlers and static buffers"),
];

fn code_has_unsafe(source: &str) -> bool {
    source.lines().any(|line| {
        let code = line.split("//").next().unwrap_or("");
        code.split(|c: char| !(c.is_alphanumeric() || c == '_')).any(|word| word == "unsafe")
    })
}

fn collect(dir: &Path, root: &Path, found: &mut BTreeSet<String>) {
    for entry in std::fs::read_dir(dir).expect("readable directory") {
        let path = entry.expect("directory entry").path();
        if path.is_dir() {
            collect(&path, root, found);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let source = std::fs::read_to_string(&path).expect("readable source");
            if code_has_unsafe(&source) {
                found.insert(path.strip_prefix(root).expect("under root").to_string_lossy().replace('\\', "/"));
            }
        }
    }
}

#[test]
fn unsafe_appears_only_in_listed_files() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut found = BTreeSet::new();
    for dir in ["src", "examples", "tests"] {
        collect(&root.join(dir), root, &mut found);
    }
    found.remove("tests/unsafe_allowed.rs");
    let listed: BTreeSet<String> = ALLOWED.iter().map(|(file, _)| (*file).to_string()).collect();
    let unlisted: Vec<_> = found.difference(&listed).collect();
    let stale: Vec<_> = listed.difference(&found).collect();
    assert!(
        unlisted.is_empty(),
        "unsafe in files not listed in ALLOWED (add them with a reason, or remove the unsafe): {unlisted:?}"
    );
    assert!(stale.is_empty(), "listed files without unsafe (remove them from ALLOWED): {stale:?}");
}
