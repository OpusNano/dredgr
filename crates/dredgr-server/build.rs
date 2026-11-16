//! The coverage record (`coverage/definitions.json`, written only by `cargo xtask corpus`) as a
//! table compiled into the binary (API-c2, D-168): per definition file, by the SHA-1 of its text,
//! the verification level it reached against Prowlarr, the differences from Prowlarr declared for
//! it, and why it stopped below the next level. ~23 bytes a definition instead of the record's
//! ~300; a file the record does not know (a custom definition, one changed since the corpus run)
//! is found in none.

use std::fmt::Write as _;

fn main() {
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
            l => l.strip_prefix('L').and_then(|n| n.parse::<u8>().ok()).filter(|&n| n <= 3).unwrap_or_else(|| panic!("level {l}: the table knows L0 to L3")),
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
