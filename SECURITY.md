# Security

## Reporting a problem

Please report a security problem privately, not in a public issue. Open the repository's
[Security tab](https://github.com/OpusNano/dredgr/security) and choose "Report a vulnerability", or
go straight to a [new private advisory](https://github.com/OpusNano/dredgr/security/advisories/new).
GitHub's private vulnerability reporting keeps the report between you and the maintainer until a
fix is out; the advisory is then published with the fixed version.

It is for a way to reach someone's data, keys or machine: for example a crash or memory error that
a site, a proxy or a backup file can cause, a way past the API key, or a way to read stored
credentials. A wrong result or a failing indexer is an ordinary
[issue](https://github.com/OpusNano/dredgr/issues/new/choose).

Say which version it is (`dredgr --version`), what you did and what happened. Never attach a
password, an API key, a cookie, a passkey, `dredgr.db`, a backup or a page saved from a tracker;
describe the input, or make one up that shows the problem.

## Versions that get fixes

The latest release and the main branch. Older releases are not patched: update to the latest one.

## Where `unsafe` code lives

Rust marks the code its compiler cannot check as `unsafe`. dredgr keeps it to a short list:

- The definition engine (`dredgr-engine`), the trackers written in code (`dredgr-native`) and the
  mock sites for the test rig (`dredgr-mock`) forbid it: `#![forbid(unsafe_code)]`, which the
  compiler enforces. A counting allocator in one engine test is the only exception.
- In the server (`dredgr-server`) it may appear only in the files below. A test
  (`crates/dredgr-server/tests/unsafe_allowed.rs`) fails when `unsafe` shows up anywhere else, and
  when a listed file no longer has any, so the list stays true.

| File in `crates/dredgr-server/src/` | Why it needs `unsafe` |
|---|---|
| `decode/checksum.rs` | SIMD CRC-32 and Adler-32: the only `unsafe` of the decoders (inflate, gzip, brotli) |
| `mem.rs` | `memcpy` and `memmove` for the static x86_64 Linux (musl) build: raw pointers |
| `alloc.rs` | The allocator's settings: glibc's `mallopt` and the mimalloc C interface |
| `store.rs` | SQLite's page-cache counter, through its C API |
| `links.rs` | `getrandom`, for unguessable link keys |
| `cli.rs` | `execv`, to restart into the service binary |
| `metrics.rs` | Process memory and CPU counters from the operating system |
| `tls.rs` | The handshake's per-thread CPU time, for the metrics |
| `timer.rs` | `timerfd` and Windows waitable timers wired into the runtime |
| `transport.rs` | Peeking a pooled socket for a closed peer, and the TCP initial retransmission timeout on Windows |
| `webhook.rs` | Socket address conversion for the address check |
| `api.rs` | The listen backlog on Windows and the `somaxconn` lookup on macOS, which the standard library does not expose |
| `os.rs`, `service.rs`, `tz.rs` | Windows only: file identity by handle, the service control manager, the time zone lookup |

The same test also lists the profiling examples in that crate. They are not part of the program.
`xtask`, the repository's own task runner, uses a few system calls and is not shipped either.

## Fuzzing

dredgr reads bytes it does not control: answers from sites and proxies, the definitions it
downloads, and the backups you import. The code that reads them is fuzzed with
[libFuzzer](https://llvm.org/docs/LibFuzzer.html): a target feeds one parser random and mutated
bytes, millions of times, and checks the result. Where a trusted implementation exists it is the
reference (the "oracle"): the two must give the same answer, or both refuse. Where none does, the
target checks rules, such as "no panic". The targets, their seeds and the runner are in
[`fuzz/`](fuzz/README.md).

| Parser (dredgr's own code) | Checked against | CPU-hours | Executions | Edges | Stopped by | Crashes found |
|---|---|---:|---:|---:|---|---:|
| inflate, zlib and gzip decoding | miniz_oxide: the same bytes, or both refuse; never more output than the limit | 8.36 | 5,415,801 | 1,600 | budget | 0 |
| brotli decoding | brotli-decompressor 6.3: the same bytes, or both refuse; never more output than the limit | 7.50 | 25,610,540 | 1,704 | plateau | 0 |
| HTML tokenizer and tree builder | rules: no panic, tree links and positions consistent | 8.00 | 9,621,684 | 4,989 | budget | 0 |
| XML reader (feeds, XML pages, an imported config) | rules: no panic, nesting and entity limits kept, no attribute twice | 1.59 | 25,132,883 | 959 | plateau | 0 |
| the definition compiler (YAML tree, templates, selectors, regexes, filters) | rules: no panic or stack overflow; a refused definition says why | 8.00 | 6,474,042 | 13,148 | budget | 0 |
| HTTP/1 answer reading | hyper's client over the same in-memory site: the same answer, or both refuse | 4.00 | 20,310,490 | 2,981 | budget | 0 |
| zip reader (backups) | rules: no panic; a file read is the size the directory gives | 2.21 | 16,030,070 | 755 | plateau | 0 |
| JSON reader | serde_json: both accept or both refuse (apart from the Newtonsoft.Json rules the reader copies) | 0.77 | 44,553,679 | 1,390 | plateau | 0 |
| a whole search on a page (HTML, JSON and XML answers, filters, templates, dates) | rules: no panic | 7.80 | 82,502,758 | 15,274 | findings, then budget | 5 (one bug, fixed) |
| Prowlarr backup import (zip, config.xml, database) | rules: no panic; the scratch copy of the database is removed | 2.00 | 13,914,827 | 4,215 | budget | 0 |
| bencode and torrent-file checks | a reference parser without recursion: the same verdict | 0.52 | 335,808,340 | 144 | plateau | 0 |
| percent-decoding | references written from the encodings' contracts | 0.52 | 15,307,056 | 451 | plateau | 0 |
| download link tokens | rules: a sealed link opens only for its own indexer; a changed, added or removed character opens to nothing | 0.52 | 23,207,125 | 679 | plateau | 0 |
| proxy handshakes (HTTP CONNECT, SOCKS4, SOCKS5) | references written from the protocols | 0.52 | 47,490,152 | 704 | plateau | 0 |
| CRC-32 and Adler-32 | bit-at-a-time references | 0.52 | 97,314,062 | 197 | plateau | 0 |
| `memcpy` and `memmove` | `core::ptr::copy` and `copy_nonoverlapping`, for any length, alignment and overlap | 0.52 | 195,525,187 | 238 | plateau | 0 |
| **all 16** | | **53.35** | **964,218,696** | | | |

CPU-hours and executions are summed over every run of a target. Edges are places in the code the
fuzzer reached, the highest count it reported. "Plateau" means no new place was reached for 15
minutes; "budget" means the target's CPU-hour limit was used up first. The targets that reach
`unsafe` code (inflate, zip, import, checksum and mem) ran under AddressSanitizer, and every target
was built with debug assertions and overflow checks on. Tools: rustc 1.102.0-nightly (pinned as
nightly-2026-12-01), LLVM 23.1.6, cargo-fuzz 0.13.2, libfuzzer-sys 0.4.13. The full record is in
[issue 109](https://github.com/OpusNano/dredgr/issues/109).

**What it found.** One bug, reported five times by the `page` target: in the reader of times such
as `Today 22:30`, the hour, minute and second were checked only from above, so a text like
`Today -0000004007528410413793282:00` read as a huge negative hour and the multiplication by 3600
overflowed. The fuzz builds check for overflow and stop; the release build does not check, so
there the arithmetic wraps around and the time comes out wrong. It is fixed in
[a0ca8f7b9](https://github.com/OpusNano/dredgr/commit/a0ca8f7b9), after v1.3.1, with a unit test and
the input kept in `fuzz/regressions/page/`. `page` then ran another 4 CPU-hours (42 million
executions) on the fixed code without a finding. Every other target found nothing in these runs.
The table is the long runs only: the targets also found problems while they were being written,
and those were fixed at the time (the history of `fuzz/` has them).

**What it does not show.** Fuzzing finds crashes and differences from a reference; it cannot prove
there are none. definition, http1, import and page stopped at their budget while they were still
finding new edges (definition gained about 300 in its last hour), not at a plateau, so a longer run
of those four is the most likely to find more. inflate and html also ran to their budget. Code that
is not in the table, such as the API routes, sessions and the store, is not fuzzed.

## What is left to other crates

dredgr does not fuzz the crates it builds on, and relies on them for:

- [httparse](https://crates.io/crates/httparse): reading the head of an HTTP/1 answer, in dredgr's
  own HTTP/1 reader and its proxy handshake.
- [hyper](https://crates.io/crates/hyper): the HTTP/1 server behind the API, the feeds and the web
  interface.
- [rustls](https://crates.io/crates/rustls), with `ring`: TLS.
- [SQLite](https://www.sqlite.org/), bundled through `rusqlite`: the store, and reading the
  database in a Prowlarr backup.
- [serde_json](https://crates.io/crates/serde_json): JSON in the API and in the trackers written in
  code.
- [yaml-rust2](https://crates.io/crates/yaml-rust2): scanning and parsing a definition's YAML;
  dredgr builds its tree from the parser's events.
- The regular-expression crates (`fancy-regex`, `regex-automata`, `regex-syntax`) for a
  definition's patterns, and `aes` for the download links.

The fuzz targets reach some of them through dredgr's code: `definition` reaches yaml-rust2 and the
regular-expression crates, `import` reaches SQLite, `http1` reaches httparse. Others only serve as
references: serde_json, hyper's client, miniz_oxide and brotli-decompressor. A problem inside one of
these crates is best reported to that project; if dredgr's use of it is the problem, report it here.
