//! dredgr's zip reader (`import/zip.rs`, which reads Prowlarr's and dredgr's backups): no panic,
//! no more entries than the central directory has room for, and every file it reads is exactly
//! the size the directory gives and within the limit: read again with the limit at that size it
//! gives the same bytes, with one byte less it is refused. The whole input is the archive.

use dredgr_server::import::zip;

/// The most a file is read to: the inputs are small, so this bounds the memory a run takes.
const LIMIT: usize = 1 << 20;

/// The size of a central directory entry without its name, extra field and comment.
const CENTRAL_ENTRY: usize = 46;

/// Panics when the reader panics or a file read breaks a bound above.
pub fn check(input: &[u8]) {
    let Ok(entries) = zip::entries(input) else { return };
    assert!(entries.len() <= input.len() / CENTRAL_ENTRY, "{} entries in {} bytes", entries.len(), input.len());
    for e in &entries {
        let Ok(data) = zip::read(input, e, LIMIT) else { continue };
        assert_eq!(data.len(), e.size, "{}: not the size the directory gives", e.name);
        assert!(data.len() <= LIMIT, "{}: {} bytes over the limit", e.name, data.len());
        let exact = zip::read(input, e, e.size).unwrap_or_else(|why| panic!("refused at its own size: {why}"));
        assert!(exact == data, "{}: other bytes with the limit at its size", e.name);
        if let Some(less) = e.size.checked_sub(1) {
            assert!(zip::read(input, e, less).is_err(), "{}: read under a limit below its size", e.name);
        }
    }
}
