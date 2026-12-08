//! Brotli (RFC 7932), dredgr's own decoder.
//!
//! The whole answer is in memory, so the output is the answer itself: no ring buffer, no wrap
//! checks; copies and dictionary words go straight into it. Each meta-block states its size
//! (MLEN) first, so the output gets its room once per meta-block, the size limit is checked
//! there, and inside a meta-block nothing checks for room again: only that a command stays
//! within the meta-block, which the format demands anyway.
//!
//! The bit reader never fails: past the input's end it reads zeros and counts them, and the
//! decoder checks that none were used at the end of every meta-block and of the stream (a
//! stream cut short is [`Error::Cut`], whatever the zeros decoded to). So the hot loop has no
//! data-dependent checks for input; the one per refill, whether 8 input
//! bytes are left, is always true until the last few bytes.
//!
//! RFC 7932's windows only (no large-window streams), as browsers. Bytes after the stream's
//! end are ignored (as after a gzip member).

use super::{Error, ROOM, copy};

/// The static dictionary, RFC 7932 appendix A (SHA-256 20e42eb1...f53f35c70; checked in a test
/// against `brotli-decompressor`'s).
static DICTIONARY: &[u8; 122_784] = include_bytes!("brotli.dict");

/// Bits of the word index per word length (RFC 7932 section 8, NDBITS).
const SIZE_BITS: [u8; 25] = [0, 0, 0, 0, 10, 10, 11, 11, 10, 10, 10, 10, 10, 9, 9, 8, 7, 7, 8, 7, 7, 6, 6, 5, 5];

/// Where the words of each length start in [`DICTIONARY`] (DOFFSET).
const OFFSETS: [u32; 25] = {
    let mut o = [0u32; 25];
    let mut l = 4;
    while l < 24 {
        o[l + 1] = o[l] + ((l as u32) << SIZE_BITS[l]);
        l += 1;
    }
    o
};

/// The 121 word transforms (RFC 7932 appendix B): prefix, kind, suffix. Kinds: 0 identity,
/// 1 to 9 omit that many last bytes, 10 uppercase the first letter, 11 uppercase all, 12 to 20
/// omit 1 to 9 first bytes.
#[rustfmt::skip]
const TRANSFORMS: [(&[u8], u8, &[u8]); 121] = [
    (b"", 0, b""), (b"", 0, b" "), (b" ", 0, b" "), (b"", 12, b""), (b"", 10, b" "), (b"", 0, b" the "),
    (b" ", 0, b""), (b"s ", 0, b" "), (b"", 0, b" of "), (b"", 10, b""), (b"", 0, b" and "), (b"", 13, b""),
    (b"", 1, b""), (b", ", 0, b" "), (b"", 0, b", "), (b" ", 10, b" "), (b"", 0, b" in "), (b"", 0, b" to "),
    (b"e ", 0, b" "), (b"", 0, b"\""), (b"", 0, b"."), (b"", 0, b"\">"), (b"", 0, b"\n"), (b"", 3, b""),
    (b"", 0, b"]"), (b"", 0, b" for "), (b"", 14, b""), (b"", 2, b""), (b"", 0, b" a "), (b"", 0, b" that "),
    (b" ", 10, b""), (b"", 0, b". "), (b".", 0, b""), (b" ", 0, b", "), (b"", 15, b""), (b"", 0, b" with "),
    (b"", 0, b"'"), (b"", 0, b" from "), (b"", 0, b" by "), (b"", 16, b""), (b"", 17, b""), (b" the ", 0, b""),
    (b"", 4, b""), (b"", 0, b". The "), (b"", 11, b""), (b"", 0, b" on "), (b"", 0, b" as "), (b"", 0, b" is "),
    (b"", 7, b""), (b"", 1, b"ing "), (b"", 0, b"\n\t"), (b"", 0, b":"), (b" ", 0, b". "), (b"", 0, b"ed "),
    (b"", 20, b""), (b"", 18, b""), (b"", 6, b""), (b"", 0, b"("), (b"", 10, b", "), (b"", 8, b""),
    (b"", 0, b" at "), (b"", 0, b"ly "), (b" the ", 0, b" of "), (b"", 5, b""), (b"", 9, b""), (b" ", 10, b", "),
    (b"", 10, b"\""), (b".", 0, b"("), (b"", 11, b" "), (b"", 10, b"\">"), (b"", 0, b"=\""), (b" ", 0, b"."),
    (b".com/", 0, b""), (b" the ", 0, b" of the "), (b"", 10, b"'"), (b"", 0, b". This "), (b"", 0, b","), (b".", 0, b" "),
    (b"", 10, b"("), (b"", 10, b"."), (b"", 0, b" not "), (b" ", 0, b"=\""), (b"", 0, b"er "), (b" ", 11, b" "),
    (b"", 0, b"al "), (b" ", 11, b""), (b"", 0, b"='"), (b"", 11, b"\""), (b"", 10, b". "), (b" ", 0, b"("),
    (b"", 0, b"ful "), (b" ", 10, b". "), (b"", 0, b"ive "), (b"", 0, b"less "), (b"", 11, b"'"), (b"", 0, b"est "),
    (b" ", 10, b"."), (b"", 11, b"\">"), (b" ", 0, b"='"), (b"", 10, b","), (b"", 0, b"ize "), (b"", 11, b"."),
    (b"\xc2\xa0", 0, b""), (b" ", 0, b","), (b"", 10, b"=\""), (b"", 11, b"=\""), (b"", 0, b"ous "), (b"", 11, b", "),
    (b"", 10, b"='"), (b" ", 10, b","), (b" ", 11, b"=\""), (b" ", 11, b", "), (b"", 11, b","), (b"", 11, b"("),
    (b"", 11, b". "), (b" ", 11, b"."), (b"", 11, b"='"), (b" ", 11, b". "), (b" ", 10, b"=\""), (b" ", 11, b"='"),
    (b" ", 10, b"='"),
];

/// A dictionary word, transformed, written at the start of `dst` (37 bytes at most); returns
/// its length.
pub(super) fn transform(dst: &mut [u8], word: &[u8], id: usize) -> usize {
    let (prefix, kind, suffix) = TRANSFORMS[id];
    let mut n = prefix.len();
    dst[..n].copy_from_slice(prefix);
    let word = match kind {
        1..=9 => &word[..word.len().saturating_sub(usize::from(kind))],
        12..=20 => &word[usize::from(kind - 11).min(word.len())..],
        _ => word,
    };
    dst[n..n + word.len()].copy_from_slice(word);
    let w = &mut dst[n..n + word.len()];
    match kind {
        10 => {
            uppercase(w, 0);
        }
        11 => {
            let mut i = 0;
            while i < w.len() {
                i += uppercase(w, i);
            }
        }
        _ => {}
    }
    n += word.len();
    dst[n..n + suffix.len()].copy_from_slice(suffix);
    n + suffix.len()
}

/// RFC 7932's uppercasing of the character at `w[i]` (ASCII letters; a crude rule for the first
/// byte after a UTF-8 lead byte); bytes past the word's end are left alone. Returns the
/// character's length.
fn uppercase(w: &mut [u8], i: usize) -> usize {
    let c = w[i];
    if c < 0xc0 {
        if c.is_ascii_lowercase() {
            w[i] ^= 32;
        }
        1
    } else if c < 0xe0 {
        if let Some(b) = w.get_mut(i + 1) {
            *b ^= 32;
        }
        2
    } else {
        if let Some(b) = w.get_mut(i + 2) {
            *b ^= 5;
        }
        3
    }
}

/// The context of a literal from the two bytes before it, per context mode (RFC 7932 section
/// 7.1): `CONTEXT[mode][p1] | CONTEXT[mode][256 + p2]`.
static CONTEXT: [[u8; 512]; 4] = context_tables();

const fn context_tables() -> [[u8; 512]; 4] {
    // UTF8: Lut0 (p1) and Lut1 (p2); Signed: Lut2.
    #[rustfmt::skip]
    const LUT0_LOW: [u8; 128] = [
         0,  0,  0,  0,  0,  0,  0,  0,  0,  4,  4,  0,  0,  4,  0,  0,
         0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,
         8, 12, 16, 12, 12, 20, 12, 16, 24, 28, 12, 12, 32, 12, 36, 12,
        44, 44, 44, 44, 44, 44, 44, 44, 44, 44, 32, 32, 24, 40, 28, 12,
        12, 48, 52, 52, 52, 48, 52, 52, 52, 48, 52, 52, 52, 52, 52, 48,
        52, 52, 52, 52, 52, 48, 52, 52, 52, 52, 52, 24, 12, 28, 12, 12,
        12, 56, 60, 60, 60, 56, 60, 60, 60, 56, 60, 60, 60, 60, 60, 56,
        60, 60, 60, 60, 60, 56, 60, 60, 60, 60, 60, 24, 12, 28, 12,  0,
    ];
    #[rustfmt::skip]
    const LUT1_LOW: [u8; 128] = [
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
        2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 1, 1, 1, 1, 1, 1,
        1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2,
        2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 1, 1, 1, 1, 1,
        1, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3,
        3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 1, 1, 1, 1, 0,
    ];
    let mut t = [[0u8; 512]; 4];
    let mut i = 0;
    while i < 256 {
        t[0][i] = (i & 0x3f) as u8;
        t[1][i] = (i >> 2) as u8;
        let (lut0, lut1) = if i < 128 {
            (LUT0_LOW[i], LUT1_LOW[i])
        } else if i < 192 {
            ((i & 1) as u8, 0)
        } else {
            (2 + (i & 1) as u8, if i < 224 { 0 } else { 2 })
        };
        t[2][i] = lut0;
        t[2][256 + i] = lut1;
        let lut2 = match i {
            0 => 0,
            1..=15 => 1,
            16..=63 => 2,
            64..=127 => 3,
            128..=191 => 4,
            192..=239 => 5,
            240..=254 => 6,
            _ => 7,
        };
        t[3][i] = lut2 << 3;
        t[3][256 + i] = lut2;
        i += 1;
    }
    t
}

/// Insert lengths (RFC 7932 section 5): base and extra bits per insert length code.
const INSERT_BASE: [u32; 24] =
    [0, 1, 2, 3, 4, 5, 6, 8, 10, 14, 18, 26, 34, 50, 66, 98, 130, 194, 322, 578, 1090, 2114, 6210, 22594];
const INSERT_EXTRA: [u8; 24] = [0, 0, 0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 7, 8, 9, 10, 12, 14, 24];
const COPY_BASE: [u32; 24] =
    [2, 3, 4, 5, 6, 7, 8, 9, 10, 12, 14, 18, 22, 30, 38, 54, 70, 102, 134, 198, 326, 582, 1094, 2118];
const COPY_EXTRA: [u8; 24] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 7, 8, 9, 10, 24];

/// Block counts (RFC 7932 section 6).
const COUNT_BASE: [u32; 26] = [
    1, 5, 9, 13, 17, 25, 33, 41, 49, 65, 81, 97, 113, 145, 177, 209, 241, 305, 369, 497, 753, 1265, 2289, 4337, 8433,
    16625,
];
const COUNT_EXTRA: [u8; 26] = [2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 6, 6, 7, 8, 9, 10, 11, 12, 13, 24];

/// An insert-and-copy command code taken apart: insert base, copy base, insert extra bits,
/// copy extra bits, and whether the distance is the last one without a distance code.
#[derive(Clone, Copy)]
struct Command {
    insert: u32,
    copy: u32,
    insert_extra: u8,
    copy_extra: u8,
    last_distance: bool,
}

/// Padded to 1024 so that a masked symbol needs no bounds check.
static COMMANDS: [Command; 1024] = command_table();

const fn command_table() -> [Command; 1024] {
    // Per 64 codes: insert code offset, copy code offset, distance code 0 implied.
    const CELLS: [(usize, usize, bool); 11] = [
        (0, 0, true),
        (0, 8, true),
        (0, 0, false),
        (0, 8, false),
        (8, 0, false),
        (8, 8, false),
        (0, 16, false),
        (16, 0, false),
        (8, 16, false),
        (16, 8, false),
        (16, 16, false),
    ];
    let mut t = [Command { insert: 0, copy: 0, insert_extra: 0, copy_extra: 0, last_distance: false }; 1024];
    let mut c = 0;
    while c < 704 {
        let (i0, c0, last_distance) = CELLS[c >> 6];
        let ic = i0 + ((c >> 3) & 7);
        let cc = c0 + (c & 7);
        t[c] = Command {
            insert: INSERT_BASE[ic],
            copy: COPY_BASE[cc],
            insert_extra: INSERT_EXTRA[ic],
            copy_extra: COPY_EXTRA[cc],
            last_distance,
        };
        c += 1;
    }
    t
}

/// The input as bits, least significant first; past its end it reads zeros (see the module
/// documentation). After [`Bits::refill`] at least 56 bits are held.
#[derive(Clone, Copy)]
struct Bits<'a> {
    input: &'a [u8],
    /// The next input byte not yet in `buf` (may pass the input's end: zeros were read).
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
            (self.pos, self.buf, self.n) = tail(self.input, self.pos, self.buf, self.n);
        }
    }

    #[inline(always)]
    fn take(&mut self, k: u32) -> u32 {
        debug_assert!(k <= self.n);
        let v = (self.buf & ((1u64 << k) - 1)) as u32;
        self.buf >>= k;
        self.n -= k;
        v
    }

    /// [`Bits::take`] of up to 56 bits.
    #[inline(always)]
    fn take_wide(&mut self, k: u32) -> u64 {
        debug_assert!(k <= self.n);
        let v = self.buf & ((1u64 << k) - 1);
        self.buf >>= k;
        self.n -= k;
        v
    }

    /// Refills, then takes `k` bits (56 at most).
    fn bits(&mut self, k: u32) -> u32 {
        self.refill();
        self.take(k)
    }

    /// Whether bits past the input's end were used.
    fn overrun(&self) -> bool {
        self.pos > self.input.len() && (self.pos - self.input.len()) * 8 > self.n as usize
    }

    /// To the next byte boundary; the bits skipped must be zero. Returns the position of the
    /// next byte and leaves the reader empty there.
    fn align(&mut self) -> Result<usize, Error> {
        let pad = self.n % 8;
        let padding = self.take(pad);
        let at = self.pos - (self.n / 8) as usize;
        self.buf = 0;
        self.n = 0;
        self.pos = at;
        if at > self.input.len() {
            Err(Error::Cut)
        } else if padding != 0 {
            Err(Error::Bad("has padding bits that are not zero"))
        } else {
            Ok(at)
        }
    }

    /// RFC 7932's 1-to-11-bit numbers 0 to 255 (NBLTYPES, NTREES).
    fn var_u8(&mut self) -> u32 {
        self.refill();
        if self.take(1) == 0 {
            return 0;
        }
        let n = self.take(3);
        if n == 0 { 1 } else { (1 << n) + self.take(n) }
    }
}

/// [`Bits::refill`] in the input's last 8 bytes and past its end (zeros there). The state goes
/// in and out by value: with a pointer to it, the hot loops kept it in memory, not registers.
#[cold]
#[inline(never)]
fn tail(input: &[u8], mut pos: usize, mut buf: u64, mut n: u32) -> (usize, u64, u32) {
    while n <= 56 {
        if let Some(&byte) = input.get(pos) {
            buf |= u64::from(byte) << n;
        }
        pos += 1;
        n += 8;
    }
    (pos, buf, n)
}

/// Bits looked up at once; longer codes take a second table.
const ROOT: u32 = 8;

/// The prefix codes of one kind in a meta-block, in one table: entry = value << 16 | bits, and
/// for command and distance codes their extra bits' count in bits 8 to 15 ([`tag_extra`]).
/// A root entry with more than [`ROOT`] bits points to a second table (value: its offset from
/// the code's start, bits: [`ROOT`] + that table's bits), whose entries' bits are those past
/// [`ROOT`].
#[derive(Default)]
struct Codes {
    table: Vec<u32>,
    starts: Vec<u32>,
}

impl Codes {
    fn clear(&mut self) {
        self.table.clear();
        self.starts.clear();
    }

    /// Reads the next prefix code of an alphabet of `size` symbols.
    fn read(&mut self, b: &mut Bits<'_>, size: usize, lengths: &mut [u8; 704]) -> Result<(), Error> {
        self.starts.push(self.table.len() as u32);
        read_code(b, size, &mut self.table, lengths)
    }

    #[inline(always)]
    fn start(&self, code: usize) -> usize {
        self.starts[code] as usize
    }
}

/// The symbol whose code starts the bits held (at least 15 of them).
#[inline(always)]
fn symbol(table: &[u32], start: usize, b: &mut Bits<'_>) -> u32 {
    let mut e = table[start + (b.buf & ((1 << ROOT) - 1)) as usize];
    let bits = e & 0xff;
    if bits > ROOT {
        b.take(ROOT);
        e = table[start + (e >> 16) as usize + (b.buf & ((1u64 << (bits - ROOT)) - 1)) as usize];
    }
    b.take(e & 0xff);
    e >> 16
}

/// One prefix code: its root table, and the table it is part of (for its second tables).
#[derive(Clone, Copy)]
struct Code<'t> {
    root: &'t [u32; 1 << ROOT],
    table: &'t [u32],
    start: usize,
}

impl<'t> Code<'t> {
    #[inline(always)]
    fn at(table: &'t [u32], start: usize) -> Code<'t> {
        Code { root: table[start..start + (1 << ROOT)].try_into().expect("a root table"), table, start }
    }

    /// [`symbol`], without a bounds check on the root table.
    #[inline(always)]
    fn symbol(self, b: &mut Bits<'_>) -> u32 {
        self.entry(b) >> 16
    }

    /// The entry of the symbol whose code starts the bits held, its code taken.
    #[inline(always)]
    fn entry(self, b: &mut Bits<'_>) -> u32 {
        let mut e = self.root[(b.buf & ((1 << ROOT) - 1)) as usize];
        let bits = e & 0xff;
        if bits > ROOT {
            b.take(ROOT);
            e = self.table[self.start + (e >> 16) as usize + (b.buf & ((1u64 << (bits - ROOT)) - 1)) as usize];
        }
        b.take(e & 0xff);
        e
    }
}

/// Puts `extra(symbol)` in bits 8 to 15 of each entry of the code that starts at `start`, so
/// that a symbol's extra bits can be taken before anything else about it is looked up.
fn tag_extra(table: &mut [u32], start: usize, extra: impl Fn(u32) -> u32) {
    for r in start..start + (1 << ROOT) {
        let e = table[r];
        let bits = e & 0xff;
        if bits > ROOT {
            let sub = start + (e >> 16) as usize;
            for s in &mut table[sub..sub + (1 << (bits - ROOT))] {
                *s = *s & !0xff00 | extra(*s >> 16) << 8;
            }
        } else {
            table[r] = e & !0xff00 | extra(e >> 16) << 8;
        }
    }
}

/// The order of the code length code's lengths (RFC 7932 section 3.5).
const CODE_LENGTH_ORDER: [usize; 18] = [1, 2, 3, 4, 0, 5, 17, 6, 16, 7, 8, 9, 10, 11, 12, 13, 14, 15];
/// The fixed code of those lengths, by the next 4 bits: bits used and the length.
const CODE_LENGTH_BITS: [u8; 16] = [2, 2, 2, 3, 2, 2, 2, 4, 2, 2, 2, 3, 2, 2, 2, 4];
const CODE_LENGTH_VALUE: [u8; 16] = [0, 4, 3, 2, 0, 4, 3, 1, 0, 4, 3, 2, 0, 4, 3, 5];

/// Bits that hold a symbol of an alphabet of `size` (2 or more).
fn alphabet_bits(size: usize) -> u32 {
    usize::BITS - (size - 1).leading_zeros()
}

/// Reads a prefix code (simple or complex, RFC 7932 sections 3.4 and 3.5) and appends its
/// table to `table`.
#[inline(never)]
fn read_code(b: &mut Bits<'_>, size: usize, table: &mut Vec<u32>, lengths: &mut [u8; 704]) -> Result<(), Error> {
    let hskip = b.bits(2);
    if hskip == 1 {
        let nsym = b.take(2) as usize + 1;
        let width = alphabet_bits(size);
        let mut syms = [0u16; 4];
        for s in syms.iter_mut().take(nsym) {
            let v = b.bits(width);
            if v as usize >= size {
                return Err(Error::Bad("has a prefix code symbol outside its alphabet"));
            }
            *s = v as u16;
        }
        for i in 0..nsym {
            if syms[i + 1..nsym].contains(&syms[i]) {
                return Err(Error::Bad("has a prefix code with a symbol twice"));
            }
        }
        if nsym == 1 {
            let at = table.len();
            table.resize(at + (1 << ROOT), u32::from(syms[0]) << 16);
            return Ok(());
        }
        let lens: &[u8] = match nsym {
            2 => &[1, 1],
            3 => &[1, 2, 2],
            _ => {
                if b.bits(1) == 0 {
                    &[2, 2, 2, 2]
                } else {
                    &[1, 2, 3, 3]
                }
            }
        };
        let mut pairs = [(0u8, 0u16); 4];
        for (p, (&l, &sym)) in pairs.iter_mut().zip(lens.iter().zip(&syms)) {
            *p = (l, sym);
        }
        let pairs = &mut pairs[..nsym];
        pairs.sort_unstable();
        let mut counts = [0u16; 16];
        let mut sorted = [0u16; 4];
        for (i, &(l, sym)) in pairs.iter().enumerate() {
            counts[usize::from(l)] += 1;
            sorted[i] = sym;
        }
        build(table, &counts, &sorted[..nsym]);
        return Ok(());
    }

    let mut cl = [0u8; 18];
    let mut space: i32 = 32;
    let mut used = 0;
    for &i in &CODE_LENGTH_ORDER[hskip as usize..] {
        b.refill();
        let p = (b.buf & 15) as usize;
        b.take(u32::from(CODE_LENGTH_BITS[p]));
        let v = CODE_LENGTH_VALUE[p];
        cl[i] = v;
        if v != 0 {
            space -= 32 >> v;
            used += 1;
            if space <= 0 {
                break;
            }
        }
    }
    if used != 1 && space != 0 {
        return Err(Error::Bad("has an invalid code length code"));
    }
    // Its table: 5 bits at most, so one level of 32 entries (symbol << 8 | length).
    let mut cl_table = [0u16; 32];
    if used == 1 {
        let sym = cl.iter().position(|&l| l != 0).expect("one length") as u16;
        cl_table = [sym << 8; 32];
    } else {
        let mut code = 0u32;
        for len in 1..=5u8 {
            for (sym, _) in cl.iter().enumerate().filter(|&(_, &l)| l == len) {
                let mut i = (code.reverse_bits() >> (32 - u32::from(len))) as usize;
                while i < 32 {
                    cl_table[i] = (sym as u16) << 8 | u16::from(len);
                    i += 1 << len;
                }
                code += 1;
            }
            code <<= 1;
        }
    }

    let lengths = &mut lengths[..size];
    lengths.fill(0);
    let mut sym = 0;
    let mut space: i32 = 32768;
    let mut prev = 8u8;
    let mut repeat = 0u32;
    let mut repeat_len = 0u8;
    let mut counts = [0u16; 16];
    while sym < size && space > 0 {
        // 8 bits at most a round: a code length code and its extra bits.
        if b.n < 8 {
            b.refill();
        }
        let e = cl_table[(b.buf & 31) as usize];
        b.take(u32::from(e & 0xff));
        let c = (e >> 8) as u8;
        if c < 16 {
            repeat = 0;
            lengths[sym] = c;
            if c != 0 {
                prev = c;
                space -= 32768 >> c;
                counts[usize::from(c)] += 1;
            }
            sym += 1;
        } else {
            let (extra, len) = if c == 16 { (2, prev) } else { (3, 0) };
            let more = b.take(extra);
            if repeat_len != len {
                repeat = 0;
                repeat_len = len;
            }
            let old = repeat;
            if repeat > 0 {
                repeat = (repeat - 2) << extra;
            }
            repeat += more + 3;
            let delta = (repeat - old) as usize;
            if sym + delta > size {
                return Err(Error::Bad("repeats code lengths past its alphabet"));
            }
            lengths[sym..sym + delta].fill(len);
            if len != 0 {
                space -= (delta as i32) << (15 - len);
                counts[usize::from(len)] += delta as u16;
            }
            sym += delta;
        }
    }
    if space != 0 {
        return Err(Error::Bad("has an incomplete or over-subscribed prefix code"));
    }
    let mut sorted = [0u16; 704];
    canonical(lengths, &counts, &mut sorted);
    build(table, &counts, &sorted);
    Ok(())
}

/// The symbols in canonical order (by length, then symbol) into `sorted`; `counts`: of each
/// length 1 to 15 in `lengths`.
fn canonical(lengths: &[u8], counts: &[u16; 16], sorted: &mut [u16; 704]) {
    let mut offs = [0usize; 16];
    for l in 1..15 {
        offs[l + 1] = offs[l] + usize::from(counts[l]);
    }
    for (s, &l) in lengths.iter().enumerate() {
        if l != 0 {
            sorted[offs[usize::from(l)]] = s as u16;
            offs[usize::from(l)] += 1;
        }
    }
}

/// Appends the table of a complete code to `table` (see [`Codes`]).
fn build(table: &mut Vec<u32>, counts: &[u16; 16], sorted: &[u16]) {
    let base = table.len();
    table.resize(base + (1 << ROOT), 0);
    let mut code = 0u32;
    let mut k = 0;
    let reverse = |code: u32, len: u32| (code.reverse_bits() >> (32 - len)) as usize;
    for len in 1..=ROOT {
        for _ in 0..counts[len as usize] {
            let entry = u32::from(sorted[k]) << 16 | len;
            k += 1;
            let mut i = reverse(code, len);
            while i < 1 << ROOT {
                table[base + i] = entry;
                i += 1 << len;
            }
            code += 1;
        }
        code <<= 1;
    }
    let mut left = *counts;
    let mut sub: Option<(usize, usize, u32)> = None; // root index, offset, bits
    for len in ROOT + 1..=15 {
        for _ in 0..counts[len as usize] {
            let rev = reverse(code, len);
            let root = rev & ((1 << ROOT) - 1);
            let (offset, bits) = match sub {
                Some((r, offset, bits)) if r == root => (offset, bits),
                _ => {
                    // A second table big enough for every code left that starts so.
                    let mut bits = len - ROOT;
                    let mut room: i32 = 1 << bits;
                    while ROOT + bits < 15 {
                        room -= i32::from(left[(ROOT + bits) as usize]);
                        if room <= 0 {
                            break;
                        }
                        bits += 1;
                        room <<= 1;
                    }
                    let offset = table.len() - base;
                    table.resize(table.len() + (1 << bits), 0);
                    table[base + root] = (offset as u32) << 16 | (ROOT + bits);
                    sub = Some((root, offset, bits));
                    (offset, bits)
                }
            };
            let entry = u32::from(sorted[k]) << 16 | (len - ROOT);
            k += 1;
            let mut i = rev >> ROOT;
            while i < 1 << bits {
                table[base + offset + i] = entry;
                i += 1 << (len - ROOT);
            }
            left[len as usize] -= 1;
            code += 1;
        }
        code <<= 1;
    }
}

/// Block types and counts of one category (literals, commands, distances; RFC 7932 section 6).
struct Blocks {
    types: u32,
    /// The type before the current one, and the current one.
    ring: [u32; 2],
    left: u32,
    /// Where the type code and the count code start in the meta-block's switch codes.
    type_code: usize,
    count_code: usize,
}

impl Blocks {
    fn read(b: &mut Bits<'_>, switch: &mut Codes, lengths: &mut [u8; 704]) -> Result<Blocks, Error> {
        let types = b.var_u8() + 1;
        let mut blocks = Blocks { types, ring: [1, 0], left: u32::MAX, type_code: 0, count_code: 0 };
        if types >= 2 {
            blocks.type_code = switch.table.len();
            switch.read(b, types as usize + 2, lengths)?;
            blocks.count_code = switch.table.len();
            switch.read(b, 26, lengths)?;
            b.refill();
            blocks.left = count(&switch.table, blocks.count_code, b);
        }
        Ok(blocks)
    }

    /// The next block's type and count (the bit buffer filled: 54 bits at most).
    #[inline(always)]
    fn switch(&mut self, table: &[u32], b: &mut Bits<'_>) -> u32 {
        let code = symbol(table, self.type_code, b);
        let mut t = match code {
            0 => self.ring[0],
            1 => self.ring[1] + 1,
            _ => code - 2,
        };
        if t >= self.types {
            t -= self.types;
        }
        self.ring = [self.ring[1], t];
        self.left = count(table, self.count_code, b);
        t
    }
}

#[inline(always)]
fn count(table: &[u32], start: usize, b: &mut Bits<'_>) -> u32 {
    let c = symbol(table, start, b) as usize;
    COUNT_BASE[c] + b.take(u32::from(COUNT_EXTRA[c]))
}

/// The tables a stream's meta-blocks are read into, kept from one to the next.
struct Tables {
    switch: Codes,
    literals: Codes,
    commands: Codes,
    distances: Codes,
    /// Literal context map: per block type, 64 contexts, each the start of its code.
    literal_map: Vec<u32>,
    /// Per literal block type: the start of the one code all its contexts use, or `u32::MAX`.
    single: Vec<u32>,
    /// Distance context map: per block type, 4 contexts, each the start of its code.
    distance_map: Vec<u32>,
    modes: Vec<u8>,
    /// The context maps as read (code numbers), and the code they are read with.
    map: Vec<u8>,
    dmap: Vec<u8>,
    scratch: Codes,
    /// Per distance code from 16 on (at most 504 of them): its base distance (codes below 16 use
    /// the last distances; the extra bits are in the code's table entries, see [`tag_extra`]).
    /// 512 entries, so that a masked code needs no bounds check.
    distance_codes: Box<[u64; 512]>,
}

impl Default for Tables {
    fn default() -> Tables {
        Tables {
            switch: Codes::default(),
            literals: Codes::default(),
            commands: Codes::default(),
            distances: Codes::default(),
            literal_map: Vec::new(),
            single: Vec::new(),
            distance_map: Vec::new(),
            modes: Vec::new(),
            map: Vec::new(),
            dmap: Vec::new(),
            scratch: Codes::default(),
            distance_codes: Box::new([0; 512]),
        }
    }
}

/// Reads a context map of `size` entries for `trees` codes into `map` (RFC 7932 section 7.3).
#[inline(never)]
fn context_map(
    b: &mut Bits<'_>,
    size: usize,
    trees: u32,
    map: &mut Vec<u8>,
    code: &mut Codes,
    lengths: &mut [u8; 704],
) -> Result<(), Error> {
    map.clear();
    map.resize(size, 0);
    if trees < 2 {
        return Ok(());
    }
    b.refill();
    let rle_max = if b.take(1) == 1 { b.take(4) + 1 } else { 0 };
    code.clear();
    code.read(b, (trees + rle_max) as usize, lengths)?;
    let mut i = 0;
    while i < size {
        b.refill();
        let c = symbol(&code.table, 0, b);
        if c == 0 {
            i += 1;
        } else if c <= rle_max {
            let run = (1usize << c) + b.take(c) as usize;
            if i + run > size {
                return Err(Error::Bad("has a context map run past its end"));
            }
            i += run;
        } else {
            map[i] = (c - rle_max) as u8;
            i += 1;
        }
    }
    if b.bits(1) == 1 {
        let mut mtf: [u8; 256] = std::array::from_fn(|i| i as u8);
        for v in map.iter_mut() {
            let index = usize::from(*v);
            let value = mtf[index];
            *v = value;
            mtf.copy_within(..index, 1);
            mtf[0] = value;
        }
    }
    Ok(())
}

/// The decoder's state across meta-blocks.
struct Stream {
    window: usize,
    /// The last four distances, last first.
    distances: [i64; 4],
    /// Commands with an empty dictionary word left before the stream is refused as one that
    /// makes no progress.
    empty_left: usize,
}

/// Decodes a brotli stream into `out` (appended), at most `limit` bytes in all.
pub(super) fn unbrotli(data: &[u8], out: &mut Vec<u8>, limit: usize) -> Result<(), Error> {
    let start = out.len();
    let mut b = Bits { input: data, pos: 0, buf: 0, n: 0 };
    let r = stream(&mut b, out, start, limit);
    match r {
        Ok(at) => {
            out.truncate(at);
            Ok(())
        }
        Err(e) => {
            out.truncate(start);
            Err(if b.overrun() && e != Error::TooLarge { Error::Cut } else { e })
        }
    }
}

fn stream(b: &mut Bits<'_>, out: &mut Vec<u8>, start: usize, limit: usize) -> Result<usize, Error> {
    let wbits = if b.bits(1) == 0 {
        16
    } else {
        match b.take(3) {
            0 => match b.take(3) {
                0 => 17,
                1 => return Err(Error::Bad("asks for a large window (not RFC 7932)")),
                m => 8 + m,
            },
            n => 17 + n,
        }
    };
    let mut s = Stream { window: (1 << wbits) - 16, distances: [4, 11, 15, 16], empty_left: 8 * b.input.len() + 64 };
    let mut tables = Tables::default();
    let mut lengths = [0u8; 704];
    let mut at = start;
    loop {
        b.refill();
        let last = b.take(1) == 1;
        if last && b.take(1) == 1 {
            break;
        }
        let nibbles = b.take(2);
        if nibbles == 3 {
            // Metadata: skipped.
            if b.take(1) != 0 {
                return Err(Error::Bad("has a reserved bit set"));
            }
            let nbytes = b.take(2);
            let mut skip = 0usize;
            for i in 0..nbytes {
                let v = b.take(8);
                if i + 1 == nbytes && nbytes > 1 && v == 0 {
                    return Err(Error::Bad("has a length with a needless zero byte"));
                }
                skip |= (v as usize) << (8 * i);
            }
            if nbytes > 0 {
                skip += 1;
            }
            let p = b.align()?;
            if p + skip > b.input.len() {
                return Err(Error::Cut);
            }
            b.pos = p + skip;
        } else {
            let nibbles = nibbles + 4;
            let mut mlen = 0usize;
            for i in 0..nibbles {
                let v = b.take(4);
                if i + 1 == nibbles && nibbles > 4 && v == 0 {
                    return Err(Error::Bad("has a length with a needless zero nibble"));
                }
                mlen |= (v as usize) << (4 * i);
            }
            mlen += 1;
            let uncompressed = !last && b.take(1) == 1;
            if b.overrun() {
                return Err(Error::Cut);
            }
            if at - start + mlen > limit {
                return Err(Error::TooLarge);
            }
            if out.len() < at + mlen + ROOM {
                out.resize(at + mlen + ROOM, 0);
            }
            if uncompressed {
                let p = b.align()?;
                let bytes = b.input.get(p..p + mlen).ok_or(Error::Cut)?;
                out[at..at + mlen].copy_from_slice(bytes);
                at += mlen;
                b.pos = p + mlen;
            } else {
                let (mut blocks, postfix) = header(b, &mut tables, &mut lengths)?;
                at = commands(b, &tables, &mut blocks, postfix, &mut s, out, start, at, at + mlen)?;
            }
        }
        if b.overrun() {
            return Err(Error::Cut);
        }
        if last {
            break;
        }
    }
    b.align()?;
    Ok(at)
}

/// A compressed meta-block's header after its length: block types, context maps and the
/// prefix codes (RFC 7932 section 9.2). Returns the blocks of literals, commands and distances,
/// and NPOSTFIX.
#[inline(never)]
fn header(b: &mut Bits<'_>, t: &mut Tables, lengths: &mut [u8; 704]) -> Result<([Blocks; 3], u32), Error> {
    t.switch.clear();
    let lit = Blocks::read(b, &mut t.switch, lengths)?;
    let cmd = Blocks::read(b, &mut t.switch, lengths)?;
    let dist = Blocks::read(b, &mut t.switch, lengths)?;
    let postfix = b.bits(2);
    let direct = b.take(4) << postfix;
    t.modes.clear();
    for _ in 0..lit.types {
        t.modes.push(b.bits(2) as u8);
    }
    let lit_trees = b.var_u8() + 1;
    let mut map = std::mem::take(&mut t.map);
    context_map(b, 64 * lit.types as usize, lit_trees, &mut map, &mut t.scratch, lengths)?;
    let dist_trees = b.var_u8() + 1;
    let mut dmap = std::mem::take(&mut t.dmap);
    context_map(b, 4 * dist.types as usize, dist_trees, &mut dmap, &mut t.scratch, lengths)?;
    t.literals.clear();
    for _ in 0..lit_trees {
        t.literals.read(b, 256, lengths)?;
    }
    t.commands.clear();
    for _ in 0..cmd.types {
        t.commands.read(b, 704, lengths)?;
        let c = &mut t.commands;
        let start = c.start(c.starts.len() - 1);
        tag_extra(&mut c.table, start, |s| {
            let c = COMMANDS[s as usize & 1023];
            u32::from(c.insert_extra + c.copy_extra)
        });
    }
    let dist_size = 16 + direct as usize + (48 << postfix);
    t.distances.clear();
    for _ in 0..dist_trees {
        t.distances.read(b, dist_size, lengths)?;
        let d = &mut t.distances;
        let start = d.start(d.starts.len() - 1);
        tag_extra(&mut d.table, start, |code| distance_extra(code, direct, postfix));
    }
    t.literal_map.clear();
    t.literal_map.extend(map.iter().map(|&i| t.literals.starts[usize::from(i)]));
    t.single.clear();
    t.single.extend(t.literal_map.chunks(64).map(|m| if m.iter().all(|&c| c == m[0]) { m[0] } else { u32::MAX }));
    t.distance_map.clear();
    t.distance_map.extend(dmap.iter().map(|&i| t.distances.starts[usize::from(i)]));
    (t.map, t.dmap) = (map, dmap);
    for code in 16..dist_size as u32 {
        t.distance_codes[(code - 16) as usize] = if code < 16 + direct {
            u64::from(code - 15)
        } else {
            let d = code - direct - 16;
            let nbits = distance_extra(code, direct, postfix);
            let hcode = d >> postfix;
            let lcode = d & ((1 << postfix) - 1);
            let offset = ((2 + (hcode & 1)) << nbits) - 4;
            u64::from((offset << postfix) + lcode + direct + 1)
        };
    }
    Ok(([lit, cmd, dist], postfix))
}

/// The number of extra bits of distance code `code` (RFC 7932 section 4), given NDIRECT and
/// NPOSTFIX.
fn distance_extra(code: u32, direct: u32, postfix: u32) -> u32 {
    if code < 16 + direct { 0 } else { 1 + ((code - direct - 16) >> (postfix + 1)) }
}

/// Distance codes 0 to 15: which of the last distances, and what is added to it.
const LAST: [(usize, i64); 16] = [
    (0, 0),
    (1, 0),
    (2, 0),
    (3, 0),
    (0, -1),
    (0, 1),
    (0, -2),
    (0, 2),
    (0, -3),
    (0, 3),
    (1, -1),
    (1, 1),
    (1, -2),
    (1, 2),
    (1, -3),
    (1, 3),
];

/// The two bytes before `at` in this stream's output (zeros before its start).
#[inline(always)]
fn last_two(out: &[u8], start: usize, at: usize) -> (u8, u8) {
    let p1 = if at > start { out[at - 1] } else { 0 };
    let p2 = if at > start + 1 { out[at - 2] } else { 0 };
    (p1, p2)
}

/// Copies `len` bytes from `distance` back to `at` (`out` has [`ROOM`] bytes after
/// `at + len`). Short copies are one fixed move of 16 or 32 bytes (possibly past their end);
/// longer ones that do not overlap themselves are one `memmove` (glibc's moves 32 or 64 bytes an
/// instruction; a per-copy branch on its size is cheaper than a loop of 16-byte chunks over a
/// long copy); copies that overlap themselves go in chunks ([`copy`]).
#[inline(always)]
fn copy_back(out: &mut [u8], at: usize, distance: usize, len: usize) {
    let from = at - distance;
    if len <= 16 && distance >= 16 {
        let chunk: [u8; 16] = out[from..from + 16].try_into().expect("16 bytes");
        out[at..at + 16].copy_from_slice(&chunk);
    } else if len <= 32 && distance >= 32 {
        let chunk: [u8; 32] = out[from..from + 32].try_into().expect("32 bytes");
        out[at..at + 32].copy_from_slice(&chunk);
    } else if distance >= len {
        out.copy_within(from..from + len, at);
    } else {
        copy(out, from, at, len);
    }
}

/// What decoding a literal of one block type needs: its context map, its context mode's
/// table, and the one code when all its contexts use the same (no context to work out).
#[derive(Clone, Copy)]
struct Literals<'t> {
    map: &'t [u32; 64],
    lut: &'static [u8; 512],
    single: Option<Code<'t>>,
}

impl<'t> Literals<'t> {
    fn of(t: &'t Tables, ty: usize) -> Literals<'t> {
        let single = t.single[ty];
        Literals {
            map: t.literal_map[64 * ty..64 * ty + 64].try_into().expect("64 contexts"),
            lut: &CONTEXT[usize::from(t.modes[ty])],
            single: (single != u32::MAX).then(|| Code::at(&t.literals.table, single as usize)),
        }
    }
}

/// A compressed meta-block's commands (RFC 7932 section 9.3), from `at` to `end` in `out`,
/// which has [`ROOM`] bytes of room after `end`. Returns `end`.
///
/// Every read of bits follows a refill that left at least 56: a block switch takes 54 at most,
/// a command code with its insert extra bits 39, its copy extra bits 24, a literal 15, a
/// distance code with its extra bits 39. Literals go in runs up to the next literal block
/// switch, each run in a small loop of its own (in one large loop the bit reader did not stay
/// in registers); a block type whose contexts all use one code skips the context.
#[allow(clippy::too_many_arguments, reason = "the decoder's state, split so that its parts stay in registers")]
#[inline(never)]
fn commands(
    b: &mut Bits<'_>,
    t: &Tables,
    blocks: &mut [Blocks; 3],
    postfix: u32,
    s: &mut Stream,
    out: &mut [u8],
    start: usize,
    mut at: usize,
    end: usize,
) -> Result<usize, Error> {
    let mut bits = *b;
    let [lit, cmd, dist] = blocks;
    let switch = &t.switch.table[..];
    let lit_table = &t.literals.table[..];
    let dist_table = &t.distances.table[..];
    let mut cmd_code = Code::at(&t.commands.table, t.commands.start(0));
    let mut dist_map: &[u32; 4] = t.distance_map[..4].try_into().expect("4 contexts");
    let mut literals = Literals::of(t, 0);
    let mut last = s.distances;
    let done = loop {
        bits.refill();
        if cmd.left == 0 {
            cmd_code = Code::at(&t.commands.table, t.commands.start(cmd.switch(switch, &mut bits) as usize));
            bits.refill();
        }
        cmd.left -= 1;
        let e = cmd_code.entry(&mut bits);
        let extra = (e >> 8) & 0xff;
        let c = COMMANDS[(e >> 16) as usize & 1023];
        // Both extra-bit fields in one take when they fit the 41 bits left (all but the rare
        // longest lengths).
        let (ie, ce) = (u32::from(c.insert_extra), u32::from(c.copy_extra));
        let (insert, len) = if extra <= 41 {
            let v = bits.take_wide(extra);
            ((c.insert as u64 + (v & ((1 << ie) - 1))) as usize, (c.copy as u64 + (v >> ie)) as usize)
        } else {
            let insert = (c.insert + bits.take(ie)) as usize;
            bits.refill();
            (insert, (c.copy + bits.take(ce)) as usize)
        };
        if insert > end - at {
            break Err(Error::Bad("inserts past its meta-block's end"));
        }
        let mut left = insert;
        while left > 0 {
            if lit.left == 0 {
                bits.refill();
                literals = Literals::of(t, lit.switch(switch, &mut bits) as usize);
            }
            let run = left.min(lit.left as usize);
            lit.left -= run as u32;
            left -= run;
            if let Some(code) = literals.single {
                // Three literals (15 bits each at most) a refill; short runs one by one.
                let (threes, rest) = out[at..at + run].as_chunks_mut::<3>();
                if run >= 3 {
                    for d in threes {
                        bits.refill();
                        d[0] = code.symbol(&mut bits) as u8;
                        d[1] = code.symbol(&mut bits) as u8;
                        d[2] = code.symbol(&mut bits) as u8;
                    }
                }
                for d in rest {
                    bits.refill();
                    *d = code.symbol(&mut bits) as u8;
                }
            } else {
                let (mut p1, mut p2) = last_two(out, start, at);
                let Literals { map, lut, .. } = literals;
                for d in &mut out[at..at + run] {
                    bits.refill();
                    let context = usize::from(lut[usize::from(p1)] | lut[256 + usize::from(p2)]) & 63;
                    let v = Code::at(lit_table, map[context] as usize).symbol(&mut bits) as u8;
                    *d = v;
                    p2 = p1;
                    p1 = v;
                }
            }
            at += run;
        }
        if at == end {
            break Ok(());
        }
        let e = if c.last_distance {
            0
        } else {
            bits.refill();
            if dist.left == 0 {
                let ty = dist.switch(switch, &mut bits) as usize;
                dist_map = t.distance_map[4 * ty..4 * ty + 4].try_into().expect("4 contexts");
                bits.refill();
            }
            dist.left -= 1;
            let context = if len > 4 { 3 } else { (len - 2) & 3 };
            Code::at(dist_table, dist_map[context] as usize).entry(&mut bits)
        };
        let (code, extra) = (e >> 16, bits.take((e >> 8) & 0xff));
        let distance = if code < 16 {
            let (k, delta) = LAST[code as usize];
            last[k & 3] + delta
        } else {
            t.distance_codes[(code - 16) as usize & 511] as i64 + (i64::from(extra) << postfix)
        };
        if distance <= 0 {
            break Err(Error::Bad("has a distance below 1"));
        }
        let distance = distance as usize;
        let max = s.window.min(at - start);
        if distance <= max {
            if len > end - at {
                break Err(Error::Bad("copies past its meta-block's end"));
            }
            if code != 0 {
                last = [distance as i64, last[0], last[1], last[2]];
            }
            copy_back(out, at, distance, len);
            at += len;
        } else {
            // A word of the static dictionary (RFC 7932 section 8).
            if !(4..=24).contains(&len) {
                break Err(Error::Bad("refers to a dictionary word of a length it has none of"));
            }
            let id = distance - max - 1;
            let size_bits = SIZE_BITS[len];
            let (word, kind) = (id & ((1 << size_bits) - 1), id >> size_bits);
            if kind >= TRANSFORMS.len() {
                break Err(Error::Bad("refers past the dictionary"));
            }
            let from = OFFSETS[len] as usize + len * word;
            let n = transform(&mut out[at..], &DICTIONARY[from..from + len], kind);
            if n > end - at {
                break Err(Error::Bad("copies past its meta-block's end"));
            }
            if n == 0 {
                if s.empty_left == 0 {
                    break Err(Error::Bad("makes no progress"));
                }
                s.empty_left -= 1;
            }
            at += n;
        }
        if at == end {
            break Ok(());
        }
    };
    *b = bits;
    s.distances = last;
    done.map(|()| end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use brotli::enc::BrotliEncoderParams;
    use brotli::enc::backward_references::BrotliEncoderMode;

    /// Larger than anything here decodes to, so that only a stream's own size claims hit it.
    const LIMIT: usize = 64 << 20;

    fn ours(data: &[u8], limit: usize) -> Result<Vec<u8>, Error> {
        let mut out = Vec::new();
        unbrotli(data, &mut out, limit).map(|()| out)
    }

    /// `brotli-decompressor` 6.3 (a later version of the decoder this one replaced), RFC 7932's
    /// windows only: the
    /// decoded bytes, or `None` when it refuses the stream or needs more of it.
    fn reference(data: &[u8]) -> Option<Vec<u8>> {
        use brotli_reference::{BrotliDecompressStream, BrotliResult, BrotliState, StandardAlloc};
        let mut state = BrotliState::new(StandardAlloc::default(), StandardAlloc::default(), StandardAlloc::default());
        state.large_window = false;
        let (mut avail_in, mut in_at, mut total) = (data.len(), 0usize, 0usize);
        let mut out = Vec::new();
        loop {
            let have = out.len();
            let room = have.max(1 << 16);
            if have + room > 2 * LIMIT {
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
                BrotliResult::ResultSuccess => return Some(out),
                BrotliResult::NeedsMoreOutput => {}
                BrotliResult::NeedsMoreInput | BrotliResult::ResultFailure => return None,
            }
        }
    }

    fn encode(input: &[u8], quality: i32, lgwin: i32, mode: BrotliEncoderMode) -> Vec<u8> {
        let params =
            BrotliEncoderParams { quality, lgwin, mode, size_hint: input.len(), ..BrotliEncoderParams::default() };
        let mut out = Vec::new();
        brotli::BrotliCompress(&mut &input[..], &mut out, &params).expect("encodes");
        out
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

    /// A results page: markup, release names, numbers.
    fn page(rows: usize) -> Vec<u8> {
        let mut s = String::from("<html><head><title>t</title></head><body><table>");
        for i in 0..rows {
            s.push_str(&format!("<tr><td class=\"name\"><a href=\"/t/{i}\">Some.Show.S{:02}E{:02}.1080p.WEB.h264-GRP{}</a></td><td>{} MB</td><td>{}</td></tr>\n", i % 13, i % 24, i * 7919 % 97, i * 31 % 4000, i * 104_729 % 1000));
        }
        s.push_str("</table></body></html>");
        s.into_bytes()
    }

    /// Text in several scripts (two- and three-byte UTF-8, so every context the UTF-8 mode
    /// knows), and English prose built from dictionary words (references to the dictionary,
    /// with transforms: capitals, spaces, punctuation).
    fn text(n: usize) -> Vec<u8> {
        let words = [
            "Größe",
            "Ñandú",
            "東京都",
            "Привет",
            "ελληνικά",
            "the",
            "of",
            "and",
            "Time",
            "DOWN",
            "life",
            "left",
            "back",
            "code",
            "data",
            "show",
            "only",
            "site",
            "city",
            "open",
            "just",
            "like",
            "free",
            "work",
            "information",
            "international",
            "\u{a0}",
            "résumé",
            "ﬁ",
            "😀",
        ];
        let punct = [" ", ", ", ". ", "\n", "\">", "='", " (", " the ", "ing ", "ly "];
        let mut r = Rng(11);
        let mut s = String::new();
        while s.len() < n {
            s.push_str(words[r.below(words.len())]);
            s.push_str(punct[r.below(punct.len())]);
            if r.below(9) == 0 {
                s.push_str(&r.below(100_000).to_string());
            }
        }
        s.into_bytes()
    }

    /// Inputs that reach every part of the format: nothing, one byte, markup, text (UTF-8 and
    /// dictionary words), random bytes (uncompressed meta-blocks), skewed binary (long codes,
    /// the signed context), long runs (overlapping copies), zeros (long copies).
    fn inputs() -> Vec<Vec<u8>> {
        let mut r = Rng(7);
        let random: Vec<u8> = (0..40_000).map(|_| r.next() as u8).collect();
        let skewed: Vec<u8> = (0..60_000)
            .map(|_| {
                (r.next().trailing_zeros() as u8).wrapping_mul(7).wrapping_add(if r.below(50) == 0 {
                    r.next() as u8
                } else {
                    0
                })
            })
            .collect();
        let runs: Vec<u8> = (0..50_000).map(|i| if (i / 300) % 2 == 0 { b'a' } else { (i % 3) as u8 }).collect();
        vec![Vec::new(), b"a".to_vec(), page(250), text(30_000), random, skewed, runs, vec![0; 300_000]]
    }

    #[test]
    fn the_dictionary_is_rfc_7932s() {
        use brotli_reference::dictionary as d;
        assert_eq!(DICTIONARY[..], d::kBrotliDictionary[..]);
        assert_eq!(OFFSETS[4..], d::kBrotliDictionaryOffsetsByLength[4..]);
        assert_eq!(SIZE_BITS, d::kBrotliDictionarySizeBitsByLength);
        assert_eq!(OFFSETS[24] as usize + (24 << SIZE_BITS[24]), DICTIONARY.len());
    }

    /// Every word of every length under every transform, against the reference's.
    #[test]
    fn transforms_equal_the_references() {
        let (mut ours, mut theirs) = ([0u8; 64], [0u8; 64]);
        for len in 4..=24usize {
            for word in 0..1usize << SIZE_BITS[len] {
                let at = OFFSETS[len] as usize + len * word;
                let w = &DICTIONARY[at..at + len];
                for id in 0..121 {
                    let n = transform(&mut ours, w, id);
                    let m = brotli_reference::transform::TransformDictionaryWord(&mut theirs, w, len as i32, id as i32)
                        as usize;
                    assert_eq!(ours[..n], theirs[..m], "length {len}, word {word}, transform {id}");
                }
            }
        }
    }

    /// Every quality at every window, and every encoder mode (each literal context mode, the
    /// font mode's distance parameters) at a few qualities: each decodes to its input.
    #[test]
    fn every_quality_window_and_mode_round_trips() {
        use BrotliEncoderMode::*;
        let inputs = inputs();
        let small: Vec<&Vec<u8>> = inputs.iter().filter(|i| i.len() <= 60_000).collect();
        let all: Vec<&Vec<u8>> = inputs.iter().collect();
        for quality in 0..=11 {
            for lgwin in 10..=24 {
                for input in if quality >= 10 { &small } else { &all } {
                    let br = encode(input, quality, lgwin, BROTLI_MODE_GENERIC);
                    let got = ours(&br, LIMIT)
                        .unwrap_or_else(|e| panic!("quality {quality}, window {lgwin}, {} bytes: {e:?}", input.len()));
                    assert!(got == **input, "quality {quality}, window {lgwin}, {} bytes", input.len());
                }
            }
        }
        for mode in [
            BROTLI_MODE_TEXT,
            BROTLI_MODE_FONT,
            BROTLI_FORCE_LSB_PRIOR,
            BROTLI_FORCE_MSB_PRIOR,
            BROTLI_FORCE_UTF8_PRIOR,
            BROTLI_FORCE_SIGNED_PRIOR,
        ] {
            for quality in [2, 5, 9, 11] {
                for input in &small {
                    let br = encode(input, quality, 22, mode);
                    assert!(
                        ours(&br, LIMIT).expect("decodes") == **input,
                        "{mode:?}, quality {quality}, {} bytes",
                        input.len()
                    );
                }
            }
        }
    }

    /// Streams cut, with bits changed, spliced or random: never a panic, and the same answer
    /// as the reference decoder (the same bytes, or both refuse). `BROTLI_ROUNDS` sets the
    /// number of streams (3000), `BROTLI_SEED` the first random number (42).
    #[test]
    fn damaged_streams_as_the_reference_decodes_them() {
        let env = |name: &str, default: u64| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default);
        let mut r = Rng(env("BROTLI_SEED", 42));
        let plain = [page(40), text(6000)];
        let mut bases = Vec::new();
        for p in &plain {
            for (q, w) in [(1, 16), (5, 22), (9, 18), (11, 22), (11, 10)] {
                bases.push(encode(p, q, w, BrotliEncoderMode::BROTLI_MODE_GENERIC));
            }
        }
        for round in 0..env("BROTLI_ROUNDS", 3000) as usize {
            let base = &bases[round % bases.len()];
            let mut body = base.clone();
            match r.below(5) {
                0 => body.truncate(r.below(body.len())),
                1 | 2 => {
                    for _ in 0..1 + r.below(4) {
                        let at = r.below(body.len());
                        body[at] ^= 1 << r.below(8);
                    }
                }
                3 => {
                    let other = &bases[r.below(bases.len())];
                    let (cut, from) = (r.below(body.len()), r.below(other.len()));
                    body.truncate(cut);
                    body.extend_from_slice(&other[from..]);
                }
                _ => body = (0..1 + r.below(300)).map(|_| r.next() as u8).collect(),
            }
            let got = ours(&body, LIMIT);
            let want = reference(&body);
            match (&got, &want) {
                (Ok(a), Some(b)) => assert!(a == b, "round {round}: decoded differently"),
                (Err(_), None) | (Err(Error::TooLarge), _) => {}
                _ => panic!(
                    "round {round}: ours {:?}, the reference {}",
                    got.as_ref().map(Vec::len),
                    if want.is_some() { "decodes it" } else { "refuses it" }
                ),
            }
        }
    }

    /// Writes bits least significant first, as brotli reads them.
    struct Writer {
        out: Vec<u8>,
        bits: u64,
        n: u32,
    }

    impl Writer {
        fn new() -> Writer {
            Writer { out: Vec::new(), bits: 0, n: 0 }
        }
        fn put(&mut self, value: u64, k: u32) -> &mut Writer {
            self.bits |= value << self.n;
            self.n += k;
            while self.n >= 8 {
                self.out.push(self.bits as u8);
                self.bits >>= 8;
                self.n -= 8;
            }
            self
        }
        fn pad(&mut self, value: u64) -> &mut Writer {
            let k = (8 - self.n % 8) % 8;
            self.put(value & ((1 << k) - 1), k)
        }
        fn bytes(&mut self, b: &[u8]) -> &mut Writer {
            assert_eq!(self.n, 0);
            self.out.extend_from_slice(b);
            self
        }
        fn done(&mut self) -> Vec<u8> {
            self.pad(0);
            std::mem::take(&mut self.out)
        }
    }

    /// Hand-written streams for the rare parts: metadata, uncompressed meta-blocks, empty
    /// streams, the window bits, padding, bytes after the end; each as the reference reads it.
    #[test]
    fn rare_stream_parts_as_the_reference_reads_them() {
        let empty_last = |w: &mut Writer| {
            w.put(1, 1).put(1, 1);
        };
        // Name, stream, what it decodes to (`None`: refused).
        type Case<'a> = (&'a str, Vec<u8>, Option<&'a [u8]>);
        let mut cases: Vec<Case> = Vec::new();
        // The window bits: 16, 17, 18 to 24, 10 to 15; 9 (the large window's mark) is refused.
        for (bits, k) in [(0u64, 1), (0b0000001, 7), (0b0011, 4), (0b1111, 4), (0b0100001, 7), (0b1110001, 7)] {
            let mut w = Writer::new();
            w.put(bits, k);
            empty_last(&mut w);
            cases.push(("window bits", w.done(), Some(b"")));
        }
        let mut w = Writer::new();
        w.put(0b0010001, 7);
        empty_last(&mut w);
        cases.push(("large window", w.done(), None));
        // Metadata of 3 bytes, then an uncompressed meta-block, then the empty last one.
        let mut w = Writer::new();
        w.put(0, 1).put(0, 1).put(3, 2).put(0, 1).put(1, 2).put(2, 8).pad(0).bytes(b"xyz");
        w.put(0, 1).put(0, 2).put(4, 16).put(1, 1).pad(0).bytes(b"hello");
        empty_last(&mut w);
        cases.push(("metadata, uncompressed", w.done(), Some(b"hello")));
        // Metadata of no bytes; metadata as the last meta-block.
        let mut w = Writer::new();
        w.put(0, 1).put(0, 1).put(3, 2).put(0, 1).put(0, 2).pad(0);
        w.put(1, 1).put(0, 1).put(3, 2).put(0, 1).put(1, 2).put(0, 8).pad(0).bytes(b"m");
        cases.push(("metadata last", w.done(), Some(b"")));
        // A reserved bit set; a needless zero byte in the metadata length; nonzero padding
        // before an uncompressed block and at the end; a needless zero nibble in MLEN.
        let mut w = Writer::new();
        w.put(0, 1).put(0, 1).put(3, 2).put(1, 1).put(0, 2).pad(0);
        empty_last(&mut w);
        cases.push(("reserved bit", w.done(), None));
        let mut w = Writer::new();
        w.put(0, 1).put(0, 1).put(3, 2).put(0, 1).put(2, 2).put(5, 8).put(0, 8).pad(0).bytes(&[0; 6]);
        empty_last(&mut w);
        cases.push(("metadata length zero byte", w.done(), None));
        let mut w = Writer::new();
        w.put(0, 1).put(0, 1).put(0, 2).put(4, 16).put(1, 1).pad(1).bytes(b"hello");
        empty_last(&mut w);
        cases.push(("padding before uncompressed", w.done(), None));
        let mut w = Writer::new();
        w.put(0, 1);
        empty_last(&mut w);
        w.pad(0b10);
        cases.push(("padding at the end", w.done(), None));
        let mut w = Writer::new();
        w.put(0, 1).put(0, 1).put(1, 2).put(4, 20).put(1, 1).pad(0).bytes(b"hello");
        empty_last(&mut w);
        cases.push(("needless zero nibble", w.done(), None));
        let mut w = Writer::new();
        w.put(0, 1).put(0, 1).put(0, 2).put(1, 16).put(1, 1).pad(0).bytes(b"hi");
        empty_last(&mut w);
        let mut s = w.done();
        s.extend_from_slice(b"trailing");
        cases.push(("bytes after the end", s, Some(b"hi")));
        let mut w = Writer::new();
        w.put(0, 1).put(0, 1).put(0, 2).put(9, 16).put(1, 1).pad(0).bytes(b"hello");
        cases.push(("cut uncompressed", w.done(), None));
        for (name, stream, want) in cases {
            let got = ours(&stream, LIMIT);
            assert_eq!(got.as_deref().ok(), want, "{name}: {got:?}");
            assert_eq!(reference(&stream).as_deref(), want, "{name}: the reference");
        }
        let mut w = Writer::new();
        w.put(0, 1).put(0, 1).put(0, 2).put(99, 16).put(1, 1).pad(0).bytes(&[7; 100]);
        empty_last(&mut w);
        let s = w.done();
        assert_eq!(ours(&s, 100).expect("at the limit"), vec![7; 100]);
        assert_eq!(ours(&s, 99), Err(Error::TooLarge), "a size past the limit refused before decoding");
    }

    /// A meta-block of `mlen` bytes with one literal code, one command code and one distance
    /// code, each a single symbol (no bits a symbol), and one `command` (with `extra`, the
    /// 1-bit distance extra, when it has a distance code); then the empty last meta-block.
    fn one_command(mlen: u64, command: u64, extra: Option<u64>) -> Vec<u8> {
        let mut w = Writer::new();
        w.put(0, 1); // window 16
        w.put(0, 1).put(0, 2).put(mlen - 1, 16).put(0, 1); // not last, 4 nibbles, compressed
        w.put(0, 1).put(0, 1).put(0, 1); // one block type each
        w.put(0, 2).put(0, 4); // NPOSTFIX, NDIRECT
        w.put(0, 2); // literal context mode
        w.put(0, 1).put(0, 1); // one literal code, one distance code
        w.put(1, 2).put(0, 2).put(u64::from(b'a'), 8); // literals: only 'a'
        w.put(1, 2).put(0, 2).put(command, 10); // commands: only `command`
        w.put(1, 2).put(0, 2).put(16, 6); // distances: only code 16 (1 extra bit)
        if let Some(e) = extra {
            w.put(e, 1);
        }
        w.put(1, 1).put(1, 1);
        w.done()
    }

    /// RFC 7932 9.3: a command whose literals or copy go past its meta-block's length is an
    /// invalid stream (brotli-decompressor 5.0 took it; 6.3 and dredgr refuse it).
    #[test]
    fn commands_past_their_meta_block_are_refused() {
        // Insert 2 (insert code 2, copy code 0, last distance): "aa" fits a meta-block of 2...
        let fits = one_command(2, 2 << 3, None);
        assert_eq!(ours(&fits, LIMIT).expect("fits"), b"aa");
        assert_eq!(reference(&fits).expect("the reference"), b"aa");
        // ...insert 3 does not.
        let over = one_command(2, 3 << 3, None);
        assert_eq!(ours(&over, LIMIT), Err(Error::Bad("inserts past its meta-block's end")));
        assert_eq!(reference(&over), None);
        // Insert 1, copy 4 at distance 1 (code 16, extra bit 0): 5 bytes, not 3.
        let cmd = 128 + (1 << 3) + 2;
        let fits = one_command(5, cmd, Some(0));
        assert_eq!(ours(&fits, LIMIT).expect("fits"), b"aaaaa");
        assert_eq!(reference(&fits).expect("the reference"), b"aaaaa");
        let over = one_command(3, cmd, Some(0));
        assert_eq!(ours(&over, LIMIT), Err(Error::Bad("copies past its meta-block's end")));
        assert_eq!(reference(&over), None);
    }
}
