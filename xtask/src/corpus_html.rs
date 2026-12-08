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
//! different key in each row (none in one row when `*` catches it); a key the element itself can
//! match (`td[title="Pop"]`) sets its attributes in those rows instead. Elements made only for
//! optional fields are left out of the last row.
//!
//! What sites do and selectors alone would not show: optional fields told apart only by
//! `:contains(...)` (`date_day` with `:contains("day")`, `date_year` with `:contains("-")`) are
//! alternatives on one element, row `r` showing alternative `r % n` with its text in the value;
//! `:contains(...)` text goes into an element already there when it can (a date's `Uploaded ...
//! by` in the title's cell); a field never reads an element that holds another kind of field's
//! value, and a position counted from the end is not taken from the elements counted from the
//! start; `rows.after` rows are built as the merged row the engine sees, split on the page where
//! the next row of the release starts.
//!
//! And: selectors are rendered with the earlier fields' `.Result` values set; optional
//! fields that would take one position show in alternate rows; a `split` value holds a piece per
//! field reading it; text a filter removes or rewrites is put back where a pattern or a
//! `:contains(...)` needs it (`10:30 p.m.`, `noon`); `rows.after` with a list of selectors opens
//! the split part as the list's second element.
//!
//! XML definitions get the same tree as an RSS document: `rss > channel` in place of
//! `html > body` (a rows selector naming `rss` or `channel` takes those), no wrappers, no void
//! elements, `torznab:attr` for an element found by `[name=...]` alone; read by the engine's XML
//! reader and served as `application/rss+xml`. The login's `test` is left off (it is not checked
//! on XML pages).
//!
//! The page is checked locally first, as JSON pages are: the rows selector must find exactly the
//! rows made, and dredgr's engine must read every row. A failing field moves its values to the
//! next candidate. Which candidate wins says nothing about correctness: Prowlarr's reading of the
//! same page is what the run compares.

use dredgr_engine::categories::CategoryMap;
use dredgr_engine::css::Selector;
use dredgr_engine::css::shape::{AttrOp, Combinator, Complex, Compound, Part};
use dredgr_engine::definition::{Definition, Field};
use dredgr_engine::html::{DOCUMENT, Document};
use dredgr_engine::search::{Config, Outcome, SearchError};
use dredgr_engine::template::{Context, RenderError, Value as TplValue, Var};
use regex_syntax::hir::{Class, Hir, HirKind};

use crate::corpus_pages::{Generated, Role, Settings, advance_by, candidates, field_of, reads_of, role, text_of};
use crate::corpus_search::Page;

const MIN_ROWS: usize = 4;
const MAX_ROWS: usize = 8;
const MAX_TRIES: usize = 60;
const VALUE_BEFORE_CHOICE: &str = "value";
/// The attribute that ties a rendered element to its node while the page is being built.
const MARK: &str = "data-dredgr-node";

pub(crate) const VOID: [&str; 14] =
    ["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"];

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
    /// value below the element already holds it (`:contains(":")` on a time). With an
    /// alternative's index, only in that alternative's rows (see [`Node::alts`]).
    Contains(String, Option<usize>),
    /// `rows.after`: where the next row of a release begins (the page splits the row here;
    /// while it is built, the row is one element, as the engine sees it once merged).
    Split,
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
    /// Fields that are alternatives of one another read this element (`date_day` with
    /// `:contains("day")`, `date_year` with `:contains("-")`): row `r` shows alternative
    /// `r % alts`. 1 when there are none.
    alts: usize,
    /// Attribute values per row (`case` keys that match the element itself: `td[title="Pop"]`),
    /// in place of the fixed value where a row has one.
    row_attrs: Vec<(String, Vec<Option<String>>)>,
}

impl Node {
    fn new(tag: &str, parent: Option<usize>) -> Node {
        Node {
            tag: tag.into(),
            id: None,
            classes: Vec::new(),
            attrs: Vec::new(),
            ops: Vec::new(),
            kids: Vec::new(),
            parent,
            filler: false,
            tail: false,
            pinned: false,
            only: None,
            required: false,
            alts: 1,
            row_attrs: Vec::new(),
        }
    }
}

/// A value read by fields: an element's text or one of its attributes.
#[derive(Debug)]
struct Slot {
    node: usize,
    attr: Option<String>,
    fields: Vec<String>,
    /// Which alternative of the element each field is (0 when there are none).
    alt: Vec<usize>,
    candidates: Vec<Vec<String>>,
    choice: usize,
    /// With alternatives: each one's candidates and choice (`candidates` is then unused).
    alt_candidates: Vec<Vec<Vec<String>>>,
    alt_choice: Vec<usize>,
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
    /// Render the rows split at their [`Kid::Split`] marks (the page served), not merged.
    split: bool,
    /// `rows.dateheaders`: an element rendered before each row, holding its date.
    header: Option<usize>,
    /// `rows.after` with a list of selectors (ebookbay: `div.poststuff` then `div.entry`): the
    /// element whose start tag opens the row's part after a split mark.
    split_as: Option<usize>,
    /// An empty element of the row's tag after the last row (so a field's `div:last-child` does
    /// not find the last row itself, as it would not on a site).
    trail: bool,
    /// An XML page: an RSS document, read by the XML reader; no element is void, none
    /// needs a wrapper, every one holds text.
    xml: bool,
}

/// The page's root (`html`, or `rss` on an XML page).
const HTML: usize = 0;
/// Where rows go unless the rows selector says otherwise (`body`, or the RSS `channel`).
const BODY: usize = 2;
/// The Torznab namespace, declared on an XML page's root for its `torznab:attr` elements.
const TORZNAB_NS: &str = "http://torznab.com/schemas/2015/feed";

impl Model {
    fn new(rows: usize, xml: bool) -> Model {
        let mut nodes = if xml {
            // `rss > channel` with the channel's title; node 1 stands for `head` and is not rendered.
            let mut rss = Node::new("rss", None);
            rss.attrs = vec![
                ("version".into(), AttrVal::Fixed("2.0".into())),
                ("xmlns:torznab".into(), AttrVal::Fixed(TORZNAB_NS.into())),
            ];
            vec![rss, Node::new("head", Some(HTML)), Node::new("channel", Some(HTML))]
        } else {
            vec![Node::new("html", None), Node::new("head", Some(HTML)), Node::new("body", Some(HTML))]
        };
        let mut title = Node::new("title", Some(if xml { BODY } else { 1 }));
        title.kids = vec![Kid::Text("Torrents".into())];
        nodes.push(title);
        if xml {
            nodes[HTML].kids = vec![Kid::El(BODY)];
            nodes[BODY].kids = vec![Kid::El(3)];
        } else {
            nodes[HTML].kids = vec![Kid::El(1), Kid::El(BODY)];
            nodes[1].kids = vec![Kid::El(3)];
        }
        Model {
            nodes,
            slots: Vec::new(),
            row: BODY,
            lead: 0,
            rows,
            omit: false,
            conditional: false,
            split: false,
            header: None,
            trail: false,
            split_as: None,
            xml,
        }
    }

    /// The page as the engine reads it: HTML, or XML (the generator must make well-formed XML).
    fn parse(&self, body: &str) -> Document {
        if self.xml {
            Document::parse_xml(body)
                .unwrap_or_else(|e| panic!("the generated XML page is not well-formed ({e}):\n{body}"))
        } else {
            Document::parse(body)
        }
    }

    fn is_void(&self, tag: &str) -> bool {
        !self.xml && VOID.contains(&tag)
    }

    fn holds_text(&self, tag: &str) -> bool {
        self.xml || holds_text(tag)
    }

    /// The wrappers the HTML parser needs between `parent` and `child` (none in XML).
    fn wrapper_chain(&self, parent: &str, child: &str) -> Vec<&'static str> {
        if self.xml { Vec::new() } else { wrapper_chain(parent, child) }
    }

    /// The page as served: XML as UTF-8 (its declaration says so; no XML definition names
    /// another encoding), HTML in the definition's encoding.
    fn page(&self, def: &Definition, body: &str) -> Page {
        if self.xml {
            Page { content_type: "application/rss+xml; charset=utf-8".into(), body: body.as_bytes().to_vec() }
        } else {
            Page::html(def, body)
        }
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

    fn render(&self, marks: bool) -> String {
        let mut out =
            String::from(if self.xml { "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n" } else { "<!DOCTYPE html>\n" });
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
                if let Some(h) = self.header {
                    self.render_node(h, Some(r), marks, out);
                }
                self.render_node(n, Some(r), marks, out);
                out.push('\n');
            }
            if self.trail {
                out.push_str(&format!("<{0}></{0}>", node.tag));
            }
            return;
        }
        self.open_tag(n, row, marks, out);
        if self.is_void(&node.tag) {
            return;
        }
        let mut open = &node.tag;
        for k in &node.kids {
            match k {
                Kid::El(e) => self.render_node(*e, row, marks, out),
                Kid::Text(t) => text_out(out, t),
                Kid::Slot(s) => text_out(out, &self.slot_value(*s, row.unwrap_or(0))),
                Kid::Contains(t, alt) => {
                    let r = row.unwrap_or(0);
                    let shown = alt.is_none_or(|a| r % self.alts_of(n) == a);
                    if shown && !self.values_below(n, r).iter().any(|v| v.contains(t.trim_end())) {
                        text_out(out, t);
                    }
                }
                Kid::Split if self.split => {
                    out.push_str(&format!("</{open}>\n"));
                    let as_ = self.split_as.unwrap_or(n);
                    self.open_tag(as_, row, marks, out);
                    open = &self.nodes[as_].tag;
                }
                Kid::Split => {}
            }
        }
        out.push_str("</");
        out.push_str(open);
        out.push('>');
    }

    /// An element's start tag, its attributes as in row `row`.
    fn open_tag(&self, n: usize, row: Option<usize>, marks: bool, out: &mut String) {
        let node = &self.nodes[n];
        out.push('<');
        out.push_str(&node.tag);
        if marks {
            out.push_str(&format!(" {MARK}=\"{n}\""));
        }
        let per_row = |name: &str| -> Option<&str> {
            row.and_then(|r| node.row_attrs.iter().find(|(n, _)| n == name).and_then(|(_, v)| v[r].as_deref()))
        };
        if let Some(id) = per_row("id").or(node.id.as_deref()) {
            attr_out(out, "id", id);
        }
        if let Some(class) = per_row("class") {
            attr_out(out, "class", class);
        } else if !node.classes.is_empty() {
            attr_out(out, "class", &node.classes.join(" "));
        }
        for (name, v) in &node.attrs {
            let value = match (per_row(name), v) {
                (Some(x), _) => x.to_string(),
                (None, AttrVal::Fixed(s)) => s.clone(),
                (None, AttrVal::Slot(s)) => self.slot_value(*s, row.unwrap_or(0)),
            };
            attr_out(out, name, &value);
        }
        for (name, _) in
            node.row_attrs.iter().filter(|(n, _)| n != "id" && n != "class" && !node.attrs.iter().any(|(a, _)| a == n))
        {
            if let Some(v) = per_row(name) {
                attr_out(out, name, v);
            }
        }
        out.push('>');
    }

    /// How many alternatives the element, or the element whose text it holds, has.
    fn alts_of(&self, n: usize) -> usize {
        let p = self.nodes[n].parent.map_or(1, |p| self.nodes[p].alts);
        self.nodes[n].alts.max(p)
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
        let v = if slot.alt_candidates.is_empty() {
            slot.candidates.get(slot.choice).map_or(VALUE_BEFORE_CHOICE, |c| c[row].as_str())
        } else {
            let a = row % slot.alt_candidates.len();
            slot.alt_candidates[a].get(slot.alt_choice[a]).map_or("", |c| c[row].as_str())
        };
        match &slot.attr {
            Some(a) => fit(
                v,
                self.nodes[slot.node].ops.iter().filter(|(n, _, _)| n == a).map(|(_, op, val)| (*op, val.as_str())),
            ),
            None => v.to_string(),
        }
    }
}

pub(crate) fn attr_out(out: &mut String, name: &str, value: &str) {
    out.push(' ');
    out.push_str(name);
    out.push_str("=\"");
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            // Not allowed in an XML attribute value; the same value in HTML.
            '<' => out.push_str("&lt;"),
            c => out.push(c),
        }
    }
    out.push('"');
}

pub(crate) fn text_out(out: &mut String, text: &str) {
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
pub(crate) fn fit<'a>(value: &str, ops: impl Iterator<Item = (AttrOp, &'a str)>) -> String {
    let mut s = value.to_string();
    let digits = |s: &str| -> String {
        let d: String =
            s.chars().rev().take_while(char::is_ascii_digit).collect::<Vec<_>>().into_iter().rev().collect();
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
            // The operator's text ends with what the value starts with (`/t/?category` and
            // `?category[0]=5`): joined over the overlap.
            AttrOp::Prefix | AttrOp::Substring if !v.is_empty() && !s.contains(v) && overlap(v, &s) >= 2 => {
                s = format!("{v}{}", &s[overlap(v, &s)..])
            }
            AttrOp::Prefix if !v.is_empty() && !s.starts_with(v) => {
                s = if v.ends_with(['=', '/', '-', '_']) && (link_like(&s) || is_digits(&s)) {
                    format!("{v}{}", digits(&s))
                } else {
                    format!("{v}{s}")
                };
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
            AttrOp::Word if !v.is_empty() && !s.split_ascii_whitespace().any(|w| w == v) => {
                s = if s.is_empty() { v.to_string() } else { format!("{s} {v}") }
            }
            AttrOp::DashPrefix if s != v && !s.starts_with(&format!("{v}-")) => s = format!("{v}-{s}"),
            AttrOp::NotEqual if s == v => s.push('x'),
            _ => {}
        }
    }
    s
}

/// The length of the longest end of `a` that `b` starts with.
fn overlap(a: &str, b: &str) -> usize {
    (1..=a.len().min(b.len())).rev().find(|&k| b.is_char_boundary(k) && a.ends_with(&b[..k])).unwrap_or(0)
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
            Part::Not(list) => out.push_str(&format!(
                ":not({})",
                list.iter().map(|c| css_of(&c.compounds)).collect::<Vec<_>>().join(", ")
            )),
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
pub(crate) fn wrapper_chain(parent: &str, child: &str) -> Vec<&'static str> {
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

fn holds_text(tag: &str) -> bool {
    !matches!(tag, "table" | "tbody" | "thead" | "tfoot" | "tr" | "colgroup" | "select" | "html" | "head")
        && !VOID.contains(&tag)
}

/// The page as built so far, parsed: the document, the row elements the rows selector finds,
/// and the node each element stands for.
struct Parsed {
    doc: Document,
    rows: Vec<usize>,
}

impl Parsed {
    fn of(model: &Model, rows_sel: &Selector) -> Parsed {
        let doc = model.parse(&model.render(true));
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
    /// The field being realized reads its element's text (not an attribute).
    for_text: bool,
}

impl Builder<'_> {
    /// A new element for compound `c` reached from `from` through `comb`; the new node.
    fn make(&mut self, from: usize, comb: Combinator, c: &Compound, next: Option<&str>) -> usize {
        let tag = c.tag.clone().unwrap_or_else(|| {
            // On an XML page an element found by its `name` alone is a Torznab attribute
            // (`[name=seeders]`); any other is named for what it is.
            if self.m.xml {
                let named = c.parts.iter().any(|p| matches!(p, Part::Attr { name, .. } if name == "name"));
                return if named { "torznab:attr".into() } else { "element".into() };
            }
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
        // `html`, `body` and `head` are the page's own; on an XML page `rss` and its `channel`.
        match (self.m.xml, tag.as_str()) {
            (false, "html") | (true, "rss") => return HTML,
            (false, "body") => return BODY,
            (true, "channel") if from == HTML || from == BODY => return BODY,
            (false, "head") => return 1,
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
                    for w in self.m.wrapper_chain(&self.m.nodes[from].tag.clone(), &tag) {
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
                    let word = day_word(t);
                    let w = self.wrap_text(n);
                    self.m.nodes[w].kids.insert(0, Kid::Contains(format!("{word} "), None));
                }
                _ => {}
            }
        }
        self.refit(n);
        let _ = tag;
        for p in &c.parts {
            if let Part::Has(rels) = p
                && let Some(rel) = rels.first()
            {
                self.make_chain(n, &rel.compounds[1..]);
            }
        }
    }

    /// The attribute operators of compound `c` on node `n`, found by it on the page as it
    /// stands: they hold in every row, not only in the first (an `a` made for `[href*=...]`
    /// that a field finds by `[href^=...]` keeps a relative link in every row).
    fn add_ops(&mut self, n: usize, c: &Compound) {
        let node = &mut self.m.nodes[n];
        let mut added = false;
        for p in &c.parts {
            if let Part::Attr { name, op, value, .. } = p
                && name != "id"
                && name != "class"
                && !node.ops.iter().any(|(a, o, v)| a == name && o == op && v == value)
            {
                node.ops.push((name.clone(), *op, value.clone()));
                if !node.attrs.iter().any(|(a, _)| a == name) {
                    node.attrs.push((name.clone(), AttrVal::Fixed(String::new())));
                }
                added = true;
            }
        }
        if added {
            self.refit(n);
        }
    }

    /// Fixed attribute values made to pass their operators.
    fn refit(&mut self, n: usize) {
        let node = &mut self.m.nodes[n];
        for i in 0..node.attrs.len() {
            if matches!(node.attrs[i].1, AttrVal::Slot(_)) {
                continue;
            }
            let name = node.attrs[i].0.clone();
            let ops: Vec<(AttrOp, &str)> =
                node.ops.iter().filter(|(n, _, _)| *n == name).map(|(_, o, v)| (*o, v.as_str())).collect();
            let start =
                if ops.iter().any(|(o, _)| *o == AttrOp::Prefix || *o == AttrOp::Substring) { "1001" } else { "" };
            node.attrs[i].1 = AttrVal::Fixed(fit(start, ops.into_iter()));
        }
    }

    /// A node under `n` that can hold text (`n` itself when it can).
    fn wrap_text(&mut self, n: usize) -> usize {
        let tag = self.m.nodes[n].tag.clone();
        if self.m.holds_text(&tag) {
            return n;
        }
        let mut parent = n;
        for w in self.m.wrapper_chain(&tag, "span") {
            let x = self.m.add(Node::new(w, Some(parent)));
            self.m.push_kid(parent, Kid::El(x));
            self.made.push(x);
            parent = x;
        }
        if self.m.is_void(&tag) || parent == n {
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
            let at = self.m.nodes[parent]
                .kids
                .iter()
                .position(|k| matches!(k, Kid::El(e) if *e == a))
                .map_or(self.m.nodes[parent].kids.len(), |i| i + 1);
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
            (1..=40)
                .find(|&p| {
                    let d = p - b;
                    d % a == 0 && d / a >= 0
                })
                .unwrap_or(1)
        } as usize;
        if last {
            // Counted from the end, among the kids kept last (every other kid comes before them).
            self.m.nodes[n].tail = true;
            loop {
                let tails: Vec<usize> = self
                    .m
                    .element_kids(parent)
                    .into_iter()
                    .filter(|&e| self.m.nodes[e].tail && e != n && (!of_type || self.m.nodes[e].tag == tag))
                    .collect();
                let first_tail = |m: &Model| {
                    m.nodes[parent]
                        .kids
                        .iter()
                        .position(|k| matches!(k, Kid::El(e) if m.nodes[*e].tail && *e != n))
                        .unwrap_or(m.nodes[parent].kids.len())
                };
                if tails.len() >= pos {
                    let at = tails[tails.len() - pos];
                    let i = self.m.nodes[parent]
                        .kids
                        .iter()
                        .position(|k| matches!(k, Kid::El(e) if *e == at))
                        .expect("kid");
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
        // An alternative absent from the first row shares its position with the one present.
        let counts =
            |m: &Model, e: usize| (!of_type || m.nodes[e].tag == tag) && m.nodes[e].only.as_ref().is_none_or(|o| o[0]);
        loop {
            let kids: Vec<usize> = self
                .m
                .element_kids(parent)
                .into_iter()
                .filter(|&e| counts(&self.m, e) && !self.m.nodes[e].tail)
                .collect();
            if kids.len() >= pos {
                let at = kids[pos - 1];
                let i =
                    self.m.nodes[parent].kids.iter().position(|k| matches!(k, Kid::El(e) if *e == at)).expect("kid");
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
    fn realize(&mut self, complex: &Complex, avoid: Option<usize>) -> usize {
        let comps = &complex.compounds;
        let row = self.m.row;
        let full = Selector::new(&css_of(comps)).ok();
        let works = |b: &Builder<'_>| {
            let parsed = Parsed::of(&b.m, b.rows_sel);
            parsed.rows.len() == b.m.rows && full.as_ref().is_some_and(|f| parsed.find(f).is_some())
        };
        let (saved, made) = (self.m.nodes.clone(), self.made.len());
        let n = self.realize_below(comps, avoid);
        if works(self)
            || comps[0].1.tag.as_deref() != Some(self.m.nodes[row].tag.as_str())
            || comps[0].1.parts.iter().any(|p| matches!(p, Part::Nth { .. }))
        {
            return n;
        }
        // A first compound naming the row's own tag can be the row itself (`tr[data-description]`,
        // when a `tr` below the row cannot be made): tried when below did not work.
        let (below, below_made) = (std::mem::replace(&mut self.m.nodes, saved), self.made.split_off(made));
        let first = comps[0].1.clone();
        self.apply(row, &first);
        let m = self.realize_below(comps, avoid);
        if works(self) {
            return m;
        }
        self.m.nodes = below;
        self.made.truncate(made);
        self.made.extend(below_made);
        n
    }

    /// [`Builder::realize`] without trying the row itself: the node found on the page as it
    /// stands, or made below the deepest prefix that finds something. A whole match on `avoid`
    /// does not count (an element that holds another field's value).
    fn realize_below(&mut self, comps: &[(Combinator, Compound)], avoid: Option<usize>) -> usize {
        let parsed = Parsed::of(&self.m, self.rows_sel);
        // Text asked for by `:contains(...)` can be put into an element that is there already
        // (a date's `Uploaded ... by` in the title's cell, as sites write it).
        let (_, last) = &comps[comps.len() - 1];
        if !parsed.find(&Selector::new(&css_of(comps)).unwrap_or_else(|_| Selector::new("*").expect("css"))).is_some_and(|n| Some(n) != avoid)
            && last.parts.iter().any(|p| matches!(p, Part::Contains(_)))
            && let Ok(base) = Selector::new(&without_contains(comps))
            && let Some(n) = parsed.find(&base)
            && Some(n) != avoid
            // An element at a position only by chance gives its place up instead.
            && (self.m.nodes[n].pinned || !last.parts.iter().any(|p| matches!(p, Part::Nth { .. })))
            && !self.reads_text(n)
            // Its text would hold another field's value (mojblink's files `span` in the date's
            // `div`).
            && !(self.for_text && self.text_below(n))
        {
            let texts = Compound {
                tag: None,
                parts: last.parts.iter().filter(|p| matches!(p, Part::Contains(_))).cloned().collect(),
            };
            self.apply(n, &texts);
            return n;
        }
        for k in (1..=comps.len()).rev() {
            let Ok(sel) = Selector::new(&css_of(&comps[..k])) else { continue };
            if let Some(n) = parsed.find(&sel) {
                if k == comps.len() && Some(n) == avoid {
                    continue;
                }
                // A position counted from the end found among the elements counted from the
                // start (or the other way round) holds only by chance: a later element moves it.
                let last = comps[k - 1]
                    .1
                    .parts
                    .iter()
                    .find_map(|p| if let Part::Nth { last, .. } = p { Some(*last) } else { None });
                if last.is_some_and(|l| l != self.m.nodes[n].tail) {
                    continue;
                }
                // So does any position on an element that was put there without one (a cell
                // `:has(...)` made for the rows selector): it moves aside for the one made now.
                if last.is_some() && !self.m.nodes[n].pinned && !self.m.nodes[n].filler {
                    continue;
                }
                // A filler found as it is becomes a real element; one found as a last child
                // stays last.
                self.m.nodes[n].filler = false;
                if comps[k - 1].1.parts.iter().any(|p| matches!(p, Part::Nth { last: true, .. })) {
                    self.m.nodes[n].tail = true;
                    self.m.nodes[n].pinned = true;
                }
                if k == comps.len() {
                    self.add_ops(n, &comps[k - 1].1);
                    return n;
                }
                // Elements made below one whose whole text a field reads would add to it (its
                // siblings would not).
                if self.reads_text(n) && matches!(comps[k].0, Combinator::Descendant | Combinator::Child) {
                    continue;
                }
                return self.make_chain(n, &comps[k..]);
            }
        }
        let row = self.m.row;
        self.make_chain(row, comps)
    }
}

impl Builder<'_> {
    /// After an optional field's elements were made: when the new element took the position of
    /// one an earlier optional field reads (hdhome's `td:nth-child(4) > span[title]` and
    /// `td:nth-child(4):not(:has(span))`), the two are alternatives, as a site writes one form
    /// or the other: the earlier one in even rows, the new one in odd rows.
    fn alternate(&mut self, placed: &[(Selector, usize)]) {
        let parsed = Parsed::of(&self.m, self.rows_sel);
        if placed.iter().all(|(s, x)| parsed.find(s) == Some(*x)) {
            return;
        }
        let Some(&top) = self.made.iter().find(|&&x| self.m.nodes[x].parent.is_none_or(|p| !self.made.contains(&p)))
        else {
            return;
        };
        let Some(parent) = self.m.nodes[top].parent else { return };
        let kids = self.m.element_kids(parent);
        let Some(&next) = kids.iter().skip_while(|&&k| k != top).nth(1) else { return };
        let (t, x) = (&self.m.nodes[top], &self.m.nodes[next]);
        if !t.pinned || !x.pinned || x.filler || x.required || t.tag != x.tag || x.only.is_some() {
            return;
        }
        let saved = self.m.nodes.clone();
        let rows = self.m.rows;
        self.m.nodes[next].only = Some((0..rows).map(|r| r % 2 == 0).collect());
        self.m.nodes[top].only = Some((0..rows).map(|r| r % 2 == 1).collect());
        let parsed = Parsed::of(&self.m, self.rows_sel);
        if !placed.iter().all(|(s, x)| parsed.find(s) == Some(*x)) {
            self.m.nodes = saved;
        }
    }

    /// Whether some field reads the text of an element below node `n`.
    fn text_below(&self, n: usize) -> bool {
        self.m.slots.iter().any(|s| {
            let mut x = s.node;
            s.attr.is_none()
                && std::iter::from_fn(|| {
                    x = self.m.nodes[x].parent?;
                    Some(x)
                })
                .any(|p| p == n)
        })
    }

    /// Whether some field reads the whole text of node `n`.
    fn reads_text(&self, n: usize) -> bool {
        self.m.slots.iter().any(|s| s.attr.is_none() && s.node == n)
    }

    /// Whether node `n` already holds a value (its text, or attribute `attr`) that fields of
    /// another kind read: a field made to read there would read their value.
    fn held_by_other(&self, n: usize, attr: &Option<String>, f: &Field, fields: &[Vec<&Field>]) -> bool {
        let inside = |mut s: usize| {
            for _ in 0..4 {
                if s == n {
                    return true;
                }
                if attr.is_some() || self.m.holds_text(&self.m.nodes[n].tag) {
                    return false;
                }
                match self.m.nodes[s].parent {
                    Some(p) => s = p,
                    None => return false,
                }
            }
            false
        };
        self.m
            .slots
            .iter()
            .enumerate()
            .any(|(i, s)| s.attr == *attr && inside(s.node) && fields[i].iter().any(|g| kind(g) != kind(f)))
    }
}

/// A field's name up to its first `_` after the start (`size` of `size_gb`): fields that are not
/// dates are alternatives of one another only when they read the same thing (ebookbay's seeders
/// and leechers, `p:contains("Seeds")` and `p:contains("Peers")`, are separate elements).
fn stem(name: &str) -> &str {
    name.trim_start_matches('_').split('_').next().unwrap_or(name)
}

/// What a field's values are, for telling apart fields that may share one element.
fn kind(f: &Field) -> Role {
    if f.selector
        .filters
        .iter()
        .any(|fl| matches!(fl.name.as_str(), "dateparse" | "timeago" | "fuzzytime" | "timeparse"))
    {
        Role::Date
    } else {
        role(&f.name, "").0
    }
}

/// A complex selector written back without its `:contains(...)` parts, and without `:not(...)`
/// of those alone.
fn without_contains(compounds: &[(Combinator, Compound)]) -> String {
    let only_contains = |list: &Vec<Complex>| {
        list.iter().all(|c| {
            c.compounds.iter().all(|(_, x)| x.tag.is_none() && x.parts.iter().all(|p| matches!(p, Part::Contains(_))))
        })
    };
    let stripped: Vec<(Combinator, Compound)> = compounds
        .iter()
        .map(|(comb, c)| {
            let mut c = c.clone();
            c.parts.retain(|p| !matches!(p, Part::Contains(_)) && !matches!(p, Part::Not(list) if only_contains(list)));
            (*comb, c)
        })
        .collect();
    css_of(&stripped)
}

/// The texts a field's selector asks of its element with `:contains(...)`.
fn contains_texts(def: &Definition, f: &Field, config: &Config) -> Vec<String> {
    let Some(text) = f.selector.selector.as_ref().and_then(|s| field_selector(def, f, config, s).ok()) else {
        return Vec::new();
    };
    let Ok(css) = Selector::new(&text) else { return Vec::new() };
    let shape = css.shape();
    let Some((_, last)) = shape[0].compounds.last() else { return Vec::new() };
    last.parts
        .iter()
        .filter_map(|p| if let Part::Contains(t) = p { Some(day_word(t).to_string()) } else { None })
        .collect()
}

/// A piece of a day word is that word (`:contains("day")` before a time).
fn day_word(t: &str) -> &str {
    if t.trim() == "at" {
        return "Today at";
    }
    ["Today", "Yesterday"].into_iter().find(|w| t.len() >= 3 && w.contains(t)).unwrap_or(t)
}

/// The settings, with `.Result.<name>` set for the fields evaluated before the one rendered: the
/// page gives every selector field a value, so a selector template (`{{ if .Result._anchor1 }}`)
/// takes the branch the engine will on that page.
struct Earlier<'a> {
    settings: Settings<'a>,
    before: Vec<&'a str>,
}

impl Context for Earlier<'_> {
    fn var(&self, var: &Var) -> Result<TplValue<'_>, RenderError> {
        match var {
            Var::Result(name) if self.before.contains(&&**name) => Ok(TplValue::Str("1".into())),
            v => self.settings.var(v),
        }
    }
}

/// Field `f`'s selector `s` as the engine renders it on a generated page (see [`Earlier`]).
fn field_selector(
    def: &Definition,
    f: &Field,
    config: &Config,
    s: &dredgr_engine::definition::Sel,
) -> Result<String, RenderError> {
    let before = def
        .search
        .fields
        .iter()
        .take_while(|g| g.name != f.name)
        .filter(|g| g.selector.selector.is_some())
        .map(|g| g.name.as_str())
        .collect();
    s.text.render(&Earlier { settings: Settings(config), before })
}

fn is_scope(c: &Compound) -> bool {
    c.tag.is_none() && !c.parts.is_empty() && c.parts.iter().all(|p| matches!(p, Part::Scope))
}

/// A page for an HTML definition, checked with `check` (dredgr's engine on the page; the search
/// must find every row).
pub(crate) fn html_page(
    def: &Definition,
    cats: &CategoryMap,
    config: &Config,
    site: &str,
    check: &mut dyn FnMut(&Page) -> Result<Outcome, SearchError>,
) -> Result<Generated, String> {
    page_of(def, cats, config, site, false, check)
}

/// The XML counterpart: the same element tree as an RSS document (`rss > channel`),
/// elements named as the selectors name them (`torznab:attr` for one found by `[name=...]`
/// alone), served as `application/rss+xml`.
pub(crate) fn xml_page(
    def: &Definition,
    cats: &CategoryMap,
    config: &Config,
    site: &str,
    check: &mut dyn FnMut(&Page) -> Result<Outcome, SearchError>,
) -> Result<Generated, String> {
    page_of(def, cats, config, site, true, check)
}

fn page_of(
    def: &Definition,
    cats: &CategoryMap,
    config: &Config,
    site: &str,
    xml: bool,
    check: &mut dyn FnMut(&Page) -> Result<Outcome, SearchError>,
) -> Result<Generated, String> {
    // The page is the filters' input: what the selectors read is their output (amigosshare's
    // filters cut JSON out of a `<script>`). Such a page is written by hand instead
    // (`rig/pages/probepre-main.html`).
    if !def.search.preprocessing_filters.is_empty() {
        return Err("preprocessingfilters: the selectors read the filters' output, not the page".into());
    }
    let settings = Settings(config);
    let render = |t: &dredgr_engine::definition::Tpl| -> Result<String, String> {
        t.render(&settings).map_err(|e| format!("{e}"))
    };
    let rows_text = render(&def.search.rows.selector.as_ref().ok_or("no rows selector")?.text)
        .map_err(|e| format!("rows selector: {e}"))?;
    let rows_sel = Selector::new(&rows_text).map_err(|e| format!("rows selector: {e}"))?;
    let after = def.search.rows.after.unwrap_or(0) as usize;
    // `rows.dateheaders` read as a field named `date` would be, for its values.
    let header_field: Option<Field> = def.search.rows.date_headers.clone().map(|selector| Field {
        name: "date".into(),
        modifiers: Vec::new(),
        selector,
    });
    let case_rows = def.search.fields.iter().map(|f| f.selector.case().len() + 1).max().unwrap_or(0);
    let n = case_rows.clamp(MIN_ROWS, MAX_ROWS);
    // The rows: the first complex selector of the list, from the document down. With `after`
    // and a list, the later parts of a release are the list's next selector (ebookbay's
    // `div.poststuff:has(~ div.entry a.download), div.poststuff ~ div.entry:has(a.download)`):
    // the merged row is built without the sibling `:has(...)` the split part stands for, and the
    // page is built against that selector (the full one finds nothing on a merged row).
    let shape = rows_sel.shape();
    let parts_listed = after > 0 && shape.len() >= 2;
    let mut rows_chain = shape[0].compounds.clone();
    if parts_listed && let Some((_, last)) = rows_chain.last_mut() {
        last.parts.retain(|p| !matches!(p, Part::Has(rels) if rels.iter().all(|r| matches!(r.compounds.get(1), Some((Combinator::Sibling | Combinator::Adjacent, _))))));
    }
    let build_sel = if parts_listed {
        Selector::new(&css_of(&rows_chain)).map_err(|e| format!("rows selector: {e}"))?
    } else {
        rows_sel.clone()
    };
    let mut b = Builder { m: Model::new(n, xml), rows_sel: &build_sel, made: Vec::new(), for_text: false };
    let rows_chain = &rows_chain;
    let mut cur = HTML;
    for (i, (comb, c)) in rows_chain.iter().enumerate() {
        if c.parts.iter().any(|p| matches!(p, Part::Root)) && c.tag.is_none() {
            cur = HTML;
            continue;
        }
        let comb =
            if i == 0 && !matches!(c.tag.as_deref(), Some("html" | "body")) { Combinator::Descendant } else { *comb };
        let from = if i == 0 && !matches!(c.tag.as_deref(), Some("html" | "body")) { BODY } else { cur };
        cur = b.make(from, comb, c, rows_chain.get(i + 1).and_then(|n| n.1.tag.as_deref()));
    }
    b.m.row = cur;
    // `rows.after`: each further row of a release starts at a split mark, with what the rows
    // selector asks of a row (`:has(...)`) made again after it, so it is a row of its own too.
    if parts_listed && let Some((_, second)) = shape[1].compounds.last() {
        let mut x = Node::new(second.tag.as_deref().unwrap_or(&b.m.nodes[cur].tag.clone()), b.m.nodes[cur].parent);
        x.required = true;
        let x = b.m.add(x);
        b.apply(
            x,
            &Compound {
                tag: None,
                parts: second
                    .parts
                    .iter()
                    .filter(|p| matches!(p, Part::Id(_) | Part::Class(_) | Part::Attr { .. }))
                    .cloned()
                    .collect(),
            },
        );
        b.m.split_as = Some(x);
    }
    let split_chain = if parts_listed { &shape[1].compounds } else { rows_chain };
    for _ in 0..after {
        b.m.nodes[cur].kids.push(Kid::Split);
        if let Some((_, last)) = split_chain.last() {
            for p in &last.parts {
                if let Part::Has(rels) = p
                    && let Some(rel) = rels.first()
                {
                    b.make_chain(cur, &rel.compounds[1..]);
                }
            }
        }
    }
    for &x in &b.made.clone() {
        b.m.require(x);
    }
    b.made.clear();
    // What the login's test looks for, outside the rows: a page of a session that is logged in
    // (without it Prowlarr logs in again and asks twice; L2's empty pages cover that). Checked on
    // HTML pages only.
    if !xml
        && let Some(test) = def.login.as_ref().and_then(|l| l.test.as_ref()).and_then(|t| t.selector.as_ref())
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
        Parsed::of(&b.m, &build_sel).rows.len() == n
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
    let mut placed: Vec<(Selector, usize)> = Vec::new();
    // Optional fields told apart by `:contains(...)` alone: the selector without those, its
    // field's kind, the node, and the field's name.
    let mut bases: Vec<(String, Role, usize, &str)> = Vec::new();
    let positional = |f: &&Field| {
        f.selector
            .selector
            .as_ref()
            .is_some_and(|s| ["nth-", "first-", "last-", "only-"].iter().any(|p| s.text.as_str().contains(p)))
    };
    let mut order: Vec<&Field> = def.search.fields.iter().collect();
    order.sort_by_key(|f| !positional(f));
    for f in order {
        let sel = &f.selector;
        if sel.text.is_some() {
            continue;
        }
        let required = !(sel.optional || sel.default().is_some());
        let mut alt = 0;
        let node = match &sel.selector {
            None => b.m.row,
            Some(s) => {
                let Ok(text) = field_selector(def, f, config, s) else { continue };
                let Ok(css) = Selector::new(&text) else { continue };
                b.made.clear();
                b.for_text = sel.attribute.is_none();
                let complex = &css.shape()[0];
                // An alternative of an earlier field (same element, other text): that element,
                // its text in this field's form in some rows.
                let base = (sel.optional && text.contains(":contains(")).then(|| without_contains(&complex.compounds));
                if let Some(base) = &base
                    && let Some(&(_, _, n, _)) = bases.iter().find(|(b, k, _, name)| {
                        b == base && *k == kind(f) && (*k == Role::Date || stem(name) == stem(&f.name))
                    })
                {
                    if b.m.nodes[n].alts == 1 {
                        // The first alternative's own texts show in its rows only.
                        for x in [n].into_iter().chain(b.m.element_kids(n)) {
                            for k in &mut b.m.nodes[x].kids {
                                if let Kid::Contains(_, a @ None) = k {
                                    *a = Some(0);
                                }
                            }
                        }
                    }
                    alt = b.m.nodes[n].alts;
                    b.m.nodes[n].alts += 1;
                    placed.push((css, n));
                    n
                } else {
                    let mut n = b.realize(complex, None);
                    // An element that holds another kind of field's value (`td:nth-last-child(3)`
                    // found on the date's cell): a new one, unless that moves what an earlier field
                    // finds.
                    if b.held_by_other(n, &sel.attribute, f, &slot_fields) {
                        let (saved, made) = (b.m.nodes.clone(), b.made.clone());
                        b.made.clear();
                        let fresh = b.realize(complex, Some(n));
                        let parsed = Parsed::of(&b.m, &build_sel);
                        let kept = parsed.rows.len() == b.m.rows
                            && placed.iter().all(|(s, x)| parsed.find(s) == Some(*x))
                            && parsed.find(&css) == Some(fresh);
                        if fresh != n && kept {
                            n = fresh;
                        } else {
                            b.m.nodes = saved;
                            b.made = made;
                        }
                    }
                    if sel.optional {
                        b.alternate(&placed);
                    }
                    if let Some(base) = base {
                        bases.push((base, kind(f), n, &f.name));
                    }
                    placed.push((css, n));
                    n
                }
            }
        };
        if std::env::var("CORPUS_DEBUG").is_ok_and(|v| v == "marks") {
            eprintln!("field {} -> node {node}", f.name);
        }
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
                b.m.slots[i].alt.push(alt);
                slot_fields[i].push(f);
                i
            }
            None => {
                b.m.slots.push(Slot {
                    node: target,
                    attr: attr.clone(),
                    fields: vec![f.name.clone()],
                    alt: vec![alt],
                    candidates: Vec::new(),
                    choice: 0,
                    alt_candidates: Vec::new(),
                    alt_choice: Vec::new(),
                });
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
                        if b.m.holds_text(&b.m.nodes[target].tag) {
                            b.m.nodes[target].kids.push(Kid::Slot(i));
                        }
                    }
                }
                i
            }
        };
        let _ = slot;
    }
    // `rows.dateheaders`: before each row an element of the row's kind that the selector finds
    // (the selector's own element when it names none, `:has(...)` below it), its text the date.
    if let Some(hf) = &header_field
        && let Some(s) = &hf.selector.selector
        && let Ok(text) = render(&s.text)
        && let Ok(css) = Selector::new(&text)
    {
        let row_tag = b.m.nodes[b.m.row].tag.clone();
        let mut h = Node::new(&row_tag, b.m.nodes[b.m.row].parent);
        h.required = true;
        let h = b.m.add(h);
        b.made.clear();
        let chain = &css.shape()[0].compounds;
        let last = if chain.len() == 1 && chain[0].1.tag.is_none() {
            b.apply(h, &chain[0].1);
            b.made.last().copied().unwrap_or(h)
        } else {
            b.make_chain(h, chain)
        };
        for &x in &b.made.clone() {
            b.m.nodes[x].required = true;
        }
        let target = b.wrap_text(last);
        b.m.slots.push(Slot {
            node: target,
            attr: None,
            fields: vec![hf.name.clone()],
            alt: vec![0],
            candidates: Vec::new(),
            choice: 0,
            alt_candidates: Vec::new(),
            alt_choice: Vec::new(),
        });
        slot_fields.push(vec![hf]);
        b.m.nodes[target].kids.push(Kid::Slot(b.m.slots.len() - 1));
        b.m.header = Some(h);
    }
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
            let rows: Vec<bool> =
                (0..n).map(|i| if star && i == keys.len() { false } else { i % keys.len() == ki }).collect();
            // A key the field's element itself can match: its attributes, in those rows.
            let own = &shape[0].compounds;
            if own.len() == 1
                && own[0].1.tag.as_ref().is_none_or(|t| *t == b.m.nodes[node].tag)
                && !own[0].1.parts.is_empty()
                && own[0].1.parts.iter().all(|p| matches!(p, Part::Id(_) | Part::Class(_) | Part::Attr { .. }))
            {
                let mut set: Vec<(String, String)> = Vec::new();
                for p in &own[0].1.parts {
                    let el = &b.m.nodes[node];
                    match p {
                        Part::Id(v) => set.push(("id".into(), v.clone())),
                        Part::Class(v) => set.push((
                            "class".into(),
                            el.classes.iter().chain(std::iter::once(v)).cloned().collect::<Vec<_>>().join(" "),
                        )),
                        Part::Attr { name, op, value, .. } => {
                            let ops: Vec<(AttrOp, &str)> = el
                                .ops
                                .iter()
                                .filter(|(n, _, _)| n == name)
                                .map(|(_, o, v)| (*o, v.as_str()))
                                .chain(std::iter::once((*op, value.as_str())))
                                .collect();
                            let start = if ops.iter().any(|(o, _)| matches!(o, AttrOp::Prefix | AttrOp::Substring)) {
                                "1001"
                            } else {
                                ""
                            };
                            set.push((name.clone(), fit(start, ops.into_iter())));
                        }
                        _ => {}
                    }
                }
                for (name, v) in set {
                    let el = &mut b.m.nodes[node];
                    let i = match el.row_attrs.iter().position(|(x, _)| *x == name) {
                        Some(i) => i,
                        None => {
                            el.row_attrs.push((name, vec![None; n]));
                            el.row_attrs.len() - 1
                        }
                    };
                    for (r, on) in rows.iter().enumerate() {
                        if *on {
                            el.row_attrs[i].1[r] = Some(v.clone());
                        }
                    }
                }
                continue;
            }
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
    for (i, fields) in slot_fields.iter().enumerate() {
        let attr = b.m.slots[i].attr.clone().unwrap_or_default();
        let alts = b.m.slots[i].alt.iter().max().map_or(1, |a| a + 1);
        if alts == 1 {
            b.m.slots[i].candidates = slot_candidates(def, fields, &attr, cats, site, n, i, &[]);
            if std::env::var("CORPUS_DEBUG").is_ok_and(|v| v == "slots") {
                eprintln!(
                    "slot {i} {:?} {:?}: {:?}",
                    b.m.slots[i].fields,
                    b.m.slots[i].attr,
                    b.m.slots[i].candidates.first()
                );
            }
            continue;
        }
        // Alternatives: each its own candidates, its `:contains(...)` texts in the value (a day
        // word before a time); row `r` takes alternative `r % alts`.
        let per_alt: Vec<Vec<Vec<String>>> = (0..alts)
            .map(|a| {
                let group: Vec<&Field> =
                    fields.iter().zip(&b.m.slots[i].alt).filter(|(_, x)| **x == a).map(|(f, _)| *f).collect();
                let texts = group.first().map(|f| contains_texts(def, f, config)).unwrap_or_default();
                slot_candidates(def, &group, &attr, cats, site, n, i, &texts)
            })
            .collect();
        b.m.slots[i].alt_choice = vec![0; alts];
        b.m.slots[i].alt_candidates = per_alt;
    }
    let mut m = b.m;
    // A field selector that finds the last row itself, and not the first: an element after it.
    {
        let doc = m.parse(&m.render(false));
        let rows = build_sel.select_all(&doc, DOCUMENT);
        if let (Some(&first), Some(&last)) = (rows.first(), rows.last())
            && placed.iter().any(|(s, _)| s.matches(&doc, last, last) && !s.matches(&doc, first, first))
        {
            m.trail = true;
            if build_sel.select_all(&m.parse(&m.render(false)), DOCUMENT).len() != rows.len() {
                m.trail = false;
            }
        }
    }
    m.omit = n >= 2;
    m.split = true;
    let rows_served = n * (after + 1);
    let mut last = String::new();
    for tries in 1..=MAX_TRIES {
        let body = m.render(false);
        let doc = m.parse(&body);
        let found = rows_sel.select_all(&doc, DOCUMENT).len();
        if found != rows_served {
            if m.omit {
                m.omit = false;
                last = format!("the rows selector finds {found} rows of {rows_served} with optional elements left out");
                continue;
            }
            // A value that the rows selector rules out (`:not(:has(div:nth-child(3):contains("-")))`
            // on an ISO date): every value moves on.
            last = format!("the rows selector finds {found} rows of {rows_served}");
            if advance_by(m.slots.iter_mut().map(|s| (&s.fields, s.candidates.len(), &mut s.choice)), |_| true) {
                continue;
            }
            debug_page(&m);
            return Err(last);
        }
        let page = m.page(def, &body);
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
            if std::env::var("CORPUS_DEBUG").is_ok_and(|v| v == "pages") {
                eprintln!("{body}");
            }
        }
        // A field of an element with alternatives: the failing row's alternative moves on.
        let row_of = last.strip_prefix("row ").and_then(|r| r.split(':').next()).and_then(|r| r.parse::<usize>().ok());
        if let (Some(field), Some(r)) = (failed_field.as_deref(), row_of) {
            let reads = reads_of(def, field);
            let mut moved = false;
            for s in m
                .slots
                .iter_mut()
                .filter(|s| !s.alt_candidates.is_empty() && s.fields.iter().any(|f| f == field || reads.contains(f)))
            {
                let a = r % s.alt_candidates.len();
                if s.alt_choice[a] + 1 < s.alt_candidates[a].len() {
                    s.alt_choice[a] += 1;
                    moved = true;
                }
            }
            if moved {
                continue;
            }
        }
        let advanced = match failed_field.as_deref() {
            Some("no title") => {
                advance_by(m.slots.iter_mut().map(|s| (&s.fields, s.candidates.len(), &mut s.choice)), |f| {
                    f.iter().any(|f| role(f, "").0 == Role::Title)
                })
            }
            // No row kept: the category (unmapped, or not one the search asks for) moves on.
            None if last == "no release came out" => {
                advance_by(m.slots.iter_mut().map(|s| (&s.fields, s.candidates.len(), &mut s.choice)), |f| {
                    f.iter().any(|f| matches!(role(f, "").0, Role::Category | Role::CategoryDesc))
                })
            }
            Some(field) => {
                let reads = reads_of(def, field);
                advance_by(m.slots.iter_mut().map(|s| (&s.fields, s.candidates.len(), &mut s.choice)), |f| {
                    f.iter().any(|f| f == field || reads.contains(f))
                })
            }
            None => false,
        };
        if !advanced {
            debug_page(&m);
            // Every row read, none kept (a category the engine does not map): Prowlarr is asked
            // anyway, as it may keep them.
            if last == "no release came out" {
                let page = m.page(def, &m.render(false));
                return Ok(Generated { page, rows: 0, planned: n, tries });
            }
            return Err(format!("no candidate left: {last}"));
        }
    }
    debug_page(&m);
    Err(format!("gave up after {MAX_TRIES} pages: {last}"))
}

/// A slot's candidate values, per row: from what its fields are, shaped to pass their filters.
/// `texts` (an alternative's `:contains(...)`) go before each value that lacks them.
#[allow(clippy::too_many_arguments, reason = "the slot's inputs are independent")]
fn slot_candidates(
    def: &Definition,
    fields: &[&Field],
    attr: &str,
    cats: &CategoryMap,
    site: &str,
    n: usize,
    k: usize,
    texts: &[String],
) -> Vec<Vec<String>> {
    // The field whose values are the hardest to read decides (a date over a title).
    let mut fields: Vec<Field> = fields.iter().map(|f| (*f).clone()).collect();
    fields.sort_by_key(priority);
    // A value a template field parses as a date (`{{ .Result.date_raw }} +08:00` through
    // `dateparse`) is a date in that layout, without the zone the template adds.
    for f in &mut fields {
        if !f.selector.filters.iter().any(|x| x.name == "dateparse")
            && let Some(layout) = consumer_layout(def, &f.name)
        {
            f.selector.filters.push(dredgr_engine::definition::Filter {
                name: "dateparse".into(),
                args: vec![layout],
                compiled: None,
            });
        }
    }
    let fields: Vec<&Field> = fields.iter().collect();
    let fields = &fields;
    // A text a `replace` rewrites (`Včeraj,` to `Yesterday`) goes in as what it becomes: shaping
    // the value turns it back into the site's word.
    let texts: Vec<String> = texts
        .iter()
        .map(|t| {
            fields
                .iter()
                .flat_map(|f| &f.selector.filters)
                .find(|x| {
                    x.name == "replace"
                        && x.args.len() == 2
                        && x.args[0].contains(t.as_str())
                        && !x.args[1].trim().is_empty()
                })
                .map_or_else(|| t.clone(), |x| x.args[1].clone())
        })
        .collect();
    // A text holding what a filter rewrites (`, noon` through `re_replace(" noon", " 12 pm")`):
    // the value takes the rewritten text in place of its part of the same shape (`, 11 PM`), and
    // shaping writes the site's word back.
    let rewritten: Vec<Option<String>> = texts
        .iter()
        .map(|t| {
            fields.iter().flat_map(|f| &f.selector.filters).find_map(|x| {
                let from = x.args.first()?.trim_start_matches("(?i)");
                let to = x.args.get(1)?;
                (matches!(x.name.as_str(), "replace" | "re_replace")
                    && is_literal(from)
                    && !to.trim().is_empty()
                    && t.contains(from))
                .then(|| t.replace(from, to))
            })
        })
        .collect();
    // Texts a `replace` removes (`.`), which a `:contains(...)` text may hold (`.m.`).
    let removed: Vec<&str> = fields
        .iter()
        .flat_map(|f| &f.selector.filters)
        .filter(|x| x.name == "replace" && x.args.len() == 2 && x.args[1].is_empty() && !x.args[0].is_empty())
        .map(|x| x.args[0].as_str())
        .collect();
    let with_texts = |v: String| -> String {
        let mut v = v;
        for t in rewritten.iter().flatten() {
            if !v.contains(t.as_str())
                && let Some(w) = same_shape(&v, t)
            {
                v = w;
            }
        }
        // A rewritten text the value now holds stands for its text.
        let texts: Vec<String> = texts
            .iter()
            .zip(&rewritten)
            .map(|(t, r)| r.as_ref().filter(|r| v.contains(r.as_str())).unwrap_or(t).clone())
            .collect();
        for t in &texts {
            if !v.contains(t.as_str())
                && let Some(w) = weave(&v, t, &removed)
            {
                v = w;
            }
        }
        let lead: Vec<&str> = texts.iter().map(String::as_str).filter(|t| !v.contains(t)).collect();
        if lead.is_empty() { v } else { format!("{} {v}", lead.join(" ")) }
    };
    let raw: Vec<Vec<String>> = candidates(fields, attr, cats, site, &def.encoding, n, k)
        .into_iter()
        .filter(|c| c.iter().all(|v| !v.is_array() && !v.is_object()))
        .map(|c| c.iter().map(|v| with_texts(text_of(v))).collect())
        .collect();
    // Values that went into their pattern whole first (a date the pattern samples around
    // instead, `1111-11-11`, reads as a date no site shows).
    let shaped: Vec<(Vec<String>, bool)> = raw
        .iter()
        .map(|c| {
            let vals: Vec<(String, bool)> = c.iter().map(|v| shape_value(v, fields)).collect();
            let whole = vals.iter().all(|(_, w)| *w);
            (vals.into_iter().map(|(v, _)| v).collect(), whole)
        })
        .collect();
    let mut all: Vec<Vec<String>> = shaped.iter().filter(|(_, w)| *w).map(|(v, _)| v.clone()).collect();
    all.extend(shaped.into_iter().filter(|(_, w)| !*w).map(|(v, _)| v));
    for c in raw {
        if !all.contains(&c) {
            all.push(c);
        }
    }
    // Another field of the value that takes its part by a pattern (torrentmasters' title,
    // Hungarian title and poster all from one tooltip): that field's own value in its pattern
    // is added, unless the pattern already finds something.
    for g in fields.iter().skip(1) {
        let Some(first) = g.selector.filters.first().filter(|x| x.name == "regexp") else { continue };
        let Some(pattern) = first.args.first() else { continue };
        let Ok(re) = dredgr_engine::regex::Regex::new(pattern) else { continue };
        let Some(own) = candidates(&[*g], attr, cats, site, &def.encoding, n, k).into_iter().next() else { continue };
        for c in &mut all {
            for (r, v) in c.iter_mut().enumerate() {
                let finds = re.captures(v).ok().flatten().is_some_and(|m| {
                    m.get(if re.group_count() > 0 { 1 } else { 0 }).is_some_and(|x| !x.trim().is_empty())
                });
                if !finds && let Some((part, true)) = sample(pattern, &text_of(&own[r])) {
                    v.push(' ');
                    v.push_str(&part);
                }
            }
        }
    }
    // Fields of other kinds that read pieces of the value by `split` (animelayer's `div.info`:
    // seeders, leechers and size as pieces 0 to 2): each piece holds its field's own value, and
    // the value itself goes after them, as a piece of its own.
    if let Some(first) = fields.first()
        && first.selector.filters.first().is_none_or(|x| x.name != "split")
    {
        let pieces: Vec<(&Field, &str, usize)> = fields
            .iter()
            .skip(1)
            .filter(|g| kind(g) != kind(first))
            .filter_map(|g| {
                let x = g.selector.filters.first().filter(|x| x.name == "split")?;
                Some((*g, x.args.first()?.as_str(), x.args.get(1)?.parse::<usize>().ok()?))
            })
            .collect();
        if let Some(&(_, sep, _)) = pieces.first() {
            let pieces: Vec<_> = pieces.into_iter().filter(|p| p.1 == sep).collect();
            let count = pieces.iter().map(|p| p.2).max().unwrap_or(0) + 1;
            let mut own: Vec<Option<Vec<String>>> = vec![None; count];
            for (g, _, i) in &pieces {
                if own[*i].is_some() {
                    continue;
                }
                let mut rest = (*g).clone();
                rest.selector.filters.remove(0);
                let Some(values) = candidates(&[*g], attr, cats, site, &def.encoding, n, k).into_iter().next() else {
                    continue;
                };
                own[*i] = Some(values.iter().map(|v| shape_value(&text_of(v), &[&rest]).0).collect());
            }
            for c in &mut all {
                for (r, v) in c.iter_mut().enumerate() {
                    let mut out: Vec<String> =
                        own.iter().map(|o| o.as_ref().map_or(String::new(), |o| o[r].clone())).collect();
                    out.push(std::mem::take(v));
                    *v = out.join(sep);
                }
            }
        }
    }
    // Another field of the value that reads a parameter of it (hdspace's title is `f` of the
    // download link): the parameter is added with that field's own value.
    for g in fields.iter().skip(1) {
        let Some(first) = g.selector.filters.first().filter(|x| x.name == "querystring") else { continue };
        let Some(param) = first.args.first() else { continue };
        let Some(own) = candidates(&[*g], attr, cats, site, &def.encoding, n, k).into_iter().next() else { continue };
        for c in &mut all {
            for (r, v) in c.iter_mut().enumerate() {
                if !v.contains(&format!("{param}=")) {
                    let enc: String = text_of(&own[r])
                        .chars()
                        .map(|ch| match ch {
                            ' ' => "%20".to_string(),
                            '&' => "%26".to_string(),
                            '#' => "%23".to_string(),
                            '+' => "%2B".to_string(),
                            c => c.to_string(),
                        })
                        .collect();
                    let sep = if v.contains('?') { '&' } else { '?' };
                    v.push_str(&format!("{sep}{param}={enc}"));
                }
            }
        }
    }
    all
}

/// `v` with its last part of `t`'s shape (digits for digits, letters for letters in any case,
/// the rest as written) replaced by `t`.
fn same_shape(v: &str, t: &str) -> Option<String> {
    let shape = |c: char| {
        if c.is_ascii_digit() {
            '9'
        } else if c.is_alphabetic() {
            'a'
        } else {
            c
        }
    };
    let want: Vec<char> = t.chars().map(shape).collect();
    let chars: Vec<(usize, char)> = v.char_indices().collect();
    (0..=chars.len().checked_sub(want.len())?).rev().find_map(|i| {
        chars[i..i + want.len()].iter().map(|(_, c)| shape(*c)).eq(want.iter().copied()).then(|| {
            let end = chars.get(i + want.len()).map_or(v.len(), |(b, _)| *b);
            format!("{}{t}{}", &v[..chars[i].0], &v[end..])
        })
    })
}

/// `v` with text `t` in one of its words, where removing one of the `removed` texts gives `v`
/// back but for case (shanaproject's `10:30 PM` written `10:30 p.m.` for `:contains(".m.")`,
/// read after `replace(".", "")`).
fn weave(v: &str, t: &str, removed: &[&str]) -> Option<String> {
    let lower = v.to_ascii_lowercase();
    for x in removed.iter().filter(|x| t.contains(**x)) {
        let core = t.replace(x, "").to_ascii_lowercase();
        if core.is_empty() {
            continue;
        }
        for (i, _) in lower.rmatch_indices(core.as_str()) {
            let start = lower[..i].rfind(|c: char| !c.is_alphanumeric()).map_or(0, |j| j + 1);
            let end = i
                + core.len()
                + lower[i + core.len()..].find(|c: char| !c.is_alphanumeric()).unwrap_or(lower.len() - i - core.len());
            let out = format!("{}{}{t}{}{}", &v[..start], &lower[start..i], &lower[i + core.len()..end], &v[end..]);
            if out.replace(x, "").eq_ignore_ascii_case(v) {
                return Some(out);
            }
        }
    }
    None
}

/// `CORPUS_DEBUG=1`: each try's error and the last page tried, when none is accepted;
/// `CORPUS_DEBUG=marks`: with each element's node number, and the node each field reads;
/// `pages`: every page tried; `slots`: each value's fields and first candidate.
fn debug_page(m: &Model) {
    if std::env::var_os("CORPUS_DEBUG").is_some() {
        let marks = std::env::var("CORPUS_DEBUG").is_ok_and(|v| v == "marks");
        eprintln!("--- last page tried:\n{}", m.render(marks));
    }
}

/// The `dateparse` layout of a template field that reads `.Result.<name>`, if one does.
fn consumer_layout(def: &Definition, name: &str) -> Option<String> {
    let needle = format!(".Result.{name}");
    def.search.fields.iter().find_map(|f| {
        let t = f.selector.text.as_ref()?;
        let reads = t
            .as_str()
            .match_indices(&needle)
            .any(|(i, _)| !t.as_str()[i + needle.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_'));
        if !reads {
            return None;
        }
        f.selector.filters.iter().find(|x| x.name == "dateparse").and_then(|x| x.args.first().cloned())
    })
}

/// Which field of a shared value decides its candidates: lower first.
fn priority(f: &Field) -> u8 {
    let dated = f
        .selector
        .filters
        .iter()
        .any(|fl| matches!(fl.name.as_str(), "dateparse" | "timeago" | "fuzzytime" | "timeparse"));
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
    let shaping = |f: &&&Field| {
        f.selector.filters.iter().any(|fl| matches!(fl.name.as_str(), "split" | "querystring" | "regexp"))
    };
    // The field that decided the candidates, or another that shapes: one of its kind first, then
    // a pattern of another kind (limetorrents' title is a pattern around the download link). A
    // parameter another kind reads is added after, by the caller (hdspace's title is `f` of the
    // download link).
    let Some(first) = fields.first() else { return (candidate.into(), true) };
    let leads_with_query = |g: &&&Field| g.selector.filters.first().is_some_and(|x| x.name == "querystring");
    let f = if shaping(&first) {
        first
    } else {
        fields
            .iter()
            .filter(|g| kind(g) == kind(first))
            .find(shaping)
            .or_else(|| fields.iter().filter(|g| !leads_with_query(g)).find(shaping))
            .unwrap_or(first)
    };
    let mut v = candidate.to_string();
    let mut whole = true;
    // Patterns a later `re_replace` removes (`\s` to nothing), undone so far: their text can be
    // put back where an earlier `regexp` needs it (mazepa's `22:30 15-Jul-26`).
    let mut removed: Vec<&str> = Vec::new();
    for fl in f.selector.filters.iter().rev() {
        let arg = |i: usize| fl.args.get(i).map(String::as_str).unwrap_or("");
        v = match fl.name.as_str() {
            "querystring" => format!("?{}={}", arg(0), v),
            "split" => {
                // Every piece holds the value, so fields reading other pieces get it too (as
                // many pieces as the furthest any of them reads).
                let index =
                    |a: Option<&String>| a.and_then(|k| k.parse::<i64>().ok()).map_or(0, |k| k.unsigned_abs() as usize);
                let k = fields
                    .iter()
                    .flat_map(|f| &f.selector.filters)
                    .filter(|x| x.name == "split" && x.args.first().map(String::as_str) == Some(arg(0)))
                    .map(|x| index(x.args.get(1)))
                    .max()
                    .unwrap_or(0);
                // A value that ends in white space keeps it only with a piece after it.
                let k = if v.ends_with(char::is_whitespace) { k.max(1) } else { k };
                vec![v; k + 1].join(arg(0))
            }
            // A literal pattern swapped back (mazepa's `(?i)Лип` for `Jul`).
            "re_replace"
                if !arg(1).is_empty() && v.contains(arg(1)) && is_literal(arg(0).trim_start_matches("(?i)")) =>
            {
                v.replace(arg(1), arg(0).trim_start_matches("(?i)"))
            }
            "re_replace" if arg(1).is_empty() && !arg(0).is_empty() => {
                removed.push(arg(0));
                v
            }
            "regexp" => match sample(arg(0), &v)
                .filter(|(_, placed)| *placed)
                .or_else(|| put_back(arg(0), &v, &removed))
                .or_else(|| sample(arg(0), &v))
            {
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
            "prepend" if arg(0).ends_with(':') && v.contains("://") => {
                v[v.find("://").map_or(0, |i| i + 1)..].to_string()
            }
            "prepend" => v.strip_prefix(arg(0)).map(str::to_string).unwrap_or(v),
            _ => v,
        };
    }
    (v, whole)
}

/// Whether a pattern matches only its own text.
fn is_literal(p: &str) -> bool {
    !p.is_empty() && !p.contains(|c: char| "\\.^$|?*+()[]{}".contains(c))
}

/// `fill` with the text of one of the `removed` patterns put in at one place, so that `pattern`
/// takes it whole and removing that pattern again gives `fill` back.
fn put_back(pattern: &str, fill: &str, removed: &[&str]) -> Option<(String, bool)> {
    use dredgr_engine::regex::{Regex, Replacement};
    for r in removed {
        let Ok(re) = Regex::new(r) else { continue };
        let Some((text, _)) = sample(r, "") else { continue };
        if text.is_empty() {
            continue;
        }
        let none = Replacement::new("", &re);
        for at in (1..fill.len()).filter(|&i| fill.is_char_boundary(i)) {
            let v = format!("{}{text}{}", &fill[..at], &fill[at..]);
            if let Some((out, true)) = sample(pattern, &v)
                && re.replace_all(&v, &none).ok().as_deref() == Some(fill)
            {
                return Some((out, true));
            }
        }
    }
    None
}

/// A text the .NET pattern matches, with `fill` in its first group when the group can hold it.
/// `None` when the pattern is outside what `regex-syntax` reads (lookarounds) or the text made
/// does not match.
/// The bool says whether `fill` is what the pattern's first group (or the whole match, without
/// groups) takes from the text.
pub(crate) fn sample(pattern: &str, fill: &str) -> Option<(String, bool)> {
    let re = dredgr_engine::regex::Regex::new(pattern).ok()?;
    let takes = |text: &str, want: &str| -> bool {
        re.captures(text).ok().flatten().is_some_and(|c| c.get(if re.group_count() > 0 { 1 } else { 0 }) == Some(want))
    };
    if takes(fill, fill) {
        return Some((fill.to_string(), true));
    }

    let hir = regex_syntax::ParserBuilder::new().build().parse(pattern).ok()?;
    // A group that takes digits only gets the candidate's own (`-(\\d+).html` around a link
    // `details.php?id=1002` holds `1002`), so rows still differ.
    let digits: String =
        fill.chars().rev().take_while(char::is_ascii_digit).collect::<Vec<_>>().into_iter().rev().collect();
    let fill = if !digits.is_empty() && !first_group_takes(&hir, fill) && first_group_takes(&hir, &digits) {
        digits.as_str()
    } else {
        fill
    };
    let mut out = String::new();
    emit(&hir, fill, &mut out);
    let matched = re.is_match(&out).ok()?;
    let placed = matched && takes(&out, fill);
    // A pattern that wants lower case (`[a|p]m` after a time written `10:30PM`).
    let lower = fill.to_lowercase();
    if !placed
        && lower != fill
        && let Some((out, true)) = sample(pattern, &lower)
    {
        return Some((out, true));
    }
    matched.then_some((out, placed))
}

fn emit(hir: &Hir, fill: &str, out: &mut String) {
    match hir.kind() {
        HirKind::Empty | HirKind::Look(_) => {}
        HirKind::Literal(l) => out.push_str(&String::from_utf8_lossy(&l.0)),
        HirKind::Class(Class::Unicode(c)) => {
            let pick = ['1', 'a', 'A', ' ', '.', '-', '_', 'x', '0']
                .into_iter()
                .find(|ch| c.ranges().iter().any(|r| r.start() <= *ch && *ch <= r.end()));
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
        HirKind::Alternation(v) => match v.iter().find(|h| full_match(h, fill)) {
            Some(h) => emit(h, fill, out),
            None => emit(&v[0], fill, out),
        },
    }
}

fn first_group_takes(hir: &Hir, text: &str) -> bool {
    match hir.kind() {
        HirKind::Capture(c) if c.index == 1 => full_match(&c.sub, text),
        HirKind::Capture(c) => first_group_takes(&c.sub, text),
        HirKind::Concat(v) | HirKind::Alternation(v) => v.iter().any(|h| first_group_takes(h, text)),
        HirKind::Repetition(r) => first_group_takes(&r.sub, text),
        _ => false,
    }
}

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
        assert_eq!(
            f("http://127.10.0.1:18100/download.php?id=1002", &[(AttrOp::Prefix, "download.php")]),
            "download.php?id=1002"
        );
        assert_eq!(f("?id=1001", &[(AttrOp::Prefix, "details.php")]), "details.php?id=1001");
        assert_eq!(f("x", &[(AttrOp::Substring, "/torrent/")]), "/torrent/x");
        assert_eq!(
            f("1001", &[(AttrOp::Substring, "?p=torrents"), (AttrOp::Substring, "&cid=")]),
            "?p=torrents1001&cid=1001"
        );
        assert_eq!(f("a", &[(AttrOp::Equals, "b")]), "b");
        assert_eq!(f("?category[0]=5", &[(AttrOp::Substring, "/t/?category")]), "/t/?category[0]=5");
    }

    #[test]
    fn patterns_sampled_around_the_candidate() {
        assert_eq!(sample(r"id=(\d+)", "1001"), Some(("id=1001".into(), true)));
        assert_eq!(sample(r"(\d+(?:\.\d+)?\s*[KMGT]B)", "1.2 GB"), Some(("1.2 GB".into(), true)));
        assert_eq!(sample(r"^Seeders: (\d+)$", "x"), Some(("Seeders: 1".into(), false)));
        assert_eq!(
            sample(r"(\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2})", "2026-07-15 22:30:05"),
            Some(("2026-07-15 22:30:05".into(), true))
        );
    }

    #[test]
    fn selectors_written_back_compile_to_the_same_shape() {
        for s in [
            "table.t > tbody > tr:has(a[href^=\"details.php\"]):not(:first-child)",
            "td:nth-child(3) a[title*=x i]",
            "div#a ~ span:contains(\"Size\") + b:has(> img)",
        ] {
            let shape = Selector::new(s).unwrap().shape();
            let back = css_of(&shape[0].compounds);
            assert_eq!(Selector::new(&back).unwrap().shape().len(), 1, "{back}");
        }
    }
}
