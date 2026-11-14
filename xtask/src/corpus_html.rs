//! L3 of the corpus run for HTML definitions: a page of rows built from the definition's own CSS
//! selectors, which Prowlarr and dredgr then both read (the JSON counterpart is `corpus_pages`).
//!
//! The page is a small tree of elements. The rows selector's compounds are made from the body
//! down (tags, ids, classes, attributes that satisfy its operators, `:nth-child` positions with
//! empty elements before them, `:has(...)` below the row, `:contains(...)` as text), with the
//! wrappers the HTML parser would otherwise insert or foster-parent away (`tbody`, `tr`, `td`).
//! Each field selector is then looked up on the page as it stands, by dredgr's own selector
//! matcher on the rendered page: when it already finds an element (the first in document order,
//! as `querySelector` does), the field reads that one; otherwise the longest prefix of its
//! compounds that finds something is the anchor, and the rest is made below it. A field's value
//! goes into the element's text or into its `attribute`, from the same candidate lists as JSON
//! pages (by what the field is), shaped to pass the field's first filters (a `regexp` pattern is
//! sampled with the candidate in its first group; `querystring` and `split` wrap it) and the
//! attribute operators of its element. `case` keys are made below the field's element, a
//! different key in each row (none in one row when `*` catches it). Elements made only for
//! optional fields are left out of the last row.
//!
//! The page is checked locally first, as JSON pages are: the rows selector must find exactly the
//! rows made, and dredgr's engine must read every row. A failing field moves its values to the
//! next candidate. Which candidate wins says nothing about correctness: Prowlarr's reading of the
//! same page is what the run compares.

use dredgr_engine::categories::CategoryMap;
use dredgr_engine::css::shape::{AttrOp, Combinator, Complex, Compound, Part};
use dredgr_engine::css::Selector;
use dredgr_engine::definition::{Definition, Field};
use dredgr_engine::html::{DOCUMENT, Document};
use dredgr_engine::search::{Config, Outcome, SearchError};
use regex_syntax::hir::{Class, Hir, HirKind};

use crate::corpus_pages::{Generated, Role, Settings, advance_by, candidates, field_of, reads_of, role, text_of};
use crate::corpus_search::Page;

const MIN_ROWS: usize = 4;
const MAX_ROWS: usize = 8;
const MAX_TRIES: usize = 60;
/// The attribute that ties a rendered element to its node while the page is being built.
const MARK: &str = "data-dredgr-node";

const VOID: [&str; 14] = ["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"];

#[derive(Clone, Debug)]
enum AttrVal {
    Fixed(String),
    /// A slot's value, made to pass the element's operators on this attribute.
    Slot(usize),
}

#[derive(Clone, Debug)]
enum Kid {
    El(usize),
    Text(String),
    Slot(usize),
    /// What a `:contains(...)` asks of the element's text: written before the values, unless a
    /// value below the element already holds it (`:contains(":")` on a time).
    Contains(String),
}

#[derive(Clone, Debug)]
struct Node {
    tag: String,
    id: Option<String>,
    classes: Vec<String>,
    attrs: Vec<(String, AttrVal)>,
    /// Operators an attribute's value must pass, from the compounds that made the element.
    ops: Vec<(String, AttrOp, String)>,
    kids: Vec<Kid>,
    parent: Option<usize>,
    /// Made only to hold an `:nth-child` position; becomes a real element when a compound
    /// needs that position.
    filler: bool,
    /// Kept after every later sibling (`:last-child`, `:nth-last-child`).
    tail: bool,
    /// Its position among its siblings matters (`:nth-child`, `+`, `~`); an element without one
    /// gives its place up to one that needs it.
    pinned: bool,
    /// Present in these rows only (`case` keys).
    only: Option<Vec<bool>>,
    /// Some required field, or the rows selector, needs it; the others are left out of the last
    /// row of a page.
    required: bool,
}

impl Node {
    fn new(tag: &str, parent: Option<usize>) -> Node {
        Node { tag: tag.into(), id: None, classes: Vec::new(), attrs: Vec::new(), ops: Vec::new(), kids: Vec::new(), parent, filler: false, tail: false, pinned: false, only: None, required: false }
    }
}

/// A value read by fields: an element's text or one of its attributes.
#[derive(Debug)]
struct Slot {
    node: usize,
    attr: Option<String>,
    fields: Vec<String>,
    /// Text every `:contains(...)` of the element asks for, put before the value.
    candidates: Vec<Vec<String>>,
    choice: usize,
}

struct Model {
    nodes: Vec<Node>,
    slots: Vec<Slot>,
    /// The row element, rendered once per row.
    row: usize,
    /// Empty elements of the row's tag put before the first row.
    lead: usize,
    rows: usize,
    omit: bool,
    /// Nodes made now are present in some rows only (`case` keys): they take no filler's place,
    /// or the rows without them would lose a position.
    conditional: bool,
}

const HTML: usize = 0;
const BODY: usize = 2;

impl Model {
    fn new(rows: usize) -> Model {
        let mut nodes = vec![Node::new("html", None), Node::new("head", Some(HTML)), Node::new("body", Some(HTML))];
        nodes[HTML].kids = vec![Kid::El(1), Kid::El(BODY)];
        let mut title = Node::new("title", Some(1));
        title.kids = vec![Kid::Text("Torrents".into())];
        nodes.push(title);
        nodes[1].kids = vec![Kid::El(3)];
        Model { nodes, slots: Vec::new(), row: BODY, lead: 0, rows, omit: false, conditional: false }
    }

    fn add(&mut self, node: Node) -> usize {
        self.nodes.push(node);
        self.nodes.len() - 1
    }

    /// Appends `kid` to `parent`, before any kept-last kids; an element that needs no position
    /// takes the place of an empty filler of its tag instead, so no numbered position moves.
    fn push_kid(&mut self, parent: usize, kid: Kid) {
        if let Kid::El(e) = kid
            && !self.conditional
            && !self.nodes[e].pinned
            && !self.nodes[e].filler
            && let Some(i) = self.nodes[parent].kids.iter().position(|k| matches!(k, Kid::El(f) if self.nodes[*f].filler && !self.nodes[*f].tail && self.nodes[*f].tag == self.nodes[e].tag))
        {
            self.nodes[parent].kids[i] = kid;
            return;
        }
        let kids = &self.nodes[parent].kids;
        let at = kids.iter().position(|k| matches!(k, Kid::El(e) if self.nodes[*e].tail)).unwrap_or(kids.len());
        self.nodes[parent].kids.insert(at, kid);
    }

    fn element_kids(&self, parent: usize) -> Vec<usize> {
        self.nodes[parent].kids.iter().filter_map(|k| if let Kid::El(e) = k { Some(*e) } else { None }).collect()
    }

    /// Marks `n` and its ancestors as needed by a required field.
    fn require(&mut self, mut n: usize) {
        loop {
            self.nodes[n].required = true;
            match self.nodes[n].parent {
                Some(p) => n = p,
                None => break,
            }
        }
    }

    // --- rendering ---

    fn render(&self, marks: bool) -> String {
        let mut out = String::from("<!DOCTYPE html>\n");
        self.render_node(HTML, None, marks, &mut out);
        out.push('\n');
        out
    }

    fn render_node(&self, n: usize, row: Option<usize>, marks: bool, out: &mut String) {
        let node = &self.nodes[n];
        if let (Some(only), Some(r)) = (&node.only, row)
            && !only[r]
        {
            return;
        }
        if let Some(r) = row
            && self.omit
            && r + 1 == self.rows
            && !node.required
        {
            return;
        }
        if n == self.row && row.is_none() {
            for _ in 0..self.lead {
                out.push_str(&format!("<{0}></{0}>", node.tag));
            }
            for r in 0..self.rows {
                self.render_node(n, Some(r), marks, out);
                out.push('\n');
            }
            return;
        }
        out.push('<');
        out.push_str(&node.tag);
        if marks {
            out.push_str(&format!(" {MARK}=\"{n}\""));
        }
        if let Some(id) = &node.id {
            attr_out(out, "id", id);
        }
        if !node.classes.is_empty() {
            attr_out(out, "class", &node.classes.join(" "));
        }
        for (name, v) in &node.attrs {
            let value = match v {
                AttrVal::Fixed(s) => s.clone(),
                AttrVal::Slot(s) => self.slot_value(*s, row.unwrap_or(0)),
            };
            attr_out(out, name, &value);
        }
        out.push('>');
        if VOID.contains(&node.tag.as_str()) {
            return;
        }
        for k in &node.kids {
            match k {
                Kid::El(e) => self.render_node(*e, row, marks, out),
                Kid::Text(t) => text_out(out, t),
                Kid::Slot(s) => text_out(out, &self.slot_value(*s, row.unwrap_or(0))),
                Kid::Contains(t) => {
                    let r = row.unwrap_or(0);
                    if !self.values_below(n, r).iter().any(|v| v.contains(t.trim_end())) {
                        text_out(out, t);
                    }
                }
            }
        }
        out.push_str("</");
        out.push_str(&node.tag);
        out.push('>');
    }

    /// The text values of the slots in the element and below it, in a row.
    fn values_below(&self, n: usize, row: usize) -> Vec<String> {
        let mut out = Vec::new();
        for k in &self.nodes[n].kids {
            match k {
                Kid::Slot(s) => out.push(self.slot_value(*s, row)),
                Kid::El(e) => out.extend(self.values_below(*e, row)),
                _ => {}
            }
        }
        out
    }

    fn slot_value(&self, s: usize, row: usize) -> String {
        let slot = &self.slots[s];
        // While the page is built, before values are chosen.
        let v = slot.candidates.get(slot.choice).map_or("value", |c| c[row].as_str());
        match &slot.attr {
            Some(a) => fit(v, self.nodes[slot.node].ops.iter().filter(|(n, _, _)| n == a).map(|(_, op, val)| (*op, val.as_str()))),
            None => v.to_string(),
        }
    }
}

fn attr_out(out: &mut String, name: &str, value: &str) {
    out.push(' ');
    out.push_str(name);
    out.push_str("=\"");
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn text_out(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
}

/// A value made to pass an element's operators on one attribute.
fn fit<'a>(value: &str, ops: impl Iterator<Item = (AttrOp, &'a str)>) -> String {
    let mut s = value.to_string();
    let digits = |s: &str| -> String {
        let d: String = s.chars().rev().take_while(char::is_ascii_digit).collect::<Vec<_>>().into_iter().rev().collect();
        if d.is_empty() { "1".into() } else { d }
    };
    for (op, v) in ops {
        // A relative form first when the operator's text is not an absolute address.
        if !v.starts_with("http")
            && s.starts_with("http")
            && matches!(op, AttrOp::Prefix | AttrOp::Equals)
            && let Some(i) = s.find("://").and_then(|i| s[i + 3..].find('/').map(|j| i + 3 + j + 1))
        {
            s = s[i..].to_string();
        }
        match op {
            AttrOp::Exists => {}
            AttrOp::Equals => s = v.to_string(),
            AttrOp::Prefix if !v.is_empty() && !s.starts_with(v) => {
                s = if v.ends_with(['=', '/', '-', '_']) && (link_like(&s) || is_digits(&s)) { format!("{v}{}", digits(&s)) } else { format!("{v}{s}") };
            }
            AttrOp::Substring if !v.is_empty() && !s.contains(v) => {
                s = if is_digits(&s) {
                    format!("{v}{}", digits(&s))
                } else if v.starts_with('&') {
                    format!("{s}{v}{}", digits(&s))
                } else if v.ends_with(['=', '/', '-', '_']) && link_like(&s) {
                    format!("{v}{}", digits(&s))
                } else {
                    format!("{v}{s}")
                };
            }
            AttrOp::Suffix if !v.is_empty() && !s.ends_with(v) => s = format!("{s}{v}"),
            AttrOp::Word if !v.is_empty() && !s.split_ascii_whitespace().any(|w| w == v) => s = if s.is_empty() { v.to_string() } else { format!("{s} {v}") },
            AttrOp::DashPrefix if s != v && !s.starts_with(&format!("{v}-")) => s = format!("{v}-{s}"),
            AttrOp::NotEqual if s == v => s.push('x'),
            _ => {}
        }
    }
    s
}

fn is_digits(s: &str) -> bool {
    s.chars().all(|c| c.is_ascii_digit())
}

/// Whether a value looks like a link (a whole one is replaced by an operator's own path).
fn link_like(s: &str) -> bool {
    s.starts_with('/') || s.starts_with("http") || s.starts_with('?') || s.contains(".php") || s.contains(".html")
}

/// A compound written back as CSS (for prefix look-ups).
fn css_of(compounds: &[(Combinator, Compound)]) -> String {
    let mut out = String::new();
    for (i, (comb, c)) in compounds.iter().enumerate() {
        if i > 0 {
            out.push_str(match comb {
                Combinator::Descendant => " ",
                Combinator::Child => " > ",
                Combinator::Adjacent => " + ",
                Combinator::Sibling => " ~ ",
            });
        }
        compound_css(c, &mut out);
    }
    out
}

fn quoted(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '\n' => out.push_str("\\a "),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn compound_css(c: &Compound, out: &mut String) {
    out.push_str(c.tag.as_deref().unwrap_or("*"));
    for p in &c.parts {
        match p {
            Part::Id(v) => out.push_str(&format!("[id={}]", quoted(v))),
            Part::Class(v) => out.push_str(&format!("[class~={}]", quoted(v))),
            Part::Attr { name, op, value, ignore_case } => {
                let o = match op {
                    AttrOp::Exists => {
                        out.push_str(&format!("[{name}]"));
                        continue;
                    }
                    AttrOp::Equals => "=",
                    AttrOp::Prefix => "^=",
                    AttrOp::Suffix => "$=",
                    AttrOp::Substring => "*=",
                    AttrOp::Word => "~=",
                    AttrOp::DashPrefix => "|=",
                    AttrOp::NotEqual => "!=",
                };
                out.push_str(&format!("[{name}{o}{}{}]", quoted(value), if *ignore_case { " i" } else { "" }));
            }
            Part::Nth { a, b, last, of_type } => {
                let name = match (last, of_type) {
                    (false, false) => "nth-child",
                    (true, false) => "nth-last-child",
                    (false, true) => "nth-of-type",
                    (true, true) => "nth-last-of-type",
                };
                out.push_str(&format!(":{name}({a}n{b:+})"));
            }
            Part::Root => out.push_str(":root"),
            Part::Scope => out.push_str(":scope"),
            Part::Empty => out.push_str(":empty"),
            Part::Not(list) => out.push_str(&format!(":not({})", list.iter().map(|c| css_of(&c.compounds)).collect::<Vec<_>>().join(", "))),
            Part::Has(list) => {
                let rel: Vec<String> = list
                    .iter()
                    .map(|c| {
                        let rest = &c.compounds[1..];
                        let lead = match rest.first().map(|r| r.0) {
                            Some(Combinator::Child) => "> ",
                            Some(Combinator::Adjacent) => "+ ",
                            Some(Combinator::Sibling) => "~ ",
                            _ => "",
                        };
                        format!("{lead}{}", css_of(rest))
                    })
                    .collect();
                out.push_str(&format!(":has({})", rel.join(", ")));
            }
            Part::Contains(t) => out.push_str(&format!(":contains({})", quoted(t))),
        }
    }
}

/// The wrappers the HTML parser needs between `parent` and a child named `child`, outermost
/// first (it would insert or foster-parent them otherwise).
fn wrappers(parent: &str, child: &str) -> Vec<&'static str> {
    let table_part = |t: &str| matches!(t, "tbody" | "thead" | "tfoot");
    let cell = |t: &str| matches!(t, "td" | "th");
    match parent {
        "table" => match child {
            "caption" | "colgroup" | "tbody" | "thead" | "tfoot" | "style" | "script" | "template" => vec![],
            "tr" => vec!["tbody"],
            c if cell(c) => vec!["tbody", "tr"],
            _ => vec!["tbody", "tr", "td"],
        },
        p if table_part(p) => match child {
            "tr" | "style" | "script" | "template" => vec![],
            c if cell(c) => vec!["tr"],
            _ => vec!["tr", "td"],
        },
        "tr" => match child {
            c if cell(c) => vec![],
            "style" | "script" | "template" => vec![],
            _ => vec!["td"],
        },
        _ => match child {
            "tr" => vec!["table", "tbody"],
            c if cell(c) => vec!["table", "tbody", "tr"],
            c if table_part(c) => vec!["table"],
            _ => vec![],
        },
    }
}

/// Every wrapper between `parent` and `child`, also those a wrapper itself needs (a `tr` in a
/// `tr` needs a cell, then a table in it).
fn wrapper_chain(parent: &str, child: &str) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    let mut p = parent.to_string();
    for _ in 0..4 {
        let w = wrappers(&p, child);
        if w.is_empty() {
            break;
        }
        out.extend(&w);
        p = w[w.len() - 1].to_string();
    }
    out
}

/// Whether text can go straight into an element of this name.
fn holds_text(tag: &str) -> bool {
    !matches!(tag, "table" | "tbody" | "thead" | "tfoot" | "tr" | "colgroup" | "select" | "html" | "head") && !VOID.contains(&tag)
}

/// The page as built so far, parsed: the document, the row elements the rows selector finds,
/// and the node each element stands for.
struct Parsed {
    doc: Document,
    rows: Vec<usize>,
}

impl Parsed {
    fn of(model: &Model, rows_sel: &Selector) -> Parsed {
        let doc = Document::parse(&model.render(true));
        let rows = rows_sel.select_all(&doc, DOCUMENT);
        Parsed { doc, rows }
    }

    fn node_of(&self, el: usize) -> Option<usize> {
        self.doc.attr(el, MARK).and_then(|v| v.parse().ok())
    }

    /// The node a field selector finds from the first row (itself included), as the engine
    /// looks it up.
    fn find(&self, sel: &Selector) -> Option<usize> {
        let row = *self.rows.first()?;
        let el = if sel.matches(&self.doc, row, row) { Some(row) } else { sel.select_first(&self.doc, row) };
        el.and_then(|e| self.node_of(e))
    }
}

/// Builds nodes for selectors.
struct Builder<'a> {
    m: Model,
    rows_sel: &'a Selector,
    /// Nodes made by the realization in progress (to mark `only` or `required`).
    made: Vec<usize>,
}

impl Builder<'_> {
    /// A new element for compound `c` reached from `from` through `comb`; the new node.
    fn make(&mut self, from: usize, comb: Combinator, c: &Compound, next: Option<&str>) -> usize {
        let tag = c.tag.clone().unwrap_or_else(|| {
            let parent_tag = match comb {
                Combinator::Descendant | Combinator::Child => self.m.nodes[from].tag.clone(),
                _ => self.m.nodes[from].parent.map(|p| self.m.nodes[p].tag.clone()).unwrap_or_default(),
            };
            // What the next compound names decides first (`.list > tbody` is a table).
            match (next, parent_tag.as_str()) {
                (Some("tbody" | "thead" | "tfoot" | "caption"), _) => "table".into(),
                (Some("tr"), "table") => "tbody".into(),
                (Some("tr"), _) => "table".into(),
                (Some("td" | "th"), _) => "tr".into(),
                (Some("li"), _) => "ul".into(),
                (Some("option"), _) => "select".into(),
                (_, "tr") => "td".into(),
                (_, "table" | "tbody" | "thead" | "tfoot") => "tr".into(),
                _ => "span".into(),
            }
        });
        // `html`, `body` and `head` are the page's own.
        match tag.as_str() {
            "html" => return HTML,
            "body" => return BODY,
            "head" => return 1,
            _ => {}
        }
        let nth = c.parts.iter().find_map(|p| match p {
            Part::Nth { a, b, last, of_type } => Some((*a, *b, *last, *of_type)),
            _ => None,
        });
        let (parent, after) = match comb {
            Combinator::Descendant | Combinator::Child => {
                let mut parent = from;
                if comb == Combinator::Descendant {
                    for w in wrapper_chain(&self.m.nodes[from].tag.clone(), &tag) {
                        let n = self.m.add(Node::new(w, Some(parent)));
                        self.m.push_kid(parent, Kid::El(n));
                        self.made.push(n);
                        parent = n;
                    }
                }
                (parent, None)
            }
            Combinator::Adjacent | Combinator::Sibling => (self.m.nodes[from].parent.unwrap_or(BODY), Some(from)),
        };
        let n = self.m.add(Node::new(&tag, Some(parent)));
        self.made.push(n);
        self.place(parent, after, n, nth);
        self.apply(n, c);
        n
    }

    /// Gives node `n` what compound `c` asks for: id, classes, attributes passing their
    /// operators, the text of `:contains(...)`, and what `:has(...)` finds below it.
    fn apply(&mut self, n: usize, c: &Compound) {
        let tag = self.m.nodes[n].tag.clone();
        for p in &c.parts {
            let node = &mut self.m.nodes[n];
            match p {
                Part::Id(v) => node.id = Some(v.clone()),
                Part::Class(v) => {
                    if !node.classes.contains(v) {
                        node.classes.push(v.clone());
                    }
                }
                Part::Attr { name, op, value, .. } => {
                    if name == "id" && *op == AttrOp::Equals {
                        node.id = Some(value.clone());
                    } else if name == "class" && matches!(op, AttrOp::Equals | AttrOp::Word) {
                        node.classes.push(value.clone());
                    } else {
                        node.ops.push((name.clone(), *op, value.clone()));
                        if !node.attrs.iter().any(|(n, _)| n == name) {
                            node.attrs.push((name.clone(), AttrVal::Fixed(String::new())));
                        }
                    }
                }
                Part::Contains(t) => {
                    // A piece of a day word is that word (`:contains("day")` before a time).
                    let word = ["Today", "Yesterday"].into_iter().find(|w| t.len() >= 3 && w.contains(t.as_str())).unwrap_or(t);
                    let w = self.wrap_text(n);
                    self.m.nodes[w].kids.insert(0, Kid::Contains(format!("{word} ")));
                }
                _ => {}
            }
        }
        // Fixed attribute values pass their operators.
        let node = &mut self.m.nodes[n];
        for i in 0..node.attrs.len() {
            if matches!(node.attrs[i].1, AttrVal::Slot(_)) {
                continue;
            }
            let name = node.attrs[i].0.clone();
            let ops: Vec<(AttrOp, &str)> = node.ops.iter().filter(|(n, _, _)| *n == name).map(|(_, o, v)| (*o, v.as_str())).collect();
            let start = if ops.iter().any(|(o, _)| *o == AttrOp::Prefix || *o == AttrOp::Substring) { "1001" } else { "" };
            node.attrs[i].1 = AttrVal::Fixed(fit(start, ops.into_iter()));
        }
        let _ = tag;
        for p in &c.parts {
            if let Part::Has(rels) = p
                && let Some(rel) = rels.first()
            {
                self.make_chain(n, &rel.compounds[1..]);
            }
        }
    }

    /// A node under `n` that can hold text (`n` itself when it can).
    fn wrap_text(&mut self, n: usize) -> usize {
        let tag = self.m.nodes[n].tag.clone();
        if holds_text(&tag) {
            return n;
        }
        let mut parent = n;
        for w in wrapper_chain(&tag, "span") {
            let x = self.m.add(Node::new(w, Some(parent)));
            self.m.push_kid(parent, Kid::El(x));
            self.made.push(x);
            parent = x;
        }
        if VOID.contains(&tag.as_str()) || parent == n {
            return n;
        }
        parent
    }

    /// Puts `n` among the kids of `parent`: after `after` when given, at its `:nth-child`
    /// position (with fillers before it, or taking a filler's place), or last.
    fn place(&mut self, parent: usize, after: Option<usize>, n: usize, nth: Option<(i32, i32, bool, bool)>) {
        if nth.is_some() || after.is_some() {
            self.m.nodes[n].pinned = true;
        }
        if let Some(a) = after {
            let at = self.m.nodes[parent].kids.iter().position(|k| matches!(k, Kid::El(e) if *e == a)).map_or(self.m.nodes[parent].kids.len(), |i| i + 1);
            self.m.nodes[parent].kids.insert(at, Kid::El(n));
            return;
        }
        let tag = self.m.nodes[n].tag.clone();
        let Some((a, b, last, of_type)) = nth else {
            self.m.push_kid(parent, Kid::El(n));
            return;
        };
        // The smallest position a*k + b >= 1.
        let pos = if a == 0 {
            b.max(1)
        } else {
            (1..=40).find(|&p| {
                let d = p - b;
                d % a == 0 && d / a >= 0
            })
            .unwrap_or(1)
        } as usize;
        if last {
            // Counted from the end, among the kids kept last (every other kid comes before them).
            self.m.nodes[n].tail = true;
            loop {
                let tails: Vec<usize> = self.m.element_kids(parent).into_iter().filter(|&e| self.m.nodes[e].tail && e != n && (!of_type || self.m.nodes[e].tag == tag)).collect();
                let first_tail = |m: &Model| m.nodes[parent].kids.iter().position(|k| matches!(k, Kid::El(e) if m.nodes[*e].tail && *e != n)).unwrap_or(m.nodes[parent].kids.len());
                if tails.len() >= pos {
                    let at = tails[tails.len() - pos];
                    let i = self.m.nodes[parent].kids.iter().position(|k| matches!(k, Kid::El(e) if *e == at)).expect("kid");
                    if self.m.nodes[at].filler && self.m.nodes[at].tag == tag {
                        self.m.nodes[parent].kids[i] = Kid::El(n);
                    } else {
                        self.m.nodes[parent].kids.insert(i + 1, Kid::El(n));
                    }
                    return;
                }
                let at = first_tail(&self.m);
                if tails.len() + 1 == pos {
                    self.m.nodes[parent].kids.insert(at, Kid::El(n));
                    return;
                }
                let mut f = Node::new(&tag, Some(parent));
                f.filler = true;
                f.tail = true;
                let f = self.m.add(f);
                self.m.nodes[parent].kids.insert(at, Kid::El(f));
            }
        }
        let counts = |m: &Model, e: usize| !of_type || m.nodes[e].tag == tag;
        loop {
            let kids: Vec<usize> = self.m.element_kids(parent).into_iter().filter(|&e| counts(&self.m, e) && !self.m.nodes[e].tail).collect();
            if kids.len() >= pos {
                let at = kids[pos - 1];
                let i = self.m.nodes[parent].kids.iter().position(|k| matches!(k, Kid::El(e) if *e == at)).expect("kid");
                if self.m.nodes[at].filler && self.m.nodes[at].tag == tag {
                    // The new element takes the filler's place.
                    self.m.nodes[parent].kids[i] = Kid::El(n);
                } else if !self.m.nodes[at].pinned && !self.m.nodes[at].filler {
                    // An element that needs no position moves to the end.
                    self.m.nodes[parent].kids[i] = Kid::El(n);
                    self.m.push_kid(parent, Kid::El(at));
                } else {
                    self.m.nodes[parent].kids.insert(i, Kid::El(n));
                }
                return;
            }
            if kids.len() + 1 == pos {
                self.m.push_kid(parent, Kid::El(n));
                return;
            }
            let mut f = Node::new(&tag, Some(parent));
            f.filler = true;
            let f = self.m.add(f);
            self.m.push_kid(parent, Kid::El(f));
        }
    }

    /// Makes `compounds` from `from` on (a relative chain); the last node made.
    fn make_chain(&mut self, from: usize, compounds: &[(Combinator, Compound)]) -> usize {
        let mut cur = from;
        for (i, (comb, c)) in compounds.iter().enumerate() {
            if is_scope(c) {
                continue;
            }
            cur = self.make(cur, *comb, c, compounds.get(i + 1).and_then(|n| n.1.tag.as_deref()));
        }
        cur
    }

    /// The node a field selector (relative to the row) reads: found on the page as it stands,
    /// or made below the deepest prefix that finds something.
    fn realize(&mut self, complex: &Complex) -> usize {
        let comps = &complex.compounds;
        let row = self.m.row;
        let full = Selector::new(&css_of(comps)).ok();
        let works = |b: &Builder<'_>| {
            let parsed = Parsed::of(&b.m, b.rows_sel);
            parsed.rows.len() == b.m.rows && full.as_ref().is_some_and(|f| parsed.find(f).is_some())
        };
        let (saved, made) = (self.m.nodes.clone(), self.made.len());
        let n = self.realize_below(comps);
        if works(self) || comps[0].1.tag.as_deref() != Some(self.m.nodes[row].tag.as_str()) || comps[0].1.parts.iter().any(|p| matches!(p, Part::Nth { .. })) {
            return n;
        }
        // A first compound naming the row's own tag can be the row itself (`tr[data-description]`,
        // when a `tr` below the row cannot be made): tried when below did not work.
        let (below, below_made) = (std::mem::replace(&mut self.m.nodes, saved), self.made.split_off(made));
        let first = comps[0].1.clone();
        self.apply(row, &first);
        let m = self.realize_below(comps);
        if works(self) {
            return m;
        }
        self.m.nodes = below;
        self.made.truncate(made);
        self.made.extend(below_made);
        n
    }

    /// [`Builder::realize`] without trying the row itself: the node found on the page as it
    /// stands, or made below the deepest prefix that finds something.
    fn realize_below(&mut self, comps: &[(Combinator, Compound)]) -> usize {
        let parsed = Parsed::of(&self.m, self.rows_sel);
        for k in (1..=comps.len()).rev() {
            let Ok(sel) = Selector::new(&css_of(&comps[..k])) else { continue };
            if let Some(n) = parsed.find(&sel) {
                // A filler found as it is becomes a real element; one found as a last child
                // stays last.
                self.m.nodes[n].filler = false;
                if comps[k - 1].1.parts.iter().any(|p| matches!(p, Part::Nth { last: true, .. })) {
                    self.m.nodes[n].tail = true;
                    self.m.nodes[n].pinned = true;
                }
                if k == comps.len() {
                    return n;
                }
                return self.make_chain(n, &comps[k..]);
            }
        }
        let row = self.m.row;
        self.make_chain(row, comps)
    }
}

fn is_scope(c: &Compound) -> bool {
    c.tag.is_none() && !c.parts.is_empty() && c.parts.iter().all(|p| matches!(p, Part::Scope))
}

/// A page for an HTML definition, checked with `check` (dredgr's engine on the page; the search
/// must find every row).
pub(crate) fn html_page(def: &Definition, cats: &CategoryMap, config: &Config, site: &str, check: &mut dyn FnMut(&Page) -> Result<Outcome, SearchError>) -> Result<Generated, String> {
    let settings = Settings(config);
    let render = |t: &dredgr_engine::definition::Tpl| -> Result<String, String> { t.render(&settings).map_err(|e| format!("{e}")) };
    let rows_text = render(&def.search.rows.selector.as_ref().ok_or("no rows selector")?.text).map_err(|e| format!("rows selector: {e}"))?;
    let rows_sel = Selector::new(&rows_text).map_err(|e| format!("rows selector: {e}"))?;
    if def.search.rows.after.is_some_and(|a| a > 0) {
        return Err("rows.after is not generated yet".into());
    }
    if def.search.rows.date_headers.is_some() {
        return Err("rows.dateheaders is not generated yet".into());
    }
    let case_rows = def.search.fields.iter().map(|f| f.selector.case().len() + 1).max().unwrap_or(0);
    let n = case_rows.clamp(MIN_ROWS, MAX_ROWS);
    let mut b = Builder { m: Model::new(n), rows_sel: &rows_sel, made: Vec::new() };

    // The rows: the first complex selector of the list, from the document down.
    let shape = rows_sel.shape();
    let rows_chain = &shape[0].compounds;
    let mut cur = HTML;
    for (i, (comb, c)) in rows_chain.iter().enumerate() {
        if c.parts.iter().any(|p| matches!(p, Part::Root)) && c.tag.is_none() {
            cur = HTML;
            continue;
        }
        let comb = if i == 0 && !matches!(c.tag.as_deref(), Some("html" | "body")) { Combinator::Descendant } else { *comb };
        let from = if i == 0 && !matches!(c.tag.as_deref(), Some("html" | "body")) { BODY } else { cur };
        cur = b.make(from, comb, c, rows_chain.get(i + 1).and_then(|n| n.1.tag.as_deref()));
    }
    b.m.row = cur;
    for &x in &b.made.clone() {
        b.m.require(x);
    }
    b.made.clear();
    // What the login's test looks for, outside the rows: a page of a session that is logged in
    // (without it Prowlarr logs in again and asks twice; L2's empty pages cover that).
    if let Some(test) = def.login.as_ref().and_then(|l| l.test.as_ref()).and_then(|t| t.selector.as_ref())
        && let Ok(text) = render(&test.text)
        && let Ok(css) = Selector::new(&text)
    {
        b.make_chain(BODY, &css.shape()[0].compounds);
        for &x in &b.made.clone() {
            b.m.nodes[x].required = true;
        }
        b.made.clear();
    }
    // Enough empty rows before the first one for its position to fit (`:not(:first-child)`).
    let lead = (0..=3).find(|&lead| {
        b.m.lead = lead;
        Parsed::of(&b.m, &rows_sel).rows.len() == n
    });
    b.m.lead = match lead {
        Some(l) => l,
        None => {
            debug_page(&b.m);
            return Err(format!("the rows selector `{rows_text}` does not find the {n} rows made for it"));
        }
    };

    // The fields: those whose selectors name positions first (so an element that needs no
    // position does not take one a later field names), otherwise in the definition's order.
    let mut keyed: Vec<(usize, &Field)> = Vec::new();
    let mut slot_fields: Vec<Vec<&Field>> = Vec::new();
    let positional = |f: &&Field| f.selector.selector.as_ref().is_some_and(|s| ["nth-", "first-", "last-", "only-"].iter().any(|p| s.text.as_str().contains(p)));
    let mut order: Vec<&Field> = def.search.fields.iter().collect();
    order.sort_by_key(|f| !positional(f));
    for f in order {
        let sel = &f.selector;
        if sel.text.is_some() {
            continue;
        }
        let required = !(sel.optional || sel.default().is_some());
        let node = match &sel.selector {
            None => b.m.row,
            Some(s) => {
                let Ok(text) = render(&s.text) else { continue };
                let Ok(css) = Selector::new(&text) else { continue };
                b.made.clear();
                b.realize(&css.shape()[0])
            }
        };
        if required {
            b.m.require(node);
        }
        if !sel.case().is_empty() {
            keyed.push((node, f));
        }
        // The value: the element's text or the attribute. A `case` field's value comes from its
        // keys, and a field without selector reads the whole row.
        if !sel.case().is_empty() || (sel.selector.is_none() && sel.attribute.is_none()) {
            continue;
        }
        let attr = sel.attribute.clone();
        let target = match &attr {
            Some(_) => node,
            None => b.wrap_text(node),
        };
        let slot = match b.m.slots.iter().position(|s| s.node == target && s.attr == attr) {
            Some(i) => {
                b.m.slots[i].fields.push(f.name.clone());
                slot_fields[i].push(f);
                i
            }
            None => {
                b.m.slots.push(Slot { node: target, attr: attr.clone(), fields: vec![f.name.clone()], candidates: Vec::new(), choice: 0 });
                slot_fields.push(vec![f]);
                let i = b.m.slots.len() - 1;
                match &attr {
                    Some(a) => {
                        let attrs = &mut b.m.nodes[target].attrs;
                        match attrs.iter_mut().find(|(x, _)| x == a) {
                            Some(kv) => kv.1 = AttrVal::Slot(i),
                            None => attrs.push((a.clone(), AttrVal::Slot(i))),
                        }
                    }
                    None => {
                        if holds_text(&b.m.nodes[target].tag) {
                            b.m.nodes[target].kids.push(Kid::Slot(i));
                        }
                    }
                }
                i
            }
        };
        let _ = slot;
    }
    // `case` keys below their field's element, one key per row.
    for (node, f) in keyed {
        let keys: Vec<&str> = f.selector.case().iter().map(|(k, _)| k.as_str()).collect();
        let star = keys.contains(&"*");
        let keys: Vec<&str> = keys.into_iter().filter(|k| *k != "*").collect();
        if keys.is_empty() {
            continue;
        }
        for (ki, key) in keys.iter().enumerate() {
            let Ok(css) = Selector::new(key) else { continue };
            let shape = css.shape();
            if shape[0].compounds.iter().any(|(_, c)| c.parts.iter().any(|p| matches!(p, Part::Root))) {
                continue;
            }
            let rows: Vec<bool> = (0..n).map(|i| if star && i == keys.len() { false } else { i % keys.len() == ki }).collect();
            b.made.clear();
            b.m.conditional = true;
            b.make_chain(node, &shape[0].compounds);
            b.m.conditional = false;
            for &x in &b.made.clone() {
                b.m.nodes[x].only = Some(rows.clone());
                b.m.nodes[x].required = true;
            }
        }
    }
    // Values.
    for (i, fields) in slot_fields.iter().enumerate() {
        let attr = b.m.slots[i].attr.clone().unwrap_or_default();
        // The field whose values are the hardest to read decides (a date over a title).
        let mut fields: Vec<Field> = fields.iter().map(|f| (*f).clone()).collect();
        fields.sort_by_key(priority);
        // A value a template field parses as a date (`{{ .Result.date_raw }} +08:00` through
        // `dateparse`) is a date in that layout, without the zone the template adds.
        for f in &mut fields {
            if !f.selector.filters.iter().any(|x| x.name == "dateparse")
                && let Some(layout) = consumer_layout(def, &f.name)
            {
                f.selector.filters.push(dredgr_engine::definition::Filter { name: "dateparse".into(), args: vec![layout], compiled: None });
            }
        }
        let fields: Vec<&Field> = fields.iter().collect();
        let fields = &fields;
        let raw: Vec<Vec<serde_json::Value>> = candidates(fields, &attr, cats, site, n, i).into_iter().filter(|c| c.iter().all(|v| !v.is_array() && !v.is_object())).collect();
        // Values that went into their pattern whole first (a date the pattern samples around
        // instead, `1111-11-11`, reads as a date no site shows).
        let shaped: Vec<(Vec<String>, bool)> = raw
            .iter()
            .map(|c| {
                let vals: Vec<(String, bool)> = c.iter().map(|v| shape_value(&text_of(v), fields)).collect();
                let whole = vals.iter().all(|(_, w)| *w);
                (vals.into_iter().map(|(v, _)| v).collect(), whole)
            })
            .collect();
        let mut all: Vec<Vec<String>> = shaped.iter().filter(|(_, w)| *w).map(|(v, _)| v.clone()).collect();
        all.extend(shaped.into_iter().filter(|(_, w)| !*w).map(|(v, _)| v));
        for c in raw.iter().map(|c| c.iter().map(text_of).collect::<Vec<_>>()) {
            if !all.contains(&c) {
                all.push(c);
            }
        }
        b.m.slots[i].candidates = all;
    }
    let mut m = b.m;
    m.omit = n >= 2;
    let mut last = String::new();
    for tries in 1..=MAX_TRIES {
        let body = m.render(false);
        let doc = Document::parse(&body);
        let found = rows_sel.select_all(&doc, DOCUMENT).len();
        if found != n {
            if m.omit {
                m.omit = false;
                last = format!("the rows selector finds {found} rows of {n} with optional elements left out");
                continue;
            }
            debug_page(&m);
            return Err(format!("the rows selector finds {found} rows of {n}"));
        }
        let page = Page { content_type: "text/html; charset=utf-8".into(), body };
        let failed_field = match check(&page) {
            Ok(o) if o.releases.len() == n => return Ok(Generated { page, rows: n, planned: n, tries }),
            Ok(o) => {
                if !o.releases.is_empty() {
                    return Ok(Generated { page, rows: o.releases.len(), planned: n, tries });
                }
                last = "no release came out".into();
                None
            }
            Err(SearchError::Row(why)) => {
                if m.omit && why.starts_with(&format!("row {}: ", n - 1)) {
                    m.omit = false;
                    last = why;
                    continue;
                }
                last = why.clone();
                field_of(&why)
            }
            Err(e) => return Err(format!("dredgr's search on the generated page failed: {e}")),
        };
        if std::env::var_os("CORPUS_DEBUG").is_some() {
            eprintln!("try {tries}: {last}");
        }
        let advanced = match failed_field.as_deref() {
            Some("no title") => advance_by(m.slots.iter_mut().map(|s| (&s.fields, s.candidates.len(), &mut s.choice)), |f| f.iter().any(|f| role(f, "").0 == Role::Title)),
            Some(field) => {
                let reads = reads_of(def, field);
                advance_by(m.slots.iter_mut().map(|s| (&s.fields, s.candidates.len(), &mut s.choice)), |f| f.iter().any(|f| f == field || reads.contains(f)))
            }
            None => false,
        };
        if !advanced {
            debug_page(&m);
            return Err(format!("no candidate left: {last}"));
        }
    }
    debug_page(&m);
    Err(format!("gave up after {MAX_TRIES} pages: {last}"))
}

/// `CORPUS_DEBUG=1`: the last page tried, when none is accepted.
fn debug_page(m: &Model) {
    if std::env::var_os("CORPUS_DEBUG").is_some() {
        eprintln!("--- last page tried:\n{}", m.render(false));
    }
}

/// The `dateparse` layout of a template field that reads `.Result.<name>`, if one does.
fn consumer_layout(def: &Definition, name: &str) -> Option<String> {
    let needle = format!(".Result.{name}");
    def.search.fields.iter().find_map(|f| {
        let t = f.selector.text.as_ref()?;
        let reads = t.as_str().match_indices(&needle).any(|(i, _)| !t.as_str()[i + needle.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_'));
        if !reads {
            return None;
        }
        f.selector.filters.iter().find(|x| x.name == "dateparse").and_then(|x| x.args.first().cloned())
    })
}

/// Which field of a shared value decides its candidates: lower first.
fn priority(f: &Field) -> u8 {
    let dated = f.selector.filters.iter().any(|fl| matches!(fl.name.as_str(), "dateparse" | "timeago" | "fuzzytime" | "timeparse"));
    if dated {
        return 0;
    }
    match role(&f.name, "").0 {
        Role::Date => 1,
        Role::Size => 2,
        Role::Count => 3,
        Role::Category | Role::CategoryDesc => 4,
        Role::Factor | Role::Imdb | Role::OtherId | Role::Year | Role::Hash | Role::Magnet => 5,
        Role::Link | Role::Poster | Role::Id => 6,
        Role::Title => 7,
        Role::Description | Role::Genre | Role::Other => 8,
    }
}

/// A candidate made into what the field's element must hold for its filters to give it back:
/// the leading filters undone where they can be (`querystring` and `split` wrap it, `regexp`
/// samples its pattern with the candidate in the first group, `replace` swaps back).
/// The bool says whether the candidate went into every pattern whole.
fn shape_value(candidate: &str, fields: &[&Field]) -> (String, bool) {
    let shaping = |f: &&&Field| f.selector.filters.iter().any(|fl| matches!(fl.name.as_str(), "split" | "querystring" | "regexp"));
    let Some(f) = fields.iter().find(shaping).or(fields.first()) else { return (candidate.into(), true) };
    let mut v = candidate.to_string();
    let mut whole = true;
    for fl in f.selector.filters.iter().rev() {
        let arg = |i: usize| fl.args.get(i).map(String::as_str).unwrap_or("");
        v = match fl.name.as_str() {
            "querystring" => format!("?{}={}", arg(0), v),
            "split" => {
                // Every piece holds the value, so fields reading other pieces get it too (as
                // many pieces as the furthest any of them reads).
                let index = |a: Option<&String>| a.and_then(|k| k.parse::<i64>().ok()).map_or(0, |k| k.unsigned_abs() as usize);
                let k = fields.iter().flat_map(|f| &f.selector.filters).filter(|x| x.name == "split" && x.args.first().map(String::as_str) == Some(arg(0))).map(|x| index(x.args.get(1))).max().unwrap_or(0);
                vec![v; k + 1].join(arg(0))
            }
            "regexp" => match sample(arg(0), &v) {
                Some((out, placed)) => {
                    whole &= placed;
                    out
                }
                None => {
                    whole = false;
                    v
                }
            },
            "replace" if !arg(1).is_empty() && v.contains(arg(1)) && !arg(0).is_empty() => v.replace(arg(1), arg(0)),
            "append" => v.strip_suffix(arg(0)).map(str::to_string).unwrap_or(v),
            // An absolute candidate before a prepended scheme (`https:`) loses its own.
            "prepend" if arg(0).ends_with(':') && v.contains("://") => v[v.find("://").map_or(0, |i| i + 1)..].to_string(),
            "prepend" => v.strip_prefix(arg(0)).map(str::to_string).unwrap_or(v),
            _ => v,
        };
    }
    (v, whole)
}

/// A text the .NET pattern matches, with `fill` in its first group when the group can hold it.
/// `None` when the pattern is outside what `regex-syntax` reads (lookarounds) or the text made
/// does not match.
/// The bool says whether `fill` is what the pattern's first group (or the whole match, without
/// groups) takes from the text.
fn sample(pattern: &str, fill: &str) -> Option<(String, bool)> {
    let re = dredgr_engine::regex::Regex::new(pattern).ok()?;
    // Whether the pattern's first group (or the whole match) takes `want` from `text`.
    let takes = |text: &str, want: &str| -> bool { re.captures(text).ok().flatten().is_some_and(|c| c.get(if re.group_count() > 0 { 1 } else { 0 }) == Some(want)) };
    if takes(fill, fill) {
        return Some((fill.to_string(), true));
    }
    let hir = regex_syntax::ParserBuilder::new().build().parse(pattern).ok()?;
    // A group that takes digits only gets the candidate's own (`-(\\d+).html` around a link
    // `details.php?id=1002` holds `1002`), so rows still differ.
    let digits: String = fill.chars().rev().take_while(char::is_ascii_digit).collect::<Vec<_>>().into_iter().rev().collect();
    let fill = if !digits.is_empty() && !first_group_takes(&hir, fill) && first_group_takes(&hir, &digits) { digits.as_str() } else { fill };
    let mut out = String::new();
    emit(&hir, fill, &mut out);
    if !re.is_match(&out).ok()? {
        return None;
    }
    let placed = takes(&out, fill);
    Some((out, placed))
}

fn emit(hir: &Hir, fill: &str, out: &mut String) {
    match hir.kind() {
        HirKind::Empty | HirKind::Look(_) => {}
        HirKind::Literal(l) => out.push_str(&String::from_utf8_lossy(&l.0)),
        HirKind::Class(Class::Unicode(c)) => {
            let pick = ['1', 'a', 'A', ' ', '.', '-', '_', 'x', '0'].into_iter().find(|ch| c.ranges().iter().any(|r| r.start() <= *ch && *ch <= r.end()));
            if let Some(ch) = pick.or_else(|| c.ranges().first().map(|r| r.start())) {
                out.push(ch);
            }
        }
        HirKind::Class(Class::Bytes(c)) => {
            if let Some(r) = c.ranges().first() {
                out.push(r.start() as char);
            }
        }
        HirKind::Repetition(r) => {
            let times = r.min.max(1).min(r.max.unwrap_or(u32::MAX));
            for _ in 0..times {
                emit(&r.sub, fill, out);
            }
        }
        HirKind::Capture(c) => {
            if c.index == 1 && full_match(&c.sub, fill) {
                out.push_str(fill);
            } else {
                emit(&c.sub, fill, out);
            }
        }
        HirKind::Concat(v) => v.iter().for_each(|h| emit(h, fill, out)),
        HirKind::Alternation(v) => {
            match v.iter().find(|h| full_match(h, fill)) {
                Some(h) => emit(h, fill, out),
                None => emit(&v[0], fill, out),
            }
        }
    }
}

/// Whether the pattern's first group can hold `text` whole.
fn first_group_takes(hir: &Hir, text: &str) -> bool {
    match hir.kind() {
        HirKind::Capture(c) if c.index == 1 => full_match(&c.sub, text),
        HirKind::Capture(c) => first_group_takes(&c.sub, text),
        HirKind::Concat(v) | HirKind::Alternation(v) => v.iter().any(|h| first_group_takes(h, text)),
        HirKind::Repetition(r) => first_group_takes(&r.sub, text),
        _ => false,
    }
}

/// Whether `text` as a whole matches `hir`.
fn full_match(hir: &Hir, text: &str) -> bool {
    let pattern = format!("^(?:{hir})$");
    dredgr_engine::regex::Regex::new(&pattern).ok().and_then(|re| re.is_match(text).ok()).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_fit_attribute_operators() {
        let f = |v: &str, ops: &[(AttrOp, &str)]| fit(v, ops.iter().copied());
        assert_eq!(f("details.php?id=1001", &[(AttrOp::Prefix, "details.php?id=")]), "details.php?id=1001");
        assert_eq!(f("http://127.10.0.1:18100/download.php?id=1002", &[(AttrOp::Prefix, "download.php")]), "download.php?id=1002");
        assert_eq!(f("?id=1001", &[(AttrOp::Prefix, "details.php")]), "details.php?id=1001");
        assert_eq!(f("x", &[(AttrOp::Substring, "/torrent/")]), "/torrent/x");
        assert_eq!(f("1001", &[(AttrOp::Substring, "?p=torrents"), (AttrOp::Substring, "&cid=")]), "?p=torrents1001&cid=1001");
        assert_eq!(f("a", &[(AttrOp::Equals, "b")]), "b");
    }

    #[test]
    fn patterns_sampled_around_the_candidate() {
        assert_eq!(sample(r"id=(\d+)", "1001"), Some(("id=1001".into(), true)));
        assert_eq!(sample(r"(\d+(?:\.\d+)?\s*[KMGT]B)", "1.2 GB"), Some(("1.2 GB".into(), true)));
        assert_eq!(sample(r"^Seeders: (\d+)$", "x"), Some(("Seeders: 1".into(), false)));
        assert_eq!(sample(r"(\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2})", "2026-07-15 22:30:05"), Some(("2026-07-15 22:30:05".into(), true)));
    }

    #[test]
    fn selectors_written_back_compile_to_the_same_shape() {
        for s in ["table.t > tbody > tr:has(a[href^=\"details.php\"]):not(:first-child)", "td:nth-child(3) a[title*=x i]", "div#a ~ span:contains(\"Size\") + b:has(> img)"] {
            let shape = Selector::new(s).unwrap().shape();
            let back = css_of(&shape[0].compounds);
            assert_eq!(Selector::new(&back).unwrap().shape().len(), 1, "{back}");
        }
    }
}
