//! HTML documents: spec-compliant tree construction (html5ever's tokenizer and tree builder) into
//! a compact arena owned by dredgr (D-005). Nodes are indexes into one vector, so a document is a
//! handful of allocations and selector matching walks plain slices.
//!
//! Only what the definition engine needs is kept: elements with their lower-case local name and
//! attributes, text, and the tree shape. Comments, doctypes and processing instructions take part
//! in the tree (they are siblings like any other node) but carry no data.

use std::borrow::Cow;
use std::cell::RefCell;

use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::tree_builder::{ElementFlags, NodeOrText, QuirksMode, TreeSink};
use html5ever::{Attribute, LocalName, Namespace, QualName, local_name, ns};

/// Index of a node in its [`Document`].
pub type NodeId = usize;

/// The document node is always node 0.
pub const DOCUMENT: NodeId = 0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeData {
    Document,
    Element { name: String, attrs: Vec<(String, String)> },
    Text(String),
    /// Comment, doctype or processing instruction.
    Other,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
    pub data: NodeData,
    /// Position among the parent's element children (0-based), and how many element children
    /// the parent has; filled when parsing finishes. Not meaningful for non-elements.
    elem_index: u32,
    elem_count: u32,
}

/// A parsed HTML document.
#[derive(Clone, Debug)]
pub struct Document {
    nodes: Vec<Node>,
}

impl Document {
    /// Parse a whole document, as a browser would.
    pub fn parse(text: &str) -> Document {
        let sink = Sink { nodes: RefCell::new(vec![new_node(NodeData::Document)]), qual: RefCell::new(vec![None]) };
        let mut doc = html5ever::parse_document(sink, Default::default()).one(StrTendril::from(text));
        doc.index();
        doc
    }

    fn index(&mut self) {
        for id in 0..self.nodes.len() {
            self.index_children(id);
        }
    }

    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id]
    }

    pub fn is_element(&self, id: NodeId) -> bool {
        matches!(self.nodes[id].data, NodeData::Element { .. })
    }

    /// The element's lower-case local name; empty for other nodes.
    pub fn name(&self, id: NodeId) -> &str {
        match &self.nodes[id].data {
            NodeData::Element { name, .. } => name,
            _ => "",
        }
    }

    pub fn attr(&self, id: NodeId, name: &str) -> Option<&str> {
        match &self.nodes[id].data {
            NodeData::Element { attrs, .. } => attrs.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str()),
            _ => None,
        }
    }

    pub fn attrs(&self, id: NodeId) -> &[(String, String)] {
        match &self.nodes[id].data {
            NodeData::Element { attrs, .. } => attrs,
            _ => &[],
        }
    }

    pub fn parent_element(&self, id: NodeId) -> Option<NodeId> {
        self.nodes[id].parent.filter(|&p| self.is_element(p))
    }

    /// The root element (`html`).
    pub fn root_element(&self) -> Option<NodeId> {
        self.nodes[DOCUMENT].children.iter().copied().find(|&c| self.is_element(c))
    }

    pub fn element_children(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        self.nodes[id].children.iter().copied().filter(|&c| self.is_element(c))
    }

    /// 1-based position among element siblings, and the number of element siblings.
    pub(crate) fn elem_position(&self, id: NodeId) -> (u32, u32) {
        (self.nodes[id].elem_index + 1, self.nodes[id].elem_count)
    }

    /// Element siblings before this element, nearest first.
    pub fn preceding_elements(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let siblings: &[NodeId] = self.nodes[id].parent.map_or(&[], |p| self.nodes[p].children.as_slice());
        let pos = siblings.iter().position(|&s| s == id).unwrap_or(0);
        siblings[..pos].iter().rev().copied().filter(|&s| self.is_element(s))
    }

    /// Element siblings after this element, nearest first.
    pub fn following_elements(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let siblings: &[NodeId] = self.nodes[id].parent.map_or(&[], |p| self.nodes[p].children.as_slice());
        let pos = siblings.iter().position(|&s| s == id).map_or(siblings.len(), |p| p + 1);
        siblings[pos..].iter().copied().filter(|&s| self.is_element(s))
    }

    /// Element descendants in document order, not including `id` itself.
    pub fn descendants(&self, id: NodeId) -> Descendants<'_> {
        let mut stack: Vec<NodeId> = self.nodes[id].children.iter().rev().copied().collect();
        stack.shrink_to_fit();
        Descendants { doc: self, stack }
    }

    /// Take a node out of the tree, with everything below it (the DOM's `remove()`). It stays in
    /// the arena, unreachable from the document, so ids held elsewhere stay valid.
    pub fn detach(&mut self, id: NodeId) {
        let Some(parent) = self.nodes[id].parent.take() else { return };
        self.nodes[parent].children.retain(|&c| c != id);
        self.index_children(parent);
    }

    /// Move a node to the end of `parent`'s children (the DOM's `appendChild()`).
    pub fn append_child(&mut self, parent: NodeId, child: NodeId) {
        self.detach(child);
        self.nodes[child].parent = Some(parent);
        self.nodes[parent].children.push(child);
        self.index_children(parent);
    }

    fn index_children(&mut self, id: NodeId) {
        let count = self.nodes[id].children.iter().filter(|&&c| self.is_element(c)).count() as u32;
        let mut i = 0;
        for k in 0..self.nodes[id].children.len() {
            let c = self.nodes[id].children[k];
            if self.is_element(c) {
                self.nodes[c].elem_index = i;
                self.nodes[c].elem_count = count;
                i += 1;
            }
        }
    }

    /// All text below a node, in document order (the DOM's `textContent`).
    pub fn text(&self, id: NodeId) -> String {
        let mut out = String::new();
        self.push_text(id, &mut out);
        out
    }

    fn push_text(&self, id: NodeId, out: &mut String) {
        match &self.nodes[id].data {
            NodeData::Text(t) => out.push_str(t),
            _ => {
                for &c in &self.nodes[id].children {
                    self.push_text(c, out);
                }
            }
        }
    }

    /// Whether a node has no element children and no text (the `:empty` rule).
    pub fn is_empty(&self, id: NodeId) -> bool {
        self.nodes[id].children.iter().all(|&c| match &self.nodes[c].data {
            NodeData::Element { .. } => false,
            NodeData::Text(t) => t.is_empty(),
            _ => true,
        })
    }
}

pub struct Descendants<'a> {
    doc: &'a Document,
    stack: Vec<NodeId>,
}

impl Iterator for Descendants<'_> {
    type Item = NodeId;

    fn next(&mut self) -> Option<NodeId> {
        while let Some(id) = self.stack.pop() {
            self.stack.extend(self.doc.nodes[id].children.iter().rev().copied());
            if self.doc.is_element(id) {
                return Some(id);
            }
        }
        None
    }
}

fn new_node(data: NodeData) -> Node {
    Node { parent: None, children: Vec::new(), data, elem_index: 0, elem_count: 0 }
}

/// The tree builder's view of the arena. Interior mutability because html5ever's sink methods
/// take `&self`.
struct Sink {
    nodes: RefCell<Vec<Node>>,
    /// The qualified name of each element, which the tree builder asks for; `None` for others.
    qual: RefCell<Vec<Option<QualName>>>,
}

impl Sink {
    fn push(&self, data: NodeData, qual: Option<QualName>) -> NodeId {
        let mut nodes = self.nodes.borrow_mut();
        nodes.push(new_node(data));
        self.qual.borrow_mut().push(qual);
        nodes.len() - 1
    }

    fn detach(nodes: &mut [Node], id: NodeId) {
        if let Some(p) = nodes[id].parent.take() {
            nodes[p].children.retain(|&c| c != id);
        }
    }

    fn insert(&self, parent: NodeId, at: Option<usize>, child: NodeOrText<NodeId>) {
        let mut nodes = self.nodes.borrow_mut();
        let at = at.unwrap_or(nodes[parent].children.len());
        match child {
            NodeOrText::AppendText(text) => {
                // Merge with a text node right before the insertion point.
                if at > 0 {
                    let prev = nodes[parent].children[at - 1];
                    if let NodeData::Text(t) = &mut nodes[prev].data {
                        t.push_str(&text);
                        return;
                    }
                }
                drop(nodes);
                let id = self.push(NodeData::Text(text.to_string()), None);
                let mut nodes = self.nodes.borrow_mut();
                nodes[id].parent = Some(parent);
                nodes[parent].children.insert(at, id);
            }
            NodeOrText::AppendNode(id) => {
                Self::detach(&mut nodes, id);
                let at = at.min(nodes[parent].children.len());
                nodes[id].parent = Some(parent);
                nodes[parent].children.insert(at, id);
            }
        }
    }
}

pub struct ElemName(QualName);

impl std::fmt::Debug for ElemName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", &*self.0.local)
    }
}

impl html5ever::tree_builder::ElemName for ElemName {
    fn ns(&self) -> &Namespace {
        &self.0.ns
    }

    fn local_name(&self) -> &LocalName {
        &self.0.local
    }
}

impl TreeSink for Sink {
    type Handle = NodeId;
    type Output = Document;
    type ElemName<'a> = ElemName;

    fn finish(self) -> Document {
        Document { nodes: self.nodes.into_inner() }
    }

    fn parse_error(&self, _msg: Cow<'static, str>) {}

    fn get_document(&self) -> NodeId {
        DOCUMENT
    }

    fn elem_name<'a>(&'a self, target: &'a NodeId) -> ElemName {
        ElemName(self.qual.borrow()[*target].clone().unwrap_or_else(|| QualName::new(None, ns!(html), local_name!(""))))
    }

    fn create_element(&self, name: QualName, attrs: Vec<Attribute>, flags: ElementFlags) -> NodeId {
        let data = NodeData::Element {
            name: name.local.to_ascii_lowercase().to_string(),
            attrs: attrs.into_iter().map(|a| (a.name.local.to_string(), a.value.to_string())).collect(),
        };
        let id = self.push(data, Some(name));
        if flags.template {
            // The template's contents live in a fragment that is not part of the tree; give it
            // the next slot so `get_template_contents` can find it.
            self.push(NodeData::Other, None);
        }
        id
    }

    fn create_comment(&self, _text: StrTendril) -> NodeId {
        self.push(NodeData::Other, None)
    }

    fn create_pi(&self, _target: StrTendril, _data: StrTendril) -> NodeId {
        self.push(NodeData::Other, None)
    }

    fn append(&self, parent: &NodeId, child: NodeOrText<NodeId>) {
        self.insert(*parent, None, child);
    }

    fn append_based_on_parent_node(&self, element: &NodeId, prev_element: &NodeId, child: NodeOrText<NodeId>) {
        if self.nodes.borrow()[*element].parent.is_some() {
            self.append_before_sibling(element, child);
        } else {
            self.append(prev_element, child);
        }
    }

    fn append_doctype_to_document(&self, _name: StrTendril, _public_id: StrTendril, _system_id: StrTendril) {
        let id = self.push(NodeData::Other, None);
        self.insert(DOCUMENT, None, NodeOrText::AppendNode(id));
    }

    fn get_template_contents(&self, target: &NodeId) -> NodeId {
        target + 1
    }

    fn same_node(&self, x: &NodeId, y: &NodeId) -> bool {
        x == y
    }

    fn set_quirks_mode(&self, _mode: QuirksMode) {}

    fn append_before_sibling(&self, sibling: &NodeId, new_node: NodeOrText<NodeId>) {
        let (parent, at) = {
            let nodes = self.nodes.borrow();
            let Some(parent) = nodes[*sibling].parent else { return };
            let at = nodes[parent].children.iter().position(|c| c == sibling).unwrap_or(0);
            (parent, at)
        };
        if let NodeOrText::AppendNode(id) = &new_node
            && self.nodes.borrow()[*id].parent == Some(parent)
        {
            // Moving a node within the same parent: detach first, then recompute the position.
            Self::detach(&mut self.nodes.borrow_mut(), *id);
            let at = self.nodes.borrow()[parent].children.iter().position(|c| c == sibling).unwrap_or(0);
            self.insert(parent, Some(at), new_node);
            return;
        }
        self.insert(parent, Some(at), new_node);
    }

    fn add_attrs_if_missing(&self, target: &NodeId, attrs: Vec<Attribute>) {
        if let NodeData::Element { attrs: have, .. } = &mut self.nodes.borrow_mut()[*target].data {
            for a in attrs {
                let name = a.name.local.to_string();
                if !have.iter().any(|(n, _)| *n == name) {
                    have.push((name, a.value.to_string()));
                }
            }
        }
    }

    fn remove_from_parent(&self, target: &NodeId) {
        Self::detach(&mut self.nodes.borrow_mut(), *target);
    }

    fn reparent_children(&self, node: &NodeId, new_parent: &NodeId) {
        let mut nodes = self.nodes.borrow_mut();
        let kids = std::mem::take(&mut nodes[*node].children);
        for &k in &kids {
            nodes[k].parent = Some(*new_parent);
        }
        nodes[*new_parent].children.extend(kids);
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
