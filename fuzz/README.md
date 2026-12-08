# Fuzzing

A [cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz) crate, outside the main workspace, with
its own `Cargo.lock` and a pinned nightly (`rust-toolchain.toml`); the main build stays on
stable. Its `Cargo.lock` starts from the workspace's, so the code fuzzed is built from the
versions dredgr ships: after a dependency update, copy `../Cargo.lock` over it and build once.

| Target | What it checks |
|---|---|
| `bencode` | dredgr-engine's bencode checks (`is_bencode_dict` for a selected link, `is_torrent` for a grabbed file) against a reference parser without recursion: the same verdict, nesting over 64 refused |
| `brotli` | dredgr's `br` decoding against `brotli-decompressor` 6.3: the same bytes or both reject, and never more output than the limit |
| `checksum` | dredgr's CRC-32 and Adler-32 (by instructions where the processor has them) against bit-at-a-time references, whole and continued from a split point |
| `definition` | dredgr-engine's definition compiler (YAML, templates, CSS and JSON selectors, regexes, filters): no panic or stack overflow, and a refused definition has an error. Its seeds started from the rig's definitions in `rig/defs/` |
| `html` | dredgr-engine's HTML tokenizer and tree builder, and its XML reader: no panic, consistent tree links and element positions, tokens as the tree builder expects them. Its seeds started from [html5lib-tests](https://github.com/html5lib/html5lib-tests) (MIT licence, copyright the html5lib contributors) and recorded pages |
| `http1` | dredgr's HTTP/1 answer reading (`h1`: heads, `Content-Length`, chunked sizes, extensions and trailers, keep-alive) against hyper's client, both over the same in-memory site: the same answer or both refuse. The input's first byte picks whether the site closes the connection after the answer and the size of the pieces it comes in. By design dredgr refuses a body announced over its limit unread, and a broken head at once, where hyper waits for the head's end. Its seeds started from `h1`'s own test answers |
| `import` | the import of a Prowlarr backup (the zip, `config.xml`, `INFO`, and `prowlarr.db` through SQLite): no panic, a backup read has its `Indexers` table, and the scratch copy of the database and SQLite's side files are gone afterwards. The input's first byte picks whether the rest is the archive as it is or a `config.xml` and a database put in a stored archive with the right checksums. Its seeds started from the recorded backup in `verify/golden/` |
| `inflate` | dredgr's raw deflate, `deflate` (zlib or raw) and `gzip` decoding against `miniz_oxide`: the same bytes or both reject, and never more output than the limit |
| `json` | dredgr-engine's JSON reader against `serde_json`: no panic, both accept or both refuse, apart from the reader's Newtonsoft.Json rules (a leading byte order mark skipped, nesting over 64 refused, a number beyond a double's range read as infinity, an escaped lone surrogate read as U+FFFD). Its seeds started from the rig's JSON pages |
| `links` | dredgr's download link tokens: a sealed link opens to itself for its indexer and base URL, and to nothing for another indexer or with a character changed, added or removed; arbitrary text opens to nothing as a token and as a Prowlarr link; base64url decoding takes only the canonical form |
| `mem` | the static x86_64 musl build's `memcpy` and `memmove` bodies (`mem.rs`) against `core::ptr::copy_nonoverlapping` and `core::ptr::copy`, for any length, alignment and overlap; nothing elsewhere |
| `page` | dredgr-engine's search flow on a page: the input's first byte picks one of eight rig definitions (HTML, JSON and XML answers covering most filters, templates, selectors and date formats), the rest is every response's body; no panic. Its seeds started from the rig's pages; merge them with `-max_len=2048` (inputs cut to 2 KiB), which keeps nearly all the coverage at a tenth of the size |
| `percent` | dredgr-engine's percent-decoding (`urldecode` in UTF-8 and in each single-byte encoding, the `querystring` filter's decoding) against a reference from their contracts, and UTF-8 text through `urlencode` and back. The input's first byte picks the encoding |
| `proxy` | dredgr's proxy handshakes (HTTP `CONNECT`, SOCKS4, SOCKS5 with and without credentials) against references from the protocols, over a scripted proxy answering with the input: the same verdict (tunnel, refusing proxy, refused site, broken connection), and nothing read past the answer. The input's first byte picks the protocol, credentials and site, the second the size of the pieces the answer comes in |
| `xml` | dredgr-engine's XML reader (Torznab and Newznab answers, XML pages, an imported `config.xml`): no panic, its two name modes agree, consistent tree links, nesting and entity text within their limits, no attribute twice. Its seeds started from the rig's XML pages and the recorded XML responses |
| `zip` | dredgr's zip reader (Prowlarr's and dredgr's backups): no panic, no more entries than the central directory has room for, and a file read is the size the directory gives, the same at a limit of exactly that size and refused one byte under it. Run it with `-malloc_limit_mb=64`: it reads files up to 1 MiB, so a larger allocation is a bug. Its seeds started from the recorded backup and small archives Python's `zipfile` wrote |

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
