//! The coverage record (`coverage/definitions.json`, written only by `cargo xtask corpus`) as a
//! table compiled into the binary: per definition file, by the SHA-1 of its text,
//! the verification level it reached against Prowlarr, the differences from Prowlarr declared for
//! it, and why it stopped below the next level. A file the record does not know (a custom
//! definition, one changed since the corpus run) is found in none.
//!
//! And the GUI (`gui/`): every file gzipped (`gui.rs` in `OUT_DIR`, served by
//! `src/gui.rs`), `index.html` pointing at the assets under `ui/<hash>/`, the hash of all of them.

use std::fmt::Write as _;

fn main() {
    gui();
    coverage();
    rustc();
    relocations();
}

/// The x86_64 static build (musl, a static PIE that relocates itself at start) links its
/// relocations packed (RELR) rather than as the far larger `.rela.dyn` that every start reads
/// and keeps resident. Not the glibc build: its loader reads RELR only from glibc 2.36, and that
/// build runs from 2.34 (Ubuntu 22.04, RHEL 9).
fn relocations() {
    let var = |k: &str| std::env::var(k).unwrap_or_default();
    if var("CARGO_CFG_TARGET_OS") == "linux"
        && var("CARGO_CFG_TARGET_ENV") == "musl"
        && var("CARGO_CFG_TARGET_ARCH") == "x86_64"
    {
        println!("cargo::rustc-link-arg-bins=-Wl,-z,pack-relative-relocs");
    }
}

/// The compiler's version (`1.92.0`), which Prowlarr's status names as its runtime's
/// (`prowlarr_api.rs`); a new compiler rebuilds everything, this script's run too.
fn rustc() {
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let out = std::process::Command::new(rustc)
        .arg("--version")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .unwrap_or_default();
    let version = out.split_whitespace().nth(1).unwrap_or("");
    println!("cargo::rustc-env=DREDGR_RUSTC_VERSION={version}");
}

fn coverage() {
    let record = concat!(env!("CARGO_MANIFEST_DIR"), "/../../coverage/definitions.json");
    println!("cargo::rerun-if-changed={record}");
    let text = std::fs::read_to_string(record).unwrap_or_else(|e| panic!("{record}: {e}"));
    let json: serde_json::Value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{record}: {e}"));
    let prowlarr = json["prowlarr"].as_str().expect("the record names Prowlarr's version");
    let mut declared: Vec<String> = Vec::new();
    let mut stopped: Vec<String> = Vec::new();
    let mut rows: Vec<([u8; 20], u8, u8, u8)> = Vec::new();
    for d in json["definitions"].as_array().expect("definitions") {
        let level = match d["level"].as_str().expect("level") {
            // Refused by the loader: never offered, so never looked up.
            "none" => continue,
            l => l
                .strip_prefix('L')
                .and_then(|n| n.parse::<u8>().ok())
                .filter(|&n| n <= 3)
                .unwrap_or_else(|| panic!("level {l}: the table knows L0 to L3")),
        };
        let hex = d["sha1"].as_str().expect("sha1");
        assert_eq!(hex.len(), 40, "sha1 {hex}");
        let mut sha1 = [0u8; 20];
        for (i, b) in sha1.iter_mut().enumerate() {
            *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).expect("sha1 hex");
        }
        let mut mask = 0u8;
        for word in d["declared"].as_array().expect("declared") {
            let word = word.as_str().expect("declared text").to_string();
            let i = declared.iter().position(|w| *w == word).unwrap_or_else(|| {
                declared.push(word);
                declared.len() - 1
            });
            assert!(i < 8, "more than 8 kinds of declared difference: widen the mask");
            mask |= 1 << i;
        }
        let stop = match d["stopped_by"].as_str() {
            None => 0,
            Some(s) => {
                1 + stopped.iter().position(|w| w == s).unwrap_or_else(|| {
                    stopped.push(s.to_string());
                    stopped.len() - 1
                })
            }
        };
        rows.push((sha1, level, mask, u8::try_from(stop).expect("at most 255 reasons")));
    }
    rows.sort_unstable_by_key(|r| r.0);
    assert!(rows.windows(2).all(|w| w[0].0 != w[1].0), "two definitions with one text and one record each");

    let mut out = String::new();
    writeln!(out, "pub const PROWLARR: &str = {prowlarr:?};").unwrap();
    writeln!(out, "pub static DECLARED: [&str; {}] = {declared:?};", declared.len()).unwrap();
    writeln!(out, "pub static STOPPED: [&str; {}] = {stopped:?};", stopped.len()).unwrap();
    writeln!(out, "pub static RECORD: [([u8; 20], u8, u8, u8); {}] = [", rows.len()).unwrap();
    for (sha1, level, mask, stop) in &rows {
        writeln!(out, "    ({sha1:?}, {level}, {mask}, {stop}),").unwrap();
    }
    out.push_str("];\n");
    let dest = std::path::Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("coverage.rs");
    std::fs::write(dest, out).expect("write coverage.rs");
}

/// What a GUI file is served as, by its extension; another kind of file in `gui/` stops the build
/// (nothing unplanned ships).
fn kind(name: &str) -> &'static str {
    match name.rsplit_once('.').map(|(_, e)| e) {
        Some("html") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("svg") => "image/svg+xml",
        _ => panic!("gui/{name}: no content type for this kind of file (build.rs `kind`)"),
    }
}

/// The files under `dir`, as (path from `gui/`, bytes); dot files left out.
fn walk(dir: &std::path::Path, rel: &str, out: &mut Vec<(String, Vec<u8>)>) {
    for entry in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
        let entry = entry.expect("gui/ entry");
        let name = entry.file_name().into_string().expect("gui/ names are UTF-8");
        if name.starts_with('.') {
            continue;
        }
        assert!(
            name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b)),
            "gui/{rel}{name}: names are a-z, 0-9, '.', '_', '-' (served as written, never decoded)"
        );
        let path = entry.path();
        if entry.file_type().expect("gui/ file type").is_dir() {
            walk(&path, &format!("{rel}{name}/"), out);
        } else {
            out.push((
                format!("{rel}{name}"),
                std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())),
            ));
        }
    }
}

/// CRC-32 (gzip's), bit by bit: build time only, the server's own is `decode::crc32`.
fn crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

/// `data` as one gzip member (RFC 1952): no name, no time, deflated at miniz's highest level.
fn gzip(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 2, 0xff];
    out.extend(miniz_oxide::deflate::compress_to_vec(data, 10));
    out.extend(crc32(data).to_le_bytes());
    out.extend(u32::try_from(data.len()).expect("a GUI file under 4 GiB").to_le_bytes());
    out
}

/// `index.html` with each `href` and `src` that names a GUI file pointing at `prefix` + it; any
/// other relative one stops the build unless it is dredgr's API (`dredgr/...`) or a fragment.
fn rewrite_index(html: &str, names: &[&str], prefix: &str) -> String {
    let mut out = String::new();
    let mut parts = html.split('"');
    out.push_str(parts.next().unwrap_or(""));
    let mut value = true;
    for part in parts {
        out.push('"');
        let attr = value && (out.ends_with(" href=\"") || out.ends_with(" src=\""));
        if attr && names.contains(&part) {
            out.push_str(prefix);
        } else if attr {
            assert!(
                part.starts_with("dredgr/") || part.starts_with('#') || part.contains("://"),
                "gui/index.html names {part:?}, not a file of gui/"
            );
        }
        out.push_str(part);
        value = !value;
    }
    out
}

fn gui() {
    let root = std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../gui"));
    println!("cargo::rerun-if-changed={}", root.display());
    let mut files = Vec::new();
    walk(&root, "", &mut files);
    files.sort();
    // The hash of every file with its name (FNV-1a, 64 bits): a changed GUI is a new `ui/<hash>/`,
    // which no browser has cached. Cache busting, not a security check.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for (name, data) in &files {
        for &b in (name.len() as u64)
            .to_le_bytes()
            .iter()
            .chain(name.as_bytes())
            .chain(&(data.len() as u64).to_le_bytes())
            .chain(data)
        {
            h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    let hash = format!("{h:016x}");
    let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).filter(|n| *n != "index.html").collect();
    let out_dir = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("gui");
    let _ = std::fs::remove_dir_all(&out_dir);
    std::fs::create_dir_all(&out_dir).expect("OUT_DIR/gui");
    let mut index = None;
    let mut assets = String::new();
    for (i, (name, data)) in files.iter().enumerate() {
        let data = if name == "index.html" {
            rewrite_index(std::str::from_utf8(data).expect("index.html is UTF-8"), &names, &format!("ui/{hash}/"))
                .into_bytes()
        } else {
            data.clone()
        };
        let dest = out_dir.join(format!("{i}.gz"));
        std::fs::write(&dest, gzip(&data)).expect("write a gzipped GUI file");
        let row = format!(
            "Static {{ path: {name:?}, kind: {:?}, gz: include_bytes!({:?}), len: {} }}",
            kind(name),
            dest.to_str().expect("OUT_DIR is UTF-8"),
            data.len()
        );
        if name == "index.html" {
            index = Some(row);
        } else {
            writeln!(assets, "    {row},").unwrap();
        }
    }
    let index = index.expect("gui/index.html");
    let code = format!(
        "pub const HASH: &str = {hash:?};\npub static INDEX: Static = {index};\n/// By path, for a binary search.\npub static ASSETS: [Static; {}] = [\n{assets}];\n",
        names.len()
    );
    std::fs::write(out_dir.with_file_name("gui.rs"), code).expect("write gui.rs");
}
