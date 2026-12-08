//! The import of a Prowlarr backup (`import::read`: the zip, `config.xml`, `INFO` and
//! `prowlarr.db` through SQLite): no panic, a backup read has the `Indexers` table, and the
//! scratch copy of the database and SQLite's side files are gone afterwards, read or refused.
//!
//! The input's first byte picks how the rest is used. Even: the rest is the archive as it is.
//! Odd: the rest is a two-byte little-endian length, that many bytes of `config.xml` and then
//! `prowlarr.db`, put in an archive of stored files with their CRC-32 right (with `INFO`), so
//! the fuzzer reaches the XML and the database without having to get a checksum right.

use std::path::PathBuf;

use dredgr_server::decode::crc32;
use dredgr_server::import;

const INFO: &[u8] = b"v2.7.0.5723\n";

/// Panics when the import panics, reads a database without `Indexers`, or leaves a file behind.
pub fn check(input: &[u8]) {
    let Some((&mode, rest)) = input.split_first() else { return };
    let built;
    let backup = if mode % 2 == 0 {
        rest
    } else {
        let (len, rest) = rest.split_at_checked(2).unwrap_or((&[0, 0], rest));
        let len = usize::from(u16::from_le_bytes([len[0], len[1]])).min(rest.len());
        let (config, db) = rest.split_at(len);
        built = stored(&[("INFO", INFO), ("config.xml", config), ("prowlarr.db", db)]);
        &built
    };
    let scratch = scratch();
    if let Ok(read) = import::read(backup, &scratch) {
        assert!(read.tables.iter().any(|(t, _)| t == "Indexers"), "read without an Indexers table");
    }
    for suffix in ["", "-journal", "-wal", "-shm"] {
        let mut p = scratch.clone().into_os_string();
        p.push(suffix);
        assert!(!PathBuf::from(&p).exists(), "{} left behind", p.display());
    }
}

/// A scratch path of this process and thread, so parallel runs and tests do not share one.
fn scratch() -> PathBuf {
    let thread = format!("{:?}", std::thread::current().id());
    let thread: String = thread.chars().filter(char::is_ascii_digit).collect();
    std::env::temp_dir().join(format!("dredgr-fuzz-import-{}-{thread}.db", std::process::id()))
}

/// An archive of these files, each stored, as APPNOTE 6.3 lays one out.
fn stored(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut z = Vec::new();
    let mut central = Vec::new();
    for (name, data) in files {
        let crc = crc32(data).to_le_bytes();
        let name_len = u16::try_from(name.len()).expect("a short name").to_le_bytes();
        let len = u32::try_from(data.len()).expect("under 4 GiB").to_le_bytes();
        let local = u32::try_from(z.len()).expect("under 4 GiB").to_le_bytes();
        z.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        z.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        z.extend_from_slice(&crc);
        z.extend_from_slice(&len);
        z.extend_from_slice(&len);
        z.extend_from_slice(&name_len);
        z.extend_from_slice(&[0, 0]);
        z.extend_from_slice(name.as_bytes());
        z.extend_from_slice(data);
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        central.extend_from_slice(&crc);
        central.extend_from_slice(&len);
        central.extend_from_slice(&len);
        central.extend_from_slice(&name_len);
        central.extend_from_slice(&[0; 12]);
        central.extend_from_slice(&local);
        central.extend_from_slice(name.as_bytes());
    }
    let dir_at = u32::try_from(z.len()).expect("under 4 GiB").to_le_bytes();
    let dir_len = u32::try_from(central.len()).expect("under 4 GiB").to_le_bytes();
    let count = u16::try_from(files.len()).expect("few files").to_le_bytes();
    z.extend_from_slice(&central);
    z.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    z.extend_from_slice(&[0, 0, 0, 0]);
    z.extend_from_slice(&count);
    z.extend_from_slice(&count);
    z.extend_from_slice(&dir_len);
    z.extend_from_slice(&dir_at);
    z.extend_from_slice(&[0, 0]);
    z
}
