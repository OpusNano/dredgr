//! Install a definitions archive into a folder as dredgr's upstream refresh does: the files it
//! takes from a Prowlarr/Indexers, Jackett or flat archive, the rest of the folder removed. With
//! a blocklist (Prowlarr/Indexers' `scripts/blocklist.txt`), a Jackett archive's definitions are
//! blocked by it, as when a listed Prowlarr/Indexers source holds it; without, by dredgr's copy.
//! Used by `tools/upstream/watch.sh` for the definitions dredgr would install.
//!
//! `cargo run -p dredgr-server --example install -- <folder> <archive.zip> [<blocklist.txt>]`
//!
//! Exit 0 installed; 1 the archive is refused (why on stderr); 2 a file cannot be read.

use dredgr_server::upstream::{install, install_listed};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [dir, zip, rest @ ..] = args.as_slice() else {
        eprintln!("usage: install <folder> <archive.zip> [<blocklist.txt>]");
        std::process::exit(2)
    };
    let read = |p: &str| {
        std::fs::read(p).unwrap_or_else(|e| {
            eprintln!("{p}: {e}");
            std::process::exit(2)
        })
    };
    let zip = read(zip);
    let done = match rest {
        [] => install(dir.as_ref(), &zip, &|_| false),
        [list] => install_listed(dir.as_ref(), &zip, &String::from_utf8_lossy(&read(list)), &|_| false),
        _ => {
            eprintln!("usage: install <folder> <archive.zip> [<blocklist.txt>]");
            std::process::exit(2)
        }
    };
    if let Err(e) = done {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
