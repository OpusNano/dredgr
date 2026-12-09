//! dredgr-engine's HTML tokenizer and tree builder, and its XML reader: no panic, consistent
//! tree links, no element deeper than 512 (`html` 1 deep, a template's contents its children), and
//! tokens as the tree builder expects them.
//!
//! The input's first byte picks what runs (its value modulo 4): a document parse with scripting
//! on, one with scripting off, the tokenizer alone, or both XML readers. For the tokenizer, the
//! byte's next three bits pick the start state (modulo 6), the next one whether it is given a
//! last start tag, and the next one whether CDATA sections are allowed. The rest of the input,
//! read as UTF-8 with invalid sequences replaced, is the text.

use dredgr_engine::html::tokenizer::{self, Attrs, Doctype, Span, State, Tag, Tokenizer};
use dredgr_engine::html::{DOCUMENT, Document, Kind, NodeId};

const STATES: [State; 6] =
    [State::Data, State::Rcdata, State::Rawtext, State::ScriptData, State::Plaintext, State::CdataSection];

/// Panics when a parse panics, leaves the tree inconsistent or too deep, or the tokenizer emits
/// a token the tree builder could not take.
pub fn check(input: &[u8]) {
    let Some((&head, data)) = input.split_first() else { return };
    let text = String::from_utf8_lossy(data);
    match head % 4 {
        0 | 1 => check_tree(&Document::parse_with_scripting(&text, head % 4 == 0), true),
        2 => check_tokens(&text, head >> 2),
        _ => {
            for doc in [Document::parse_xml(&text), Document::parse_xml_qualified(&text)].into_iter().flatten() {
                check_tree(&doc, false);
            }
        }
    }
}

fn check_tokens(text: &str, bits: u8) {
    let state = STATES[usize::from(bits & 7) % STATES.len()];
    let last = match state {
        State::Rcdata => "title",
        State::Rawtext => "style",
        State::ScriptData => "script",
        _ => "plaintext",
    };
    let input = tokenizer::preprocess(text);
    let mut tokenizer = Tokenizer::new(&input);
    tokenizer.set_state(state, (bits & 8 != 0).then_some(last));
    let mut sink = Checker { cdata: bits & 16 != 0, ..Checker::default() };
    tokenizer.run(&mut sink);
    assert!(sink.eof, "the tokenizer stopped without reporting the end of the input");
}

/// A sink that keeps every attribute in its storage, as the tree builder's arena does, and
/// switches state on the tags the tree builder switches on.
#[derive(Default)]
struct Checker {
    cdata: bool,
    eof: bool,
    attr_text: String,
    attr_spans: Vec<[Span; 2]>,
}

impl Checker {
    fn token(&self) {
        assert!(!self.eof, "a token after the end of the input");
    }

    fn name(name: &str) {
        assert!(!name.is_empty(), "an empty tag name");
        assert!(!name.bytes().any(|b| b.is_ascii_uppercase()), "tag name {name:?} is not lower case");
    }
}

impl tokenizer::Sink for Checker {
    fn start_tag(&mut self, tag: &mut Tag<'_>) -> Option<State> {
        self.token();
        Checker::name(tag.name());
        assert_eq!(
            self.attr_spans.len(),
            tag.first_attr() as usize + tag.attr_count(),
            "storage holds more than the tag's attributes"
        );
        let names: Vec<&str> = tag.attrs(&self.attr_text, &self.attr_spans).map(|(n, _)| n).collect();
        for (i, n) in names.iter().enumerate() {
            assert!(!n.bytes().any(|b| b.is_ascii_uppercase()), "attribute name {n:?} is not lower case");
            assert!(!names[..i].contains(n), "attribute {n:?} twice");
        }
        match tag.name() {
            "title" | "textarea" => Some(State::Rcdata),
            "style" | "xmp" | "iframe" | "noembed" | "noframes" => Some(State::Rawtext),
            "script" => Some(State::ScriptData),
            "plaintext" => Some(State::Plaintext),
            _ => None,
        }
    }

    fn end_tag(&mut self, tag: &mut Tag<'_>) {
        self.token();
        Checker::name(tag.name());
        assert!(
            self.attr_spans.len() == tag.first_attr() as usize && tag.attr_count() == 0,
            "an end tag's attributes were kept"
        );
    }

    fn text(&mut self, _: &str) {
        self.token();
    }

    fn comment(&mut self, _: &str) {
        self.token();
    }

    fn doctype(&mut self, _: Doctype) {
        self.token();
    }

    fn eof(&mut self) {
        self.token();
        self.eof = true;
    }

    fn cdata_allowed(&self) -> bool {
        self.cdata
    }

    fn attrs(&mut self) -> Attrs<'_> {
        Attrs { text: &mut self.attr_text, spans: &mut self.attr_spans }
    }
}

/// Every node's links agree with its neighbours', the tree has no cycle, every element's position
/// is right, and the document's walks see what the links say. For HTML, no element has an
/// attribute twice, and none is deeper than 512 (`html` 1 deep, a template's contents its
/// children), as Prowlarr 3.1 limits nesting (`rig/defs/dredgrprobenest.yml`).
pub(crate) fn check_tree(doc: &Document, html: bool) {
    let count = doc.node_count();
    assert!(matches!(doc.kind(DOCUMENT), Kind::Document) && doc.parent(DOCUMENT).is_none());
    for id in 0..count {
        check_node(doc, id, html);
    }

    let mut seen = vec![false; count];
    let mut elements = Vec::new();
    let mut text = String::new();
    let mut stack = vec![(DOCUMENT, true, 0)];
    while let Some((id, in_tree, depth)) = stack.pop() {
        assert!(!seen[id], "node {id} reached twice");
        seen[id] = true;
        if html && doc.is_element(id) {
            assert!(depth <= 512, "element {id} ({}) is {depth} deep", doc.name(id));
        }
        if in_tree {
            match doc.kind(id) {
                Kind::Element => elements.push(id),
                Kind::Text(t) => text.push_str(t),
                _ => {}
            }
        }
        if let Some(contents) = doc.template_contents(id) {
            assert!(doc.is_element(id) && doc.name(id) == "template", "contents of a {:?}", doc.kind(id));
            stack.push((contents, false, depth));
        }
        let children: Vec<NodeId> = doc.children(id).collect();
        stack.extend(children.into_iter().rev().map(|c| (c, in_tree, depth + 1)));
    }
    assert!(doc.descendants(DOCUMENT).eq(elements.iter().copied()), "descendants differ from the links");
    assert_eq!(doc.text(DOCUMENT), text, "text differs from the links");
}

fn check_node(doc: &Document, id: NodeId, html: bool) {
    let count = doc.node_count();
    let kind = doc.kind(id);
    if doc.is_element(id) {
        assert!(!doc.name(id).is_empty(), "element {id} has no name");
        let names: Vec<&str> = doc.attrs(id).map(|(n, _)| n).collect();
        if html {
            for (i, n) in names.iter().enumerate() {
                assert!(!names[..i].contains(n), "element {id} has attribute {n:?} twice");
            }
        }
    }
    let parent = doc.parent(id);
    match parent {
        None => {
            assert!(doc.prev_sibling(id).is_none() && doc.next_sibling(id).is_none(), "node {id}: siblings, no parent");
        }
        Some(p) => {
            assert!(p < count, "node {id}: parent {p} out of range");
            assert!(
                matches!(doc.kind(p), Kind::Document | Kind::Element | Kind::Fragment),
                "node {id}: parent {p} is a {:?}",
                doc.kind(p)
            );
            assert!(!matches!(kind, Kind::Document | Kind::Fragment), "node {id}: a {kind:?} with a parent");
        }
    }
    if let Some(n) = doc.next_sibling(id) {
        assert!(doc.prev_sibling(n) == Some(id) && doc.parent(n) == parent, "node {id}: next {n} disagrees");
    }
    if let Some(p) = doc.prev_sibling(id) {
        assert!(doc.next_sibling(p) == Some(id) && doc.parent(p) == parent, "node {id}: prev {p} disagrees");
    }

    let (first, last) = (doc.first_child(id), doc.last_child(id));
    assert_eq!(first.is_none(), last.is_none(), "node {id}: one of first and last child");
    if matches!(kind, Kind::Text(_) | Kind::Comment(_) | Kind::Doctype { .. }) {
        assert!(first.is_none(), "node {id}: a {kind:?} with children");
    }
    let mut seen = 0;
    let mut prev = None;
    let mut elements = 0;
    let mut child = first;
    while let Some(c) = child {
        seen += 1;
        assert!(seen < count, "node {id}: a cycle in its children");
        assert!(doc.parent(c) == Some(id) && doc.prev_sibling(c) == prev, "node {id}: child {c} disagrees");
        if doc.is_element(c) {
            elements += 1;
        }
        prev = Some(c);
        child = doc.next_sibling(c);
    }
    assert_eq!(prev, last, "node {id}: last child");
    let mut position = 0;
    for c in doc.element_children(id) {
        position += 1;
        assert_eq!(doc.element_position(c), (position, elements), "element {c}: position");
    }

    let mut up = id;
    for _ in 0..count {
        match doc.parent(up) {
            Some(p) => up = p,
            None => return,
        }
    }
    panic!("node {id}: a cycle above it");
}
