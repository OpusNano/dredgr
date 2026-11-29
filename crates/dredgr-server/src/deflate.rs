//! Deflate (RFC 1951), the encoder: the backups' zip archives are compressed with it (D-304).
//! Inflate is [`crate::decode`]'s.
//!
//! LZ77 over a 32 KiB window, positions found by a hash of their first three bytes and a chain
//! of the earlier positions with the same hash, matches taken lazily (a match is held one byte
//! to see whether the next position starts a longer one), as zlib's default level 6 does. Each
//! block of up to [`BLOCK`] symbols is written with the codes that make it smaller: its own
//! Huffman codes (length-limited) or the fixed ones. No stored blocks: data that does not
//! compress grows by a few bytes per 1,000, and the archive stores such a file instead.
//!
//! Streaming: input is taken in pieces ([`Deflater::write`]) and the output handed out as it is
//! made ([`Deflater::output`]); memory stays near 1.5 MiB whatever the input's length.

use crate::decode::{CODE_ORDER, DIST_BASE, DIST_EXTRA, LEN_BASE, LEN_EXTRA};

const WINDOW: usize = 1 << 15;
const MASK: usize = WINDOW - 1;
const MIN_MATCH: usize = 3;
const MAX_MATCH: usize = 258;
const HASH_BITS: u32 = 15;
/// Chain positions tried for a match (a quarter when the held match is already [`GOOD`]).
const CHAIN: u32 = 128;
const GOOD: usize = 8;
/// A held match this long is taken without looking at the next position.
const LAZY: usize = 16;
/// A match this long ends the search.
const NICE: usize = 128;
/// A three-byte match further back than this costs more than its three literals.
const FAR3: usize = 4096;
/// Symbols in a block.
const BLOCK: usize = 1 << 14;
/// Input taken at once (positions in the tables stay far below `u32::MAX`).
const PIECE: usize = 1 << 20;

/// Bits written least significant first, as deflate packs them.
struct Bits {
    out: Vec<u8>,
    acc: u64,
    n: u32,
}

impl Bits {
    #[inline(always)]
    fn put(&mut self, v: u32, n: u32) {
        debug_assert!(n <= 16 && v >> n == 0);
        self.acc |= u64::from(v) << self.n;
        self.n += n;
        if self.n >= 32 {
            self.out.extend_from_slice(&(self.acc as u32).to_le_bytes());
            self.acc >>= 32;
            self.n -= 32;
        }
    }

    /// The bits held, to a whole byte.
    fn end(&mut self) {
        while self.n > 0 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.n = self.n.saturating_sub(8);
        }
    }
}

/// A deflate stream being written.
pub struct Deflater {
    /// Input from the window's start; `buf[pos..]` is not encoded yet.
    buf: Vec<u8>,
    pos: usize,
    /// Per hash, the last position with it, plus one (0: none).
    head: Box<[u32]>,
    /// Per position (modulo the window), the position before it with the same hash, plus one.
    prev: Box<[u32]>,
    /// A match (length, distance) found at `pos - 1`, waiting for the one at `pos`.
    held: Option<(usize, usize)>,
    /// The block's symbols: a literal byte, or a match as `length << 16 | distance - 1`.
    syms: Vec<u32>,
    lit: [u32; 286],
    dist: [u32; 30],
    bits: Bits,
}

impl Default for Deflater {
    fn default() -> Deflater {
        Deflater::new()
    }
}

/// `data` deflated whole.
pub fn deflate(data: &[u8]) -> Vec<u8> {
    let mut d = Deflater::new();
    d.write(data);
    d.finish()
}

/// `data` as one gzip member (RFC 1952: no name, no time, the OS unknown), as the native API
/// sends a JSON answer to a client that takes gzip (D-379).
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
            buf: Vec::new(),
            pos: 0,
            head: vec![0; 1 << HASH_BITS].into_boxed_slice(),
            prev: vec![0; WINDOW].into_boxed_slice(),
            held: None,
            syms: Vec::with_capacity(BLOCK),
            lit: [0; 286],
            dist: [0; 30],
            bits: Bits { out: Vec::new(), acc: 0, n: 0 },
        }
    }

    /// More input. What is ready of the output is in [`Deflater::output`].
    pub fn write(&mut self, data: &[u8]) {
        for piece in data.chunks(PIECE) {
            self.slide();
            self.buf.extend_from_slice(piece);
            self.run(false);
        }
    }

    /// The output made so far and not yet taken: the caller takes it (and clears it) as it likes.
    pub fn output(&mut self) -> &mut Vec<u8> {
        &mut self.bits.out
    }

    /// The rest of the output, the stream ended.
    pub fn finish(mut self) -> Vec<u8> {
        self.run(true);
        self.block(true);
        self.bits.end();
        self.bits.out
    }

    /// Drops the input no match can reach any more, by whole windows (so a position's chain
    /// slot stays where it was), the tables moved with it.
    fn slide(&mut self) {
        if self.pos < 2 * WINDOW {
            return;
        }
        let d = (self.pos - WINDOW) & !MASK;
        self.buf.drain(..d);
        self.pos -= d;
        let d = d as u32;
        for v in self.head.iter_mut().chain(self.prev.iter_mut()) {
            *v = v.saturating_sub(d);
        }
    }

    /// `at` entered in its hash's chain (it needs three bytes); returns the chain's previous
    /// head, plus one.
    #[inline(always)]
    fn insert(&mut self, at: usize) -> u32 {
        let b = &self.buf[at..at + 3];
        let v = u32::from(b[0]) | u32::from(b[1]) << 8 | u32::from(b[2]) << 16;
        let h = (v.wrapping_mul(0x9E37_79B1) >> (32 - HASH_BITS)) as usize;
        let before = self.head[h];
        self.prev[at & MASK] = before;
        self.head[h] = at as u32 + 1;
        before
    }

    /// The longest match for `at` longer than `than` among the chain from `cand`, trying at most
    /// `chain` positions: (length, distance), or (0, 0).
    fn longest(&self, at: usize, mut cand: u32, mut chain: u32, than: usize) -> (usize, usize) {
        let max = (self.buf.len() - at).min(MAX_MATCH);
        if max < MIN_MATCH || than >= max {
            return (0, 0);
        }
        let here = &self.buf[at..at + max];
        let (mut best, mut best_dist) = (than, 0);
        while cand != 0 && chain > 0 {
            let c = cand as usize - 1;
            if c >= at || at - c > WINDOW {
                break;
            }
            let there = &self.buf[c..c + max];
            if there[best] == here[best] {
                let n = common(here, there);
                if n > best {
                    best = n;
                    best_dist = at - c;
                    if n >= NICE || n == max {
                        break;
                    }
                }
            }
            chain -= 1;
            let next = self.prev[c & MASK];
            if next as usize > c {
                break; // the slot was taken by a later position: the chain ends
            }
            cand = next;
        }
        if best_dist == 0 || (best == MIN_MATCH && best_dist > FAR3) {
            return (0, 0);
        }
        (best, best_dist)
    }

    fn run(&mut self, finish: bool) {
        let end = self.buf.len();
        loop {
            let at = self.pos;
            // Before the end, enough input ahead for the longest match and for every position
            // it covers to be entered in its chain (three bytes each), as with all input at once.
            if at >= end || (!finish && at + MAX_MATCH + 1 > end) {
                break;
            }
            let (len, dist) = if at + MIN_MATCH <= end {
                let first = self.insert(at);
                match self.held {
                    Some((l, _)) if l >= LAZY => (0, 0),
                    Some((l, _)) => self.longest(at, first, if l >= GOOD { CHAIN / 4 } else { CHAIN }, l),
                    None => self.longest(at, first, CHAIN, MIN_MATCH - 1),
                }
            } else {
                (0, 0)
            };
            match self.held {
                Some((l, d)) if len <= l => {
                    self.held = None;
                    self.matched(l, d);
                    let next = at - 1 + l;
                    for p in at + 1..next.min(end - (MIN_MATCH - 1)) {
                        self.insert(p);
                    }
                    self.pos = next;
                }
                Some(_) => {
                    self.literal(self.buf[at - 1]);
                    self.held = Some((len, dist));
                    self.pos = at + 1;
                }
                None if len >= MIN_MATCH => {
                    self.held = Some((len, dist));
                    self.pos = at + 1;
                }
                None => {
                    self.literal(self.buf[at]);
                    self.pos = at + 1;
                }
            }
            if self.syms.len() >= BLOCK {
                self.block(false);
            }
        }
        if finish && let Some((l, d)) = self.held.take() {
            self.matched(l, d);
        }
    }

    #[inline(always)]
    fn literal(&mut self, b: u8) {
        self.syms.push(u32::from(b));
        self.lit[usize::from(b)] += 1;
    }

    #[inline(always)]
    fn matched(&mut self, len: usize, dist: usize) {
        self.syms.push((len as u32) << 16 | (dist as u32 - 1));
        self.lit[257 + len_code(len)] += 1;
        self.dist[dist_code(dist)] += 1;
    }

    /// The block's symbols written, with its own codes or the fixed ones, whichever is shorter.
    fn block(&mut self, last: bool) {
        self.lit[256] += 1;
        let lit_len = lengths(&self.lit, 15);
        let dist_len = lengths(&self.dist, 15);
        let nlit = lit_len.iter().rposition(|&l| l != 0).map_or(0, |i| i + 1).max(257);
        let ndist = dist_len.iter().rposition(|&l| l != 0).map_or(0, |i| i + 1).max(1);
        let all: Vec<u8> = lit_len[..nlit].iter().chain(&dist_len[..ndist]).copied().collect();
        let runs = runs(&all);
        let mut cl_freq = [0u32; 19];
        for &(s, _) in &runs {
            cl_freq[usize::from(s)] += 1;
        }
        let cl_len = lengths(&cl_freq, 7);
        let ncl = CODE_ORDER.iter().rposition(|&s| cl_len[s] != 0).map_or(0, |i| i + 1).max(4);

        // The block's length in bits each way.
        let cost = |freq: &[u32], len: &[u8]| freq.iter().zip(len).map(|(&f, &l)| u64::from(f) * u64::from(l)).sum::<u64>();
        let extra = cost(&self.lit[257..], &LEN_EXTRA) + cost(&self.dist, &DIST_EXTRA);
        let fixed = cost(&self.lit, &FIXED_LIT) + cost(&self.dist, &[5; 30]) + extra;
        let header = 14 + 3 * ncl as u64 + runs.iter().map(|&(s, _)| u64::from(cl_len[usize::from(s)]) + u64::from(RUN_EXTRA[usize::from(s)])).sum::<u64>();
        let own = header + cost(&self.lit, &lit_len) + cost(&self.dist, &dist_len) + extra;

        self.bits.put(u32::from(last), 1);
        if fixed <= own {
            self.bits.put(1, 2);
            symbols(&self.syms, &mut self.bits, &FIXED_LIT, &[5; 30]);
        } else {
            self.bits.put(2, 2);
            self.bits.put((nlit - 257) as u32, 5);
            self.bits.put((ndist - 1) as u32, 5);
            self.bits.put((ncl - 4) as u32, 4);
            for &s in &CODE_ORDER[..ncl] {
                self.bits.put(u32::from(cl_len[s]), 3);
            }
            let cl_code = canonical(&cl_len);
            for &(s, x) in &runs {
                let s = usize::from(s);
                self.bits.put(u32::from(cl_code[s]), u32::from(cl_len[s]));
                self.bits.put(u32::from(x), u32::from(RUN_EXTRA[s]));
            }
            symbols(&self.syms, &mut self.bits, &lit_len, &dist_len);
        }
        self.syms.clear();
        self.lit = [0; 286];
        self.dist = [0; 30];
    }
}

/// The fixed literal/length code's lengths (RFC 1951 3.2.6); all 288, so the canonical codes of
/// the 9-bit symbols come out right (a block uses the first 286).
const FIXED_LIT: [u8; 288] = {
    let mut l = [8; 288];
    let mut s = 144;
    while s < 256 {
        l[s] = 9;
        s += 1;
    }
    while s < 280 {
        l[s] = 7;
        s += 1;
    }
    l
};

/// The extra bits of the code length code's run symbols (16, 17, 18).
const RUN_EXTRA: [u8; 19] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 3, 7];

/// The block's symbols and its end with these codes.
fn symbols(syms: &[u32], bits: &mut Bits, lit_len: &[u8], dist_len: &[u8]) {
    let (lit, dist) = (canonical(lit_len), canonical(dist_len));
    for &s in syms {
        if s < 256 {
            bits.put(u32::from(lit[s as usize]), u32::from(lit_len[s as usize]));
            continue;
        }
        let (len, d) = ((s >> 16) as usize, (s & 0xffff) as usize + 1);
        let c = len_code(len);
        bits.put(u32::from(lit[257 + c]), u32::from(lit_len[257 + c]));
        bits.put((len - usize::from(LEN_BASE[c])) as u32, u32::from(LEN_EXTRA[c]));
        let c = dist_code(d);
        bits.put(u32::from(dist[c]), u32::from(dist_len[c]));
        bits.put((d - usize::from(DIST_BASE[c])) as u32, u32::from(DIST_EXTRA[c]));
    }
    bits.put(u32::from(lit[256]), u32::from(lit_len[256]));
}

/// The length code (0 to 28, symbol 257 and on) of a match length (3 to 258).
fn len_code(len: usize) -> usize {
    if len == MAX_MATCH {
        return 28;
    }
    let x = len - 3;
    if x < 8 {
        return x;
    }
    let top = (usize::BITS - 1 - x.leading_zeros()) as usize;
    4 * (top - 1) + ((x >> (top - 2)) & 3)
}

/// The distance code (0 to 29) of a distance (1 to 32,768).
fn dist_code(dist: usize) -> usize {
    let x = dist - 1;
    if x < 4 {
        return x;
    }
    let top = (usize::BITS - 1 - x.leading_zeros()) as usize;
    2 * top + ((x >> (top - 1)) & 1)
}

/// How many bytes `a` and `b` (of equal length) have in common from the start.
#[inline(always)]
fn common(a: &[u8], b: &[u8]) -> usize {
    let n = a.len().min(b.len());
    let mut i = 0;
    while i + 8 <= n {
        let x = u64::from_le_bytes(a[i..i + 8].try_into().expect("8 bytes")) ^ u64::from_le_bytes(b[i..i + 8].try_into().expect("8 bytes"));
        if x != 0 {
            return i + (x.trailing_zeros() / 8) as usize;
        }
        i += 8;
    }
    while i < n && a[i] == b[i] {
        i += 1;
    }
    i
}

/// Code lengths for symbols of these frequencies, none longer than `limit`: Huffman's, the
/// codes longer than the limit then shortened to it and the code made whole again by moving
/// shorter codes down a level; the longest lengths go to the rarest symbols. At least two
/// symbols get a code (a one-symbol code is not complete), so every code written is complete.
fn lengths(freq: &[u32], limit: usize) -> Vec<u8> {
    let mut used: Vec<(u32, u16)> = freq.iter().enumerate().filter(|&(_, &f)| f > 0).map(|(s, &f)| (f, s as u16)).collect();
    for s in 0..2u16 {
        if used.len() < 2 && !used.iter().any(|&(_, u)| u == s) {
            used.push((0, s));
        }
    }
    used.sort_unstable();
    let n = used.len();
    // Huffman's tree: the leaves in order of weight, the joined nodes come out in order too, so
    // the two lightest are always at the front of one queue or the other.
    let mut weight: Vec<u64> = used.iter().map(|&(f, _)| u64::from(f)).collect();
    let mut parent = vec![0usize; 2 * n - 1];
    let (mut leaf, mut node) = (0, n);
    for j in n..2 * n - 1 {
        let mut pick = || {
            if leaf < n && (node >= j || weight[leaf] <= weight[node]) {
                leaf += 1;
                leaf - 1
            } else {
                node += 1;
                node - 1
            }
        };
        let (a, b) = (pick(), pick());
        weight.push(weight[a] + weight[b]);
        parent[a] = j;
        parent[b] = j;
    }
    let mut depth = vec![0usize; 2 * n - 1];
    for k in (0..2 * n - 2).rev() {
        depth[k] = depth[parent[k]] + 1;
    }
    let mut count = vec![0u32; limit + 1];
    for &d in &depth[..n] {
        count[d.min(limit)] += 1;
    }
    // Kraft's sum in units of the longest code; over the whole once codes were shortened.
    let mut total: u64 = (1..=limit).map(|l| u64::from(count[l]) << (limit - l)).sum();
    while total > 1 << limit {
        count[limit] -= 1;
        let i = (1..limit).rev().find(|&i| count[i] > 0).expect("a shorter code (fewer symbols than codes of the limit's length)");
        count[i] -= 1;
        count[i + 1] += 2;
        total -= 1;
    }
    let mut out = vec![0u8; freq.len()];
    let mut k = 0;
    for l in (1..=limit).rev() {
        for _ in 0..count[l] {
            out[usize::from(used[k].1)] = l as u8;
            k += 1;
        }
    }
    out
}

/// The canonical codes of these lengths (RFC 1951 3.2.2), bit-reversed to be written least
/// significant bit first.
fn canonical(len: &[u8]) -> Vec<u16> {
    let mut count = [0u16; 16];
    for &l in len {
        count[usize::from(l)] += 1;
    }
    count[0] = 0;
    let mut next = [0u16; 16];
    let mut code = 0u16;
    for b in 1..16 {
        code = (code + count[b - 1]) << 1;
        next[b] = code;
    }
    len.iter()
        .map(|&l| {
            if l == 0 {
                return 0;
            }
            let c = next[usize::from(l)];
            next[usize::from(l)] += 1;
            c.reverse_bits() >> (16 - l)
        })
        .collect()
}

/// The code length code's symbols for this run of lengths: a length, or a run (16: the last
/// length 3 to 6 times; 17: 3 to 10 zeros; 18: 11 to 138 zeros) with its extra bits' value.
fn runs(lens: &[u8]) -> Vec<(u8, u8)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < lens.len() {
        let l = lens[i];
        let mut run = lens[i..].iter().take_while(|&&x| x == l).count();
        i += run;
        if l == 0 {
            while run >= 11 {
                let r = run.min(138);
                out.push((18, (r - 11) as u8));
                run -= r;
            }
            if run >= 3 {
                out.push((17, (run - 3) as u8));
                run = 0;
            }
        } else {
            out.push((l, 0));
            run -= 1;
            while run >= 3 {
                let r = run.min(6);
                out.push((16, (r - 3) as u8));
                run -= r;
            }
        }
        for _ in 0..run {
            out.push((l, 0));
        }
    }
    out
}

#[cfg(test)]
mod tests;
