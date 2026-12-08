//! CRC-32 and Adler-32, with the SIMD versions: the only `unsafe` of the decoders lives here.

static CRC_TABLES: [[u32; 256]; 8] = crc_tables();

const fn crc_tables() -> [[u32; 256]; 8] {
    let mut t = [[0u32; 256]; 8];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        t[0][i] = c;
        i += 1;
    }
    let mut i = 0;
    while i < 256 {
        let mut j = 1;
        while j < 8 {
            t[j][i] = (t[j - 1][i] >> 8) ^ t[0][(t[j - 1][i] & 0xff) as usize];
            j += 1;
        }
        i += 1;
    }
    t
}

/// CRC-32 (ISO 3309, gzip's): on x86_64 by carry-less multiplication where the processor has
/// it (`PCLMULQDQ`, folding 64 bytes a step, the method of Intel's "Fast CRC Computation for
/// Generic Polynomials Using PCLMULQDQ"), on arm64 by the CRC32X instruction where the
/// processor has it (optional in ARMv8.0), eight bytes a step by tables otherwise and for the
/// tail.
pub fn crc32(data: &[u8]) -> u32 {
    crc32_update(0, data)
}

/// [`crc32`] continued: the CRC-32 of the bytes that gave `crc` followed by `data`
/// (`crc32_update(0, d) == crc32(d)`), for data read in pieces.
pub fn crc32_update(crc: u32, data: &[u8]) -> u32 {
    #[cfg(target_arch = "x86_64")]
    if data.len() >= 64
        && std::arch::is_x86_feature_detected!("pclmulqdq")
        && std::arch::is_x86_feature_detected!("sse4.1")
    {
        let whole = data.len() & !15;
        // SAFETY: the features the function is compiled for were detected just above.
        let c = unsafe { clmul::crc32(!crc, &data[..whole]) };
        return !crc32_tables(c, &data[whole..]);
    }
    #[cfg(target_arch = "aarch64")]
    if data.len() >= 8 && std::arch::is_aarch64_feature_detected!("crc") {
        // SAFETY: the feature the function is compiled for was detected just above.
        return !unsafe { armv8::crc32(!crc, data) };
    }
    !crc32_tables(!crc, data)
}

/// The CRC register `c` (not inverted) after `data`, eight bytes a step.
pub(super) fn crc32_tables(mut c: u32, data: &[u8]) -> u32 {
    let t = &CRC_TABLES;
    let (chunks, tail) = data.as_chunks::<8>();
    for ch in chunks {
        let a = u32::from_le_bytes([ch[0], ch[1], ch[2], ch[3]]) ^ c;
        let b = u32::from_le_bytes([ch[4], ch[5], ch[6], ch[7]]);
        c = t[7][(a & 0xff) as usize]
            ^ t[6][((a >> 8) & 0xff) as usize]
            ^ t[5][((a >> 16) & 0xff) as usize]
            ^ t[4][(a >> 24) as usize]
            ^ t[3][(b & 0xff) as usize]
            ^ t[2][((b >> 8) & 0xff) as usize]
            ^ t[1][((b >> 16) & 0xff) as usize]
            ^ t[0][(b >> 24) as usize];
    }
    for &x in tail {
        c = t[0][((c ^ u32::from(x)) & 0xff) as usize] ^ (c >> 8);
    }
    c
}

#[cfg(target_arch = "x86_64")]
mod clmul {
    use std::arch::x86_64::*;

    // The bit-reflected constants for CRC-32's polynomial 0x04c11db7: x^(4*128+32) and
    // x^(4*128-32) mod P (fold by 64 bytes), x^(128+32) and x^(128-32) mod P (by 16 bytes),
    // x^64 mod P, and P with its Barrett constant (Intel's paper, appendix).
    const K1K2: [u64; 2] = [0x0001_5444_2bd4, 0x0001_c6e4_1596];
    const K3K4: [u64; 2] = [0x0001_7519_97d0, 0x0000_ccaa_009e];
    const K5: u64 = 0x0001_63cd_6124;
    const POLY: [u64; 2] = [0x0001_db71_0641, 0x0001_f701_1641];

    fn pair(v: [u64; 2]) -> __m128i {
        // SAFETY: SSE2 is part of x86_64.
        unsafe { _mm_set_epi64x(v[1] as i64, v[0] as i64) }
    }

    /// The CRC register `c` (not inverted) after `data`: at least 64 bytes, a multiple of 16.
    #[target_feature(enable = "pclmulqdq,sse4.1")]
    pub(super) unsafe fn crc32(c: u32, data: &[u8]) -> u32 {
        debug_assert!(data.len() >= 64 && data.len().is_multiple_of(16));
        let load = |at: usize| -> __m128i {
            let block: &[u8; 16] = data[at..at + 16].try_into().expect("16 bytes");
            // SAFETY: an unaligned load of 16 bytes that are there.
            unsafe { _mm_loadu_si128(block.as_ptr().cast()) }
        };
        let fold = |x: __m128i, k: __m128i, next: __m128i| {
            _mm_xor_si128(_mm_xor_si128(_mm_clmulepi64_si128(x, k, 0x00), _mm_clmulepi64_si128(x, k, 0x11)), next)
        };
        let mut x1 = _mm_xor_si128(load(0), _mm_cvtsi32_si128(c as i32));
        let (mut x2, mut x3, mut x4) = (load(16), load(32), load(48));
        let mut at = 64;
        let k = pair(K1K2);
        while data.len() - at >= 64 {
            x1 = fold(x1, k, load(at));
            x2 = fold(x2, k, load(at + 16));
            x3 = fold(x3, k, load(at + 32));
            x4 = fold(x4, k, load(at + 48));
            at += 64;
        }
        let k = pair(K3K4);
        x1 = fold(x1, k, x2);
        x1 = fold(x1, k, x3);
        x1 = fold(x1, k, x4);
        while data.len() - at >= 16 {
            x1 = fold(x1, k, load(at));
            at += 16;
        }
        // 128 bits to 64.
        let mask = _mm_setr_epi32(!0, 0, !0, 0);
        let x2 = _mm_clmulepi64_si128(x1, k, 0x10);
        x1 = _mm_xor_si128(_mm_srli_si128(x1, 8), x2);
        let x2 = _mm_srli_si128(x1, 4);
        x1 = _mm_xor_si128(_mm_clmulepi64_si128(_mm_and_si128(x1, mask), _mm_set_epi64x(0, K5 as i64), 0x00), x2);
        // Barrett reduction to 32.
        let p = pair(POLY);
        let x2 = _mm_clmulepi64_si128(_mm_and_si128(x1, mask), p, 0x10);
        let x2 = _mm_clmulepi64_si128(_mm_and_si128(x2, mask), p, 0x00);
        _mm_extract_epi32(_mm_xor_si128(x1, x2), 1) as u32
    }
}

#[cfg(target_arch = "aarch64")]
mod armv8 {
    use std::arch::aarch64::{__crc32b, __crc32d};

    /// The CRC register `c` (not inverted) after `data`, by the CRC32X instruction eight bytes
    /// a step (its polynomial is gzip's 0x04c11db7, bit-reflected) and CRC32B for the tail.
    #[target_feature(enable = "crc")]
    pub(super) unsafe fn crc32(mut c: u32, data: &[u8]) -> u32 {
        let (chunks, tail) = data.as_chunks::<8>();
        for ch in chunks {
            c = __crc32d(c, u64::from_le_bytes(*ch));
        }
        for &x in tail {
            c = __crc32b(c, x);
        }
        c
    }
}

/// Adler-32 (zlib's): by AVX2 where the processor has it, else [`adler32_lanes`].
pub fn adler32(data: &[u8]) -> u32 {
    #[cfg(target_arch = "x86_64")]
    if data.len() >= 64 && std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: the feature the function is compiled for was detected just above.
        return unsafe { adler_avx2::adler32(data) };
    }
    adler32_lanes(data)
}

/// Adler-32, 32 lanes at a time: per lane the sum of its bytes (`va`) and the sum of
/// those sums before each block (`vp`), from which `b` follows (each block adds 32 times the `a`
/// it starts with plus its bytes weighted by their distance from its end). The compiler turns
/// the lane loops into vector code (SSE2 in the x86_64 baseline).
pub(super) fn adler32_lanes(data: &[u8]) -> u32 {
    const LANES: usize = 32;
    const MOD: u64 = 65521;
    let (mut a, mut b) = (1u64, 0u64);
    /// The most blocks whose every lane sum, and `LANES` times their total, fit a `u32`.
    const BLOCKS_IN_U32: usize = 173;
    for chunk in data.chunks(BLOCKS_IN_U32 * LANES) {
        let (blocks, tail) = chunk.as_chunks::<LANES>();
        let (mut va, mut vp) = ([0u32; LANES], [0u32; LANES]);
        let mut n = 0u64;
        for block in blocks {
            for i in 0..LANES {
                vp[i] += va[i];
                va[i] += u32::from(block[i]);
            }
            n += 1;
        }
        let sum_a: u64 = va.iter().map(|&v| u64::from(v)).sum();
        let sum_p: u64 = vp.iter().map(|&v| u64::from(v)).sum();
        let weighted: u64 = va.iter().enumerate().map(|(i, &v)| (LANES - i) as u64 * u64::from(v)).sum();
        b += a * LANES as u64 * n + LANES as u64 * sum_p + weighted;
        a += sum_a;
        for &x in tail {
            a += u64::from(x);
            b += a;
        }
        a %= MOD;
        b %= MOD;
    }
    ((b << 16) | a) as u32
}

#[cfg(target_arch = "x86_64")]
mod adler_avx2 {
    use std::arch::x86_64::*;

    /// Adler-32 as [`super::adler32_lanes`] computes it, a 32-byte block a step: `vsad` gets the
    /// block's sum (four 64-bit lanes, `_mm256_sad_epu8`), `vprev` the sums of the blocks before
    /// it, `vw` the bytes weighted 32 down to 1 (`_mm256_maddubs_epi16`: pairs at most 255 x 63,
    /// no saturation; then `_mm256_madd_epi16` into eight 32-bit lanes, at most 173 x 32,640).
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn adler32(data: &[u8]) -> u32 {
        const MOD: u64 = 65521;
        let (mut a, mut b) = (1u64, 0u64);
        let weights = _mm256_setr_epi8(
            32, 31, 30, 29, 28, 27, 26, 25, 24, 23, 22, 21, 20, 19, 18, 17, 16, 15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5,
            4, 3, 2, 1,
        );
        let ones = _mm256_set1_epi16(1);
        let zero = _mm256_setzero_si256();
        let lanes64 = |v: __m256i| -> u64 {
            let mut x = [0u64; 4];
            // SAFETY: an unaligned store of 32 bytes into an array of 32 bytes.
            unsafe { _mm256_storeu_si256(x.as_mut_ptr().cast(), v) };
            x.iter().sum()
        };
        let lanes32 = |v: __m256i| -> u64 {
            let mut x = [0u32; 8];
            // SAFETY: as above.
            unsafe { _mm256_storeu_si256(x.as_mut_ptr().cast(), v) };
            x.iter().map(|&v| u64::from(v)).sum()
        };
        for chunk in data.chunks(173 * 32) {
            let (blocks, tail) = chunk.as_chunks::<32>();
            let (mut vsum, mut vprev, mut vw) = (zero, zero, zero);
            for block in blocks {
                // SAFETY: an unaligned load of the block's 32 bytes.
                let v = unsafe { _mm256_loadu_si256(block.as_ptr().cast()) };
                vprev = _mm256_add_epi64(vprev, vsum);
                vsum = _mm256_add_epi64(vsum, _mm256_sad_epu8(v, zero));
                vw = _mm256_add_epi32(vw, _mm256_madd_epi16(_mm256_maddubs_epi16(v, weights), ones));
            }
            let n = blocks.len() as u64;
            b += a * 32 * n + 32 * lanes64(vprev) + lanes32(vw);
            a += lanes64(vsum);
            for &x in tail {
                a += u64::from(x);
                b += a;
            }
            a %= MOD;
            b %= MOD;
        }
        ((b << 16) | a) as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adler32_ways_agree() {
        fn reference(data: &[u8]) -> u32 {
            let (mut a, mut b) = (1u32, 0u32);
            for &x in data {
                a = (a + u32::from(x)) % 65521;
                b = (b + a) % 65521;
            }
            (b << 16) | a
        }
        let mixed: Vec<u8> = (0..40_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        let full = vec![0xffu8; 40_000];
        let chunk: usize = 173 * 32;
        let mut lengths: Vec<usize> = (0..300).collect();
        for k in 1..6usize {
            lengths.extend((k * chunk).saturating_sub(40)..k * chunk + 40);
        }
        lengths.push(39_000);
        for data in [&mixed, &full] {
            for off in 0..32 {
                for &n in &lengths {
                    let d = &data[off..off + n];
                    let want = reference(d);
                    assert_eq!(adler32_lanes(d), want, "lanes, {n} bytes at {off}");
                    assert_eq!(adler32(d), want, "{n} bytes at {off}");
                    #[cfg(target_arch = "x86_64")]
                    if n >= 32 && std::arch::is_x86_feature_detected!("avx2") {
                        // SAFETY: the feature was detected just above.
                        assert_eq!(unsafe { adler_avx2::adler32(d) }, want, "AVX2, {n} bytes at {off}");
                    }
                }
            }
        }
    }
}
