//! dredgr's raw deflate, zlib and gzip decoding against `miniz_oxide`'s inflate: the same bytes
//! or both reject, and never more output than the limit.
//!
//! The input's first byte picks the wrapper (its value modulo 3: raw deflate, a `deflate`
//! body, a `gzip` body) and the limit (the next two bits); the rest is the stream.

use dredgr_server::decode::{self, Broken};
use miniz_oxide::inflate::TINFLStatus;
use miniz_oxide::inflate::core::{DecompressorOxide, decompress, inflate_flags};

const LIMITS: [usize; 4] = [1 << 20, 4096, 255, 1];

/// What the reference decoding gave.
enum Want {
    Body(Vec<u8>),
    TooLarge,
    Bad,
}

impl std::fmt::Debug for Want {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Want::Body(out) => write!(f, "{} bytes", out.len()),
            Want::TooLarge => f.write_str("too large"),
            Want::Bad => f.write_str("broken"),
        }
    }
}

/// Panics when dredgr's decoding differs from the reference or goes over the limit.
pub fn check(input: &[u8]) {
    let Some((&head, data)) = input.split_first() else { return };
    let limit = LIMITS[usize::from(head / 3 % 4)];
    let (got, want) = match head % 3 {
        // `decode::decode` passes an empty body on as it is, whatever its coding.
        1 if data.is_empty() => (body("deflate", data, limit), Want::Body(Vec::new())),
        2 if data.is_empty() => (body("gzip", data, limit), Want::Body(Vec::new())),
        0 => (decode::inflate_raw(data, limit), raw(data, limit)),
        1 => (body("deflate", data, limit), deflate(data, limit)),
        _ => (body("gzip", data, limit), gzip(data, limit)),
    };
    if let Ok(out) = &got {
        assert!(out.len() <= limit, "{} bytes decoded past the limit of {limit}", out.len());
    }
    match (&got, &want) {
        (Ok(out), Want::Body(expected)) => assert!(out == expected, "decoded bytes differ"),
        // Which fault a decoder meets first in a stream that is both cut short and too large
        // depends on how far ahead it checks its input: either rejection is right.
        (Err(_), Want::TooLarge | Want::Bad) => {}
        _ => panic!("dredgr: {:?}, reference: {want:?}", got.as_ref().map(Vec::len)),
    }
}

/// An HTTP body under `Content-Encoding: <coding>`, as dredgr decodes a site's answer.
fn body(coding: &str, data: &[u8], limit: usize) -> Result<Vec<u8>, Broken> {
    let mut headers = vec![("content-encoding".to_string(), coding.to_string())];
    decode::decode(&mut headers, data.to_vec(), limit)
}

/// One raw deflate stream with `miniz_oxide`: what it decodes to and how many input bytes it
/// used. The output buffer is one byte over the room left, so that a stream filling the room
/// exactly is told apart from one going past it.
fn inflate(data: &[u8], room: usize, zlib: bool) -> Result<(Vec<u8>, usize), Want> {
    let mut flags = inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF;
    if zlib {
        flags |= inflate_flags::TINFL_FLAG_PARSE_ZLIB_HEADER | inflate_flags::TINFL_FLAG_COMPUTE_ADLER32;
    }
    let mut out = vec![0; room + 1];
    let (status, used, written) = decompress(&mut DecompressorOxide::new(), data, &mut out, 0, flags);
    match status {
        _ if written > room => Err(Want::TooLarge),
        TINFLStatus::Done => {
            out.truncate(written);
            Ok((out, used))
        }
        TINFLStatus::HasMoreOutput => Err(Want::TooLarge),
        _ => Err(Want::Bad),
    }
}

fn raw(data: &[u8], limit: usize) -> Want {
    match inflate(data, limit, false) {
        Ok((out, _)) => Want::Body(out),
        Err(e) => e,
    }
}

/// A `deflate` body: a zlib stream when its first two bytes are a zlib header, else (or when
/// the zlib stream is broken) raw deflate data, as browsers read it.
fn deflate(data: &[u8], limit: usize) -> Want {
    let header = data.len() >= 2
        && data[0] & 0x0f == 8
        && data[0] >> 4 <= 7
        && (u16::from(data[0]) << 8 | u16::from(data[1])) % 31 == 0;
    if header {
        match inflate(data, limit, true) {
            Ok((out, used)) if data.get(used.saturating_sub(4)..used) == Some(&adler32(&out).to_be_bytes()) => {
                return Want::Body(out);
            }
            Err(Want::TooLarge) => return Want::TooLarge,
            _ => {}
        }
    }
    raw(data, limit)
}

/// A gzip body (RFC 1952): every member, bytes after a complete member that do not start
/// another ignored.
fn gzip(data: &[u8], limit: usize) -> Want {
    let mut out = Vec::new();
    let mut rest = data;
    let mut first = true;
    loop {
        if !first && !rest.starts_with(&[0x1f, 0x8b]) {
            return Want::Body(out);
        }
        first = false;
        match member(rest, limit - out.len()) {
            Ok((body, used)) => {
                out.extend_from_slice(&body);
                rest = &rest[used..];
            }
            Err(e) => return e,
        }
    }
}

/// One gzip member: its decoded bytes and its length.
fn member(data: &[u8], room: usize) -> Result<(Vec<u8>, usize), Want> {
    let header = data.get(..10).ok_or(Want::Bad)?;
    if header[..3] != [0x1f, 0x8b, 8] || header[3] & 0xe0 != 0 {
        return Err(Want::Bad);
    }
    let flags = header[3];
    let mut at = 10;
    if flags & 0x04 != 0 {
        let len = data.get(at..at + 2).ok_or(Want::Bad)?;
        at += 2 + usize::from(u16::from_le_bytes([len[0], len[1]]));
    }
    for flag in [0x08, 0x10] {
        if flags & flag != 0 {
            at += data.get(at..).and_then(|r| r.iter().position(|&b| b == 0)).ok_or(Want::Bad)? + 1;
        }
    }
    if flags & 0x02 != 0 {
        let want = data.get(at..at + 2).ok_or(Want::Bad)?;
        if crc32(&data[..at]) as u16 != u16::from_le_bytes([want[0], want[1]]) {
            return Err(Want::Bad);
        }
        at += 2;
    }
    let (out, used) = inflate(data.get(at..).ok_or(Want::Bad)?, room, false)?;
    at += used;
    let trailer = data.get(at..at + 8).ok_or(Want::Bad)?;
    if u32::from_le_bytes(trailer[..4].try_into().unwrap()) != crc32(&out)
        || u32::from_le_bytes(trailer[4..].try_into().unwrap()) != out.len() as u32
    {
        return Err(Want::Bad);
    }
    Ok((out, at + 8))
}

/// Adler-32 (RFC 1950), checked here: `miniz_oxide` skips its own check in a fuzzing build.
fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + u32::from(byte)) % 65521;
        b = (b + a) % 65521;
    }
    b << 16 | a
}

/// CRC-32 (ISO-HDLC), a bit at a time: slow and plainly right.
fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { crc >> 1 ^ 0xedb8_8320 } else { crc >> 1 };
        }
    }
    !crc
}
