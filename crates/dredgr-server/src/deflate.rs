//! Deflate (RFC 1951), the encoder: the backups' zip archives and the API's gzip answers are
//! compressed with miniz_oxide's level 6 (zlib's default). Inflate is [`crate::decode`]'s.
//!
//! Streaming: input is taken in pieces ([`Deflater::write`]) and the output handed out as it is
//! made ([`Deflater::output`]); memory stays near 300 KiB whatever the input's length.

use miniz_oxide::DataFormat;
use miniz_oxide::deflate::CompressionLevel;
use miniz_oxide::deflate::core::{CompressorOxide, TDEFLFlush, TDEFLStatus, compress};

const SCRATCH: usize = 1 << 16;

pub struct Deflater {
    state: Box<CompressorOxide>,
    out: Vec<u8>,
}

impl Default for Deflater {
    fn default() -> Deflater {
        Deflater::new()
    }
}

pub fn deflate(data: &[u8]) -> Vec<u8> {
    let mut d = Deflater::new();
    d.write(data);
    d.finish()
}

/// `data` as one gzip member (RFC 1952: no name, no time, the OS unknown), as the native API
/// sends a JSON answer to a client that takes gzip.
pub fn gzip(data: &[u8]) -> Vec<u8> {
    gzip_member(&deflate(data), crate::decode::crc32(data), data.len())
}

/// Raw deflate data of `len` bytes whose CRC-32 is `crc` wrapped as one gzip member (RFC 1952).
pub fn gzip_member(deflated: &[u8], crc: u32, len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(deflated.len() + 18);
    out.extend_from_slice(&[0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff]);
    out.extend_from_slice(deflated);
    out.extend_from_slice(&crc.to_le_bytes());
    // ISIZE is the length modulo 2^32.
    out.extend_from_slice(&(len as u32).to_le_bytes());
    out
}

impl Deflater {
    pub fn new() -> Deflater {
        Deflater {
            state: Box::new(CompressorOxide::with_format_and_level(DataFormat::Raw, CompressionLevel::DefaultLevel)),
            out: Vec::new(),
        }
    }

    /// More input. What is ready of the output is in [`Deflater::output`].
    pub fn write(&mut self, mut data: &[u8]) {
        while !data.is_empty() {
            data = &data[self.step(data, TDEFLFlush::None).0..];
        }
    }

    /// The output made so far and not yet taken: the caller takes it (and clears it) as it likes.
    pub fn output(&mut self) -> &mut Vec<u8> {
        &mut self.out
    }

    /// The rest of the output, the stream ended.
    pub fn finish(mut self) -> Vec<u8> {
        while self.step(&[], TDEFLFlush::Finish).1 != TDEFLStatus::Done {}
        self.out
    }

    /// Compresses some of `data`; returns how much it took and the status.
    fn step(&mut self, data: &[u8], flush: TDEFLFlush) -> (usize, TDEFLStatus) {
        let at = self.out.len();
        self.out.resize(at + SCRATCH, 0);
        let (status, taken, made) = compress(&mut self.state, data, &mut self.out[at..], flush);
        assert!(matches!(status, TDEFLStatus::Okay | TDEFLStatus::Done), "miniz_oxide: {status:?}");
        self.out.truncate(at + made);
        (taken, status)
    }
}

#[cfg(test)]
mod tests;
