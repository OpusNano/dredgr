//! JSON responses: the reader, the text form of values, and the path selectors that JSON
//! definitions use for rows and fields.
//!
//! Definitions were written against Prowlarr, which reads JSON with Newtonsoft.Json, and they
//! depend on what that library makes of values. The corpus shows it: 56 definitions parse dates
//! with the format `MM/dd/yyyy HH:mm:ss zzz` because a JSON string such as
//! `"2021-10-18T00:34:50.000000Z"` reaches them as `10/18/2021 00:34:50`. This module therefore
//! reads JSON into its own tree and gives values the text Newtonsoft's `JToken.ToString()` would:
//!
//! - Strings are themselves, except ISO 8601 date-times (`yyyy-MM-ddTHH:mm:ss`, optional fraction,
//!   optional `Z` or offset), which become `MM/dd/yyyy HH:mm:ss`: as written when there is no zone,
//!   as written for `Z` (UTC), converted to the local zone for an offset.
//! - Integers are their decimal digits; other numbers are .NET doubles in .NET's shortest form
//!   (`1.0` is `1`, `1e16` is `10000000000000000`, `1e17` is `1E+17`, `1e-5` is `1E-05`;
//!   observed). An integer outside the 64-bit range is a `BigInteger` in Newtonsoft, which
//!   Prowlarr cannot turn into a field's text: the field fails ([`Node::is_big_integer`]).
//! - `true`/`false` are `True`/`False`; `null` is the empty string.
//! - Arrays and objects are indented JSON text.
//!
//! **Probe**: all of the above beyond the date rule the corpus documents; the 64-level nesting
//! limit; strictness (comments, trailing commas, single quotes are rejected here).
//!
//! Selectors are dotted paths (`data.movies`, `files[0].name`), `$` for the node the selector is
//! applied to, a leading `..` for the parent of the row (when `rows.attribute` picked the row out of
//! an outer object), and the extensions `:has(sel)`, `:not(sel)` and `:contains(text)`. A selector
//! picks one node. Applied to rows, the pseudo-classes filter the elements of the selected array.

use std::fmt::{self, Write as _};

use crate::date::{Civil, Clock, days_from_civil};

/// Newtonsoft's default nesting limit.
const MAX_DEPTH: usize = 64;

/// What a value is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Null,
    True,
    False,
    /// The number as written (`a..b` of the text); its text form is computed when read.
    Number,
    /// A string, `a..b` of the text or of the side buffer.
    Str,
    /// A string Newtonsoft reads as a date: `a..b` as for `Str` (kept for re-serialising), `c`
    /// the index in `walls` of the local wall-clock instant it stands for.
    Date,
    /// Its elements are `items[a..a + b]`.
    Array,
    /// Its members are `members[a..a + b]`, in document order.
    Object,
}

/// One value.
#[derive(Clone, Copy, Debug)]
struct N {
    kind: Kind,
    /// The span is in the side buffer (a string that had escapes), not in the text.
    side: bool,
    a: u32,
    b: u32,
    c: u32,
}

/// One member of an object: its value, and its name (`len` bytes from `a` in the text, or in the
/// side buffer when `side`).
#[derive(Clone, Copy, Debug)]
struct M {
    value: N,
    len: u32,
    a: u32,
    side: bool,
}

/// A JSON document, read into two flat vectors: every object's members (each object's a run of
/// them, each member holding its value) and every array's elements (each array's a run). Strings
/// without escapes and numbers are spans of the text that was read; strings with escapes are
/// decoded into one side buffer. Reading a response so allocates a handful of times however many
/// objects it holds, and a member lookup scans one object's run and finds the value there.
#[derive(Debug)]
pub struct Doc<'a> {
    text: &'a str,
    side: String,
    top: N,
    members: Vec<M>,
    items: Vec<N>,
    walls: Vec<i64>,
}

/// A value of a [`Doc`].
#[derive(Clone, Copy)]
pub struct Node<'d> {
    doc: &'d Doc<'d>,
    n: &'d N,
}

impl PartialEq for Node<'_> {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.n, other.n)
    }
}

impl fmt::Debug for Node<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Node({:?})", self.text())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsonError {
    pub offset: usize,
    pub message: String,
}

impl fmt::Display for JsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid JSON at byte {}: {}", self.offset, self.message)
    }
}

impl std::error::Error for JsonError {}

/// Read a JSON document. The clock's zone converts date strings that carry an offset.
pub fn parse<'a>(text: &'a str, clock: &Clock<'_>) -> Result<Doc<'a>, JsonError> {
    if u32::try_from(text.len()).is_err() {
        return Err(JsonError { offset: 0, message: "larger than 4 GiB".into() });
    }
    let (members, items) = (Vec::with_capacity(text.len() / 32 + 4), Vec::with_capacity(text.len() / 256 + 4));
    let doc = Doc {
        text,
        side: String::new(),
        top: N { kind: Kind::Null, side: false, a: 0, b: 0, c: 0 },
        members,
        items,
        walls: Vec::new(),
    };
    let mut p = Reader {
        b: text.as_bytes(),
        pos: 0,
        clock,
        doc,
        open_members: Vec::with_capacity(32),
        open_items: Vec::with_capacity(128),
    };
    if p.b.starts_with(b"\xEF\xBB\xBF") {
        p.pos = 3;
    }
    p.ws();
    p.doc.top = p.value(0)?;
    p.ws();
    if p.pos != p.b.len() {
        return p.err("text after the JSON value");
    }
    Ok(p.doc)
}

struct Reader<'a, 'c> {
    b: &'a [u8],
    pos: usize,
    clock: &'c Clock<'c>,
    doc: Doc<'a>,
    /// The members and elements of the objects and arrays being read, innermost last: each moves
    /// its own run to the document's vectors when it closes.
    open_members: Vec<M>,
    open_items: Vec<N>,
}

impl<'a> Reader<'a, '_> {
    fn err<T>(&self, message: &str) -> Result<T, JsonError> {
        Err(JsonError { offset: self.pos, message: message.to_string() })
    }

    #[inline]
    fn ws(&mut self) {
        if self.b.get(self.pos).is_some_and(|&c| c <= b' ') {
            while self.pos < self.b.len() && matches!(self.b[self.pos], b' ' | b'\t' | b'\n' | b'\r') {
                self.pos += 1;
            }
        }
    }

    #[inline]
    fn eat_ws(&mut self, c: u8) -> bool {
        if self.eat(c) {
            return true;
        }
        self.ws();
        self.eat(c)
    }

    fn eat(&mut self, c: u8) -> bool {
        if self.b.get(self.pos) == Some(&c) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn node(kind: Kind, side: bool, a: usize, b: usize, c: usize) -> N {
        N { kind, side, a: a as u32, b: b as u32, c: c as u32 }
    }

    #[inline(always)]
    fn value(&mut self, depth: usize) -> Result<N, JsonError> {
        match self.b.get(self.pos) {
            None => self.err("unexpected end"),
            Some(b'{') => self.object(depth),
            Some(b'[') => self.array(depth),
            Some(b'"') => {
                let (side, a, b) = self.string()?;
                let bytes = if side { self.doc.side.as_bytes() } else { self.b };
                if !(19..=40).contains(&(b - a)) || !bytes[a].is_ascii_digit() {
                    return Ok(Self::node(Kind::Str, side, a, b, 0));
                }
                Ok(self.maybe_date(side, a, b))
            }
            Some(b't') if self.b[self.pos..].starts_with(b"true") => {
                self.pos += 4;
                Ok(Self::node(Kind::True, false, 0, 0, 0))
            }
            Some(b'f') if self.b[self.pos..].starts_with(b"false") => {
                self.pos += 5;
                Ok(Self::node(Kind::False, false, 0, 0, 0))
            }
            Some(b'n') if self.b[self.pos..].starts_with(b"null") => {
                self.pos += 4;
                Ok(Self::node(Kind::Null, false, 0, 0, 0))
            }
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(_) => self.err("unexpected character"),
        }
    }

    /// A string value that may be a date, as Newtonsoft reads it.
    #[inline(never)]
    fn maybe_date(&mut self, side: bool, a: usize, b: usize) -> N {
        let text = if side { &self.doc.side[a..b] } else { &self.doc.text[a..b] };
        match newtonsoft_date(text, self.clock) {
            Some(wall) => {
                let w = self.doc.walls.len();
                self.doc.walls.push(wall);
                Self::node(Kind::Date, side, a, b, w)
            }
            None => Self::node(Kind::Str, side, a, b, 0),
        }
    }

    /// Read an object, at `{`; `depth` objects and arrays are around it (at most 64).
    #[inline(never)]
    fn object(&mut self, depth: usize) -> Result<N, JsonError> {
        if depth >= MAX_DEPTH {
            return self.err("nested too deeply");
        }
        self.pos += 1;
        let start = self.open_members.len();
        let mut seen = 0u64;
        if !self.eat_ws(b'}') {
            loop {
                if self.b.get(self.pos) != Some(&b'"') {
                    return self.err("expected a member name");
                }
                let (side, a, b) = self.string()?;
                if !self.eat_ws(b':') {
                    return self.err("expected `:`");
                }
                self.ws();
                let value = self.value(depth + 1)?;
                let m = M { value, len: (b - a) as u32, a: a as u32, side };
                // Newtonsoft keeps a repeated name in its first place, with the later value.
                let name = if side { &self.doc.side.as_bytes()[a..b] } else { &self.b[a..b] };
                let bit = 1u64 << FirstMembers::bucket(name.len(), u64::from(name.first().copied().unwrap_or(0)));
                let repeat = if seen & bit != 0 {
                    self.open_members[start..].iter_mut().find(|o| self.doc.name_is(o, name))
                } else {
                    None
                };
                seen |= bit;
                match repeat {
                    Some(first) => first.value = value,
                    None => self.open_members.push(m),
                }
                if self.eat_ws(b',') {
                    self.ws();
                    continue;
                }
                if self.eat(b'}') {
                    break;
                }
                return self.err("expected `,` or `}`");
            }
        }
        let n = Self::node(Kind::Object, false, self.doc.members.len(), self.open_members.len() - start, 0);
        self.doc.members.extend_from_slice(&self.open_members[start..]);
        self.open_members.truncate(start);
        Ok(n)
    }

    /// Read an array, at `[`, as [`Reader::object`].
    #[inline(never)]
    fn array(&mut self, depth: usize) -> Result<N, JsonError> {
        if depth >= MAX_DEPTH {
            return self.err("nested too deeply");
        }
        self.pos += 1;
        let start = self.open_items.len();
        if !self.eat_ws(b']') {
            loop {
                let v = self.value(depth + 1)?;
                self.open_items.push(v);
                if self.eat_ws(b',') {
                    self.ws();
                    continue;
                }
                if self.eat(b']') {
                    break;
                }
                return self.err("expected `,` or `]`");
            }
        }
        let n = Self::node(Kind::Array, false, self.doc.items.len(), self.open_items.len() - start, 0);
        self.doc.items.extend_from_slice(&self.open_items[start..]);
        self.open_items.truncate(start);
        Ok(n)
    }

    #[inline(always)]
    fn number(&mut self) -> Result<N, JsonError> {
        let start = self.pos;
        let int_start = start + usize::from(self.b[start] == b'-');
        self.pos = digit_stop(self.b, int_start);
        let n = self.pos - int_start;
        if n == 0 || (n > 1 && self.b[int_start] == b'0') {
            return self.err("malformed number");
        }
        if matches!(self.b.get(self.pos), Some(b'.' | b'e' | b'E')) {
            self.fraction_and_exponent()?;
        }
        Ok(Self::node(Kind::Number, false, start, self.pos, 0))
    }

    #[inline(never)]
    fn fraction_and_exponent(&mut self) -> Result<(), JsonError> {
        let digits = |r: &mut Self| {
            let s = r.pos;
            r.pos = digit_stop(r.b, s);
            r.pos - s
        };
        if self.eat(b'.') && digits(self) == 0 {
            return self.err("malformed number");
        }
        if self.eat(b'e') || self.eat(b'E') {
            if !self.eat(b'+') {
                self.eat(b'-');
            }
            if digits(self) == 0 {
                return self.err("malformed number");
            }
        }
        Ok(())
    }

    /// Read a string: its span, in the text when it has no escapes, else in the side buffer.
    #[inline(always)]
    fn string(&mut self) -> Result<(bool, usize, usize), JsonError> {
        let after_quote = self.pos + 1;
        let end = string_stop(self.b, after_quote);
        if self.b.get(end) == Some(&b'"') {
            self.pos = end + 1;
            return Ok((false, after_quote, end));
        }
        self.pos = after_quote;
        self.escaped_string()
    }

    /// The rest of [`Reader::string`] when the string has an escape (or is malformed): decoded
    /// into the side buffer from its first byte.
    #[inline(never)]
    fn escaped_string(&mut self) -> Result<(bool, usize, usize), JsonError> {
        let out_start = self.doc.side.len();
        loop {
            let start = self.pos;
            self.pos = string_stop(self.b, self.pos);
            let text = self.doc.text;
            let run = &text[start..self.pos];
            self.doc.side.push_str(run);
            match self.b.get(self.pos) {
                None => return self.err("unterminated string"),
                Some(b'"') => {
                    self.pos += 1;
                    return Ok((true, out_start, self.doc.side.len()));
                }
                Some(b'\\') => {
                    self.pos += 1;
                    let Some(&e) = self.b.get(self.pos) else { return self.err("unterminated string") };
                    self.pos += 1;
                    let c = match e {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let hi = self.hex4()?;
                            let c = if (0xD800..0xDC00).contains(&hi) && self.b[self.pos..].starts_with(b"\\u") {
                                let save = self.pos;
                                self.pos += 2;
                                let lo = self.hex4()?;
                                if (0xDC00..0xE000).contains(&lo) {
                                    char::from_u32(0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00))
                                } else {
                                    self.pos = save;
                                    None
                                }
                            } else {
                                char::from_u32(hi)
                            };
                            // A lone surrogate cannot be held in a Rust string.
                            c.unwrap_or('\u{FFFD}')
                        }
                        _ => return self.err("unknown escape"),
                    };
                    self.doc.side.push(c);
                }
                Some(_) => return self.err("control character in string"),
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, JsonError> {
        let h = self
            .b
            .get(self.pos..self.pos + 4)
            .filter(|h| h.iter().all(u8::is_ascii_hexdigit))
            .map(|h| h.iter().fold(0, |v, &d| v * 16 + char::from(d).to_digit(16).expect("a hex digit")));
        match h {
            Some(v) => {
                self.pos += 4;
                Ok(v)
            }
            None => self.err("bad \\u escape"),
        }
    }
}

/// A setting's value as Prowlarr's templates read it, when that differs from the text: Prowlarr
/// keeps an indexer's settings as JSON, and its reader turns a string that looks like an ISO date
/// into a date, which a template then reads as `MM/dd/yyyy HH:mm:ss` in local time (observed:
/// the setting `2024-11-07T10:00:00+02:00` was read as 09:00 local, while the same text on
/// a page is read as 10:00). `None` for every other text.
pub fn setting_text(s: &str, zone: &dyn crate::date::Zone) -> Option<String> {
    let b = s.as_bytes();
    if b.len() < 19 || b[10] != b'T' {
        return None;
    }
    let wall = newtonsoft_date(s, &Clock { now: crate::date::Timestamp(0), zone })?;
    let mut out = String::with_capacity(19);
    push_newtonsoft_date(wall, &mut out);
    Some(out)
}

/// Newtonsoft's ISO date detection, as its text form `MM/dd/yyyy HH:mm:ss`.
fn newtonsoft_date(s: &str, clock: &Clock<'_>) -> Option<i64> {
    let b = s.as_bytes();
    if !(19..=40).contains(&b.len()) || !b[0].is_ascii_digit() || b[10] != b'T' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<u32> {
        let t = b.get(r)?;
        t.iter().all(u8::is_ascii_digit).then(|| t.iter().fold(0, |n, d| n * 10 + u32::from(d - b'0')))
    };
    if b[4] != b'-' || b[7] != b'-' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hour, minute, second) = (num(11..13)?, num(14..16)?, num(17..19)?);
    let mut i = 19;
    if b.get(i) == Some(&b'.') {
        let n = b[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
        if n == 0 || n > 7 {
            return None;
        }
        i += 1 + n;
    }
    let offset: Option<i64> = match b.get(i) {
        None => None,
        Some(b'Z') if i + 1 == b.len() => Some(0),
        Some(&sign @ (b'+' | b'-')) => {
            let h = num(i + 1..i + 3)?;
            let m = match &b[i + 3..] {
                [] => 0,
                [b':', ..] if b.len() == i + 6 => num(i + 4..i + 6)?,
                _ if b.len() == i + 5 => num(i + 3..i + 5)?,
                _ => return None,
            };
            let o = i64::from(h * 3600 + m * 60);
            Some(if sign == b'-' { -o } else { o })
        }
        _ => return None,
    };
    if year == 0
        || !(1..=12).contains(&month)
        || day == 0
        || day > crate::date::days_in_month(i64::from(year), month)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let mut wall =
        days_from_civil(i64::from(year), month, day) * 86_400 + i64::from(hour * 3600 + minute * 60 + second);
    // `Z` keeps UTC wall time; an offset is converted to local time; no zone stays as written.
    let has_offset = offset.is_some() && b[i] != b'Z';
    if let (true, Some(o)) = (has_offset, offset) {
        let utc = wall - o;
        wall = utc + i64::from(clock.zone.offset_at(utc));
    }
    Some(wall)
}

/// Where a string's plain run starting at `from` ends: the first `"`, `\` or control character
/// (or the length).
#[inline]
fn string_stop(b: &[u8], from: usize) -> usize {
    const LO: u64 = 0x0101_0101_0101_0101;
    const HI: u64 = 0x8080_8080_8080_8080;
    let zero = |v: u64| v.wrapping_sub(LO) & !v & HI;
    let mut i = from;
    while i + 8 <= b.len() {
        let v = u64::from_le_bytes(b[i..i + 8].try_into().expect("eight bytes"));
        let below = v.wrapping_sub(LO * 0x20) & !v & HI;
        let hit = zero(v ^ (LO * b'"' as u64)) | zero(v ^ (LO * b'\\' as u64)) | below;
        if hit != 0 {
            return i + (hit.trailing_zeros() / 8) as usize;
        }
        i += 8;
    }
    while i < b.len() && !matches!(b[i], b'"' | b'\\' | 0..=0x1F) {
        i += 1;
    }
    i
}

/// Where a run of ASCII digits starting at `from` ends.
#[inline]
fn digit_stop(b: &[u8], from: usize) -> usize {
    const LO: u64 = 0x0101_0101_0101_0101;
    const HI: u64 = 0x8080_8080_8080_8080;
    let mut i = from;
    while i + 8 <= b.len() {
        let v = u64::from_le_bytes(b[i..i + 8].try_into().expect("eight bytes"));
        let hit = (v.wrapping_sub(LO * 0x30) | v.wrapping_add(LO * 0x46)) & HI;
        if hit != 0 {
            return i + (hit.trailing_zeros() / 8) as usize;
        }
        i += 8;
    }
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    i
}

/// A date's text as Newtonsoft's `ToString()` gives it, `MM/dd/yyyy HH:mm:ss`.
fn push_newtonsoft_date(wall: i64, out: &mut String) {
    let c = Civil::from_secs(wall);
    let two = |out: &mut String, v: u32| {
        out.push((b'0' + (v / 10 % 10) as u8) as char);
        out.push((b'0' + (v % 10) as u8) as char);
    };
    two(out, c.month);
    out.push('/');
    two(out, c.day);
    out.push('/');
    if (0..10_000).contains(&c.year) {
        two(out, (c.year / 100) as u32);
        two(out, (c.year % 100) as u32);
    } else {
        let _ = write!(out, "{:04}", c.year);
    }
    out.push(' ');
    two(out, c.hour);
    out.push(':');
    two(out, c.minute);
    out.push(':');
    two(out, c.second);
}

impl<'a> Doc<'a> {
    pub fn root(&self) -> Node<'_> {
        Node { doc: self, n: &self.top }
    }

    /// The text of a string or date value.
    fn str(&self, n: &N) -> &str {
        let s: &str = if n.side { &self.side } else { self.text };
        &s[n.a as usize..n.b as usize]
    }

    fn name(&self, m: &M) -> &str {
        let s: &str = if m.side { &self.side } else { self.text };
        &s[m.a as usize..(m.a + m.len) as usize]
    }

    #[inline]
    fn name_is(&self, m: &M, name: &[u8]) -> bool {
        if m.len as usize != name.len() {
            return false;
        }
        let s = if m.side { self.side.as_bytes() } else { self.text.as_bytes() };
        crate::html::tokenizer::eq_short(&s[m.a as usize..(m.a + m.len) as usize], name)
    }
}

pub struct Items<'d> {
    doc: &'d Doc<'d>,
    it: std::slice::Iter<'d, N>,
}

impl<'d> Iterator for Items<'d> {
    type Item = Node<'d>;

    fn next(&mut self) -> Option<Node<'d>> {
        self.it.next().map(|n| Node { doc: self.doc, n })
    }

    fn nth(&mut self, n: usize) -> Option<Node<'d>> {
        self.it.nth(n).map(|n| Node { doc: self.doc, n })
    }
}

impl<'d> Node<'d> {
    fn n(&self) -> &'d N {
        self.n
    }

    fn at(&self, n: &'d N) -> Node<'d> {
        Node { doc: self.doc, n }
    }

    /// An integer outside the 64-bit range: Newtonsoft reads it as a `BigInteger`, and a field
    /// that selects one fails in Prowlarr ("Object must implement IConvertible", observed with
    /// 9223372036854775808 and -9223372036854775809).
    pub fn is_big_integer(&self) -> bool {
        let n = self.n();
        if n.kind != Kind::Number {
            return false;
        }
        let text = self.doc.str(n);
        text.len() > 18 && !text.contains(['.', 'e', 'E']) && text.parse::<i64>().is_err()
    }

    /// The text Newtonsoft's `ToString()` gives this value (see the module documentation).
    pub fn text(&self) -> String {
        let mut out = String::new();
        self.push_text(&mut out);
        out
    }

    /// Append [`Node::text`] to `out`.
    #[inline]
    pub fn push_text(&self, out: &mut String) {
        let n = self.n();
        match n.kind {
            Kind::Null => {}
            Kind::True => out.push_str("True"),
            Kind::False => out.push_str("False"),
            Kind::Number => push_number_text(self.doc.str(n), out),
            Kind::Str => out.push_str(self.doc.str(n)),
            Kind::Date => push_newtonsoft_date(self.doc.walls[n.c as usize], out),
            Kind::Array | Kind::Object => self.write_indented(out, 0),
        }
    }

    fn write_indented(&self, out: &mut String, indent: usize) {
        let pad = |out: &mut String, n: usize| out.extend(std::iter::repeat_n(' ', n));
        let n = self.n();
        match n.kind {
            Kind::Null => out.push_str("null"),
            Kind::True => out.push_str("true"),
            Kind::False => out.push_str("false"),
            Kind::Number => out.push_str(self.doc.str(n)),
            Kind::Str | Kind::Date => write_json_string(out, self.doc.str(n)),
            Kind::Array | Kind::Object if n.b == 0 => out.push_str(if n.kind == Kind::Array { "[]" } else { "{}" }),
            Kind::Array => {
                out.push('[');
                for (k, item) in self.items().into_iter().flatten().enumerate() {
                    out.push_str(if k == 0 { "\n" } else { ",\n" });
                    pad(out, indent + 2);
                    item.write_indented(out, indent + 2);
                }
                out.push('\n');
                pad(out, indent);
                out.push(']');
            }
            Kind::Object => {
                out.push('{');
                for (k, m) in self.members().iter().enumerate() {
                    out.push_str(if k == 0 { "\n" } else { ",\n" });
                    pad(out, indent + 2);
                    write_json_string(out, self.doc.name(m));
                    out.push_str(": ");
                    self.at(&m.value).write_indented(out, indent + 2);
                }
                out.push('\n');
                pad(out, indent);
                out.push('}');
            }
        }
    }

    /// An object's members; empty for any other value.
    #[inline]
    fn members(&self) -> &'d [M] {
        let n = self.n();
        match n.kind {
            Kind::Object => &self.doc.members[n.a as usize..(n.a + n.b) as usize],
            _ => &[],
        }
    }

    /// The elements of an array; `None` for any other value.
    pub fn items(&self) -> Option<Items<'d>> {
        let n = self.n();
        (n.kind == Kind::Array)
            .then(|| Items { doc: self.doc, it: self.doc.items[n.a as usize..(n.a + n.b) as usize].iter() })
    }

    /// The member `name` of an object.
    #[inline]
    pub fn get(&self, name: &str) -> Option<Node<'d>> {
        self.get_bytes(name.as_bytes())
    }

    #[inline]
    fn get_bytes(&self, name: &[u8]) -> Option<Node<'d>> {
        self.members().iter().find(|m| self.doc.name_is(m, name)).map(|m| self.at(&m.value))
    }

    /// The value of this object's member number `k` (as [`FirstMembers::run`] gives it).
    #[inline]
    pub fn member_value(&self, k: u32) -> Node<'d> {
        self.at(&self.members()[k as usize].value)
    }
}

/// Several member names looked up in one pass over an object's members (a JSON row's fields):
/// for each name, the first member of that name, as [`Node::get`] finds it.
#[derive(Clone, Debug)]
pub struct FirstMembers {
    names: Vec<Wanted>,
    /// Per bucket ([`FirstMembers::bucket`]), its first name's index plus one (0: none).
    head: [u8; 64],
}

/// One name a [`FirstMembers`] pass looks up.
#[derive(Clone, Debug)]
struct Wanted {
    /// The first eight bytes (fewer: zero after them), and the last eight when longer.
    first: u64,
    last: u64,
    len: usize,
    name: Box<[u8]>,
    /// The next name's index plus one in this one's bucket (0: none).
    next: u8,
}

/// Up to eight bytes of `s` from `at`, `len` of them (zero above), as one little-endian word.
#[inline]
fn word_at(s: &[u8], at: usize, len: usize) -> u64 {
    let len = len.min(8);
    match s.get(at..at + 8) {
        Some(w) => {
            let w = u64::from_le_bytes(w.try_into().expect("eight bytes"));
            if len == 8 { w } else { w & ((1u64 << (len * 8)) - 1) }
        }
        None => {
            let mut b = [0u8; 8];
            b[..len].copy_from_slice(&s[at..at + len]);
            u64::from_le_bytes(b)
        }
    }
}

impl Default for FirstMembers {
    fn default() -> FirstMembers {
        FirstMembers::new(&[])
    }
}

impl FirstMembers {
    /// The most names one pass looks up (indexes are kept in bytes).
    pub const MAX: usize = u8::MAX as usize;

    /// A pass for `names`, distinct and at most [`FirstMembers::MAX`] of them.
    pub fn new(names: &[&[u8]]) -> FirstMembers {
        assert!(names.len() <= Self::MAX, "too many names for one pass");
        let mut p = FirstMembers { names: Vec::with_capacity(names.len()), head: [0; 64] };
        for n in names {
            let last = if n.len() > 8 { word_at(n, n.len() - 8, 8) } else { 0 };
            p.names.push(Wanted { first: word_at(n, 0, n.len()), last, len: n.len(), name: (*n).into(), next: 0 });
        }
        for j in (0..names.len()).rev() {
            let b = Self::bucket(p.names[j].len, p.names[j].first);
            p.names[j].next = p.head[b];
            p.head[b] = (j + 1) as u8;
        }
        p
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// A name's bucket, from its length and first byte (the low byte of its first word).
    #[inline]
    fn bucket(len: usize, first: u64) -> usize {
        (len.wrapping_mul(7) ^ (first as u8 as usize)) & 63
    }

    /// Per name, the number of the first member of `node` with that name, if any (none when
    /// `node` is not an object). Stops once every name is found.
    pub fn run(&self, node: Node<'_>, hits: &mut Vec<Option<u32>>) {
        hits.clear();
        hits.resize(self.names.len(), None);
        let mut left = self.names.len();
        if left == 0 {
            return;
        }
        let doc = node.doc;
        for (k, m) in node.members().iter().enumerate() {
            let s = if m.side { doc.side.as_bytes() } else { doc.text.as_bytes() };
            let (at, len) = (m.a as usize, m.len as usize);
            let first = word_at(s, at, len);
            let mut j = self.head[Self::bucket(len, first)];
            while j != 0 {
                let i = usize::from(j - 1);
                let w = &self.names[i];
                if w.len == len
                    && w.first == first
                    && (len <= 8
                        || if len <= 16 {
                            w.last == word_at(s, at + len - 8, 8)
                        } else {
                            w.name[8..] == s[at + 8..at + len]
                        })
                {
                    if hits[i].is_none() {
                        hits[i] = Some(k as u32);
                        left -= 1;
                        if left == 0 {
                            return;
                        }
                    }
                    break;
                }
                j = w.next;
            }
        }
    }
}

fn write_json_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// The text of a JSON number as Newtonsoft holds it: integers as integers, anything with a
/// fraction or exponent as a double printed the .NET way (shortest round-trip digits, scientific
/// from 1E+17 up and below 1E-04; observed); an integer of zeros, `-0` too, is `0`.
fn push_number_text(n: &str, out: &mut String) {
    let (mut double, mut other) = (false, false);
    for (i, &b) in n.as_bytes().iter().enumerate() {
        double |= matches!(b, b'.' | b'e' | b'E');
        other |= b != b'0' && (i != 0 || b != b'-');
    }
    if double {
        return push_double_text(n, out);
    }
    out.push_str(if other { n } else { "0" });
}

/// [`push_number_text`] of a number with a fraction or exponent.
#[inline(never)]
fn push_double_text(n: &str, out: &mut String) {
    match n.parse::<f64>() {
        Ok(v) => push_dotnet_double(v, out),
        Err(_) => out.push_str(n),
    }
}

/// [`dotnet_double`] appended to `out`, without a temporary string.
pub fn push_dotnet_double(v: f64, out: &mut String) {
    if v == 0.0 {
        out.push_str(if v.is_sign_negative() { "-0" } else { "0" });
        return;
    }
    if v.is_infinite() {
        out.push_str(if v > 0.0 { "∞" } else { "-∞" });
        return;
    }
    if v.is_nan() {
        out.push_str("NaN");
        return;
    }
    if v.is_sign_negative() {
        out.push('-');
    }
    let a = v.abs();
    // Thousandths below 10^9 (volume factors, ratios, most sizes in GB): within that range two
    // doubles are less than 10^-7 apart, so a decimal with at most three places that reads
    // back as `a` is its only one, and no shorter decimal reads back as `a`: these are the
    // shortest round-trip digits.
    if a < 1e9 {
        let k = (a * 1000.0).round();
        if k / 1000.0 == a {
            let k = k as u64;
            push_u64(out, k / 1000);
            let frac = k % 1000;
            if frac != 0 {
                out.push('.');
                out.push(char::from(b'0' + (frac / 100) as u8));
                if !frac.is_multiple_of(100) {
                    out.push_str(pair(frac % 100).trim_end_matches('0'));
                }
            }
            return;
        }
    }
    // Below 10^15 .NET writes a whole number as its digits, as `i64` does.
    if a.fract() == 0.0 && a < 1e15 {
        push_u64(out, a as u64);
        return;
    }
    // `{:e}` gives the shortest round-trip digits: `1.5e20`, `-1e-7` (at most 24 bytes).
    let mut sci = StackText { buf: [0; 32], len: 0 };
    let _ = write!(sci, "{a:e}");
    let sci = std::str::from_utf8(&sci.buf[..sci.len]).expect("ASCII");
    let (mantissa, exp) = sci.split_once('e').expect("exponent");
    let exp: i32 = exp.parse().expect("exponent digits");
    let (first, rest) = mantissa.split_at(1);
    let rest = rest.strip_prefix('.').unwrap_or(rest);
    // Digits `from..to` of `first` followed by `rest` (`to` is at least 1).
    let digits = |out: &mut String, from: usize, to: usize| {
        if from == 0 {
            out.push_str(first);
        }
        out.push_str(&rest[from.max(1) - 1..to - 1]);
    };
    let n = 1 + rest.len();
    // Scientific below 1E-04 and from 1E+17 up (observed in Prowlarr 2.7.0: `1E-05`,
    // `0.0001`, `10000000000000000`, `1E+17`, `12345678901234568`). .NET switches when the
    // decimal exponent plus one passes the larger of the digit count and 17, and shortest
    // round-trip digits of a double are never more than 17.
    if !(-4..17).contains(&exp) {
        out.push_str(first);
        if !rest.is_empty() {
            out.push('.');
            out.push_str(rest);
        }
        let _ = write!(out, "E{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs());
    } else if exp < 0 {
        out.push_str("0.");
        out.extend(std::iter::repeat_n('0', (-exp - 1) as usize));
        digits(out, 0, n);
    } else {
        let int_len = exp as usize + 1;
        if n <= int_len {
            digits(out, 0, n);
            out.extend(std::iter::repeat_n('0', int_len - n));
        } else {
            digits(out, 0, int_len);
            out.push('.');
            digits(out, int_len, n);
        }
    }
}

/// The numbers 00 to 99, two digits each ([`pair`]).
const PAIRS: &str = "00010203040506070809101112131415161718192021222324252627282930313233343536373839404142434445464748495051525354555657585960616263646566676869707172737475767778798081828384858687888990919293949596979899";

/// `n` (below 100) as two decimal digits.
#[inline]
pub fn pair(n: u64) -> &'static str {
    let k = n as usize * 2;
    &PAIRS[k..k + 2]
}

/// An unsigned integer in decimal appended to `out`, without a temporary string: two digits at
/// a time, from a table of text, so nothing needs checking as UTF-8.
pub fn push_u64(out: &mut String, mut n: u64) {
    let mut low = [0u8; 10];
    let mut g = 0;
    while n >= 100 {
        low[g] = (n % 100) as u8;
        n /= 100;
        g += 1;
    }
    out.reserve(2 * g + 2);
    if n >= 10 {
        out.push_str(pair(n));
    } else {
        out.push(char::from(b'0' + n as u8));
    }
    for &k in low[..g].iter().rev() {
        out.push_str(pair(u64::from(k)));
    }
}

/// .NET Core 3.0+ `double.ToString()`.
pub fn dotnet_double(v: f64) -> String {
    let mut out = String::new();
    push_dotnet_double(v, &mut out);
    out
}

/// Formatting into a fixed buffer on the stack (short texts only: more is cut off).
struct StackText {
    buf: [u8; 32],
    len: usize,
}

impl fmt::Write for StackText {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let end = self.len + s.len();
        if end > self.buf.len() {
            return Err(fmt::Error);
        }
        self.buf[self.len..end].copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Step {
    Member(String),
    Index(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Pseudo {
    Has(Box<Selector>),
    Not(Box<Selector>),
    Contains(String),
}

/// Steps and bytes of member names a path may have to be held inline (see [`Path`]).
const INLINE_STEPS: usize = 3;
const INLINE_NAMES: usize = 22;

/// A selector's path. One of up to [`INLINE_STEPS`] steps whose member names fit in
/// [`INLINE_NAMES`] bytes, and whose indexes fit in a byte, is held inline.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Path {
    Inline { len: u8, steps: [InlineStep; INLINE_STEPS], names: [u8; INLINE_NAMES] },
    Heap(Vec<Step>),
}

/// A member name at `names[start..start + len]`, or, when `len` is 0, the index `start`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct InlineStep {
    start: u8,
    len: u8,
}

impl Path {
    fn new(steps: Vec<Step>) -> Path {
        let names: usize = steps.iter().map(|s| if let Step::Member(n) = s { n.len() } else { 0 }).sum();
        let small_indexes = steps.iter().all(|s| !matches!(s, Step::Index(i) if *i > u8::MAX as usize));
        if steps.len() > INLINE_STEPS || names > INLINE_NAMES || !small_indexes {
            return Path::Heap(steps);
        }
        let mut inline = [InlineStep::default(); INLINE_STEPS];
        let mut bytes = [0u8; INLINE_NAMES];
        let mut at = 0;
        for (slot, step) in inline.iter_mut().zip(&steps) {
            *slot = match step {
                Step::Member(n) => {
                    bytes[at..at + n.len()].copy_from_slice(n.as_bytes());
                    at += n.len();
                    InlineStep { start: (at - n.len()) as u8, len: n.len() as u8 }
                }
                Step::Index(i) => InlineStep { start: *i as u8, len: 0 },
            };
        }
        Path::Inline { len: steps.len() as u8, steps: inline, names: bytes }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selector {
    /// Starts at the parent of the row (`..name`).
    parent: bool,
    path: Path,
    pseudos: Vec<Pseudo>,
}

/// Where a selector is applied: the current node, and the outer object it was taken from when
/// `rows.attribute` is in use.
#[derive(Clone, Copy, Debug)]
pub struct Scope<'a> {
    pub node: Node<'a>,
    pub parent: Option<Node<'a>>,
}

impl Selector {
    /// Compile a selector. Paths use names and `[n]` indexes; anything else from JSONPath
    /// (wildcards, recursive descent, filters, quoted names) is an error.
    pub fn new(text: &str) -> Result<Selector, String> {
        let mut p = SelParser { s: text, pos: 0, depth: 0 };
        let sel = p.selector()?;
        if p.pos != text.len() {
            return Err(format!("`{text}`: unexpected `{}`", &text[p.pos..]));
        }
        Ok(sel)
    }

    /// The node this selector picks in `scope`, if any: the path is followed, then the node must
    /// pass every pseudo-class.
    #[inline]
    pub fn select<'a>(&self, scope: Scope<'a>) -> Option<Node<'a>> {
        let node = self.follow(scope)?;
        self.passes(node).then_some(node)
    }

    /// The rows this selector picks: the elements of the array at the path that pass every
    /// pseudo-class, or the node itself if it is not an array and passes.
    pub fn select_rows<'a>(&self, scope: Scope<'a>) -> Vec<Node<'a>> {
        self.find_rows(scope).unwrap_or_default()
    }

    /// As [`Selector::select_rows`], but `None` when the path leads nowhere, so that a missing
    /// rows container can be told apart from an empty one.
    pub fn find_rows<'a>(&self, scope: Scope<'a>) -> Option<Vec<Node<'a>>> {
        let node = self.follow(scope)?;
        Some(match node.items() {
            Some(items) => items.filter(|&i| self.passes(i)).collect(),
            None => {
                if self.passes(node) {
                    vec![node]
                } else {
                    Vec::new()
                }
            }
        })
    }

    /// The name of the path's first step when it is a member of the row itself (not `..name`,
    /// not an index): what a [`FirstMembers`] pass can find for [`Selector::select_from_first`].
    pub fn first_member(&self) -> Option<&[u8]> {
        if self.parent {
            return None;
        }
        match &self.path {
            Path::Inline { len, steps, names } => {
                (*len > 0 && steps[0].len > 0).then(|| &names[steps[0].start as usize..][..steps[0].len as usize])
            }
            Path::Heap(steps) => match steps.first() {
                Some(Step::Member(n)) => Some(n.as_bytes()),
                _ => None,
            },
        }
    }

    /// [`Selector::select`] with the path's first member already found in the row (`first`:
    /// its value, `None` when the row has none); the same node.
    #[inline]
    pub fn select_from_first<'a>(&self, first: Option<Node<'a>>) -> Option<Node<'a>> {
        let first = first?;
        if self.pseudos.is_empty() && matches!(&self.path, Path::Inline { len: 1, .. }) {
            return Some(first);
        }
        let node = self.follow_from(first, 1)?;
        self.passes(node).then_some(node)
    }

    #[inline]
    fn follow<'a>(&self, scope: Scope<'a>) -> Option<Node<'a>> {
        let node = if self.parent { scope.parent? } else { scope.node };
        self.follow_from(node, 0)
    }

    /// The path followed from `node`, its first `skip` steps left out.
    #[inline]
    fn follow_from<'a>(&self, mut node: Node<'a>, skip: usize) -> Option<Node<'a>> {
        match &self.path {
            Path::Inline { len, steps, names } => {
                for s in steps[..*len as usize].iter().skip(skip) {
                    node = match s.len {
                        0 => node.items()?.nth(s.start as usize)?,
                        n => node.get_bytes(&names[s.start as usize..][..n as usize])?,
                    };
                }
            }
            Path::Heap(steps) => {
                for step in steps.iter().skip(skip) {
                    node = match step {
                        Step::Member(name) => node.get(name)?,
                        Step::Index(i) => node.items()?.nth(*i)?,
                    };
                }
            }
        }
        Some(node)
    }

    fn passes(&self, node: Node<'_>) -> bool {
        self.pseudos.iter().all(|p| match p {
            Pseudo::Has(sel) => sel.select(Scope { node, parent: None }).is_some(),
            Pseudo::Not(sel) => sel.select(Scope { node, parent: None }).is_none(),
            Pseudo::Contains(text) => node.text().contains(text.as_str()),
        })
    }
}

/// The deepest `:has()` and `:not()` nesting a selector may have. Parsing and matching recurse
/// once per level, and definitions are downloaded input; no upstream definition nests more than
/// two.
pub const MAX_SELECTOR_NESTING: usize = 32;

struct SelParser<'a> {
    s: &'a str,
    pos: usize,
    /// `:has()` and `:not()` around the current position.
    depth: usize,
}

impl SelParser<'_> {
    fn rest(&self) -> &str {
        &self.s[self.pos..]
    }

    fn selector(&mut self) -> Result<Selector, String> {
        let (mut parent, mut steps, mut pseudos) = (false, Vec::new(), Vec::new());
        if self.rest().starts_with("..") {
            parent = true;
            self.pos += 2;
            self.name(&mut steps)?;
        } else if self.rest().starts_with('$') {
            self.pos += 1;
            if self.rest().starts_with('.') {
                self.pos += 1;
                self.name(&mut steps)?;
            } else {
                self.indexes(&mut steps)?;
            }
        } else if !self.rest().is_empty() && !self.rest().starts_with([':', ')']) {
            self.name(&mut steps)?;
        }
        while self.rest().starts_with('.') {
            self.pos += 1;
            self.name(&mut steps)?;
        }
        while self.rest().starts_with(':') {
            let pseudo = if self.rest().starts_with(":has(") {
                self.pos += 5;
                Pseudo::Has(Box::new(self.inner()?))
            } else if self.rest().starts_with(":not(") {
                self.pos += 5;
                Pseudo::Not(Box::new(self.inner()?))
            } else if self.rest().starts_with(":contains(") {
                self.pos += 10;
                Pseudo::Contains(self.contains_text()?)
            } else {
                return Err(format!("`{}`: unknown pseudo-class at `{}`", self.s, self.rest()));
            };
            pseudos.push(pseudo);
        }
        Ok(Selector { parent, path: Path::new(steps), pseudos })
    }

    fn inner(&mut self) -> Result<Selector, String> {
        if self.depth == MAX_SELECTOR_NESTING {
            return Err(format!("`{}`: more than {MAX_SELECTOR_NESTING} nested `:has()` and `:not()`", self.s));
        }
        self.depth += 1;
        let sel = self.selector();
        self.depth -= 1;
        let sel = sel?;
        if !self.rest().starts_with(')') {
            return Err(format!("`{}`: missing `)`", self.s));
        }
        self.pos += 1;
        Ok(sel)
    }

    /// The text of `:contains(...)`, up to the `)` that balances it. Surrounding double or single
    /// quotes are removed (**Probe**: the corpus writes both `:contains(DTS)` and
    /// `:contains("a")`).
    fn contains_text(&mut self) -> Result<String, String> {
        let mut depth = 0;
        for (i, c) in self.rest().char_indices() {
            match c {
                '(' => depth += 1,
                ')' if depth == 0 => {
                    let raw = &self.rest()[..i];
                    let text = ['"', '\'']
                        .iter()
                        .find_map(|q| raw.strip_prefix(*q).and_then(|r| r.strip_suffix(*q)).filter(|_| raw.len() >= 2))
                        .unwrap_or(raw)
                        .to_string();
                    self.pos += i + 1;
                    return Ok(text);
                }
                ')' => depth -= 1,
                _ => {}
            }
        }
        Err(format!("`{}`: `:contains(` without `)`", self.s))
    }

    /// A member name, then any `[n]` indexes.
    fn name(&mut self, steps: &mut Vec<Step>) -> Result<(), String> {
        let len =
            self.rest().find(['.', '[', ']', ':', '(', ')', '$', '*', '\'', '"', ' ']).unwrap_or(self.rest().len());
        if len == 0 {
            return Err(format!("`{}`: expected a member name at `{}`", self.s, self.rest()));
        }
        steps.push(Step::Member(self.rest()[..len].to_string()));
        self.pos += len;
        self.indexes(steps)
    }

    fn indexes(&mut self, steps: &mut Vec<Step>) -> Result<(), String> {
        while self.rest().starts_with('[') {
            let end = self.rest().find(']').ok_or_else(|| format!("`{}`: `[` without `]`", self.s))?;
            let inside = &self.rest()[1..end];
            let i: usize = inside.parse().map_err(|_| {
                format!("`{}`: only `[n]` with a whole number is supported, found `[{inside}]`", self.s)
            })?;
            steps.push(Step::Index(i));
            self.pos += end + 1;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every input's outcome: the error's offset and message, or the whole tree's text.
    fn outcomes() -> Vec<String> {
        use crate::date::{Timestamp, UTC};
        use std::fmt::Write as _;
        let mut inputs: Vec<String> = [
            "", " ", "{", "{ ", "{\"a\"", "{\"a\" 1}", "{\"a\":}", "{\"a\":1 \"b\":2}", "{\"a\":1,}", "{ \"a\" : 1 , }",
            "{,}", "{\"a\":1;}", "{ 1:2}", "[1,]", "[ 1 , ]", "[1 2]", "[", "[ ", "[,]", "[1;]", "-", "-a", "01", "-01", "-0",
            "1.", "1.e5", "1e", "1e+", "1E-x", "1.5e3", "-0.0", "0.25E+02", "12345678901234567890123", "\"\\x\"", "[1] x",
            "{'a': 1}", "\"a\nb\"", "\"abc", "\"ab\\", "\"\\u12\"", "\"\\ud83d\\u0041\"", "\"\\ud83dx\"", "tru", "nul", "fals", "[-]",
            "{\"a\":1}}", "\u{feff}1", "\t\r\n [ true ,false , null ]\n", "\"2021-10-18T00:34:50.000000Z\"",
            "[\"2021-10-18T00:34:50+02:00\", \"2021-10-18T00:34:50\", \"2021-13-18T00:34:50\", \"x2021-10-18T00:34:50\"]",
            "\"\\u00322021-10-18T00:34:50\"", "\"\\u0032021-10-18T00:34:50\"",
            "{ \"a\" : 1 , \"b\":[ 1 ,2 ,{ } ], \"a\":\"x\", \"ab\":2, \"ba\":3, \"\\u0061\":4, \"\":5, \"\":6, \"ab\":7 }",
            "{\"id\":1,\"nm\":2,\"g\":3,\"id\":4,\"x\":{\"id\":5,\"id\":6},\"nm\":[7,{\"nm\":8}],\"q\\\"\":9,\"q\\\"\":10}",
            "{\"caf\u{e9}\":1,\"caf\\u00e9\":2,\"\u{1F600}\":3}",
            "[1,[2,[3,{\"a\":[]}]],-4.5e-3,\"s\\/t\\b\\f\\n\\r\\t\"]",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        for n in [63, 64, 65] {
            inputs.push("[".repeat(n) + &"]".repeat(n));
            inputs.push("{\"a\":".repeat(n) + "1" + &"}".repeat(n));
            inputs.push("[{\"a\":".repeat(n / 2) + "[]" + &"}]".repeat(n / 2));
        }
        let mut many = String::from("{");
        for i in 0..200 {
            let _ = write!(many, "\"{}{}\":{i},", (b'a' + (i % 26) as u8) as char, "z".repeat(i / 26));
        }
        many.push_str("\"a\":-1}");
        inputs.push(many);
        let clock = Clock { now: Timestamp(0), zone: &UTC };
        inputs
            .iter()
            .map(|t| match parse(t, &clock) {
                Ok(d) => format!("ok {}", d.root().text()),
                Err(e) => format!("err {} {}", e.offset, e.message),
            })
            .collect()
    }

    #[test]
    fn outcomes_are_the_recorded_ones() {
        let want = include_str!("../tests/data/json_outcomes.txt");
        let got = outcomes().join("\n");
        for (k, (g, w)) in got.lines().zip(want.lines()).enumerate() {
            assert_eq!(g, w, "line {}", k + 1);
        }
        assert_eq!(got.lines().count(), want.lines().count());
    }

    #[test]
    fn a_unicode_escape_takes_exactly_four_hex_digits() {
        let clock = Clock { now: crate::date::Timestamp(0), zone: &crate::date::UTC };
        let text = |t: &str| parse(t, &clock).map(|d| d.root().text()).map_err(|e| e.message);
        assert_eq!(text(r#""\u00e9\u00C9""#).as_deref(), Ok("éÉ"));
        for bad in [r#""\u+0e9""#, r#""\u-0e9""#, r#""\u 0e9""#, r#""\u0e9""#, r#""\ud800\u+c00""#] {
            assert!(text(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn digit_stop_finds_the_first_non_digit() {
        for stop in 0..=255u8 {
            for at in 0..20 {
                let mut b = vec![b'7'; 24];
                b[at] = stop;
                let want = if stop.is_ascii_digit() { 24 } else { at };
                assert_eq!(digit_stop(&b, 0), want, "stop {stop:#x} at {at}");
                assert_eq!(digit_stop(&b, at.min(3)), want.max(at.min(3)), "stop {stop:#x} at {at}, from 3");
            }
        }
        assert_eq!(digit_stop(b"", 0), 0);
        assert_eq!(digit_stop(b"12", 0), 2);
        assert_eq!(digit_stop(b"0123456789x", 0), 10);
    }

    #[test]
    fn string_stop_finds_the_first_quote_backslash_or_control() {
        let text: Vec<u8> = (0..400u32)
            .map(|i| [b'a', 0xC3, 0xA9, b'"', b'\\', 0x1F, 0x20, 0x7F, 0x80, 0xFF, b'x'][(i * 7 % 11) as usize])
            .collect();
        for from in 0..40 {
            for end in [text.len(), from + 1, from + 8, from + 9, from + 23] {
                let t = &text[..end.min(text.len())];
                let want =
                    (from..t.len()).find(|&i| matches!(t[i], b'"' | b'\\' | 0..=0x1F)).unwrap_or(t.len().max(from));
                assert_eq!(string_stop(t, from), want, "from {from} len {}", t.len());
            }
        }
        let plain = b"abcdefghijklmnopqrstuvwxyz0123456789";
        assert_eq!(string_stop(plain, 0), plain.len());
    }

    #[test]
    fn dates_are_written_as_newtonsoft_writes_them() {
        let mut t = -62_000_000_000i64;
        while t < 254_000_000_000 {
            let c = Civil::from_secs(t);
            let want =
                format!("{:02}/{:02}/{:04} {:02}:{:02}:{:02}", c.month, c.day, c.year, c.hour, c.minute, c.second);
            let mut got = String::new();
            push_newtonsoft_date(t, &mut got);
            assert_eq!(got, want, "{t}");
            t += 3_333_333;
        }
    }
    use crate::date::{FixedZone, Timestamp, UTC};

    fn doc(text: &str) -> Doc<'_> {
        parse(text, &Clock { now: Timestamp(0), zone: &UTC }).unwrap()
    }

    fn pick(json: &Doc, sel: &str) -> Option<String> {
        Selector::new(sel).unwrap().select(Scope { node: json.root(), parent: None }).map(|n| n.text())
    }

    #[test]
    fn first_members_select_what_select_does() {
        let rows = [
            r#"{"id": 1, "name": "a", "size": 2, "name": "dup", "na\u006de": "esc", "meta": {"poster": "p", "genres": ["x", "y"]}, "b": 1, "a": 2}"#,
            r#"{"meta": [1], "size": "s", "id": {"x": 1}, "": 3, "seeders": 4, "seeder": 5}"#,
            r#"{}"#,
            r#"[{"id": 1}]"#,
            r#""text""#,
            r#"{"x\"y": 1, "id": null}"#,
            r#"{"created_unit": 1, "created_unix": 2, "a_very_long_name_here_2": 3, "a_very_long_name_here_1": 4, "category_i": 5, "category_id": 6}"#,
            r#"{"a_very_long_name_here_1": 4, "created_unix": 7, "seeders\u0000": 8, "category_idé": 9, "category_id": 10}"#,
        ];
        let sels = [
            "id",
            "name",
            "size",
            "meta.poster",
            "meta.genres[1]",
            "meta[0]",
            "seeders",
            "seeder",
            "b",
            "a",
            "x\"y",
            "missing",
            "id:has(x)",
            "id:not(x)",
            "name:contains(du)",
            "..id",
            "[0]",
            "$.id",
            "$[0].id",
            "created_unix",
            "a_very_long_name_here_1",
            "category_id",
            "created_unit",
        ];
        let compiled: Vec<Selector> = sels.iter().filter_map(|s| Selector::new(s).ok()).collect();
        assert!(compiled.len() >= sels.len() - 2, "most selectors compile");
        let names: Vec<&[u8]> = compiled.iter().filter_map(Selector::first_member).fold(Vec::new(), |mut v, n| {
            if !v.contains(&n) {
                v.push(n);
            }
            v
        });
        assert!(names.len() >= 9);
        let pass = FirstMembers::new(&names);
        let mut hits = Vec::new();
        for text in rows {
            let j = doc(text);
            let row = j.root();
            pass.run(row, &mut hits);
            for c in &compiled {
                let scope = Scope { node: row, parent: None };
                let want = c.select(scope);
                let got = match c.first_member() {
                    Some(n) => {
                        let k = names.iter().position(|&have| have == n).unwrap();
                        c.select_from_first(hits[k].map(|m| row.member_value(m)))
                    }
                    None => continue,
                };
                assert_eq!(got.map(|n| n.text()), want.map(|n| n.text()), "{c:?} on {text}");
                assert!(got.zip(want).is_none_or(|(g, w)| g == w), "the same node");
            }
        }
        let many: Vec<String> = (0..FirstMembers::MAX).map(|i| format!("n{i}")).collect();
        let many: Vec<&[u8]> = many.iter().map(|n| n.as_bytes()).collect();
        let j = doc(r#"{"n254": 1, "n0": 2}"#);
        FirstMembers::new(&many).run(j.root(), &mut hits);
        assert_eq!((hits[254], hits[0], hits[1]), (Some(0), Some(1), None));
    }

    #[test]
    fn reads_json_and_rejects_what_is_not() {
        let j = doc(r#"{"a": [1, -2.5, "x\u00e9\ud83d\ude00", true, null], "b": {}, "a2": []}"#);
        assert_eq!(pick(&j, "a[2]").as_deref(), Some("xé😀"));
        for bad in ["", "{", "[1,]", "{\"a\" 1}", "01", "1.", "\"\\x\"", "[1] x", "{'a': 1}", "\"a\nb\""] {
            assert!(parse(bad, &Clock { now: Timestamp(0), zone: &UTC }).is_err(), "{bad}");
        }
        let deep = "[".repeat(65) + &"]".repeat(65);
        assert!(parse(&deep, &Clock { now: Timestamp(0), zone: &UTC }).is_err());
        let ok = "[".repeat(64) + &"]".repeat(64);
        assert!(parse(&ok, &Clock { now: Timestamp(0), zone: &UTC }).is_ok());
    }

    #[test]
    fn values_have_newtonsoft_text() {
        let j = doc(
            r#"{"i": 1234567890123, "z": -0, "f": 1.0, "g": 0.5, "e": 1e20, "s": 1e-7, "t": true, "n": null, "big": 123456789012345678901234567890}"#,
        );
        assert_eq!(pick(&j, "i").as_deref(), Some("1234567890123"));
        assert_eq!(pick(&j, "z").as_deref(), Some("0"));
        assert_eq!(pick(&j, "f").as_deref(), Some("1"));
        assert_eq!(pick(&j, "g").as_deref(), Some("0.5"));
        assert_eq!(pick(&j, "e").as_deref(), Some("1E+20"));
        assert_eq!(pick(&j, "s").as_deref(), Some("1E-07"));
        assert_eq!(pick(&j, "t").as_deref(), Some("True"));
        assert_eq!(pick(&j, "n").as_deref(), Some(""));
        assert_eq!(pick(&j, "big").as_deref(), Some("123456789012345678901234567890"));
        let more = doc(r#"{"zero": 0, "neg": -12, "ten": 10, "tens": -100, "e0": 0e0, "ne": -0E2, "x": -0.0}"#);
        let texts = ["zero", "neg", "ten", "tens", "e0", "ne", "x"].map(|k| pick(&more, k).unwrap());
        assert_eq!(texts, ["0", "-12", "10", "-100", "0", "-0", "-0"]);
        let ints = doc(
            r#"{"max": 9223372036854775807, "min": -9223372036854775808, "over": 9223372036854775808, "under": -9223372036854775809, "f": 1e30, "s": "9223372036854775808"}"#,
        );
        let big = |sel: &str| {
            Selector::new(sel).unwrap().select(Scope { node: ints.root(), parent: None }).unwrap().is_big_integer()
        };
        assert_eq!(["max", "min", "over", "under", "f", "s"].map(big), [false, false, true, true, false, false]);
        assert_eq!(dotnet_double(123456789012345.0), "123456789012345");
        for (v, text) in [
            (1.0, "1"),
            (-1.0, "-1"),
            (0.5, "0.5"),
            (-0.0, "-0"),
            (0.0, "0"),
            (100.0, "100"),
            (1e14, "100000000000000"),
            (-999_999_999_999_999.0, "-999999999999999"),
            (1e16, "10000000000000000"),
            (1e17, "1E+17"),
            (1.5e17, "1.5E+17"),
            (12_345_678_901_234_568.0, "12345678901234568"),
            (1_234_567_890_123_456.0, "1234567890123456"),
            // 2^56: shortest digits 7205759403792794, padded with a zero as .NET pads them.
            (72_057_594_037_927_936.0, "72057594037927940"),
            (1e-5, "1E-05"),
            (-1e-5, "-1E-05"),
            (1.5e-5, "1.5E-05"),
            (9.999e-5, "9.999E-05"),
            (0.000_123_456_789_012_345_67, "0.00012345678901234567"),
            (1e21, "1E+21"),
            (12_345_678_901_234_567_890.0, "1.2345678901234567E+19"),
            (3.0e-7, "3E-07"),
            (-1.25e-6, "-1.25E-06"),
            (1.5e-7, "1.5E-07"),
            (0.000123, "0.000123"),
            (123.456, "123.456"),
            (99_999_999_999_999.9, "99999999999999.9"),
            (f64::MAX, "1.7976931348623157E+308"),
            (5e-324, "5E-324"),
            (f64::INFINITY, "∞"),
            (f64::NEG_INFINITY, "-∞"),
            (f64::NAN, "NaN"),
        ] {
            let mut pushed = String::from("x");
            push_dotnet_double(v, &mut pushed);
            assert_eq!(pushed, format!("x{text}"), "{v}");
        }
        assert_eq!(dotnet_double(1e15), "1000000000000000");
        assert_eq!(dotnet_double(0.0001), "0.0001");
        assert_eq!(dotnet_double(1.2345678901234568e17), "1.2345678901234568E+17");
        let arr = doc(r#"{"g": ["Action", "Drama"], "o": {"k": [1, {}]}}"#);
        assert_eq!(pick(&arr, "g").unwrap(), "[\n  \"Action\",\n  \"Drama\"\n]");
        assert_eq!(pick(&arr, "o").unwrap(), "{\n  \"k\": [\n    1,\n    {}\n  ]\n}");
    }

    /// From 10^-3 to 10^9 .NET writes the shortest round-trip digits as a plain decimal, as
    /// Rust's `Display` does: thousandths, their neighbouring doubles and spread bit patterns.
    #[test]
    fn short_decimals_are_shortest_round_trip() {
        let check = |v: f64| {
            let mut out = String::new();
            push_dotnet_double(v, &mut out);
            assert_eq!(out, format!("{v}"), "{:e} ({:#x})", v, v.to_bits());
        };
        let mut k = 1u64;
        while k < 1_000_000_000_000 {
            let v = k as f64 / 1000.0;
            for v in [v, -v, f64::from_bits(v.to_bits() + 1), f64::from_bits(v.to_bits() - 1)] {
                check(v);
            }
            k = if k < 200_000 { k + 1 } else { k + k / 997 + 1 };
        }
        let mut x = 0x9E37_79B9_7F4A_7C15_u64;
        for _ in 0..200_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let v = (x >> 11) as f64 * 2f64.powi(-13 - (x % 48) as i32);
            if (1e-3..1e9).contains(&v.abs()) {
                check(v);
            }
        }
    }

    #[test]
    fn iso_dates_become_dotnet_text() {
        let j = doc(
            r#"{"utc": "2021-10-18T00:34:50.000000Z", "plain": "2021-10-18T00:34:50", "off": "2021-10-18T02:34:50+02:00", "short": "2021-10-18", "space": "2021-10-18 00:34:50", "bad": "2021-13-18T00:34:50"}"#,
        );
        assert_eq!(pick(&j, "utc").as_deref(), Some("10/18/2021 00:34:50"));
        assert_eq!(pick(&j, "plain").as_deref(), Some("10/18/2021 00:34:50"));
        assert_eq!(pick(&j, "off").as_deref(), Some("10/18/2021 00:34:50"));
        assert_eq!(pick(&j, "short").as_deref(), Some("2021-10-18"));
        assert_eq!(pick(&j, "space").as_deref(), Some("2021-10-18 00:34:50"));
        assert_eq!(pick(&j, "bad").as_deref(), Some("2021-13-18T00:34:50"));
        let cet = FixedZone(3600);
        let j =
            parse(r#"["2021-10-18T02:34:50+02:00", "2021-10-18T00:34:50Z"]"#, &Clock { now: Timestamp(0), zone: &cet })
                .unwrap();
        assert_eq!(pick(&j, "$[0]").as_deref(), Some("10/18/2021 01:34:50"));
        assert_eq!(pick(&j, "$[1]").as_deref(), Some("10/18/2021 00:34:50"));
        assert_eq!(doc(r#"["2021-10-18T00:34:50Z"]"#).root().text(), "[\n  \"2021-10-18T00:34:50Z\"\n]");
    }

    #[test]
    fn paths_and_pseudo_classes() {
        let j = doc(r#"{"data": [
            {"id": 1, "name": "Show DTS 1080p", "promo": {"down": 1}, "files": [{"name": "a.mkv"}], "attributes": {"size": 5}},
            {"id": 2, "name": "Show AAC 720p", "promo": {"down": 0.5}, "uploader": "bob"},
            {"id": 3, "name": "xyz", "promo": {"down": 0}}
        ], "total": 3}"#);
        let rows = |sel: &str| -> Vec<String> {
            Selector::new(sel)
                .unwrap()
                .select_rows(Scope { node: j.root(), parent: None })
                .iter()
                .map(|r| r.get("id").unwrap().text())
                .collect()
        };
        assert_eq!(rows("data"), ["1", "2", "3"]);
        assert_eq!(rows("$.data"), ["1", "2", "3"]);
        assert_eq!(rows("data:not(promo.down:contains(.))"), ["1", "3"]);
        assert_eq!(rows("data:has(attributes.size)"), ["1"]);
        assert_eq!(rows("data:not(uploader)"), ["1", "3"]);
        assert_eq!(rows("data:has(uploader:contains(bob))"), ["2"]);
        assert_eq!(rows(r#"data:not(name:contains("x")):not(name:contains("A"))"#), ["1"]);
        assert_eq!(rows("nothing"), Vec::<String>::new());
        assert_eq!(pick(&j, "total").as_deref(), Some("3"));
        assert_eq!(pick(&j, "data[0].files[0].name").as_deref(), Some("a.mkv"));
        assert_eq!(pick(&j, "$.data[1].id").as_deref(), Some("2"));
        assert_eq!(pick(&j, "data[0].name:contains(DTS)").as_deref(), Some("Show DTS 1080p"));
        assert_eq!(pick(&j, "data[1].name:contains(DTS)"), None);
        assert_eq!(pick(&j, "data[1].name:not(:contains(DTS))").as_deref(), Some("Show AAC 720p"));
        assert_eq!(pick(&j, "data[0].name:has(:contains(1080p))").as_deref(), Some("Show DTS 1080p"));
        assert_eq!(pick(&j, "data[9].id"), None);
        assert_eq!(pick(&j, "total.x"), None);
    }

    #[test]
    fn repeated_names_keep_the_first_place_and_the_last_value() {
        let j = doc(r#"{"a": 1, "b": {"x": [1, {"y": 2}]}, "a": [3, 4], "c": "é", "a": {"z": 5}, "b": 6}"#);
        assert_eq!(pick(&j, "a.z").as_deref(), Some("5"));
        assert_eq!(pick(&j, "b").as_deref(), Some("6"));
        assert_eq!(pick(&j, "c").as_deref(), Some("é"));
        assert_eq!(j.root().text(), "{\n  \"a\": {\n    \"z\": 5\n  },\n  \"b\": 6,\n  \"c\": \"é\"\n}");
        let rows = Selector::new("$").unwrap().select(Scope { node: j.root(), parent: None }).unwrap();
        assert_eq!(rows.get("\u{61}").map(|n| n.text()).as_deref(), Some("{\n  \"z\": 5\n}"));
    }

    #[test]
    fn indexes_and_members_step_over_nested_values() {
        let j = doc(r#"[{"a": [[], {}, [1, [2, {"k": "v"}]]], "b": "after"}, [], {"c": [true, false, null]}, "last"]"#);
        assert_eq!(pick(&j, "$[0].b").as_deref(), Some("after"));
        assert_eq!(pick(&j, "$[0].a[2][1][1].k").as_deref(), Some("v"));
        assert_eq!(pick(&j, "$[1]").as_deref(), Some("[]"));
        assert_eq!(pick(&j, "$[2].c[1]").as_deref(), Some("False"));
        assert_eq!(pick(&j, "$[2].c[2]").as_deref(), Some(""));
        assert_eq!(pick(&j, "$[3]").as_deref(), Some("last"));
        assert_eq!(pick(&j, "$[4]"), None);
        assert_eq!(pick(&j, "$[0].a[1]").as_deref(), Some("{}"));
        assert_eq!(Selector::new("$").unwrap().select_rows(Scope { node: j.root(), parent: None }).len(), 4);
    }

    #[test]
    fn parent_prefix_reads_the_outer_row() {
        let j = doc(r#"{"title": "Movie", "torrents": [{"q": "720p"}, {"q": "1080p"}]}"#);
        let item = j.root().get("torrents").unwrap().items().unwrap().nth(1).unwrap();
        let scope = Scope { node: item, parent: Some(j.root()) };
        assert_eq!(Selector::new("..title").unwrap().select(scope).map(|n| n.text()).as_deref(), Some("Movie"));
        assert_eq!(Selector::new("q").unwrap().select(scope).map(|n| n.text()).as_deref(), Some("1080p"));
        assert_eq!(Selector::new("..title").unwrap().select(Scope { node: j.root(), parent: None }), None);
    }

    #[test]
    fn inline_and_heap_paths_select_alike() {
        let long = "n".repeat(INLINE_NAMES);
        let longer = "n".repeat(INLINE_NAMES + 1);
        let items: String = (0..300).map(|i| format!("{{\"v\": {i}}}")).collect::<Vec<_>>().join(",");
        let text = format!(
            r#"{{"a": {{"b": {{"c": {{"d": "four"}}, "x": "three"}}}}, "{long}": "fits", "{longer}": "spills", "é": "two bytes", "list": [{items}]}}"#
        );
        let j = doc(&text);
        let cases: [(&str, Option<&str>, bool); 9] = [
            ("a.b.x", Some("three"), true),
            ("a.b.c.d", Some("four"), false),
            (&long, Some("fits"), true),
            (&longer, Some("spills"), false),
            ("é", Some("two bytes"), true),
            ("list[255].v", Some("255"), true),
            ("list[256].v", Some("256"), false),
            ("a.b.y", None, true),
            ("$.a.b.x", Some("three"), true),
        ];
        for (sel, want, inline) in cases {
            let compiled = Selector::new(sel).unwrap();
            assert_eq!(matches!(compiled.path, Path::Inline { .. }), inline, "{sel}");
            assert_eq!(pick(&j, sel).as_deref(), want, "{sel}");
        }
    }

    #[test]
    fn unsupported_selectors_are_errors() {
        for bad in ["a[*]", "a..b", "a[-1]", "$..a", "a:first", "a:has(b", "a:contains(x", "['a']", "a.", "a[0"] {
            assert!(Selector::new(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn selector_nesting_is_capped() {
        let nested = |n: usize, pseudo: &str| format!("{}b{}", format!("a:{pseudo}(").repeat(n), ")".repeat(n));
        let j = doc(r#"{"a": {"a": {"b": 1}}}"#);
        for pseudo in ["has", "not"] {
            let deepest = Selector::new(&nested(MAX_SELECTOR_NESTING, pseudo)).unwrap();
            let _ = deepest.select(Scope { node: j.root(), parent: None });
            let err = Selector::new(&nested(MAX_SELECTOR_NESTING + 1, pseudo)).unwrap_err();
            assert!(err.contains("nested"), "{err}");
            assert!(Selector::new(&nested(100_000, pseudo)).is_err());
        }
    }
}
