//! dredgr's CRC-32 and Adler-32 (`decode/checksum.rs`, by instructions where the processor has
//! them) against bit-at-a-time references written from their definitions, whole and continued
//! from a split point. The input's first two bytes give the split point, the rest is the data.

use dredgr_server::decode::{adler32, crc32, crc32_update};

/// Panics when a checksum differs from the reference.
pub fn check(input: &[u8]) {
    let Some((head, data)) = input.split_first_chunk::<2>() else { return };
    let crc = reference_crc32(data);
    assert_eq!(crc32(data), crc, "CRC-32 of {} bytes", data.len());
    let split = usize::from(u16::from_le_bytes(*head)) % (data.len() + 1);
    let (a, b) = data.split_at(split);
    assert_eq!(crc32_update(crc32(a), b), crc, "CRC-32 of {} bytes continued after {split}", data.len());
    assert_eq!(adler32(data), reference_adler32(data), "Adler-32 of {} bytes", data.len());
}

/// CRC-32 of ISO 3309: reflected polynomial 0xEDB88320, register and result inverted.
fn reference_crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &byte in data {
        c ^= u32::from(byte);
        for _ in 0..8 {
            c = if c & 1 == 1 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
        }
    }
    !c
}

/// Adler-32 of RFC 1950: the sums of the bytes and of those sums, each modulo 65521.
fn reference_adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + u32::from(byte)) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}
