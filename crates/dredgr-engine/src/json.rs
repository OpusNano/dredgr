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
//!   (`1.0` is `1`, `1e20` is `1E+20`).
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

use std::borrow::Cow;
use std::fmt::{self, Write as _};

use crate::date::{Civil, Clock, days_from_civil};

/// Newtonsoft's default nesting limit.
const MAX_DEPTH: usize = 64;

/// A JSON value. Strings and numbers borrow from the text that was read where they can (a
/// string without escapes), so reading a response allocates little beyond the containers.
#[derive(Clone, Debug, PartialEq)]
pub enum Json<'a> {
    Null,
    Bool(bool),
    /// The number as written; its text form is computed by [`Json::text`].
    Number(&'a str),
    String(Cow<'a, str>),
    /// A string Newtonsoft reads as a date, already in its text form `MM/dd/yyyy HH:mm:ss`; the
    /// original is kept for re-serialising.
    /// A string Newtonsoft reads as a date: the local wall-clock instant (seconds since the
    /// epoch) its text stands for, written as `MM/dd/yyyy HH:mm:ss` when read, and the string.
    Date { wall: i64, original: Cow<'a, str> },
    Array(Vec<Json<'a>>),
    /// Members in document order; a repeated name keeps its first position and its last value.
    Object(Vec<(Cow<'a, str>, Json<'a>)>),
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
pub fn parse<'a>(text: &'a str, clock: &Clock<'_>) -> Result<Json<'a>, JsonError> {
    let mut p = Reader { text, b: text.as_bytes(), pos: 0, clock, members: Vec::new(), items: Vec::new() };
    if p.b.starts_with(b"\xEF\xBB\xBF") {
        p.pos = 3;
    }
    p.ws();
    let v = p.value(0)?;
    p.ws();
    if p.pos != p.b.len() {
        return p.err("text after the JSON value");
    }
    Ok(v)
}

struct Reader<'a, 'c> {
    text: &'a str,
    b: &'a [u8],
    pos: usize,
    clock: &'c Clock<'c>,
    /// The members and items of the objects and arrays being read, innermost last: each takes
    /// its own off the end when it closes, in one allocation of the right size (instead of a
    /// vector per object that grows four times on the way to a row's dozen members).
    members: Vec<(Cow<'a, str>, Json<'a>)>,
    items: Vec<Json<'a>>,
}

impl<'a> Reader<'a, '_> {
    fn err<T>(&self, message: &str) -> Result<T, JsonError> {
        Err(JsonError { offset: self.pos, message: message.to_string() })
    }

    fn ws(&mut self) {
        while self.pos < self.b.len() && matches!(self.b[self.pos], b' ' | b'\t' | b'\n' | b'\r') {
            self.pos += 1;
        }
    }

    fn eat(&mut self, c: u8) -> bool {
        if self.b.get(self.pos) == Some(&c) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json<'a>, JsonError> {
        // At most 64 arrays and objects inside one another.
        if depth >= MAX_DEPTH && matches!(self.b.get(self.pos), Some(b'{' | b'[')) {
            return self.err("nested too deeply");
        }
        match self.b.get(self.pos) {
            None => self.err("unexpected end"),
            Some(b'{') => {
                self.pos += 1;
                let start = self.members.len();
                self.ws();
                if self.eat(b'}') {
                    return Ok(Json::Object(Vec::new()));
                }
                loop {
                    self.ws();
                    if self.b.get(self.pos) != Some(&b'"') {
                        return self.err("expected a member name");
                    }
                    let name = self.string()?;
                    self.ws();
                    if !self.eat(b':') {
                        return self.err("expected `:`");
                    }
                    self.ws();
                    let v = self.value(depth + 1)?;
                    // A repeated name keeps its place and takes the later value.
                    match self.members[start..].iter_mut().find(|(n, _)| crate::html::tokenizer::eq_short(n.as_bytes(), name.as_bytes())) {
                        Some(slot) => slot.1 = v,
                        None => self.members.push((name, v)),
                    }
                    self.ws();
                    if self.eat(b',') {
                        continue;
                    }
                    if self.eat(b'}') {
                        return Ok(Json::Object(self.members.drain(start..).collect()));
                    }
                    return self.err("expected `,` or `}`");
                }
            }
            Some(b'[') => {
                self.pos += 1;
                let start = self.items.len();
                self.ws();
                if self.eat(b']') {
                    return Ok(Json::Array(Vec::new()));
                }
                loop {
                    self.ws();
                    let v = self.value(depth + 1)?;
                    self.items.push(v);
                    self.ws();
                    if self.eat(b',') {
                        continue;
                    }
                    if self.eat(b']') {
                        return Ok(Json::Array(self.items.drain(start..).collect()));
                    }
                    return self.err("expected `,` or `]`");
                }
            }
            Some(b'"') => {
                let s = self.string()?;
                Ok(match newtonsoft_date(&s, self.clock) {
                    Some(wall) => Json::Date { wall, original: s },
                    None => Json::String(s),
                })
            }
            Some(b't') if self.b[self.pos..].starts_with(b"true") => {
                self.pos += 4;
                Ok(Json::Bool(true))
            }
            Some(b'f') if self.b[self.pos..].starts_with(b"false") => {
                self.pos += 5;
                Ok(Json::Bool(false))
            }
            Some(b'n') if self.b[self.pos..].starts_with(b"null") => {
                self.pos += 4;
                Ok(Json::Null)
            }
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(_) => self.err("unexpected character"),
        }
    }

    fn number(&mut self) -> Result<Json<'a>, JsonError> {
        let start = self.pos;
        let digits = |r: &mut Self| {
            let s = r.pos;
            while r.pos < r.b.len() && r.b[r.pos].is_ascii_digit() {
                r.pos += 1;
            }
            r.pos - s
        };
        self.eat(b'-');
        let int_start = self.pos;
        let n = digits(self);
        if n == 0 || (n > 1 && self.b[int_start] == b'0') {
            return self.err("malformed number");
        }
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
        // Only ASCII was consumed, so both ends are character boundaries.
        Ok(Json::Number(&self.text[start..self.pos]))
    }

    fn string(&mut self) -> Result<Cow<'a, str>, JsonError> {
        self.pos += 1; // opening quote
        // Without escapes the string is a slice of the input.
        let first = self.pos;
        let end = string_stop(self.b, first);
        if self.b.get(end) == Some(&b'"') {
            self.pos = end + 1;
            return Ok(Cow::Borrowed(&self.text[first..end]));
        }
        let mut out = String::new();
        loop {
            let start = self.pos;
            self.pos = string_stop(self.b, self.pos);
            // The input is a &str and we stopped on ASCII, so this slice is valid UTF-8.
            out.push_str(std::str::from_utf8(&self.b[start..self.pos]).expect("utf-8 boundary"));
            match self.b.get(self.pos) {
                None => return self.err("unterminated string"),
                Some(b'"') => {
                    self.pos += 1;
                    return Ok(Cow::Owned(out));
                }
                Some(b'\\') => {
                    self.pos += 1;
                    let Some(&e) = self.b.get(self.pos) else { return self.err("unterminated string") };
                    self.pos += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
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
                            out.push(c.unwrap_or('\u{FFFD}'));
                        }
                        _ => return self.err("unknown escape"),
                    }
                }
                Some(_) => return self.err("control character in string"),
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, JsonError> {
        let h = self.b.get(self.pos..self.pos + 4).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u32::from_str_radix(h, 16).ok());
        match h {
            Some(v) => {
                self.pos += 4;
                Ok(v)
            }
            None => self.err("bad \\u escape"),
        }
    }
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
    if year == 0 || !(1..=12).contains(&month) || day == 0 || day > crate::date::days_in_month(i64::from(year), month) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let mut wall = days_from_civil(i64::from(year), month, day) * 86_400 + i64::from(hour * 3600 + minute * 60 + second);
    // `Z` keeps UTC wall time; an offset is converted to local time; no zone stays as written.
    let has_offset = offset.is_some() && b[i] != b'Z';
    if let (true, Some(o)) = (has_offset, offset) {
        let utc = wall - o;
        wall = utc + i64::from(clock.zone.offset_at(utc));
    }
    Some(wall)
}

/// Where a string's plain run starting at `from` ends: the first `"`, `\` or control character
/// (or the length), eight bytes at a time (titles and hashes are tens of bytes).
#[inline]
fn string_stop(b: &[u8], from: usize) -> usize {
    const LO: u64 = 0x0101_0101_0101_0101;
    const HI: u64 = 0x8080_8080_8080_8080;
    let zero = |v: u64| v.wrapping_sub(LO) & !v & HI;
    let mut i = from;
    while i + 8 <= b.len() {
        let v = u64::from_le_bytes(b[i..i + 8].try_into().expect("eight bytes"));
        // A byte below 0x20 borrows in the subtraction (bytes from 0x80 up have their high bit
        // already, which `!v` clears); the lowest flagged byte is the first stop exactly.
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

/// A date's text as Newtonsoft's `ToString()` gives it, `MM/dd/yyyy HH:mm:ss`, written digit by
/// digit.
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

impl<'a> Json<'a> {
    /// The text Newtonsoft's `ToString()` gives this value (see the module documentation).
    pub fn text(&self) -> String {
        let mut out = String::new();
        self.push_text(&mut out);
        out
    }

    /// Append [`Json::text`] to `out`.
    pub fn push_text(&self, out: &mut String) {
        match self {
            Json::Null => {}
            Json::Bool(true) => out.push_str("True"),
            Json::Bool(false) => out.push_str("False"),
            Json::Number(n) => push_number_text(n, out),
            Json::String(s) => out.push_str(s),
            Json::Date { wall, .. } => push_newtonsoft_date(*wall, out),
            Json::Array(_) | Json::Object(_) => self.write_indented(out, 0),
        }
    }

    fn write_indented(&self, out: &mut String, indent: usize) {
        let pad = |out: &mut String, n: usize| out.extend(std::iter::repeat_n(' ', n));
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Json::Number(n) => out.push_str(n),
            Json::String(s) | Json::Date { original: s, .. } => write_json_string(out, s),
            Json::Array(items) if items.is_empty() => out.push_str("[]"),
            Json::Object(members) if members.is_empty() => out.push_str("{}"),
            Json::Array(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    out.push_str(if i == 0 { "\n" } else { ",\n" });
                    pad(out, indent + 2);
                    item.write_indented(out, indent + 2);
                }
                out.push('\n');
                pad(out, indent);
                out.push(']');
            }
            Json::Object(members) => {
                out.push('{');
                for (i, (name, v)) in members.iter().enumerate() {
                    out.push_str(if i == 0 { "\n" } else { ",\n" });
                    pad(out, indent + 2);
                    write_json_string(out, name);
                    out.push_str(": ");
                    v.write_indented(out, indent + 2);
                }
                out.push('\n');
                pad(out, indent);
                out.push('}');
            }
        }
    }

    /// The member `name` of an object.
    pub fn get(&self, name: &str) -> Option<&Json<'a>> {
        match self {
            Json::Object(members) => members.iter().find(|(n, _)| *n == name).map(|(_, v)| v),
            _ => None,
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
/// from 1E+15 up and below 1E-05).
fn push_number_text(n: &str, out: &mut String) {
    if !n.contains(['.', 'e', 'E']) {
        let digits = n.trim_start_matches('-');
        out.push_str(if digits.bytes().all(|b| b == b'0') { "0" } else { n });
        return;
    }
    match n.parse::<f64>() {
        Ok(v) => out.push_str(&dotnet_double(v)),
        Err(_) => out.push_str(n),
    }
}

/// [`dotnet_double`] appended to `out`; whole numbers below 10^15 (factors, mostly) without a
/// temporary string.
pub fn push_dotnet_double(v: f64, out: &mut String) {
    // Below 10^15 .NET writes a whole number as its digits, as `i64` does (`0` keeps its sign,
    // as `dotnet_double` writes it).
    if v == 0.0 {
        out.push_str(if v.is_sign_negative() { "-0" } else { "0" });
    } else if v.fract() == 0.0 && v.abs() < 1e15 {
        let _ = write!(out, "{}", v as i64);
    } else {
        out.push_str(&dotnet_double(v));
    }
}

/// .NET Core 3.0+ `double.ToString()`.
pub fn dotnet_double(v: f64) -> String {
    if v == 0.0 {
        return if v.is_sign_negative() { "-0".into() } else { "0".into() };
    }
    if v.is_infinite() {
        return if v > 0.0 { "∞".into() } else { "-∞".into() };
    }
    if v.is_nan() {
        return "NaN".into();
    }
    // `{:e}` gives the shortest round-trip digits: `1.5e20`, `-1e-7`.
    let sci = format!("{v:e}");
    let (mantissa, exp) = sci.split_once('e').expect("exponent");
    let exp: i32 = exp.parse().expect("exponent digits");
    let negative = mantissa.starts_with('-');
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let mut out = String::new();
    if negative {
        out.push('-');
    }
    if !(-5..15).contains(&exp) {
        out.push_str(&digits[..1]);
        if digits.len() > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        let _ = write!(out, "E{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs());
    } else if exp < 0 {
        out.push_str("0.");
        out.extend(std::iter::repeat_n('0', (-exp - 1) as usize));
        out.push_str(&digits);
    } else {
        let int_len = exp as usize + 1;
        if digits.len() <= int_len {
            out.push_str(&digits);
            out.extend(std::iter::repeat_n('0', int_len - digits.len()));
        } else {
            out.push_str(&digits[..int_len]);
            out.push('.');
            out.push_str(&digits[int_len..]);
        }
    }
    out
}

// ----- selectors -----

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

/// A compiled JSON selector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selector {
    /// Starts at the parent of the row (`..name`).
    parent: bool,
    steps: Vec<Step>,
    pseudos: Vec<Pseudo>,
}

/// Where a selector is applied: the current node, and the outer object it was taken from when
/// `rows.attribute` is in use.
#[derive(Clone, Copy, Debug)]
pub struct Scope<'a> {
    pub node: &'a Json<'a>,
    pub parent: Option<&'a Json<'a>>,
}

impl Selector {
    /// Compile a selector. Paths use names and `[n]` indexes; anything else from JSONPath
    /// (wildcards, recursive descent, filters, quoted names) is an error until a definition
    /// needs it.
    pub fn new(text: &str) -> Result<Selector, String> {
        let mut p = SelParser { s: text, pos: 0 };
        let sel = p.selector()?;
        if p.pos != text.len() {
            return Err(format!("`{text}`: unexpected `{}`", &text[p.pos..]));
        }
        Ok(sel)
    }

    /// The node this selector picks in `scope`, if any: the path is followed, then the node must
    /// pass every pseudo-class.
    pub fn select<'a>(&self, scope: Scope<'a>) -> Option<&'a Json<'a>> {
        let node = self.follow(scope)?;
        self.passes(node).then_some(node)
    }

    /// The rows this selector picks: the elements of the array at the path that pass every
    /// pseudo-class, or the node itself if it is not an array and passes.
    pub fn select_rows<'a>(&self, scope: Scope<'a>) -> Vec<&'a Json<'a>> {
        self.find_rows(scope).unwrap_or_default()
    }

    /// As [`Selector::select_rows`], but `None` when the path leads nowhere, so that a missing
    /// rows container can be told apart from an empty one.
    pub fn find_rows<'a>(&self, scope: Scope<'a>) -> Option<Vec<&'a Json<'a>>> {
        Some(match self.follow(scope)? {
            Json::Array(items) => items.iter().filter(|i| self.passes(i)).collect(),
            node => if self.passes(node) { vec![node] } else { Vec::new() },
        })
    }

    fn follow<'a>(&self, scope: Scope<'a>) -> Option<&'a Json<'a>> {
        let mut node = if self.parent { scope.parent? } else { scope.node };
        for step in &self.steps {
            node = match (step, node) {
                (Step::Member(name), _) => node.get(name)?,
                (Step::Index(i), Json::Array(items)) => items.get(*i)?,
                _ => return None,
            };
        }
        Some(node)
    }

    fn passes(&self, node: &Json) -> bool {
        self.pseudos.iter().all(|p| match p {
            Pseudo::Has(sel) => sel.select(Scope { node, parent: None }).is_some(),
            Pseudo::Not(sel) => sel.select(Scope { node, parent: None }).is_none(),
            Pseudo::Contains(text) => node.text().contains(text.as_str()),
        })
    }
}

struct SelParser<'a> {
    s: &'a str,
    pos: usize,
}

impl SelParser<'_> {
    fn rest(&self) -> &str {
        &self.s[self.pos..]
    }

    fn selector(&mut self) -> Result<Selector, String> {
        let mut sel = Selector { parent: false, steps: Vec::new(), pseudos: Vec::new() };
        if self.rest().starts_with("..") {
            sel.parent = true;
            self.pos += 2;
            self.name(&mut sel)?;
        } else if self.rest().starts_with('$') {
            self.pos += 1;
            if self.rest().starts_with('.') {
                self.pos += 1;
                self.name(&mut sel)?;
            } else {
                self.indexes(&mut sel)?;
            }
        } else if !self.rest().is_empty() && !self.rest().starts_with([':', ')']) {
            self.name(&mut sel)?;
        }
        while self.rest().starts_with('.') {
            self.pos += 1;
            self.name(&mut sel)?;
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
            sel.pseudos.push(pseudo);
        }
        Ok(sel)
    }

    fn inner(&mut self) -> Result<Selector, String> {
        let sel = self.selector()?;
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
    fn name(&mut self, sel: &mut Selector) -> Result<(), String> {
        let len = self.rest().find(['.', '[', ']', ':', '(', ')', '$', '*', '\'', '"', ' ']).unwrap_or(self.rest().len());
        if len == 0 {
            return Err(format!("`{}`: expected a member name at `{}`", self.s, self.rest()));
        }
        sel.steps.push(Step::Member(self.rest()[..len].to_string()));
        self.pos += len;
        self.indexes(sel)
    }

    fn indexes(&mut self, sel: &mut Selector) -> Result<(), String> {
        while self.rest().starts_with('[') {
            let end = self.rest().find(']').ok_or_else(|| format!("`{}`: `[` without `]`", self.s))?;
            let inside = &self.rest()[1..end];
            let i: usize = inside.parse().map_err(|_| format!("`{}`: only `[n]` with a whole number is supported, found `[{inside}]`", self.s))?;
            sel.steps.push(Step::Index(i));
            self.pos += end + 1;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn string_stop_finds_the_first_quote_backslash_or_control() {
        let text: Vec<u8> = (0..400u32).map(|i| [b'a', 0xC3, 0xA9, b'"', b'\\', 0x1F, 0x20, 0x7F, 0x80, 0xFF, b'x'][(i * 7 % 11) as usize]).collect();
        for from in 0..40 {
            for end in [text.len(), from + 1, from + 8, from + 9, from + 23] {
                let t = &text[..end.min(text.len())];
                let want = (from..t.len()).find(|&i| matches!(t[i], b'"' | b'\\' | 0..=0x1F)).unwrap_or(t.len().max(from));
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
            let want = format!("{:02}/{:02}/{:04} {:02}:{:02}:{:02}", c.month, c.day, c.year, c.hour, c.minute, c.second);
            let mut got = String::new();
            push_newtonsoft_date(t, &mut got);
            assert_eq!(got, want, "{t}");
            t += 3_333_333;
        }
    }
    use crate::date::{FixedZone, Timestamp, UTC};

    fn doc(text: &str) -> Json<'_> {
        parse(text, &Clock { now: Timestamp(0), zone: &UTC }).unwrap()
    }

    fn pick(json: &Json, sel: &str) -> Option<String> {
        Selector::new(sel).unwrap().select(Scope { node: json, parent: None }).map(Json::text)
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
        let j = doc(r#"{"i": 1234567890123, "z": -0, "f": 1.0, "g": 0.5, "e": 1e20, "s": 1e-7, "t": true, "n": null, "big": 123456789012345678901234567890}"#);
        assert_eq!(pick(&j, "i").as_deref(), Some("1234567890123"));
        assert_eq!(pick(&j, "z").as_deref(), Some("0"));
        assert_eq!(pick(&j, "f").as_deref(), Some("1"));
        assert_eq!(pick(&j, "g").as_deref(), Some("0.5"));
        assert_eq!(pick(&j, "e").as_deref(), Some("1E+20"));
        assert_eq!(pick(&j, "s").as_deref(), Some("1E-07"));
        assert_eq!(pick(&j, "t").as_deref(), Some("True"));
        assert_eq!(pick(&j, "n").as_deref(), Some(""));
        assert_eq!(pick(&j, "big").as_deref(), Some("123456789012345678901234567890"));
        assert_eq!(dotnet_double(123456789012345.0), "123456789012345");
        for v in [1.0, -1.0, 2.0, 0.5, -0.0, 0.0, 9.0, 10.0, 100.0, 123_456_789.0, 1e14, 999_999_999_999_999.0, -999_999_999_999_999.0, 1e15, 1e16, 3.0e-7, 1.5, 42.0, f64::INFINITY, f64::NAN] {
            let mut pushed = String::new();
            push_dotnet_double(v, &mut pushed);
            assert_eq!(pushed, dotnet_double(v), "{v}");
        }
        assert_eq!(dotnet_double(1e15), "1E+15");
        assert_eq!(dotnet_double(0.0001), "0.0001");
        assert_eq!(dotnet_double(1.2345678901234568e17), "1.2345678901234568E+17");
        let arr = doc(r#"{"g": ["Action", "Drama"], "o": {"k": [1, {}]}}"#);
        assert_eq!(pick(&arr, "g").unwrap(), "[\n  \"Action\",\n  \"Drama\"\n]");
        assert_eq!(pick(&arr, "o").unwrap(), "{\n  \"k\": [\n    1,\n    {}\n  ]\n}");
    }

    #[test]
    fn iso_dates_become_dotnet_text() {
        let j = doc(r#"{"utc": "2021-10-18T00:34:50.000000Z", "plain": "2021-10-18T00:34:50", "off": "2021-10-18T02:34:50+02:00", "short": "2021-10-18", "space": "2021-10-18 00:34:50", "bad": "2021-13-18T00:34:50"}"#);
        assert_eq!(pick(&j, "utc").as_deref(), Some("10/18/2021 00:34:50"));
        assert_eq!(pick(&j, "plain").as_deref(), Some("10/18/2021 00:34:50"));
        assert_eq!(pick(&j, "off").as_deref(), Some("10/18/2021 00:34:50"));
        assert_eq!(pick(&j, "short").as_deref(), Some("2021-10-18"));
        assert_eq!(pick(&j, "space").as_deref(), Some("2021-10-18 00:34:50"));
        assert_eq!(pick(&j, "bad").as_deref(), Some("2021-13-18T00:34:50"));
        // An offset is converted to the local zone; `Z` and no zone are not.
        let cet = FixedZone(3600);
        let j = parse(r#"["2021-10-18T02:34:50+02:00", "2021-10-18T00:34:50Z"]"#, &Clock { now: Timestamp(0), zone: &cet }).unwrap();
        assert_eq!(pick(&j, "$[0]").as_deref(), Some("10/18/2021 01:34:50"));
        assert_eq!(pick(&j, "$[1]").as_deref(), Some("10/18/2021 00:34:50"));
        // Re-serialised dates keep their original text.
        assert_eq!(doc(r#"["2021-10-18T00:34:50Z"]"#).text(), "[\n  \"2021-10-18T00:34:50Z\"\n]");
    }

    #[test]
    fn paths_and_pseudo_classes() {
        let j = doc(r#"{"data": [
            {"id": 1, "name": "Show DTS 1080p", "promo": {"down": 1}, "files": [{"name": "a.mkv"}], "attributes": {"size": 5}},
            {"id": 2, "name": "Show AAC 720p", "promo": {"down": 0.5}, "uploader": "bob"},
            {"id": 3, "name": "xyz", "promo": {"down": 0}}
        ], "total": 3}"#);
        let rows = |sel: &str| -> Vec<String> {
            Selector::new(sel).unwrap().select_rows(Scope { node: &j, parent: None }).iter().map(|r| r.get("id").unwrap().text()).collect()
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
    fn parent_prefix_reads_the_outer_row() {
        let j = doc(r#"{"title": "Movie", "torrents": [{"q": "720p"}, {"q": "1080p"}]}"#);
        let inner = &j.get("torrents").unwrap();
        let Json::Array(items) = inner else { panic!() };
        let scope = Scope { node: &items[1], parent: Some(&j) };
        assert_eq!(Selector::new("..title").unwrap().select(scope).map(Json::text).as_deref(), Some("Movie"));
        assert_eq!(Selector::new("q").unwrap().select(scope).map(Json::text).as_deref(), Some("1080p"));
        assert_eq!(Selector::new("..title").unwrap().select(Scope { node: &j, parent: None }), None);
    }

    #[test]
    fn unsupported_selectors_are_errors() {
        for bad in ["a[*]", "a..b", "a[-1]", "$..a", "a:first", "a:has(b", "a:contains(x", "['a']", "a.", "a[0"] {
            assert!(Selector::new(bad).is_err(), "{bad}");
        }
    }
}
