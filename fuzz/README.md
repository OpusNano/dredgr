# Fuzzing

A [cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz) crate, outside the main workspace, with
its own `Cargo.lock` and a pinned nightly (`rust-toolchain.toml`); the main build stays on
stable. Its `Cargo.lock` starts from the workspace's, so the code fuzzed is built from the
versions dredgr ships: after a dependency update, copy `../Cargo.lock` over it and build once.

| Target | What it checks |
|---|---|
| `brotli` | dredgr's `br` decoding against `brotli-decompressor` 6.3: the same bytes or both reject, and never more output than the limit |
| `definition` | dredgr-engine's definition compiler (YAML, templates, CSS and JSON selectors, regexes, filters): no panic or stack overflow, and a refused definition has an error. Its seeds started from the rig's definitions in `rig/defs/` |
| `html` | dredgr-engine's HTML tokenizer and tree builder, and its XML reader: no panic, consistent tree links and element positions, tokens as the tree builder expects them. Its seeds started from [html5lib-tests](https://github.com/html5lib/html5lib-tests) (MIT licence, copyright the html5lib contributors) and recorded pages |
| `http1` | dredgr's HTTP/1 answer reading (`h1`: heads, `Content-Length`, chunked sizes, extensions and trailers, keep-alive) against hyper's client, both over the same in-memory site: the same answer or both refuse. The input's first byte picks whether the site closes the connection after the answer and the size of the pieces it comes in. By design dredgr refuses a body announced over its limit unread, and a broken head at once, where hyper waits for the head's end. Its seeds started from `h1`'s own test answers |
| `inflate` | dredgr's raw deflate, `deflate` (zlib or raw) and `gzip` decoding against `miniz_oxide`: the same bytes or both reject, and never more output than the limit |
| `json` | dredgr-engine's JSON reader against `serde_json`: no panic, both accept or both refuse, apart from the reader's Newtonsoft.Json rules (a leading byte order mark skipped, nesting over 64 refused, a number beyond a double's range read as infinity, an escaped lone surrogate read as U+FFFD). Its seeds started from the rig's JSON pages |
| `page` | dredgr-engine's search flow on a page: the input's first byte picks one of eight rig definitions (HTML, JSON and XML answers covering most filters, templates, selectors and date formats), the rest is every response's body; no panic. Its seeds started from the rig's pages; merge them with `-max_len=2048` (inputs cut to 2 KiB), which keeps nearly all the coverage at a tenth of the size |
| `xml` | dredgr-engine's XML reader (Torznab and Newznab answers, XML pages, an imported `config.xml`): no panic, its two name modes agree, consistent tree links, nesting and entity text within their limits, no attribute twice. Its seeds started from the rig's XML pages and the recorded XML responses |

Each target's body is a plain function in `src/` (`fuzz_targets/` only hands it to libFuzzer).
`crates/dredgr-server/tests/fuzz_regressions.rs` runs every file of `seeds/<target>/` and
`regressions/<target>/` through those bodies on stable, in the workspace's normal test run.

## Running a target

Once: `cargo install cargo-fuzz` (the toolchain installs itself from `rust-toolchain.toml`).
From this directory:

```sh
cargo fuzz run inflate corpus/inflate seeds/inflate -- -max_total_time=600 -fork=4
```

libFuzzer writes what it finds new to the first directory (`corpus/`, ignored by git) and reads
the committed seeds from the second. A failing input lands in `artifacts/<target>/`; replay it
with `cargo fuzz run <target> artifacts/<target>/<file>`.

## After a run

- A failure: fix the cause, then copy the input to `regressions/<target>/` under a name saying
  what it caught, so the normal test run keeps checking it.
- New coverage worth keeping: merge the seeds and the corpus into a new, minimal set with
  libFuzzer's merge (it writes into its first directory), check that no seed is over 512 KiB,
  then replace `seeds/<target>/` with it:

  ```sh
  mkdir min && target/x86_64-unknown-linux-gnu/release/inflate -merge=1 min seeds/inflate corpus/inflate
  find min -size +512k
  rm -r seeds/inflate && mv min seeds/inflate
  ```
