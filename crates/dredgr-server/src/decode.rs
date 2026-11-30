//! Compressed answers (Z-b, D-153 (4), D-154): the body a site sent with a `Content-Encoding`,
//! decoded before anything reads it, for searches, logins and grabs alike.
//!
//! The rule (D-153 (4)): `gzip` and `x-gzip`, `deflate` (a zlib stream, or raw deflate data
//! when the first two bytes are not a zlib header, as browsers read it) and `br` are decoded;
//! names are case-insensitive; a list is undone last to first; `identity` is skipped. Every
//! gzip member is decoded; bytes after a complete member that do not start another are ignored.
//! A coding dredgr does not know stops the decoding there and the body goes on as it is then
//! (a plain body under a wrong name keeps working). A damaged stream, a wrong CRC-32, length or
//! Adler-32, a body named gzip that is not, and a stream that ends before its end are a broken
//! answer ([`Broken`]), never part of a page taken for all of it. The decoded size is bounded
//! like a plain body's, checked while decoding.
//!
//! Inflate, CRC-32 and Adler-32 are dredgr's own (measured against `miniz_oxide` in D-154;
//! inflate's fast loop, which keeps data-dependent branches out of the common case, D-156);
//! brotli too ([`brotli`], D-157), held to RFC 7932's windows (no large-window streams).

use std::fmt;

/// Why a body could not be decoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Broken {
    /// The decoded body would be larger than the limit.
    TooLarge,
    /// The coding named and what is wrong with the data.
    Data(&'static str, &'static str),
}

impl fmt::Display for Broken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Broken::TooLarge => f.write_str("the decoded answer is too large"),
            Broken::Data(coding, why) => write!(f, "{coding} data {why}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Coding {
    Gzip,
    Deflate,
    Br,
}

impl Coding {
    /// `None`: not a coding dredgr decodes; `Some(None)`: `identity`.
    fn named(name: &str) -> Option<Option<Coding>> {
        let is = |n: &str| name.eq_ignore_ascii_case(n);
        if is("gzip") || is("x-gzip") {
            Some(Some(Coding::Gzip))
        } else if is("deflate") {
            Some(Some(Coding::Deflate))
        } else if is("br") {
            Some(Some(Coding::Br))
        } else if is("identity") {
            Some(None)
        } else {
            None
        }
    }

    fn name(self) -> &'static str {
        match self {
            Coding::Gzip => "gzip",
            Coding::Deflate => "deflate",
            Coding::Br => "br",
        }
    }
}

/// The body as the site meant it: every `Content-Encoding` dredgr knows undone, last applied
/// first. When anything was undone, `headers` keep only the codings left (none: no
/// `Content-Encoding` line) and lose `Content-Length`, which described the encoded body.
/// Names in `headers` are lower-case (`h1::Head`). An empty body is left as it is.
pub fn decode(headers: &mut Vec<(String, String)>, body: Vec<u8>, limit: usize) -> Result<Vec<u8>, Broken> {
    if body.is_empty() || !headers.iter().any(|(k, _)| k == "content-encoding") {
        return Ok(body);
    }
    let mut codings: Vec<&str> = headers.iter().filter(|(k, _)| k == "content-encoding").flat_map(|(_, v)| v.split(',')).map(str::trim).filter(|c| !c.is_empty()).collect();
    let mut body = body;
    let mut changed = false;
    while let Some(&last) = codings.last() {
        match Coding::named(last) {
            None => break,
            Some(None) => {}
            Some(Some(coding)) => {
                body = undo(coding, &body, limit)?;
                changed = true;
            }
        }
        codings.pop();
    }
    if changed {
        let left = codings.join(", ");
        headers.retain(|(k, _)| k != "content-encoding" && k != "content-length");
        if !left.is_empty() {
            headers.push(("content-encoding".into(), left));
        }
    }
    Ok(body)
}

fn undo(coding: Coding, data: &[u8], limit: usize) -> Result<Vec<u8>, Broken> {
    let fail = |why| Broken::Data(coding.name(), why);
    let mut out = Vec::new();
    match coding {
        Coding::Gzip => gunzip(data, &mut out, limit).map_err(|e| e.named(fail))?,
        Coding::Deflate => {
            out.reserve(data.len().saturating_mul(4).min(limit));
            let zlib = data.len() >= 2 && data[0] & 0x0f == 8 && data[0] >> 4 <= 7 && (u16::from(data[0]) << 8 | u16::from(data[1])) % 31 == 0;
            let tried = if zlib { unzlib(data, &mut out, limit) } else { Err(Error::Bad("")) };
            match tried {
                Ok(()) => {}
                Err(Error::TooLarge) => return Err(Broken::TooLarge),
                // Not a zlib stream after all, or not one: raw deflate data (some servers send
                // it so, and its first bytes can look like a zlib header).
                Err(zlib_error) => {
                    out.clear();
                    let raw = inflate(data, &mut out, limit);
                    match (raw, zlib) {
                        (Ok(_), _) => {}
                        (Err(Error::TooLarge), _) => return Err(Broken::TooLarge),
                        (Err(_), true) => return Err(zlib_error.named(fail)),
                        (Err(e), false) => return Err(e.named(fail)),
                    }
                }
            }
        }
        Coding::Br => unbrotli(data, &mut out, limit).map_err(|e| e.named(fail))?,
    }
    Ok(out)
}

/// What went wrong inside a stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Error {
    TooLarge,
    /// The data ends before the stream does.
    Cut,
    Bad(&'static str),
}

impl Error {
    fn named(self, fail: impl Fn(&'static str) -> Broken) -> Broken {
        match self {
            Error::TooLarge => Broken::TooLarge,
            Error::Cut => fail("ends before its end (cut short)"),
            Error::Bad(why) => fail(why),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// gzip (RFC 1952) and zlib (RFC 1950)

const FTEXT_HCRC: u8 = 0x02;
const FEXTRA: u8 = 0x04;
const FNAME: u8 = 0x08;
const FCOMMENT: u8 = 0x10;

/// Every member of a gzip file, into `out`. Bytes after a complete member that do not start
/// another one are ignored.
fn gunzip(data: &[u8], out: &mut Vec<u8>, limit: usize) -> Result<(), Error> {
    // The last member's ISIZE is the whole size when there is one member: a good first guess.
    if data.len() >= 18 {
        let isize = u32::from_le_bytes(data[data.len() - 4..].try_into().expect("4 bytes")) as usize;
        out.reserve(isize.min(data.len().saturating_mul(1032)).clamp(data.len(), limit.max(data.len())) + ROOM);
    }
    let mut rest = data;
    let mut first = true;
    loop {
        if !first && !rest.starts_with(&[0x1f, 0x8b]) {
            return Ok(());
        }
        if rest.len() < 10 {
            let looks = rest.iter().zip([0x1f, 0x8b]).all(|(a, b)| *a == b);
            return Err(if looks { Error::Cut } else { Error::Bad("is not gzip data") });
        }
        if rest[..2] != [0x1f, 0x8b] {
            return Err(Error::Bad("is not gzip data"));
        }
        if rest[2] != 8 {
            return Err(Error::Bad("uses an unknown compression method"));
        }
        let flags = rest[3];
        if flags & 0xe0 != 0 {
            return Err(Error::Bad("has reserved header flags set"));
        }
        let mut at = 10;
        if flags & FEXTRA != 0 {
            let len = rest.get(at..at + 2).ok_or(Error::Cut)?;
            at += 2 + usize::from(u16::from_le_bytes([len[0], len[1]]));
        }
        for flag in [FNAME, FCOMMENT] {
            if flags & flag != 0 {
                at += rest.get(at..).and_then(|r| r.iter().position(|&b| b == 0)).ok_or(Error::Cut)? + 1;
            }
        }
        if flags & FTEXT_HCRC != 0 {
            let want = rest.get(at..at + 2).ok_or(Error::Cut)?;
            if (crc32(&rest[..at]) & 0xffff) as u16 != u16::from_le_bytes([want[0], want[1]]) {
                return Err(Error::Bad("has a wrong header CRC"));
            }
            at += 2;
        }
        let deflated = rest.get(at..).ok_or(Error::Cut)?;
        let start = out.len();
        let used = inflate(deflated, out, limit)?;
        let trailer = deflated.get(used..used + 8).ok_or(Error::Cut)?;
        let crc = u32::from_le_bytes(trailer[..4].try_into().expect("4 bytes"));
        let size = u32::from_le_bytes(trailer[4..].try_into().expect("4 bytes"));
        if crc32(&out[start..]) != crc {
            return Err(Error::Bad("has a wrong CRC-32"));
        }
        if (out.len() - start) as u32 != size {
            return Err(Error::Bad("has a wrong length"));
        }
        rest = &deflated[used + 8..];
        first = false;
    }
}

/// A zlib stream (header already checked by the caller to look like one).
fn unzlib(data: &[u8], out: &mut Vec<u8>, limit: usize) -> Result<(), Error> {
    if data[1] & 0x20 != 0 {
        return Err(Error::Bad("needs a preset dictionary"));
    }
    let start = out.len();
    let used = inflate(&data[2..], out, limit)?;
    let sum = data.get(2 + used..2 + used + 4).ok_or(Error::Cut)?;
    if adler32(&out[start..]) != u32::from_be_bytes(sum.try_into().expect("4 bytes")) {
        return Err(Error::Bad("has a wrong Adler-32"));
    }
    Ok(())
}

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

/// CRC-32 (ISO 3309, gzip's): by carry-less multiplication where the processor has it
/// (`PCLMULQDQ`, folding 64 bytes a step, the method of Intel's "Fast CRC Computation for
/// Generic Polynomials Using PCLMULQDQ"), eight bytes a step by tables otherwise and for the
/// tail.
pub fn crc32(data: &[u8]) -> u32 {
    crc32_update(0, data)
}

/// [`crc32`] continued: the CRC-32 of the bytes that gave `crc` followed by `data`
/// (`crc32_update(0, d) == crc32(d)`), for data read in pieces.
pub fn crc32_update(crc: u32, data: &[u8]) -> u32 {
    // Elsewhere (arm64, D-307) the tables do it all.
    #[cfg_attr(not(target_arch = "x86_64"), allow(unused_mut))]
    let mut c = !crc;
    #[cfg_attr(not(target_arch = "x86_64"), allow(unused_mut))]
    let mut rest = data;
    #[cfg(target_arch = "x86_64")]
    if rest.len() >= 64 && std::arch::is_x86_feature_detected!("pclmulqdq") && std::arch::is_x86_feature_detected!("sse4.1") {
        let whole = rest.len() & !15;
        // SAFETY: the features the function is compiled for were detected just above.
        c = unsafe { clmul::crc32(c, &rest[..whole]) };
        rest = &rest[whole..];
    }
    !crc32_tables(c, rest)
}

/// The CRC register `c` (not inverted) after `data`, eight bytes a step.
fn crc32_tables(mut c: u32, data: &[u8]) -> u32 {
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
        let fold = |x: __m128i, k: __m128i, next: __m128i| _mm_xor_si128(_mm_xor_si128(_mm_clmulepi64_si128(x, k, 0x00), _mm_clmulepi64_si128(x, k, 0x11)), next);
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

/// Adler-32 (zlib's): by AVX2 where the processor has it (V12-n, D-424: 3.6 times the lanes
/// below), else [`adler32_lanes`].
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
fn adler32_lanes(data: &[u8]) -> u32 {
    const LANES: usize = 32;
    const MOD: u64 = 65521;
    let (mut a, mut b) = (1u64, 0u64);
    // 173 blocks of 32 (5536 bytes) keep every lane sum, and 32 times their total, in a u32.
    for chunk in data.chunks(173 * LANES) {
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
        let weights = _mm256_setr_epi8(32, 31, 30, 29, 28, 27, 26, 25, 24, 23, 22, 21, 20, 19, 18, 17, 16, 15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1);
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

// ---------------------------------------------------------------------------------------------
// Inflate (RFC 1951)

/// The input as a stream of bits, least significant first. Up to 64 bits are held; `n` of
/// them are valid. The bits above `n` are either zero or the next input bytes in their places,
/// so a refill may OR the same bytes in again.
#[derive(Clone, Copy)]
struct Bits<'a> {
    input: &'a [u8],
    pos: usize,
    buf: u64,
    n: u32,
}

impl Bits<'_> {
    #[inline(always)]
    fn refill(&mut self) {
        if let Some(word) = self.input.get(self.pos..self.pos + 8) {
            self.buf |= u64::from_le_bytes(word.try_into().expect("8 bytes")) << self.n;
            self.pos += ((63 - self.n) >> 3) as usize;
            self.n |= 56;
        } else {
            while self.n <= 56 && self.pos < self.input.len() {
                self.buf |= u64::from(self.input[self.pos]) << self.n;
                self.pos += 1;
                self.n += 8;
            }
        }
    }

    /// [`Bits::refill`] when at least 8 input bytes are left: to 56 bits or more.
    #[inline(always)]
    fn refill_whole(&mut self) {
        let word: [u8; 8] = self.input[self.pos..self.pos + 8].try_into().expect("8 bytes");
        self.buf |= u64::from_le_bytes(word) << self.n;
        self.pos += ((63 - self.n) >> 3) as usize;
        self.n |= 56;
    }

    #[inline(always)]
    fn take(&mut self, k: u32) -> u32 {
        let v = (self.buf & ((1u64 << k) - 1)) as u32;
        self.buf >>= k;
        self.n -= k;
        v
    }

    #[inline(always)]
    fn bits(&mut self, k: u32) -> Result<u32, Error> {
        if self.n < k {
            self.refill();
            if self.n < k {
                return Err(Error::Cut);
            }
        }
        Ok(self.take(k))
    }

    /// Drops the bits up to the next byte boundary and hands the whole bytes held back to
    /// the input; returns the position of the next byte.
    fn align(&mut self) -> usize {
        let partial = self.n % 8;
        self.take(partial);
        self.pos -= (self.n / 8) as usize;
        self.buf = 0;
        self.n = 0;
        self.pos
    }
}

/// Bits looked up at once; longer codes (rare) are decoded bit by bit.
const FAST_BITS: u32 = 10;
const FAST_MASK: u64 = (1 << FAST_BITS) - 1;

/// A canonical Huffman code: a table of the codes up to [`FAST_BITS`] long (entry: symbol << 4
/// | length, 0 for none) and, for the longer ones, the counts per length and the symbols in code
/// order.
struct Huffman {
    fast: [u16; 1 << FAST_BITS],
    counts: [u16; 16],
    symbols: [u16; 320],
}

impl Huffman {
    fn new() -> Huffman {
        Huffman { fast: [0; 1 << FAST_BITS], counts: [0; 16], symbols: [0; 320] }
    }

    /// Builds the code from its lengths. Over-subscribed lengths are refused; an incomplete set
    /// only when it has codes longer than one bit or `complete` is asked for (zlib's rule: a
    /// single one-bit code, or none, is allowed for the literal and distance codes).
    fn build(&mut self, lengths: &[u8], complete: bool) -> Result<(), Error> {
        self.counts = [0; 16];
        for &l in lengths {
            self.counts[usize::from(l)] += 1;
        }
        self.counts[0] = 0;
        let mut left: i32 = 1;
        let mut max = 0;
        for (len, &count) in self.counts.iter().enumerate().skip(1) {
            left <<= 1;
            left -= i32::from(count);
            if left < 0 {
                return Err(Error::Bad("has an over-subscribed code"));
            }
            if count != 0 {
                max = len;
            }
        }
        if left > 0 && max > 0 && (complete || max != 1) {
            return Err(Error::Bad("has an incomplete code"));
        }
        let mut offs = [0u16; 16];
        for len in 1..15 {
            offs[len + 1] = offs[len] + self.counts[len];
        }
        let mut next = [0u32; 16];
        let mut code = 0u32;
        for len in 1..16 {
            code = (code + u32::from(self.counts[len - 1])) << 1;
            next[len] = code;
        }
        self.fast = [0; 1 << FAST_BITS];
        for (sym, &l) in lengths.iter().enumerate() {
            if l == 0 {
                continue;
            }
            let l = usize::from(l);
            self.symbols[usize::from(offs[l])] = sym as u16;
            offs[l] += 1;
            let c = next[l];
            next[l] += 1;
            if l as u32 <= FAST_BITS {
                let rev = (c.reverse_bits() >> (32 - l)) as usize;
                let entry = (sym as u16) << 4 | l as u16;
                let mut k = rev;
                while k < 1 << FAST_BITS {
                    self.fast[k] = entry;
                    k += 1 << l;
                }
            }
        }
        Ok(())
    }

    #[inline(always)]
    fn decode(&self, b: &mut Bits<'_>) -> Result<u16, Error> {
        if b.n < 15 {
            b.refill();
        }
        let e = self.fast[(b.buf & FAST_MASK) as usize];
        let len = u32::from(e & 15);
        if len != 0 && len <= b.n {
            b.take(len);
            return Ok(e >> 4);
        }
        self.slow(b)
    }

    /// [`Huffman::decode`] when the bit buffer holds at least 15 bits.
    #[inline(always)]
    fn decode_filled(&self, b: &mut Bits<'_>) -> Result<u16, Error> {
        let e = self.fast[(b.buf & FAST_MASK) as usize];
        let len = u32::from(e & 15);
        if len != 0 {
            b.take(len);
            return Ok(e >> 4);
        }
        self.slow(b)
    }

    /// A code longer than [`FAST_BITS`], bit by bit.
    #[inline(always)]
    fn slow(&self, b: &mut Bits<'_>) -> Result<u16, Error> {
        let (sym, len) = self.long(b.buf, b.n)?;
        b.take(len);
        Ok(sym)
    }

    /// The symbol whose code starts `buf` (`n` valid bits) and its length. Takes the bits by
    /// value so that the bit buffer of the caller can stay in registers.
    #[cold]
    #[inline(never)]
    fn long(&self, buf: u64, n: u32) -> Result<(u16, u32), Error> {
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..16u32 {
            if len > n {
                return Err(Error::Cut);
            }
            code |= ((buf >> (len - 1)) & 1) as i32;
            let count = i32::from(self.counts[len as usize]);
            if code - first < count {
                return Ok((self.symbols[(index + code - first) as usize], len));
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(Error::Bad("has an invalid code"))
    }
}

pub(crate) const LEN_BASE: [u16; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
pub(crate) const LEN_EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
pub(crate) const DIST_BASE: [u16; 30] = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577];
pub(crate) const DIST_EXTRA: [u8; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
pub(crate) const CODE_ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

/// Raw deflate data, decoded alone (for `examples/inflate.rs`, D-154).
pub fn inflate_raw(data: &[u8], limit: usize) -> Result<Vec<u8>, Broken> {
    let mut out = Vec::with_capacity(data.len().saturating_mul(4).min(limit));
    inflate(data, &mut out, limit).map_err(|e| e.named(|why| Broken::Data("deflate", why)))?;
    Ok(out)
}

/// The room past the output's end the fast loop keeps: the longest copy (258 bytes) and the
/// 15 bytes a chunked copy may write past its end.
const ROOM: usize = 258 + 16;

/// The output while inflating: `buf[..at]` is decoded; `buf[at..]` is zeroed room that copies
/// may write a little past their end (overwritten by what follows, cut off at the end). Grows
/// by doubling, within the capacity reserved ahead where that is enough, and never past
/// `limit + ROOM`.
struct Window<'a> {
    buf: &'a mut Vec<u8>,
    at: usize,
    /// Where this stream's output starts (distances reach no further back).
    start: usize,
    limit: usize,
}

impl Window<'_> {
    /// At least `n` bytes of room after `at` (`at + n` at most `limit + ROOM`).
    #[inline(always)]
    fn room_for(&mut self, n: usize) {
        if self.at + n > self.buf.len() {
            self.grow(n);
        }
    }

    #[cold]
    #[inline(never)]
    fn grow(&mut self, n: usize) {
        let need = self.at + n;
        // Saturating: a limit near `usize::MAX` (a 32-bit system's, V13-a2) caps nothing.
        let mut want = (self.buf.len() * 2).max(need).max(1 << 15).min(self.limit.saturating_add(ROOM));
        if self.buf.capacity() >= need {
            want = want.min(self.buf.capacity());
        }
        self.buf.resize(want.max(need), 0);
    }
}

/// Raw deflate data into `out` (appended; distances reach back no further than this stream's
/// own output). Returns the bytes of `data` used, up to the byte after the last block.
fn inflate(data: &[u8], out: &mut Vec<u8>, limit: usize) -> Result<usize, Error> {
    let start = out.len();
    let mut w = Window { buf: out, at: start, start, limit };
    let used = blocks(data, &mut w);
    let at = w.at;
    out.truncate(at);
    used
}

fn blocks(data: &[u8], w: &mut Window<'_>) -> Result<usize, Error> {
    let mut b = Bits { input: data, pos: 0, buf: 0, n: 0 };
    let mut lit = Huffman::new();
    let mut dist = Huffman::new();
    let mut fixed_built = false;
    loop {
        let last = b.bits(1)?;
        match b.bits(2)? {
            0 => {
                let at = b.align();
                let head = data.get(at..at + 4).ok_or(Error::Cut)?;
                let len = usize::from(u16::from_le_bytes([head[0], head[1]]));
                if u16::from_le_bytes([head[2], head[3]]) != !(len as u16) {
                    return Err(Error::Bad("has a stored block whose lengths disagree"));
                }
                let bytes = data.get(at + 4..at + 4 + len).ok_or(Error::Cut)?;
                if w.at + len > w.limit {
                    return Err(Error::TooLarge);
                }
                w.room_for(len);
                w.buf[w.at..w.at + len].copy_from_slice(bytes);
                w.at += len;
                b.pos = at + 4 + len;
            }
            1 => {
                if !fixed_built {
                    let mut lengths = [0u8; 288];
                    lengths[..144].fill(8);
                    lengths[144..256].fill(9);
                    lengths[256..280].fill(7);
                    lengths[280..].fill(8);
                    lit.build(&lengths, false)?;
                    dist.build(&[5; 32], false)?;
                    fixed_built = true;
                }
                codes(&mut b, &lit, &dist, w)?;
            }
            2 => {
                dynamic(&mut b, &mut lit, &mut dist)?;
                fixed_built = false;
                codes(&mut b, &lit, &dist, w)?;
            }
            _ => return Err(Error::Bad("has an invalid block type")),
        }
        if last == 1 {
            return Ok(b.align());
        }
    }
}

/// A dynamic block's code lengths, read into `lit` and `dist`.
fn dynamic(b: &mut Bits<'_>, lit: &mut Huffman, dist: &mut Huffman) -> Result<(), Error> {
    let nlen = b.bits(5)? as usize + 257;
    let ndist = b.bits(5)? as usize + 1;
    let ncode = b.bits(4)? as usize + 4;
    if nlen > 286 || ndist > 30 {
        return Err(Error::Bad("has too many length or distance codes"));
    }
    let mut lengths = [0u8; 19];
    for &i in &CODE_ORDER[..ncode] {
        lengths[i] = b.bits(3)? as u8;
    }
    let mut lencode = Huffman::new();
    lencode.build(&lengths, true)?;
    let mut all = [0u8; 286 + 30];
    let mut i = 0;
    while i < nlen + ndist {
        let sym = lencode.decode(b)?;
        let (value, repeat) = match sym {
            0..=15 => (sym as u8, 1),
            16 => {
                if i == 0 {
                    return Err(Error::Bad("repeats a length before the first"));
                }
                (all[i - 1], 3 + b.bits(2)? as usize)
            }
            17 => (0, 3 + b.bits(3)? as usize),
            _ => (0, 11 + b.bits(7)? as usize),
        };
        if i + repeat > nlen + ndist {
            return Err(Error::Bad("repeats lengths past the last code"));
        }
        all[i..i + repeat].fill(value);
        i += repeat;
    }
    if all[256] == 0 {
        return Err(Error::Bad("has no end-of-block code"));
    }
    lit.build(&all[..nlen], false)?;
    dist.build(&all[nlen..nlen + ndist], false)
}

/// One block's literals and copies, up to its end-of-block code.
///
/// While at least 8 input bytes and [`ROOM`] bytes of output room are left, the bit buffer is
/// filled once per symbol without checks (to 56 bits or more: a length code with its extra bits
/// and a distance code with its extra bits take 48 at most) and nothing after it checks for
/// bits; the input's last bytes go the checked way. Those checks are branches that depend on the
/// data and so miss often on a stream the processor has not seen (Z-d). The bit buffer, the
/// output position and the output slice are locals here, so that the byte stores do not make
/// the compiler read them from memory again.
fn codes(b: &mut Bits<'_>, lit: &Huffman, dist: &Huffman, w: &mut Window<'_>) -> Result<(), Error> {
    let (start, limit) = (w.start, w.limit);
    let mut bits = *b;
    let mut at = w.at;
    let done = loop {
        if at + ROOM > w.buf.len() {
            w.at = at;
            w.grow(ROOM);
        }
        let buf = &mut w.buf[..];
        let fast_end = buf.len() - ROOM;
        let mut ended = None;
        while bits.pos + 8 <= bits.input.len() && at <= fast_end {
            bits.refill_whole();
            match step::<false>(&mut bits, lit, dist, buf, &mut at, start, limit) {
                Ok(false) => {}
                end => {
                    ended = Some(end);
                    break;
                }
            }
        }
        if let Some(end) = ended {
            break end;
        }
        // Out of room (grow first), or at the input's last bytes: one step the checked way.
        if at <= fast_end {
            match step::<true>(&mut bits, lit, dist, buf, &mut at, start, limit) {
                Ok(false) => {}
                end => break end,
            }
        }
    };
    *b = bits;
    w.at = at;
    done.map(|_| ())
}

/// One literal or copy into `buf` at `at`, which has [`ROOM`] bytes of room; `true` at the
/// end-of-block code. `CHECKED` false: the caller filled the bit buffer (see [`codes`]).
#[inline(always)]
fn step<const CHECKED: bool>(b: &mut Bits<'_>, lit: &Huffman, dist: &Huffman, buf: &mut [u8], at: &mut usize, start: usize, limit: usize) -> Result<bool, Error> {
    let sym = if CHECKED { lit.decode(b)? } else { lit.decode_filled(b)? };
    if sym < 256 {
        if *at >= limit {
            return Err(Error::TooLarge);
        }
        buf[*at] = sym as u8;
        *at += 1;
        return Ok(false);
    }
    if sym == 256 {
        return Ok(true);
    }
    let s = usize::from(sym - 257);
    if s >= 29 {
        return Err(Error::Bad("has an invalid length code"));
    }
    let extra = u32::from(LEN_EXTRA[s]);
    let len = usize::from(LEN_BASE[s]) + if CHECKED { b.bits(extra)? } else { b.take(extra) } as usize;
    let d = usize::from(if CHECKED { dist.decode(b)? } else { dist.decode_filled(b)? });
    if d >= 30 {
        return Err(Error::Bad("has an invalid distance code"));
    }
    let extra = u32::from(DIST_EXTRA[d]);
    let distance = usize::from(DIST_BASE[d]) + if CHECKED { b.bits(extra)? } else { b.take(extra) } as usize;
    if distance > *at - start {
        return Err(Error::Bad("refers back before its start"));
    }
    if *at + len > limit {
        return Err(Error::TooLarge);
    }
    copy(buf, *at - distance, *at, len);
    *at += len;
    Ok(false)
}

/// Copies `len` bytes (258 at most) from `from` to `to` (after it) in whole chunks, the last
/// one possibly past `len`: `buf` has 15 bytes of room after `to + len`. Each chunk's source
/// lies before its destination by at least the chunk's size, so it is written in full before
/// it is read, and overlapping copies repeat their pattern as they must. Fixed-size chunks
/// rather than one copy of `len` bytes: `memmove`'s branches on the size miss often on a
/// stream the processor has not seen (Z-d).
#[inline(always)]
fn copy(buf: &mut [u8], from: usize, to: usize, len: usize) {
    let distance = to - from;
    // The source at `i`, the destination at `distance + i`: one slice, so that the compiler can
    // see every chunk inside it from the loop's condition alone.
    let span = &mut buf[from..to + len + 15];
    let mut i = 0;
    if distance >= 16 {
        while i < len {
            let chunk: [u8; 16] = span[i..i + 16].try_into().expect("16 bytes");
            span[distance + i..distance + i + 16].copy_from_slice(&chunk);
            i += 16;
        }
    } else if distance >= 8 {
        while i < len {
            let chunk: [u8; 8] = span[i..i + 8].try_into().expect("8 bytes");
            span[distance + i..distance + i + 8].copy_from_slice(&chunk);
            i += 8;
        }
    } else {
        while i < len {
            span[distance + i] = span[i];
            i += 1;
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Brotli (RFC 7932)

mod brotli;
use brotli::unbrotli;

/// The mock's own encoder, for the tests: the bytes row D9 serves.
#[cfg(test)]
#[path = "../../dredgr-mock/src/encode.rs"]
#[allow(dead_code)]
pub(crate) mod mock_encode;

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    use super::mock_encode as encode;
    use encode::Encoding;

    const LIMIT: usize = crate::transport::MAX_BODY;

    fn headers(coding: &str) -> Vec<(String, String)> {
        vec![("content-type".into(), "text/html".into()), ("content-encoding".into(), coding.into()), ("content-length".into(), "1".into())]
    }

    type Headers = Vec<(String, String)>;

    fn decoded(coding: &str, body: &[u8], limit: usize) -> (Result<Vec<u8>, Broken>, Headers) {
        let mut h = headers(coding);
        let r = decode(&mut h, body.to_vec(), limit);
        (r, h)
    }

    /// A page like the bench's: text with markup, repeated rows and numbers.
    fn page(rows: usize) -> Vec<u8> {
        let mut s = String::from("<html><head><title>t</title></head><body><table>");
        for i in 0..rows {
            s.push_str(&format!("<tr><td class=\"name\"><a href=\"/t/{i}\">Some.Show.S{:02}E{:02}.1080p.WEB.h264-GRP{}</a></td><td>{} MB</td><td>{}</td></tr>\n", i % 13, i % 24, i * 7919 % 97, i * 31 % 4000, i * 104_729 % 1000));
        }
        s.push_str("</table></body></html>");
        s.into_bytes()
    }

    /// splitmix64: reproducible bytes without a dependency.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    /// Inputs that reach every kind of block: empty, tiny, text, random (stored blocks at most
    /// levels), long runs (overlapping copies), and bytes with a skewed distribution (codes
    /// longer than the fast table's bits).
    fn inputs() -> Vec<Vec<u8>> {
        let mut r = Rng(7);
        let random: Vec<u8> = (0..70_000).map(|_| r.next() as u8).collect();
        let skewed: Vec<u8> = (0..120_000).map(|_| (r.next().trailing_zeros() as u8).wrapping_mul(7).wrapping_add(if r.below(50) == 0 { r.next() as u8 } else { 0 })).collect();
        let runs: Vec<u8> = (0..50_000).map(|i| if (i / 300) % 2 == 0 { b'a' } else { (i % 3) as u8 }).collect();
        vec![Vec::new(), b"a".to_vec(), b"hello, hello, hello".to_vec(), page(100), page(2000), random, skewed, runs, vec![0; 300_000]]
    }

    #[test]
    fn the_mock_cases_decode_as_d153_says() {
        let page = page(100);
        let cases = [
            (Encoding::Gzip, true),
            (Encoding::GzipChunked, true),
            (Encoding::GzipNamed, true),
            (Encoding::XGzip, true),
            (Encoding::GzipUpper, true),
            (Encoding::Br, true),
            (Encoding::Deflate, true),
            (Encoding::DeflateRaw, true),
            (Encoding::GzipBr, true),
            (Encoding::Identity, true),
            (Encoding::UnknownLabel, true),
            (Encoding::GzipPlain, false),
            (Encoding::GzipCorrupt, false),
            (Encoding::GzipTruncated, false),
            (Encoding::GzipBadCrc, false),
            (Encoding::GzipTrailing, true),
            (Encoding::GzipMulti, true),
            (Encoding::BrTruncated, false),
        ];
        for (case, good) in cases {
            let (r, h) = decoded(case.header(), &case.encode(&page), LIMIT);
            match r {
                Ok(body) => {
                    assert!(good, "{case:?} decoded, but is broken");
                    assert_eq!(body, page, "{case:?}");
                    let left: Vec<&str> = h.iter().filter(|(k, _)| k == "content-encoding").map(|(_, v)| v.as_str()).collect();
                    match case {
                        Encoding::UnknownLabel => assert_eq!(left, ["zstd"]),
                        Encoding::Identity => assert_eq!(left, ["identity"], "nothing undone, headers as they were"),
                        _ => {
                            assert!(left.is_empty(), "{case:?}: {left:?}");
                            assert!(!h.iter().any(|(k, _)| k == "content-length"), "{case:?}");
                        }
                    }
                }
                Err(e) => {
                    assert!(!good, "{case:?}: {e}");
                    assert!(matches!(e, Broken::Data(..)), "{case:?}: {e:?}");
                }
            }
        }
        let cut = |c: Encoding| decoded(c.header(), &c.encode(&page), LIMIT).0.expect_err("cut");
        assert_eq!(cut(Encoding::GzipTruncated).to_string(), "gzip data ends before its end (cut short)");
        assert_eq!(cut(Encoding::BrTruncated).to_string(), "br data ends before its end (cut short)");
        assert_eq!(cut(Encoding::GzipBadCrc).to_string(), "gzip data has a wrong CRC-32");
        assert_eq!(cut(Encoding::GzipPlain).to_string(), "gzip data is not gzip data");
    }

    #[test]
    fn every_level_and_wrapper_round_trips() {
        for input in inputs() {
            for level in 0..=9 {
                let c = flate2::Compression::new(level);
                let mut g = flate2::write::GzEncoder::new(Vec::new(), c);
                g.write_all(&input).expect("mem");
                let gz = g.finish().expect("mem");
                let mut z = flate2::write::ZlibEncoder::new(Vec::new(), c);
                z.write_all(&input).expect("mem");
                let zl = z.finish().expect("mem");
                let mut d = flate2::write::DeflateEncoder::new(Vec::new(), c);
                d.write_all(&input).expect("mem");
                let raw = d.finish().expect("mem");
                if input.is_empty() {
                    // An empty body is passed on as it is: nothing to decode.
                    assert_eq!(decoded("gzip", &[], LIMIT).0.expect("empty"), b"");
                }
                for (coding, body) in [("gzip", &gz), ("deflate", &zl), ("deflate", &raw)] {
                    let got = decoded(coding, body, LIMIT).0.unwrap_or_else(|e| panic!("{coding} level {level}, {} bytes: {e}", input.len()));
                    assert!(got == input, "{coding} level {level}, {} bytes: differs", input.len());
                }
                // Raw inflate alone agrees with miniz_oxide's.
                let mut ours = Vec::new();
                let used = inflate(&raw, &mut ours, LIMIT).expect("inflate");
                assert_eq!(used, raw.len());
                assert_eq!(ours, miniz_oxide::inflate::decompress_to_vec(&raw).expect("miniz"));
            }
            let br = encode::br(&input);
            assert_eq!(decoded("br", &br, LIMIT).0.expect("br"), input);
        }
    }

    #[test]
    fn names_lists_and_unknown_codings() {
        let page = page(50);
        let gz = encode::gzip(&page);
        let gz_br = encode::br(&gz);
        assert_eq!(decoded("GZip", &gz, LIMIT).0.expect("case"), page);
        assert_eq!(decoded("gzip, br", &gz_br, LIMIT).0.expect("stacked"), page);
        assert_eq!(decoded(" gzip ,identity,  BR ", &gz_br, LIMIT).0.expect("identity in the list"), page);
        // Two header lines are one list.
        let mut h = vec![("content-encoding".to_string(), "gzip".to_string()), ("content-encoding".to_string(), "br".to_string())];
        assert_eq!(decode(&mut h, gz_br.clone(), LIMIT).expect("two lines"), page);
        assert!(h.is_empty());
        // An unknown coding outside stops there: the body as it came.
        let (r, h) = decoded("gzip, zstd", &gz, LIMIT);
        assert_eq!(r.expect("unknown outside"), gz);
        assert!(h.iter().any(|(k, v)| k == "content-encoding" && v == "gzip, zstd"));
        assert!(h.iter().any(|(k, _)| k == "content-length"), "nothing undone, nothing changed");
        // An unknown coding inside: the known ones outside it undone, the rest named.
        let (r, h) = decoded("zstd, gzip", &gz, LIMIT);
        assert_eq!(r.expect("unknown inside"), page);
        assert_eq!(h.iter().filter(|(k, _)| k == "content-encoding").map(|(_, v)| v.as_str()).collect::<Vec<_>>(), ["zstd"]);
        // No coding: untouched.
        let mut h = vec![("content-length".to_string(), "3".to_string())];
        assert_eq!(decode(&mut h, b"abc".to_vec(), LIMIT).expect("plain"), b"abc");
        assert_eq!(h.len(), 1);
    }

    #[test]
    fn deflate_wrappers() {
        // A zlib stream that needs a preset dictionary: refused.
        let mut z = encode::Encoding::Deflate.encode(b"some text, some text");
        // FLG 0xbb: FDICT set, and 0x78bb a multiple of 31.
        z[1] = 0xbb;
        assert_eq!(decoded("deflate", &z, LIMIT).0.expect_err("dictionary").to_string(), "deflate data needs a preset dictionary");
        // Raw deflate whose first two bytes pass as a zlib header (0x78 0x01): a stored block
        // "A", then a final stored block "B". Read as raw after the zlib reading fails.
        let raw = [0x78, 0x01, 0x00, 0xfe, 0xff, b'A', 0x01, 0x01, 0x00, 0xfe, 0xff, b'B'];
        assert_eq!(decoded("deflate", &raw, LIMIT).0.expect("raw that looks like zlib"), b"AB");
        // A zlib stream with a wrong Adler-32, and one without it.
        let mut z = encode::Encoding::Deflate.encode(b"some text, some text");
        let n = z.len();
        z[n - 1] ^= 1;
        assert_eq!(decoded("deflate", &z, LIMIT).0.expect_err("adler").to_string(), "deflate data has a wrong Adler-32");
        assert_eq!(decoded("deflate", &z[..n - 4], LIMIT).0.expect_err("no adler").to_string(), "deflate data ends before its end (cut short)");
        // gzip: a header CRC (FHCRC) checked; reserved flags refused.
        let plain = b"with a header crc";
        let mut gz = encode::gzip(plain);
        gz[3] |= FTEXT_HCRC;
        let hcrc = (crc32(&gz[..10]) & 0xffff) as u16;
        gz.splice(10..10, hcrc.to_le_bytes());
        assert_eq!(decoded("gzip", &gz, LIMIT).0.expect("fhcrc"), plain);
        gz[10] ^= 1;
        assert_eq!(decoded("gzip", &gz, LIMIT).0.expect_err("bad fhcrc").to_string(), "gzip data has a wrong header CRC");
        let mut gz = encode::gzip(plain);
        gz[3] |= 0x20;
        assert!(decoded("gzip", &gz, LIMIT).0.is_err());
    }

    #[test]
    fn decoded_size_is_bounded_while_decoding() {
        let zeros = vec![0u8; 1 << 20];
        let gz = encode::gzip(&zeros);
        let br = encode::br(&zeros);
        let zl = Encoding::Deflate.encode(&zeros);
        for (coding, body) in [("gzip", &gz), ("br", &br), ("deflate", &zl)] {
            assert_eq!(decoded(coding, body, zeros.len() - 1).0, Err(Broken::TooLarge), "{coding}");
            assert_eq!(decoded(coding, body, zeros.len()).0.expect("at the limit").len(), zeros.len(), "{coding}");
        }
        // Stored blocks too.
        let mut g = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::new(0));
        g.write_all(&zeros).expect("mem");
        assert_eq!(decoded("gzip", &g.finish().expect("mem"), 1000).0, Err(Broken::TooLarge));
    }

    /// Random bytes, cut streams and streams with bytes changed: never a panic, never more than
    /// the limit, and a damaged gzip stream (CRC-checked) either fails or gives the page.
    /// Fixed-code deflate streams written by hand (RFC 1951 3.2.6): bits least significant
    /// first, Huffman codes most significant first.
    struct FixedWriter {
        out: Vec<u8>,
        bits: u64,
        n: u32,
    }

    impl FixedWriter {
        fn new() -> FixedWriter {
            let mut w = FixedWriter { out: Vec::new(), bits: 0, n: 0 };
            w.put(1, 1); // the last block
            w.put(1, 2); // fixed codes
            w
        }
        fn put(&mut self, value: u32, k: u32) {
            self.bits |= u64::from(value) << self.n;
            self.n += k;
            while self.n >= 8 {
                self.out.push(self.bits as u8);
                self.bits >>= 8;
                self.n -= 8;
            }
        }
        fn code(&mut self, code: u32, len: u32) {
            self.put(code.reverse_bits() >> (32 - len), len);
        }
        fn symbol(&mut self, sym: u32) {
            match sym {
                0..=143 => self.code(0x30 + sym, 8),
                144..=255 => self.code(0x190 + sym - 144, 9),
                256..=279 => self.code(sym - 256, 7),
                _ => self.code(0xc0 + sym - 280, 8),
            }
        }
        fn copy(&mut self, len: usize, distance: usize) {
            let s = LEN_BASE.iter().rposition(|&b| usize::from(b) <= len).expect("length code");
            let s = if len == 258 { 28 } else { s.min(27) };
            self.symbol(257 + s as u32);
            self.put((len - usize::from(LEN_BASE[s])) as u32, u32::from(LEN_EXTRA[s]));
            let d = DIST_BASE.iter().rposition(|&b| usize::from(b) <= distance).expect("distance code");
            self.code(d as u32, 5);
            self.put((distance - usize::from(DIST_BASE[d])) as u32, u32::from(DIST_EXTRA[d]));
        }
        fn finish(mut self) -> Vec<u8> {
            self.symbol(256);
            if self.n > 0 {
                self.out.push(self.bits as u8);
            }
            self.out
        }
    }

    /// Copies of every distance up to 40 (the byte, 8-byte and 16-byte chunk ways and their
    /// edges), at lengths around the chunk sizes, overlapping or not, decoded early in a stream
    /// (the unchecked fast loop) and at its very end (the checked way), each against the bytes
    /// a copy must give, one byte at a time.
    #[test]
    fn copies_of_every_distance_and_length() {
        let lens = [3, 4, 7, 8, 9, 15, 16, 17, 31, 32, 33, 47, 48, 100, 255, 257, 258];
        for distance in 1..=40usize {
            for &len in &lens {
                for tail in [0usize, 64] {
                    let mut w = FixedWriter::new();
                    let mut want: Vec<u8> = (0..distance).map(|i| (i * 37 + 11) as u8).collect();
                    for &b in &want {
                        w.symbol(u32::from(b));
                    }
                    w.copy(len, distance);
                    for _ in 0..len {
                        want.push(want[want.len() - distance]);
                    }
                    for i in 0..tail {
                        let b = (i * 5 + 1) as u8;
                        w.symbol(u32::from(b));
                        want.push(b);
                    }
                    let stream = w.finish();
                    let mut out = Vec::new();
                    let used = inflate(&stream, &mut out, LIMIT).unwrap_or_else(|e| panic!("distance {distance}, length {len}, tail {tail}: {e:?}"));
                    assert_eq!(used, stream.len());
                    assert_eq!(out, want, "distance {distance}, length {len}, tail {tail}");
                    assert_eq!(miniz_oxide::inflate::decompress_to_vec(&stream).expect("miniz_oxide"), want);
                    // Bounded exactly: one byte less is too large.
                    assert_eq!(inflate(&stream, &mut Vec::new(), want.len() - 1), Err(Error::TooLarge));
                }
            }
        }
    }

    #[test]
    fn damaged_and_random_streams() {
        let mut r = Rng(42);
        let page = page(300);
        let gz = encode::gzip(&page);
        let br = encode::br(&page);
        let zl = Encoding::Deflate.encode(&page);
        let raw = Encoding::DeflateRaw.encode(&page);
        let limit = 4 * page.len();
        for round in 0..3000 {
            let (coding, base) = [("gzip", &gz), ("br", &br), ("deflate", &zl), ("deflate", &raw)][round % 4];
            let mut body = base.clone();
            match r.below(3) {
                0 => body.truncate(r.below(body.len())),
                1 => {
                    for _ in 0..1 + r.below(4) {
                        let at = r.below(body.len());
                        body[at] ^= 1 << r.below(8);
                    }
                }
                _ => body = (0..1 + r.below(2000)).map(|_| r.next() as u8).collect(),
            }
            let got = decoded(coding, &body, limit).0;
            if let Ok(out) = &got {
                assert!(out.len() <= limit);
                if coding == "gzip" && !body.is_empty() {
                    assert_eq!(out, &page, "a damaged gzip stream passed its CRC with other bytes");
                }
            }
            // Raw deflate: where both decoders take the stream, they agree on its bytes.
            if std::ptr::eq(base, &raw) {
                let mut ours = Vec::new();
                if let (Ok(_), Ok(theirs)) = (inflate(&body, &mut ours, limit), miniz_oxide::inflate::decompress_to_vec_with_limit(&body, limit)) {
                    assert_eq!(ours, theirs, "round {round}");
                }
            }
        }
    }

    #[test]
    fn crc32_by_multiplication_equals_the_tables() {
        let mut r = Rng(3);
        let data: Vec<u8> = (0..5100).map(|_| r.next() as u8).collect();
        for len in (0..300).chain([1000, 1023, 1024, 4095, 4999]) {
            for at in [0, 1, 7, 13] {
                let d = &data[at..at + len];
                assert_eq!(crc32(d), !crc32_tables(!0, d), "{len} bytes at {at}");
            }
        }
    }

    #[test]
    fn checksums() {
        assert_eq!(crc32(b""), 0);
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(adler32(b"Wikipedia"), 0x11e6_0398);
        let long: Vec<u8> = (0..100_000u32).map(|i| (i * 31 % 251) as u8).collect();
        let mut h = flate2::Crc::new();
        h.update(&long);
        assert_eq!(crc32(&long), h.sum());
        let zl = Encoding::Deflate.encode(&long);
        assert_eq!(adler32(&long).to_be_bytes(), zl[zl.len() - 4..]);
    }

    /// The AVX2 Adler-32 against the lanes and against a byte-at-a-time reference: every length
    /// to 300, lengths around a chunk (173 x 32 bytes) and its multiples, all bytes 0xff (the
    /// sums' largest) and mixed bytes, from every start offset 0 to 31 (unaligned loads).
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
