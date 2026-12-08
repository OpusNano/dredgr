//! dredgr's brotli decoding against `brotli-decompressor` 6.3: the same bytes or both reject,
//! and never more output than the limit.
//!
//! The input's first byte picks the limit (its value modulo 4); the rest is the stream.

use crate::brotli_reference;
use dredgr_server::decode;

const LIMITS: [usize; 4] = [1 << 20, 4096, 255, 1];

/// Panics when dredgr's decoding differs from the reference or goes over the limit.
pub fn check(input: &[u8]) {
    let Some((&head, data)) = input.split_first() else { return };
    let limit = LIMITS[usize::from(head % 4)];
    let mut headers = vec![("content-encoding".to_string(), "br".to_string())];
    let got = decode::decode(&mut headers, data.to_vec(), limit);
    // `decode::decode` passes an empty body on as it is, whatever its coding.
    let want = if data.is_empty() { Some(Vec::new()) } else { brotli_reference::decode(data, limit) };
    if let Ok(out) = &got {
        assert!(out.len() <= limit, "{} bytes decoded past the limit of {limit}", out.len());
    }
    match (&got, &want) {
        (Ok(out), Some(expected)) => assert!(out == expected, "decoded bytes differ"),
        (Err(_), None) => {}
        _ => panic!("dredgr: {:?}, reference: {:?}", got.as_ref().map(Vec::len), want.as_ref().map(Vec::len)),
    }
}
