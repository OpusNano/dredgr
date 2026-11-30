//! The HTML tokenizer of the WHATWG HTML standard ("13.2.5 Tokenization"), written for speed
//! (D-050). It works on bytes: every character the state machine looks at is ASCII, and the
//! input is valid UTF-8, so slices cut at those characters stay valid UTF-8.
//!
//! Input preprocessing (CR LF and lone CR to LF) is done by the caller ([`preprocess`]). Text is
//! handed to the sink as slices of the input wherever it is not changed, so a run of text costs
//! one scan and no copy. Parse errors are not reported: nothing in dredgr uses them.

use super::entities;
pub use super::Span;

/// Tokenizer states a tree builder (or a test) can switch to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Data,
    Rcdata,
    Rawtext,
    ScriptData,
    Plaintext,
    CdataSection,
}

/// A start or end tag token. Its name is borrowed from the input when it is there as it is (no
/// upper case, read by the fast path), else built in a buffer reused from tag to tag. Its attributes are not
/// held here: the tokenizer writes them straight into storage the sink lends it ([`Sink::attrs`];
/// a tree builder's document arena), so they are written once (D-080). When the sink sees the
/// tag, they are the last [`Tag::attr_count`] entries of the sink's spans, from
/// [`Tag::first_attr`] on; an end tag's are removed before the sink sees it.
#[derive(Clone, Debug, Default)]
pub struct Tag<'a> {
    /// The name as it is in the input (lower case already), when the fast path read it.
    input_name: Option<&'a str>,
    /// The name built by the state machine, used when `input_name` is `None`.
    buf: String,
    pub self_closing: bool,
    /// Index of the tag's first attribute in the sink's spans.
    first: u32,
    /// Number of attributes, set when the tag is emitted.
    count: u32,
}

impl Tag<'_> {
    /// The tag name, in lower case.
    #[inline]
    pub fn name(&self) -> &str {
        self.input_name.unwrap_or(&self.buf)
    }

    /// Index of the first attribute in the sink's spans.
    pub fn first_attr(&self) -> u32 {
        self.first
    }

    pub fn attr_count(&self) -> usize {
        self.count as usize
    }

    /// The attributes, in source order, duplicates removed, read from the sink's storage.
    pub fn attrs<'s>(&self, text: &'s str, spans: &'s [[Span; 2]]) -> impl Iterator<Item = (&'s str, &'s str)> + 's {
        spans[self.first as usize..(self.first + self.count) as usize].iter().map(|&[n, v]| (&text[n.range()], &text[v.range()]))
    }

    fn clear(&mut self) {
        self.input_name = None;
        self.buf.clear();
        self.self_closing = false;
        self.count = 0;
    }
}

/// Where the tokenizer writes attribute names and values, lent by the sink: text, and per
/// attribute the spans of its name and value in that text. The tokenizer only appends, and
/// takes back only what it wrote for the tag it is reading.
pub struct Attrs<'s> {
    pub text: &'s mut String,
    pub spans: &'s mut Vec<[Span; 2]>,
}

impl Attrs<'_> {
    #[inline]
    fn new_attr(&mut self) {
        let at = Span { start: self.text.len() as u32, len: 0 };
        self.spans.push([at, at]);
    }

    #[inline]
    fn last(&mut self) -> &mut [Span; 2] {
        self.spans.last_mut().expect("an attribute is being built")
    }

    #[inline]
    fn push_name(&mut self, s: &str) {
        self.text.push_str(s);
        self.last()[0].len += s.len() as u32;
    }

    /// [`Attrs::push_name`] with ASCII upper case lowered, when `upper` says there is some.
    #[inline]
    fn push_name_lower(&mut self, s: &str, upper: bool) {
        push_lower(self.text, s, upper);
        self.last()[0].len += s.len() as u32;
    }

    /// The name and the first run of the value of the attribute being built (no value yet),
    /// with what separates them in the input (`="` and any whitespace), in one copy: `s` holds
    /// the name in its first `name_len` bytes and the value from `value_at` on. The bytes
    /// between belong to no span.
    #[inline]
    fn push_name_and_value(&mut self, s: &str, name_len: usize, value_at: usize) {
        let at = self.text.len() as u32;
        self.text.push_str(s);
        *self.last() = [Span { start: at, len: name_len as u32 }, Span { start: at + value_at as u32, len: (s.len() - value_at) as u32 }];
    }

    #[inline]
    fn push_value(&mut self, s: &str) {
        let at = self.text.len() as u32;
        let value = &mut self.last()[1];
        if value.len == 0 {
            value.start = at;
        }
        value.len += s.len() as u32;
        self.text.push_str(s);
    }

    /// A bit for the last attribute's name, from its length and first byte: two names with
    /// different bits differ, so a name whose bit no earlier name of the tag set is no
    /// duplicate and is not compared ([`Tokenizer::finish_attr_name`]).
    #[inline]
    fn last_name_bit(&self) -> u64 {
        let [name, _] = *self.spans.last().expect("an attribute is being built");
        let first = self.text.as_bytes().get(name.start as usize).copied().unwrap_or(0);
        1 << (u32::from(first).wrapping_add(name.len.wrapping_mul(7)) & 63)
    }

    /// Whether the last attribute's name repeats an earlier one of the tag whose attributes
    /// start at `first`.
    fn last_is_duplicate(&self, first: u32) -> bool {
        let Some((&[name, _], rest)) = self.spans[first as usize..].split_last() else { return false };
        let text = self.text.as_bytes();
        let want = &text[name.range()];
        rest.iter().any(|&[n, _]| n.len == name.len && eq_short(&text[n.range()], want))
    }

    fn drop_last(&mut self) {
        if let Some([name, _]) = self.spans.pop() {
            self.text.truncate(name.start as usize);
        }
    }

    /// Remove the attributes from `first` on (those of a tag being read, nothing after them).
    fn truncate(&mut self, first: u32) {
        if let Some(&[name, _]) = self.spans.get(first as usize) {
            self.text.truncate(name.start as usize);
            self.spans.truncate(first as usize);
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Doctype {
    pub name: Option<String>,
    pub public_id: Option<String>,
    pub system_id: Option<String>,
    pub force_quirks: bool,
}

/// Where tokens go.
pub trait Sink {
    /// A start tag. The answer switches the tokenizer to another state (for `title`, `script`,
    /// `textarea` and the like).
    fn start_tag(&mut self, tag: &mut Tag<'_>) -> Option<State>;
    fn end_tag(&mut self, tag: &mut Tag<'_>);
    /// Characters. `U+0000` arrives as is from the data state (the tree builder decides).
    fn text(&mut self, text: &str);
    fn comment(&mut self, text: &str);
    fn doctype(&mut self, doctype: Doctype);
    fn eof(&mut self);
    /// Whether the adjusted current node is an element outside the HTML namespace, where
    /// `<![CDATA[` opens a CDATA section.
    fn cdata_allowed(&self) -> bool;
    /// Where the tokenizer writes attributes (see [`Tag`]). Nothing else may write there
    /// between a tag's start and the sink's answer to it, which holds as long as the sink only
    /// writes there from its own callbacks.
    fn attrs(&mut self) -> Attrs<'_>;
}

/// Replace CR LF and lone CR by LF, as the input stream preprocessing requires. Borrows when
/// there is no CR.
pub fn preprocess(text: &str) -> std::borrow::Cow<'_, str> {
    // `memchr` checks a page several times faster than the standard library's search.
    if memchr::memchr(b'\r', text.as_bytes()).is_none() {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('\r') {
        out.push_str(&rest[..i]);
        out.push('\n');
        rest = &rest[i + 1..];
        if let Some(r) = rest.strip_prefix('\n') {
            rest = r;
        }
    }
    out.push_str(rest);
    std::borrow::Cow::Owned(out)
}

const REPLACEMENT: &str = "\u{FFFD}";



/// Append a name with ASCII upper case lowered; `upper` says whether it has any (from
/// [`scan_name`]).
#[inline]
fn push_lower(out: &mut String, s: &str, upper: bool) {
    if upper {
        out.extend(s.chars().map(|c| c.to_ascii_lowercase()));
    } else {
        out.push_str(s);
    }
}

/// [`scan`] for a name, also telling whether the run holds ASCII upper case, in the same pass.
#[inline]
fn scan_name(bytes: &[u8], from: usize, stops: impl Fn(u8) -> bool) -> (usize, bool) {
    let mut i = from;
    let mut upper = false;
    while i < bytes.len() {
        let b = bytes[i];
        if stops(b) {
            break;
        }
        upper |= b.is_ascii_uppercase();
        i += 1;
    }
    (i, upper)
}

#[inline]
fn is_ws(b: u8) -> bool {
    matches!(b, b'\t' | b'\n' | b'\x0C' | b' ')
}

/// Internal states: the public ones plus everything between.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum S {
    Data,
    Rcdata,
    Rawtext,
    ScriptData,
    Plaintext,
    TagOpen,
    EndTagOpen,
    TagName,
    RcdataLt,
    RcdataEndTagOpen,
    RcdataEndTagName,
    RawtextLt,
    RawtextEndTagOpen,
    RawtextEndTagName,
    ScriptLt,
    ScriptEndTagOpen,
    ScriptEndTagName,
    ScriptEscapeStart,
    ScriptEscapeStartDash,
    ScriptEscaped,
    ScriptEscapedDash,
    ScriptEscapedDashDash,
    ScriptEscapedLt,
    ScriptEscapedEndTagOpen,
    ScriptEscapedEndTagName,
    ScriptDoubleEscapeStart,
    ScriptDoubleEscaped,
    ScriptDoubleEscapedDash,
    ScriptDoubleEscapedDashDash,
    ScriptDoubleEscapedLt,
    ScriptDoubleEscapeEnd,
    BeforeAttrName,
    AttrName,
    AfterAttrName,
    BeforeAttrValue,
    AttrValueDouble,
    AttrValueSingle,
    AttrValueUnquoted,
    AfterAttrValueQuoted,
    SelfClosingStartTag,
    BogusComment,
    MarkupDeclarationOpen,
    CommentStart,
    CommentStartDash,
    Comment,
    CommentLt,
    CommentLtBang,
    CommentLtBangDash,
    CommentLtBangDashDash,
    CommentEndDash,
    CommentEnd,
    CommentEndBang,
    Doctype,
    BeforeDoctypeName,
    DoctypeName,
    AfterDoctypeName,
    AfterDoctypePublicKeyword,
    BeforeDoctypePublicId,
    DoctypePublicIdDouble,
    DoctypePublicIdSingle,
    AfterDoctypePublicId,
    BetweenDoctypePublicAndSystemIds,
    AfterDoctypeSystemKeyword,
    BeforeDoctypeSystemId,
    DoctypeSystemIdDouble,
    DoctypeSystemIdSingle,
    AfterDoctypeSystemId,
    BogusDoctype,
    CdataSection,
    CdataSectionBracket,
    CdataSectionEnd,
}

impl From<State> for S {
    fn from(s: State) -> S {
        match s {
            State::Data => S::Data,
            State::Rcdata => S::Rcdata,
            State::Rawtext => S::Rawtext,
            State::ScriptData => S::ScriptData,
            State::Plaintext => S::Plaintext,
            State::CdataSection => S::CdataSection,
        }
    }
}

pub struct Tokenizer<'a> {
    input: &'a str,
    pos: usize,
    state: S,
    tag: Tag<'a>,
    is_end: bool,
    /// The attribute being built is a duplicate and is dropped when it ends.
    attr_dup: bool,
    /// The bits ([`Attrs::last_name_bit`]) of the names of the tag's attributes so far.
    attr_bits: u64,
    last_start_tag: String,
    /// The temporary buffer of the spec (end tag names in RCDATA, RAWTEXT and script data, and
    /// double-escape detection).
    temp: String,
    comment: String,
    doctype: Doctype,
}

/// The first position at or after `from` holding `a`, `b` or `c` (or the length), eight bytes
/// at a time: the runs this looks through (attribute values, text between tags) are mostly 10
/// to 30 bytes, too short for `memchr`'s vector code to pay off and long enough for a byte loop
/// to cost.
#[inline]
fn find3(bytes: &[u8], from: usize, a: u8, b: u8, c: u8) -> usize {
    const LO: u64 = 0x0101_0101_0101_0101;
    const HI: u64 = 0x8080_8080_8080_8080;
    // Bytes equal to the target become zero; a zero byte's high bit survives the subtraction
    // trick, and the lowest one marks the first match exactly.
    let zero = |v: u64| v.wrapping_sub(LO) & !v & HI;
    let (ma, mb, mc) = (LO * a as u64, LO * b as u64, LO * c as u64);
    let mut i = from;
    while i + 8 <= bytes.len() {
        let v = u64::from_le_bytes(bytes[i..i + 8].try_into().expect("eight bytes"));
        let hit = zero(v ^ ma) | zero(v ^ mb) | zero(v ^ mc);
        if hit != 0 {
            return i + (hit.trailing_zeros() / 8) as usize;
        }
        i += 8;
    }
    scan(bytes, i, |x| x == a || x == b || x == c)
}

/// Which characters end a run of plain text in each text state.
#[inline]
fn scan(bytes: &[u8], from: usize, stops: impl Fn(u8) -> bool) -> usize {
    let mut i = from;
    while i < bytes.len() && !stops(bytes[i]) {
        i += 1;
    }
    i
}

impl<'a> Tokenizer<'a> {
    /// A tokenizer over preprocessed input (see [`preprocess`]).
    pub fn new(input: &'a str) -> Tokenizer<'a> {
        Tokenizer {
            input,
            pos: 0,
            state: S::Data,
            tag: Tag::default(),
            is_end: false,
            attr_dup: false,
            attr_bits: 0,
            last_start_tag: String::new(),
            temp: String::new(),
            comment: String::new(),
            doctype: Doctype::default(),
        }
    }

    /// Start in another state, as the tokenizer tests do.
    pub fn set_state(&mut self, state: State, last_start_tag: Option<&str>) {
        self.state = state.into();
        if let Some(t) = last_start_tag {
            self.last_start_tag = t.to_string();
        }
    }

    #[inline]
    fn peek(&self) -> Option<u8> {
        self.input.as_bytes().get(self.pos).copied()
    }

    /// The (possibly multi-byte) character at the current position, consumed.
    #[inline]
    fn take_char(&mut self) -> &'a str {
        let s = &self.input[self.pos..];
        let len = s.chars().next().map_or(0, char::len_utf8);
        self.pos += len;
        &s[..len]
    }

    fn emit_tag<K: Sink>(&mut self, sink: &mut K) {
        self.state = S::Data;
        if self.is_end {
            // An end tag's attributes are read and dropped.
            sink.attrs().truncate(self.tag.first);
            sink.end_tag(&mut self.tag);
        } else {
            self.tag.count = sink.attrs().spans.len() as u32 - self.tag.first;
            if let Some(next) = sink.start_tag(&mut self.tag) {
                self.state = next.into();
                if next != State::Data {
                    self.last_start_tag.clear();
                    self.last_start_tag.push_str(self.tag.name());
                }
            }
        }
        self.tag.clear();
    }

    fn new_tag<K: Sink>(&mut self, sink: &mut K, end: bool) {
        self.is_end = end;
        self.attr_bits = 0;
        self.tag.clear();
        self.tag.first = sink.attrs().spans.len() as u32;
    }

    fn new_attr<K: Sink>(&mut self, sink: &mut K) {
        sink.attrs().new_attr();
        self.attr_dup = false;
    }

    /// Called when an attribute's name is complete: a later attribute with the same name is
    /// dropped.
    fn finish_attr_name<K: Sink>(&mut self, sink: &mut K) {
        // Every attribute name of a tag ends here, so the bits cover all the earlier ones.
        let attrs = sink.attrs();
        let bit = attrs.last_name_bit();
        self.attr_dup = self.attr_bits & bit != 0 && attrs.last_is_duplicate(self.tag.first);
        self.attr_bits |= bit;
    }

    fn finish_attr<K: Sink>(&mut self, sink: &mut K) {
        if self.attr_dup {
            sink.attrs().drop_last();
            self.attr_dup = false;
        }
    }

    fn appropriate_end_tag(&self) -> bool {
        !self.last_start_tag.is_empty() && self.tag.name() == self.last_start_tag
    }

    /// The `</` plus temporary buffer of a failed end tag in a text state, as text.
    fn emit_lt_slash_temp<K: Sink>(&mut self, sink: &mut K) {
        sink.text("</");
        sink.text(&self.temp);
    }

    /// The character reference state, entered after `&`. Returns what to append: `None` means
    /// nothing was recognised and only `&` was consumed (append `&` and carry on).
    fn char_ref(&mut self, in_attr: bool) -> Option<Decoded> {
        let bytes = self.input.as_bytes();
        match self.peek() {
            Some(b) if b.is_ascii_alphanumeric() => self.named_ref(in_attr),
            Some(b'#') => {
                let start = self.pos;
                self.pos += 1;
                let hex = matches!(self.peek(), Some(b'x' | b'X'));
                if hex {
                    self.pos += 1;
                }
                let digits_start = self.pos;
                let radix = if hex { 16 } else { 10 };
                let mut value: u32 = 0;
                while let Some(d) = bytes.get(self.pos).and_then(|&b| (b as char).to_digit(radix)) {
                    value = value.saturating_mul(radix).saturating_add(d);
                    self.pos += 1;
                }
                if self.pos == digits_start {
                    // No digits: nothing is consumed but the `&`.
                    self.pos = start;
                    return None;
                }
                if self.peek() == Some(b';') {
                    self.pos += 1;
                }
                Some(Decoded::Char(numeric_value(value)))
            }
            _ => None,
        }
    }

    fn named_ref(&mut self, in_attr: bool) -> Option<Decoded> {
        let bytes = self.input.as_bytes();
        let start = self.pos;
        // Candidates: the longest run of alphanumerics (and one `;`) the table could hold.
        let mut end = start;
        while end < bytes.len() && end - start < entities::LONGEST && bytes[end].is_ascii_alphanumeric() {
            end += 1;
        }
        if end < bytes.len() && bytes[end] == b';' && end - start < entities::LONGEST {
            end += 1;
        }
        let mut len = end - start;
        while len > 0 {
            if let Some(value) = lookup(&self.input[start..start + len]) {
                let last_semi = bytes[start + len - 1] == b';';
                let next = bytes.get(start + len).copied();
                if in_attr && !last_semi && next.is_some_and(|n| n == b'=' || n.is_ascii_alphanumeric()) {
                    // Historical reasons: left as written.
                    return None;
                }
                self.pos = start + len;
                return Some(value);
            }
            len -= 1;
        }
        None
    }

    /// A start or end tag of the usual shape, read in one pass from just after its `<` and
    /// emitted: names, attributes with quoted, unquoted or no values, character references in
    /// values, missing whitespace between attributes, `/>`. It reads them as the states from
    /// "tag open" to "after attribute value (quoted)" would, without going through the state
    /// machine for every attribute. Anything else (the end of the input, U+0000, an attribute
    /// name starting with `=`, an end tag with attributes) returns false with nothing consumed
    /// or emitted, and the state machine reads the tag instead.
    fn fast_tag<K: Sink>(&mut self, sink: &mut K) -> bool {
        let input = self.input;
        let bytes = input.as_bytes();
        let len = bytes.len();
        let start = self.pos;
        let mut p = start;
        let end = bytes.get(p) == Some(&b'/');
        if end {
            p += 1;
        }
        if !bytes.get(p).is_some_and(u8::is_ascii_alphabetic) {
            return false;
        }
        self.new_tag(sink, end);
        let (name_end, upper) = scan_name(bytes, p, |b| is_ws(b) || matches!(b, b'/' | b'>' | 0));
        if name_end == len || bytes[name_end] == 0 {
            return self.fast_tag_bail(sink, start);
        }
        if upper {
            push_lower(&mut self.tag.buf, &input[p..name_end], true);
        } else {
            self.tag.input_name = Some(&input[p..name_end]);
        }
        p = name_end;
        loop {
            // "Before attribute name", or "after attribute name" when the last attribute had
            // no value (its `=` was looked for already).
            p = scan(bytes, p, |b| !is_ws(b));
            match bytes.get(p) {
                None | Some(b'=') => return self.fast_tag_bail(sink, start),
                Some(b'>') => {
                    p += 1;
                    break;
                }
                Some(b'/') => {
                    // "Self-closing start tag": `/>` closes, anything else is read again
                    // as the start of an attribute name.
                    match bytes.get(p + 1) {
                        Some(b'>') => {
                            self.tag.self_closing = true;
                            p += 2;
                            break;
                        }
                        None => return self.fast_tag_bail(sink, start),
                        Some(_) => {
                            p += 1;
                            continue;
                        }
                    }
                }
                Some(_) if end => return self.fast_tag_bail(sink, start),
                Some(_) => {}
            }
            // "Attribute name".
            let (name_end, upper) = scan_name(bytes, p, |b| is_ws(b) || matches!(b, b'/' | b'>' | b'=' | 0));
            if name_end == len || bytes[name_end] == 0 {
                return self.fast_tag_bail(sink, start);
            }
            self.new_attr(sink);
            let name_start = p;
            p = scan(bytes, name_end, |b| !is_ws(b));
            if bytes.get(p) != Some(&b'=') {
                sink.attrs().push_name_lower(&input[name_start..name_end], upper);
                self.finish_attr_name(sink);
                // No value: what follows is `/`, `>`, the next name, or the end of the input
                // (read at the top of the loop).
                if p < len {
                    self.finish_attr(sink);
                }
                continue;
            }
            // "Before attribute value".
            p = scan(bytes, p + 1, |b| !is_ws(b));
            match bytes.get(p) {
                None => return self.fast_tag_bail(sink, start),
                Some(b'>') => {
                    // A missing value: the tag ends here.
                    sink.attrs().push_name_lower(&input[name_start..name_end], upper);
                    self.finish_attr_name(sink);
                    self.finish_attr(sink);
                    p += 1;
                    break;
                }
                Some(&q @ (b'"' | b'\'')) => {
                    p += 1;
                    let mut i = find3(bytes, p, q, b'&', 0);
                    if upper {
                        sink.attrs().push_name_lower(&input[name_start..name_end], true);
                        sink.attrs().push_value(&input[p..i]);
                    } else {
                        // The name, what separates it from the value and the value's first run
                        // in one copy (D-414).
                        sink.attrs().push_name_and_value(&input[name_start..i], name_end - name_start, p - name_start);
                    }
                    self.finish_attr_name(sink);
                    loop {
                        match bytes.get(i) {
                            None | Some(0) => return self.fast_tag_bail(sink, start),
                            Some(b'&') => {
                                self.pos = i + 1;
                                match self.char_ref(true) {
                                    Some(d) => sink.attrs().push_value(d.as_str(&mut [0; 4])),
                                    None => sink.attrs().push_value("&"),
                                }
                                p = self.pos;
                                i = find3(bytes, p, q, b'&', 0);
                                sink.attrs().push_value(&input[p..i]);
                            }
                            Some(_) => {
                                p = i + 1;
                                break;
                            }
                        }
                    }
                    self.finish_attr(sink);
                    // "After attribute value (quoted)": whitespace, `/` and `>` are read at the
                    // top of the loop, and anything else starts the next name there too.
                    if p == len {
                        return self.fast_tag_bail(sink, start);
                    }
                }
                Some(_) => {
                    sink.attrs().push_name_lower(&input[name_start..name_end], upper);
                    self.finish_attr_name(sink);
                    loop {
                        // "Attribute value (unquoted)".
                        let i = scan(bytes, p, |b| is_ws(b) || matches!(b, b'&' | b'>' | 0));
                        sink.attrs().push_value(&input[p..i]);
                        match bytes.get(i) {
                            None | Some(0) => return self.fast_tag_bail(sink, start),
                            Some(b'&') => {
                                self.pos = i + 1;
                                match self.char_ref(true) {
                                    Some(d) => sink.attrs().push_value(d.as_str(&mut [0; 4])),
                                    None => sink.attrs().push_value("&"),
                                }
                                p = self.pos;
                            }
                            Some(_) => {
                                // Whitespace or `>`, read at the top of the loop.
                                self.finish_attr(sink);
                                p = i;
                                break;
                            }
                        }
                    }
                }
            }
        }
        self.pos = p;
        self.emit_tag(sink);
        true
    }

    /// Undo a fast read of a tag: back to just after its `<`.
    #[cold]
    fn fast_tag_bail<K: Sink>(&mut self, sink: &mut K, start: usize) -> bool {
        sink.attrs().truncate(self.tag.first);
        self.tag.clear();
        self.attr_dup = false;
        self.pos = start;
        false
    }

    /// Run to the end of the input.
    pub fn run<K: Sink>(&mut self, sink: &mut K) {
        let input = self.input;
        let bytes = input.as_bytes();
        loop {
            match self.state {
                S::Data => {
                    let i = find3(bytes, self.pos, b'<', b'&', 0);
                    if i > self.pos {
                        sink.text(&input[self.pos..i]);
                    }
                    self.pos = i;
                    match bytes.get(i) {
                        None => break,
                        Some(b'<') => {
                            self.pos += 1;
                            if !self.fast_tag(sink) {
                                self.state = S::TagOpen;
                            }
                        }
                        Some(b'&') => {
                            self.pos += 1;
                            match self.char_ref(false) {
                                Some(d) => sink.text(d.as_str(&mut [0; 4])),
                                None => sink.text("&"),
                            }
                        }
                        Some(_) => {
                            self.pos += 1;
                            sink.text("\0");
                        }
                    }
                }
                S::Rcdata | S::Rawtext | S::ScriptData | S::Plaintext => {
                    let st = self.state;
                    let rc = st == S::Rcdata;
                    let plain = st == S::Plaintext;
                    let i = scan(bytes, self.pos, |b| b == 0 || (!plain && b == b'<') || (rc && b == b'&'));
                    if i > self.pos {
                        sink.text(&input[self.pos..i]);
                    }
                    self.pos = i;
                    match bytes.get(i) {
                        None => break,
                        Some(0) => {
                            self.pos += 1;
                            sink.text(REPLACEMENT);
                        }
                        Some(b'&') => {
                            self.pos += 1;
                            match self.char_ref(false) {
                                Some(d) => sink.text(d.as_str(&mut [0; 4])),
                                None => sink.text("&"),
                            }
                        }
                        Some(_) => {
                            self.pos += 1;
                            self.state = match st {
                                S::Rcdata => S::RcdataLt,
                                S::Rawtext => S::RawtextLt,
                                _ => S::ScriptLt,
                            };
                        }
                    }
                }
                S::TagOpen => match self.peek() {
                    Some(b'!') => {
                        self.pos += 1;
                        self.state = S::MarkupDeclarationOpen;
                    }
                    Some(b'/') => {
                        self.pos += 1;
                        self.state = S::EndTagOpen;
                    }
                    Some(b) if b.is_ascii_alphabetic() => {
                        self.new_tag(sink, false);
                        self.state = S::TagName;
                    }
                    Some(b'?') => {
                        self.comment.clear();
                        self.state = S::BogusComment;
                    }
                    None => {
                        sink.text("<");
                        break;
                    }
                    Some(_) => {
                        sink.text("<");
                        self.state = S::Data;
                    }
                },
                S::EndTagOpen => match self.peek() {
                    Some(b) if b.is_ascii_alphabetic() => {
                        self.new_tag(sink, true);
                        self.state = S::TagName;
                    }
                    Some(b'>') => {
                        self.pos += 1;
                        self.state = S::Data;
                    }
                    None => {
                        sink.text("</");
                        break;
                    }
                    Some(_) => {
                        self.comment.clear();
                        self.state = S::BogusComment;
                    }
                },
                S::TagName => {
                    // Fast path: a run of ordinary name characters.
                    let i = scan(bytes, self.pos, |b| is_ws(b) || matches!(b, b'/' | b'>' | 0) || b.is_ascii_uppercase());
                    self.tag.buf.push_str(&input[self.pos..i]);
                    self.pos = i;
                    match self.peek() {
                        None => break,
                        Some(b) if is_ws(b) => {
                            self.pos += 1;
                            self.state = S::BeforeAttrName;
                        }
                        Some(b'/') => {
                            self.pos += 1;
                            self.state = S::SelfClosingStartTag;
                        }
                        Some(b'>') => {
                            self.pos += 1;
                            self.emit_tag(sink);
                        }
                        Some(0) => {
                            self.pos += 1;
                            self.tag.buf.push_str(REPLACEMENT);
                        }
                        Some(b) => {
                            self.pos += 1;
                            self.tag.buf.push(b.to_ascii_lowercase() as char);
                        }
                    }
                }
                S::RcdataLt | S::RawtextLt => {
                    if self.peek() == Some(b'/') {
                        self.pos += 1;
                        self.temp.clear();
                        self.state = if self.state == S::RcdataLt { S::RcdataEndTagOpen } else { S::RawtextEndTagOpen };
                    } else {
                        sink.text("<");
                        self.state = if self.state == S::RcdataLt { S::Rcdata } else { S::Rawtext };
                    }
                }
                S::RcdataEndTagOpen | S::RawtextEndTagOpen | S::ScriptEndTagOpen | S::ScriptEscapedEndTagOpen => {
                    let (name_state, back) = match self.state {
                        S::RcdataEndTagOpen => (S::RcdataEndTagName, S::Rcdata),
                        S::RawtextEndTagOpen => (S::RawtextEndTagName, S::Rawtext),
                        S::ScriptEndTagOpen => (S::ScriptEndTagName, S::ScriptData),
                        _ => (S::ScriptEscapedEndTagName, S::ScriptEscaped),
                    };
                    if self.peek().is_some_and(|b| b.is_ascii_alphabetic()) {
                        self.new_tag(sink, true);
                        self.state = name_state;
                    } else {
                        sink.text("</");
                        self.state = back;
                    }
                }
                S::RcdataEndTagName | S::RawtextEndTagName | S::ScriptEndTagName | S::ScriptEscapedEndTagName => {
                    let back = match self.state {
                        S::RcdataEndTagName => S::Rcdata,
                        S::RawtextEndTagName => S::Rawtext,
                        S::ScriptEndTagName => S::ScriptData,
                        _ => S::ScriptEscaped,
                    };
                    match self.peek() {
                        Some(b) if is_ws(b) && self.appropriate_end_tag() => {
                            self.pos += 1;
                            self.state = S::BeforeAttrName;
                        }
                        Some(b'/') if self.appropriate_end_tag() => {
                            self.pos += 1;
                            self.state = S::SelfClosingStartTag;
                        }
                        Some(b'>') if self.appropriate_end_tag() => {
                            self.pos += 1;
                            self.emit_tag(sink);
                        }
                        Some(b) if b.is_ascii_alphabetic() => {
                            self.pos += 1;
                            self.tag.buf.push(b.to_ascii_lowercase() as char);
                            self.temp.push(b as char);
                        }
                        _ => {
                            self.emit_lt_slash_temp(sink);
                            self.state = back;
                        }
                    }
                }
                S::ScriptLt => match self.peek() {
                    Some(b'/') => {
                        self.pos += 1;
                        self.temp.clear();
                        self.state = S::ScriptEndTagOpen;
                    }
                    Some(b'!') => {
                        self.pos += 1;
                        sink.text("<!");
                        self.state = S::ScriptEscapeStart;
                    }
                    _ => {
                        sink.text("<");
                        self.state = S::ScriptData;
                    }
                },
                S::ScriptEscapeStart | S::ScriptEscapeStartDash => {
                    if self.peek() == Some(b'-') {
                        self.pos += 1;
                        sink.text("-");
                        self.state = if self.state == S::ScriptEscapeStart { S::ScriptEscapeStartDash } else { S::ScriptEscapedDashDash };
                    } else {
                        self.state = S::ScriptData;
                    }
                }
                S::ScriptEscaped => {
                    let i = scan(bytes, self.pos, |b| matches!(b, b'-' | b'<' | 0));
                    if i > self.pos {
                        sink.text(&input[self.pos..i]);
                    }
                    self.pos = i;
                    match self.peek() {
                        None => break,
                        Some(b'-') => {
                            self.pos += 1;
                            sink.text("-");
                            self.state = S::ScriptEscapedDash;
                        }
                        Some(b'<') => {
                            self.pos += 1;
                            self.state = S::ScriptEscapedLt;
                        }
                        Some(_) => {
                            self.pos += 1;
                            sink.text(REPLACEMENT);
                        }
                    }
                }
                S::ScriptEscapedDash | S::ScriptEscapedDashDash => {
                    let dashdash = self.state == S::ScriptEscapedDashDash;
                    match self.peek() {
                        None => break,
                        Some(b'-') => {
                            self.pos += 1;
                            sink.text("-");
                            self.state = S::ScriptEscapedDashDash;
                        }
                        Some(b'<') => {
                            self.pos += 1;
                            self.state = S::ScriptEscapedLt;
                        }
                        Some(b'>') if dashdash => {
                            self.pos += 1;
                            sink.text(">");
                            self.state = S::ScriptData;
                        }
                        Some(0) => {
                            self.pos += 1;
                            sink.text(REPLACEMENT);
                            self.state = S::ScriptEscaped;
                        }
                        Some(_) => {
                            let c = self.take_char();
                            sink.text(c);
                            self.state = S::ScriptEscaped;
                        }
                    }
                }
                S::ScriptEscapedLt => match self.peek() {
                    Some(b'/') => {
                        self.pos += 1;
                        self.temp.clear();
                        self.state = S::ScriptEscapedEndTagOpen;
                    }
                    Some(b) if b.is_ascii_alphabetic() => {
                        self.temp.clear();
                        sink.text("<");
                        self.state = S::ScriptDoubleEscapeStart;
                    }
                    _ => {
                        sink.text("<");
                        self.state = S::ScriptEscaped;
                    }
                },
                S::ScriptDoubleEscapeStart | S::ScriptDoubleEscapeEnd => {
                    let start = self.state == S::ScriptDoubleEscapeStart;
                    let (yes, no) = if start { (S::ScriptDoubleEscaped, S::ScriptEscaped) } else { (S::ScriptEscaped, S::ScriptDoubleEscaped) };
                    match self.peek() {
                        Some(b) if is_ws(b) || b == b'/' || b == b'>' => {
                            self.pos += 1;
                            sink.text(&input[self.pos - 1..self.pos]);
                            self.state = if self.temp == "script" { yes } else { no };
                        }
                        Some(b) if b.is_ascii_alphabetic() => {
                            self.pos += 1;
                            self.temp.push(b.to_ascii_lowercase() as char);
                            sink.text(&input[self.pos - 1..self.pos]);
                        }
                        _ => self.state = no,
                    }
                }
                S::ScriptDoubleEscaped => {
                    let i = scan(bytes, self.pos, |b| matches!(b, b'-' | b'<' | 0));
                    if i > self.pos {
                        sink.text(&input[self.pos..i]);
                    }
                    self.pos = i;
                    match self.peek() {
                        None => break,
                        Some(b'-') => {
                            self.pos += 1;
                            sink.text("-");
                            self.state = S::ScriptDoubleEscapedDash;
                        }
                        Some(b'<') => {
                            self.pos += 1;
                            sink.text("<");
                            self.state = S::ScriptDoubleEscapedLt;
                        }
                        Some(_) => {
                            self.pos += 1;
                            sink.text(REPLACEMENT);
                        }
                    }
                }
                S::ScriptDoubleEscapedDash | S::ScriptDoubleEscapedDashDash => {
                    let dashdash = self.state == S::ScriptDoubleEscapedDashDash;
                    match self.peek() {
                        None => break,
                        Some(b'-') => {
                            self.pos += 1;
                            sink.text("-");
                            self.state = S::ScriptDoubleEscapedDashDash;
                        }
                        Some(b'<') => {
                            self.pos += 1;
                            sink.text("<");
                            self.state = S::ScriptDoubleEscapedLt;
                        }
                        Some(b'>') if dashdash => {
                            self.pos += 1;
                            sink.text(">");
                            self.state = S::ScriptData;
                        }
                        Some(0) => {
                            self.pos += 1;
                            sink.text(REPLACEMENT);
                            self.state = S::ScriptDoubleEscaped;
                        }
                        Some(_) => {
                            let c = self.take_char();
                            sink.text(c);
                            self.state = S::ScriptDoubleEscaped;
                        }
                    }
                }
                S::ScriptDoubleEscapedLt => {
                    if self.peek() == Some(b'/') {
                        self.pos += 1;
                        self.temp.clear();
                        sink.text("/");
                        self.state = S::ScriptDoubleEscapeEnd;
                    } else {
                        self.state = S::ScriptDoubleEscaped;
                    }
                }
                S::BeforeAttrName => {
                    let i = scan(bytes, self.pos, |b| !is_ws(b));
                    self.pos = i;
                    match self.peek() {
                        None | Some(b'/' | b'>') => self.state = S::AfterAttrName,
                        Some(b'=') => {
                            self.pos += 1;
                            self.new_attr(sink);
                            sink.attrs().push_name("=");
                            self.state = S::AttrName;
                        }
                        Some(_) => {
                            self.new_attr(sink);
                            self.state = S::AttrName;
                        }
                    }
                }
                S::AttrName => {
                    let i = scan(bytes, self.pos, |b| is_ws(b) || matches!(b, b'/' | b'>' | b'=' | 0) || b.is_ascii_uppercase());
                    sink.attrs().push_name(&input[self.pos..i]);
                    self.pos = i;
                    match self.peek() {
                        None | Some(b'\t' | b'\n' | b'\x0C' | b' ' | b'/' | b'>') => {
                            self.finish_attr_name(sink);
                            self.state = S::AfterAttrName;
                        }
                        Some(b'=') => {
                            self.pos += 1;
                            self.finish_attr_name(sink);
                            self.state = S::BeforeAttrValue;
                        }
                        Some(0) => {
                            self.pos += 1;
                            sink.attrs().push_name(REPLACEMENT);
                        }
                        Some(b) => {
                            self.pos += 1;
                            let lower = [b.to_ascii_lowercase()];
                            sink.attrs().push_name(std::str::from_utf8(&lower).expect("ASCII"));
                        }
                    }
                }
                S::AfterAttrName => {
                    let i = scan(bytes, self.pos, |b| !is_ws(b));
                    self.pos = i;
                    match self.peek() {
                        None => break,
                        Some(b'/') => {
                            self.pos += 1;
                            self.finish_attr(sink);
                            self.state = S::SelfClosingStartTag;
                        }
                        Some(b'=') => {
                            self.pos += 1;
                            self.state = S::BeforeAttrValue;
                        }
                        Some(b'>') => {
                            self.pos += 1;
                            self.finish_attr(sink);
                            self.emit_tag(sink);
                        }
                        Some(_) => {
                            self.finish_attr(sink);
                            self.new_attr(sink);
                            self.state = S::AttrName;
                        }
                    }
                }
                S::BeforeAttrValue => {
                    let i = scan(bytes, self.pos, |b| !is_ws(b));
                    self.pos = i;
                    match self.peek() {
                        Some(b'"') => {
                            self.pos += 1;
                            self.state = S::AttrValueDouble;
                        }
                        Some(b'\'') => {
                            self.pos += 1;
                            self.state = S::AttrValueSingle;
                        }
                        Some(b'>') => {
                            self.pos += 1;
                            self.finish_attr(sink);
                            self.emit_tag(sink);
                        }
                        _ => self.state = S::AttrValueUnquoted,
                    }
                }
                S::AttrValueDouble | S::AttrValueSingle => {
                    let q = if self.state == S::AttrValueDouble { b'"' } else { b'\'' };
                    let i = find3(bytes, self.pos, q, b'&', 0);
                    sink.attrs().push_value(&input[self.pos..i]);
                    self.pos = i;
                    match self.peek() {
                        None => break,
                        Some(b'&') => {
                            self.pos += 1;
                            match self.char_ref(true) {
                                Some(d) => sink.attrs().push_value(d.as_str(&mut [0; 4])),
                                None => sink.attrs().push_value("&"),
                            }
                        }
                        Some(0) => {
                            self.pos += 1;
                            sink.attrs().push_value(REPLACEMENT);
                        }
                        Some(_) => {
                            self.pos += 1;
                            self.finish_attr(sink);
                            self.state = S::AfterAttrValueQuoted;
                        }
                    }
                }
                S::AttrValueUnquoted => {
                    let i = scan(bytes, self.pos, |b| is_ws(b) || matches!(b, b'&' | b'>' | 0));
                    sink.attrs().push_value(&input[self.pos..i]);
                    self.pos = i;
                    match self.peek() {
                        None => break,
                        Some(b'&') => {
                            self.pos += 1;
                            match self.char_ref(true) {
                                Some(d) => sink.attrs().push_value(d.as_str(&mut [0; 4])),
                                None => sink.attrs().push_value("&"),
                            }
                        }
                        Some(0) => {
                            self.pos += 1;
                            sink.attrs().push_value(REPLACEMENT);
                        }
                        Some(b'>') => {
                            self.pos += 1;
                            self.finish_attr(sink);
                            self.emit_tag(sink);
                        }
                        Some(_) => {
                            self.pos += 1;
                            self.finish_attr(sink);
                            self.state = S::BeforeAttrName;
                        }
                    }
                }
                S::AfterAttrValueQuoted => match self.peek() {
                    None => break,
                    Some(b) if is_ws(b) => {
                        self.pos += 1;
                        self.state = S::BeforeAttrName;
                    }
                    Some(b'/') => {
                        self.pos += 1;
                        self.state = S::SelfClosingStartTag;
                    }
                    Some(b'>') => {
                        self.pos += 1;
                        self.emit_tag(sink);
                    }
                    Some(_) => self.state = S::BeforeAttrName,
                },
                S::SelfClosingStartTag => match self.peek() {
                    None => break,
                    Some(b'>') => {
                        self.pos += 1;
                        self.tag.self_closing = true;
                        self.emit_tag(sink);
                    }
                    Some(_) => self.state = S::BeforeAttrName,
                },
                S::BogusComment => {
                    let i = scan(bytes, self.pos, |b| b == b'>' || b == 0);
                    self.comment.push_str(&input[self.pos..i]);
                    self.pos = i;
                    match self.peek() {
                        None => {
                            sink.comment(&self.comment);
                            break;
                        }
                        Some(b'>') => {
                            self.pos += 1;
                            sink.comment(&self.comment);
                            self.state = S::Data;
                        }
                        Some(_) => {
                            self.pos += 1;
                            self.comment.push_str(REPLACEMENT);
                        }
                    }
                }
                S::MarkupDeclarationOpen => {
                    let rest = &bytes[self.pos..];
                    self.comment.clear();
                    if rest.starts_with(b"--") {
                        self.pos += 2;
                        self.state = S::CommentStart;
                    } else if rest.len() >= 7 && rest[..7].eq_ignore_ascii_case(b"doctype") {
                        self.pos += 7;
                        self.state = S::Doctype;
                    } else if rest.starts_with(b"[CDATA[") {
                        if sink.cdata_allowed() {
                            self.pos += 7;
                            self.state = S::CdataSection;
                        } else {
                            self.pos += 7;
                            self.comment.push_str("[CDATA[");
                            self.state = S::BogusComment;
                        }
                    } else {
                        self.state = S::BogusComment;
                    }
                }
                S::CommentStart => match self.peek() {
                    Some(b'-') => {
                        self.pos += 1;
                        self.state = S::CommentStartDash;
                    }
                    Some(b'>') => {
                        self.pos += 1;
                        sink.comment(&self.comment);
                        self.state = S::Data;
                    }
                    _ => self.state = S::Comment,
                },
                S::CommentStartDash => match self.peek() {
                    Some(b'-') => {
                        self.pos += 1;
                        self.state = S::CommentEnd;
                    }
                    Some(b'>') => {
                        self.pos += 1;
                        sink.comment(&self.comment);
                        self.state = S::Data;
                    }
                    None => {
                        sink.comment(&self.comment);
                        break;
                    }
                    Some(_) => {
                        self.comment.push('-');
                        self.state = S::Comment;
                    }
                },
                S::Comment => {
                    let i = scan(bytes, self.pos, |b| matches!(b, b'<' | b'-' | 0));
                    self.comment.push_str(&input[self.pos..i]);
                    self.pos = i;
                    match self.peek() {
                        None => {
                            sink.comment(&self.comment);
                            break;
                        }
                        Some(b'<') => {
                            self.pos += 1;
                            self.comment.push('<');
                            self.state = S::CommentLt;
                        }
                        Some(b'-') => {
                            self.pos += 1;
                            self.state = S::CommentEndDash;
                        }
                        Some(_) => {
                            self.pos += 1;
                            self.comment.push_str(REPLACEMENT);
                        }
                    }
                }
                S::CommentLt => match self.peek() {
                    Some(b'!') => {
                        self.pos += 1;
                        self.comment.push('!');
                        self.state = S::CommentLtBang;
                    }
                    Some(b'<') => {
                        self.pos += 1;
                        self.comment.push('<');
                    }
                    _ => self.state = S::Comment,
                },
                S::CommentLtBang => {
                    if self.peek() == Some(b'-') {
                        self.pos += 1;
                        self.state = S::CommentLtBangDash;
                    } else {
                        self.state = S::Comment;
                    }
                }
                S::CommentLtBangDash => {
                    if self.peek() == Some(b'-') {
                        self.pos += 1;
                        self.state = S::CommentLtBangDashDash;
                    } else {
                        self.state = S::CommentEndDash;
                    }
                }
                S::CommentLtBangDashDash => self.state = S::CommentEnd,
                S::CommentEndDash => match self.peek() {
                    Some(b'-') => {
                        self.pos += 1;
                        self.state = S::CommentEnd;
                    }
                    None => {
                        sink.comment(&self.comment);
                        break;
                    }
                    Some(_) => {
                        self.comment.push('-');
                        self.state = S::Comment;
                    }
                },
                S::CommentEnd => match self.peek() {
                    Some(b'>') => {
                        self.pos += 1;
                        sink.comment(&self.comment);
                        self.state = S::Data;
                    }
                    Some(b'!') => {
                        self.pos += 1;
                        self.state = S::CommentEndBang;
                    }
                    Some(b'-') => {
                        self.pos += 1;
                        self.comment.push('-');
                    }
                    None => {
                        sink.comment(&self.comment);
                        break;
                    }
                    Some(_) => {
                        self.comment.push_str("--");
                        self.state = S::Comment;
                    }
                },
                S::CommentEndBang => match self.peek() {
                    Some(b'-') => {
                        self.pos += 1;
                        self.comment.push_str("--!");
                        self.state = S::CommentEndDash;
                    }
                    Some(b'>') => {
                        self.pos += 1;
                        sink.comment(&self.comment);
                        self.state = S::Data;
                    }
                    None => {
                        sink.comment(&self.comment);
                        break;
                    }
                    Some(_) => {
                        self.comment.push_str("--!");
                        self.state = S::Comment;
                    }
                },
                S::Doctype => {
                    self.doctype = Doctype::default();
                    match self.peek() {
                        Some(b) if is_ws(b) => {
                            self.pos += 1;
                            self.state = S::BeforeDoctypeName;
                        }
                        Some(b'>') => self.state = S::BeforeDoctypeName,
                        None => {
                            self.doctype.force_quirks = true;
                            sink.doctype(std::mem::take(&mut self.doctype));
                            break;
                        }
                        Some(_) => self.state = S::BeforeDoctypeName,
                    }
                }
                S::BeforeDoctypeName => match self.peek() {
                    Some(b) if is_ws(b) => self.pos += 1,
                    Some(b'>') => {
                        self.pos += 1;
                        self.doctype.force_quirks = true;
                        sink.doctype(std::mem::take(&mut self.doctype));
                        self.state = S::Data;
                    }
                    None => {
                        self.doctype.force_quirks = true;
                        sink.doctype(std::mem::take(&mut self.doctype));
                        break;
                    }
                    Some(0) => {
                        self.pos += 1;
                        self.doctype.name = Some(REPLACEMENT.to_string());
                        self.state = S::DoctypeName;
                    }
                    Some(_) => {
                        let c = self.take_char().to_ascii_lowercase();
                        self.doctype.name = Some(c);
                        self.state = S::DoctypeName;
                    }
                },
                S::DoctypeName => match self.peek() {
                    Some(b) if is_ws(b) => {
                        self.pos += 1;
                        self.state = S::AfterDoctypeName;
                    }
                    Some(b'>') => {
                        self.pos += 1;
                        sink.doctype(std::mem::take(&mut self.doctype));
                        self.state = S::Data;
                    }
                    None => {
                        self.doctype.force_quirks = true;
                        sink.doctype(std::mem::take(&mut self.doctype));
                        break;
                    }
                    Some(0) => {
                        self.pos += 1;
                        self.doctype.name.get_or_insert_default().push_str(REPLACEMENT);
                    }
                    Some(_) => {
                        let c = self.take_char();
                        let name = self.doctype.name.get_or_insert_default();
                        for ch in c.chars() {
                            name.push(ch.to_ascii_lowercase());
                        }
                    }
                },
                S::AfterDoctypeName => match self.peek() {
                    Some(b) if is_ws(b) => self.pos += 1,
                    Some(b'>') => {
                        self.pos += 1;
                        sink.doctype(std::mem::take(&mut self.doctype));
                        self.state = S::Data;
                    }
                    None => {
                        self.doctype.force_quirks = true;
                        sink.doctype(std::mem::take(&mut self.doctype));
                        break;
                    }
                    Some(_) => {
                        let rest = &bytes[self.pos..];
                        if rest.len() >= 6 && rest[..6].eq_ignore_ascii_case(b"public") {
                            self.pos += 6;
                            self.state = S::AfterDoctypePublicKeyword;
                        } else if rest.len() >= 6 && rest[..6].eq_ignore_ascii_case(b"system") {
                            self.pos += 6;
                            self.state = S::AfterDoctypeSystemKeyword;
                        } else {
                            self.doctype.force_quirks = true;
                            self.state = S::BogusDoctype;
                        }
                    }
                },
                S::AfterDoctypePublicKeyword | S::AfterDoctypeSystemKeyword => {
                    let public = self.state == S::AfterDoctypePublicKeyword;
                    match self.peek() {
                        Some(b) if is_ws(b) => {
                            self.pos += 1;
                            self.state = if public { S::BeforeDoctypePublicId } else { S::BeforeDoctypeSystemId };
                        }
                        Some(q @ (b'"' | b'\'')) => {
                            self.pos += 1;
                            self.start_doctype_id(public, q);
                        }
                        Some(b'>') => {
                            self.pos += 1;
                            self.doctype.force_quirks = true;
                            sink.doctype(std::mem::take(&mut self.doctype));
                            self.state = S::Data;
                        }
                        None => {
                            self.doctype.force_quirks = true;
                            sink.doctype(std::mem::take(&mut self.doctype));
                            break;
                        }
                        Some(_) => {
                            self.doctype.force_quirks = true;
                            self.state = S::BogusDoctype;
                        }
                    }
                }
                S::BeforeDoctypePublicId | S::BeforeDoctypeSystemId => {
                    let public = self.state == S::BeforeDoctypePublicId;
                    match self.peek() {
                        Some(b) if is_ws(b) => self.pos += 1,
                        Some(q @ (b'"' | b'\'')) => {
                            self.pos += 1;
                            self.start_doctype_id(public, q);
                        }
                        Some(b'>') => {
                            self.pos += 1;
                            self.doctype.force_quirks = true;
                            sink.doctype(std::mem::take(&mut self.doctype));
                            self.state = S::Data;
                        }
                        None => {
                            self.doctype.force_quirks = true;
                            sink.doctype(std::mem::take(&mut self.doctype));
                            break;
                        }
                        Some(_) => {
                            self.doctype.force_quirks = true;
                            self.state = S::BogusDoctype;
                        }
                    }
                }
                S::DoctypePublicIdDouble | S::DoctypePublicIdSingle | S::DoctypeSystemIdDouble | S::DoctypeSystemIdSingle => {
                    let public = matches!(self.state, S::DoctypePublicIdDouble | S::DoctypePublicIdSingle);
                    let q = if matches!(self.state, S::DoctypePublicIdDouble | S::DoctypeSystemIdDouble) { b'"' } else { b'\'' };
                    match self.peek() {
                        Some(b) if b == q => {
                            self.pos += 1;
                            self.state = if public { S::AfterDoctypePublicId } else { S::AfterDoctypeSystemId };
                        }
                        Some(0) => {
                            self.pos += 1;
                            self.doctype_id(public).push_str(REPLACEMENT);
                        }
                        Some(b'>') => {
                            self.pos += 1;
                            self.doctype.force_quirks = true;
                            sink.doctype(std::mem::take(&mut self.doctype));
                            self.state = S::Data;
                        }
                        None => {
                            self.doctype.force_quirks = true;
                            sink.doctype(std::mem::take(&mut self.doctype));
                            break;
                        }
                        Some(_) => {
                            let c = self.take_char();
                            self.doctype_id(public).push_str(c);
                        }
                    }
                }
                S::AfterDoctypePublicId | S::BetweenDoctypePublicAndSystemIds => {
                    let after = self.state == S::AfterDoctypePublicId;
                    match self.peek() {
                        Some(b) if is_ws(b) => {
                            self.pos += 1;
                            self.state = S::BetweenDoctypePublicAndSystemIds;
                        }
                        Some(b'>') => {
                            self.pos += 1;
                            sink.doctype(std::mem::take(&mut self.doctype));
                            self.state = S::Data;
                        }
                        Some(q @ (b'"' | b'\'')) => {
                            let _ = after;
                            self.pos += 1;
                            self.start_doctype_id(false, q);
                        }
                        None => {
                            self.doctype.force_quirks = true;
                            sink.doctype(std::mem::take(&mut self.doctype));
                            break;
                        }
                        Some(_) => {
                            self.doctype.force_quirks = true;
                            self.state = S::BogusDoctype;
                        }
                    }
                }
                S::AfterDoctypeSystemId => match self.peek() {
                    Some(b) if is_ws(b) => self.pos += 1,
                    Some(b'>') => {
                        self.pos += 1;
                        sink.doctype(std::mem::take(&mut self.doctype));
                        self.state = S::Data;
                    }
                    None => {
                        self.doctype.force_quirks = true;
                        sink.doctype(std::mem::take(&mut self.doctype));
                        break;
                    }
                    Some(_) => self.state = S::BogusDoctype,
                },
                S::BogusDoctype => match self.peek() {
                    Some(b'>') => {
                        self.pos += 1;
                        sink.doctype(std::mem::take(&mut self.doctype));
                        self.state = S::Data;
                    }
                    None => {
                        sink.doctype(std::mem::take(&mut self.doctype));
                        break;
                    }
                    Some(_) => {
                        self.take_char();
                    }
                },
                S::CdataSection => {
                    let i = scan(bytes, self.pos, |b| b == b']');
                    if i > self.pos {
                        sink.text(&input[self.pos..i]);
                    }
                    self.pos = i;
                    if self.peek().is_none() {
                        break;
                    }
                    self.pos += 1;
                    self.state = S::CdataSectionBracket;
                }
                S::CdataSectionBracket => {
                    if self.peek() == Some(b']') {
                        self.pos += 1;
                        self.state = S::CdataSectionEnd;
                    } else {
                        sink.text("]");
                        self.state = S::CdataSection;
                    }
                }
                S::CdataSectionEnd => match self.peek() {
                    Some(b']') => {
                        self.pos += 1;
                        sink.text("]");
                    }
                    Some(b'>') => {
                        self.pos += 1;
                        self.state = S::Data;
                    }
                    _ => {
                        sink.text("]]");
                        self.state = S::CdataSection;
                    }
                },
            }
        }
        // The end of the input in a tag drops the tag, and what was written of its attributes.
        if matches!(
            self.state,
            S::TagName
                | S::BeforeAttrName
                | S::AttrName
                | S::AfterAttrName
                | S::BeforeAttrValue
                | S::AttrValueDouble
                | S::AttrValueSingle
                | S::AttrValueUnquoted
                | S::AfterAttrValueQuoted
                | S::SelfClosingStartTag
        ) {
            sink.attrs().truncate(self.tag.first);
        }
        sink.eof();
    }

    fn start_doctype_id(&mut self, public: bool, quote: u8) {
        let double = quote == b'"';
        if public {
            self.doctype.public_id = Some(String::new());
            self.state = if double { S::DoctypePublicIdDouble } else { S::DoctypePublicIdSingle };
        } else {
            self.doctype.system_id = Some(String::new());
            self.state = if double { S::DoctypeSystemIdDouble } else { S::DoctypeSystemIdSingle };
        }
    }

    fn doctype_id(&mut self, public: bool) -> &mut String {
        let id = if public { &mut self.doctype.public_id } else { &mut self.doctype.system_id };
        id.get_or_insert_default()
    }
}

/// The text of an HTML named character reference, `name` with its `;` (`eacute;`), appended to
/// `out`; `false` when HTML has no such name.
pub(crate) fn push_named_reference(name: &str, out: &mut String) -> bool {
    match lookup(name) {
        Some(d) => {
            out.push_str(d.as_str(&mut [0; 4]));
            true
        }
        None => false,
    }
}

/// A decoded character reference.
#[derive(Clone, Copy)]
enum Decoded {
    Str(&'static str),
    Char(char),
}

impl Decoded {
    fn as_str(self, buf: &mut [u8; 4]) -> &str {
        match self {
            Decoded::Str(s) => s,
            Decoded::Char(c) => c.encode_utf8(buf),
        }
    }
}

/// The value of a named character reference (with its `;` if it has one), if the name is in
/// the table.
fn lookup(name: &str) -> Option<Decoded> {
    // The references tracker pages are full of (`&amp;` in every link with a query), without
    // the search. A name with its `;` is complete, so these are the longest match too. Byte
    // patterns and `char` values compile to immediates: byte-string patterns and `&str` values
    // would each read a constant from its own cache line (D-096).
    let c = match name.as_bytes() {
        [b'a', b'm', b'p', b';'] => '&',
        [b'n', b'b', b's', b'p', b';'] => '\u{A0}',
        [b'q', b'u', b'o', b't', b';'] => '"',
        [b'l', b't', b';'] => '<',
        [b'g', b't', b';'] => '>',
        _ => return lookup_table(name).map(Decoded::Str),
    };
    Some(Decoded::Char(c))
}

/// [`lookup`] through [`ENTITY_TABLE`]: a name the table holds costs its slots (mostly one
/// line), its index entry, its name and its value; a name it does not hold, mostly one line.
/// The binary search this replaced read about 30 lines for one name (D-096).
fn lookup_table(name: &str) -> Option<&'static str> {
    let b = name.as_bytes();
    let names = entities::NAMES.as_bytes();
    let h = entity_hash(b);
    let mut slot = entity_slot(h);
    loop {
        let e = ENTITY_TABLE[slot];
        if e == 0 {
            return None;
        }
        // Only a slot with the name's check bits is worth reading the index for.
        if e >> 16 == h & 0xFFFF {
            let (no, nl, vo, vl) = entities::INDEX[(e & 0xFFFF) as usize - 1];
            if eq_short(&names[no as usize..no as usize + nl as usize], b) {
                return Some(&entities::VALUES[vo as usize..vo as usize + vl as usize]);
            }
        }
        slot = (slot + 1) & (ENTITY_SLOTS - 1);
    }
}

/// Slots of [`ENTITY_TABLE`]: a power of two, near twice the names.
const ENTITY_SLOTS: usize = 4096;

/// FNV-1a of a name.
#[inline]
const fn entity_hash(b: &[u8]) -> u32 {
    let mut h: u32 = 0x811C_9DC5;
    let mut i = 0;
    while i < b.len() {
        h = (h ^ b[i] as u32).wrapping_mul(0x0100_0193);
        i += 1;
    }
    h
}

/// The first slot of a hash: its top bits (the low 16 are the slot's check bits).
#[inline]
const fn entity_slot(h: u32) -> usize {
    (h >> 20) as usize & (ENTITY_SLOTS - 1)
}

/// Open addressing with linear probing over [`entities::INDEX`]: each slot holds an index
/// entry's position plus one in its low 16 bits (0 when empty) and the low 16 bits of the
/// name's hash in its high 16, so a probe of another name mostly stops at the slot. Built at
/// compile time.
static ENTITY_TABLE: [u32; ENTITY_SLOTS] = {
    assert!(entities::COUNT < 0xFFFF && entities::COUNT < ENTITY_SLOTS * 2 / 3);
    let names = entities::NAMES.as_bytes();
    let mut t = [0u32; ENTITY_SLOTS];
    let mut k = 0;
    while k < entities::COUNT {
        let (no, nl, _, _) = entities::INDEX[k];
        let (name, _) = names.split_at(no as usize + nl as usize);
        let (_, name) = name.split_at(no as usize);
        let h = entity_hash(name);
        let mut slot = entity_slot(h);
        while t[slot] != 0 {
            slot = (slot + 1) & (ENTITY_SLOTS - 1);
        }
        t[slot] = (k as u32 + 1) | (h & 0xFFFF) << 16;
        k += 1;
    }
    t
};

/// Equality of two short strings, compared inline (see [`cmp_short`]).
#[inline]
pub(crate) fn eq_short(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x == y)
}

/// The character a numeric character reference stands for ("numeric character reference end
/// state").
fn numeric_value(n: u32) -> char {
    const C1: [u32; 32] = [
        0x20AC, 0x81, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0x8D, 0x017D, 0x8F, 0x90, 0x2018,
        0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0x9D, 0x017E, 0x0178,
    ];
    match n {
        0 => '\u{FFFD}',
        0x80..=0x9F => char::from_u32(C1[(n - 0x80) as usize]).unwrap_or('\u{FFFD}'),
        _ => char::from_u32(n).unwrap_or('\u{FFFD}'),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find3_finds_the_first_of_three_bytes() {
        let text: Vec<u8> = (0..300u32).map(|i| (i * 37 % 251) as u8).collect();
        for from in 0..40 {
            for (a, b, c) in [(b'"', b'&', 0), (b'<', b'&', 0), (200, 7, 99), (1, 1, 1), (255, 254, 128)] {
                for end in [text.len(), 9, 17, 64] {
                    let t = &text[..end.max(from)];
                    let want = (from..t.len()).find(|&i| t[i] == a || t[i] == b || t[i] == c).unwrap_or(t.len());
                    assert_eq!(find3(t, from, a, b, c), want, "from {from} bytes {a} {b} {c} len {}", t.len());
                }
            }
        }
    }

    #[test]
    fn every_named_reference_is_found_with_its_value() {
        let names = entities::NAMES;
        for &(no, nl, vo, vl) in &entities::INDEX {
            let name = &names[no as usize..no as usize + nl as usize];
            let value = &entities::VALUES[vo as usize..vo as usize + vl as usize];
            assert_eq!(lookup(name).map(|d| d.as_str(&mut [0; 4]).to_string()).as_deref(), Some(value), "{name}");
            assert_eq!(lookup_table(name), Some(value), "{name}");
        }
        for miss in ["", "ampx", "amp;x", "passkey", "zzzz;", "Amp;", "c", "ca", "cat", "nda", "ndash", "id", "hit"] {
            assert!(lookup(miss).is_none(), "{miss}");
        }
    }

    #[test]
    fn eq_short_is_slice_equality_at_every_length_and_position() {
        // Every length up to 40, a difference at every position, and lengths that differ.
        for n in 0..=40usize {
            let a: Vec<u8> = (0..n as u8).map(|i| b'a' + i % 26).collect();
            assert!(eq_short(&a, &a.clone()), "{n}");
            for at in 0..n {
                let mut b = a.clone();
                b[at] ^= 0x20;
                assert!(!eq_short(&a, &b), "{n} at {at}");
            }
            if n > 0 {
                assert!(!eq_short(&a, &a[..n - 1]), "{n} shorter");
            }
        }
    }
}
