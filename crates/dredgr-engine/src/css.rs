//! CSS selectors over [`crate::html::Document`], compiled once.
//!
//! The subset is what the definition corpus uses (surveyed 2026-11-11 over 6,595 selectors in an
//! HTML context): type, universal, `#id`, `.class`, attribute selectors with `=`, `^=`, `$=`,
//! `*=`, `~=`, `|=` and the non-standard `!=` (present and different, or absent), the combinators
//! descendant, `>`, `+`, `~`, selector lists, and the pseudo-classes `:nth-child()`,
//! `:nth-last-child()`, `:nth-of-type()`, `:nth-last-of-type()` (with `an+b`, `odd`, `even`),
//! `:first-child`, `:last-child`, `:only-child`, `:first-of-type`, `:last-of-type`, `:root`,
//! `:scope`, `:empty`, `:not()`, `:has()` (relative selectors) and the non-standard
//! `:contains("text")` (the element's text holds the text, case-sensitive). Anything else is a
//! compile error, never silently ignored.
//!
//! Queries have the DOM's `querySelector` meaning: a selector is matched against whole-document
//! structure, and only descendants of the context node are candidates. `:scope` is the context
//! element (the document's root element when the context is the document).

use std::fmt;

use crate::html::tokenizer::eq_short;
use crate::html::{DOCUMENT, Document, ElementName, NodeId};

/// A compiled selector list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selector {
    list: Vec<Complex>,
    /// The element name every match has, when all complex selectors of the list name the same
    /// one for their subject: a cheap test before the full match.
    subject: Option<ElementName>,
}

/// One complex selector, stored right to left: `steps[0]` is the subject, and each later step
/// is reached from the one before it through that step's combinator.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Complex {
    subject: Compound,
    steps: Vec<(Combinator, Compound)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Combinator {
    /// `a b`: some ancestor.
    Descendant,
    /// `a > b`: the parent.
    Child,
    /// `a + b`: the element sibling right before.
    Adjacent,
    /// `a ~ b`: some element sibling before.
    Sibling,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Compound {
    /// Lower-case element name; `None` is `*`.
    tag: Option<ElementName>,
    simple: Vec<Simple>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Simple {
    Id(String),
    Class(String),
    /// `name` lower-cased (HTML pages compare names ignoring case); `written`, the name as
    /// written when that differs, for XML documents, which compare names exactly.
    Attr {
        name: String,
        written: Option<Box<str>>,
        op: AttrOp,
        value: String,
        ignore_case: bool,
    },
    Nth {
        a: i32,
        b: i32,
        last: bool,
        of_type: bool,
    },
    Root,
    Scope,
    Empty,
    Not(Selector),
    /// Relative selectors, each with `:scope` as its leftmost compound.
    Has(Vec<Complex>),
    Contains(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttrOp {
    Exists,
    Equals,
    Prefix,
    Suffix,
    Substring,
    Word,
    DashPrefix,
    NotEqual,
}

/// Why a selector does not compile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectorError(pub String);

impl fmt::Display for SelectorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SelectorError {}

/// A selector's parts, left to right, for tools that build pages a selector matches (the corpus
/// page generator of `cargo xtask corpus`); the engine itself does not use them.
pub mod shape {
    pub use super::{AttrOp, Combinator};

    /// One complex selector: its compounds left to right, each with the combinator that leads
    /// to it from the one before (the first one's is `Descendant`). A relative selector of
    /// `:has()` starts with a compound holding only [`Part::Scope`].
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Complex {
        pub compounds: Vec<(Combinator, Compound)>,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Compound {
        /// Lower-case element name; `None` is `*`.
        pub tag: Option<String>,
        pub parts: Vec<Part>,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum Part {
        Id(String),
        Class(String),
        Attr {
            name: String,
            op: AttrOp,
            value: String,
            ignore_case: bool,
        },
        /// `:nth-child(an+b)` and its kin; `:first-child` is `a = 0, b = 1`.
        Nth {
            a: i32,
            b: i32,
            last: bool,
            of_type: bool,
        },
        Root,
        Scope,
        Empty,
        Not(Vec<Complex>),
        Has(Vec<Complex>),
        Contains(String),
    }
}

impl Selector {
    /// The complex selectors of the list, as [`shape`] describes them.
    pub fn shape(&self) -> Vec<shape::Complex> {
        self.list.iter().map(Complex::shape).collect()
    }
}

impl Complex {
    fn shape(&self) -> shape::Complex {
        let mut compounds = Vec::with_capacity(self.steps.len() + 1);
        let mut comb = Combinator::Descendant;
        for (c, compound) in self.steps.iter().rev() {
            compounds.push((comb, compound.shape()));
            comb = *c;
        }
        compounds.push((comb, self.subject.shape()));
        shape::Complex { compounds }
    }
}

impl Compound {
    fn shape(&self) -> shape::Compound {
        let parts = self
            .simple
            .iter()
            .map(|s| match s {
                Simple::Id(v) => shape::Part::Id(v.clone()),
                Simple::Class(v) => shape::Part::Class(v.clone()),
                Simple::Attr { name, op, value, ignore_case, .. } => {
                    shape::Part::Attr { name: name.clone(), op: *op, value: value.clone(), ignore_case: *ignore_case }
                }
                Simple::Nth { a, b, last, of_type } => {
                    shape::Part::Nth { a: *a, b: *b, last: *last, of_type: *of_type }
                }
                Simple::Root => shape::Part::Root,
                Simple::Scope => shape::Part::Scope,
                Simple::Empty => shape::Part::Empty,
                Simple::Not(sel) => shape::Part::Not(sel.shape()),
                Simple::Has(rels) => shape::Part::Has(rels.iter().map(Complex::shape).collect()),
                Simple::Contains(t) => shape::Part::Contains(t.clone()),
            })
            .collect();
        shape::Compound { tag: self.tag.as_ref().map(|t| t.as_str().to_string()), parts }
    }
}

impl Selector {
    pub fn new(text: &str) -> Result<Selector, SelectorError> {
        let mut p = Parser { s: text.as_bytes(), text, i: 0, depth: 0 };
        let sel = p.list(false)?;
        p.ws();
        if p.i < p.s.len() {
            return Err(p.err("unexpected text"));
        }
        Ok(sel)
    }

    /// Whether `el` matches, with `scope` as the `:scope` element.
    pub fn matches(&self, doc: &Document, el: NodeId, scope: NodeId) -> bool {
        self.list.iter().any(|c| c.matches(doc, el, scope))
    }

    /// The first descendant of `context` in document order that matches.
    pub fn select_first(&self, doc: &Document, context: NodeId) -> Option<NodeId> {
        let scope = scope_of(doc, context);
        doc.descendants(context).find(|&el| self.matches_fast(doc, el, scope))
    }

    /// Every descendant of `context` that matches, in document order.
    pub fn select_all(&self, doc: &Document, context: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        self.select_all_into(doc, context, &mut out);
        out
    }

    /// [`Selector::select_all`] appended to `out`.
    pub fn select_all_into(&self, doc: &Document, context: NodeId, out: &mut Vec<NodeId>) {
        let scope = scope_of(doc, context);
        out.extend(doc.descendants(context).filter(|&el| self.matches_fast(doc, el, scope)));
    }
}

/// Several selectors answered by one walk of an element and its descendants, each finding its
/// first match in document order (as [`select_first_each`]), built once for a page's rows: each
/// candidate is tested only against the selectors whose subject can have its name. It holds its
/// own copies of the selectors, so it can be built once with a definition.
#[derive(Clone, Debug, Default)]
pub struct FirstEach {
    sels: Vec<Selector>,
    /// Per tag id, the selectors (bit k: selector k) that can match an element with it; one
    /// without a subject name is in every entry. Empty when there are more than 64 selectors.
    by_tag: Vec<u64>,
    /// The selectors whose every match has a class word (bit k), and per selector that word
    /// (empty for the others): a candidate's `class` is read once, and only the selectors whose
    /// word it holds are matched (instead of each selector reading and splitting it).
    needs_class: u64,
    class_of: Vec<Box<[u8]>>,
}

impl FirstEach {
    pub fn new(sels: &[&Selector]) -> FirstEach {
        let mut by_tag = Vec::new();
        let (mut needs_class, mut class_of) = (0u64, Vec::new());
        if !sels.is_empty() && sels.len() <= 64 {
            by_tag = vec![0u64; crate::html::TAG_COUNT];
            for (k, s) in sels.iter().enumerate() {
                match &s.subject {
                    Some(name) => by_tag[name.tag_index()] |= 1 << k,
                    None => by_tag.iter_mut().for_each(|m| *m |= 1 << k),
                }
                let word = s.subject_class();
                if word.is_some() {
                    needs_class |= 1 << k;
                }
                class_of.push(Box::from(word.unwrap_or_default()));
            }
        }
        FirstEach { sels: sels.iter().map(|&s| s.clone()).collect(), by_tag, needs_class, class_of }
    }

    pub fn is_empty(&self) -> bool {
        self.sels.is_empty()
    }

    /// Per selector, its first match among `el` and its descendants.
    pub fn run(&self, doc: &Document, el: NodeId, out: &mut Vec<Option<NodeId>>) {
        if self.by_tag.is_empty() {
            let sels: Vec<&Selector> = self.sels.iter().collect();
            return select_first_each(&sels, doc, el, out);
        }
        let n = self.sels.len();
        out.clear();
        out.resize(n, None);
        let mut pending: u64 = if n == 64 { u64::MAX } else { (1u64 << n) - 1 };
        for cand in std::iter::once(el).chain(doc.descendants(el)) {
            let Some(tag) = doc.tag_index(cand) else { continue };
            let mut m = self.by_tag[tag] & pending;
            let classed = m & self.needs_class;
            if classed != 0 {
                m = (m & !classed) | self.with_class(doc, cand, classed);
            }
            while m != 0 {
                let k = m.trailing_zeros() as usize;
                m &= m - 1;
                if self.sels[k].matches(doc, cand, el) {
                    out[k] = Some(cand);
                    pending &= !(1u64 << k);
                }
            }
            if pending == 0 {
                return;
            }
        }
    }
}

impl FirstEach {
    /// Of the selectors in `mask` (all in `needs_class`), those whose class word the
    /// candidate's `class` holds, compared as [`Simple::Class`] compares (the same lookup, the
    /// same split, the same byte compare).
    #[inline]
    fn with_class(&self, doc: &Document, cand: NodeId, mask: u64) -> u64 {
        let Some(value) = doc.attr_lower(cand, "class") else { return 0 };
        let mut found = 0u64;
        for w in value.as_bytes().split(|&b| is_class_space(b)).filter(|w| !w.is_empty()) {
            let mut left = mask & !found;
            while left != 0 {
                let k = left.trailing_zeros() as usize;
                left &= left - 1;
                if eq_short(w, &self.class_of[k]) {
                    found |= 1 << k;
                }
            }
            if found == mask {
                break;
            }
        }
        found
    }
}

/// For each selector, the first element in document order among `el` and what is below it that
/// matches, with `el` as `:scope`: what a field selector finds from a row (`el` itself when it
/// matches). One walk answers all of them.
pub fn select_first_each(sels: &[&Selector], doc: &Document, el: NodeId, out: &mut Vec<Option<NodeId>>) {
    out.clear();
    out.resize(sels.len(), None);
    let mut pending = sels.len();
    for cand in std::iter::once(el).chain(doc.descendants(el)) {
        for (hit, sel) in out.iter_mut().zip(sels) {
            if hit.is_none() && sel.matches_fast(doc, cand, el) {
                *hit = Some(cand);
                pending -= 1;
            }
        }
        if pending == 0 {
            return;
        }
    }
}

impl Selector {
    fn from_list(list: Vec<Complex>) -> Selector {
        let first = list.first().and_then(|c| c.subject.tag.clone());
        let subject = first.filter(|t| list.iter().all(|c| c.subject.tag.as_ref() == Some(t)));
        Selector { list, subject }
    }

    /// A class word every match of this selector has: one of the subject's `.class` words,
    /// when each complex selector of the list names it for its subject.
    fn subject_class(&self) -> Option<&[u8]> {
        let first = self.list.first()?.subject.simple.iter().find_map(|s| match s {
            Simple::Class(c) => Some(c.as_bytes()),
            _ => None,
        })?;
        self.list
            .iter()
            .all(|c| c.subject.simple.iter().any(|s| matches!(s, Simple::Class(w) if w.as_bytes() == first)))
            .then_some(first)
    }

    /// [`Selector::matches`], with the subject's name tested first.
    #[inline]
    fn matches_fast(&self, doc: &Document, el: NodeId, scope: NodeId) -> bool {
        self.subject.as_ref().is_none_or(|t| doc.has_name(el, t)) && self.matches(doc, el, scope)
    }
}

fn scope_of(doc: &Document, context: NodeId) -> NodeId {
    if context == DOCUMENT { doc.root_element().unwrap_or(DOCUMENT) } else { context }
}

impl Complex {
    fn matches(&self, doc: &Document, el: NodeId, scope: NodeId) -> bool {
        self.subject.matches(doc, el, scope) && self.match_steps(doc, el, 0, scope)
    }

    /// Whether the steps from `k` on can be satisfied starting from `el`, which matched the
    /// compound before step `k`. Backtracks over the ancestor and sibling choices.
    fn match_steps(&self, doc: &Document, el: NodeId, k: usize, scope: NodeId) -> bool {
        let Some((comb, compound)) = self.steps.get(k) else { return true };
        let try_one = |cand: NodeId| compound.matches(doc, cand, scope) && self.match_steps(doc, cand, k + 1, scope);
        match comb {
            Combinator::Child => doc.parent_element(el).is_some_and(try_one),
            Combinator::Descendant => {
                let mut cur = doc.parent_element(el);
                while let Some(p) = cur {
                    if try_one(p) {
                        return true;
                    }
                    cur = doc.parent_element(p);
                }
                false
            }
            Combinator::Adjacent => doc.preceding_elements(el).next().is_some_and(try_one),
            Combinator::Sibling => doc.preceding_elements(el).any(try_one),
        }
    }
}

impl Compound {
    fn matches(&self, doc: &Document, el: NodeId, scope: NodeId) -> bool {
        if !doc.is_element(el) {
            return false;
        }
        if let Some(tag) = &self.tag
            && !doc.has_name(el, tag)
        {
            return false;
        }
        self.simple.iter().all(|s| s.matches(doc, el, scope))
    }
}

impl Simple {
    fn matches(&self, doc: &Document, el: NodeId, scope: NodeId) -> bool {
        match self {
            Simple::Id(id) => doc.attr_lower(el, "id") == Some(id.as_str()),
            Simple::Class(c) => doc.attr_lower(el, "class").is_some_and(|v| has_word(v.as_bytes(), c.as_bytes())),
            Simple::Attr { name, written, op, value, ignore_case } => {
                let have = match written {
                    Some(w) if doc.is_xml(el) => doc.attr(el, w),
                    _ => doc.attr_lower(el, name),
                };
                let Some(have) = have else { return *op == AttrOp::NotEqual };
                let (have, value): (std::borrow::Cow<str>, std::borrow::Cow<str>) = if *ignore_case {
                    (have.to_lowercase().into(), value.to_lowercase().into())
                } else {
                    (have.into(), value.as_str().into())
                };
                match op {
                    AttrOp::Exists => true,
                    AttrOp::Equals => have == value,
                    // An empty value never matches these three, as in the CSS specification.
                    AttrOp::Prefix => {
                        !value.is_empty()
                            && have.len() >= value.len()
                            && eq_short(&have.as_bytes()[..value.len()], value.as_bytes())
                    }
                    AttrOp::Suffix => !value.is_empty() && have.ends_with(&*value),
                    AttrOp::Substring => !value.is_empty() && have.contains(&*value),
                    AttrOp::Word => !value.is_empty() && have.split_ascii_whitespace().any(|w| w == value),
                    AttrOp::DashPrefix => {
                        have == value || have.strip_prefix(&*value).is_some_and(|r| r.starts_with('-'))
                    }
                    AttrOp::NotEqual => have != value,
                }
            }
            Simple::Nth { a, b, last, of_type } => {
                let pos = if *of_type {
                    let count = if *last {
                        doc.following_elements(el).filter(|&s| doc.same_name(s, el)).count()
                    } else {
                        doc.preceding_elements(el).filter(|&s| doc.same_name(s, el)).count()
                    };
                    count as i64 + 1
                } else {
                    let (pos, total) = doc.elem_position(el);
                    if *last { i64::from(total - pos + 1) } else { i64::from(pos) }
                };
                nth_matches(i64::from(*a), i64::from(*b), pos)
            }
            Simple::Root => doc.parent(el) == Some(DOCUMENT),
            Simple::Scope => el == scope,
            Simple::Empty => doc.is_empty(el),
            Simple::Not(sel) => !sel.matches(doc, el, scope),
            Simple::Has(rels) => rels.iter().any(|rel| has_match(doc, el, rel)),
            Simple::Contains(text) => doc.text_contains(el, text),
        }
    }
}

/// Whether some element relative to `subject` matches the relative selector `rel`, whose
/// leftmost compound is `:scope` (the subject).
fn has_match(doc: &Document, subject: NodeId, rel: &Complex) -> bool {
    let sibling_first = matches!(rel.steps.last(), Some((Combinator::Adjacent | Combinator::Sibling, _)));
    if sibling_first {
        doc.following_elements(subject)
            .any(|s| rel.matches(doc, s, subject) || doc.descendants(s).any(|d| rel.matches(doc, d, subject)))
    } else {
        doc.descendants(subject).any(|d| rel.matches(doc, d, subject))
    }
}

/// Whether a whitespace-separated list (a `class` value) holds this word, compared inline.
#[inline]
fn has_word(list: &[u8], word: &[u8]) -> bool {
    list.split(|&b| is_class_space(b)).any(|w| !w.is_empty() && eq_short(w, word))
}

/// What separates the words of a `class` value (ASCII whitespace).
#[inline]
fn is_class_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b'\x0c')
}

/// Whether position `pos` (1-based) is `a*n + b` for some n >= 0.
fn nth_matches(a: i64, b: i64, pos: i64) -> bool {
    if a == 0 {
        return pos == b;
    }
    let diff = pos - b;
    diff % a == 0 && diff / a >= 0
}

/// The deepest `:not()` and `:has()` nesting a selector may have. Parsing and matching recurse
/// once per level, and definitions are downloaded input; no upstream definition nests more than
/// two.
pub const MAX_NESTING: usize = 32;

struct Parser<'a> {
    s: &'a [u8],
    text: &'a str,
    i: usize,
    /// `:not()` and `:has()` around the current position.
    depth: usize,
}

impl Parser<'_> {
    fn err(&self, what: &str) -> SelectorError {
        SelectorError(format!("{what} at {} in `{}`", self.i, self.text))
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn ws(&mut self) -> bool {
        let start = self.i;
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r' | b'\x0c')) {
            self.i += 1;
        }
        self.i > start
    }

    fn eat(&mut self, c: u8) -> bool {
        if self.peek() == Some(c) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    /// A comma-separated list of complex selectors, up to the end or a closing `)`.
    fn list(&mut self, relative: bool) -> Result<Selector, SelectorError> {
        let mut list = Vec::new();
        loop {
            self.ws();
            list.push(self.complex(relative)?);
            self.ws();
            if !self.eat(b',') {
                break;
            }
        }
        Ok(Selector::from_list(list))
    }

    fn combinator(&mut self) -> Option<Combinator> {
        match self.peek() {
            Some(b'>') => {
                self.i += 1;
                Some(Combinator::Child)
            }
            Some(b'+') => {
                self.i += 1;
                Some(Combinator::Adjacent)
            }
            Some(b'~') => {
                self.i += 1;
                Some(Combinator::Sibling)
            }
            _ => None,
        }
    }

    fn complex(&mut self, relative: bool) -> Result<Complex, SelectorError> {
        let mut parts: Vec<(Combinator, Compound)> = Vec::new();
        let mut pending = Combinator::Descendant;
        if relative {
            parts.push((Combinator::Descendant, Compound { tag: None, simple: vec![Simple::Scope] }));
            self.ws();
            if let Some(c) = self.combinator() {
                pending = c;
            }
            self.ws();
        }
        loop {
            let compound = self.compound()?;
            parts.push((pending, compound));
            let had_ws = self.ws();
            if let Some(c) = self.combinator() {
                pending = c;
                self.ws();
                continue;
            }
            match self.peek() {
                None | Some(b',' | b')') => break,
                _ if had_ws => pending = Combinator::Descendant,
                _ => return Err(self.err("expected a combinator")),
            }
        }
        let mut rev = parts.into_iter().rev();
        let (mut comb, subject) = rev.next().expect("at least one compound");
        let mut steps = Vec::new();
        for (c, compound) in rev {
            steps.push((comb, compound));
            comb = c;
        }
        Ok(Complex { subject, steps })
    }

    fn compound(&mut self) -> Result<Compound, SelectorError> {
        let mut out = Compound::default();
        let start = self.i;
        if self.eat(b'*') {
        } else if self.peek().is_some_and(is_ident_start) {
            out.tag = Some(ElementName::new(&self.ident()?.to_ascii_lowercase()));
        }
        loop {
            match self.peek() {
                Some(b'#') => {
                    self.i += 1;
                    out.simple.push(Simple::Id(self.ident()?));
                }
                Some(b'.') => {
                    self.i += 1;
                    out.simple.push(Simple::Class(self.ident()?));
                }
                Some(b'[') => {
                    self.i += 1;
                    out.simple.push(self.attribute()?);
                }
                Some(b':') => {
                    self.i += 1;
                    out.simple.push(self.pseudo()?);
                }
                // An element name after other simple selectors, with no combinator before it, joins
                // their compound, as Prowlarr reads puntotorrent's `_bluray` (its corpus page: the
                // `a` holding "1080" and no excluded word is found, the lone `a` without "1080" is
                // not). A second, different name is refused (not seen in any definition).
                Some(c) if is_ident_start(c) && self.i > start => {
                    let at = self.i;
                    let tag = ElementName::new(&self.ident()?.to_ascii_lowercase());
                    match &out.tag {
                        None => out.tag = Some(tag),
                        Some(t) if *t == tag => {}
                        Some(_) => {
                            self.i = at;
                            return Err(self.err("two element names in one compound"));
                        }
                    }
                }
                _ => break,
            }
        }
        if self.i == start {
            return Err(self.err("expected a selector"));
        }
        Ok(out)
    }

    fn attribute(&mut self) -> Result<Simple, SelectorError> {
        self.ws();
        let as_written = self.ident()?;
        let name = as_written.to_ascii_lowercase();
        let written = (name != as_written).then(|| as_written.into_boxed_str());
        self.ws();
        let op = match (self.peek(), self.s.get(self.i + 1).copied()) {
            (Some(b']'), _) => AttrOp::Exists,
            (Some(b'='), _) => AttrOp::Equals,
            (Some(b'^'), Some(b'=')) => AttrOp::Prefix,
            (Some(b'$'), Some(b'=')) => AttrOp::Suffix,
            (Some(b'*'), Some(b'=')) => AttrOp::Substring,
            (Some(b'~'), Some(b'=')) => AttrOp::Word,
            (Some(b'|'), Some(b'=')) => AttrOp::DashPrefix,
            (Some(b'!'), Some(b'=')) => AttrOp::NotEqual,
            _ => return Err(self.err("unknown attribute operator")),
        };
        let mut value = String::new();
        let mut ignore_case = false;
        if op != AttrOp::Exists {
            self.i += if op == AttrOp::Equals { 1 } else { 2 };
            self.ws();
            value = match self.peek() {
                Some(q @ (b'"' | b'\'')) => self.string(q)?,
                _ => self.ident()?,
            };
            self.ws();
            if matches!(self.peek(), Some(b'i' | b'I')) {
                self.i += 1;
                ignore_case = true;
                self.ws();
            }
        }
        if !self.eat(b']') {
            return Err(self.err("expected `]`"));
        }
        Ok(Simple::Attr { name, written, op, value, ignore_case })
    }

    fn pseudo(&mut self) -> Result<Simple, SelectorError> {
        let name = self.ident()?.to_ascii_lowercase();
        let nth = |a, b, last, of_type| Simple::Nth { a, b, last, of_type };
        let simple = match name.as_str() {
            "root" => Simple::Root,
            "scope" => Simple::Scope,
            "empty" => Simple::Empty,
            "first-child" => nth(0, 1, false, false),
            "last-child" => nth(0, 1, true, false),
            "first-of-type" => nth(0, 1, false, true),
            "last-of-type" => nth(0, 1, true, true),
            "only-child" => Simple::Not(Selector::from_list(vec![
                Complex { subject: Compound { tag: None, simple: vec![nth(1, 2, false, false)] }, steps: vec![] },
                Complex { subject: Compound { tag: None, simple: vec![nth(1, 2, true, false)] }, steps: vec![] },
            ])),
            "nth-child" | "nth-last-child" | "nth-of-type" | "nth-last-of-type" => {
                self.open()?;
                let (a, b) = self.an_plus_b()?;
                self.close()?;
                nth(a, b, name.contains("last"), name.ends_with("of-type"))
            }
            "not" => Simple::Not(self.nested(false)?),
            "has" => Simple::Has(self.nested(true)?.list),
            "contains" => {
                self.open()?;
                self.ws();
                let text = match self.peek() {
                    Some(q @ (b'"' | b'\'')) => self.string(q)?,
                    // Unquoted: up to `)`, with CSS escapes read as in a string (audionews'
                    // `td:contains(\00a0GB)` is a no-break space before `GB`).
                    _ => {
                        let mut out = String::new();
                        while let Some(c) = self.peek().filter(|&c| c != b')') {
                            if c == b'\\' {
                                self.i += 1;
                                self.escape(&mut out)?;
                            } else {
                                let ch = self.text[self.i..].chars().next().expect("char");
                                out.push(ch);
                                self.i += ch.len_utf8();
                            }
                        }
                        // CSS white space only: an escaped no-break space stays.
                        out.trim_matches([' ', '\t', '\n', '\r', '\x0c']).to_string()
                    }
                };
                self.close()?;
                Simple::Contains(text)
            }
            other => return Err(self.err(&format!("pseudo-class `:{other}` is not supported"))),
        };
        Ok(simple)
    }

    /// The bracketed selector list of `:not()` (`relative` false) or `:has()` (true).
    fn nested(&mut self, relative: bool) -> Result<Selector, SelectorError> {
        if self.depth == MAX_NESTING {
            return Err(self.err(&format!("more than {MAX_NESTING} nested `:not()` and `:has()`")));
        }
        self.open()?;
        self.depth += 1;
        let sel = self.list(relative);
        self.depth -= 1;
        let sel = sel?;
        self.close()?;
        Ok(sel)
    }

    fn open(&mut self) -> Result<(), SelectorError> {
        if self.eat(b'(') { Ok(()) } else { Err(self.err("expected `(`")) }
    }

    fn close(&mut self) -> Result<(), SelectorError> {
        self.ws();
        if self.eat(b')') { Ok(()) } else { Err(self.err("expected `)`")) }
    }

    /// `odd`, `even`, `5`, `-n+3`, `2n`, `+3n - 1`.
    fn an_plus_b(&mut self) -> Result<(i32, i32), SelectorError> {
        let start = self.i;
        while self.peek().is_some_and(|c| c != b')') {
            self.i += 1;
        }
        let inner = &self.text[start..self.i];
        if inner.split_whitespace().any(|w| w.eq_ignore_ascii_case("of")) {
            return Err(self.err("`of S` in :nth-child() is not supported"));
        }
        let raw: String = inner.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
        let bad = || self.err(&format!("bad nth expression `{raw}`"));
        match raw.as_str() {
            "odd" => return Ok((2, 1)),
            "even" => return Ok((2, 0)),
            _ => {}
        }
        let num = |t: &str| -> Option<i32> { t.strip_prefix('+').unwrap_or(t).parse().ok() };
        match raw.split_once('n') {
            None => Ok((0, num(&raw).ok_or_else(bad)?)),
            Some((a, b)) => {
                let a = match a {
                    "" | "+" => 1,
                    "-" => -1,
                    a => num(a).ok_or_else(bad)?,
                };
                let b = if b.is_empty() {
                    0
                } else if b.starts_with(['+', '-']) {
                    num(b).ok_or_else(bad)?
                } else {
                    return Err(bad());
                };
                Ok((a, b))
            }
        }
    }

    fn string(&mut self, quote: u8) -> Result<String, SelectorError> {
        self.i += 1;
        let mut out = String::new();
        loop {
            match self.peek() {
                None => return Err(self.err("unterminated string")),
                Some(c) if c == quote => {
                    self.i += 1;
                    return Ok(out);
                }
                Some(b'\\') => {
                    self.i += 1;
                    self.escape(&mut out)?;
                }
                Some(_) => {
                    let ch = self.text[self.i..].chars().next().expect("char");
                    out.push(ch);
                    self.i += ch.len_utf8();
                }
            }
        }
    }

    /// After a backslash: a hex escape (up to six digits and one optional space) or the next
    /// character as itself.
    fn escape(&mut self, out: &mut String) -> Result<(), SelectorError> {
        let start = self.i;
        while self.i - start < 6 && self.peek().is_some_and(|c| c.is_ascii_hexdigit()) {
            self.i += 1;
        }
        if self.i > start {
            let code = u32::from_str_radix(&self.text[start..self.i], 16).unwrap_or(0xFFFD);
            out.push(char::from_u32(code).filter(|&c| c != '\0').unwrap_or('\u{FFFD}'));
            if self.peek() == Some(b' ') {
                self.i += 1;
            }
            return Ok(());
        }
        let Some(ch) = self.text[self.i..].chars().next() else { return Err(self.err("escape at the end")) };
        out.push(ch);
        self.i += ch.len_utf8();
        Ok(())
    }

    fn ident(&mut self) -> Result<String, SelectorError> {
        let mut out = String::new();
        loop {
            match self.peek() {
                Some(b'\\') => {
                    self.i += 1;
                    self.escape(&mut out)?;
                }
                Some(c) if is_ident_char(c) => {
                    let ch = self.text[self.i..].chars().next().expect("char");
                    out.push(ch);
                    self.i += ch.len_utf8();
                }
                _ => break,
            }
        }
        if out.is_empty() || out == "-" {
            return Err(self.err("expected a name"));
        }
        Ok(out)
    }
}

fn is_ident_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_' || c == b'-' || c == b'\\' || c >= 0x80
}

fn is_ident_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'-' || c >= 0x80
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"<html><body>
<div id="main" class="box wide">
  <table class="torrents"><tr class="head"><td>Name</td><td>Size</td></tr>
    <tr id="tor_1"><td class="name"><a href="details.php?id=1">One</a></td><td>1 GB</td><td><a href="download.php?id=1">dl</a></td></tr>
    <tr id="tor_2"><td class="name"><a href="details.php?id=2">Two <b>HD</b></a></td><td>2 GB</td><td></td></tr>
    <tr id="tor_3"><td class="name"><a href="details.php?id=3" lang="en-US">Three</a></td><td>3 GB</td><td><a href="download.php?id=3">dl</a></td></tr>
  </table>
  <p class="error">Login failed: <span class="reason">bad</span></p>
  <p></p>
</div></body></html>"#;

    fn sel(doc: &Document, s: &str) -> Vec<String> {
        let compiled = Selector::new(s).unwrap_or_else(|e| panic!("{s}: {e}"));
        compiled
            .select_all(doc, DOCUMENT)
            .into_iter()
            .map(|n| match doc.attr(n, "id") {
                Some(id) => format!("{}#{id}", doc.name(n)),
                None => format!("{}:{}", doc.name(n), doc.text(n).trim()),
            })
            .collect()
    }

    #[test]
    fn first_each_equals_every_selector_on_every_element() {
        let page = PAGE.replace(
            "<p></p>",
            "<p></p><torrent class=\"x\">t</torrent><torrent>u</torrent><span class=\" \tx\n tab  y\x0c\">s</span>",
        );
        let doc = Document::parse(&page);
        let texts = [
            "a",
            "td.name > a",
            "a[href^=\"download\"]",
            "*",
            ".reason",
            "torrent",
            "torrent.x",
            "b",
            "tr#tor_2 td",
            "[lang|=en]",
            "td:nth-child(2)",
            "p:has(span)",
            "table",
            "a",
            "nosuch",
            "div *",
            "td.name",
            ".box.wide",
            ".wide.box",
            "div.wide",
            ".BOX",
            "p.error, div.box",
            "p.error, .box.error",
            ".x",
            "torrent.x.y",
            "span.tab",
            "td.name:not(.other)",
            "p.error span.reason",
        ];
        let compiled: Vec<Selector> =
            texts.iter().map(|t| Selector::new(t).unwrap_or_else(|e| panic!("{t}: {e}"))).collect();
        let sels: Vec<&Selector> = compiled.iter().collect();
        let walk = FirstEach::new(&sels);
        let (mut want, mut got) = (Vec::new(), Vec::new());
        for el in std::iter::once(DOCUMENT).chain(doc.descendants(DOCUMENT)) {
            if !doc.is_element(el) {
                continue;
            }
            select_first_each(&sels, &doc, el, &mut want);
            walk.run(&doc, el, &mut got);
            assert_eq!(got, want, "below {}", doc.name(el));
        }
        let many: Vec<&Selector> = std::iter::repeat_n(&compiled[1], 70).collect();
        let root = doc.root_element().expect("root");
        select_first_each(&many, &doc, root, &mut want);
        FirstEach::new(&many).run(&doc, root, &mut got);
        assert_eq!(got, want);
        assert!(got.iter().all(Option::is_some));
    }

    #[test]
    fn unquoted_contains_reads_escapes() {
        let s = Selector::new("td:contains(\\00a0GB)").unwrap().shape();
        assert_eq!(s[0].compounds[0].1.parts, vec![shape::Part::Contains("\u{a0}GB".into())]);
        let s = Selector::new("td:contains( a\\)b )").unwrap().shape();
        assert_eq!(s[0].compounds[0].1.parts, vec![shape::Part::Contains("a)b".into())]);
    }

    #[test]
    fn shapes_read_left_to_right() {
        use shape::{Complex as C, Compound as K, Part as P};
        let k = |tag: Option<&str>, parts: Vec<P>| K { tag: tag.map(str::to_string), parts };
        let s = Selector::new("table.t > tbody tr:has(> td + a[href^=x]):not(:first-child)").unwrap().shape();
        let rel = C {
            compounds: vec![
                (Combinator::Descendant, k(None, vec![P::Scope])),
                (Combinator::Child, k(Some("td"), vec![])),
                (
                    Combinator::Adjacent,
                    k(
                        Some("a"),
                        vec![P::Attr {
                            name: "href".into(),
                            op: AttrOp::Prefix,
                            value: "x".into(),
                            ignore_case: false,
                        }],
                    ),
                ),
            ],
        };
        let first = C {
            compounds: vec![(
                Combinator::Descendant,
                k(None, vec![P::Nth { a: 0, b: 1, last: false, of_type: false }]),
            )],
        };
        assert_eq!(
            s,
            vec![C {
                compounds: vec![
                    (Combinator::Descendant, k(Some("table"), vec![P::Class("t".into())])),
                    (Combinator::Child, k(Some("tbody"), vec![])),
                    (Combinator::Descendant, k(Some("tr"), vec![P::Has(vec![rel]), P::Not(vec![first])])),
                ]
            }]
        );
    }

    #[test]
    fn simple_and_compound() {
        let doc = Document::parse(PAGE);
        assert_eq!(sel(&doc, "#main"), ["div#main"]);
        assert_eq!(sel(&doc, "div.box.wide"), ["div#main"]);
        assert_eq!(sel(&doc, ".box.narrow"), Vec::<String>::new());
        assert_eq!(sel(&doc, "p.error"), ["p:Login failed: bad"]);
        assert_eq!(sel(&doc, "P.ERROR"), Vec::<String>::new(), "class names are case-sensitive");
        assert_eq!(sel(&doc, "SPAN.reason"), ["span:bad"], "type names are not");
    }

    #[test]
    fn attributes() {
        let doc = Document::parse(PAGE);
        assert_eq!(sel(&doc, r#"a[href^="download.php?id="]"#), ["a:dl", "a:dl"]);
        assert_eq!(sel(&doc, r#"a[href$="=3"]"#), ["a:Three", "a:dl"]);
        assert_eq!(sel(&doc, r#"a[href*="ails.php?id=2"]"#), ["a:Two HD"]);
        assert_eq!(sel(&doc, "a[lang|=en]"), ["a:Three"]);
        assert_eq!(sel(&doc, "div[class~=wide]"), ["div#main"]);
        assert_eq!(sel(&doc, "tr[id]"), ["tr#tor_1", "tr#tor_2", "tr#tor_3"]);
        assert_eq!(sel(&doc, r#"a[href!="details.php?id=1"][href^=details]"#), ["a:Two HD", "a:Three"]);
        assert_eq!(sel(&doc, r#"a[HREF="DETAILS.PHP?ID=1" i]"#), ["a:One"]);
        assert_eq!(sel(&doc, r#"a[href^=""]"#), Vec::<String>::new(), "an empty prefix matches nothing");
    }

    #[test]
    fn combinators() {
        let doc = Document::parse(PAGE);
        assert_eq!(sel(&doc, "table.torrents > tbody > tr > td.name > a > b"), ["b:HD"]);
        assert_eq!(sel(&doc, "table b"), ["b:HD"]);
        assert_eq!(sel(&doc, "table > tr"), Vec::<String>::new(), "the parser inserts tbody");
        assert_eq!(sel(&doc, "tr#tor_1 + tr"), ["tr#tor_2"]);
        assert_eq!(sel(&doc, "tr#tor_1 ~ tr"), ["tr#tor_2", "tr#tor_3"]);
        assert_eq!(sel(&doc, "td.name + td"), ["td:1 GB", "td:2 GB", "td:3 GB"]);
        assert_eq!(sel(&doc, "span, b"), ["b:HD", "span:bad"], "a list matches in document order");
    }

    #[test]
    fn structural_pseudo_classes() {
        let doc = Document::parse(PAGE);
        assert_eq!(sel(&doc, "tr:nth-child(2)"), ["tr#tor_1"]);
        assert_eq!(sel(&doc, "tr:nth-last-child(1)"), ["tr#tor_3"]);
        assert_eq!(sel(&doc, "tr:nth-child(2n+2)"), ["tr#tor_1", "tr#tor_3"]);
        assert_eq!(sel(&doc, "tr:nth-child(odd)"), ["tr:NameSize", "tr#tor_2"]);
        assert_eq!(sel(&doc, "tr:nth-child(-n+2)"), ["tr:NameSize", "tr#tor_1"]);
        assert_eq!(sel(&doc, "tr#tor_1 > td:last-child"), ["td:dl"]);
        assert_eq!(sel(&doc, "div > p:first-of-type"), ["p:Login failed: bad"]);
        assert_eq!(sel(&doc, "div > p:last-of-type"), ["p:"]);
        let first_of_each = Selector::new("div > :nth-of-type(1)").unwrap().select_all(&doc, DOCUMENT);
        assert_eq!(first_of_each.iter().map(|&n| doc.name(n)).collect::<Vec<_>>(), ["table", "p"]);
        assert_eq!(sel(&doc, "p:empty"), ["p:"]);
        assert_eq!(sel(&doc, "td:empty"), ["td:"]);
        let root = Selector::new(":root").unwrap().select_all(&doc, DOCUMENT);
        assert_eq!(root.iter().map(|&n| doc.name(n)).collect::<Vec<_>>(), ["html"]);
        assert_eq!(sel(&doc, "b:only-child"), ["b:HD"]);
    }

    #[test]
    fn logical_pseudo_classes() {
        let doc = Document::parse(PAGE);
        assert_eq!(sel(&doc, r#"tr:has(a[href^="download.php"])"#), ["tr#tor_1", "tr#tor_3"]);
        assert_eq!(sel(&doc, "tr:has(> td > a > b)"), ["tr#tor_2"]);
        assert_eq!(sel(&doc, "tr:has(+ tr#tor_3)"), ["tr#tor_2"]);
        assert_eq!(sel(&doc, "tr[id]:not(:has(a[href^=download]))"), ["tr#tor_2"]);
        assert_eq!(sel(&doc, "tr:not(.head, #tor_2)"), ["tr#tor_1", "tr#tor_3"]);
        assert_eq!(sel(&doc, r#"td:contains("GB")"#), ["td:1 GB", "td:2 GB", "td:3 GB"]);
        assert_eq!(sel(&doc, "a:contains(Two H)"), ["a:Two HD"], "text across child elements, unquoted");
        assert_eq!(sel(&doc, r#":root:contains("Login failed")"#).len(), 1);
        assert_eq!(sel(&doc, r#":root:contains("login failed")"#).len(), 0, "case-sensitive");
    }

    /// An element name after other simple selectors, with no combinator before it, joins their
    /// compound (puntotorrent's `a:not(:contains("HDTV"))a:not(:contains("WEB"))a:contains("1080")`).
    #[test]
    fn element_name_later_in_a_compound() {
        let doc = Document::parse(PAGE);
        assert_eq!(sel(&doc, r#"td a:not(:contains("One"))a:not(:contains("Three"))a:contains("T")"#), ["a:Two HD"]);
        assert_eq!(sel(&doc, r#"tr:contains("dl")tr"#), ["tr#tor_1", "tr#tor_3"]);
        assert_eq!(
            sel(&doc, ".nameTD"),
            Vec::<String>::new(),
            "a class name takes the letters, no element name follows"
        );
        assert_eq!(
            sel(&doc, r#":contains("GB")td"#),
            ["td:1 GB", "td:2 GB", "td:3 GB"],
            "the only element name, written last"
        );
        for bad in [r#"a:contains("x")td"#, "td.name*", "a[href]a b|c"] {
            assert!(Selector::new(bad).is_err(), "{bad} should not compile");
        }
    }

    #[test]
    fn scope_is_the_context_element() {
        let doc = Document::parse(PAGE);
        let row = Selector::new("tr#tor_1").unwrap().select_first(&doc, DOCUMENT).unwrap();
        let a = Selector::new(":scope > td > a").unwrap().select_all(&doc, row);
        assert_eq!(a.len(), 2);
        assert_eq!(Selector::new("table td.name a").unwrap().select_all(&doc, row).len(), 1);
        assert_eq!(Selector::new("tr").unwrap().select_all(&doc, row).len(), 0);
    }

    #[test]
    fn unsupported_and_malformed_selectors_are_errors() {
        for bad in [
            "a:hover",
            "a::before",
            "td:nth-child(2 of .x)",
            "a[href",
            "a >",
            ":contains(\"x\"",
            "a:eq(1)",
            "ns|a",
            "",
            "a,,b",
            "td:nth-child(x)",
        ] {
            assert!(Selector::new(bad).is_err(), "{bad} should not compile");
        }
    }

    #[test]
    fn nesting_is_capped() {
        let nested = |n: usize, pseudo: &str| format!("{}b{}", format!("a:{pseudo}(").repeat(n), ")".repeat(n));
        let doc = Document::parse(PAGE);
        for pseudo in ["not", "has"] {
            let deepest = Selector::new(&nested(MAX_NESTING, pseudo)).unwrap();
            let _ = deepest.select_all(&doc, DOCUMENT);
            let err = Selector::new(&nested(MAX_NESTING + 1, pseudo)).unwrap_err();
            assert!(err.0.contains("nested"), "{err:?}");
            assert!(Selector::new(&nested(100_000, pseudo)).is_err());
        }
    }
}
