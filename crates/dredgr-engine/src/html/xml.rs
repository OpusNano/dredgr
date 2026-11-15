//! XML documents (definitions' `response: type: xml`), read into the same arena [`Document`] as
//! HTML pages so that the CSS selectors, the row walk and the field rules work on both
//! unchanged (D-120).
//!
//! A strict, non-validating reader of XML 1.0: elements, attributes, text, CDATA sections,
//! comments, the five predefined entities, character references, and the general entities a
//! DOCTYPE's internal subset declares as plain text. Processing instructions, the XML
//! declaration and the DOCTYPE are read and dropped. A document that is not well-formed is an
//! error ([`XmlError`]): Prowlarr fails the search on each such page `dredgrprobexml` tried (a
//! bare `&`, an HTML entity, an HTML page, a truncated or mismatched document, text after the
//! root, white space before the declaration, an empty body).
//!
//! What selectors and fields see, as observed in Prowlarr 2.7.0 (`dredgrprobexml`, 2026-11-15):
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
//! Well-formed documents Prowlarr fails on are read (`verify/EXPLAINED.toml`): one starting with a
//! byte order mark (the search strips it before any parser) and one whose DOCTYPE has an internal
//! subset (Prowlarr fails even when the subset declares nothing the page uses; a DOCTYPE with
//! only a public id, as RSS 0.91's, it reads).

use super::{DOCUMENT, Document, Name, NodeData, NodeId, Ns, Span};
use super::tree::T;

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
/// (`torznab:attr`, `media:title`): for readers that must tell namespaces apart (Torznab feeds,
/// [`crate::newznab`]) rather than match selectors.
pub(super) fn parse_named(text: &str, qualified: bool) -> Result<Document, XmlError> {
    let mut r = Reader { s: text.as_bytes(), text, i: 0, doc: Document::with_capacity(text.len()), open: Vec::new(), entities: Vec::new(), root_seen: false, qualified };
    r.run()?;
    Ok(r.doc)
}

struct Reader<'a> {
    s: &'a [u8],
    text: &'a str,
    i: usize,
    doc: Document,
    /// Open elements: node and the name as written (for the end tag's check).
    open: Vec<(NodeId, &'a str)>,
    /// General entities of the internal subset: name and replacement text.
    entities: Vec<(&'a str, String)>,
    root_seen: bool,
    /// Names keep their prefix ([`parse_named`]).
    qualified: bool,
}

#[inline]
fn is_name_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_' || c == b':' || c >= 0x80
}

#[inline]
fn is_name_char(c: u8) -> bool {
    is_name_start(c) || c.is_ascii_digit() || c == b'-' || c == b'.'
}

#[inline]
fn is_ws(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r')
}

impl<'a> Reader<'a> {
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
        self.i += 1;
        while self.s.get(self.i).copied().is_some_and(is_name_char) {
            self.i += 1;
        }
        Ok(&self.text[from..self.i])
    }

    fn parent(&self) -> NodeId {
        self.open.last().map_or(DOCUMENT, |&(id, _)| id)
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
        self.doc.index();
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
        let text = normalise_newlines(&self.text[self.i..end]);
        let span = self.doc.push_str(&text);
        let parent = self.parent();
        self.doc.push_child(parent, NodeData::Comment(span));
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
        self.push_text(&normalise_newlines(raw));
        self.i = end + 3;
        Ok(())
    }

    /// Text up to the next `<`: entities decoded, line ends normalised. Outside the root element
    /// only white space may stand.
    fn text_run(&mut self) -> Result<(), XmlError> {
        let from = self.i;
        let end = self.s[from..].iter().position(|&c| c == b'<').map_or(self.s.len(), |k| from + k);
        if self.open.is_empty() {
            if self.s[from..end].iter().all(|&c| is_ws(c)) {
                self.i = end;
                return Ok(());
            }
            return self.err("text outside the root element");
        }
        let mut out = String::with_capacity(end - from);
        self.decode(end, &mut out, false)?;
        self.push_text(&out);
        Ok(())
    }

    /// Decode from the cursor up to `end` into `out`: references and line ends.
    fn decode(&mut self, end: usize, out: &mut String, attr: bool) -> Result<(), XmlError> {
        let mut plain = self.i;
        while self.i < end {
            let c = self.s[self.i];
            match c {
                b'&' => {
                    out.push_str(&self.text[plain..self.i]);
                    self.reference(out)?;
                    plain = self.i;
                }
                b'\r' => {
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
        out.push_str(&self.text[plain..end]);
        Ok(())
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
            let ch = u32::from_str_radix(digits, if hex { 16 } else { 10 }).ok().and_then(char::from_u32).filter(|&c| is_xml_char(c));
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
                _ => match self.entities.iter().find(|(n, _)| *n == name) {
                    Some((_, v)) => {
                        // Replacement text as declared (character references expanded).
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

    /// Append text to the open element, joined with text just before it (a CDATA section and the
    /// text around it are one run, as `textContent` reads them).
    fn push_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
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

    fn start_tag(&mut self) -> Result<(), XmlError> {
        if self.open.is_empty() && self.root_seen {
            return self.err("a second root element");
        }
        self.i += 1;
        let raw = self.name()?;
        let first = self.doc.attrs.len() as u32;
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
            let Some(end) = self.s[self.i..].iter().position(|&c| c == q).map(|k| self.i + k) else { return self.err("unclosed attribute value") };
            let mut value = String::with_capacity(end - self.i);
            self.decode(end, &mut value, true)?;
            self.i = end + 1;
            if self.doc.attrs[first as usize..].iter().any(|[n, _]| self.doc.str(*n) == name) {
                return self.err("duplicate attribute");
            }
            let n = self.doc.push_str(name);
            let v = self.doc.push_str(&value);
            self.doc.attrs.push([n, v]);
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
        let count = self.doc.attrs.len() as u32 - first;
        let name = element_name(&mut self.doc, raw, self.qualified);
        let parent = self.parent();
        let id = self.doc.push_child(parent, NodeData::Element { name, ns: Ns::Xml, attrs: (first, count) });
        self.root_seen = true;
        if !empty {
            self.open.push((id, raw));
        }
        Ok(())
    }

    fn end_tag(&mut self) -> Result<(), XmlError> {
        self.i += 2;
        let name = self.name()?;
        self.skip_ws();
        if self.s.get(self.i) != Some(&b'>') {
            return self.err("expected `>` to end an end tag");
        }
        match self.open.last() {
            Some(&(_, open)) if open == name => {}
            _ => return self.err("end tag does not match the open element"),
        }
        self.i += 1;
        self.open.pop();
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
                        let Some(end) = self.s[self.i..].iter().position(|&c| c == q).map(|k| self.i + k) else { return self.err("unclosed entity value") };
                        let mut v = String::new();
                        // Character references are expanded in the entity value; general entity
                        // references stay as written (expanded when used: not supported).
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
                    // An external entity (SYSTEM or PUBLIC): never fetched.
                    _ => None,
                };
                let Some(close) = self.find(b">") else { return self.err("unclosed ENTITY") };
                self.i = close + 1;
                if let Some(v) = value
                    && !parameter
                    && !self.entities.iter().any(|(n, _)| *n == name)
                {
                    self.entities.push((name, v));
                }
            } else if self.starts(b"<!") {
                // ELEMENT, ATTLIST, NOTATION: skipped, quoted parts included.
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
                // A parameter entity reference: skipped.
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
        assert!(Document::parse_xml("<!DOCTYPE rss PUBLIC \"-//N//DTD RSS 0.91//EN\" \"http://x/rss-0.91.dtd\"><rss/>").is_ok());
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
        let doc = Document::parse_xml("\n<rss xmlns=\"http://e/\">\n<channel><item>i</item></channel></rss>\n<!-- end -->\n").unwrap();
        assert_eq!(doc.text(first(&doc, "item")), "i");
    }

    #[test]
    fn selectors_on_xml() {
        use crate::css::Selector;
        let doc = Document::parse_xml("<rss><channel><item><pubDate>d</pubDate><torznab:attr name=\"seeders\" value=\"5\"/><x Name=\"N\"/></item></channel></rss>").unwrap();
        let found = |sel: &str| Selector::new(sel).unwrap().select_first(&doc, DOCUMENT).map(|n| doc.name(n).to_string());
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
