//! The reference brotli decoder: `brotli-decompressor` 6.3 (a later version of the decoder
//! dredgr's replaced), held to RFC 7932's windows. Shared by the `brotli` fuzz target and the
//! tests in `crates/dredgr-server/src/decode/brotli.rs`.

use brotli_reference::{BrotliDecompressStream, BrotliResult, BrotliState, StandardAlloc};

/// The decoded bytes, or `None` when the reference refuses the stream, needs more of it, or it
/// decodes to more than `cap` bytes.
pub fn decode(data: &[u8], cap: usize) -> Option<Vec<u8>> {
    let mut state = BrotliState::new(StandardAlloc::default(), StandardAlloc::default(), StandardAlloc::default());
    state.large_window = false;
    let (mut avail_in, mut in_at, mut total) = (data.len(), 0usize, 0usize);
    let mut out = Vec::new();
    loop {
        let have = out.len();
        // One byte past the cap, so that a stream filling it exactly is told apart from one
        // going past it.
        let room = have.max(1 << 16).min(cap + 1 - have);
        if room == 0 {
            return None;
        }
        out.resize(have + room, 0);
        let (mut avail_out, mut out_at) = (room, have);
        let r = BrotliDecompressStream(
            &mut avail_in,
            &mut in_at,
            data,
            &mut avail_out,
            &mut out_at,
            &mut out,
            &mut total,
            &mut state,
        );
        out.truncate(out_at);
        match r {
            BrotliResult::ResultSuccess if out.len() <= cap => return Some(out),
            BrotliResult::NeedsMoreOutput => {}
            _ => return None,
        }
    }
}
