//! Every fuzz target's seed corpus (`fuzz/seeds/<target>/`) and crash reproducers
//! (`fuzz/regressions/<target>/`) replayed through the target's body on stable, in the normal
//! test run. The bodies are `fuzz/src/`'s own files, so the fuzzer and this test run the same
//! code.

use std::fs;
use std::path::Path;

#[path = "../../../fuzz/src/bencode.rs"]
mod bencode;
#[path = "../../../fuzz/src/brotli.rs"]
mod brotli;
#[path = "../../../fuzz/src/brotli_reference.rs"]
mod brotli_reference;
#[path = "../../../fuzz/src/checksum.rs"]
mod checksum;
#[path = "../../../fuzz/src/definition.rs"]
mod definition;
#[path = "../../../fuzz/src/html.rs"]
mod html;
#[path = "../../../fuzz/src/http1.rs"]
mod http1;
#[path = "../../../fuzz/src/import.rs"]
mod import;
#[path = "../../../fuzz/src/inflate.rs"]
mod inflate;
#[path = "../../../fuzz/src/json.rs"]
mod json;
#[path = "../../../fuzz/src/links.rs"]
mod links;
#[path = "../../../fuzz/src/mem.rs"]
mod mem;
#[path = "../../../fuzz/src/page.rs"]
mod page;
#[path = "../../../fuzz/src/percent.rs"]
mod percent;
#[path = "../../../fuzz/src/proxy.rs"]
mod proxy;
#[path = "../../../fuzz/src/xml.rs"]
mod xml;
#[path = "../../../fuzz/src/zip.rs"]
mod zip;

fn replay(target: &str, body: fn(&[u8])) {
    let fuzz = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz");
    let mut seeds = 0;
    for dir in ["seeds", "regressions"] {
        let Ok(entries) = fs::read_dir(fuzz.join(dir).join(target)) else { continue };
        for entry in entries {
            let path = entry.expect("a directory entry").path();
            let input = fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            if std::panic::catch_unwind(|| body(&input)).is_err() {
                panic!("{target} fails on {}", path.display());
            }
            seeds += usize::from(dir == "seeds");
        }
    }
    assert!(seeds > 0, "no seeds for {target} under {}", fuzz.display());
}

#[test]
fn inflate() {
    replay("inflate", inflate::check);
}

#[test]
fn brotli() {
    replay("brotli", brotli::check);
}

#[test]
fn definition() {
    replay("definition", definition::check);
}

#[test]
fn html() {
    replay("html", html::check);
}

#[test]
fn xml() {
    replay("xml", xml::check);
}

#[test]
fn http1() {
    replay("http1", http1::check);
}

#[test]
fn json() {
    replay("json", json::check);
}

#[test]
fn page() {
    replay("page", page::check);
}

#[test]
fn zip() {
    replay("zip", zip::check);
}

#[test]
fn import() {
    replay("import", import::check);
}

#[test]
fn bencode() {
    replay("bencode", bencode::check);
}

#[test]
fn percent() {
    replay("percent", percent::check);
}

#[test]
fn links() {
    replay("links", links::check);
}

#[test]
fn proxy() {
    replay("proxy", proxy::check);
}

#[test]
fn checksum() {
    replay("checksum", checksum::check);
}

#[test]
fn mem() {
    replay("mem", mem::check);
}
