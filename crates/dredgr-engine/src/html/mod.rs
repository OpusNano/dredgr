//! HTML documents: tree construction as the WHATWG HTML standard specifies it, by dredgr's own
//! tokenizer and tree builder (D-050; html5ever until session 8, D-005), into a compact arena.
//!
//! Nodes are indexes into one vector and are linked to their parent, first and last child and
//! siblings, so inserting, moving and detaching a node is constant time and walking the tree
//! needs no allocation. Elements keep their lower-case local name, namespace and attributes;
//! text, comments and the doctype are kept too. Template contents live in a fragment outside the
//! tree, as in the DOM. XML documents are read into the same arena by [`xml`] (D-120).

mod entities;
mod spare;
pub mod tokenizer;
mod tree;
pub mod xml;

use tree::T;
pub(crate) use tree::TAG_COUNT;


/// Index of a node in its [`Document`].
pub type NodeId = usize;

/// The document node is always node 0.
pub const DOCUMENT: NodeId = 0;

/// "No node" in the links.
const NONE: u32 = u32::MAX;

/// A run of a string arena: the document's, or what a tokenizer sink lends ([`tokenizer::Attrs`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    start: u32,
    len: u32,
}

impl Span {
    fn end(self) -> usize {
        (self.start + self.len) as usize
    }

    fn range(self) -> std::ops::Range<usize> {
        self.start as usize..self.end()
    }
}

/// An element's local name: one the tree builder knows (by its id, never [`T::Other`]), or text
/// in the arena (a name the tree builder does not know: start and length). Eight bytes: a tag
/// name is never empty, so the length's zero tells the variants apart (D-079).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Name {
    Known(T),
    Arena(u32, std::num::NonZeroU32),
}

impl Name {
    /// The arena name for a span of the arena (never empty: the tokenizer starts every tag
    /// name with a letter).
    fn arena(s: Span) -> Name {
        Name::Arena(s.start, std::num::NonZeroU32::new(s.len).expect("tag names are never empty"))
    }
}

#[inline]
fn arena_span(start: u32, len: std::num::NonZeroU32) -> Span {
    Span { start, len: len.get() }
}

/// An element name prepared for comparing with elements, as a selector holds it: the tree
/// builder's id for the names it knows, so the compare is one integer compare.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElementName {
    known: T,
    text: String,
}

impl ElementName {
    /// A lower-case local name.
    pub fn new(lower: &str) -> ElementName {
        ElementName { known: T::of(lower), text: lower.to_string() }
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The tag id of the name (below [`TAG_COUNT`]; 0 for a name the parser does not know).
    pub(crate) fn tag_index(&self) -> usize {
        self.known as usize
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum NodeData {
    Document,
    /// `attrs`: first entry and count in the attribute table.
    Element { name: Name, ns: Ns, attrs: (u32, u32) },
    Text(Span),
    Comment(Span),
    /// Index into [`Document::doctypes`] (kept out of the node, which stays small).
    Doctype(u32),
    /// A template's contents (a fragment outside the tree).
    Other,
}

/// What a node is, with its data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind<'a> {
    Document,
    Element,
    Text(&'a str),
    Comment(&'a str),
    Doctype { name: &'a str, public_id: &'a str, system_id: &'a str },
    /// A template's contents.
    Fragment,
}

/// The namespace of an element.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ns {
    #[default]
    Html,
    Svg,
    MathMl,
    /// An element of an XML document ([`Document::parse_xml`]).
    Xml,
}

#[derive(Clone, Debug)]
struct Node {
    data: NodeData,
    parent: u32,
    first_child: u32,
    last_child: u32,
    prev: u32,
    next: u32,
    /// Position among the parent's element children (0-based; not meaningful for
    /// non-elements), and how many element children this node has. Set as nodes are appended
    /// during the parse, recomputed after it when it inserted or moved nodes elsewhere
    /// (`positions_stale`), and kept current by `detach` and `append_child`.
    elem_index: u32,
    child_elems: u32,
}

// Nodes are written once per tag and read by every selector walk: keep them small (D-079).
const _: () = assert!(std::mem::size_of::<Node>() == 48);

#[inline]
fn link(x: u32) -> Option<NodeId> {
    (x != NONE).then_some(x as NodeId)
}

/// Buffers of a dropped document, kept for the next parse on the same thread.
type Spare = (Vec<Node>, String, Vec<[Span; 2]>);

/// A set of spare buffers is kept only up to this many bytes in total, so one huge page does not
/// pin its memory until the next [`release_spares`].
const SPARE_LIMIT: usize = 8 << 20;

/// Every thread's spare document buffers ([`spare`]).
static SPARES: spare::Spares<Spare> = spare::Spares::new();

thread_local! {
    static SPARE: spare::Slot<Spare> = SPARES.register();
}

/// Frees the buffers every thread keeps for its next parse (documents' and the tree builder's):
/// a set per thread that parsed, each as large as the largest page that thread parsed. Call when
/// nothing has been parsed for a while (dredgr's server does at its quiet-spell trim, D-211,
/// D-322); the next parse on each thread then allocates afresh.
pub fn release_spares() {
    SPARES.release();
    tree::release_spares();
}

/// Bytes the kept spare buffers hold (documents' and the tree builder's), over all threads.
pub fn spare_bytes() -> usize {
    SPARES.sum(|(n, s, a)| spare_size(n, s, a)) + tree::spare_bytes()
}

fn spare_size(nodes: &Vec<Node>, strings: &String, attrs: &Vec<[Span; 2]>) -> usize {
    nodes.capacity() * std::mem::size_of::<Node>() + strings.capacity() + attrs.capacity() * std::mem::size_of::<[Span; 2]>()
}

/// A parsed HTML document.
#[derive(Clone, Debug)]
pub struct Document {
    nodes: Vec<Node>,
    /// Each template element and the fragment holding its contents.
    templates: Vec<(NodeId, NodeId)>,
    /// All text, attribute names and values, comments and unknown element names.
    strings: String,
    /// Element positions need recomputing: a node was inserted other than at the end of its
    /// parent, or moved (only the parse reads this; see `Node::elem_index`).
    positions_stale: bool,
    /// Attribute name and value of every element, each element's in one run.
    attrs: Vec<[Span; 2]>,
    /// Name, public id and system id of each doctype node.
    doctypes: Vec<[String; 3]>,
}

impl Document {
    /// Parse a whole document, as a browser would.
    ///
    /// The scripting flag is on, as in html5ever's default that dredgr used before D-050:
    /// `<noscript>` content is text. **Probe**: what Prowlarr (AngleSharp) does.
    pub fn parse(text: &str) -> Document {
        tree::parse(text, true)
    }

    /// Read a whole XML document; `Err` when it is not well-formed ([`xml`]).
    pub fn parse_xml(text: &str) -> Result<Document, xml::XmlError> {
        xml::parse(text)
    }

    /// [`Document::parse_xml`], elements keeping their prefix (`torznab:attr`) in lower case.
    pub fn parse_xml_qualified(text: &str) -> Result<Document, xml::XmlError> {
        xml::parse_named(text, true)
    }

    /// Parse with the scripting flag set as given (it only changes how `<noscript>` is read).
    pub fn parse_with_scripting(text: &str, scripting: bool) -> Document {
        tree::parse(text, scripting)
    }

    /// An empty document (just the document node), with room for a page of `input_len` bytes so
    /// that parsing does not grow the arena step by step (each step copies it). The ratios are
    /// generous for tracker pages (the bench page: 168 kB, 5,817 nodes, 5,212 attributes, 128 kB
    /// of strings). Reserved but untouched memory costs nothing until it is written.
    ///
    /// The buffers come from this thread's spare set when a document was dropped on it before
    /// (see [`Drop`]): a search then parses into memory that is already mapped, instead of
    /// having the allocator hand fresh pages over and take them back on every page (measured:
    /// about a sixth of an HTML search went to that before).
    fn with_capacity(input_len: usize) -> Document {
        let (mut nodes, mut strings, mut attrs) = spare::take(&SPARE).unwrap_or_default();
        nodes.reserve(input_len / 24 + 16);
        strings.reserve(input_len / 8 * 7 + 64);
        attrs.reserve(input_len / 28 + 16);
        nodes.push(Node::new(NodeData::Document));
        Document { nodes, templates: Vec::new(), strings, attrs, positions_stale: false, doctypes: Vec::new() }
    }

    /// The fragment holding a template element's contents.
    pub fn template_contents(&self, id: NodeId) -> Option<NodeId> {
        self.templates.iter().find(|&&(t, _)| t == id).map(|&(_, c)| c)
    }

    /// Number of nodes in the arena (detached ones included).
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// Sizes of the arena: nodes, attributes and bytes of strings (for tuning the capacities).
    pub fn arena_sizes(&self) -> (usize, usize, usize) {
        (self.nodes.len(), self.attrs.len(), self.strings.len())
    }

    #[inline]
    fn str(&self, s: Span) -> &str {
        &self.strings[s.range()]
    }

    /// Add text to the arena.
    fn push_str(&mut self, s: &str) -> Span {
        let start = self.strings.len() as u32;
        self.strings.push_str(s);
        Span { start, len: s.len() as u32 }
    }

    /// What a node is.
    pub fn kind(&self, id: NodeId) -> Kind<'_> {
        match &self.nodes[id].data {
            NodeData::Document => Kind::Document,
            NodeData::Element { .. } => Kind::Element,
            NodeData::Text(s) => Kind::Text(self.str(*s)),
            NodeData::Comment(s) => Kind::Comment(self.str(*s)),
            NodeData::Doctype(i) => {
                let d = &self.doctypes[*i as usize];
                Kind::Doctype { name: &d[0], public_id: &d[1], system_id: &d[2] }
            }
            NodeData::Other => Kind::Fragment,
        }
    }

    /// An element's namespace (HTML for other nodes).
    pub fn ns(&self, id: NodeId) -> Ns {
        match &self.nodes[id].data {
            NodeData::Element { ns, .. } => *ns,
            _ => Ns::Html,
        }
    }

    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        link(self.nodes[id].parent)
    }

    pub fn first_child(&self, id: NodeId) -> Option<NodeId> {
        link(self.nodes[id].first_child)
    }

    pub fn last_child(&self, id: NodeId) -> Option<NodeId> {
        link(self.nodes[id].last_child)
    }

    pub fn next_sibling(&self, id: NodeId) -> Option<NodeId> {
        link(self.nodes[id].next)
    }

    pub fn prev_sibling(&self, id: NodeId) -> Option<NodeId> {
        link(self.nodes[id].prev)
    }

    /// All children (elements, text and the rest), in order.
    pub fn children(&self, id: NodeId) -> Children<'_> {
        Children { doc: self, next: self.nodes[id].first_child }
    }

    pub fn is_element(&self, id: NodeId) -> bool {
        matches!(self.nodes[id].data, NodeData::Element { .. })
    }

    /// The element's lower-case local name; empty for other nodes.
    pub fn name(&self, id: NodeId) -> &str {
        match &self.nodes[id].data {
            NodeData::Element { name: Name::Known(t), .. } => t.name().unwrap_or_default(),
            NodeData::Element { name: Name::Arena(s, l), .. } => self.str(arena_span(*s, *l)),
            _ => "",
        }
    }

    /// An element's tag id (as [`ElementName::tag_index`]); `None` for other nodes.
    #[inline]
    pub(crate) fn tag_index(&self, id: NodeId) -> Option<usize> {
        match &self.nodes[id].data {
            NodeData::Element { name: Name::Known(t), .. } => Some(*t as usize),
            NodeData::Element { name: Name::Arena(..), .. } => Some(T::Other as usize),
            _ => None,
        }
    }

    /// Whether the node is an element with this name.
    #[inline]
    pub fn has_name(&self, id: NodeId, name: &ElementName) -> bool {
        match &self.nodes[id].data {
            // A known name is never `T::Other`, so a name the tree builder does not know never
            // equals it.
            NodeData::Element { name: Name::Known(t), .. } => *t == name.known,
            NodeData::Element { name: Name::Arena(s, l), .. } => name.known == T::Other && self.str(arena_span(*s, *l)) == name.text,
            _ => false,
        }
    }

    /// Whether two nodes are elements with the same name.
    #[inline]
    pub fn same_name(&self, a: NodeId, b: NodeId) -> bool {
        match (&self.nodes[a].data, &self.nodes[b].data) {
            (NodeData::Element { name: Name::Known(x), .. }, NodeData::Element { name: Name::Known(y), .. }) => x == y,
            (NodeData::Element { name: Name::Arena(x, xl), .. }, NodeData::Element { name: Name::Arena(y, yl), .. }) => {
                self.str(arena_span(*x, *xl)) == self.str(arena_span(*y, *yl))
            }
            _ => false,
        }
    }

    /// An attribute's value; names compare ASCII case-insensitively on HTML pages and exactly in
    /// XML documents (observed in Prowlarr, `dredgrprobexml`).
    pub fn attr(&self, id: NodeId, name: &str) -> Option<&str> {
        if name.bytes().any(|b| b.is_ascii_uppercase()) {
            let exact = self.is_xml(id);
            return self.attr_by(id, name, exact);
        }
        self.attr_lower(id, name)
    }

    /// [`Document::attr`] for a name known to be lower case (a compiled selector's).
    #[inline]
    pub(crate) fn attr_lower(&self, id: NodeId, lower: &str) -> Option<&str> {
        // The tokenizer lower-cases attribute names; only the SVG and MathML adjustments put
        // upper case back, so on HTML elements equal bytes are the same as equal ignoring case.
        // XML attribute names compare exactly.
        let exact = matches!(self.nodes[id].data, NodeData::Element { ns: Ns::Html | Ns::Xml, .. });
        self.attr_by(id, lower, exact)
    }

    /// Whether the node is an element of an XML document.
    #[inline]
    pub fn is_xml(&self, id: NodeId) -> bool {
        matches!(self.nodes[id].data, NodeData::Element { ns: Ns::Xml, .. })
    }

    #[inline]
    fn attr_by(&self, id: NodeId, name: &str, exact: bool) -> Option<&str> {
        let NodeData::Element { attrs: (first, count), .. } = &self.nodes[id].data else { return None };
        // Names compare as bytes, length first; only the value found is sliced as text.
        let (bytes, want) = (self.strings.as_bytes(), name.as_bytes());
        self.attrs[*first as usize..(*first + *count) as usize]
            .iter()
            .find(|[n, _]| n.len as usize == want.len() && if exact { tokenizer::eq_short(&bytes[n.range()], want) } else { bytes[n.range()].eq_ignore_ascii_case(want) })
            .map(|&[_, v]| self.str(v))
    }

    /// An element's attributes (name, value) in source order; none for other nodes.
    pub fn attrs(&self, id: NodeId) -> impl Iterator<Item = (&str, &str)> + '_ {
        let run = match &self.nodes[id].data {
            NodeData::Element { attrs: (first, count), .. } => &self.attrs[*first as usize..(*first + *count) as usize],
            _ => &[],
        };
        run.iter().map(|&[n, v]| (self.str(n), self.str(v)))
    }

    pub fn parent_element(&self, id: NodeId) -> Option<NodeId> {
        self.parent(id).filter(|&p| self.is_element(p))
    }

    /// The root element (`html`).
    pub fn root_element(&self) -> Option<NodeId> {
        self.children(DOCUMENT).find(|&c| self.is_element(c))
    }

    pub fn element_children(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        self.children(id).filter(|&c| self.is_element(c))
    }

    /// An element's 1-based position among its parent's element children, and how many there
    /// are (what `:nth-child` and `:nth-last-child` count).
    pub fn element_position(&self, id: NodeId) -> (u32, u32) {
        self.elem_position(id)
    }

    /// 1-based position among element siblings, and the number of element siblings.
    pub(crate) fn elem_position(&self, id: NodeId) -> (u32, u32) {
        let n = &self.nodes[id];
        let count = match link(n.parent) {
            Some(p) => self.nodes[p].child_elems,
            None => n.elem_index + 1,
        };
        (n.elem_index + 1, count)
    }

    /// Element siblings before this element, nearest first.
    pub fn preceding_elements(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(self.prev_sibling(id), |&s| self.prev_sibling(s)).filter(|&s| self.is_element(s))
    }

    /// Element siblings after this element, nearest first.
    pub fn following_elements(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(self.next_sibling(id), |&s| self.next_sibling(s)).filter(|&s| self.is_element(s))
    }

    /// Element descendants in document order, not including `id` itself.
    pub fn descendants(&self, id: NodeId) -> Descendants<'_> {
        Descendants { doc: self, root: id as u32, cur: id as u32 }
    }

    // ----- changing the tree --------------------------------------------------------------

    fn push_node(&mut self, data: NodeData) -> NodeId {
        self.nodes.push(Node::new(data));
        self.nodes.len() - 1
    }

    /// A new node appended to `parent`'s children: what `push_node` and then `link_before`
    /// with no `before` do, with the node written once. Inlined: since the XML reader also calls
    /// it (D-120) it was a call of its own, the node data copied through it, 92k instructions
    /// more in the bench's HTML search (MB-2f, D-198).
    #[inline]
    fn push_child(&mut self, parent: NodeId, data: NodeData) -> NodeId {
        let id = self.nodes.len();
        let p = &mut self.nodes[parent];
        let prev = p.last_child;
        p.last_child = id as u32;
        if prev == NONE {
            p.first_child = id as u32;
        }
        let elem_index = if matches!(data, NodeData::Element { .. }) {
            let k = p.child_elems;
            p.child_elems = k + 1;
            k
        } else {
            0
        };
        if prev != NONE {
            self.nodes[prev as usize].next = id as u32;
        }
        self.nodes.push(Node { data, parent: parent as u32, first_child: NONE, last_child: NONE, prev, next: NONE, elem_index, child_elems: 0 });
        id
    }

    /// Unlink a node from its parent and siblings, without updating element positions.
    fn unlink(&mut self, id: NodeId) {
        let n = &self.nodes[id];
        let (parent, prev, next) = (n.parent, n.prev, n.next);
        if parent == NONE {
            return;
        }
        self.positions_stale = true;
        match link(prev) {
            Some(p) => self.nodes[p].next = next,
            None => self.nodes[parent as usize].first_child = next,
        }
        match link(next) {
            Some(x) => self.nodes[x].prev = prev,
            None => self.nodes[parent as usize].last_child = prev,
        }
        let n = &mut self.nodes[id];
        n.parent = NONE;
        n.prev = NONE;
        n.next = NONE;
    }

    /// Link a detached node into `parent`, before `before` (at the end without one), without
    /// updating element positions.
    fn link_before(&mut self, parent: NodeId, child: NodeId, before: Option<NodeId>) {
        self.unlink(child);
        let prev = match before {
            Some(b) => {
                let prev = self.nodes[b].prev;
                self.nodes[b].prev = child as u32;
                prev
            }
            None => {
                let prev = self.nodes[parent].last_child;
                self.nodes[parent].last_child = child as u32;
                prev
            }
        };
        match link(prev) {
            Some(p) => self.nodes[p].next = child as u32,
            None => self.nodes[parent].first_child = child as u32,
        }
        let n = &mut self.nodes[child];
        n.parent = parent as u32;
        n.prev = prev;
        n.next = before.map_or(NONE, |b| b as u32);
        // Appending keeps the positions right as it goes (the parse's usual case); anything
        // else leaves them to be recomputed.
        if before.is_some() {
            self.positions_stale = true;
        } else if matches!(n.data, NodeData::Element { .. }) {
            let k = self.nodes[parent].child_elems;
            self.nodes[child].elem_index = k;
            self.nodes[parent].child_elems = k + 1;
        }
    }

    /// Move every child of `from` to the end of `to`, without updating element positions.
    fn move_children(&mut self, from: NodeId, to: NodeId) {
        while let Some(c) = self.first_child(from) {
            self.link_before(to, c, None);
        }
    }

    /// Take a node out of the tree, with everything below it (the DOM's `remove()`). It stays in
    /// the arena, unreachable from the document, so ids held elsewhere stay valid.
    pub fn detach(&mut self, id: NodeId) {
        let Some(parent) = self.parent(id) else { return };
        self.unlink(id);
        self.index_children(parent);
    }

    /// Move a node to the end of `parent`'s children (the DOM's `appendChild()`).
    pub fn append_child(&mut self, parent: NodeId, child: NodeId) {
        let old = self.parent(child);
        self.link_before(parent, child, None);
        if let Some(o) = old.filter(|&o| o != parent) {
            self.index_children(o);
        }
        self.index_children(parent);
    }

    /// Recompute every element position, if the parse left them stale.
    fn index(&mut self) {
        if !self.positions_stale {
            return;
        }
        for id in 0..self.nodes.len() {
            if self.nodes[id].first_child == NONE {
                self.nodes[id].child_elems = 0;
            } else {
                self.index_children(id);
            }
        }
        self.positions_stale = false;
    }

    fn index_children(&mut self, id: NodeId) {
        let mut count = 0;
        let mut c = self.nodes[id].first_child;
        while c != NONE {
            let n = &mut self.nodes[c as usize];
            if matches!(n.data, NodeData::Element { .. }) {
                n.elem_index = count;
                count += 1;
            }
            c = n.next;
        }
        self.nodes[id].child_elems = count;
    }

    /// All text below a node, in document order (the DOM's `textContent`).
    pub fn text(&self, id: NodeId) -> String {
        let mut out = String::new();
        self.push_text(id, &mut out);
        out
    }

    /// Whether the text below a node holds `needle` (as `text(id).contains(needle)`). The text is
    /// joined in a buffer kept per thread, so a `:contains` tried on every element of a row
    /// allocates nothing.
    pub fn text_contains(&self, id: NodeId, needle: &str) -> bool {
        if let NodeData::Text(t) = &self.nodes[id].data {
            return self.str(*t).contains(needle);
        }
        thread_local! {
            static TEXT: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
        }
        TEXT.with_borrow_mut(|text| {
            text.clear();
            self.push_text(id, text);
            let found = text.contains(needle);
            // The text of a large element (a whole page) is not kept held.
            if text.capacity() > 16 * 1024 {
                *text = String::new();
            }
            found
        })
    }

    /// Append all text below a node to `out`.
    pub fn push_text(&self, id: NodeId, out: &mut String) {
        if let NodeData::Text(t) = &self.nodes[id].data {
            out.push_str(self.str(*t));
            return;
        }
        // Pre-order walk below `id`.
        let root = id as u32;
        let mut cur = self.nodes[id].first_child;
        while cur != NONE {
            let n = &self.nodes[cur as usize];
            if let NodeData::Text(t) = &n.data {
                out.push_str(self.str(*t));
            }
            cur = if n.first_child != NONE { n.first_child } else { self.next_after(cur, root) };
        }
    }

    /// The next node in document order after `cur`'s subtree, staying below `root`.
    #[inline]
    fn next_after(&self, mut cur: u32, root: u32) -> u32 {
        loop {
            if cur == root {
                return NONE;
            }
            let n = &self.nodes[cur as usize];
            if n.next != NONE {
                return n.next;
            }
            cur = n.parent;
            if cur == NONE {
                return NONE;
            }
        }
    }

    /// Whether a node has no element children and no text (the `:empty` rule).
    pub fn is_empty(&self, id: NodeId) -> bool {
        self.children(id).all(|c| match &self.nodes[c].data {
            NodeData::Element { .. } => false,
            NodeData::Text(t) => t.len == 0,
            _ => true,
        })
    }
}

impl Drop for Document {
    fn drop(&mut self) {
        let bytes = spare_size(&self.nodes, &self.strings, &self.attrs);
        if bytes == 0 || bytes > SPARE_LIMIT {
            return;
        }
        let (mut nodes, mut strings, mut attrs) = (std::mem::take(&mut self.nodes), std::mem::take(&mut self.strings), std::mem::take(&mut self.attrs));
        nodes.clear();
        strings.clear();
        attrs.clear();
        spare::keep(&SPARE, (nodes, strings, attrs));
    }
}

pub struct Children<'a> {
    doc: &'a Document,
    next: u32,
}

impl Iterator for Children<'_> {
    type Item = NodeId;

    #[inline]
    fn next(&mut self) -> Option<NodeId> {
        let id = link(self.next)?;
        self.next = self.doc.nodes[id].next;
        Some(id)
    }
}

/// Element descendants in document order (pre-order), without allocating.
pub struct Descendants<'a> {
    doc: &'a Document,
    root: u32,
    cur: u32,
}

impl Iterator for Descendants<'_> {
    type Item = NodeId;

    #[inline]
    fn next(&mut self) -> Option<NodeId> {
        loop {
            if self.cur == NONE {
                return None;
            }
            let n = &self.doc.nodes[self.cur as usize];
            self.cur = if n.first_child != NONE { n.first_child } else { self.doc.next_after(self.cur, self.root) };
            if self.cur == NONE {
                return None;
            }
            if matches!(self.doc.nodes[self.cur as usize].data, NodeData::Element { .. }) {
                return Some(self.cur as NodeId);
            }
        }
    }
}

impl Node {
    fn new(data: NodeData) -> Node {
        Node { data, parent: NONE, first_child: NONE, last_child: NONE, prev: NONE, next: NONE, elem_index: 0, child_elems: 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(doc: &Document) -> Vec<String> {
        doc.descendants(DOCUMENT).map(|id| doc.name(id).to_string()).collect()
    }

    #[test]
    fn builds_the_implied_structure() {
        let doc = Document::parse("<p>one<p>two");
        assert_eq!(names(&doc), ["html", "head", "body", "p", "p"]);
        assert_eq!(doc.text(DOCUMENT), "onetwo");
    }

    #[test]
    fn tables_get_tbody_and_misplaced_content_is_moved_out() {
        // A row directly in a table gets a tbody; text inside a table but outside a cell is
        // foster-parented before the table.
        let doc = Document::parse("<table><tr><td>a</td></tr>stray</table>");
        assert_eq!(names(&doc), ["html", "head", "body", "table", "tbody", "tr", "td"]);
        let body = doc.descendants(DOCUMENT).find(|&n| doc.name(n) == "body").unwrap();
        assert_eq!(doc.text(body), "straya");
    }

    #[test]
    fn json_text_lands_in_the_body() {
        let doc = Document::parse("{\"message\":\"Unauthenticated.\"}");
        let root = doc.root_element().unwrap();
        assert_eq!(doc.name(root), "html");
        assert_eq!(doc.text(root), "{\"message\":\"Unauthenticated.\"}");
    }

    #[test]
    fn element_positions_ignore_text_and_comments() {
        let doc = Document::parse("<ul> <li>a</li> <!-- c --> <li>b</li> text <li>c</li></ul>");
        let lis: Vec<NodeId> = doc.descendants(DOCUMENT).filter(|&n| doc.name(n) == "li").collect();
        assert_eq!(lis.iter().map(|&l| doc.elem_position(l)).collect::<Vec<_>>(), [(1, 3), (2, 3), (3, 3)]);
        assert_eq!(doc.following_elements(lis[0]).collect::<Vec<_>>(), [lis[1], lis[2]]);
        assert_eq!(doc.preceding_elements(lis[2]).collect::<Vec<_>>(), [lis[1], lis[0]]);
    }

    #[test]
    fn attributes_and_names_are_lower_case() {
        let doc = Document::parse("<DIV CLASS=\"A\" Data-X=1></DIV>");
        let div = doc.descendants(DOCUMENT).find(|&n| doc.name(n) == "div").unwrap();
        assert_eq!(doc.attr(div, "class"), Some("A"));
        assert_eq!(doc.attr(div, "data-x"), Some("1"));
    }

    #[test]
    fn entities_are_decoded() {
        let doc = Document::parse("<a title=\"a&amp;b\">x &lt; y&nbsp;z</a>");
        let a = doc.descendants(DOCUMENT).find(|&n| doc.name(n) == "a").unwrap();
        assert_eq!(doc.attr(a, "title"), Some("a&b"));
        assert_eq!(doc.text(a), "x < y\u{a0}z");
    }
}
