//! XML documents (definitions' `response: type: xml`), read into the same arena [`Document`] as
//! HTML pages so that the CSS selectors, the row walk and the field rules work on both
//! unchanged.
//! [`read`] reports a document to a [`Sink`] instead, without building a tree (Torznab and
//! Newznab feeds).
//!
//! A strict, non-validating reader of XML 1.0: elements, attributes, text, CDATA sections,
//! comments, the five predefined entities, character references, and the general entities a
//! DOCTYPE's internal subset declares as plain text. Processing instructions, the XML
//! declaration and the DOCTYPE are read and dropped. A document that is not well-formed is an
//! error ([`XmlError`]): Prowlarr fails the search on each such page `dredgrprobexml` tried (a
//! bare `&`, an HTML entity, an HTML page, a truncated or mismatched document, text after the
//! root, white space before the declaration, an empty body).
//!
//! What selectors and fields see, as observed in Prowlarr 2.7.0 (`dredgrprobexml`, 2026-11-15) and 3.1:
//! an element is named by its local name (`torznab:attr` is `attr`; `torznab\:attr` finds
//! nothing), compared ignoring ASCII case (`pubdate`, `pubDate` and `PUBDATE` all find
//! `<pubDate>`), so names are kept lower-cased as on HTML pages; attribute names are compared
//! exactly (`[NAME=x]` and `attribute: VALUE` find nothing on `name`/`value`); line ends are
//! normalised (`\r\n` and `\r` to `\n`) in text and attribute values, but tabs and line ends
//! in attribute values are kept (no XML attribute-value normalisation). Comments and processing
//! instructions add no text; a CDATA section's text is kept as written. Raw control characters
//! are read as text (Prowlarr reads them; the feed writer drops them later), while a character
//! reference to one (`&#1;`) fails the page, as in Prowlarr.
//!
//! A well-formed document starting with a byte order mark, which Prowlarr fails on, is read (the
//! search strips the mark before any parser; `verify/EXPLAINED.toml`). A DOCTYPE with an internal
//! subset Prowlarr 3.1 reads, but it leaves a character reference in a declared entity's value as
//! text, which dredgr expands (`xml-entity-char-ref`).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use super::tree::T;
use super::{DOCUMENT, Document, Name, NodeData, NodeId, Ns, Span};

/// Why a document is not well-formed XML, with the byte offset where reading stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XmlError {
    pub at: usize,
    pub what: &'static str,
}

impl std::fmt::Display for XmlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} at byte {}", self.what, self.at)
    }
}

impl std::error::Error for XmlError {}

/// Read a whole XML document.
pub(super) fn parse(text: &str) -> Result<Document, XmlError> {
    parse_named(text, false)
}

/// [`parse`]; with `qualified`, elements keep their whole name, prefix included, lower-cased
/// (`torznab:attr`, `media:title`): for readers that must tell namespaces apart rather than
/// match selectors.
pub(super) fn parse_named(text: &str, qualified: bool) -> Result<Document, XmlError> {
    let builder = TreeBuilder { doc: Document::with_capacity(text.len()), open: Vec::new(), qualified };
    let mut doc = read(text, builder)?.doc;
    doc.index();
    Ok(doc)
}

/// What the reader reports of a document, in document order. The reader checks well-formedness
/// as it goes, so a sink may see the start of a document that fails later: only a sink returned
/// by [`read`] has seen a well-formed one.
pub trait Sink<'a> {
    /// A start tag: its name and its attributes' names as written, the values decoded, in
    /// source order, the sink's to take. An empty element (`<a/>`) has no [`Sink::end`].
    fn start(&mut self, name: &'a str, attrs: &mut [(&'a str, Cow<'a, str>)], empty: bool);
    /// The end of the innermost open element.
    fn end(&mut self);
    /// Text of the innermost open element (a CDATA section's too), never empty; one run of text
    /// may come in several pieces.
    fn text(&mut self, text: &str);
    /// A comment, inside or outside the root element.
    fn comment(&mut self, text: &str);
}

/// Read a whole XML document into `sink`, returned when the document is well-formed: the same
/// reader, rules and limits as [`Document::parse_xml`], without building a tree.
pub fn read<'a, S: Sink<'a>>(text: &'a str, mut sink: S) -> Result<S, XmlError> {
    read_into(text, &mut sink)?;
    Ok(sink)
}

/// [`read`] without generics, so the binary holds one copy of the reader whatever the sink.
fn read_into<'a>(text: &'a str, sink: &mut dyn Sink<'a>) -> Result<(), XmlError> {
    let mut r = Reader {
        s: text.as_bytes(),
        text,
        i: 0,
        sink,
        open: Vec::new(),
        entities: HashMap::new(),
        from_entities: 0,
        attrs: Vec::new(),
        attr_names: Vec::new(),
        attr_set: HashSet::new(),
        root_seen: false,
    };
    r.run()
}

struct TreeBuilder {
    doc: Document,
    /// The open elements.
    open: Vec<NodeId>,
    /// Names keep their prefix ([`parse_named`]).
    qualified: bool,
}

impl TreeBuilder {
    fn parent(&self) -> NodeId {
        self.open.last().copied().unwrap_or(DOCUMENT)
    }
}

impl<'a> Sink<'a> for TreeBuilder {
    fn start(&mut self, raw: &'a str, attrs: &mut [(&'a str, Cow<'a, str>)], empty: bool) {
        let first = self.doc.attrs.len() as u32;
        for (name, value) in attrs.iter() {
            let n = self.doc.push_str(name);
            let v = self.doc.push_str(value);
            self.doc.attrs.push([n, v]);
        }
        let name = element_name(&mut self.doc, raw, self.qualified);
        let parent = self.parent();
        let id =
            self.doc.push_child(parent, NodeData::Element { name, ns: Ns::Xml, attrs: (first, attrs.len() as u32) });
        if !empty {
            self.open.push(id);
        }
    }

    fn end(&mut self) {
        self.open.pop();
    }

    /// Joined with text just before it (a CDATA section and the text around it are one run, as
    /// `textContent` reads them).
    fn text(&mut self, text: &str) {
        let parent = self.parent();
        if let Some(last) = self.doc.last_child(parent)
            && let NodeData::Text(span) = self.doc.nodes[last].data
            && span.end() == self.doc.strings.len()
        {
            self.doc.strings.push_str(text);
            self.doc.nodes[last].data = NodeData::Text(Span { start: span.start, len: span.len + text.len() as u32 });
            return;
        }
        let span = self.doc.push_str(text);
        self.doc.push_child(parent, NodeData::Text(span));
    }

    fn comment(&mut self, text: &str) {
        let span = self.doc.push_str(text);
        let parent = self.parent();
        self.doc.push_child(parent, NodeData::Comment(span));
    }
}

struct Reader<'a, 's> {
    s: &'a [u8],
    text: &'a str,
    i: usize,
    sink: &'s mut dyn Sink<'a>,
    /// The names of the open elements as written (for the end tag's check).
    open: Vec<&'a str>,
    /// General entities of the internal subset by name: replacement text and its length in
    /// UTF-16 code units.
    entities: HashMap<&'a str, (String, usize)>,
    /// UTF-16 code units the references to `entities` have added so far.
    from_entities: usize,
    /// The attributes of the start tag being read.
    attrs: Vec<(&'a str, Cow<'a, str>)>,
    /// The names of the start tag's first [`LINEAR_ATTRS`] attributes, as written.
    attr_names: Vec<&'a str>,
    /// The names of all the start tag's attributes once it has more than [`LINEAR_ATTRS`].
    attr_set: HashSet<&'a str>,
    root_seen: bool,
}

/// The deepest element nesting read, the root element being at depth 1; a deeper element fails
/// the document, as in Prowlarr 3.1 (AngleSharp.Xml; `dredgrprobexml` modes deep and deeper).
pub const MAX_DEPTH: usize = 512;

/// The most text, in UTF-16 code units, that references to the internal subset's entities may
/// add to a document; past it the document fails, as in Prowlarr 3.1 (AngleSharp.Xml;
/// `dredgrprobexml` modes entityfit and entitybig). It bounds the work a page of short references
/// to a long entity can make.
pub const MAX_FROM_ENTITIES: usize = 10_000_000;

/// Attributes of one tag compared one by one for duplicates; from this many on, by hash.
const LINEAR_ATTRS: usize = 16;

#[inline]
const fn is_name_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_' || c == b':' || c >= 0x80
}

const fn is_name_char(c: u8) -> bool {
    is_name_start(c) || c.is_ascii_digit() || c == b'-' || c == b'.'
}

/// [`is_name_char`] by byte.
const NAME_CHAR: [bool; 256] = {
    let mut t = [false; 256];
    let mut c = 0;
    while c < 256 {
        t[c] = is_name_char(c as u8);
        c += 1;
    }
    t
};

/// The offset of the first byte of `s` that is one of `bytes`, looked for eight bytes at a time.
fn find_any<const N: usize>(s: &[u8], bytes: [u8; N]) -> Option<usize> {
    const ONES: u64 = 0x0101_0101_0101_0101;
    const HIGH: u64 = 0x8080_8080_8080_8080;
    // A high bit set in each byte of `w` equal to `x`; a borrow may also set it in a byte above
    // the first equal one, never below it.
    let equal = |w: u64, x: u8| {
        let v = w ^ (ONES * u64::from(x));
        v.wrapping_sub(ONES) & !v & HIGH
    };
    let (chunks, rest) = s.as_chunks::<8>();
    for (i, chunk) in chunks.iter().enumerate() {
        let w = u64::from_le_bytes(*chunk);
        let m = bytes.iter().fold(0, |m, &x| m | equal(w, x));
        if m != 0 {
            return Some(i * 8 + (m.trailing_zeros() / 8) as usize);
        }
    }
    rest.iter().position(|x| bytes.contains(x)).map(|k| chunks.len() * 8 + k)
}

#[inline]
fn is_ws(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r')
}

impl<'a> Reader<'a, '_> {
    fn err<T>(&self, what: &'static str) -> Result<T, XmlError> {
        Err(XmlError { at: self.i, what })
    }

    fn starts(&self, p: &[u8]) -> bool {
        self.s[self.i..].starts_with(p)
    }

    fn skip_ws(&mut self) -> bool {
        let from = self.i;
        while self.i < self.s.len() && is_ws(self.s[self.i]) {
            self.i += 1;
        }
        self.i > from
    }

    /// The offset of `p` at or after the cursor.
    fn find(&self, p: &[u8]) -> Option<usize> {
        self.s[self.i..].windows(p.len()).position(|w| w == p).map(|k| self.i + k)
    }

    fn name(&mut self) -> Result<&'a str, XmlError> {
        let from = self.i;
        if !self.s.get(self.i).copied().is_some_and(is_name_start) {
            return self.err("expected a name");
        }
        self.i += 1 + self.s[self.i + 1..].iter().take_while(|&&c| NAME_CHAR[usize::from(c)]).count();
        Ok(&self.text[from..self.i])
    }

    fn run(&mut self) -> Result<(), XmlError> {
        while self.i < self.s.len() {
            if self.s[self.i] != b'<' {
                self.text_run()?;
            } else if self.starts(b"</") {
                self.end_tag()?;
            } else if self.starts(b"<!--") {
                self.comment()?;
            } else if self.starts(b"<![CDATA[") {
                self.cdata()?;
            } else if self.starts(b"<!DOCTYPE") {
                self.doctype()?;
            } else if self.starts(b"<?") {
                self.pi()?;
            } else {
                self.start_tag()?;
            }
        }
        if !self.open.is_empty() {
            return self.err("unclosed element at the end");
        }
        if !self.root_seen {
            return self.err("no root element");
        }
        Ok(())
    }

    /// A processing instruction (or the XML declaration): dropped.
    fn pi(&mut self) -> Result<(), XmlError> {
        let at = self.i;
        self.i += 2;
        let target = self.name()?;
        if target.eq_ignore_ascii_case("xml") && at != 0 {
            self.i = at;
            return self.err("XML declaration not at the start");
        }
        match self.find(b"?>") {
            Some(end) => {
                self.i = end + 2;
                Ok(())
            }
            None => self.err("unclosed processing instruction"),
        }
    }

    fn comment(&mut self) -> Result<(), XmlError> {
        self.i += 4;
        let Some(end) = self.find(b"--") else { return self.err("unclosed comment") };
        if self.s.get(end + 2) != Some(&b'>') {
            self.i = end;
            return self.err("`--` inside a comment");
        }
        self.sink.comment(&normalise_newlines(&self.text[self.i..end]));
        self.i = end + 3;
        Ok(())
    }

    fn cdata(&mut self) -> Result<(), XmlError> {
        if self.open.is_empty() {
            return self.err("CDATA outside the root element");
        }
        self.i += 9;
        let Some(end) = self.find(b"]]>") else { return self.err("unclosed CDATA section") };
        let raw = &self.text[self.i..end];
        if !raw.is_empty() {
            self.sink.text(&normalise_newlines(raw));
        }
        self.i = end + 3;
        Ok(())
    }

    /// Text up to the next `<`: entities decoded, line ends normalised. Outside the root element
    /// only white space may stand.
    fn text_run(&mut self) -> Result<(), XmlError> {
        let from = self.i;
        let plain = find_any(&self.s[from..], *b"<&\r]").map_or(self.s.len(), |k| from + k);
        if !self.open.is_empty() && self.s.get(plain).is_none_or(|&c| c == b'<') {
            let text = &self.text[from..plain];
            self.i = plain;
            if !text.is_empty() {
                self.sink.text(text);
            }
            return Ok(());
        }
        let end = self.text[from..].find('<').map_or(self.s.len(), |k| from + k);
        if self.open.is_empty() {
            if self.s[from..end].iter().all(|&c| is_ws(c)) {
                self.i = end;
                return Ok(());
            }
            return self.err("text outside the root element");
        }
        let text = self.decode(end, false)?;
        if !text.is_empty() {
            self.sink.text(&text);
        }
        Ok(())
    }

    /// Decode from the cursor up to `end`: references and line ends; the input itself when it
    /// has neither.
    fn decode(&mut self, end: usize, attr: bool) -> Result<Cow<'a, str>, XmlError> {
        let from = self.i;
        let mut out: Option<String> = None;
        let mut plain = from;
        let third = if attr { b'<' } else { b']' };
        while self.i < end {
            match find_any(&self.s[self.i..end], [b'&', b'\r', third]) {
                Some(k) => self.i += k,
                None => {
                    self.i = end;
                    break;
                }
            }
            match self.s[self.i] {
                b'&' => {
                    let out = out.get_or_insert_with(|| String::with_capacity(end - from));
                    out.push_str(&self.text[plain..self.i]);
                    self.reference(out)?;
                    plain = self.i;
                }
                b'\r' => {
                    let out = out.get_or_insert_with(|| String::with_capacity(end - from));
                    out.push_str(&self.text[plain..self.i]);
                    out.push('\n');
                    self.i += if self.s.get(self.i + 1) == Some(&b'\n') { 2 } else { 1 };
                    plain = self.i;
                }
                b'<' if attr => return self.err("`<` in an attribute value"),
                b']' if !attr && self.starts(b"]]>") => return self.err("`]]>` in text"),
                _ => self.i += 1,
            }
        }
        Ok(match out {
            None => Cow::Borrowed(&self.text[from..end]),
            Some(mut out) => {
                out.push_str(&self.text[plain..end]);
                Cow::Owned(out)
            }
        })
    }

    fn reference(&mut self, out: &mut String) -> Result<(), XmlError> {
        let at = self.i;
        self.i += 1;
        if self.s.get(self.i) == Some(&b'#') {
            self.i += 1;
            let hex = self.s.get(self.i) == Some(&b'x');
            if hex {
                self.i += 1;
            }
            let from = self.i;
            while self.s.get(self.i).is_some_and(|c| if hex { c.is_ascii_hexdigit() } else { c.is_ascii_digit() }) {
                self.i += 1;
            }
            let digits = &self.text[from..self.i];
            if digits.is_empty() || self.s.get(self.i) != Some(&b';') {
                self.i = at;
                return self.err("bad character reference");
            }
            self.i += 1;
            let ch = u32::from_str_radix(digits, if hex { 16 } else { 10 })
                .ok()
                .and_then(char::from_u32)
                .filter(|&c| is_xml_char(c));
            match ch {
                Some(c) => {
                    out.push(c);
                    Ok(())
                }
                None => {
                    self.i = at;
                    self.err("character reference to a character XML does not allow")
                }
            }
        } else {
            let name = self.name().map_err(|_| XmlError { at, what: "`&` not starting a reference" })?;
            if self.s.get(self.i) != Some(&b';') {
                self.i = at;
                return self.err("`&` not starting a reference");
            }
            self.i += 1;
            let v = match name {
                "lt" => "<",
                "gt" => ">",
                "amp" => "&",
                "quot" => "\"",
                "apos" => "'",
                _ => match self.entities.get(name) {
                    Some((v, units)) => {
                        self.from_entities += units;
                        if self.from_entities > MAX_FROM_ENTITIES {
                            self.i = at;
                            return self.err("entities expand to too much text");
                        }
                        out.push_str(v);
                        return Ok(());
                    }
                    None => {
                        self.i = at;
                        return self.err("undeclared entity");
                    }
                },
            };
            out.push_str(v);
            Ok(())
        }
    }

    fn start_tag(&mut self) -> Result<(), XmlError> {
        if self.open.is_empty() && self.root_seen {
            return self.err("a second root element");
        }
        if self.open.len() >= MAX_DEPTH {
            return self.err("elements nested too deeply");
        }
        self.i += 1;
        let raw = self.name()?;
        self.attrs.clear();
        self.attr_names.clear();
        self.attr_set.clear();
        loop {
            let had_ws = self.skip_ws();
            match self.s.get(self.i) {
                None => return self.err("unclosed start tag"),
                Some(b'>' | b'/') => break,
                Some(_) if !had_ws => return self.err("expected white space between attributes"),
                Some(_) => {}
            }
            let name = self.name()?;
            self.skip_ws();
            if self.s.get(self.i) != Some(&b'=') {
                return self.err("expected `=` after an attribute name");
            }
            self.i += 1;
            self.skip_ws();
            let q = match self.s.get(self.i) {
                Some(&q @ (b'"' | b'\'')) => q,
                _ => return self.err("attribute value without quotes"),
            };
            self.i += 1;
            let from = self.i;
            let (value, end) = match find_any(&self.s[from..], [q, b'&', b'\r', b'<']) {
                Some(k) if self.s[from + k] == q => (Cow::Borrowed(&self.text[from..from + k]), from + k),
                _ => {
                    let Some(end) = self.text[from..].find(char::from(q)).map(|k| from + k) else {
                        return self.err("unclosed attribute value");
                    };
                    (self.decode(end, true)?, end)
                }
            };
            self.i = end + 1;
            if self.duplicate_attr(name) {
                return self.err("duplicate attribute");
            }
            self.attrs.push((name, value));
        }
        let empty = self.s[self.i] == b'/';
        if empty {
            if self.s.get(self.i + 1) != Some(&b'>') {
                return self.err("expected `>` after `/`");
            }
            self.i += 2;
        } else {
            self.i += 1;
        }
        self.sink.start(raw, &mut self.attrs, empty);
        self.root_seen = true;
        if !empty {
            self.open.push(raw);
        }
        Ok(())
    }

    /// Whether the start tag being read already has an attribute `name`; if not, it now has.
    fn duplicate_attr(&mut self, name: &'a str) -> bool {
        if self.attr_names.len() < LINEAR_ATTRS {
            if self.attr_names.contains(&name) {
                return true;
            }
            self.attr_names.push(name);
            return false;
        }
        if self.attr_set.is_empty() {
            self.attr_set.extend(self.attr_names.iter().copied());
        }
        !self.attr_set.insert(name)
    }

    fn end_tag(&mut self) -> Result<(), XmlError> {
        self.i += 2;
        let name = self.name()?;
        self.skip_ws();
        if self.s.get(self.i) != Some(&b'>') {
            return self.err("expected `>` to end an end tag");
        }
        if self.open.last() != Some(&name) {
            return self.err("end tag does not match the open element");
        }
        self.i += 1;
        self.open.pop();
        self.sink.end();
        Ok(())
    }

    /// A DOCTYPE: its internal subset's general entities with plain replacement text are kept;
    /// the rest of the subset is skipped as declarations.
    fn doctype(&mut self) -> Result<(), XmlError> {
        if self.root_seen {
            return self.err("DOCTYPE after the root element");
        }
        self.i += 9;
        loop {
            match self.s.get(self.i) {
                None => return self.err("unclosed DOCTYPE"),
                Some(b'>') => {
                    self.i += 1;
                    return Ok(());
                }
                Some(&q @ (b'"' | b'\'')) => {
                    self.i += 1;
                    match self.s[self.i..].iter().position(|&c| c == q) {
                        Some(k) => self.i += k + 1,
                        None => return self.err("unclosed DOCTYPE literal"),
                    }
                }
                Some(b'[') => {
                    self.i += 1;
                    self.subset()?;
                }
                Some(_) => self.i += 1,
            }
        }
    }

    fn subset(&mut self) -> Result<(), XmlError> {
        loop {
            self.skip_ws();
            if self.i >= self.s.len() {
                return self.err("unclosed internal subset");
            }
            if self.s[self.i] == b']' {
                self.i += 1;
                return Ok(());
            }
            if self.starts(b"<!--") {
                match self.find(b"-->") {
                    Some(e) => self.i = e + 3,
                    None => return self.err("unclosed comment"),
                }
            } else if self.starts(b"<?") {
                self.pi()?;
            } else if self.starts(b"<!ENTITY") {
                self.i += 8;
                if !self.skip_ws() {
                    return self.err("expected white space in ENTITY");
                }
                let parameter = self.s.get(self.i) == Some(&b'%');
                if parameter {
                    self.i += 1;
                    self.skip_ws();
                }
                let name = self.name()?;
                self.skip_ws();
                let value = match self.s.get(self.i) {
                    Some(&q @ (b'"' | b'\'')) => {
                        self.i += 1;
                        let Some(end) = self.text[self.i..].find(char::from(q)).map(|k| self.i + k) else {
                            return self.err("unclosed entity value");
                        };
                        let mut v = String::new();
                        // XML 1.0 4.5: character references are expanded in an entity value,
                        // general entity references only where the entity is used (not supported).
                        while self.i < end {
                            if self.starts(b"&#") {
                                self.reference(&mut v)?;
                            } else if self.s[self.i] == b'&' {
                                return self.err("entity reference inside an entity value");
                            } else {
                                let ch = self.text[self.i..].chars().next().expect("in bounds");
                                v.push(ch);
                                self.i += ch.len_utf8();
                            }
                        }
                        self.i = end + 1;
                        Some(v)
                    }
                    _ => None,
                };
                let Some(close) = self.find(b">") else { return self.err("unclosed ENTITY") };
                self.i = close + 1;
                if let Some(v) = value
                    && !parameter
                {
                    // XML 1.0 4.2: the first declaration of an entity binds it.
                    self.entities.entry(name).or_insert_with(|| {
                        let units = v.encode_utf16().count();
                        (v, units)
                    });
                }
            } else if self.starts(b"<!") {
                self.i += 2;
                loop {
                    match self.s.get(self.i) {
                        None => return self.err("unclosed declaration"),
                        Some(b'>') => {
                            self.i += 1;
                            break;
                        }
                        Some(&q @ (b'"' | b'\'')) => {
                            self.i += 1;
                            match self.s[self.i..].iter().position(|&c| c == q) {
                                Some(k) => self.i += k + 1,
                                None => return self.err("unclosed literal"),
                            }
                        }
                        Some(_) => self.i += 1,
                    }
                }
            } else if self.s[self.i] == b'%' {
                match self.find(b";") {
                    Some(e) => self.i = e + 1,
                    None => return self.err("bad parameter entity reference"),
                }
            } else {
                return self.err("unexpected text in the internal subset");
            }
        }
    }
}

/// Characters XML 1.0 allows in a document.
fn is_xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..)
}

fn normalise_newlines(s: &str) -> std::borrow::Cow<'_, str> {
    if !s.contains('\r') {
        return s.into();
    }
    s.replace("\r\n", "\n").replace('\r', "\n").into()
}

/// The element's name as selectors compare it: the local name (after the prefix), lower-cased;
/// with `qualified`, the whole name lower-cased.
fn element_name(doc: &mut Document, raw: &str, qualified: bool) -> Name {
    let local = if qualified { raw } else { raw.split_once(':').map_or(raw, |(_, local)| local) };
    let local = if local.is_empty() { raw } else { local };
    let lower = local.to_ascii_lowercase();
    match T::of(&lower) {
        T::Other => Name::arena(doc.push_str(&lower)),
        t => Name::Known(t),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::html::Kind;

    fn first(doc: &Document, name: &str) -> NodeId {
        doc.descendants(DOCUMENT).find(|&n| doc.name(n) == name).unwrap_or_else(|| panic!("no {name}"))
    }

    #[test]
    fn names_text_and_attributes() {
        let doc = Document::parse_xml(
            "<?xml version=\"1.0\"?>\r\n<!-- c --><rss xmlns:t=\"u\"><Item Name=\"N\" v=\"a\tb\r\nc &amp; d\"><t:attr name=\"x\"/>a<![CDATA[<b>&amp;]]>b<!--n--><?pi x?>&#233;&#x20AC;&lt;\r\nz</Item></rss>",
        )
        .unwrap();
        let item = first(&doc, "item");
        assert!(doc.is_xml(item));
        assert_eq!(doc.attr(item, "Name"), Some("N"));
        assert_eq!(doc.attr(item, "name"), None);
        assert_eq!(doc.attr(item, "v"), Some("a\tb\nc & d"));
        assert_eq!(doc.attr(first(&doc, "attr"), "name"), Some("x"));
        assert_eq!(doc.text(item), "a<b>&amp;bé€<\nz");
        assert!(matches!(doc.kind(doc.first_child(DOCUMENT).unwrap()), Kind::Comment(" c ")));
    }

    #[test]
    fn internal_subset_entities() {
        let doc = Document::parse_xml("<!DOCTYPE r [<!ELEMENT r ANY><!ENTITY nbsp \"&#160;\"><!ENTITY s 'S'><!ENTITY % p \"x\"> %p; ]><r>a&nbsp;b&s;</r>").unwrap();
        assert_eq!(doc.text(first(&doc, "r")), "a\u{a0}bS");
        assert!(
            Document::parse_xml("<!DOCTYPE rss PUBLIC \"-//N//DTD RSS 0.91//EN\" \"http://x/rss-0.91.dtd\"><rss/>")
                .is_ok()
        );
    }

    #[test]
    fn nesting_up_to_the_cap() {
        let nest = |n: usize| format!("{}x{}", "<e>".repeat(n), "</e>".repeat(n));
        let doc = Document::parse_xml(&nest(MAX_DEPTH)).unwrap();
        assert_eq!(doc.text(first(&doc, "e")), "x");
        let err = Document::parse_xml(&nest(MAX_DEPTH + 1)).unwrap_err();
        assert_eq!((err.what, err.at), ("elements nested too deeply", 3 * MAX_DEPTH));
        let empty_at_the_cap = format!("{}<f/>{}", "<e>".repeat(MAX_DEPTH), "</e>".repeat(MAX_DEPTH));
        assert!(Document::parse_xml(&empty_at_the_cap).is_err());
    }

    fn with_entity(value: &str, refs: usize) -> String {
        format!("<!DOCTYPE r [<!ENTITY v \"{value}\">]><r a=\"&v;\">{}</r>", "&v;".repeat(refs))
    }

    #[test]
    fn text_from_entities_up_to_the_cap() {
        // One reference in the attribute, the rest in the text.
        let value = "x".repeat(10_000);
        let doc = Document::parse_xml(&with_entity(&value, MAX_FROM_ENTITIES / 10_000 - 1)).unwrap();
        assert_eq!(doc.text(first(&doc, "r")).len(), MAX_FROM_ENTITIES - 10_000);
        let err = Document::parse_xml(&with_entity(&value, MAX_FROM_ENTITIES / 10_000)).unwrap_err();
        assert_eq!(err.what, "entities expand to too much text");
        // Counted in UTF-16 code units: a character outside the BMP is two.
        let wide = "\u{1F600}".repeat(5_000);
        assert!(Document::parse_xml(&with_entity(&wide, MAX_FROM_ENTITIES / 10_000 - 1)).is_ok());
        assert!(Document::parse_xml(&with_entity(&wide, MAX_FROM_ENTITIES / 10_000)).is_err());
        // Predefined entities and character references are not counted.
        let plain = format!("<r>{}</r>", "&amp;&#120;".repeat(MAX_FROM_ENTITIES / 2 + 1));
        assert!(Document::parse_xml(&plain).is_ok());
    }

    #[test]
    fn many_entities() {
        let n = 50_000;
        let decls: String = (0..n).map(|k| format!("<!ENTITY e{k} \"{k},\">")).collect();
        let refs: String = (0..n).rev().map(|k| format!("&e{k};")).collect();
        let doc = Document::parse_xml(&format!("<!DOCTYPE r [{decls}<!ENTITY e0 \"later\">]><r>{refs}</r>")).unwrap();
        let text = doc.text(first(&doc, "r"));
        assert!(text.starts_with(&format!("{},", n - 1)) && text.ends_with(",1,0,"), "{}", &text[text.len() - 20..]);
    }

    #[test]
    fn many_attributes() {
        let attrs: String = (0..5_000).map(|k| format!(" a{k}=\"{k}\"")).collect();
        let doc = Document::parse_xml(&format!("<r{attrs}/>")).unwrap();
        assert_eq!(doc.attr(first(&doc, "r"), "a4999"), Some("4999"));
        for dup in ["a0", "a15", "a16", "a4999"] {
            let err = Document::parse_xml(&format!("<r{attrs} {dup}=\"x\"/>")).unwrap_err();
            assert_eq!(err.what, "duplicate attribute", "{dup}");
        }
        assert!(Document::parse_xml(&format!("<r><s{attrs}/><s{attrs}/></r>")).is_ok());
    }

    #[test]
    fn not_well_formed() {
        for bad in [
            "",
            "   ",
            "garbage",
            "<r>a & b</r>",
            "<r>a&nbsp;b</r>",
            "<r>&#1;</r>",
            "<r><a></b></r>",
            "<r><a></r>",
            "<r>",
            "<r></r>x",
            "<r></r><r></r>",
            " <?xml version=\"1.0\"?><r/>",
            "<r a=\"1\" a=\"2\"/>",
            "<r a=1/>",
            "<r a=\"<\"/>",
            "<r>]]></r>",
            "<r><!-- a -- b --></r>",
            "<!DOCTYPE html><html><head><link rel=\"x\"></head></html>",
        ] {
            assert!(Document::parse_xml(bad).is_err(), "{bad:?} was read");
        }
    }

    #[test]
    fn raw_control_characters_are_text() {
        let doc = Document::parse_xml("<r a=\"x\u{1}\">a\u{1}b<![CDATA[\u{2}]]></r>").unwrap();
        let r = first(&doc, "r");
        assert_eq!(doc.text(r), "a\u{1}b\u{2}");
        assert_eq!(doc.attr(r, "a"), Some("x\u{1}"));
    }

    #[test]
    fn white_space_around_the_root_and_a_default_namespace() {
        let doc =
            Document::parse_xml("\n<rss xmlns=\"http://e/\">\n<channel><item>i</item></channel></rss>\n<!-- end -->\n")
                .unwrap();
        assert_eq!(doc.text(first(&doc, "item")), "i");
    }

    #[test]
    fn selectors_on_xml() {
        use crate::css::Selector;
        let doc = Document::parse_xml("<rss><channel><item><pubDate>d</pubDate><torznab:attr name=\"seeders\" value=\"5\"/><x Name=\"N\"/></item></channel></rss>").unwrap();
        let found =
            |sel: &str| Selector::new(sel).unwrap().select_first(&doc, DOCUMENT).map(|n| doc.name(n).to_string());
        assert_eq!(found("rss > channel > item").as_deref(), Some("item"));
        for s in ["pubdate", "pubDate", "PUBDATE"] {
            assert_eq!(found(s).as_deref(), Some("pubdate"), "{s}");
        }
        assert_eq!(found("attr").as_deref(), Some("attr"));
        assert_eq!(found("torznab\\:attr"), None);
        assert_eq!(found("torznab"), None);
        assert_eq!(found("[name=seeders]").as_deref(), Some("attr"));
        assert_eq!(found("[NAME=seeders]"), None);
        assert_eq!(found("[Name=N]").as_deref(), Some("x"));
        assert_eq!(found("[name=N]"), None);
    }
}
