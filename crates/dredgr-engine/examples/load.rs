//! Load definition files as dredgr's catalogue does and print the ones it refuses: one line each,
//! the file's name, a tab, then the loader's errors as the catalogue words them (`line <n>
//! (<path>): <message>`, joined by `; `). Prints nothing for the files that load. Used by
//! `tools/upstream/watch.sh` on the downloaded upstream corpus.
//!
//! `cargo run -p dredgr-engine --example load -- <file.yml>...`
//!
//! Exit 0 whatever the definitions hold; 2 when a file cannot be read.

use dredgr_engine::definition::{Severity, load};

fn main() {
    let mut code = 0;
    for path in std::env::args().skip(1) {
        let name = path.rsplit('/').next().unwrap_or(&path);
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("{path}: {e}");
                code = 2;
                continue;
            }
        };
        let loaded = load(&text);
        let errors: Vec<String> = loaded
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .map(|d| format!("line {} ({}): {}", d.line, d.path, d.message))
            .collect();
        if loaded.definition.is_none() || !errors.is_empty() {
            let why = if errors.is_empty() { "not a definition".to_string() } else { errors.join("; ") };
            println!("{name}\t{}", why.replace(['\n', '\t'], " "));
        }
    }
    std::process::exit(code);
}
